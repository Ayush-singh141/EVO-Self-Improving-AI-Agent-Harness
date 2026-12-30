//! Cooperative cancellation triggered by pressing Esc in the interactive terminal.
//!
//! The flag is process-wide so a key press can interrupt model calls and tool
//! execution anywhere in the runtime. An `EscGuard` activates the keyboard
//! listener for the duration of a top-level interactive task and clears the
//! flag when dropped, so chat input afterwards is unaffected.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static CANCELLED: AtomicBool = AtomicBool::new(false);
static ESC_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Ask the running task to stop at the next cancellation point.
pub fn request() {
    CANCELLED.store(true, Ordering::SeqCst);
}

/// Forget any previous cancellation request.
pub fn clear() {
    CANCELLED.store(false, Ordering::SeqCst);
}

/// True once Esc has been pressed for the current task.
pub fn is_requested() -> bool {
    CANCELLED.load(Ordering::SeqCst)
}

/// True while an Esc listener is active (used for the spinner hint).
pub fn esc_active() -> bool {
    ESC_ACTIVE.load(Ordering::SeqCst)
}

/// Resolve as soon as cancellation is requested.
pub async fn wait() {
    while !is_requested() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Run a future until it completes or the user presses Esc.
/// Returns `None` when cancelled (the future is dropped).
pub async fn race<F: std::future::Future>(fut: F) -> Option<F::Output> {
    tokio::pin!(fut);
    tokio::select! {
        biased;
        _ = wait() => None,
        out = &mut fut => Some(out),
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::sync::{Arc, Mutex, OnceLock};
    use std::thread::JoinHandle;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};

    type Listener = (Arc<AtomicBool>, JoinHandle<()>);

    static LISTENER: OnceLock<Mutex<Option<Listener>>> = OnceLock::new();

    fn slot() -> &'static Mutex<Option<Listener>> {
        LISTENER.get_or_init(|| Mutex::new(None))
    }

    /// Only listen when stdin is a real console (not a pipe/test harness).
    fn console_input() -> bool {
        use std::io::IsTerminal;
        use windows_sys::Win32::System::Console::{GetConsoleMode, GetStdHandle};
        if !std::io::stdin().is_terminal() {
            return false;
        }
        unsafe {
            let handle = GetStdHandle((-10i32) as u32);
            let mut mode = 0u32;
            GetConsoleMode(handle, &mut mode) != 0
        }
    }

    fn esc_down() -> bool {
        // GetAsyncKeyState high bit = key is currently down.
        (unsafe { GetAsyncKeyState(VK_ESCAPE as i32) } as u16 & 0x8000) != 0
    }

    pub fn start() {
        if !console_input() {
            return;
        }
        let mut guard = match slot().lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        if guard.is_some() {
            ESC_ACTIVE.store(true, Ordering::SeqCst);
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let stop_t = stop.clone();
        let handle = std::thread::spawn(move || {
            // Ignore an Esc key that was already held before the task started.
            let mut was_down = esc_down();
            ESC_ACTIVE.store(true, Ordering::SeqCst);
            while !stop_t.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(25));
                let down = esc_down();
                if down && !was_down {
                    request();
                }
                was_down = down;
            }
            ESC_ACTIVE.store(false, Ordering::SeqCst);
        });
        *guard = Some((stop, handle));
    }

    pub fn stop() {
        let entry = slot().lock().ok().and_then(|mut g| g.take());
        if let Some((stop, handle)) = entry {
            stop.store(true, Ordering::Relaxed);
            let _ = handle.join();
        }
        ESC_ACTIVE.store(false, Ordering::SeqCst);
    }
}

#[cfg(not(windows))]
mod platform {
    pub fn start() {}
    pub fn stop() {}
}

/// Keeps the Esc listener alive while a top-level task runs and clears the
/// cancellation state afterwards.
pub struct EscGuard;

/// Begin listening for Esc and clear any stale cancellation request.
pub fn begin() -> EscGuard {
    clear();
    platform::start();
    EscGuard
}

impl Drop for EscGuard {
    fn drop(&mut self) {
        platform::stop();
        clear();
    }
}

#[cfg(test)]
pub(crate) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn request_clear_and_race_behaviour() {
        let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _g = begin();
        assert!(!is_requested());
        // Completes normally when not cancelled.
        assert_eq!(race(async { 7 }).await, Some(7));
        // Cancellation wins over an unfinished future.
        request();
        assert!(is_requested());
        let pending: Option<()> = race(async {
            tokio::time::sleep(Duration::from_secs(30)).await;
        })
        .await;
        assert!(pending.is_none());
        clear();
        assert!(!is_requested());
    }
}
