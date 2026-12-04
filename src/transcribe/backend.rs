//! The one boundary between vframe and a speech engine.
//!
//! A [`Transcriber`] takes 16 kHz mono samples and a model file and returns segments with times, or
//! a precise error. Everything around it is shared by every engine: the `--transcript` flag, the
//! model lookup and `vframe model install`, the audio decode, the segment filtering, the
//! all-or-nothing write and every refusal. Two engines sit behind it:
//!
//! * `embedded`: whisper.cpp compiled into the binary (cargo feature `transcribe`);
//! * `external`: the `whisper-cli` program run as a subprocess (cargo feature
//!   `transcribe-external`).

use std::path::Path;

/// One recognized stretch of speech, times in units of 10 ms from the start of the samples.
#[derive(Debug, Clone, PartialEq)]
pub struct Raw {
    pub t0_cs: i64,
    pub t1_cs: i64,
    pub text: String,
    /// The engine's probability that this is not speech, 0.0 if it does not say.
    pub no_speech: f32,
}

/// What an engine is asked to do besides the samples and the model.
pub struct Options<'a> {
    pub threads: usize,
    /// Called once, after the engine has listened for the language and before it transcribes, with
    /// what it heard. `Ok` says which language to transcribe in (`None`: the engine's own choice,
    /// for an engine that detects it when none is given);
    /// `Err` is a refusal, and the engine stops with [`Failure::Refused`].
    pub judge: &'a dyn Fn(&Heard) -> Result<Option<String>, String>,
}

/// One stretch of the audio (at most 30 s) whose language the engine detected.
#[derive(Debug, Clone, PartialEq)]
pub struct Stretch {
    /// Where the stretch is in the audio, in milliseconds from its start.
    pub start_ms: u64,
    pub end_ms: u64,
    /// The most likely language, as a code such as `en`, and how likely, 0.0 to 1.0.
    pub code: String,
    pub prob: f32,
}

/// What an engine could tell about the language of the audio before transcribing it.
#[derive(Debug, Clone, PartialEq)]
pub enum Heard {
    /// The detected language of stretches of the audio, in order. Stretches that are silent are
    /// not checked, so the list can be empty.
    #[cfg_attr(not(feature = "transcribe"), allow(dead_code))]
    Stretches(Vec<Stretch>),
    /// The model only knows English (whisper's `.en` models), so it cannot tell.
    #[cfg_attr(not(feature = "transcribe"), allow(dead_code))]
    EnglishOnly,
    /// The engine does not say which language it heard.
    #[cfg_attr(feature = "transcribe", allow(dead_code))]
    Unknown,
}

/// Why an engine did not produce segments.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// The model could not be loaded (corrupt, cut short, not a whisper.cpp model). Only the
    /// built-in engine can tell this from any other failure.
    #[cfg_attr(not(feature = "transcribe"), allow(dead_code))]
    Load(String),
    /// The engine failed while working.
    Run(String),
    /// The language check refused the run (the text is the whole refusal).
    Refused(String),
}

pub trait Transcriber {
    /// A short name for messages: "built-in engine" or "whisper-cli".
    fn name(&self) -> &'static str;

    /// Refuse, before anything is written, if this engine cannot run here: the CPU lacks features,
    /// the program is missing or unusable. The text is the refusal, without the `vframe: ` prefix.
    fn check(&self) -> Result<(), String>;

    /// Refuse, before anything is written, a language code this engine does not know. Called only
    /// when `--language` names a code (not `auto`). An engine that cannot tell leaves it to the run.
    fn check_language(&self, _code: &str) -> Result<(), String> {
        Ok(())
    }

    /// Transcribe `samples` (16 kHz mono, floats in [-1, 1)) with the model file at `model`.
    fn transcribe(&mut self, model: &Path, samples: &[f32], opts: &Options) -> Result<Vec<Raw>, Failure>;
}

/// The engine this build has: the built-in one if it is compiled in, the external one otherwise.
#[cfg(feature = "transcribe")]
pub fn default_backend() -> Box<dyn Transcriber> {
    Box::new(super::embedded::Embedded)
}

#[cfg(all(feature = "transcribe-external", not(feature = "transcribe")))]
pub fn default_backend() -> Box<dyn Transcriber> {
    Box::new(super::external::External::from_env())
}

/// How many threads an engine gets: the cores, up to four (whisper.cpp's own default).
pub fn default_threads() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get()).min(4)
}
