//! The speech engine, behind the C interface in `csrc/vframe_whisper.cpp`.
//!
//! Everything foreign is in this file. Every call goes through a function that catches every C++
//! exception and returns an error code, so no foreign unwinding reaches Rust. The engine is not
//! initialised until [`Engine::load`], which the caller reaches only after the CPU check.

use std::ffi::{c_char, c_int, CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

#[repr(C)]
struct Ctx {
    _private: [u8; 0],
}

type Progress = extern "C" fn(c_int);

extern "C" {
    fn vfw_init(model_path: *const c_char, out: *mut *mut Ctx, err: *mut c_char, errlen: usize) -> c_int;
    fn vfw_run(ctx: *mut Ctx, samples: *const f32, n_samples: c_int, n_threads: c_int, language: *const c_char, progress: Option<Progress>, err: *mut c_char, errlen: usize) -> c_int;
    fn vfw_n_segments(ctx: *mut Ctx) -> c_int;
    fn vfw_segment(ctx: *mut Ctx, i: c_int, t0: *mut i64, t1: *mut i64, text: *mut *const c_char, no_speech: *mut f32) -> c_int;
    fn vfw_free(ctx: *mut Ctx);
    fn vfw_lang_known(code: *const c_char) -> c_int;
    fn vfw_is_multilingual(ctx: *mut Ctx) -> c_int;
    fn vfw_check(ctx: *mut Ctx, n_threads: c_int, err: *mut c_char, errlen: usize) -> c_int;
    #[allow(clippy::too_many_arguments)]
    fn vfw_detect(ctx: *mut Ctx, samples: *const f32, n_samples: c_int, n_threads: c_int, top: *mut c_char, toplen: usize, top_prob: *mut f32, err: *mut c_char, errlen: usize) -> c_int;
}

const ERRLEN: usize = 1024;

fn message(buf: &[u8; ERRLEN]) -> String {
    let end = buf.iter().position(|&b| b == 0).unwrap_or(ERRLEN);
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

/// One recognized segment, with times in units of 10 ms from the start of the audio given to
/// [`Engine::run`].
pub struct Raw {
    pub t0_cs: i64,
    pub t1_cs: i64,
    pub text: String,
    pub no_speech: f32,
}

/// True if `code` is a language the engine knows. Needs no model.
pub fn lang_known(code: &str) -> bool {
    let Ok(c) = CString::new(code) else { return false };
    // SAFETY: `c` is a NUL-terminated string that outlives the call; the function catches every
    // C++ exception.
    unsafe { vfw_lang_known(c.as_ptr()) == 1 }
}

/// What language detection found in one stretch of audio.
#[derive(Debug, Clone, PartialEq)]
pub struct Detected {
    /// The most likely language, as a code such as `en`.
    pub code: String,
    /// How likely the engine thinks it is, 0.0 to 1.0.
    pub prob: f32,
}

/// A loaded speech model.
pub struct Engine {
    ctx: *mut Ctx,
}

impl Engine {
    /// Load the model file at `path`. The error is the engine's own reason when it gave one.
    pub fn load(path: &Path) -> Result<Engine, String> {
        let c = CString::new(path.as_os_str().as_bytes()).map_err(|_| "the model path contains a NUL byte".to_string())?;
        let mut ctx: *mut Ctx = std::ptr::null_mut();
        let mut err = [0u8; ERRLEN];
        // SAFETY: `c` is a NUL-terminated string that outlives the call; `ctx` and `err` are valid
        // for writes of the sizes passed; the function catches every C++ exception.
        let rc = unsafe { vfw_init(c.as_ptr(), &mut ctx, err.as_mut_ptr().cast(), ERRLEN) };
        if rc != 0 || ctx.is_null() {
            let m = message(&err);
            return Err(if m.is_empty() { format!("the engine failed to load the model (code {rc})") } else { m });
        }
        Ok(Engine { ctx })
    }

    /// True if the model can detect and transcribe languages other than English. A model that
    /// only knows English (whisper's `.en` files) cannot, and [`detect`](Engine::detect) fails on it.
    pub fn is_multilingual(&self) -> bool {
        // SAFETY: `self.ctx` is live.
        unsafe { vfw_is_multilingual(self.ctx) == 1 }
    }

    /// Prove the model computes real numbers: one encoder pass and one decoder step on a test
    /// tone, every output tested. Works for every model, English-only ones included. A damaged
    /// file that still loads fails here in seconds instead of running a whole decode on NaN.
    pub fn check_usable(&mut self, threads: usize) -> Result<(), String> {
        let mut err = [0u8; ERRLEN];
        let threads = c_int::try_from(threads.max(1)).unwrap_or(1);
        // SAFETY: `self.ctx` is live; `err` is valid for writes of ERRLEN bytes; the function
        // catches every C++ exception.
        let rc = unsafe { vfw_check(self.ctx, threads, err.as_mut_ptr().cast(), ERRLEN) };
        if rc != 0 {
            let m = message(&err);
            return Err(if m.is_empty() { format!("the model check failed (code {rc})") } else { m });
        }
        Ok(())
    }

    /// Detect the spoken language of the first 30 seconds of `samples` (16 kHz mono).
    pub fn detect(&mut self, samples: &[f32], threads: usize) -> Result<Detected, String> {
        let n = c_int::try_from(samples.len().min(30 * 16_000)).unwrap_or(0);
        let mut top = [0 as c_char; 16];
        let mut top_prob = 0f32;
        let mut err = [0u8; ERRLEN];
        let threads = c_int::try_from(threads.max(1)).unwrap_or(1);
        // SAFETY: `self.ctx` is live; `samples` is valid for `n` floats (n is at most its length);
        // `top`, `top_prob` and `err` are valid for writes of the sizes passed; the function
        // catches every C++ exception.
        let rc = unsafe { vfw_detect(self.ctx, samples.as_ptr(), n, threads, top.as_mut_ptr(), top.len(), &mut top_prob, err.as_mut_ptr().cast(), ERRLEN) };
        if rc != 0 {
            let m = message(&err);
            return Err(if m.is_empty() { format!("language detection failed (code {rc})") } else { m });
        }
        // SAFETY: on success `top` holds a NUL-terminated string.
        let code = unsafe { CStr::from_ptr(top.as_ptr()) }.to_string_lossy().into_owned();
        Ok(Detected { code, prob: top_prob })
    }

    /// Transcribe 16 kHz mono samples. `language` is a code such as `en`, or `None` to detect it.
    pub fn run(&mut self, samples: &[f32], threads: usize, language: Option<&str>, progress: Option<Progress>) -> Result<(), String> {
        let n = c_int::try_from(samples.len()).map_err(|_| "the audio is too long for the engine (over 37 hours)".to_string())?;
        let lang = match language {
            Some(l) => Some(CString::new(l).map_err(|_| "bad language".to_string())?),
            None => None,
        };
        let mut err = [0u8; ERRLEN];
        let threads = c_int::try_from(threads.max(1)).unwrap_or(1);
        // SAFETY: `self.ctx` is live; `samples` is valid for `n` floats; `lang` is NUL-terminated
        // or null; the callback is an `extern "C"` function that does not unwind; the function
        // catches every C++ exception.
        let rc = unsafe { vfw_run(self.ctx, samples.as_ptr(), n, threads, lang.as_ref().map_or(std::ptr::null(), |l| l.as_ptr()), progress, err.as_mut_ptr().cast(), ERRLEN) };
        if rc != 0 {
            let m = message(&err);
            return Err(if m.is_empty() { format!("the engine failed (code {rc})") } else { m });
        }
        Ok(())
    }

    /// The segments of the last [`run`](Engine::run), in order.
    pub fn segments(&self) -> Vec<Raw> {
        // SAFETY: `self.ctx` is live.
        let n = unsafe { vfw_n_segments(self.ctx) };
        let mut out = Vec::new();
        for i in 0..n.max(0) {
            let (mut t0, mut t1, mut no_speech) = (0i64, 0i64, 0f32);
            let mut text: *const c_char = std::ptr::null();
            // SAFETY: `self.ctx` is live and the out-pointers are valid; on success `text` points
            // at a NUL-terminated string that stays valid until the next run or free, and is
            // copied before either.
            let rc = unsafe { vfw_segment(self.ctx, i, &mut t0, &mut t1, &mut text, &mut no_speech) };
            if rc == 0 && !text.is_null() {
                let s = unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned();
                out.push(Raw { t0_cs: t0, t1_cs: t1, text: s, no_speech });
            }
        }
        out
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: `self.ctx` came from `vfw_init` and is freed exactly once.
        unsafe { vfw_free(self.ctx) };
    }
}

/// The whisper.cpp release the engine is built from.
#[cfg(test)]
pub fn version() -> String {
    extern "C" {
        fn vfw_engine_version() -> *const c_char;
    }
    // SAFETY: returns a pointer to a static NUL-terminated string.
    unsafe { CStr::from_ptr(vfw_engine_version()) }.to_string_lossy().into_owned()
}

/// Make the engine throw a C++ exception inside its guard and return what comes back: the error
/// code and message. Used only by the tests, to prove an exception never unwinds into Rust.
#[cfg(test)]
pub fn exception_selftest() -> (i32, String) {
    extern "C" {
        fn vfw_selftest_exception(err: *mut c_char, errlen: usize) -> c_int;
    }
    let mut err = [0u8; ERRLEN];
    // SAFETY: `err` is valid for writes of ERRLEN bytes.
    let rc = unsafe { vfw_selftest_exception(err.as_mut_ptr().cast(), ERRLEN) };
    (rc, message(&err))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thrown_exception_comes_back_as_an_error_code() {
        let (rc, msg) = exception_selftest();
        assert_eq!(rc, 2);
        assert!(msg.contains("exception"), "{msg}");
    }

    #[test]
    fn language_codes_are_known_or_not() {
        for ok in ["en", "de", "fr", "yue"] {
            assert!(lang_known(ok), "{ok}");
        }
        for bad in ["xx", "zz", "e", "", "english-ish"] {
            assert!(!lang_known(bad), "{bad}");
        }
    }

    #[test]
    fn the_engine_is_the_pinned_release() {
        assert_eq!(version(), "1.9.6");
    }

    #[test]
    fn a_file_that_is_not_a_model_does_not_load() {
        let d = std::env::temp_dir().join(format!("vframe-engine-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // garbage, an empty file, and a file with the right-looking magic but nothing after it
        for (name, bytes) in [("garbage.bin", b"this is not a model at all, just text".to_vec()), ("empty.bin", Vec::new()), ("magic.bin", b"lmgg\x00\x00\x00\x00".to_vec())] {
            let p = d.join(name);
            std::fs::write(&p, bytes).unwrap();
            let err = Engine::load(&p).err().unwrap_or_else(|| panic!("{name} loaded"));
            assert!(!err.is_empty(), "{name}: empty error");
        }
        assert!(Engine::load(&d.join("missing.bin")).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The model check that every model gets (an English-only one included, which skips language
    /// detection): a model whose mel filters are NaN loads and is refused by it in seconds, and
    /// an intact one passes. Runs only when `VFRAME_TEST_MODEL` names a real model file.
    #[test]
    fn a_damaged_model_that_loads_fails_the_model_check_and_an_intact_one_passes() {
        let Some(path) = std::env::var_os("VFRAME_TEST_MODEL").map(std::path::PathBuf::from).filter(|p| p.is_file()) else {
            eprintln!("skipped: VFRAME_TEST_MODEL does not name a model file");
            return;
        };
        let mut bytes = std::fs::read(&path).unwrap();
        let d = std::env::temp_dir().join(format!("vframe-engine-nan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for b in bytes.iter_mut().skip(64).take(4096) {
            *b = 0xFF;
        }
        let bad = d.join("nan.bin");
        std::fs::write(&bad, &bytes).unwrap();
        let started = std::time::Instant::now();
        let mut e = Engine::load(&bad).expect("a model with a damaged filterbank still loads");
        let err = e.check_usable(2).expect_err("a damaged model must fail the check");
        assert!(err.contains("gives no usable output (not a number)"), "{err}");
        assert!(started.elapsed() < std::time::Duration::from_secs(30), "{:?}", started.elapsed());
        drop(e);
        std::fs::remove_dir_all(&d).unwrap();
        Engine::load(&path).unwrap().check_usable(2).expect("an intact model passes the check");
    }
}
