//! What vframe does about the spoken language.
//!
//! The speech engine transcribes a whole run in one language, so the language is settled before
//! it starts. A multilingual model can listen first: [`stretches`] picks which pieces of the audio
//! it listens to, and [`decide`] turns what it heard into the language to transcribe in, the lines
//! to print on stderr, or a refusal. This file has no engine in it, so every rule here is tested
//! without one.
//!
//! The rules:
//!
//! * With no `--language`, vframe never refuses on language. It transcribes in the language most
//!   of the checked stretches sound like and says what it heard.
//! * With `--language X`, it refuses only when the audio is clearly in something else: in every
//!   stretch checked, the language the engine thinks most likely is not X and is at least
//!   [`SURE_ENOUGH`] likely. A stretch the engine is unsure of, or one that is X, keeps the run.
//! * A model that only knows English cannot listen: that is a warning, and `--language` naming
//!   anything but English is refused, because the model cannot do it.

use super::audio::SAMPLE_RATE;
use super::backend::{Heard, Stretch};
use super::secs_of;

/// The engine listens to 30 seconds at a time, so a stretch is up to 30 seconds.
const STRETCH_SAMPLES: usize = 30 * SAMPLE_RATE;

/// A recording is listened to in at most this many stretches, spread evenly over it, so the time
/// spent listening is bounded (each stretch costs a few seconds).
const MAX_STRETCHES: usize = 12;

/// A last stretch shorter than this is too little to tell a language from, and is not listened to
/// unless it is the only one.
const MIN_TAIL_SAMPLES: usize = 5 * SAMPLE_RATE;

/// Another language counts as what a stretch is in when the engine thinks it at least this likely
/// (half).
const SURE_ENOUGH: f32 = 0.5;

/// A stretch whose best language is under this likely (70%) is one the engine is unsure of.
const UNSURE: f32 = 0.7;

/// How many runs of a language a line lists before it stops.
const MAX_RUNS: usize = 6;

/// The pieces of audio of `n_samples` samples to listen to: sample ranges, in order, each at most
/// 30 s, at most [`MAX_STRETCHES`] of them.
#[cfg_attr(not(feature = "transcribe"), allow(dead_code))]
pub fn stretches(n_samples: usize) -> Vec<(usize, usize)> {
    let mut all: Vec<(usize, usize)> = (0..n_samples.div_ceil(STRETCH_SAMPLES)).map(|i| (i * STRETCH_SAMPLES, ((i + 1) * STRETCH_SAMPLES).min(n_samples))).collect();
    if all.len() > 1 && all.last().is_some_and(|&(a, b)| b - a < MIN_TAIL_SAMPLES) {
        all.pop();
    }
    if all.len() > MAX_STRETCHES {
        let last = all.len() - 1;
        all = (0..MAX_STRETCHES).map(|i| all[i * last / (MAX_STRETCHES - 1)]).collect();
    }
    all
}

/// What to do about the language.
#[derive(Debug, PartialEq)]
pub struct Decision {
    /// The language to transcribe in; `None` leaves it to the engine.
    pub language: Option<String>,
    /// Lines for stderr, in order, without the newline.
    pub lines: Vec<String>,
    /// Set when the run must not go on: the whole refusal, without the `vframe: ` prefix.
    pub refusal: Option<String>,
}

/// A probability as a whole percent, always within 0% to 100%; a value that is not a number
/// counts as 0%.
fn pct(p: f32) -> String {
    let p = if p.is_finite() { p.clamp(0.0, 1.0) } else { 0.0 };
    format!("{}%", (p * 100.0).round() as i32)
}

fn stretches_of(n: usize) -> String {
    if n == 1 { "1 stretch".to_string() } else { format!("{n} stretches") }
}

/// `97%`, or `64% to 67%`.
fn range(probs: impl Iterator<Item = f32> + Clone) -> String {
    let lo = probs.clone().fold(f32::INFINITY, f32::min);
    let hi = probs.fold(0.0f32, f32::max);
    if pct(lo) == pct(hi) {
        pct(lo)
    } else {
        format!("{} to {}", pct(lo), pct(hi))
    }
}

/// The languages in `v` with how many stretches each has, most first; a tie goes to the one the
/// engine was surer of, then to the one heard first.
fn tally(v: &[Stretch]) -> Vec<(&str, usize)> {
    let mut t: Vec<(&str, usize, f32)> = Vec::new();
    for s in v {
        match t.iter_mut().find(|e| e.0 == s.code) {
            Some(e) => {
                e.1 += 1;
                e.2 += s.prob;
            }
            None => t.push((&s.code, 1, s.prob)),
        }
    }
    t.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.total_cmp(&a.2)));
    t.into_iter().map(|(c, n, _)| (c, n)).collect()
}

/// `en 0.000..30.000, pl 30.000..57.700`: the stretches in video time, neighbours with the same
/// language joined when they touch (sampled stretches with unchecked audio between them stay apart).
fn runs(v: &[Stretch], start_ms: u64) -> String {
    let mut out: Vec<(&str, u64, u64)> = Vec::new();
    for s in v {
        match out.last_mut() {
            Some(l) if l.0 == s.code && l.2 == s.start_ms => l.2 = s.end_ms,
            _ => out.push((&s.code, s.start_ms, s.end_ms)),
        }
    }
    let mut parts: Vec<String> = out.iter().take(MAX_RUNS).map(|(c, a, b)| format!("{c} {}..{}", secs_of(start_ms + a), secs_of(start_ms + b))).collect();
    if out.len() > MAX_RUNS {
        parts.push("and more".to_string());
    }
    parts.join(", ")
}

/// Decide the language of a run from what the engine heard. `requested` is `--language`'s code (or
/// `None`), `model` the model's file name, `start_ms` where the span starts in the video.
pub fn decide(heard: &Heard, requested: Option<&str>, model: &str, start_ms: u64) -> Decision {
    let go = |language: Option<String>, lines: Vec<String>| Decision { language, lines, refusal: None };
    let refuse = |why: String| Decision { language: None, lines: Vec::new(), refusal: Some(why) };
    match heard {
        Heard::Unknown => go(requested.map(str::to_string), vec!["vframe: detected language: not reported (this engine does not say which language it heard)".to_string()]),
        Heard::EnglishOnly => match requested {
            Some(x) if x != "en" => refuse(format!(
                "the speech model {model} only knows English, so it cannot transcribe in {x} as --language asks. No transcript was written. Use a multilingual model (the approved one, from vframe model install, is)"
            )),
            _ => go(
                Some("en".to_string()),
                vec![
                    "vframe: detected language: not detected (the model only knows English; transcribing as en)".to_string(),
                    format!("vframe: warning: {model} is an English-only model: it cannot tell which language is spoken, and speech in any other language will come out wrong"),
                ],
            ),
        },
        Heard::Stretches(v) if v.is_empty() => go(requested.map(str::to_string), vec!["vframe: detected language: not detected (no stretch of the audio that was checked had sound in it)".to_string()]),
        Heard::Stretches(v) => {
            let langs = tally(v);
            let top = langs[0].0;
            let n = v.len();
            if let Some(x) = requested {
                if v.iter().all(|s| s.code != x && s.prob >= SURE_ENOUGH) {
                    let others: Vec<&str> = langs.iter().map(|l| l.0).collect();
                    return refuse(format!(
                        "the audio is not in {x}: in {} the speech engine hears {} ({} sure). --language {x} would make a wrong transcript, so none was written. Name the language that is spoken, leave --language off to transcribe it as {top}, or, if the recording switches language, pull each language's span as its own run",
                        if n == 1 { "the stretch it checked".to_string() } else { format!("each of the {n} stretches it checked") },
                        others.join(" and "),
                        range(v.iter().map(|s| s.prob))
                    ));
                }
            }
            let sure = range(v.iter().map(|s| s.prob));
            let mut lines = Vec::new();
            if langs.len() == 1 {
                lines.push(format!("vframe: detected language: {top} ({sure} sure; {} checked)", stretches_of(n)));
            } else {
                lines.push(format!("vframe: detected language: {} (stretches of up to 30 s)", runs(v, start_ms)));
            }
            match requested {
                None => {
                    if langs.len() > 1 {
                        lines.push(format!(
                            "vframe: warning: this recording switches language, and the engine transcribes in one language per run: transcribing as {top}, so speech in the other language will be translated into {top} or come out wrong. To get each language right, pull each stretch as its own span with its own --language"
                        ));
                    } else if v.iter().any(|s| s.prob < UNSURE) {
                        lines.push(format!(
                            "vframe: note: the language detection is not sure of this audio ({sure}). If the recording switches language, the speech in the other language will be translated into {top} or come out wrong; check the transcript"
                        ));
                    }
                    go(Some(top.to_string()), lines)
                }
                Some(x) => {
                    let off = v.iter().filter(|s| s.code != x).count();
                    if off > 0 {
                        let which = if n == 1 { "the stretch checked does not".to_string() } else { format!("{off} of {n} checked stretches do not") };
                        lines.push(format!("vframe: warning: {which} sound like {x}; transcribing as {x}, as asked, so speech in another language will be translated into {x} or come out wrong"));
                    }
                    go(Some(x.to_string()), lines)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(a: u64, b: u64, code: &str, prob: f32) -> Stretch {
        Stretch { start_ms: a * 1000, end_ms: b * 1000, code: code.to_string(), prob }
    }
    fn heard(v: Vec<Stretch>) -> Heard {
        Heard::Stretches(v)
    }
    fn s(n: usize) -> usize {
        n * SAMPLE_RATE
    }

    #[test]
    fn a_percentage_is_never_nonsense() {
        for (p, want) in [(0.5f32, "50%"), (1.0, "100%"), (0.0, "0%"), (1.7, "100%"), (-0.2, "0%"), (f32::NAN, "0%"), (f32::INFINITY, "0%"), (f32::NEG_INFINITY, "0%")] {
            assert_eq!(pct(p), want, "{p}");
        }
        // range() over non-finite values still prints sane percentages, never the integer limits
        let r = range([f32::NAN, 0.5].into_iter());
        assert!(!r.contains("2147483647") && !r.contains("-"), "{r}");
    }

    #[test]
    fn stretches_are_30_second_pieces_and_a_short_tail_is_left_out() {
        assert_eq!(stretches(0), vec![]);
        assert_eq!(stretches(s(12)), vec![(0, s(12))]);
        assert_eq!(stretches(s(2)), vec![(0, s(2))]);
        assert_eq!(stretches(s(30)), vec![(0, s(30))]);
        assert_eq!(stretches(s(58)), vec![(0, s(30)), (s(30), s(58))]);
        assert_eq!(stretches(s(64)), vec![(0, s(30)), (s(30), s(60))]);
        assert_eq!(stretches(s(65)), vec![(0, s(30)), (s(30), s(60)), (s(60), s(65))]);
    }

    #[test]
    fn a_long_recording_is_listened_to_in_twelve_stretches_spread_over_it() {
        let v = stretches(s(3600));
        assert_eq!(v.len(), MAX_STRETCHES);
        assert_eq!(v[0].0, 0);
        assert_eq!(v.last().unwrap().1, s(3600));
        assert!(v.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 <= w[1].0));
        assert!(v.iter().all(|&(a, b)| b - a <= s(30)));
        // exactly twelve stretches' worth is listened to whole
        assert_eq!(stretches(s(360)).len(), 12);
        assert_eq!(stretches(s(361)).len(), 12);
    }

    #[test]
    fn no_language_asked_transcribes_in_what_it_heard_and_says_so() {
        let d = decide(&heard(vec![st(0, 12, "pl", 0.94)]), None, "m.bin", 0);
        assert_eq!(d, Decision { language: Some("pl".into()), lines: vec!["vframe: detected language: pl (94% sure; 1 stretch checked)".into()], refusal: None });
        let d = decide(&heard(vec![st(0, 30, "de", 0.9), st(30, 58, "de", 0.8)]), None, "m.bin", 0);
        assert_eq!(d.language.as_deref(), Some("de"));
        assert_eq!(d.lines, vec!["vframe: detected language: de (80% to 90% sure; 2 stretches checked)".to_string()]);
    }

    #[test]
    fn no_language_asked_never_refuses_not_even_on_a_recording_that_switches() {
        let v = heard(vec![st(0, 30, "en", 0.9), st(30, 60, "pl", 0.9), st(60, 90, "pl", 0.8)]);
        let d = decide(&v, None, "m.bin", 60_000);
        assert_eq!(d.refusal, None);
        assert_eq!(d.language.as_deref(), Some("pl"), "the language most stretches sound like");
        assert_eq!(d.lines[0], "vframe: detected language: en 60.000..90.000, pl 90.000..150.000 (stretches of up to 30 s)");
        assert!(d.lines[1].starts_with("vframe: warning: this recording switches language") && d.lines[1].contains("transcribing as pl"), "{:?}", d.lines);
        // a tie goes to the surer language, then to the first
        let t = heard(vec![st(0, 30, "en", 0.7), st(30, 60, "pl", 0.9)]);
        assert_eq!(decide(&t, None, "m", 0).language.as_deref(), Some("pl"));
        let t = heard(vec![st(0, 30, "en", 0.8), st(30, 60, "pl", 0.8)]);
        assert_eq!(decide(&t, None, "m", 0).language.as_deref(), Some("en"));
    }

    #[test]
    fn an_unsure_detection_is_a_note_and_still_a_transcript() {
        let d = decide(&heard(vec![st(0, 30, "en", 0.67), st(30, 58, "en", 0.64)]), None, "m.bin", 0);
        assert_eq!(d.refusal, None);
        assert_eq!(d.language.as_deref(), Some("en"));
        assert_eq!(d.lines[0], "vframe: detected language: en (64% to 67% sure; 2 stretches checked)");
        assert!(d.lines[1].starts_with("vframe: note: the language detection is not sure of this audio (64% to 67%)"), "{:?}", d.lines);
        assert_eq!(d.lines.len(), 2);
        // the line is at 70%: exactly 0.7 is sure enough for no note, just under it is a note
        assert_eq!(decide(&heard(vec![st(0, 30, "en", 0.7)]), None, "m", 0).lines.len(), 1);
        assert_eq!(decide(&heard(vec![st(0, 30, "en", 0.69)]), None, "m", 0).lines.len(), 2);
    }

    #[test]
    fn runs_join_only_stretches_that_touch() {
        // 0..30 and 300..330 are both en, but nobody listened to what lies between them
        let v = heard(vec![st(0, 30, "en", 0.9), st(300, 330, "en", 0.9), st(330, 360, "pl", 0.9)]);
        let d = decide(&v, None, "m", 0);
        assert_eq!(d.lines[0], "vframe: detected language: en 0.000..30.000, en 300.000..330.000, pl 330.000..360.000 (stretches of up to 30 s)");
        // neighbours are still joined
        let v = heard(vec![st(0, 30, "en", 0.9), st(30, 60, "en", 0.9), st(60, 90, "pl", 0.9)]);
        assert_eq!(decide(&v, None, "m", 0).lines[0], "vframe: detected language: en 0.000..60.000, pl 60.000..90.000 (stretches of up to 30 s)");
    }

    #[test]
    fn a_named_language_that_matches_is_just_reported() {
        let d = decide(&heard(vec![st(0, 12, "pl", 0.94)]), Some("pl"), "m.bin", 0);
        assert_eq!(d, Decision { language: Some("pl".into()), lines: vec!["vframe: detected language: pl (94% sure; 1 stretch checked)".into()], refusal: None });
    }

    #[test]
    fn a_named_language_the_audio_is_clearly_not_in_is_refused() {
        let d = decide(&heard(vec![st(0, 12, "en", 0.97)]), Some("pl"), "m.bin", 0);
        assert_eq!(d.language, None);
        assert!(d.lines.is_empty());
        let why = d.refusal.expect("refused");
        assert!(why.starts_with("the audio is not in pl: in the stretch it checked the speech engine hears en (97% sure). --language pl would make a wrong transcript, so none was written."), "{why}");
        assert!(why.contains("leave --language off to transcribe it as en"), "{why}");
        // every stretch of a longer recording says so, and two other languages are both named
        let v = heard(vec![st(0, 30, "de", 0.8), st(30, 60, "de", 0.9), st(60, 90, "fr", 0.6)]);
        let why = decide(&v, Some("en"), "m.bin", 0).refusal.expect("refused");
        assert!(why.contains("each of the 3 stretches it checked the speech engine hears de and fr (60% to 90% sure)"), "{why}");
        assert!(why.contains("transcribe it as de"), "{why}");
        // exactly half sure is sure enough
        assert!(decide(&heard(vec![st(0, 12, "en", 0.5)]), Some("pl"), "m", 0).refusal.is_some());
    }

    #[test]
    fn a_named_language_is_not_refused_while_any_stretch_is_it_or_unsure() {
        // one stretch that is the named language: not refused, and the other is warned about
        let v = heard(vec![st(0, 30, "pl", 0.9), st(30, 60, "en", 0.9)]);
        let d = decide(&v, Some("pl"), "m", 0);
        assert_eq!((d.refusal, d.language.as_deref()), (None, Some("pl")));
        assert!(d.lines.iter().any(|l| l.contains("1 of 2 checked stretches do not sound like pl")), "{:?}", d.lines);
        // a stretch the engine is not sure of keeps the run
        let v = heard(vec![st(0, 30, "en", 0.9), st(30, 60, "en", 0.49)]);
        assert_eq!(decide(&v, Some("pl"), "m", 0).refusal, None);
        let d = decide(&heard(vec![st(0, 12, "fr", 0.29)]), Some("en"), "m", 0);
        assert_eq!((d.refusal, d.language.as_deref()), (None, Some("en")));
        assert!(d.lines.iter().any(|l| l.starts_with("vframe: warning: the stretch checked does not sound like en; transcribing as en, as asked")), "{:?}", d.lines);
    }

    #[test]
    fn an_english_only_model_warns_and_cannot_be_asked_for_another_language() {
        for asked in [None, Some("en")] {
            let d = decide(&Heard::EnglishOnly, asked, "ggml-x.en.bin", 0);
            assert_eq!(d.refusal, None);
            assert_eq!(d.language.as_deref(), Some("en"));
            assert_eq!(d.lines[0], "vframe: detected language: not detected (the model only knows English; transcribing as en)");
            assert_eq!(d.lines[1], "vframe: warning: ggml-x.en.bin is an English-only model: it cannot tell which language is spoken, and speech in any other language will come out wrong");
        }
        let why = decide(&Heard::EnglishOnly, Some("pl"), "ggml-x.en.bin", 0).refusal.expect("refused");
        assert!(why.starts_with("the speech model ggml-x.en.bin only knows English, so it cannot transcribe in pl as --language asks. No transcript was written"), "{why}");
    }

    #[test]
    fn an_engine_that_does_not_say_and_silent_stretches_still_say_something() {
        let d = decide(&Heard::Unknown, Some("de"), "m", 0);
        assert_eq!((d.language.as_deref(), d.refusal), (Some("de"), None));
        assert!(d.lines[0].starts_with("vframe: detected language: not reported"), "{:?}", d.lines);
        let d = decide(&heard(vec![]), None, "m", 0);
        assert_eq!((d.language, d.refusal), (None, None));
        assert!(d.lines[0].starts_with("vframe: detected language: not detected (no stretch"), "{:?}", d.lines);
        // a named language survives a result with nothing in it
        let d = decide(&heard(vec![]), Some("pl"), "m", 0);
        assert_eq!((d.language.as_deref(), d.refusal), (Some("pl"), None));
    }
}
