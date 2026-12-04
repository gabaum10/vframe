//! `vframe`: still frames out of a video at a timestamp or an interval, optionally cropped into
//! bands, point-cropped or sharpened.
//!
//! The binary is a thin `main` over [`run`]; the text `vframe help` prints is [`HELP`].
//!
//! ```no_run
//! use std::ffi::OsString;
//! let args: Vec<OsString> = ["help"].iter().map(OsString::from).collect();
//! assert_eq!(vframe::run(&args), 0);
//! ```

mod awk;
mod cmd;
mod entry;
mod errno;
mod fsx;
mod sh;
#[cfg(has_transcribe)]
mod transcribe;

use std::ffi::OsString;

/// The text `vframe help` prints.
#[cfg(not(has_transcribe))]
pub const HELP: &str = include_str!("help.txt");

/// The text `vframe help` prints. This build has transcription, so the help ends with its section.
#[cfg(feature = "transcribe")]
pub const HELP: &str = concat!(include_str!("help.txt"), include_str!("help-transcribe.txt"), include_str!("help-embedded.txt"));

/// As above, for the build whose speech engine is the `whisper-cli` program.
#[cfg(all(feature = "transcribe-external", not(feature = "transcribe")))]
pub const HELP: &str = concat!(include_str!("help.txt"), include_str!("help-transcribe.txt"), include_str!("help-external.txt"));

/// Run the tool with `args` (everything after the program name) and return the process exit status.
/// It sets the process umask to 077 and ignores SIGPIPE, for the whole process, before doing
/// anything else.
///
/// A panic inside the tool is caught and reported as `vframe: INTERNAL ERROR: <message>` with
/// status 1. The panic message is only as informative as the panic hook allows: the binary calls
/// [`install_panic_capture`] first, which also keeps the default hook from printing a backtrace.
pub fn run(args: &[OsString]) -> i32 {
    entry::run_guarded(|| cmd::run(args))
}

/// Replace the process's panic hook with a silent one that records the panic for [`run`] to report.
/// Call once at the start of `main`.
pub fn install_panic_capture() {
    entry::install_panic_capture();
}
