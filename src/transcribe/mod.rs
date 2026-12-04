//! Transcription: `--transcript` on `frames`, and the `model` command.
//!
//! This whole module exists only in a build with a transcription feature (`transcribe` or
//! `transcribe-external`). Its pieces:
//!
//! * [`backend`]: the one boundary to a speech engine (samples in, segments out);
//! * `embedded`, `engine`, `cpu`: the engine built into vframe (feature `transcribe`): whisper.cpp
//!   behind a C++ shim that catches every exception, and the CPU check that must pass before it
//!   is touched;
//! * `external`: the `whisper-cli` program run as a subprocess (feature `transcribe-external`);
//! * [`language`]: what is done about the spoken language (which stretches the engine listens to,
//!   what is printed, when a `--language` is refused);
//! * [`model`] and [`approved`]: finding and installing the speech model;
//! * [`audio`]: ffmpeg to a pipe, 16 kHz mono samples in memory;
//! * [`outfmt`]: the transcript formats and the all-or-nothing write;
//! * [`sha256`]: std-only SHA-256 for checking the model.
//!
//! Order of a `frames --transcript` run: every refusal that can be known up front ([`preflight`])
//! comes before anything is written; then the frames are pulled exactly as without the flag; then
//! the transcript is made and written whole, or not at all ([`run`]). The language check needs the
//! engine to listen, so it comes inside [`run`], after the frames: its refusal leaves them.

pub mod approved;
mod audio;
mod backend;
mod language;
#[cfg(feature = "transcribe")]
mod cpu;
#[cfg(feature = "transcribe")]
mod embedded;
#[cfg(feature = "transcribe")]
mod engine;
#[cfg(feature = "transcribe-external")]
mod external;
mod model;
mod outfmt;
mod sha256;

use std::ffi::OsString;
use std::io::IsTerminal;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::cmd::{cat, die, need, os, say, spawn_failed, warn, R};
use crate::sh::B;
#[cfg(feature = "transcribe")]
use crate::entry;
use crate::sh;

/// What the command line asked for.
#[derive(Default)]
pub struct Opts {
    on: bool,
    model: Option<B>,
    language: Option<B>,
}

/// `--transcript`, `--model PATH`, `--language CODE`: true if `args[*i]` was one of them.
pub fn flag(o: &mut Opts, args: &[B], i: &mut usize) -> R<bool> {
    match args[*i].as_slice() {
        b"--transcript" => {
            o.on = true;
            *i += 1;
        }
        b"--model" => {
            need(args, *i)?;
            o.model = Some(args[*i + 1].clone());
            *i += 2;
        }
        b"--language" => {
            need(args, *i)?;
            o.language = Some(args[*i + 1].clone());
            *i += 2;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// Everything a transcription needs, decided before anything is written.
pub struct Plan {
    backend: Box<dyn backend::Transcriber>,
    model: PathBuf,
    language: Option<String>,
    video: B,
    start: String,
    end: String,
    start_ms: u64,
    dur_ms: u64,
}

/// `Some(plan)` for a run with `--transcript`, `None` without it. With the flag this makes every
/// refusal that is known before writing: the span, the CPU, the model file, the audio stream.
pub fn preflight(o: &Opts, video: &[u8], start_sec: &str, end_sec: &str) -> R<Option<Plan>> {
    preflight_with(o, video, start_sec, end_sec, backend::default_backend())
}

/// [`preflight`] with a chosen engine.
fn preflight_with(o: &Opts, video: &[u8], start_sec: &str, end_sec: &str, backend: Box<dyn backend::Transcriber>) -> R<Option<Plan>> {
    if !o.on {
        if o.model.is_some() {
            return die(b"--model is for --transcript: add --transcript");
        }
        if o.language.is_some() {
            return die(b"--language is for --transcript: add --transcript");
        }
        return Ok(None);
    }
    let (Some(start_ms), Some(end_ms)) = (ms_of(start_sec), ms_of(end_sec)) else {
        return die(&cat(&[b"internal: bad transcript span: ", start_sec.as_bytes(), b"..", end_sec.as_bytes()]));
    };
    if end_ms <= start_ms {
        return die(&cat(&[
            b"--transcript needs <end> after <start>: it transcribes what is said from <start> to <end> (got ",
            start_sec.as_bytes(),
            b" to ",
            end_sec.as_bytes(),
            b")",
        ]));
    }
    let language = match &o.language {
        None => None,
        Some(l) => match language_code(l) {
            Some(code) => code,
            None => return die(&cat(&[b"bad language: ", l, b" (expected a code such as en or de, or auto)"])),
        },
    };
    // the engine's own check (the CPU, or the program being there) comes before the engine is
    // touched for any reason
    if let Err(e) = backend.check() {
        return die(e.as_bytes());
    }
    if let Some(code) = &language {
        if let Err(e) = backend.check_language(code) {
            return die(e.as_bytes());
        }
    }
    let flag = o.model.as_ref().map(|m| OsString::from_vec(m.clone()));
    let env = |k: &str| std::env::var_os(k);
    let chosen = match model::choose(flag.as_deref(), &env, cfg!(target_os = "macos")) {
        Ok(c) => c,
        Err(e) => return die(e.as_bytes()),
    };
    if let Err(e) = model::require_file(&chosen) {
        return die(e.as_bytes());
    }
    check_audio_stream(video)?;
    Ok(Some(Plan { backend, model: chosen.path, language, video: video.to_vec(), start: start_sec.to_string(), end: end_sec.to_string(), start_ms, dur_ms: end_ms - start_ms }))
}

/// `Some(None)` for auto-detection, `Some(Some(code))` for a code, `None` for something that is
/// neither.
fn language_code(l: &[u8]) -> Option<Option<String>> {
    if l == b"auto" {
        return Some(None);
    }
    if (2..=3).contains(&l.len()) && l.iter().all(u8::is_ascii_lowercase) {
        return Some(Some(String::from_utf8_lossy(l).into_owned()));
    }
    None
}

/// `12.345` as 12345.
fn ms_of(sec: &str) -> Option<u64> {
    let (whole, frac) = sec.split_once('.')?;
    if whole.is_empty() || frac.len() != 3 || !whole.bytes().all(|c| c.is_ascii_digit()) || !frac.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    whole.parse::<u64>().ok()?.checked_mul(1000)?.checked_add(frac.parse::<u64>().ok()?)
}

/// 12345 as `12.345`.
fn secs_of(ms: u64) -> String {
    format!("{}.{:03}", ms / 1000, ms % 1000)
}

/// Refuse a video with no audio stream before anything is written.
fn check_audio_stream(video: &[u8]) -> R<()> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "a:0", "-show_entries", "stream=codec_type", "-of", "csv=p=0"])
        .arg(os(&cat(&[b"file:", video])))
        .env("LC_NUMERIC", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .output();
    let name = sh::basename(video);
    match out {
        Err(e) => {
            spawn_failed("ffprobe", &e);
            die(&cat(&[b"cannot check ", &name, b" for an audio stream: ffprobe did not run. Nothing was written"]))
        }
        Ok(o) if !o.status.success() => die(&cat(&[b"ffprobe failed while checking ", &name, b" for an audio stream. Nothing was written"])),
        Ok(o) if sh::strip_nl(o.stdout.clone()).is_empty() => die(&cat(&[b"no audio stream in ", &name, b": there is nothing to transcribe. Nothing was written"])),
        Ok(_) => Ok(()),
    }
}

/// Progress from an engine that reports it. It may be called from the engine's own thread; a
/// failed write is ignored here, and a closed stdout ends the run at the next `say`.
#[cfg(feature = "transcribe")]
fn report_progress(percent: u32) {
    let percent = percent.min(100);
    let _ = entry::write_stdout(format!("vframe: transcribing... {percent}%\n").as_bytes());
}

/// Audio whose loudest sample is below this (about -60 dBFS) is silence. Speech engines invent
/// words for silence, so it is refused without asking one.
const SILENCE_PEAK: f32 = 0.001;

/// A segment the engine itself calls probably-not-speech (probability above this) is dropped, for
/// the engines that report it.
const NO_SPEECH_MAX: f32 = 0.6;

/// A stretch with no recognized speech is reported when it is at least this long (and has enough
/// sound in it, below). Three seconds is longer than the pauses in ordinary speech, and
/// short enough that a whole sentence the engine dropped (about four seconds at an
/// ordinary pace) is caught; shorter gaps are mostly pauses and the engine's own rounding of where
/// a segment ends.
const GAP_WARN_MS: u64 = 3_000;

/// Sound is measured in windows of this many milliseconds, each by its RMS level.
const SOUND_WINDOW_MS: usize = 100;

/// A window has sound in it when its RMS level is at least this (about -40 dBFS). Speech is
/// usually 10 to 25 dB above it; a quiet room, fan or computer hiss is usually 10 dB or more below
/// it. Level is all this looks at: it cannot tell speech from music, applause or a crowd.
const SOUND_RMS: f32 = 0.01;

/// A stretch counts as having sound in it when this many milliseconds of it, in whole windows, are
/// loud enough. A click or a cough is not a stretch of sound; a spoken word is.
const SOUND_MIN_MS: u64 = 1_000;

/// This many consecutive segments with identical text is an engine stuck repeating itself, not
/// speech.
const REPEAT_LIMIT: usize = 3;

fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0f32, |a, &x| a.max(x.abs()))
}

/// How many milliseconds of `samples` lie in windows of [`SOUND_WINDOW_MS`] whose RMS level is at
/// least [`SOUND_RMS`] (a last, shorter window counts as it is).
fn loud_ms(samples: &[f32]) -> u64 {
    let win = SOUND_WINDOW_MS * (audio::SAMPLE_RATE / 1000);
    samples
        .chunks(win)
        .filter(|w| (w.iter().map(|x| x * x).sum::<f32>() / w.len() as f32).sqrt() >= SOUND_RMS)
        .map(|w| (w.len() * 1000 / audio::SAMPLE_RATE) as u64)
        .sum()
}

/// What the engine's segments become: the kept segments in video time, and the lines to print to
/// stderr (without a newline) about what could not be vouched for.
struct Assembled {
    segs: Vec<outfmt::Segment>,
    warnings: Vec<String>,
}

/// One engine segment as a transcript segment, `base_ms` after the start of the video, or `None`
/// for a segment that is no speech (the engine's own no-speech probability, or a sound annotation).
fn keep(r: backend::Raw, base_ms: u64) -> Option<outfmt::Segment> {
    let text = outfmt::clean(&r.text);
    if outfmt::is_non_speech(&text) || r.no_speech > NO_SPEECH_MAX {
        return None;
    }
    let t0 = base_ms + (r.t0_cs.max(0) as u64) * 10;
    let t1 = (base_ms + (r.t1_cs.max(0) as u64) * 10).max(t0);
    Some(outfmt::Segment { start_ms: t0, end_ms: t1, text })
}

/// The first place where [`REPEAT_LIMIT`] consecutive segments say the same thing, as the error
/// that tells it.
fn repeated(segs: &[outfmt::Segment]) -> Option<String> {
    let w = segs.windows(REPEAT_LIMIT).find(|w| w.iter().all(|g| g.text == w[0].text))?;
    Some(format!("the speech engine repeated itself at {}..{}; the transcript would be wrong", secs_of(w[0].start_ms), secs_of(w[REPEAT_LIMIT - 1].end_ms)))
}

/// Turn the engine's segments for the span into the transcript's segments, and check them against
/// the audio they came from.
///
/// * Segments that are no speech are dropped.
/// * Three or more consecutive kept segments with identical text are an engine loop: the result is
///   an error, because a transcript with a stretch repeated is wrong, and nothing says so.
/// * Audio shorter than the span is a note, since the transcript then covers less than was asked.
///
/// The stretches with sound and no segment are [`unheard`], which the caller reports.
fn assemble(raw: Vec<backend::Raw>, samples: &[f32], start_ms: u64, dur_ms: u64) -> Result<Assembled, String> {
    let segs: Vec<outfmt::Segment> = raw.into_iter().filter_map(|r| keep(r, start_ms)).collect();
    if let Some(why) = repeated(&segs) {
        return Err(why);
    }
    let mut warnings = Vec::new();
    let per_ms = audio::SAMPLE_RATE / 1000;
    let have_ms = (samples.len() / per_ms) as u64;
    if samples.len() + audio::SAMPLE_RATE < (dur_ms as usize).saturating_mul(per_ms) {
        warnings.push(format!("vframe: note: the audio ends at {}s; the transcript covers {}..{}", secs_of(start_ms + have_ms), secs_of(start_ms), secs_of(start_ms + have_ms)));
    }
    Ok(Assembled { segs, warnings })
}

/// The stretches of the span, in video time, that have sound in them and that no segment covers:
/// before the first segment, between two, and after the last, each at least [`GAP_WARN_MS`] long
/// and with at least [`SOUND_MIN_MS`] of sound in it.
fn unheard(segs: &[outfmt::Segment], samples: &[f32], start_ms: u64, dur_ms: u64) -> Vec<(u64, u64)> {
    let per_ms = audio::SAMPLE_RATE / 1000;
    let covered_ms = ((samples.len() / per_ms) as u64).min(dur_ms);
    let mut cursor = 0u64;
    let mut gaps: Vec<(u64, u64)> = Vec::new();
    let mut sorted: Vec<&outfmt::Segment> = segs.iter().collect();
    sorted.sort_by_key(|g| g.start_ms);
    for g in sorted {
        let (a, b) = (g.start_ms.saturating_sub(start_ms).min(covered_ms), g.end_ms.saturating_sub(start_ms).min(covered_ms));
        if a > cursor {
            gaps.push((cursor, a));
        }
        cursor = cursor.max(b);
    }
    if covered_ms > cursor {
        gaps.push((cursor, covered_ms));
    }
    gaps.into_iter()
        .filter(|&(a, b)| b - a >= GAP_WARN_MS && loud_ms(&samples[a as usize * per_ms..b as usize * per_ms]) >= SOUND_MIN_MS)
        .map(|(a, b)| (start_ms + a, start_ms + b))
        .collect()
}

/// The warning for stretches that [`unheard`] found, or `None` if there are none.
fn unheard_warning(gaps: &[(u64, u64)]) -> Option<String> {
    if gaps.is_empty() {
        return None;
    }
    let ranges: Vec<String> = gaps.iter().map(|&(a, b)| format!("{}..{}", secs_of(a), secs_of(b))).collect();
    let (what, spans) = if gaps.len() == 1 { ("stretch", "that span") } else { ("stretches", "each of those spans") };
    Some(format!(
        "vframe: warning: no speech recognized in {} although there is sound there; the transcript may be missing words in that {what}. If the recording switches language, run {spans} on its own with its own --language",
        ranges.join(", ")
    ))
}

/// Transcribe the span of the plan and write `transcript-<start>-<end>.txt` and `.srt` into
/// `stemdir`. Either both files exist afterwards or neither does.
pub fn run(plan: &mut Plan, stemdir: &[u8]) -> R<Vec<PathBuf>> {
    let name = sh::basename(&plan.video);
    say(&cat(&[b"vframe: transcribing ", secs_of(plan.dur_ms).as_bytes(), b"s of ", &name, b" with ", plan.model.as_os_str().as_bytes(), b" (", plan.backend.name().as_bytes(), b")\n"]))?;

    let expected = (plan.dur_ms as usize).saturating_mul(audio::SAMPLE_RATE / 1000);
    let samples = match audio::decode(&plan.video, &plan.start, &secs_of(plan.dur_ms), expected) {
        Ok(s) => s,
        Err(audio::Failure::Spawn(e)) => {
            spawn_failed("ffmpeg", &e);
            return die(&cat(&[b"ffmpeg failed: decoding the audio of ", &name, b". No transcript was written"]));
        }
        Err(audio::Failure::Ffmpeg) => return die(&cat(&[b"ffmpeg failed: decoding the audio of ", &name, b". No transcript was written"])),
        Err(audio::Failure::Read(e)) => return die(format!("cannot read the audio from ffmpeg: {e}. No transcript was written").as_bytes()),
    };
    if peak(&samples) < SILENCE_PEAK && !samples.is_empty() {
        return die(&cat(&[b"no speech recognized in ", plan.start.as_bytes(), b"..", plan.end.as_bytes(), b" of ", &name, b": the audio is silent. No transcript was written"]));
    }
    if samples.is_empty() {
        return die(&cat(&[b"no audio in ", plan.start.as_bytes(), b"..", plan.end.as_bytes(), b" of ", &name, b" (past the end of the video?). No transcript was written"]));
    }

    // what the engine hears of the language is judged before it transcribes: the lines go to
    // stderr, and audio that is clearly not in the language asked for stops the run
    let model_name = plan.model.file_name().map_or_else(|| plan.model.display().to_string(), |n| n.to_string_lossy().into_owned());
    let (requested, start_ms) = (plan.language.clone(), plan.start_ms);
    let judge = |heard: &backend::Heard| -> Result<Option<String>, String> {
        let d = language::decide(heard, requested.as_deref(), &model_name, start_ms);
        if let Some(why) = d.refusal {
            return Err(why);
        }
        for l in &d.lines {
            warn(l.as_bytes());
        }
        Ok(d.language)
    };
    let opts = backend::Options { threads: backend::default_threads(), judge: &judge };
    let raw = match plan.backend.transcribe(&plan.model, &samples, &opts) {
        Ok(r) => r,
        Err(backend::Failure::Load(why)) => {
            return die(
                format!("cannot load the speech model {}: {why}\n  The file may be corrupt, cut short, or not a whisper.cpp ggml model. No transcript was written.", plan.model.display()).as_bytes(),
            );
        }
        Err(backend::Failure::Run(why)) => return die(format!("the speech engine failed: {why}. No transcript was written").as_bytes()),
        Err(backend::Failure::Refused(why)) => return die(why.as_bytes()),
    };

    // the audio stays until the segments are checked against it
    let Assembled { segs, mut warnings } = match assemble(raw, &samples, plan.start_ms, plan.dur_ms) {
        Ok(a) => a,
        Err(why) => return die(format!("{why}. No transcript was written").as_bytes()),
    };
    if segs.is_empty() {
        return die(&cat(&[b"no speech recognized in ", plan.start.as_bytes(), b"..", plan.end.as_bytes(), b" of ", &name, b". No transcript was written"]));
    }

    // what no segment covers although there is sound there is said: the transcript is written
    // regardless, and it may be missing speech
    warnings.extend(unheard_warning(&unheard(&segs, &samples, plan.start_ms, plan.dur_ms)));
    drop(samples);
    for w in &warnings {
        warn(w.as_bytes());
    }

    let dir = PathBuf::from(OsString::from_vec(stemdir.to_vec()));
    let base = format!("transcript-{}-{}", plan.start, plan.end);
    let txt = dir.join(format!("{base}.txt"));
    let srt = dir.join(format!("{base}.srt"));
    if let Err(e) = outfmt::write_all_or_nothing(&[(txt.clone(), outfmt::to_text(&segs).into_bytes()), (srt.clone(), outfmt::to_srt(&segs).into_bytes())]) {
        return die(format!("{e}. No transcript was written").as_bytes());
    }
    Ok(vec![txt, srt])
}

// ------------------------------------------------------------------------------ vframe model

const MODEL_USAGE: &[u8] = b"usage: vframe model install [--from FILE] | vframe model path | vframe model status";

/// `vframe model install [--from FILE]`, `vframe model path`, `vframe model status`.
pub fn cmd_model(args: &[B]) -> R<()> {
    let env = |k: &str| std::env::var_os(k);
    let dir = match model::model_dir(&env, cfg!(target_os = "macos")) {
        Ok(d) => d,
        Err(e) => return die(e.as_bytes()),
    };
    let dest = dir.join(approved::MODEL_FILE);
    match args.first().map(Vec::as_slice) {
        Some(b"path") if args.len() == 1 => say(&cat(&[dest.as_os_str().as_bytes(), b"\n"])),
        Some(b"status") if args.len() == 1 => {
            let state = match model::check_installed(&dest) {
                Ok(s) => s,
                Err(e) => return die(e.as_bytes()),
            };
            let (line, ok) = match &state {
                model::State::Verified => ("installed and verified".to_string(), true),
                model::State::NotInstalled => ("not installed (run: vframe model install)".to_string(), false),
                model::State::Different { why } => (format!("present but NOT the approved model: {why} (run: vframe model install)"), false),
            };
            say(&cat(&[
                format!("approved model: {} ({} bytes)\nlocation:       ", approved::MODEL_FILE, approved::MODEL_BYTES).as_bytes(),
                dest.as_os_str().as_bytes(),
                format!("\nstate:          {line}\n").as_bytes(),
            ]))?;
            if ok {
                Ok(())
            } else {
                Err(1)
            }
        }
        Some(b"install") => {
            let from = match args.get(1).map(Vec::as_slice) {
                None => None,
                Some(b"--from") if args.len() == 3 => {
                    need(args, 1)?;
                    Some(PathBuf::from(OsString::from_vec(args[2].clone())))
                }
                Some(_) => return die(MODEL_USAGE),
            };
            let how = match &from {
                Some(p) => model::Install::From(p),
                None => model::Install::Download,
            };
            if from.is_none() {
                say(&cat(&[b"vframe: downloading the approved speech model, once, from ", approved::MODEL_URL.as_bytes(), b"\n"]))?;
            }
            match model::install(&dir, how, from.is_none() && std::io::stderr().is_terminal()) {
                Ok(model::Outcome::AlreadyInstalled(p)) => say(&cat(&[b"vframe: the approved model is already installed and verified: ", p.as_os_str().as_bytes(), b"\n"])),
                Ok(model::Outcome::Installed(p)) => say(&cat(&[b"vframe: installed and verified (sha256 matches): ", p.as_os_str().as_bytes(), b"\n"])),
                Err(e) => die(e.as_bytes()),
            }
        }
        _ => die(MODEL_USAGE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn milliseconds_round_trip() {
        assert_eq!(ms_of("0.000"), Some(0));
        assert_eq!(ms_of("12.345"), Some(12_345));
        assert_eq!(ms_of("3723.450"), Some(3_723_450));
        for bad in ["", "1", "1.5", "1.5000", ".500", "a.000", "-1.000", "1.00x", "99999999999999999999.000"] {
            assert_eq!(ms_of(bad), None, "{bad:?}");
        }
        assert_eq!(secs_of(12_345), "12.345");
        assert_eq!(secs_of(60_000), "60.000");
        assert_eq!(secs_of(5), "0.005");
    }

    #[test]
    fn silence_is_below_the_gate_and_quiet_speech_is_not() {
        assert!(peak(&[0.0; 100]) < SILENCE_PEAK);
        assert!(peak(&[0.0, 0.0004, -0.0006]) < SILENCE_PEAK);
        assert!(peak(&[0.0, 0.01, -0.002]) >= SILENCE_PEAK);
        assert!(peak(&[]) < SILENCE_PEAK);
    }

    fn raw(t0_s: i64, t1_s: i64, text: &str, no_speech: f32) -> backend::Raw {
        backend::Raw { t0_cs: t0_s * 100, t1_cs: t1_s * 100, text: text.to_string(), no_speech }
    }

    /// `secs` seconds of audio, silent except for a loud tone from `loud.0` to `loud.1` seconds.
    fn audio_with_sound(secs: usize, loud: &[(usize, usize)]) -> Vec<f32> {
        let mut v = vec![0.0f32; secs * audio::SAMPLE_RATE];
        for &(a, b) in loud {
            for x in &mut v[a * audio::SAMPLE_RATE..b * audio::SAMPLE_RATE] {
                *x = 0.3;
            }
        }
        v
    }

    #[test]
    fn a_segment_the_engine_calls_probably_not_speech_is_dropped_and_the_rest_is_kept() {
        let samples = audio_with_sound(10, &[(0, 10)]);
        let a = assemble(vec![raw(0, 2, " Kept at half.", 0.5), raw(2, 4, " Dropped.", 0.7), raw(4, 6, " Kept at the limit.", NO_SPEECH_MAX), raw(6, 8, " Kept with none reported.", 0.0)], &samples, 0, 10_000).unwrap();
        let texts: Vec<&str> = a.segs.iter().map(|g| g.text.as_str()).collect();
        assert_eq!(texts, ["Kept at half.", "Kept at the limit.", "Kept with none reported."]);
        // a sound annotation is dropped whatever the engine says about it
        let a = assemble(vec![raw(0, 2, " [MUSIC]", 0.0), raw(2, 4, " Hello.", 0.0)], &samples, 0, 10_000).unwrap();
        assert_eq!(a.segs.len(), 1);
    }

    #[test]
    fn segment_times_are_times_in_the_video() {
        let samples = audio_with_sound(10, &[(0, 10)]);
        let a = assemble(vec![raw(1, 3, " Hello.", 0.0)], &samples, 60_000, 10_000).unwrap();
        assert_eq!((a.segs[0].start_ms, a.segs[0].end_ms), (61_000, 63_000));
    }

    #[test]
    fn three_identical_segments_in_a_row_are_an_engine_loop_and_an_error() {
        let samples = audio_with_sound(20, &[(0, 20)]);
        let looped = vec![raw(0, 2, " Hello.", 0.0), raw(2, 4, " Thank you.", 0.0), raw(4, 6, " Thank you.", 0.0), raw(6, 8, " Thank you.", 0.0), raw(8, 10, " Bye.", 0.0)];
        let err = assemble(looped, &samples, 100_000, 20_000).err().expect("a loop is refused");
        assert_eq!(err, "the speech engine repeated itself at 102.000..108.000; the transcript would be wrong");
        // two in a row are speech; so are three that are not in a row
        let ok = vec![raw(0, 2, " No.", 0.0), raw(2, 4, " No.", 0.0), raw(4, 6, " Yes.", 0.0), raw(6, 8, " No.", 0.0)];
        assert_eq!(assemble(ok, &samples, 0, 20_000).unwrap().segs.len(), 4);
        // segments the filter drops do not count towards, or break, a run
        let dropped_between = vec![raw(0, 2, " Go.", 0.0), raw(2, 4, " [MUSIC]", 0.0), raw(4, 6, " Go.", 0.0), raw(6, 8, " Go.", 0.9), raw(8, 10, " Go.", 0.0)];
        assert!(assemble(dropped_between, &samples, 0, 20_000).is_err());
    }

    /// What the run says about stretches with sound and no speech, for these segments.
    fn says(raws: Vec<backend::Raw>, samples: &[f32], start_ms: u64, dur_ms: u64) -> Option<String> {
        let a = assemble(raws, samples, start_ms, dur_ms).unwrap();
        unheard_warning(&unheard(&a.segs, samples, start_ms, dur_ms))
    }

    #[test]
    fn a_stretch_with_sound_and_no_speech_is_a_warning_that_names_the_time_and_says_what_to_do() {
        // 60 s of audio from 100 s into the video: speech 0..2 s, then sound 2..40 s with no segment
        let samples = audio_with_sound(60, &[(0, 40)]);
        let w = says(vec![raw(0, 2, " Hello.", 0.0), raw(40, 42, " Again.", 0.0)], &samples, 100_000, 60_000);
        assert_eq!(w.as_deref(), Some("vframe: warning: no speech recognized in 102.000..140.000 although there is sound there; the transcript may be missing words in that stretch. If the recording switches language, run that span on its own with its own --language"));
        // the same gaps over silence say nothing: nothing to miss
        let quiet = audio_with_sound(60, &[]);
        assert_eq!(says(vec![raw(0, 2, " Hello.", 0.0), raw(40, 42, " Again.", 0.0)], &quiet, 100_000, 60_000), None);
        // every gap counts: leading, between, trailing, and all of them are named in one warning
        let loud = audio_with_sound(30, &[(0, 30)]);
        let w = says(vec![raw(4, 6, " A.", 0.0), raw(10, 12, " B.", 0.0), raw(16, 18, " C.", 0.0)], &loud, 0, 30_000).unwrap();
        assert!(w.contains("in 0.000..4.000, 6.000..10.000, 12.000..16.000, 18.000..30.000 although"), "{w}");
        assert!(w.contains("in that stretches") && w.contains("each of those spans"), "{w}");
        // a stretch after the last segment counts too
        let w = says(vec![raw(0, 2, " Hello.", 0.0)], &audio_with_sound(60, &[(10, 60)]), 0, 60_000).unwrap();
        assert!(w.contains("2.000..60.000"), "{w}");
        // out of order, and C nested inside A: no 4..9 gap may appear
        let w = says(vec![raw(10, 12, " B.", 0.0), raw(0, 9, " A.", 0.0), raw(2, 4, " C.", 0.0)], &loud, 0, 30_000).unwrap();
        assert!(w.contains("in 12.000..30.000 although"), "{w}");
    }

    #[test]
    fn the_gap_threshold_is_three_seconds() {
        let loud = audio_with_sound(30, &[(0, 30)]);
        // a gap of 2.9 s says nothing; exactly 3 s warns (words at 0..1 s and after the gap)
        let seg = |t0: i64, t1: i64| backend::Raw { t0_cs: t0, t1_cs: t1, text: " X.".into(), no_speech: 0.0 };
        assert_eq!(says(vec![seg(0, 100), seg(390, 490)], &loud, 0, 4_900), None);
        assert!(says(vec![seg(0, 100), seg(400, 500)], &loud, 0, 5_000).unwrap().contains("in 1.000..4.000 although"));
    }

    /// Deterministic noise in [-1, 1].
    fn white(n: usize, seed: u64) -> Vec<f32> {
        let mut x = seed;
        (0..n)
            .map(|_| {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                ((x >> 33) as f32 / (1u64 << 30) as f32) - 1.0
            })
            .collect()
    }

    /// Pink noise (Paul Kellet's filter), scaled to `rms`.
    fn pink(n: usize, rms: f32) -> Vec<f32> {
        let (mut b0, mut b1, mut b2, mut b3, mut b4, mut b5, mut b6) = (0f32, 0f32, 0f32, 0f32, 0f32, 0f32, 0f32);
        let v: Vec<f32> = white(n, 7)
            .into_iter()
            .map(|w| {
                b0 = 0.99886 * b0 + w * 0.0555179;
                b1 = 0.99332 * b1 + w * 0.0750759;
                b2 = 0.96900 * b2 + w * 0.1538520;
                b3 = 0.86650 * b3 + w * 0.3104856;
                b4 = 0.55000 * b4 + w * 0.5329522;
                b5 = -0.7616 * b5 - w * 0.0168980;
                let out = b0 + b1 + b2 + b3 + b4 + b5 + b6 + w * 0.5362;
                b6 = w * 0.115926;
                out
            })
            .collect();
        scale_to_rms(v, rms)
    }

    fn scale_to_rms(mut v: Vec<f32>, rms: f32) -> Vec<f32> {
        let now = (v.iter().map(|x| x * x).sum::<f32>() / v.len() as f32).sqrt();
        for x in &mut v {
            *x *= rms / now;
        }
        v
    }

    /// What a run says about 20 s of `sound` after one short word: the engine found a word at the
    /// start, nothing after it.
    fn says_about(sound: Vec<f32>) -> Option<String> {
        says(vec![raw(0, 1, " Hello.", 0.0)], &sound, 0, 20_000)
    }

    #[test]
    fn what_the_warning_does_and_does_not_fire_on() {
        let n = 20 * audio::SAMPLE_RATE;
        // silence and quiet rooms do not warn: pink noise at room level (-50 dBFS) and louder
        // (-44 dBFS, a loud fan), hiss, and a few clicks
        assert_eq!(says_about(vec![0.0; n]), None);
        assert_eq!(says_about(pink(n, 0.003)), None);
        assert_eq!(says_about(pink(n, 0.006)), None);
        assert_eq!(says_about(scale_to_rms(white(n, 3), 0.003)), None);
        let mut clicks = vec![0.0f32; n];
        for t in [2usize, 6, 9, 13] {
            clicks[t * audio::SAMPLE_RATE] = 0.9;
        }
        assert_eq!(says_about(clicks), None);
        // Loud sound warns, whatever it is. Level is all this can see, so music, applause and a
        // crowd are indistinguishable here from speech the engine skipped, and each of them warns
        // (docs/languages.md says so): a chord, applause-like bursts of noise, and pink noise at a
        // level of loud background.
        let chord: Vec<f32> = (0..n).map(|i| [261.63f32, 329.63, 392.0].iter().map(|f| (2.0 * std::f32::consts::PI * f * i as f32 / 16000.0).sin()).sum::<f32>() * 0.08).collect();
        assert!(says_about(chord).is_some());
        let noise = white(n, 11);
        let applause: Vec<f32> = noise.iter().enumerate().map(|(i, x)| if (i / 1600) % 3 == 0 { x * 0.2 } else { x * 0.02 }).collect();
        assert!(says_about(applause).is_some());
        assert!(says_about(pink(n, 0.05)).is_some());
        assert!(says_about(pink(n, 0.0125)).is_some()); // -38 dBFS sound warns
        // a burst shorter than a second does not
        let mut short = vec![0.0f32; n];
        for x in &mut short[8 * audio::SAMPLE_RATE..8 * audio::SAMPLE_RATE + 14_400] {
            *x = 0.2;
        }
        assert_eq!(says_about(short), None);
        // a single loud word is a stretch of sound; a cough is not
        let mut word = vec![0.0f32; n];
        for x in &mut word[8 * audio::SAMPLE_RATE..9 * audio::SAMPLE_RATE] {
            *x = 0.2;
        }
        assert!(says_about(word.clone()).is_some());
        let mut cough = vec![0.0f32; n];
        cough[8 * audio::SAMPLE_RATE..8 * audio::SAMPLE_RATE + 4000].copy_from_slice(&word[..4000]);
        assert_eq!(says_about(cough), None);
    }

    #[test]
    fn audio_that_ends_before_the_span_does_is_a_note_not_a_missing_tail_warning() {
        let samples = audio_with_sound(30, &[(0, 30)]);
        let a = assemble(vec![raw(0, 29, " All there is.", 0.0)], &samples, 10_000, 100_000).unwrap();
        assert_eq!(a.warnings, vec!["vframe: note: the audio ends at 40.000s; the transcript covers 10.000..40.000".to_string()]);
        // a second short of the span is within what a decoder rounds
        let a = assemble(vec![raw(0, 29, " All there is.", 0.0)], &samples, 10_000, 30_500).unwrap();
        assert!(a.warnings.is_empty(), "{:?}", a.warnings);
    }

    #[test]
    fn language_codes() {
        assert_eq!(language_code(b"auto"), Some(None));
        assert_eq!(language_code(b"en"), Some(Some("en".to_string())));
        assert_eq!(language_code(b"yue"), Some(Some("yue".to_string())));
        for bad in [&b""[..], b"e", b"EN", b"english", b"e1", b"en-US"] {
            assert_eq!(language_code(bad), None, "{bad:?}");
        }
    }
}
