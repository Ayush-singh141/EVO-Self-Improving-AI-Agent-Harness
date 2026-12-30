//! Terminal user interface: colors, banner, spinner and styled events.
use colored::Colorize;
use indicatif::{ProgressBar, ProgressStyle};
use serde_json::Value;
use std::io::IsTerminal;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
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

fn mix(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> (u8, u8, u8) {
    let t = t.clamp(0.0, 1.0);
    (
        (a.0 as f32 + (b.0 as f32 - a.0 as f32) * t) as u8,
        (a.1 as f32 + (b.1 as f32 - a.1 as f32) * t) as u8,
        (a.2 as f32 + (b.2 as f32 - a.2 as f32) * t) as u8,
    )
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

// ---------- Quantum glow helpers ----------

// ---------- ASCII art ----------

const ART: [&str; 6] = [
    "  ███████╗██╗   ██╗ ██████╗ ",
    "  ██╔════╝██║   ██║██╔═══██╗",
    "  █████╗  ██║   ██║██║   ██║",
    "  ██╔══╝  ╚██╗ ██╔╝██║   ██║",
    "  ███████╗ ╚████╔╝ ╚██████╔╝",
    "  ╚══════╝  ╚═══╝   ╚═════╝ ",
];

/// Art rows with the tagline set to the right of the letters.
fn art_lines() -> Vec<String> {
    let width = ART.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    let col = width + 4;
    ART.iter()
        .enumerate()
        .map(|(r, line)| {
            let mut s = line.to_string();
            if r == 2 || r == 3 {
                let pad = col.saturating_sub(line.chars().count());
                s.push_str(&" ".repeat(pad));
                if r == 2 {
                    s.push_str("✦ self-improving");
                } else {
                    s.push_str("  AI agent");
                }
            }
            s
        })
        .collect()
}

/// Color the art with a teal → indigo → fuchsia wash.
/// `pos` is the position of a bright light packet; it runs diagonally while it sweeps.
fn render_art(lines: &[String], pos: f32) -> Vec<String> {
    let rows = lines.len().max(2);
    let maxw = lines.iter().map(|l| l.chars().count()).max().unwrap_or(1).max(1);
    lines
        .iter()
        .enumerate()
        .map(|(r, line)| {
            let mut out = String::new();
            for (i, ch) in line.chars().enumerate() {
                if ch == ' ' {
                    out.push(' ');
                    continue;
                }
                let t = (r as f32 / (rows - 1) as f32) * 0.65 + (i as f32 / maxw as f32) * 0.35;
                let base = if t < 0.5 {
                    mix(TEAL, INDIGO, t * 2.0)
                } else {
                    mix(INDIGO, FUCHSIA, (t - 0.5) * 2.0)
                };
                let d = (i as f32 - pos + r as f32 * 1.4) / 4.0;
                let amp = (-(d * d)).exp() * 0.9;
                let (cr, cg, cb) = mix(base, (240, 255, 252), amp);
                out.push_str(&ch.to_string().truecolor(cr, cg, cb).bold().to_string());
            }
            out
        })
        .collect()
}

/// Print the banner art. On a real console a light packet sweeps across it once.
fn print_art() {
    use std::io::Write;
    let lines = art_lines();
    if !std::io::stdout().is_terminal() {
        for l in render_art(&lines, -999.0) {
            println!("{}", l);
        }
        return;
    }
    let maxw = lines.iter().map(|l| l.chars().count()).max().unwrap_or(1) as f32;
    let frames = 20;
    let mut last = 0usize;
    for f in 0..=frames {
        let pos = -6.0 + (maxw + 14.0) * (f as f32 / frames as f32);
        let rendered = render_art(&lines, pos);
        let mut buf = String::new();
        if last > 0 {
            buf.push_str(&format!("\x1b[{}A", last));
        }
        for l in &rendered {
            buf.push_str("\r\x1b[2K");
            buf.push_str(l);
            buf.push_str("\r\n");
        }
        last = rendered.len();
        print!("{}", buf);
        let _ = std::io::stdout().flush();
        std::thread::sleep(Duration::from_millis(16));
    }
}

/// Text colored along the same teal → indigo → fuchsia wash.
fn gradient_text(text: &str) -> String {
    let n = text.chars().count().max(2);
    let mut out = String::new();
    for (i, ch) in text.chars().enumerate() {
        let t = i as f32 / (n - 1) as f32;
        let (r, g, b) = if t < 0.5 {
            mix(TEAL, INDIGO, t * 2.0)
        } else {
            mix(INDIGO, FUCHSIA, (t - 0.5) * 2.0)
        };
        out.push_str(&ch.to_string().truecolor(r, g, b).to_string());
    }
    out
}

// ---------- Spinner ----------

static ACTIVE: Mutex<Option<ProgressBar>> = Mutex::new(None);
static SPIN_MSG: Mutex<String> = Mutex::new(String::new());

/// Shimmering "thinking" text. A bright packet moves along the word.
/// Over time the packet spreads and calms, like a wave losing coherence.
fn spin_text(msg: &str, secs: f32) -> String {
    let chars: Vec<char> = msg.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    let n = chars.len() as f32;
    let spread = 1.1 + (secs * 0.4).min(3.5);
    let travel = n + spread * 2.0;
    let centre = (secs * 5.0) % travel - spread;
    let calm = (1.0 - secs / 18.0).max(0.45);
    let mut out = String::new();
    for (i, ch) in chars.iter().enumerate() {
        let d = (i as f32 - centre) / spread;
        let amp = (-(d * d)).exp() * calm;
        let (r, g, b) = mix((120, 132, 176), (196, 252, 255), amp);
        out.push_str(&ch.to_string().truecolor(r, g, b).to_string());
    }
    out
}

/// A "thinking" spinner shown while the model is called.
pub struct Spinner {
    pb: ProgressBar,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Spinner {
    pub fn start(msg: &str) -> Self {
        let pb = ProgressBar::new_spinner();
        let style = ProgressStyle::with_template("{spinner:.cyan} {msg} {elapsed:.dim}")
            .unwrap_or_else(|_| ProgressStyle::default_spinner())
            .tick_chars("✢✳✶✻✽✻✶✳");
        pb.set_style(style);
        pb.set_message(spin_text(msg, 0.0));
        pb.enable_steady_tick(Duration::from_millis(80));
        if let Ok(mut g) = SPIN_MSG.lock() {
            *g = msg.to_string();
        }
        if let Ok(mut g) = ACTIVE.lock() {
            *g = Some(pb.clone());
        }
        let stop = Arc::new(AtomicBool::new(false));
        let stop_t = stop.clone();
        let pb_t = pb.clone();
        let handle = std::thread::spawn(move || {
            let start = std::time::Instant::now();
            while !stop_t.load(Ordering::Relaxed) {
                let msg = SPIN_MSG.lock().map(|m| m.clone()).unwrap_or_default();
                pb_t.set_message(spin_text(&msg, start.elapsed().as_secs_f32()));
                std::thread::sleep(Duration::from_millis(65));
            }
        });
        Self { pb, stop, handle: Some(handle) }
    }
}

/// Update the text next to the active spinner (for example, the model being tried).
pub fn set_spinner_message(msg: &str) {
    let msg = if crate::cancel::esc_active() && !msg.contains("Esc to cancel") {
        format!("{} · Esc to cancel", msg)
    } else {
        msg.to_string()
    };
    if let Ok(mut g) = SPIN_MSG.lock() {
        *g = msg.clone();
    }
    if let Ok(g) = ACTIVE.lock() {
        if let Some(pb) = g.as_ref() {
            pb.set_message(spin_text(&msg, 0.0));
        }
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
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

fn info_row(label: &str, value: &str) -> String {
    format!("  {}  {}", dim(&format!("{:<10}", label)), value)
}

fn mode_mark(provider: &str, mode: &str) -> String {
    if mode.is_empty() {
        accent(provider)
    } else if mode == "free" {
        format!("{}  {}  {}", accent(provider), dim("·"), ok("free models"))
    } else {
        format!("{}  {}  {}", accent(provider), dim("·"), warn("paid + free mix"))
    }
}

/// Colored background label, like a small status pill.
fn pill(text: &str, bg: (u8, u8, u8)) -> String {
    format!(
        "\x1b[48;2;{};{};{}m\x1b[38;2;17;24;39m\x1b[1m {} \x1b[0m",
        bg.0, bg.1, bg.2, text
    )
}

/// Welcome banner for interactive chat.
pub fn banner(provider: &str, mode: &str, models: &str, workspace: &str) {
    println!();
    print_art();
    println!("  {}", gradient_text("↻ act · verify · learn · evolve — each run refines the next"));
    println!();
    println!("{}", info_row("provider", &mode_mark(provider, mode)));
    if !models.is_empty() {
        println!("{}", info_row("models", &dim(models)));
    }
    println!("{}", info_row("workspace", &dim(workspace)));
}

/// Header for one-shot runs.
pub fn header(provider: &str, mode: &str, models: &str) {
    println!();
    print_art();
    println!("  {}", gradient_text("↻ act · verify · learn · evolve — each run refines the next"));
    println!();
    println!("{}", info_row("provider", &mode_mark(provider, mode)));
    if !models.is_empty() {
        println!("{}", info_row("models", &dim(models)));
    }
    println!();
}

/// Header shown when an interactive chat session starts.
pub fn chat_header(session: &str, auto_approve: bool, resume: Option<(usize, usize, String)>) {
    let state = if auto_approve {
        pill("auto-approve on", GREEN)
    } else {
        pill("auto-approve off", GREY)
    };
    println!(
        "{}",
        info_row("session", &format!("{}  {}  {}", accent(session), dim("·"), state))
    );
    if let Some((completed, unfinished, title)) = resume {
        let turn_text = if unfinished > 0 {
            format!(
                "{} completed · {} unfinished",
                completed,
                unfinished
            )
        } else {
            format!("{} turns", completed)
        };
        println!(
            "{}",
            info_row(
                "resumed",
                &format!("{}  {}", ok(&turn_text), dim(&format!("· {}", short(&title, 40))))
            )
        );
    }
    let cmd_items = [
        accent("/help"),
        accent("/continue"),
        accent("/plan"),
        accent("/diff"),
        accent("/undo"),
        accent("/change-provider"),
        accent("/models"),
        accent("/status"),
        accent("/exit"),
    ];
    println!(
        "{}",
        info_row("commands", &cmd_items.join(&dim(" · ")))
    );
    println!();
}

/// Slash commands shown by /help and the live suggestion list.
pub const COMMANDS: &[(&str, &str)] = &[
    ("/yes", "toggle auto-approve for tools"),
    ("/continue", "resume the latest paused, failed or cancelled task in this session"),
    ("/plan", "show the latest task's plan and step statuses"),
    ("/diff", "show workspace changes made by the latest task"),
    ("/undo", "restore the workspace to before the latest task's edits"),
    ("/status", "show provider, workspace, permissions and session status"),
    ("/cost", "show token usage per provider (today and all time)"),
    ("/compact", "summarize earlier chat history to free context"),
    ("/change-provider", "switch provider and API key"),
    ("/models", "list and switch models for the current provider"),
    ("/effort", "set thinking effort for the current model"),
    ("/usage", "show configuration and provider usage"),
    ("/help", "show this help"),
    ("/clear", "clear the screen and chat history"),
    ("/exit", "quit EVO (also /quit)"),
];

/// Styled chat input prompt.
pub fn print_prompt() {
    print!("{} ", accent("❯").bold());
    use std::io::Write;
    let _ = std::io::stdout().flush();
}

pub fn help() {
    println!();
    println!("  {}", accent("✻ commands").bold());
    for (cmd, desc) in COMMANDS {
        println!("  {}  {}", accent(&format!("{:<17}", cmd)), dim(desc));
    }
    println!("  {}  {}", accent(&format!("{:<17}", "/quit")), dim("quit EVO (also /exit)"));
    println!();
    println!("  {}", dim("Tip: give a clear objective. EVO plans, uses tools, verifies and learns."));
}

// ---------- Interactive chat input with slash suggestions ----------

const SUGGEST_LIMIT: usize = 14;

fn slash_matches(buf: &str) -> Vec<(&'static str, &'static str)> {
    if !buf.starts_with('/') || buf.contains(' ') {
        return Vec::new();
    }
    COMMANDS
        .iter()
        .filter(|(cmd, _)| cmd.starts_with(buf) || (buf == "/q" && *cmd == "/exit"))
        .copied()
        .take(SUGGEST_LIMIT)
        .collect()
}

fn console_width() -> usize {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{GetConsoleScreenBufferInfo, GetStdHandle};
        unsafe {
            let handle = GetStdHandle((-11i32) as u32);
            let mut info: windows_sys::Win32::System::Console::CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
            if GetConsoleScreenBufferInfo(handle, &mut info) != 0 {
                let w = (info.srWindow.Right - info.srWindow.Left + 1) as usize;
                if w > 0 {
                    return w;
                }
            }
            80
        }
    }
    #[cfg(not(windows))]
    {
        80
    }
}

fn fit_line(cmd: &str, desc: &str, width: usize) -> String {
    let head = format!("  {:<17} ", cmd);
    let room = width.saturating_sub(head.chars().count() + 1);
    let text: String = desc.chars().take(room).collect();
    format!("{}{}", head, text)
}

const PLACEHOLDER: &str = "ask anything · / for commands";

/// Cursor row (0-indexed relative to the prompt's starting row) after printing `printed_cols` characters.
/// On VT terminals, printing the exact `width`-th column keeps the cursor on the same row in pending-wrap.
fn prompt_cursor_row(printed_cols: usize, width: usize) -> usize {
    printed_cols.saturating_sub(1) / width.max(1)
}

fn draw_input(prompt: &str, buf: &[char], sugg: &[(&str, &str)], sel: Option<usize>, prev_row: &mut usize) {
    use std::io::Write;
    let width = console_width().max(20);
    let mut out = String::from("\r");
    if *prev_row > 0 {
        out.push_str(&format!("\x1b[{}A", *prev_row));
    }
    out.push_str("\x1b[J");
    out.push_str(prompt);
    let printed_len = if buf.is_empty() {
        out.push_str(&dim(PLACEHOLDER));
        2 + PLACEHOLDER.chars().count()
    } else {
        for ch in buf {
            out.push(*ch);
        }
        2 + buf.len()
    };
    let text_len = 2 + buf.len();
    for (i, (cmd, desc)) in sugg.iter().enumerate() {
        out.push_str("\r\n");
        let line = fit_line(cmd, desc, width);
        let active = sel.map(|s| s == i).unwrap_or(i == 0);
        if active {
            out.push_str(&format!("\x1b[1m{}\x1b[0m", accent(&line)));
        } else {
            out.push_str(&dim(&line));
        }
    }
    if !sugg.is_empty() {
        out.push_str(&format!("\x1b[{}A", sugg.len()));
        let col = if text_len % width == 0 { width - 1 } else { text_len % width };
        out.push('\r');
        if col > 0 {
            out.push_str(&format!("\x1b[{}C", col));
        }
    }
    *prev_row = prompt_cursor_row(printed_len, width);
    print!("{}", out);
    let _ = std::io::stdout().flush();
}

fn finish_input(prompt: &str, buf: &[char], prev_row: usize) {
    use std::io::Write;
    let mut out = String::from("\r");
    if prev_row > 0 {
        out.push_str(&format!("\x1b[{}A", prev_row));
    }
    out.push_str("\x1b[J");
    out.push_str(prompt);
    for ch in buf {
        out.push(*ch);
    }
    out.push('\n');
    print!("{}", out);
    let _ = std::io::stdout().flush();
}

#[cfg(windows)]
extern "C" {
    fn _getwch() -> u16;
}

#[cfg(windows)]
fn console_input() -> bool {
    use windows_sys::Win32::System::Console::{GetConsoleMode, GetStdHandle};
    unsafe {
        let handle = GetStdHandle((-10i32) as u32);
        let mut mode = 0u32;
        GetConsoleMode(handle, &mut mode) != 0
    }
}

#[cfg(not(windows))]
fn console_input() -> bool {
    false
}

#[cfg(windows)]
fn next_key() -> u16 {
    unsafe { _getwch() }
}

// ---------- Prompt history (Up/Down keys) ----------

const HISTORY_MAX: usize = 500;

static HISTORY: Mutex<Vec<String>> = Mutex::new(Vec::new());
static HISTORY_FILE: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

/// Load saved prompts from disk when a chat starts.
pub fn load_history(path: &std::path::Path) {
    let entries: Vec<String> = std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    let skip = entries.len().saturating_sub(HISTORY_MAX);
    if let Ok(mut h) = HISTORY.lock() {
        *h = entries[skip..].to_vec();
    }
    if let Ok(mut f) = HISTORY_FILE.lock() {
        *f = Some(path.to_path_buf());
    }
}

fn history_snapshot() -> Vec<String> {
    HISTORY.lock().map(|h| h.clone()).unwrap_or_default()
}

/// Save one submitted prompt or slash command for Up/Down recall.
pub fn record_history(entry: &str) {
    let line = entry.replace(['\r', '\n'], " ").trim().to_string();
    if line.is_empty() {
        return;
    }
    if let Ok(mut h) = HISTORY.lock() {
        if h.last().map(|l| l == &line).unwrap_or(false) {
            return;
        }
        h.push(line.clone());
        if h.len() > HISTORY_MAX {
            let drop = h.len() - HISTORY_MAX;
            h.drain(0..drop);
        }
    }
    if let Ok(f) = HISTORY_FILE.lock() {
        if let Some(path) = f.as_ref() {
            use std::io::Write;
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                let _ = writeln!(file, "{}", line);
            }
        }
    }
}

/// Read one chat line. On a real Windows console the input is edited in place,
/// typing `/` shows the matching slash commands below the prompt, and Up/Down
/// browse previous prompts and slash commands.
/// Returns Ok(None) on Ctrl+C or end of input.
pub fn read_chat_input() -> std::io::Result<Option<String>> {
    let prompt = format!("{} ", accent("❯").bold());
    if !console_input() {
        print_prompt();
        let mut line = String::new();
        let n = std::io::stdin().read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim().to_string();
        record_history(&trimmed);
        return Ok(Some(trimmed));
    }
    #[cfg(windows)]
    {
        use std::io::Write;
        let mut buf: Vec<char> = Vec::new();
        let mut sel: Option<usize> = None;
        let mut sugg = slash_matches("");
        // Prompt history state: None = editing the current line.
        let mut hist_pos: Option<usize> = None;
        let mut draft: Vec<char> = Vec::new();
        let mut hist_browse = false;
        let mut prev_row: usize = 0;
        draw_input(&prompt, &buf, &sugg, sel, &mut prev_row);
        loop {
            let w = next_key();
            if w == 0xE0 || w == 0x00 {
                let code = next_key();
                match code as u8 {
                    b'H' => {
                        if !hist_browse && !sugg.is_empty() {
                            let n = sugg.len();
                            sel = Some(match sel {
                                Some(s) if s > 0 => s - 1,
                                Some(_) => n - 1,
                                None => n - 1,
                            });
                        } else {
                            let hist = history_snapshot();
                            if !hist.is_empty() {
                                match hist_pos {
                                    None => {
                                        draft = buf.clone();
                                        hist_pos = Some(hist.len() - 1);
                                    }
                                    Some(i) if i > 0 => hist_pos = Some(i - 1),
                                    Some(_) => {}
                                }
                                if let Some(i) = hist_pos {
                                    buf = hist[i].chars().collect();
                                    sugg = slash_matches(&buf.iter().collect::<String>());
                                    sel = None;
                                    hist_browse = true;
                                }
                            }
                        }
                    }
                    b'P' => {
                        if !hist_browse && !sugg.is_empty() {
                            let n = sugg.len();
                            sel = Some(match sel {
                                Some(s) if s + 1 < n => s + 1,
                                _ => 0,
                            });
                        } else if let Some(i) = hist_pos {
                            let hist = history_snapshot();
                            if i + 1 < hist.len() {
                                hist_pos = Some(i + 1);
                                buf = hist[i + 1].chars().collect();
                            } else {
                                hist_pos = None;
                                buf = draft.clone();
                            }
                            sugg = slash_matches(&buf.iter().collect::<String>());
                            sel = None;
                            hist_browse = hist_pos.is_some();
                        }
                    }
                    _ => {}
                }
                draw_input(&prompt, &buf, &sugg, sel, &mut prev_row);
                continue;
            }
            if (0xD800..0xDC00).contains(&w) {
                let low = next_key();
                if let Some(ch) = char::decode_utf16([w, low]).next().and_then(|r| r.ok()) {
                    buf.push(ch);
                }
                hist_pos = None;
                hist_browse = false;
                sugg = slash_matches(&buf.iter().collect::<String>());
                sel = None;
                draw_input(&prompt, &buf, &sugg, sel, &mut prev_row);
                continue;
            }
            match w {
                0x0D => {
                    let text: String = buf.iter().collect();
                    let trimmed = text.trim().to_string();
                    // If the line is a partial slash command, complete it first.
                    if sel.is_some() || (trimmed.starts_with('/') && !COMMANDS.iter().any(|(c, _)| *c == trimmed) && !sugg.is_empty()) {
                        let pick = sugg.get(sel.unwrap_or(0));
                        if let Some((cmd, _)) = pick {
                            if trimmed != *cmd && !trimmed.contains(' ') {
                                buf = cmd.chars().collect();
                                sugg = slash_matches(cmd);
                                sel = None;
                                hist_pos = None;
                                hist_browse = false;
                                draw_input(&prompt, &buf, &sugg, sel, &mut prev_row);
                                continue;
                            }
                        }
                    }
                    finish_input(&prompt, &buf, prev_row);
                    let _ = std::io::stdout().flush();
                    record_history(&trimmed);
                    return Ok(Some(trimmed));
                }
                0x08 => {
                    if buf.pop().is_some() {
                        hist_pos = None;
                        hist_browse = false;
                        sugg = slash_matches(&buf.iter().collect::<String>());
                        sel = None;
                        draw_input(&prompt, &buf, &sugg, sel, &mut prev_row);
                    }
                }
                0x09 => {
                    if let Some((cmd, _)) = sugg.get(sel.unwrap_or(0)) {
                        buf = cmd.chars().collect();
                        sugg = slash_matches(cmd);
                        sel = None;
                        hist_pos = None;
                        hist_browse = false;
                        draw_input(&prompt, &buf, &sugg, sel, &mut prev_row);
                    }
                }
                0x03 => {
                    finish_input(&prompt, &buf, prev_row);
                    return Ok(None);
                }
                0x1B => {}
                c if c >= 0x20 => {
                    if let Some(ch) = char::from_u32(c as u32) {
                        buf.push(ch);
                        hist_pos = None;
                        hist_browse = false;
                        sugg = slash_matches(&buf.iter().collect::<String>());
                        sel = None;
                        draw_input(&prompt, &buf, &sugg, sel, &mut prev_row);
                    }
                }
                _ => {}
            }
        }
    }
    #[cfg(not(windows))]
    {
        unreachable!()
    }
}

/// Print the final answer of a task, Claude Code style.
pub fn answer(text: &str, verified: bool, secs: f64, task_id: &str) {
    println!();
    for line in text.trim_end().lines() {
        println!("  {}", line);
    }
    println!();
    let badge = if verified { pill("✔ verified", GREEN) } else { pill("⚠ unverified", YELLOW) };
    println!(
        "  {}  {}",
        badge,
        dim(&format!("{:.1}s · task {}", secs, task_id))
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
        // The final answer panel shows the verification badge once.
        "verification.completed" | "evolution.proposed" => {}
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
        "plan.updated" => {
            if let Some(steps) = payload.get("steps").and_then(|v| v.as_array()) {
                out(&format!("  {} {}", accent("#").bold(), "plan updated".bold()));
                for s in steps.iter().take(12) {
                    let desc = s.get("description").and_then(|v| v.as_str()).unwrap_or("");
                    let status = s.get("status").and_then(|v| v.as_str()).unwrap_or("pending");
                    let mark = match status {
                        "completed" => ok("✔"),
                        "in_progress" => warn("▸"),
                        _ => dim("○"),
                    };
                    out(&format!("    {} {} {}", mark, dim(&format!("[{}]", status)), short(desc, 100)));
                }
            }
        }
        "build.started" => {
            out(&format!(
                "  {} {} {}",
                accent("⚙"),
                "check".bold(),
                dim(&short(&text("command"), 100))
            ));
        }
        "build.completed" => {
            let ok_build = payload.get("success").and_then(|v| v.as_bool()).unwrap_or(false);
            let diag = text("diagnostics");
            let status = if ok_build { ok("passed") } else { err("failed") };
            if diag.trim().is_empty() {
                out(&format!("  {} {} {}", dim("⎿"), status, dim(&text("command"))));
            } else {
                out(&format!(
                    "  {} {} {}",
                    dim("⎿"),
                    status,
                    dim(&format!("{} · {}", short(&text("command"), 60), one_line(&diag, 120)))
                ));
            }
        }
        "checkpoint.restored" => {
            out(&format!(
                "  {} {} {}",
                warn("↺"),
                warn("workspace restored"),
                dim(&one_line(&text("summary"), 100))
            ));
        }
        "task.completed" => {
            out(&format!("  {} {}", ok("✔"), ok("task completed")));
            let hint = text("undo_hint");
            if !hint.is_empty() {
                out(&format!("  {} {}", warn("↺"), dim(&short(&hint, 180))));
            }
            let restored = text("checkpoint_restored");
            if !restored.is_empty() {
                out(&format!("  {} {}", warn("↺"), dim(&short(&restored, 160))));
            }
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
        "task.cancelled" => {
            let reason = text("reason");
            out(&format!(
                "  {} {} {}",
                warn("⏹"),
                warn("cancelled"),
                dim(&if reason.is_empty() { "cancelled by user (Esc)".to_string() } else { reason })
            ));
            let hint = text("resume_hint");
            if !hint.is_empty() {
                out(&format!("  {} {}", dim("↳"), dim(&short(&hint, 200))));
            }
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
        "swarm.started" => {
            let n = payload.get("agents").and_then(|v| v.as_u64()).unwrap_or(0);
            out(&format!(
                "  {} {} {}",
                accent("⇉"),
                "swarm".bold(),
                dim(&format!("{} worker{} deployed", n, if n == 1 { "" } else { "s" }))
            ));
        }
        "swarm.completed" => {
            let n = payload.get("completed").and_then(|v| v.as_u64()).unwrap_or(0);
            let total = payload.get("agents").and_then(|v| v.as_u64()).unwrap_or(0);
            out(&format!(
                "  {} {} {}",
                ok("⇉"),
                "swarm done".bold(),
                dim(&format!("{}/{} workers completed", n, total))
            ));
        }
        "context.compacted" => {
            let removed = payload.get("removed_messages").and_then(|v| v.as_u64()).unwrap_or(0);
            let before = payload.get("before_chars").and_then(|v| v.as_u64()).unwrap_or(0);
            let after = payload.get("after_chars").and_then(|v| v.as_u64()).unwrap_or(0);
            let scope = text("scope");
            out(&format!(
                "  {} {} {}",
                accent("⟳"),
                "compact".bold(),
                dim(&format!(
                    "summarized {} old message{} ({} → {} chars, {})",
                    removed,
                    if removed == 1 { "" } else { "s" },
                    before,
                    after,
                    if scope.is_empty() { "task" } else { &scope }
                ))
            ));
        }
        "context.compact_failed" => {
            out(&format!(
                "  {} {}",
                warn("⚠"),
                dim(&format!("compaction failed: {}", one_line(&text("error"), 100)))
            ));
        }
        "postgres.synced" => {
            let rows = payload.get("rows").map(|v| v.to_string()).unwrap_or_else(|| "?".into());
            out(&format!("  {} {}", dim("↔"), dim(&format!("postgres synced · {} rows", rows.replace('"', "")))));
        }
        "model.fallback" => {
            out(&format!(
                "  {} {}",
                warn("⚠"),
                dim(&format!("switched to {} ({} unavailable)", text("to"), text("from")))
            ));
        }
        "model.recovery" => {
            out(&format!(
                "  {} {}",
                accent("↻"),
                dim(&text("reason"))
            ));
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

#[cfg(test)]
mod tests {
    use super::prompt_cursor_row;

    #[test]
    fn prompt_cursor_row_handles_exact_width_without_overshoot() {
        assert_eq!(prompt_cursor_row(2, 120), 0);
        assert_eq!(prompt_cursor_row(120, 120), 0);
        assert_eq!(prompt_cursor_row(121, 120), 1);
        assert_eq!(prompt_cursor_row(240, 120), 1);
        assert_eq!(prompt_cursor_row(241, 120), 2);
    }
}
