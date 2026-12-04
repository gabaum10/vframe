//! The built-in engine: whisper.cpp compiled into vframe (cargo feature `transcribe`).

use std::path::Path;

use super::backend::{Failure, Options, Raw, Transcriber};
use super::{cpu, engine};

pub struct Embedded;

extern "C" fn on_progress(percent: std::os::raw::c_int) {
    super::report_progress(percent.max(0) as u32);
}

impl Transcriber for Embedded {
    fn name(&self) -> &'static str {
        "built-in speech engine"
    }

    /// The CPU check that must pass before the engine is touched for any reason.
    fn check(&self) -> Result<(), String> {
        let missing = cpu::missing();
        if missing.is_empty() {
            Ok(())
        } else {
            Err(cpu::refusal(&missing))
        }
    }

    fn check_language(&self, code: &str) -> Result<(), String> {
        if engine::lang_known(code) {
            Ok(())
        } else {
            Err(format!("unknown language: {code} (use a code the speech engine knows, such as en, de or fr, or auto)"))
        }
    }

    fn transcribe(&mut self, model: &Path, samples: &[f32], opts: &Options) -> Result<Vec<Raw>, Failure> {
        let mut e = engine::Engine::load(model).map_err(Failure::Load)?;
        e.run(samples, opts.threads, opts.language, Some(on_progress)).map_err(Failure::Run)?;
        Ok(e.segments().into_iter().map(|r| Raw { t0_cs: r.t0_cs, t1_cs: r.t1_cs, text: r.text, no_speech: r.no_speech }).collect())
    }
}
