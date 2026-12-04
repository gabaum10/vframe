//! The built-in engine: whisper.cpp compiled into vframe (cargo feature `transcribe`).

use std::path::Path;

use super::backend::{Failure, Heard, Options, Raw, Stretch, Transcriber};
use super::{audio, cpu, engine, language, peak, SILENCE_PEAK};

pub struct Embedded;

extern "C" fn on_progress(percent: std::os::raw::c_int) {
    super::report_progress(percent.clamp(0, 100) as u32);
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
        // Listen for the language first, by whisper's own detection, one stretch at a time. The
        // run uses the language decided from that, never the engine's own guess: on a recording
        // that switched language, the engine's own detection run lost the English at its start.
        let multilingual = e.is_multilingual();
        let heard = if multilingual {
            let per_ms = audio::SAMPLE_RATE / 1000;
            let mut stretches = Vec::new();
            for (a, b) in language::stretches(samples.len()) {
                if peak(&samples[a..b]) < SILENCE_PEAK {
                    continue;
                }
                let d = e.detect(&samples[a..b], opts.threads).map_err(Failure::Run)?;
                stretches.push(Stretch { start_ms: (a / per_ms) as u64, end_ms: (b / per_ms) as u64, code: d.code, prob: d.prob });
            }
            Heard::Stretches(stretches)
        } else {
            Heard::EnglishOnly
        };
        // Detection proves the encoder and the language logits are finite. When it did not run (an
        // English-only model, or no stretch with sound to listen to), prove the model directly, before
        // the long decode.
        if !matches!(&heard, Heard::Stretches(v) if !v.is_empty()) {
            e.check_usable(opts.threads).map_err(Failure::Run)?;
        }
        let lang = (opts.judge)(&heard).map_err(Failure::Refused)?;
        e.run(samples, opts.threads, lang.as_deref(), Some(on_progress)).map_err(Failure::Run)?;
        Ok(e.segments().into_iter().map(|r| Raw { t0_cs: r.t0_cs, t1_cs: r.t1_cs, text: r.text, no_speech: r.no_speech }).collect())
    }
}
