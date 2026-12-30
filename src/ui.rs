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

const CYAN: (u8, u8, u8) = (56, 189, 248);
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

/// Cyan → teal → indigo → fuchsia spectrum used across the interface.
fn gradient_at(t: f32) -> (u8, u8, u8) {
    let t = t.clamp(0.0, 1.0);
    if t < 0.42 {
        mix(CYAN, TEAL, t / 0.42)
    } else if t < 0.72 {
        mix(TEAL, INDIGO, (t - 0.42) / 0.30)
    } else {
        mix(INDIGO, FUCHSIA, (t - 0.72) / 0.28)
    }
}

fn ansi_color(ch: char, rgb: (u8, u8, u8), bold: bool) -> String {
    let s = ch.to_string().truecolor(rgb.0, rgb.1, rgb.2);
    if bold {
        s.bold().to_string()
    } else {
        s.to_string()
    }
}

// ---------- ASCII art ----------

/// Visible width of every `ART` row in terminal columns.
const ART_W: usize = 43;

/// EVO wordmark with an orbital `⟨ψ⟩` emblem.
const ART: [&str; 6] = [
    "  ███████╗██╗   ██╗ ██████╗                ",
    "  ██╔════╝██║   ██║██╔═══██╗        ╭─────╮",
    "  █████╗  ██║   ██║██║   ██║        │ ⟨ψ⟩ │",
    "  ██╔══╝  ╚██╗ ██╔╝██║   ██║        ╰─────╯",
    "  ███████╗ ╚████╔╝ ╚██████╔╝               ",
    "  ╚══════╝  ╚═══╝   ╚═════╝                ",
];

/// Calm gradient wash of the wordmark (used for piped output and the last frame).
fn render_art_static(lines: &[String]) -> Vec<String> {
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
                let t = (r as f32 / (rows - 1) as f32) * 0.45 + (i as f32 / maxw as f32) * 0.55;
                out.push_str(&ansi_color(ch, gradient_at(t), true));
            }
            out
        })
        .collect()
}

/// Render one frame of the quantum wordmark animation.
///
/// * `reveal` (0..=1) collapses the wavefunction from the centre of the art outwards:
///   cells beyond the front are still a dim probability cloud (`░`), cells at the front
///   flash, and collapsed cells are solid gradient blocks.
/// * `pos` is the column of a travelling probability packet (a gaussian envelope that
///   runs diagonally across the letters).
/// * `shimmer` is animation time; it drives hue drift and interference fringes.
/// * `settle` (0..=1) fades the quantum effects so the art comes to rest.
fn render_art_frame(lines: &[String], pos: f32, reveal: f32, shimmer: f32, settle: f32) -> Vec<String> {
    let rows = lines.len().max(2);
    let maxw = lines.iter().map(|l| l.chars().count()).max().unwrap_or(1).max(1);
    let half = maxw as f32 / 2.0;
    let calm = 1.0 - settle.clamp(0.0, 1.0);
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
                // Normalised distance from the centre of the art.
                let dx = (i as f32 - half).abs() / half.max(1.0);
                let dy = (r as f32 - (rows as f32 - 1.0) / 2.0).abs() / (rows as f32 / 2.0);
                let dist = (dx * dx + dy * dy * 0.35).sqrt().min(1.0);
                if reveal < dist {
                    // Still in superposition: a faint, flickering probability cloud.
                    let cloud = gradient_at(0.30 + 0.40 * i as f32 / maxw as f32);
                    let cloud = mix((22, 28, 52), cloud, 0.22);
                    let flicker = 0.5 + 0.5 * ((i as f32 * 0.9 + r as f32 * 1.7 + shimmer * 6.0).sin());
                    let g = if flicker > 0.55 { '░' } else { ' ' };
                    out.push_str(&ansi_color(g, mix(cloud, INDIGO, 0.15), false));
                    continue;
                }
                let t = (r as f32 / (rows - 1) as f32) * 0.45 + (i as f32 / maxw as f32) * 0.55;
                let drift = 0.06 * (shimmer * 1.6 + r as f32 * 0.5).sin() * calm;
                let base = gradient_at(t + drift);
                // Travelling probability packet with a soft gaussian envelope.
                let d = (i as f32 - pos + r as f32 * 1.6) / 4.5;
                let packet = (-(d * d)).exp() * 0.95;
                // Interference fringes from two crossing waves.
                let fringe = ((i as f32 * 0.55 + shimmer * 5.0).sin()
                    * (r as f32 * 0.9 - shimmer * 3.0).cos())
                .max(0.0)
                    * 0.22
                    * calm;
                // Flash right at the collapse front.
                let front = if reveal < 1.0 && (dist - reveal).abs() < 0.07 { 0.7 * calm } else { 0.0 };
                let amp = (packet + fringe + front).clamp(0.0, 1.0);
                let (cr, cg, cb) = mix(base, (240, 255, 252), amp);
                out.push_str(&ansi_color(ch, (cr, cg, cb), true));
            }
            out
        })
        .collect()
}

const RULE_DASH: char = '─';
const RULE_BOLD: char = '━';
const RULE_DOT: char = '·';

/// Calm gradient rule: `left` label followed by a gradient line filling `width` columns.
fn rule_static(left: &str, width: usize) -> String {
    let width = width.max(8);
    let used = left.chars().count();
    let mut out = String::new();
    for (i, ch) in left.chars().enumerate() {
        let (r, g, b) = gradient_at(0.10 + 0.55 * i as f32 / width as f32);
        out.push_str(&ansi_color(ch, (r, g, b), true));
    }
    let span = width.saturating_sub(used);
    for i in 0..span {
        let x = i as f32 / span.max(1) as f32;
        let (r, g, b) = gradient_at(0.20 + 0.80 * (used + i) as f32 / width as f32);
        let (r, g, b) = mix((r, g, b), (226, 244, 255), 0.14 * (1.0 - x));
        out.push_str(&ansi_color(RULE_DASH, (r, g, b), false));
    }
    out
}

/// Animated rule: two counter-propagating probability packets interfere along the line
/// and collapse into the calm gradient as `settle` goes 0 → 1.
fn rule_wave(left: &str, width: usize, phase: f32, settle: f32) -> String {
    let width = width.max(8);
    let used = left.chars().count();
    let span = width.saturating_sub(used).max(1);
    let settle = settle.clamp(0.0, 1.0);
    let calm = 1.0 - settle;
    let c1 = (phase.rem_euclid(1.0)) * span as f32;
    let c2 = span as f32 - c1;
    let mut out = String::new();
    for (i, ch) in left.chars().enumerate() {
        let (r, g, b) = gradient_at(0.10 + 0.55 * i as f32 / width as f32);
        let (r, g, b) = mix((r, g, b), (236, 254, 255), 0.35 * calm);
        out.push_str(&ansi_color(ch, (r, g, b), true));
    }
    for i in 0..span {
        let x = i as f32;
        let g1 = (-((x - c1) / 6.0).powi(2)).exp();
        let g2 = (-((x - c2) / 6.0).powi(2)).exp();
        let interference = 0.5 + 0.5 * ((x - c1) * 0.85).cos() * ((x - c2) * 0.85).cos();
        let amp = ((g1 + g2) * 0.5 + g1 * g2 * interference).clamp(0.0, 1.0) * calm;
        let base = gradient_at(0.20 + 0.80 * (used + i) as f32 / width as f32);
        let glyph = if amp > 0.5 {
            RULE_BOLD
        } else if amp > 0.16 || settle > 0.85 {
            RULE_DASH
        } else {
            RULE_DOT
        };
        let (cr, cg, cb) = mix(mix(base, INDIGO, 0.30 * calm), (236, 254, 255), amp);
        out.push_str(&ansi_color(glyph, (cr, cg, cb), amp > 0.5));
    }
    out
}

/// Print a quantum-styled section heading, e.g. `── ⟨ result ⟩ ────────`.
pub fn section_rule(label: &str) {
    let width = console_width().clamp(40, 96).saturating_sub(4);
    let left = format!("── ⟨ {} ⟩ ", label);
    println!("  {}", rule_static(&left, width));
}

/// Restores the terminal cursor even if the animation is interrupted.
struct CursorRestore;
impl Drop for CursorRestore {
    fn drop(&mut self) {
        use std::io::Write;
        print!("\x1b[?25h");
        let _ = std::io::stdout().flush();
    }
}

/// Brand tagline shown under the wordmark.
fn tagline_lines() -> Vec<String> {
    vec![
        format!("  {} {}", accent("✦").bold(), gradient_text("self-improving AI agent")),
        format!("  {} {}", accent("↻"), dim("act · verify · learn · evolve — each run refines the next")),
    ]
}

/// One animated frame: wordmark rows plus the interfering rule line underneath.
fn art_frame(pos: f32, reveal: f32, shimmer: f32, settle: f32) -> Vec<String> {
    let lines: Vec<String> = ART.iter().map(|s| s.to_string()).collect();
    let mut frame = render_art_frame(&lines, pos, reveal, shimmer, settle);
    frame.push(rule_wave("── ⟨ ψ ⟩ ", ART_W, shimmer * 0.55, settle));
    frame
}

/// Print the banner art.
///
/// On a real console the wordmark collapses out of a probability cloud while a
/// probability packet sweeps across it and the rule underneath interferes and settles.
/// Piped output gets the final calm frame only.
fn print_art() {
    use std::io::Write;
    let static_lines: Vec<String> = ART.iter().map(|s| s.to_string()).collect();
    if !std::io::stdout().is_terminal() {
        for l in render_art_static(&static_lines) {
            println!("{}", l);
        }
        println!("{}", rule_static("── ⟨ ψ ⟩ ", ART_W));
        return;
    }
    let _cursor = CursorRestore;
    print!("\x1b[?25l");
    let _ = std::io::stdout().flush();

    let frames = 36usize;
    let mut last = 0usize;
    let mut buf = String::new();
    let mut stdout = std::io::stdout();
    for f in 0..=frames {
        let u = f as f32 / frames as f32;
        // Wavefunction collapse: the front moves from the centre outwards.
        let reveal = (u / 0.68).min(1.0);
        // Probability packet sweeps left → right once the cloud starts to collapse.
        let sweep = ((u - 0.12) / 0.88).clamp(0.0, 1.0);
        let pos = -8.0 + (ART_W as f32 + 18.0) * sweep;
        // Interference fades after the packet has passed the middle.
        let settle = ((u - 0.55) / 0.45).clamp(0.0, 1.0);
        let shimmer = f as f32 * 0.11;
        let render = if f == frames {
            let mut calm = render_art_static(&static_lines);
            calm.push(rule_static("── ⟨ ψ ⟩ ", ART_W));
            calm
        } else {
            art_frame(pos, reveal, shimmer, settle)
        };
        buf.clear();
        if last > 0 {
            buf.push_str(&format!("\x1b[{}A", last));
        }
        for l in &render {
            buf.push_str("\r\x1b[2K");
            buf.push_str(l);
            buf.push_str("\r\n");
        }
        last = render.len();
        let _ = stdout.write_all(buf.as_bytes());
        let _ = stdout.flush();
        if f < frames {
            std::thread::sleep(Duration::from_millis(18));
        }
    }
}

/// Text colored along the same teal → indigo → fuchsia wash.
fn gradient_text(text: &str) -> String {
    let n = text.chars().count().max(2);
    let mut out = String::new();
    for (i, ch) in text.chars().enumerate() {
        let t = i as f32 / (n - 1) as f32;
        let (r, g, b) = gradient_at(t);
        out.push_str(&ch.to_string().truecolor(r, g, b).to_string());
    }
    out
}

// ---------- Spinner ----------

static ACTIVE: Mutex<Option<ProgressBar>> = Mutex::new(None);
static SPIN_MSG: Mutex<String> = Mutex::new(String::new());

/// Shimmering "thinking" text. Two probability packets travel in opposite directions
/// along the words and interfere where they cross, while the hue drifts slowly.
/// Over time the packets spread and calm, like a wave losing coherence.
fn spin_text(msg: &str, secs: f32) -> String {
    let chars: Vec<char> = msg.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    let n = chars.len() as f32;
    let spread = 1.4 + (secs * 0.35).min(3.0);
    let travel = n + spread * 4.0;
    let c1 = (secs * 7.0) % travel - spread * 2.0;
    let c2 = travel - c1 - spread * 2.0;
    let calm = (1.0 - secs / 20.0).max(0.5);
    let drift = 0.08 * (secs * 0.6).sin();
    let mut out = String::new();
    for (i, ch) in chars.iter().enumerate() {
        let x = i as f32;
        let g1 = (-(((x - c1) / spread).powi(2))).exp();
        let g2 = (-(((x - c2) / spread).powi(2))).exp();
        let interference = 0.5 + 0.5 * ((x - c1) * 0.9).cos() * ((x - c2) * 0.9).cos();
        let amp = ((g1 + g2) * 0.5 + 0.6 * g1 * g2 * interference).clamp(0.0, 1.0) * calm;
        let base = gradient_at((0.25 + 0.5 * (i as f32 / n) + drift).clamp(0.0, 1.0));
        let dark = mix((96, 108, 152), base, 0.35);
        let (r, g, b) = mix(dark, (236, 254, 255), amp);
        out.push_str(&ch.to_string().truecolor(r, g, b).to_string());
    }
    out
}

/// Quantum prefix for spinner and prompt text.
fn spin_prefix() -> String {
    let (r, g, b) = gradient_at(0.18);
    format!("{} ", "⟨ψ⟩".truecolor(r, g, b).bold())
}

/// Spinner message with the `⟨ψ⟩` prefix and the animated wave text.
fn spin_display(msg: &str, secs: f32) -> String {
    format!("{}{}", spin_prefix(), spin_text(msg, secs))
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
            .tick_chars("⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏");
        pb.set_style(style);
        pb.set_message(spin_display(msg, 0.0));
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
                pb_t.set_message(spin_display(&msg, start.elapsed().as_secs_f32()));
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
            pb.set_message(spin_display(&msg, 0.0));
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
    format!("  {} {}  {}", accent("◆"), dim(&format!("{:<10}", label)), value)
}

fn print_tagline() {
    for l in tagline_lines() {
        println!("{}", l);
    }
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
    print_tagline();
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
    print_tagline();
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
    let row1 = ["/help", "/continue", "/plan", "/diff", "/undo"];
    let row2 = ["/status", "/models", "/change-provider", "/exit"];
    let join = |items: &[&str]| {
        items
            .iter()
            .map(|c| accent(c))
            .collect::<Vec<_>>()
            .join(&dim(" · "))
    };
    println!("{}", info_row("commands", &join(&row1)));
    println!("{}{}", " ".repeat(16), join(&row2));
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

/// Visible width of the chat prompt in terminal columns.
const PROMPT_COLS: usize = 6;

/// Styled chat prompt: `⟨ψ⟩ ❯ `.
fn prompt_text() -> String {
    format!("{} {} ", accent("⟨ψ⟩").bold(), accent("❯").bold())
}

/// Styled chat input prompt.
pub fn print_prompt() {
    print!("{}", prompt_text());
    use std::io::Write;
    let _ = std::io::stdout().flush();
}

pub fn help() {
    println!();
    section_rule("commands");
    for (cmd, desc) in COMMANDS {
        println!("  {}  {}", accent(&format!("{:<18}", cmd)).bold(), dim(desc));
    }
    println!("  {}  {}", accent(&format!("{:<18}", "/quit")).bold(), dim("quit EVO (also /exit)"));
    println!();
    section_rule("tip");
    println!("  {}", dim("Give a clear objective. EVO plans, uses tools, verifies and learns."));
    println!();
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

fn fit_line(cmd: &str, desc: &str, width: usize, active: bool) -> String {
    let marker = if active { "▸ " } else { "  " };
    let head = format!("  {}{:<17} ", marker, cmd);
    let room = width.saturating_sub(head.chars().count() + 1);
    let text: String = desc.chars().take(room).collect();
    format!("{}{}", head, text)
}

const PLACEHOLDER: &str = "ask anything  ·  / for commands  ·  @ to attach files";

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
        PROMPT_COLS + PLACEHOLDER.chars().count()
    } else {
        for ch in buf {
            out.push(*ch);
        }
        PROMPT_COLS + buf.len()
    };
    let text_len = PROMPT_COLS + buf.len();
    for (i, (cmd, desc)) in sugg.iter().enumerate() {
        out.push_str("\r\n");
        let active = sel.map(|s| s == i).unwrap_or(i == 0);
        let line = fit_line(cmd, desc, width, active);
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
    let prompt = prompt_text();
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
    section_rule("result");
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
                coral("◈"),
                "task".bold(),
                dim(&short(&text("objective"), 80))
            ));
        }
        "plan.generated" => {
            if let Some(steps) = payload.get("steps").and_then(|v| v.as_array()) {
                out(&format!("  {} {}", accent("◈").bold(), "plan".bold()));
                for (i, s) in steps.iter().enumerate() {
                    if let Some(s) = s.as_str() {
                        out(&format!("    {} {} {}", dim("○"), dim(&format!("{}.", i + 1)), short(s, 100)));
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
                coral("◈"),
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
                    accent("⟡").bold(),
                    "evolution".truecolor(FUCHSIA.0, FUCHSIA.1, FUCHSIA.2).to_string(),
                    dim(&format!("{} proposal{} · {}{}", n, if n == 1 { "" } else { "s" }, ids, more))
                ));
            }
        }
        "plan.updated" => {
            if let Some(steps) = payload.get("steps").and_then(|v| v.as_array()) {
                out(&format!("  {} {}", accent("◈").bold(), "plan updated".bold()));
                for s in steps.iter().take(12) {
                    let desc = s.get("description").and_then(|v| v.as_str()).unwrap_or("");
                    let status = s.get("status").and_then(|v| v.as_str()).unwrap_or("pending");
                    let mark = match status {
                        "completed" => ok("●"),
                        "in_progress" => warn("◉"),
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
    use super::*;

    fn strip_ansi(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                if chars.peek() == Some(&'[') {
                    chars.next();
                    for n in chars.by_ref() {
                        if n.is_ascii_alphabetic() {
                            break;
                        }
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn prompt_cursor_row_handles_exact_width_without_overshoot() {
        assert_eq!(prompt_cursor_row(2, 120), 0);
        assert_eq!(prompt_cursor_row(120, 120), 0);
        assert_eq!(prompt_cursor_row(121, 120), 1);
        assert_eq!(prompt_cursor_row(240, 120), 1);
        assert_eq!(prompt_cursor_row(241, 120), 2);
    }

    #[test]
    fn art_rows_are_uniform_and_match_art_width() {
        for row in ART {
            assert_eq!(row.chars().count(), ART_W, "row = {:?}", row);
        }
        let lines: Vec<String> = ART.iter().map(|s| s.to_string()).collect();
        for row in render_art_static(&lines) {
            assert_eq!(strip_ansi(&row).chars().count(), ART_W);
        }
    }

    #[test]
    fn animated_frames_keep_the_grid_shape() {
        for step in [0.0f32, 0.25, 0.6, 0.95, 1.0] {
            let frame = art_frame(-4.0 + 55.0 * step, step, step * 3.0, step);
            assert_eq!(frame.len(), ART.len() + 1);
            for row in &frame[..ART.len()] {
                assert_eq!(strip_ansi(row).chars().count(), ART_W, "step {step}");
            }
            assert_eq!(strip_ansi(&frame[ART.len()]).chars().count(), ART_W, "rule width at step {step}");
        }
    }

    #[test]
    fn rules_fill_the_requested_width() {
        for width in [40usize, 60, 80] {
            assert_eq!(strip_ansi(&rule_static("── ⟨ result ⟩ ", width)).chars().count(), width);
            for phase in [0.0f32, 0.3, 0.7] {
                assert_eq!(strip_ansi(&rule_wave("── ⟨ ψ ⟩ ", width, phase, 0.2)).chars().count(), width);
            }
        }
    }

    #[test]
    fn prompt_and_suggestions_have_stable_widths() {
        assert_eq!(strip_ansi(&prompt_text()).chars().count(), PROMPT_COLS);
        let long = "x".repeat(100);
        let active = fit_line("/plan", &long, 80, true);
        assert!(active.starts_with("  ▸ /plan"), "{}", active);
        assert_eq!(active.chars().count(), 79);
        let idle = fit_line("/plan", &long, 80, false);
        assert!(idle.starts_with("    /plan"), "{}", idle);
        assert_eq!(idle.chars().count(), 79);
    }
}
