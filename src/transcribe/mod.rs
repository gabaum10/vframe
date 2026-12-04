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

/// A stretch of this many milliseconds or more with sound in it and no recognized speech is
/// reported: an engine can silently skip a stretch of a long recording.
const GAP_WARN_MS: u64 = 15_000;

/// A stretch counts as having sound in it when its loudest sample is this loud (about -30 dBFS,
/// thirty times the silence gate): clearly more than noise floor.
const GAP_SOUND_PEAK: f32 = SILENCE_PEAK * 30.0;

/// This many consecutive segments with identical text is an engine stuck repeating itself, not
/// speech.
const REPEAT_LIMIT: usize = 3;

fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0f32, |a, &x| a.max(x.abs()))
}

/// What the engine's segments become: the kept segments in video time, and the lines to print to
/// stderr (without a newline) about what could not be vouched for.
struct Assembled {
    segs: Vec<outfmt::Segment>,
    warnings: Vec<String>,
}

/// Turn the engine's segments for the span into the transcript's segments, and check them against
/// the audio they came from.
///
/// * Segments that are no speech (the engine's own no-speech probability, or a sound annotation)
///   are dropped.
/// * Three or more consecutive kept segments with identical text are an engine loop: the result is
///   an error, because a transcript with a stretch repeated is wrong, and nothing says so.
/// * A stretch of 15 s or more with sound in it and no segment is a warning, because an engine can
///   skip a stretch.
/// * Audio shorter than the span is a note, since the transcript then covers less than was asked.
fn assemble(raw: Vec<backend::Raw>, samples: &[f32], start_ms: u64, dur_ms: u64) -> Result<Assembled, String> {
    let segs: Vec<outfmt::Segment> = raw
        .into_iter()
        .filter_map(|r| {
            let text = outfmt::clean(&r.text);
            if outfmt::is_non_speech(&text) || r.no_speech > NO_SPEECH_MAX {
                return None;
            }
            let t0 = start_ms + (r.t0_cs.max(0) as u64) * 10;
            let t1 = (start_ms + (r.t1_cs.max(0) as u64) * 10).max(t0);
            Some(outfmt::Segment { start_ms: t0, end_ms: t1, text })
        })
        .collect();

    if let Some(w) = segs.windows(REPEAT_LIMIT).find(|w| w.iter().all(|g| g.text == w[0].text)) {
        return Err(format!("the speech engine repeated itself at {}..{}; the transcript would be wrong", secs_of(w[0].start_ms), secs_of(w[REPEAT_LIMIT - 1].end_ms)));
    }

    let mut warnings = Vec::new();
    let per_ms = audio::SAMPLE_RATE / 1000;
    let have_ms = (samples.len() / per_ms) as u64;
    let covered_ms = have_ms.min(dur_ms);
    if samples.len() + audio::SAMPLE_RATE < (dur_ms as usize).saturating_mul(per_ms) {
        warnings.push(format!("vframe: note: the audio ends at {}s; the transcript covers {}..{}", secs_of(start_ms + have_ms), secs_of(start_ms), secs_of(start_ms + have_ms)));
    }

    // the stretches no segment covers: before the first, between two, after the last
    let mut cursor = 0u64;
    let mut gaps: Vec<(u64, u64)> = Vec::new();
    for g in &segs {
        let (a, b) = (g.start_ms.saturating_sub(start_ms).min(covered_ms), g.end_ms.saturating_sub(start_ms).min(covered_ms));
        if a > cursor {
            gaps.push((cursor, a));
        }
        cursor = cursor.max(b);
    }
    if covered_ms > cursor {
        gaps.push((cursor, covered_ms));
    }
    for (a, b) in gaps {
        if b - a >= GAP_WARN_MS && peak(&samples[a as usize * per_ms..b as usize * per_ms]) >= GAP_SOUND_PEAK {
            warnings.push(format!(
                "vframe: warning: no speech recognized in {}..{} although there is sound there; the transcript may be missing words in that stretch",
                secs_of(start_ms + a),
                secs_of(start_ms + b)
            ));
        }
    }
    Ok(Assembled { segs, warnings })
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
    let Assembled { segs, warnings } = match assemble(raw, &samples, plan.start_ms, plan.dur_ms) {
        Ok(a) => a,
        Err(why) => return die(format!("{why}. No transcript was written").as_bytes()),
    };
    drop(samples);
    if segs.is_empty() {
        return die(&cat(&[b"no speech recognized in ", plan.start.as_bytes(), b"..", plan.end.as_bytes(), b" of ", &name, b". No transcript was written"]));
    }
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

    #[test]
    fn a_long_stretch_with_sound_and_no_speech_is_a_warning_and_a_quiet_one_is_not() {
        // 60 s of audio from 100 s into the video: speech 0..2 s, then sound 2..40 s with no segment
        let samples = audio_with_sound(60, &[(0, 40)]);
        let a = assemble(vec![raw(0, 2, " Hello.", 0.0), raw(40, 42, " Again.", 0.0)], &samples, 100_000, 60_000).unwrap();
        assert_eq!(a.warnings, vec!["vframe: warning: no speech recognized in 102.000..140.000 although there is sound there; the transcript may be missing words in that stretch".to_string()]);
        assert_eq!(a.segs.len(), 2);
        // the same gaps over silence say nothing: nothing to miss
        let quiet = audio_with_sound(60, &[]);
        assert!(assemble(vec![raw(0, 2, " Hello.", 0.0), raw(40, 42, " Again.", 0.0)], &quiet, 100_000, 60_000).unwrap().warnings.is_empty());
        // a stretch after the last segment counts too
        let a = assemble(vec![raw(0, 2, " Hello.", 0.0)], &audio_with_sound(60, &[(10, 60)]), 0, 60_000).unwrap();
        assert_eq!(a.warnings.len(), 1);
        assert!(a.warnings[0].contains("2.000..60.000"), "{:?}", a.warnings);
        // under the limit says nothing; exactly the limit warns
        let loud = audio_with_sound(30, &[(0, 30)]);
        assert!(assemble(vec![raw(0, 2, " A.", 0.0), raw(16, 18, " B.", 0.0)], &loud, 0, 30_000).unwrap().warnings.is_empty());
        assert_eq!(assemble(vec![raw(0, 2, " A.", 0.0), raw(17, 19, " B.", 0.0)], &loud, 0, 30_000).unwrap().warnings.len(), 1);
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
