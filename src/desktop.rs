use crate::tools::{self, ToolContext, ToolResult};
use anyhow::{anyhow, bail, Result};
use base64::Engine as _;
use serde_json::Value;
use std::process::Stdio;
use std::time::Duration;

fn b64(s: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(s.as_bytes())
}

fn arg_str(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(|v| v.as_str()).map(|s| s.to_string())
}

const PRELUDE: &str = r##"[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
function Get-EvoB64([string]$n) {
  $v = [Environment]::GetEnvironmentVariable($n)
  if (-not $v) { return '' }
  return [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($v))
}
"##;

async fn run_ps(script: &str, envs: &[(&str, String)]) -> Result<String> {
    let mut full = String::from(PRELUDE);
    full.push('\n');
    full.push_str(script);
    let mut cmd = tokio::process::Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-STA",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &full,
    ]);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(30), cmd.output())
        .await
        .map_err(|_| anyhow!("desktop command timed out"))??;
    let so = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let se = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() {
        Ok(if so.is_empty() { se } else { so })
    } else if !se.is_empty() {
        bail!("{}", se)
    } else {
        bail!("desktop command failed (exit {:?}): {}", out.status.code(), so)
    }
}

const LIST_PS: &str = r##"Add-Type @"
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public class EvoWinList {
  public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr p);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
  public static List<string> Get() {
    var res = new List<string>();
    EnumWindows((h, l) => {
      if (!IsWindowVisible(h)) return true;
      var sb = new StringBuilder(512);
      GetWindowText(h, sb, sb.Capacity);
      string t = sb.ToString().Trim();
      if (t.Length == 0) return true;
      uint pid; GetWindowThreadProcessId(h, out pid);
      RECT r; GetWindowRect(h, out r);
      if (r.Left <= -30000 || r.Top <= -30000) return true;
      res.Add(h.ToInt64() + "\t" + pid + "\t" + r.Left + "," + r.Top + "," + r.Right + "," + r.Bottom + "\t" + t);
      return true;
    }, IntPtr.Zero);
    return res;
  }
}
"@
[EvoWinList]::Get() | ForEach-Object {
  $p = $_ -split "`t", 4
  $proc = Get-Process -Id ([int]$p[1]) -ErrorAction SilentlyContinue
  $pname = if ($proc) { $proc.ProcessName } else { '' }
  "hwnd={0} pid={1} app={2} bounds={3} title={4}" -f $p[0], $p[1], $pname, $p[2], $p[3]
}"##;

const FOCUS_PS: &str = r##"Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public class EvoWinFocus {
  public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr p);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr h);
  public static IntPtr Find(string titleLower, long pid) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h, l) => {
      if (!IsWindowVisible(h)) return true;
      uint wpid; GetWindowThreadProcessId(h, out wpid);
      var sb = new StringBuilder(512);
      GetWindowText(h, sb, sb.Capacity);
      string t = sb.ToString().Trim();
      if (t.Length == 0) return true;
      bool match = pid > 0 ? ((long)wpid == pid) : (titleLower.Length > 0 && t.ToLower().Contains(titleLower));
      if (match) { found = h; return false; }
      return true;
    }, IntPtr.Zero);
    return found;
  }
}
"@
$title = (Get-EvoB64 'EVO_DS_TITLE_B64').ToLower()
$pidVal = [int64]$env:EVO_DS_PID
$h = [EvoWinFocus]::Find($title, $pidVal)
if ($h -eq [IntPtr]::Zero) { Write-Output 'window not found'; exit 2 }
[EvoWinFocus]::ShowWindow($h, 9) | Out-Null
[EvoWinFocus]::SetForegroundWindow($h) | Out-Null
[EvoWinFocus]::BringWindowToTop($h) | Out-Null
Start-Sleep -Milliseconds 250
Write-Output ("focused window hwnd=" + $h.ToInt64())"##;

const SCREENSHOT_PS: &str = r##"Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System.Runtime.InteropServices;
public class EvoDpi { [DllImport("user32.dll")] public static extern bool SetProcessDPIAware(); }
"@
[EvoDpi]::SetProcessDPIAware() | Out-Null
$path = Get-EvoB64 'EVO_DS_PATH_B64'
$vs = [System.Windows.Forms.SystemInformation]::VirtualScreen
$bmp = New-Object System.Drawing.Bitmap $vs.Width, $vs.Height
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($vs.Left, $vs.Top, 0, 0, $bmp.Size)
$bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
$g.Dispose()
$bmp.Dispose()
Write-Output ("captured " + $vs.Width + "x" + $vs.Height + " desktop screenshot")"##;

const CLICK_PS: &str = r##"Add-Type @"
using System;
using System.Runtime.InteropServices;
public class EvoMouse {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, UIntPtr extra);
}
"@
[EvoMouse]::SetProcessDPIAware() | Out-Null
$x = [int]$env:EVO_DS_X
$y = [int]$env:EVO_DS_Y
$down = [uint32]$env:EVO_DS_DOWN
$up = [uint32]$env:EVO_DS_UP
$clicks = [int]$env:EVO_DS_CLICKS
[EvoMouse]::SetCursorPos($x, $y) | Out-Null
Start-Sleep -Milliseconds 80
for ($i = 0; $i -lt $clicks; $i++) {
  [EvoMouse]::mouse_event($down, 0, 0, 0, [UIntPtr]::Zero)
  Start-Sleep -Milliseconds 40
  [EvoMouse]::mouse_event($up, 0, 0, 0, [UIntPtr]::Zero)
  Start-Sleep -Milliseconds 80
}
Write-Output ("clicked at " + $x + "," + $y + " x" + $clicks)"##;

const TYPE_PS: &str = r##"Add-Type -AssemblyName System.Windows.Forms
$text = Get-EvoB64 'EVO_DS_TEXT_B64'
if ($text.Length -gt 0) {
  [System.Windows.Forms.Clipboard]::SetText($text)
  Start-Sleep -Milliseconds 120
  [System.Windows.Forms.SendKeys]::SendWait('^v')
  Start-Sleep -Milliseconds 250
}
Write-Output ("typed " + $text.Length + " characters")"##;

const PRESS_PS: &str = r##"Add-Type -AssemblyName System.Windows.Forms
$keys = Get-EvoB64 'EVO_DS_KEYS_B64'
[System.Windows.Forms.SendKeys]::SendWait($keys)
Start-Sleep -Milliseconds 200
Write-Output ("pressed keys " + $keys)"##;

const OPEN_PS: &str = r##"$target = Get-EvoB64 'EVO_DS_TARGET_B64'
Start-Process $target
Start-Sleep -Milliseconds 500
Write-Output ("opened " + $target)"##;

fn sendkeys_token(tok: &str) -> Result<String> {
    let l = tok.to_lowercase();
    let mapped: Option<&str> = match l.as_str() {
        "enter" | "return" => Some("{ENTER}"),
        "tab" => Some("{TAB}"),
        "esc" | "escape" => Some("{ESC}"),
        "space" => Some(" "),
        "backspace" => Some("{BACKSPACE}"),
        "delete" | "del" => Some("{DELETE}"),
        "insert" | "ins" => Some("{INSERT}"),
        "up" | "arrowup" => Some("{UP}"),
        "down" | "arrowdown" => Some("{DOWN}"),
        "left" | "arrowleft" => Some("{LEFT}"),
        "right" | "arrowright" => Some("{RIGHT}"),
        "home" => Some("{HOME}"),
        "end" => Some("{END}"),
        "pageup" | "pgup" => Some("{PGUP}"),
        "pagedown" | "pgdn" => Some("{PGDN}"),
        "f1" => Some("{F1}"),
        "f2" => Some("{F2}"),
        "f3" => Some("{F3}"),
        "f4" => Some("{F4}"),
        "f5" => Some("{F5}"),
        "f6" => Some("{F6}"),
        "f7" => Some("{F7}"),
        "f8" => Some("{F8}"),
        "f9" => Some("{F9}"),
        "f10" => Some("{F10}"),
        "f11" => Some("{F11}"),
        "f12" => Some("{F12}"),
        _ => None,
    };
    if let Some(m) = mapped {
        return Ok(m.to_string());
    }
    let chars: Vec<char> = tok.chars().collect();
    if chars.len() == 1 {
        let ch = chars[0];
        if "+^%~(){}[]".contains(ch) {
            return Ok(format!("{{{}}}", ch));
        }
        return Ok(ch.to_string());
    }
    bail!(
        "unknown key '{}'. Use names like Enter, Tab, Esc, Space, Backspace, Delete, Up, Down, Left, Right, F1-F12, or a single character; combine with Ctrl+, Alt+, Shift+",
        tok
    )
}

fn build_sendkeys(keys: &str) -> Result<String> {
    let parts: Vec<&str> = keys
        .split('+')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        bail!("empty keys");
    }
    let mut out = String::new();
    for (i, tok) in parts.iter().enumerate() {
        if i + 1 < parts.len() {
            match tok.to_lowercase().as_str() {
                "ctrl" | "control" => out.push('^'),
                "alt" => out.push('%'),
                "shift" => out.push('+'),
                other => bail!("unknown key modifier '{}'", other),
            }
        } else {
            out.push_str(&sendkeys_token(tok)?);
        }
    }
    Ok(out)
}

pub async fn execute(name: &str, args: &Value, ctx: &ToolContext) -> ToolResult {
    if !cfg!(windows) {
        return ToolResult::fail("desktop tools are currently supported on Windows only");
    }
    let res = dispatch(name, args, ctx).await;
    match res {
        Ok(out) => ToolResult::ok(out),
        Err(e) => ToolResult::fail(e.to_string()),
    }
}

async fn dispatch(name: &str, args: &Value, ctx: &ToolContext) -> Result<String> {
    match name {
        "desktop_list_windows" => {
            let out = run_ps(LIST_PS, &[]).await?;
            if out.trim().is_empty() {
                Ok("(no visible windows found)".into())
            } else {
                Ok(truncate_lines(&out, 120))
            }
        }
        "desktop_focus" => {
            let title = arg_str(args, "title").unwrap_or_default();
            let pid = args.get("pid").and_then(|v| v.as_i64()).unwrap_or(0);
            if title.trim().is_empty() && pid <= 0 {
                bail!("give a window title substring or a pid");
            }
            let out = run_ps(
                FOCUS_PS,
                &[
                    ("EVO_DS_TITLE_B64", b64(title.trim())),
                    ("EVO_DS_PID", pid.to_string()),
                ],
            )
            .await?;
            Ok(out)
        }
        "desktop_screenshot" => {
            let rel = arg_str(args, "path")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("screenshots/desktop-{}.png", crate::db::new_id("shot")));
            let full = tools::resolve_path(&ctx.workspace, &rel)?;
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let path_str = full.to_string_lossy().to_string();
            let out = run_ps(SCREENSHOT_PS, &[("EVO_DS_PATH_B64", b64(&path_str))]).await?;
            Ok(format!("saved desktop screenshot to {}\n{}", rel, out))
        }
        "desktop_click" => {
            let x = args
                .get("x")
                .and_then(|v| v.as_i64())
                .ok_or_else(|| anyhow!("missing integer argument 'x'"))? as i32;
            let y = args
                .get("y")
                .and_then(|v| v.as_i64())
                .ok_or_else(|| anyhow!("missing integer argument 'y'"))? as i32;
            let button = arg_str(args, "button")
                .unwrap_or_else(|| "left".into())
                .to_lowercase();
            let (down, up) = match button.as_str() {
                "left" => (2u32, 4u32),
                "right" => (8, 16),
                "middle" => (32, 64),
                other => bail!("unknown mouse button '{}' (use left, right or middle)", other),
            };
            let clicks = args
                .get("clicks")
                .and_then(|v| v.as_i64())
                .unwrap_or(1)
                .clamp(1, 3);
            let out = run_ps(
                CLICK_PS,
                &[
                    ("EVO_DS_X", x.to_string()),
                    ("EVO_DS_Y", y.to_string()),
                    ("EVO_DS_DOWN", down.to_string()),
                    ("EVO_DS_UP", up.to_string()),
                    ("EVO_DS_CLICKS", clicks.to_string()),
                ],
            )
            .await?;
            Ok(out)
        }
        "desktop_type" => {
            let text = arg_str(args, "text").ok_or_else(|| anyhow!("missing argument 'text'"))?;
            let out = run_ps(TYPE_PS, &[("EVO_DS_TEXT_B64", b64(&text))]).await?;
            Ok(out)
        }
        "desktop_key" => {
            let keys = arg_str(args, "keys").ok_or_else(|| anyhow!("missing argument 'keys'"))?;
            let send = build_sendkeys(&keys)?;
            let out = run_ps(PRESS_PS, &[("EVO_DS_KEYS_B64", b64(&send))]).await?;
            Ok(format!("pressed '{}' ({})", keys, out))
        }
        "desktop_open" => {
            let target = arg_str(args, "target").ok_or_else(|| anyhow!("missing argument 'target'"))?;
            if target.trim().is_empty() {
                bail!("target is empty");
            }
            let out = run_ps(OPEN_PS, &[("EVO_DS_TARGET_B64", b64(target.trim()))]).await?;
            Ok(out)
        }
        other => bail!("unknown desktop tool '{}'", other),
    }
}

fn truncate_lines(text: &str, max_lines: usize) -> String {
    let mut lines: Vec<&str> = text.lines().collect();
    if lines.len() > max_lines {
        let extra = lines.len() - max_lines;
        lines.truncate(max_lines);
        let mut out = lines.join("\n");
        out.push_str(&format!("\n... {} more windows omitted", extra));
        out
    } else {
        text.to_string()
    }
}
