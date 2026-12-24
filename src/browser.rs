use crate::providers::truncate;
use crate::tools::{self, ToolContext, ToolResult};
use anyhow::{anyhow, bail, Result};
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::MaybeTlsStream;

type WsStream = tokio_tungstenite::WebSocketStream<MaybeTlsStream<TcpStream>>;

struct BrowserSession {
    child: tokio::process::Child,
    ws: WsStream,
    next_id: u64,
    profile_dir: PathBuf,
    events: Vec<String>,
    load_events: u64,
    timeout: Duration,
}

static SESSION: OnceLock<Mutex<Option<BrowserSession>>> = OnceLock::new();

fn session_slot() -> &'static Mutex<Option<BrowserSession>> {
    SESSION.get_or_init(|| Mutex::new(None))
}

fn arg_str(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(|v| v.as_str()).map(|s| s.to_string())
}

fn js_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

fn js_opt_str(s: &Option<String>) -> String {
    match s {
        Some(v) => js_str(v),
        None => "null".into(),
    }
}

async fn launch(ctx: &ToolContext) -> Result<BrowserSession> {
    let browser = tools::detect_browser().await.ok_or_else(|| {
        anyhow!("no headless browser found. Install Chrome or Edge, or set EVO_BROWSER to a browser path.")
    })?;
    let profile_dir = std::env::temp_dir().join(format!("evo-browser-{}", crate::db::new_id("p")));
    std::fs::create_dir_all(&profile_dir)?;
    let headed = std::env::var("EVO_BROWSER_HEADED")
        .map(|v| matches!(v.trim().to_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);
    let mut args: Vec<String> = Vec::new();
    if !headed {
        args.push("--headless=new".into());
    }
    for a in [
        "--disable-gpu",
        "--no-sandbox",
        "--disable-extensions",
        "--disable-background-networking",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-features=Translate",
        "--window-size=1280,900",
    ] {
        args.push(a.into());
    }
    args.push("--remote-debugging-port=0".into());
    args.push(format!("--user-data-dir={}", profile_dir.display()));
    args.push("about:blank".into());

    let mut cmd = tokio::process::Command::new(&browser);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| anyhow!("failed to start browser '{}': {}", browser, e))?;

    // Chrome/Edge writes the DevTools port and browser path to this file.
    let port_file = profile_dir.join("DevToolsActivePort");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let port: u16;
    loop {
        if let Ok(text) = std::fs::read_to_string(&port_file) {
            if let Some(p) = text.lines().next().and_then(|l| l.trim().parse::<u16>().ok()) {
                port = p;
                break;
            }
        }
        if tokio::time::Instant::now() >= deadline {
            let _ = child.kill().await;
            let _ = std::fs::remove_dir_all(&profile_dir);
            bail!("browser did not start (no DevTools port after 15s)");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // Find the page target websocket.
    let client = reqwest::Client::builder().timeout(Duration::from_secs(5)).build()?;
    let list_url = format!("http://127.0.0.1:{}/json/list", port);
    let mut page_ws: Option<String> = None;
    let deadline2 = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline2 {
        if let Ok(resp) = client.get(&list_url).send().await {
            if let Ok(v) = resp.json::<Value>().await {
                if let Some(arr) = v.as_array() {
                    for t in arr {
                        if t.get("type").and_then(|x| x.as_str()) == Some("page") {
                            if let Some(ws) = t.get("webSocketDebuggerUrl").and_then(|x| x.as_str()) {
                                page_ws = Some(ws.to_string());
                                break;
                            }
                        }
                    }
                }
            }
        }
        if page_ws.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    let page_ws = match page_ws {
        Some(u) => u,
        None => {
            let _ = child.kill().await;
            let _ = std::fs::remove_dir_all(&profile_dir);
            bail!("browser started but no page target was found");
        }
    };
    let (ws, _) = match tokio_tungstenite::connect_async(page_ws.as_str()).await {
        Ok(v) => v,
        Err(e) => {
            let _ = child.kill().await;
            let _ = std::fs::remove_dir_all(&profile_dir);
            bail!("cannot connect to browser DevTools: {}", e);
        }
    };
    let mut session = BrowserSession {
        child,
        ws,
        next_id: 0,
        profile_dir,
        events: Vec::new(),
        load_events: 0,
        timeout: ctx.browser_timeout.max(Duration::from_secs(5)),
    };
    for m in ["Page.enable", "Runtime.enable", "Log.enable", "DOM.enable"] {
        let _ = session.cdp(m, json!({})).await;
    }
    Ok(session)
}

async fn close_session(mut s: BrowserSession) {
    let _ = tokio::time::timeout(Duration::from_millis(400), s.cdp("Browser.close", json!({}))).await;
    let _ = s.ws.close(None).await;
    let pid = s.child.id();
    let _ = s.child.kill().await;
    let _ = s.child.wait().await;
    #[cfg(windows)]
    if let Some(pid) = pid {
        let _ = tokio::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
    }
    let _ = std::fs::remove_dir_all(&s.profile_dir);
}

/// Close the shared browser session, if one is running.
pub async fn shutdown() {
    let slot = session_slot();
    let mut guard = slot.lock().await;
    if let Some(s) = guard.take() {
        close_session(s).await;
    }
}

impl BrowserSession {
    fn record_event(&mut self, method: &str, params: &Value) {
        match method {
            "Page.loadEventFired" => {
                self.load_events += 1;
            }
            "Runtime.consoleAPICalled" => {
                let kind = params.get("type").and_then(|v| v.as_str()).unwrap_or("log");
                let text = params
                    .get("args")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .map(|a| {
                                a.get("value")
                                    .map(|v| {
                                        if let Some(s) = v.as_str() {
                                            s.to_string()
                                        } else {
                                            v.to_string()
                                        }
                                    })
                                    .or_else(|| a.get("description").and_then(|d| d.as_str()).map(|s| s.to_string()))
                                    .unwrap_or_default()
                            })
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                if !text.trim().is_empty() {
                    self.push_event(format!("[console.{}] {}", kind, truncate(&text, 500)));
                }
            }
            "Runtime.exceptionThrown" => {
                let d = params.get("exceptionDetails");
                let msg = d
                    .and_then(|d| d.pointer("/exception/description"))
                    .and_then(|v| v.as_str())
                    .or_else(|| d.and_then(|d| d.get("text")).and_then(|v| v.as_str()))
                    .unwrap_or("uncaught exception");
                self.push_event(format!("[pageerror] {}", truncate(msg, 500)));
            }
            "Log.entryAdded" => {
                if let Some(e) = params.get("entry") {
                    let level = e.get("level").and_then(|v| v.as_str()).unwrap_or("log");
                    let text = e.get("text").and_then(|v| v.as_str()).unwrap_or("");
                    if !text.trim().is_empty() {
                        self.push_event(format!("[log.{}] {}", level, truncate(text, 500)));
                    }
                }
            }
            _ => {}
        }
    }

    fn push_event(&mut self, s: String) {
        self.events.push(s);
        let len = self.events.len();
        if len > 100 {
            self.events.drain(0..len - 100);
        }
    }

    async fn cdp(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        let msg = json!({"id": id, "method": method, "params": params});
        self.ws
            .send(Message::Text(msg.to_string()))
            .await
            .map_err(|e| anyhow!("browser connection send error: {}", e))?;
        let deadline = tokio::time::Instant::now() + self.timeout;
        loop {
            let remain = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remain.is_zero() {
                bail!("browser command '{}' timed out", method);
            }
            let next = tokio::time::timeout(remain, self.ws.next())
                .await
                .map_err(|_| anyhow!("browser command '{}' timed out", method))?;
            let m = match next {
                Some(Ok(m)) => m,
                Some(Err(e)) => bail!("browser connection error: {}", e),
                None => bail!("browser connection closed"),
            };
            match m {
                Message::Text(t) => {
                    let v: Value = match serde_json::from_str(&t) {
                        Ok(v) => v,
                        Err(_) => continue,
                    };
                    if v.get("id").and_then(|x| x.as_u64()) == Some(id) {
                        if let Some(err) = v.get("error") {
                            let msg = err.get("message").and_then(|x| x.as_str()).unwrap_or("CDP error");
                            bail!("browser error in {}: {}", method, msg);
                        }
                        return Ok(v.get("result").cloned().unwrap_or(Value::Null));
                    }
                    if let Some(ev) = v.get("method").and_then(|x| x.as_str()) {
                        let params = v.get("params").cloned().unwrap_or(Value::Null);
                        self.record_event(ev, &params);
                    }
                }
                Message::Ping(p) => {
                    let _ = self.ws.send(Message::Pong(p)).await;
                }
                Message::Close(_) => bail!("browser connection closed"),
                _ => {}
            }
        }
    }

    async fn eval_value(&mut self, expr: &str) -> Result<Value> {
        let res = self
            .cdp(
                "Runtime.evaluate",
                json!({
                    "expression": expr,
                    "returnByValue": true,
                    "awaitPromise": true,
                    "userGesture": true
                }),
            )
            .await?;
        if let Some(ex) = res.get("exceptionDetails") {
            let msg = ex
                .pointer("/exception/description")
                .and_then(|v| v.as_str())
                .or_else(|| ex.get("text").and_then(|v| v.as_str()))
                .unwrap_or("JavaScript error");
            bail!("JavaScript error: {}", truncate(msg, 600));
        }
        Ok(res
            .get("result")
            .and_then(|r| r.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    async fn eval_text(&mut self, expr: &str) -> Result<String> {
        let v = self.eval_value(expr).await?;
        Ok(match v {
            Value::String(s) => s,
            Value::Null => String::new(),
            other => other.to_string(),
        })
    }

    async fn wait_ready(&mut self, timeout: Duration) -> Result<()> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let state = self.eval_text("document.readyState").await.unwrap_or_default();
            if state == "complete" {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                bail!("page did not finish loading in {}s", timeout.as_secs());
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }

    async fn navigate(&mut self, url: &str) -> Result<()> {
        let before = self.load_events;
        let res = self.cdp("Page.navigate", json!({"url": url})).await?;
        if let Some(err) = res.get("errorText").and_then(|v| v.as_str()) {
            if !err.trim().is_empty() {
                bail!("navigation failed: {}", err);
            }
        }
        let deadline = tokio::time::Instant::now() + self.timeout;
        let mut loaded = false;
        while tokio::time::Instant::now() < deadline {
            let _ = self.eval_text("document.readyState").await;
            if self.load_events > before {
                let state = self.eval_text("document.readyState").await.unwrap_or_default();
                if state == "complete" {
                    loaded = true;
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
        if !loaded {
            let state = self.eval_text("document.readyState").await.unwrap_or_default();
            if state != "complete" {
                bail!("navigation to '{}' timed out after {}s", url, self.timeout.as_secs());
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        Ok(())
    }

    async fn snapshot_text(&mut self, max_chars: usize) -> Result<String> {
        let v = self.eval_value(SNAPSHOT_JS).await?;
        if v.get("ok").and_then(|x| x.as_bool()) == Some(false) {
            bail!(v.get("error").and_then(|x| x.as_str()).unwrap_or("page snapshot failed").to_string());
        }
        let url = v.get("url").and_then(|x| x.as_str()).unwrap_or("");
        let title = v.get("title").and_then(|x| x.as_str()).unwrap_or("");
        let text = v.get("text").and_then(|x| x.as_str()).unwrap_or("");
        let mut out = format!("URL: {}\nTitle: {}\n\n", url, title);
        if let Some(arr) = v.get("elements").and_then(|x| x.as_array()) {
            if !arr.is_empty() {
                out.push_str("Interactive elements:\n");
                for e in arr.iter().take(30) {
                    if let Some(s) = e.as_str() {
                        out.push_str(&format!("- {}\n", s));
                    }
                }
                out.push('\n');
            }
        }
        out.push_str(&truncate(text, max_chars));
        if out.trim().is_empty() {
            out.push_str("(empty page)");
        }
        Ok(out)
    }

    async fn press_key(&mut self, key: &str) -> Result<()> {
        let (key_name, code, vk, text): (String, String, u32, Option<String>) =
            match key.to_lowercase().as_str() {
                "enter" | "return" => ("Enter".into(), "Enter".into(), 13, Some("\r".into())),
                "tab" => ("Tab".into(), "Tab".into(), 9, None),
                "escape" | "esc" => ("Escape".into(), "Escape".into(), 27, None),
                "backspace" => ("Backspace".into(), "Backspace".into(), 8, None),
                "delete" => ("Delete".into(), "Delete".into(), 46, None),
                "arrowup" | "up" => ("ArrowUp".into(), "ArrowUp".into(), 38, None),
                "arrowdown" | "down" => ("ArrowDown".into(), "ArrowDown".into(), 40, None),
                "arrowleft" | "left" => ("ArrowLeft".into(), "ArrowLeft".into(), 37, None),
                "arrowright" | "right" => ("ArrowRight".into(), "ArrowRight".into(), 39, None),
                "pageup" => ("PageUp".into(), "PageUp".into(), 33, None),
                "pagedown" => ("PageDown".into(), "PageDown".into(), 34, None),
                "home" => ("Home".into(), "Home".into(), 36, None),
                "end" => ("End".into(), "End".into(), 35, None),
                "space" => (" ".into(), "Space".into(), 32, Some(" ".into())),
                other => {
                    if other.chars().count() == 1 {
                        let ch = key.chars().next().unwrap_or(' ');
                        let upper = ch.to_ascii_uppercase();
                        let code = if ch.is_ascii_alphabetic() {
                            format!("Key{}", upper)
                        } else if ch.is_ascii_digit() {
                            format!("Digit{}", ch)
                        } else {
                            String::new()
                        };
                        let vk = if ch.is_ascii() { upper as u32 } else { 0 };
                        let ks = ch.to_string();
                        (ks.clone(), code, vk, Some(ks))
                    } else {
                        bail!(
                            "unknown key '{}'. Use Enter, Tab, Escape, Backspace, Delete, ArrowUp, ArrowDown, ArrowLeft, ArrowRight, PageUp, PageDown, Home, End, Space, or a single character",
                            key
                        );
                    }
                }
            };
        let mut down = json!({
            "type": "keyDown",
            "key": key_name,
            "code": code,
            "windowsVirtualKeyCode": vk,
            "nativeVirtualKeyCode": vk
        });
        if let Some(t) = text {
            down["text"] = json!(t);
        }
        self.cdp("Input.dispatchKeyEvent", down).await?;
        let up = json!({
            "type": "keyUp",
            "key": key_name,
            "code": code,
            "windowsVirtualKeyCode": vk,
            "nativeVirtualKeyCode": vk
        });
        self.cdp("Input.dispatchKeyEvent", up).await?;
        Ok(())
    }

    async fn console_text(&mut self) -> String {
        // A tiny evaluate call lets pending console events arrive before the response.
        let _ = self.eval_text("1").await;
        let events = std::mem::take(&mut self.events);
        if events.is_empty() {
            "(no recent browser console messages or page errors)".into()
        } else {
            let start = events.len().saturating_sub(60);
            events[start..].join("\n")
        }
    }
}

const SNAPSHOT_JS: &str = r#"(function(){
  const text = document.body ? document.body.innerText : '';
  const visible = el => {
    const r = el.getBoundingClientRect();
    const st = window.getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.visibility !== 'hidden' && st.display !== 'none';
  };
  const esc = s => (window.CSS && CSS.escape) ? CSS.escape(s) : String(s).replace(/[^a-zA-Z0-9_-]/g, '\\$&');
  const els = Array.from(document.querySelectorAll('a,button,input,textarea,select,[role="button"],[role="link"],[onclick]'))
    .filter(visible)
    .slice(0, 40)
    .map(el => {
      const tag = el.tagName.toLowerCase();
      const label = (el.innerText || el.value || el.getAttribute('aria-label') || el.getAttribute('placeholder') || '').replace(/\s+/g, ' ').trim().slice(0, 80);
      let sel = '';
      if (el.id) sel = '#' + esc(el.id);
      else if (el.getAttribute('name')) sel = tag + '[name="' + el.getAttribute('name').replace(/"/g, '\\"') + '"]';
      else if (tag === 'input') sel = 'input[type="' + (el.getAttribute('type') || 'text') + '"]';
      else sel = tag;
      return tag + ' "' + label + '"' + (sel ? '  selector: ' + sel : '');
    });
  return {
    ok: true,
    url: location.href,
    title: document.title,
    text: text,
    elements: els,
    scrollY: window.scrollY,
    scrollHeight: document.documentElement.scrollHeight
  };
})()"#;

const CLICK_JS: &str = r#"(function(){
  const sel = __SEL__;
  const txt = __TXT__;
  const idx = __IDX__;
  const norm = s => (s || '').replace(/\s+/g, ' ').trim().toLowerCase();
  const visible = el => {
    const r = el.getBoundingClientRect();
    const st = window.getComputedStyle(el);
    return r.width > 0 && r.height > 0 && st.visibility !== 'hidden' && st.display !== 'none';
  };
  let candidates = [];
  if (sel) {
    candidates = Array.from(document.querySelectorAll(sel));
  } else if (txt) {
    const t = norm(txt);
    const all = Array.from(document.querySelectorAll('a,button,input,textarea,select,label,[role="button"],[role="link"],[onclick],[contenteditable="true"],summary,div,span,li'));
    const exact = all.filter(e => visible(e) && (norm(e.innerText) === t || norm(e.value) === t || norm(e.getAttribute('aria-label')) === t));
    const partial = all.filter(e => visible(e) && (norm(e.innerText).includes(t) || norm(e.getAttribute('aria-label')).includes(t)));
    candidates = exact.length ? exact : partial;
  } else {
    return {ok: false, error: 'give a selector or text'};
  }
  if (!candidates.length) return {ok: false, error: 'no matching element found'};
  const el = candidates[Math.min(Math.max(idx, 0), candidates.length - 1)];
  if (!visible(el)) return {ok: false, error: 'matched element is not visible'};
  el.scrollIntoView({block: 'center', inline: 'center'});
  const r = el.getBoundingClientRect();
  return {
    ok: true,
    x: r.left + r.width / 2,
    y: r.top + r.height / 2,
    tag: el.tagName.toLowerCase(),
    label: (el.innerText || el.value || el.getAttribute('aria-label') || '').replace(/\s+/g, ' ').trim().slice(0, 120)
  };
})()"#;

const TYPE_JS: &str = r#"(function(){
  const sel = __SEL__;
  const clear = __CLEAR__;
  const el = sel ? document.querySelector(sel) : document.activeElement;
  if (!el) return {ok: false, error: 'no matching input element'};
  el.scrollIntoView({block: 'center', inline: 'center'});
  el.focus();
  if (clear) {
    if (el.isContentEditable) {
      el.innerText = '';
      el.dispatchEvent(new Event('input', {bubbles: true}));
    } else if ('value' in el) {
      const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
      const desc = Object.getOwnPropertyDescriptor(proto, 'value');
      if (desc && desc.set) desc.set.call(el, ''); else el.value = '';
      el.dispatchEvent(new Event('input', {bubbles: true}));
      el.dispatchEvent(new Event('change', {bubbles: true}));
    }
  }
  return {
    ok: true,
    tag: el.tagName.toLowerCase(),
    type: el.getAttribute('type') || '',
    name: el.getAttribute('name') || el.id || ''
  };
})()"#;

async fn dispatch(name: &str, args: &Value, ctx: &ToolContext, s: &mut BrowserSession) -> Result<String> {
    s.timeout = ctx.browser_timeout.max(Duration::from_secs(5));
    match name {
        "browser_open" | "browser_navigate" => {
            let url = arg_str(args, "url").ok_or_else(|| anyhow!("missing argument 'url'"))?;
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                bail!("only http:// and https:// URLs are allowed");
            }
            s.navigate(&url).await?;
            let limit = args
                .get("max_chars")
                .and_then(|v| v.as_u64())
                .unwrap_or(ctx.max_output_chars as u64) as usize;
            let snap = s.snapshot_text(limit.min(ctx.max_output_chars.saturating_mul(2))).await?;
            Ok(snap)
        }
        "browser_click" => {
            let selector = arg_str(args, "selector");
            let text = arg_str(args, "text");
            let index = args.get("index").and_then(|v| v.as_i64()).unwrap_or(0);
            let expr = CLICK_JS
                .replace("__SEL__", &js_opt_str(&selector))
                .replace("__TXT__", &js_opt_str(&text))
                .replace("__IDX__", &index.to_string());
            let v = s.eval_value(&expr).await?;
            if v.get("ok").and_then(|x| x.as_bool()) != Some(true) {
                bail!(
                    "{}",
                    v.get("error")
                        .and_then(|x| x.as_str())
                        .unwrap_or("no matching element found")
                );
            }
            let x = v.get("x").and_then(|x| x.as_f64()).unwrap_or(0.0);
            let y = v.get("y").and_then(|x| x.as_f64()).unwrap_or(0.0);
            let tag = v.get("tag").and_then(|x| x.as_str()).unwrap_or("element");
            let label = v.get("label").and_then(|x| x.as_str()).unwrap_or("");
            s.cdp(
                "Input.dispatchMouseEvent",
                json!({"type": "mouseMoved", "x": x, "y": y}),
            )
            .await?;
            s.cdp(
                "Input.dispatchMouseEvent",
                json!({"type": "mousePressed", "x": x, "y": y, "button": "left", "buttons": 1, "clickCount": 1}),
            )
            .await?;
            s.cdp(
                "Input.dispatchMouseEvent",
                json!({"type": "mouseReleased", "x": x, "y": y, "button": "left", "buttons": 0, "clickCount": 1}),
            )
            .await?;
            tokio::time::sleep(Duration::from_millis(250)).await;
            let _ = s.wait_ready(Duration::from_secs(5)).await;
            tokio::time::sleep(Duration::from_millis(150)).await;
            let snap = s.snapshot_text(1500).await.unwrap_or_default();
            Ok(format!("clicked {} '{}' at ({:.0},{:.0})\n{}", tag, label, x, y, snap))
        }
        "browser_type" => {
            let selector = arg_str(args, "selector");
            let text = arg_str(args, "text").ok_or_else(|| anyhow!("missing argument 'text'"))?;
            let clear = args.get("clear").and_then(|v| v.as_bool()).unwrap_or(false);
            let expr = TYPE_JS
                .replace("__SEL__", &js_opt_str(&selector))
                .replace("__CLEAR__", if clear { "true" } else { "false" });
            let v = s.eval_value(&expr).await?;
            if v.get("ok").and_then(|x| x.as_bool()) != Some(true) {
                bail!(
                    "{}",
                    v.get("error")
                        .and_then(|x| x.as_str())
                        .unwrap_or("no matching input element")
                );
            }
            s.cdp("Input.insertText", json!({"text": text})).await?;
            if args.get("press_enter").and_then(|v| v.as_bool()).unwrap_or(false) {
                s.press_key("Enter").await?;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
            let tag = v.get("tag").and_then(|x| x.as_str()).unwrap_or("element");
            let field = v.get("name").and_then(|x| x.as_str()).unwrap_or("");
            let field_desc = if field.is_empty() {
                tag.to_string()
            } else {
                format!("{} '{}'", tag, field)
            };
            Ok(format!(
                "typed {} character(s) into {}",
                text.chars().count(),
                field_desc
            ))
        }
        "browser_press" => {
            let key = arg_str(args, "key").ok_or_else(|| anyhow!("missing argument 'key'"))?;
            s.press_key(&key).await?;
            tokio::time::sleep(Duration::from_millis(200)).await;
            let _ = s.wait_ready(Duration::from_secs(5)).await;
            let snap = s.snapshot_text(1200).await.unwrap_or_default();
            Ok(format!("pressed '{}'\n{}", key, snap))
        }
        "browser_scroll" => {
            let direction = arg_str(args, "direction")
                .unwrap_or_else(|| "down".into())
                .to_lowercase();
            let amount = args.get("amount").and_then(|v| v.as_i64()).unwrap_or(600).abs();
            let action = match direction.as_str() {
                "up" => format!("window.scrollBy(0, -{})", amount),
                "top" => "window.scrollTo(0, 0)".into(),
                "bottom" => "window.scrollTo(0, document.documentElement.scrollHeight)".into(),
                _ => format!("window.scrollBy(0, {})", amount),
            };
            let expr = format!(
                "(function(){{ {}; return {{y: window.scrollY, height: document.documentElement.scrollHeight, viewport: window.innerHeight}}; }})()",
                action
            );
            let v = s.eval_value(&expr).await?;
            tokio::time::sleep(Duration::from_millis(200)).await;
            let y = v.get("y").and_then(|x| x.as_f64()).unwrap_or(0.0);
            let h = v.get("height").and_then(|x| x.as_f64()).unwrap_or(0.0);
            let vh = v.get("viewport").and_then(|x| x.as_f64()).unwrap_or(0.0);
            Ok(format!(
                "scrolled {}; scrollY={:.0}, pageHeight={:.0}, viewportHeight={:.0}",
                direction, y, h, vh
            ))
        }
        "browser_text" => {
            let selector = arg_str(args, "selector");
            let expr = match selector {
                Some(sel) => format!(
                    "(function(){{ const el = document.querySelector({}); return el ? (el.innerText || el.textContent || '') : ''; }})()",
                    js_str(&sel)
                ),
                None => "document.body ? document.body.innerText : ''".into(),
            };
            let text = s.eval_text(&expr).await?;
            let url = s.eval_text("location.href").await.unwrap_or_default();
            let title = s.eval_text("document.title").await.unwrap_or_default();
            let limit = args
                .get("max_chars")
                .and_then(|v| v.as_u64())
                .unwrap_or(ctx.max_output_chars as u64) as usize;
            let limit = limit.min(ctx.max_output_chars.saturating_mul(2));
            Ok(format!("URL: {}\nTitle: {}\n\n{}", url, title, truncate(&text, limit)))
        }
        "browser_eval" => {
            let expr = arg_str(args, "expression")
                .or_else(|| arg_str(args, "code"))
                .ok_or_else(|| anyhow!("missing argument 'expression'"))?;
            let v = s.eval_value(&expr).await?;
            let out = match v {
                Value::String(t) => t,
                Value::Null => "null".into(),
                other => serde_json::to_string_pretty(&other).unwrap_or_else(|_| other.to_string()),
            };
            Ok(truncate(&out, ctx.max_output_chars))
        }
        "browser_screenshot" => {
            let mut params = json!({"format": "png", "fromSurface": true});
            if args.get("full_page").and_then(|v| v.as_bool()).unwrap_or(false) {
                let m = s.cdp("Page.getLayoutMetrics", json!({})).await?;
                if let Some(cs) = m.get("cssContentSize") {
                    let w = cs.get("width").and_then(|v| v.as_f64()).unwrap_or(1280.0);
                    let h = cs.get("height").and_then(|v| v.as_f64()).unwrap_or(800.0);
                    params["clip"] = json!({"x": 0.0, "y": 0.0, "width": w, "height": h, "scale": 1.0});
                    params["captureBeyondViewport"] = json!(true);
                }
            }
            let res = s.cdp("Page.captureScreenshot", params).await?;
            let data = res
                .get("data")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("browser returned no screenshot data"))?;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(data)
                .map_err(|e| anyhow!("cannot decode screenshot: {}", e))?;
            let rel = arg_str(args, "path")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("screenshots/browser-{}.png", crate::db::new_id("shot")));
            let full = tools::resolve_path(&ctx.workspace, &rel)?;
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&full, &bytes)?;
            Ok(format!(
                "saved screenshot ({} bytes) to {}",
                bytes.len(),
                rel
            ))
        }
        "browser_wait" => {
            let selector = arg_str(args, "selector");
            let text = arg_str(args, "text");
            let timeout_ms = args
                .get("timeout_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(5000)
                .min(60_000);
            if selector.is_none() && text.is_none() {
                bail!("give a selector or text to wait for");
            }
            let cond = if let Some(sel) = &selector {
                format!("!!document.querySelector({})", js_str(sel))
            } else {
                format!(
                    "!!(document.body && document.body.innerText.includes({}))",
                    js_str(text.as_deref().unwrap_or(""))
                )
            };
            let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
            loop {
                let found = s
                    .eval_value(&cond)
                    .await
                    .ok()
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if found {
                    let what = if let Some(sel) = &selector {
                        format!("selector '{}'", sel)
                    } else {
                        format!("text '{}'", text.as_deref().unwrap_or(""))
                    };
                    return Ok(format!("found {} on page", what));
                }
                if tokio::time::Instant::now() >= deadline {
                    let what = if let Some(sel) = &selector {
                        format!("selector '{}'", sel)
                    } else {
                        format!("text '{}'", text.as_deref().unwrap_or(""))
                    };
                    bail!("timed out after {}ms waiting for {}", timeout_ms, what);
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
        "browser_console" => Ok(s.console_text().await),
        other => bail!("unknown browser tool '{}'", other),
    }
}

pub async fn execute(name: &str, args: &Value, ctx: &ToolContext) -> ToolResult {
    if name == "browser_close" {
        let slot = session_slot();
        let mut guard = slot.lock().await;
        let closed = if let Some(s) = guard.take() {
            close_session(s).await;
            true
        } else {
            false
        };
        return if closed {
            ToolResult::ok("browser session closed")
        } else {
            ToolResult::ok("no browser session was running")
        };
    }

    let slot = session_slot();
    let mut guard = slot.lock().await;
    if guard.is_none() {
        match launch(ctx).await {
            Ok(s) => *guard = Some(s),
            Err(e) => return ToolResult::fail(format!("browser launch failed: {}", e)),
        }
    }
    let s = match guard.as_mut() {
        Some(s) => s,
        None => return ToolResult::fail("browser session is not available"),
    };
    match dispatch(name, args, ctx, s).await {
        Ok(out) => ToolResult::ok(out),
        Err(e) => {
            let msg = e.to_string();
            let fatal = msg.starts_with("browser connection")
                || msg.starts_with("browser command")
                || msg.starts_with("browser error in");
            if fatal {
                if let Some(s) = guard.take() {
                    close_session(s).await;
                }
            }
            ToolResult::fail(msg)
        }
    }
}
