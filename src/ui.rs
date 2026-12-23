//! Terminal user interface: colors, banner, spinner and styled events.
use colored::Colorize;
use indicatif::{ProgressBar, ProgressStyle};
use serde_json::Value;
use std::sync::Mutex;
use std::time::Duration;

// ---------- Terminal setup ----------

#[cfg(windows)]
fn enable_vt(which: u32) {
    use windows_sys::Win32::System::Console::{GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_VIRTUAL_TERMINAL_PROCESSING};
    unsafe {
        let handle = GetStdHandle(which);
        let mut mode = 0u32;
        if GetConsoleMode(handle, &mut mode) != 0 {
            SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
        }
    }
}

/// Turn on ANSI color support in Windows consoles (PowerShell, cmd, Windows Terminal).
/// Call once at startup. On other platforms this does nothing.
pub fn init_terminal() {
    #[cfg(windows)]
    {
        enable_vt(windows_sys::Win32::System::Console::STD_OUTPUT_HANDLE);
        enable_vt(windows_sys::Win32::System::Console::STD_ERROR_HANDLE);
        // If the console still cannot process ANSI codes, drop colors to keep text clean.
        if !vt_enabled(windows_sys::Win32::System::Console::STD_OUTPUT_HANDLE) {
            colored::control::set_override(false);
        }
    }
}

#[cfg(windows)]
fn vt_enabled(which: u32) -> bool {
    use windows_sys::Win32::System::Console::{GetConsoleMode, GetStdHandle, ENABLE_VIRTUAL_TERMINAL_PROCESSING};
    unsafe {
        let handle = GetStdHandle(which);
        let mut mode = 0u32;
        GetConsoleMode(handle, &mut mode) != 0 && (mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0
    }
}

// ---------- Theme ----------

const TEAL: (u8, u8, u8) = (94, 234, 212);
const INDIGO: (u8, u8, u8) = (129, 140, 248);
const FUCHSIA: (u8, u8, u8) = (232, 121, 249);
const CORAL: (u8, u8, u8) = (255, 138, 101);
const GREEN: (u8, u8, u8) = (110, 231, 183);
const RED: (u8, u8, u8) = (248, 113, 113);
const YELLOW: (u8, u8, u8) = (253, 224, 71);
const GREY: (u8, u8, u8) = (148, 163, 184);

fn lerp(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> (u8, u8, u8) {
    (
        (a.0 as f32 + (b.0 as f32 - a.0 as f32) * t) as u8,
        (a.1 as f32 + (b.1 as f32 - a.1 as f32) * t) as u8,
        (a.2 as f32 + (b.2 as f32 - a.2 as f32) * t) as u8,
    )
}

fn gradient(i: usize, n: usize) -> (u8, u8, u8) {
    let t = if n <= 1 { 0.0 } else { i as f32 / (n - 1) as f32 };
    if t < 0.5 {
        lerp(TEAL, INDIGO, t * 2.0)
    } else {
        lerp(INDIGO, FUCHSIA, (t - 0.5) * 2.0)
    }
}

pub fn accent(text: &str) -> String {
    text.truecolor(TEAL.0, TEAL.1, TEAL.2).to_string()
}

pub fn coral(text: &str) -> String {
    text.truecolor(CORAL.0, CORAL.1, CORAL.2).bold().to_string()
}

pub fn ok(text: &str) -> String {
    text.truecolor(GREEN.0, GREEN.1, GREEN.2).to_string()
}

pub fn err(text: &str) -> String {
    text.truecolor(RED.0, RED.1, RED.2).to_string()
}

pub fn warn(text: &str) -> String {
    text.truecolor(YELLOW.0, YELLOW.1, YELLOW.2).to_string()
}

pub fn dim(text: &str) -> String {
    text.truecolor(GREY.0, GREY.1, GREY.2).to_string()
}

// ---------- Spinner ----------

static ACTIVE: Mutex<Option<ProgressBar>> = Mutex::new(None);

/// A "thinking" spinner shown while the model is called.
pub struct Spinner {
    pb: ProgressBar,
}

impl Spinner {
    pub fn start(msg: &str) -> Self {
        let pb = ProgressBar::new_spinner();
        let style = ProgressStyle::with_template("{spinner:.magenta} {msg} {elapsed:.dim}")
            .unwrap_or_else(|_| ProgressStyle::default_spinner())
            .tick_chars("✢✳✶✻✽✻✶✳");
        pb.set_style(style);
        pb.set_message(format!("{} {}", msg.truecolor(FUCHSIA.0, FUCHSIA.1, FUCHSIA.2).bold(), dim("…")));
        pb.enable_steady_tick(Duration::from_millis(90));
        if let Ok(mut g) = ACTIVE.lock() {
            *g = Some(pb.clone());
        }
        Self { pb }
    }
}

/// Update the text next to the active spinner (for example, the model being tried).
pub fn set_spinner_message(msg: &str) {
    if let Ok(g) = ACTIVE.lock() {
        if let Some(pb) = g.as_ref() {
            pb.set_message(format!("{} {}", msg.truecolor(FUCHSIA.0, FUCHSIA.1, FUCHSIA.2).bold(), dim("…")));
        }
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        self.pb.finish_and_clear();
        if let Ok(mut g) = ACTIVE.lock() {
            *g = None;
        }
    }
}

/// Print text without breaking the spinner line.
fn out(text: &str) {
    let g = ACTIVE.lock().ok();
    let pb = g.as_ref().and_then(|inner| inner.as_ref()).cloned();
    match pb {
        Some(pb) => pb.suspend(|| println!("{}", text)),
        None => println!("{}", text),
    }
}

// ---------- Banner ----------

const LOGO: [&str; 6] = [
    r" ███████╗██╗   ██╗ ██████╗ ",
    r" ██╔════╝██║   ██║██╔═══██╗",
    r" █████╗  ██║   ██║██║   ██║",
    r" ██╔══╝  ╚██╗ ██╔╝██║   ██║",
    r" ███████╗ ╚████╔╝ ╚██████╔╝",
    r" ╚══════╝  ╚═══╝   ╚═════╝ ",
];

fn rule(width: usize, label: Option<&str>) -> String {
    let mut line = String::new();
    for i in 0..width {
        let (r, g, b) = gradient(i, width);
        match label {
            Some(l) if i >= 2 && i < 2 + l.chars().count() => line.push_str(&l.chars().nth(i - 2).unwrap().to_string().truecolor(r, g, b).to_string()),
            _ => line.push_str(&"─".truecolor(r, g, b).to_string()),
        }
    }
    line
}

/// Big welcome banner for interactive chat.
pub fn banner(provider: &str, mode: &str, models: &str, workspace: &str) {
    println!();
    for (i, line) in LOGO.iter().enumerate() {
        let (r, g, b) = gradient(i, LOGO.len());
        println!("{}", line.truecolor(r, g, b).bold());
    }
    println!("  {}  {}", accent("◆").bold(), dim("self-improving AI agent"));
    println!("  {}", rule(60, Some(" status ")));
    out_plain(format!("  {} {}", dim("provider "), provider.truecolor(TEAL.0, TEAL.1, TEAL.2).bold()));
    if !mode.is_empty() {
        out_plain(format!(
            "  {} {}",
            dim("mode     "),
            if mode == "free" { ok("free models only") } else { warn("paid + free mix") }
        ));
    }
    if !models.is_empty() {
        out_plain(format!("  {} {}", dim("models   "), dim(models)));
    }
    out_plain(format!("  {} {}", dim("workspace"), dim(workspace)));
    println!("  {}", rule(60, Some("")));
    println!();
}

fn out_plain(s: String) {
    println!("{}", s);
}

/// Compact header for one-shot runs.
pub fn header(provider: &str, mode: &str, models: &str) {
    println!();
    println!("  {} {}", coral("⏺ EVO"), dim("· self-improving AI agent"));
    if !mode.is_empty() {
        println!(
            "  {} {} {}",
            dim("route   "),
            accent(provider),
            dim(&format!("(mode={})", mode))
        );
    } else {
        println!("  {} {}", dim("route   "), accent(provider));
    }
    if !models.is_empty() {
        println!("  {} {}", dim("models  "), dim(models));
    }
    println!("  {}", rule(60, None));
    println!();
}

/// Styled chat input prompt.
pub fn print_prompt() {
    print!("{} ", coral("❯"));
    use std::io::Write;
    let _ = std::io::stdout().flush();
}

pub fn help() {
    println!("  {}", dim("Commands"));
    println!("    {} {}", accent("/yes  "), dim("toggle auto-approve for tools"));
    println!("    {} {}", accent("/help "), dim("show this help"));
    println!("    {} {}", accent("/clear"), dim("clear the screen"));
    println!("    {} {}", accent("/exit "), dim("quit EVO (also /quit)"));
    println!("  {}", dim("Tip: give a clear objective. EVO plans, uses tools, verifies and learns."));
}

/// Print the final answer of a task in a soft panel.
pub fn answer(text: &str, verified: bool, secs: f64, task_id: &str) {
    println!();
    let bar = "│ ".truecolor(INDIGO.0, INDIGO.1, INDIGO.2).to_string();
    for line in text.trim_end().lines() {
        println!("  {}{}", bar, line);
    }
    println!();
    let badge = if verified { ok("✔ verified") } else { warn("⚠ unverified") };
    println!(
        "  {} {}  {}  {}",
        badge,
        dim("·"),
        dim(&format!("{:.1}s", secs)),
        dim(&format!("· task {}", task_id))
    );
    println!();
}

// ---------- Event rendering ----------

fn short(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max).collect();
        out.push('…');
        out
    }
}

fn one_line(s: &str, max: usize) -> String {
    short(&s.replace('\n', " ⏎ "), max)
}

pub fn event(event: &str, payload: &Value) {
    let text = |key: &str| payload.get(key).and_then(|v| v.as_str()).unwrap_or("").to_string();
    match event {
        "task.started" => {
            out(&format!(
                "  {} {}  {}",
                coral("⏺"),
                "task".bold(),
                dim(&short(&text("objective"), 80))
            ));
        }
        "plan.generated" => {
            if let Some(steps) = payload.get("steps").and_then(|v| v.as_array()) {
                out(&format!("  {} {}", accent("#").bold(), "plan".bold()));
                for (i, s) in steps.iter().enumerate() {
                    if let Some(s) = s.as_str() {
                        out(&format!("    {} {}", dim(&format!("{}.", i + 1)), short(s, 100)));
                    }
                }
            }
        }
        "step.started" => {
            let step = payload.get("step").and_then(|v| v.as_u64()).unwrap_or(0);
            let max = payload.get("max_steps").and_then(|v| v.as_u64()).unwrap_or(0);
            out(&format!(
                "  {} {}",
                dim("──"),
                dim(&format!("step {}/{}", step, max))
            ));
        }
        "tool.requested" => {
            let summary = text("summary");
            let detail = if summary.is_empty() { short(&text("arguments"), 100) } else { short(&summary, 120) };
            out(&format!(
                "  {} {}{}",
                coral("⏺"),
                text("tool").bold(),
                dim(&format!("({})", detail))
            ));
        }
        "tool.started" => {}
        "tool.completed" | "tool.failed" | "tool.denied" => {
            let ms = payload.get("duration_ms").and_then(|v| v.as_u64());
            let head = if event == "tool.completed" {
                ok("✔ done")
            } else if event == "tool.denied" {
                warn("⊘ denied")
            } else {
                err("✘ failed")
            };
            let extra = if event == "tool.denied" {
                text("reason")
            } else {
                text("output")
            };
            let mut tail = String::new();
            if let Some(ms) = ms {
                tail.push_str(&format!(" · {}ms", ms));
            }
            if !extra.is_empty() {
                tail.push_str(&format!(" · {}", one_line(&extra, 100)));
            }
            out(&format!("  {} {} {}", dim("⎿"), head, dim(tail.trim_start_matches(" · "))));
        }
        "verification.completed" => {
            let verified = payload.get("verified").and_then(|v| v.as_bool()).unwrap_or(false);
            let notes = text("notes");
            let line = if verified {
                format!("  {} {}", ok("✔"), ok("verified"))
            } else {
                format!("  {} {}", warn("⚠"), warn("unverified"))
            };
            if notes.is_empty() {
                out(&line);
            } else {
                out(&format!("{} {}", line, dim(&format!("· {}", one_line(&notes, 100)))));
            }
        }
        "evolution.proposed" => {}
        "evolution.completed" => {
            let n = payload.get("count").and_then(|v| v.as_u64()).unwrap_or(0);
            if n > 0 {
                let ids = payload
                    .get("proposals")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|v| v.as_str()).take(2).collect::<Vec<_>>().join(", "))
                    .unwrap_or_default();
                let more = if n > 2 { " …" } else { "" };
                out(&format!(
                    "  {} {} {}",
                    accent("◆").bold(),
                    "evolution".truecolor(FUCHSIA.0, FUCHSIA.1, FUCHSIA.2).to_string(),
                    dim(&format!("{} proposal{} · {}{}", n, if n == 1 { "" } else { "s" }, ids, more))
                ));
            }
        }
        "task.completed" => {
            out(&format!("  {} {}", ok("✔"), ok("task completed")));
        }
        "task.paused" => {
            let reason = text("reason");
            out(&format!(
                "  {} {} {}",
                warn("⏸"),
                warn("paused"),
                dim(&if reason.is_empty() { text("status") } else { reason })
            ));
        }
        "task.resumed" => {
            out(&format!("  {} {}", accent("▶"), "resumed".bold()));
        }
        "mcp.connected" => {
            let servers = payload
                .get("servers")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(", "))
                .unwrap_or_default();
            out(&format!("  {} {} {}", accent("⚡"), "MCP".bold(), dim(&servers)));
        }
        "subagent.started" => {
            out(&format!(
                "  {} {} {}",
                accent("↳"),
                "subagent".bold(),
                dim(&one_line(&text("objective"), 80))
            ));
        }
        "subagent.completed" => {
            out(&format!(
                "  {} {} {}",
                ok("↳"),
                dim(&format!("subagent task {}", text("subagent_task"))),
                if payload.get("verified").and_then(|v| v.as_bool()).unwrap_or(false) { ok("verified") } else { warn("unverified") }
            ));
        }
        "postgres.synced" => {
            let rows = payload.get("rows").map(|v| v.to_string()).unwrap_or_else(|| "?".into());
            out(&format!("  {} {}", dim("↔"), dim(&format!("postgres synced · {} rows", rows.replace('"', "")))));
        }
        "verification.started" | "reflection.started" | "step.completed" => {}
        "memory.index_failed" | "postgres.sync_failed" | "task.failed" | "subagent.failed" => {
            out(&format!("  {} {}", err("⚠"), dim(&format!("{}: {}", event, one_line(&text("error"), 120)))));
        }
        _ => {
            out(&format!("  {} {}", dim("·"), dim(&format!("{} {}", event, one_line(&payload.to_string(), 100)))));
        }
    }
}
