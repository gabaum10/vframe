//! Process-entry discipline: how output is written, how a panic is handled, and the process setup
//! every run starts with.
//!
//! * A panic never reaches the user as a backtrace. [`install_panic_capture`] replaces the default
//!   panic hook with one that stays silent and records `message at file:line`; [`guard`] catches the
//!   unwind and hands that text back, and the caller decides what to print and which status to exit
//!   with (`panic = "unwind"` is set in every profile so the catch works).
//! * Nothing uses `println!`/`eprintln!` (they panic on a closed pipe). Output goes through
//!   [`write_stdout`] / [`write_stderr`], which return the error instead of raising it.

use std::any::Any;
use std::io::Write;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Mutex;

static LAST_PANIC: Mutex<Option<String>> = Mutex::new(None);

/// Replace the default panic hook with one that stays silent and records `message at file:line`.
/// Call once at process start.
pub fn install_panic_capture() {
    panic::set_hook(Box::new(|info| {
        let loc = info.location().map(|l| format!(" at {}:{}", l.file(), l.line())).unwrap_or_default();
        let msg = payload_message(info.payload());
        if let Ok(mut g) = LAST_PANIC.lock() {
            *g = Some(format!("{msg}{loc}"));
        }
    }));
}

/// The message (with location) of the most recent panic, if any.
pub fn last_panic() -> Option<String> {
    LAST_PANIC.lock().ok().and_then(|g| g.clone())
}

fn payload_message(p: &(dyn Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "panic with a non-string payload".to_string()
    }
}

/// Run `f`, turning a panic into `Err(message)`. The message includes the panic location when the
/// capture hook is installed.
pub fn guard<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    match panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(v) => Ok(v),
        Err(p) => {
            let base = payload_message(p.as_ref());
            Err(last_panic().unwrap_or(base))
        }
    }
}

/// Run `body` and return its exit status. A panic in it is reported as
/// `vframe: INTERNAL ERROR: <message>` on stderr and the status is 1.
pub fn run_guarded(body: impl FnOnce() -> i32) -> i32 {
    match guard(body) {
        Ok(code) => code,
        Err(msg) => {
            err_line(&format!("vframe: INTERNAL ERROR: {msg}"));
            1
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd", target_os = "dragonfly"))]
type ModeT = u16;
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "freebsd", target_os = "dragonfly")))]
type ModeT = u32;

extern "C" {
    fn umask(mask: ModeT) -> ModeT;
    fn signal(sig: i32, handler: usize) -> usize;
}

const SIGPIPE: i32 = 13;
const SIG_IGN: usize = 1;

/// Process setup: `umask 077` (the frames are private to the user, and so is everything ffmpeg
/// writes, since it inherits the mask) and SIGPIPE ignored, so a write to a closed pipe returns an
/// error instead of killing the process.
pub fn init_private_process() {
    // SAFETY: umask(2) takes an integer and cannot fail; signal(2) with SIG_IGN installs no code.
    unsafe {
        umask(0o077);
        signal(SIGPIPE, SIG_IGN);
    }
}

/// Write all of `bytes` to stdout and flush; the error is returned, never raised.
pub fn write_stdout(bytes: &[u8]) -> std::io::Result<()> {
    let out = std::io::stdout();
    let mut g = out.lock();
    g.write_all(bytes)?;
    g.flush()
}

/// Best-effort write to stderr; true when it all went out.
pub fn write_stderr(bytes: &[u8]) -> bool {
    let err = std::io::stderr();
    let mut g = err.lock();
    g.write_all(bytes).and_then(|_| g.flush()).is_ok()
}

/// Best-effort `text` + newline on stderr.
pub fn err_line(text: &str) -> bool {
    let mut v = Vec::with_capacity(text.len() + 1);
    v.extend_from_slice(text.as_bytes());
    v.push(b'\n');
    write_stderr(&v)
}

#[cfg(test)]
mod tests {
    use super::*;

    // The panic hook is process-wide, so the checks that swap it share one test.
    #[test]
    fn guard_turns_a_panic_into_its_message() {
        let previous = panic::take_hook();
        install_panic_capture();
        assert_eq!(guard(|| 7), Ok(7));
        let e = guard(|| -> i32 { panic!("boom {}", 1) }).unwrap_err();
        assert!(e.starts_with("boom 1 at "), "{e}");
        assert!(e.contains("entry.rs"), "{e}");
        let e = guard(|| -> i32 { std::panic::panic_any(5u8) }).unwrap_err();
        assert!(e.contains("non-string payload"), "{e}");
        assert!(last_panic().is_some());
        assert_eq!(run_guarded(|| 7), 7);
        assert_eq!(run_guarded(|| panic!("boom")), 1);
        panic::set_hook(previous);
    }
}
