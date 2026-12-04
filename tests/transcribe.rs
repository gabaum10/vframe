//! Transcription, black box: `--transcript` and `vframe model`, in a build that has a transcription
//! feature. Every case runs the built `vframe` executable.
//!
//! Three kinds of case:
//!
//! * stub cases put recording stand-ins for `ffmpeg`, `ffprobe`, `curl` and `whisper-cli` ahead on
//!   `PATH`, so the exact arguments, the audio that reaches the engine and every file effect are
//!   checked with no network and no real engine;
//! * with the external engine (`transcribe-external`) those stubs cover a whole run, since the
//!   engine is a program `PATH` can replace;
//! * with the built-in engine (`transcribe`) the real-engine cases make a video with a spoken
//!   phrase (espeak-ng or flite) and need a model file: set `VFRAME_TEST_MODEL` to the approved
//!   model. If a tool or the model is missing the suite FAILS unless `VFRAME_SKIP_ENGINE_TESTS=1`
//!   skips them on purpose.
#![cfg(has_transcribe)]

mod common;

use common::{case, Cmd, Cx, Out};
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const REAL_ENGINE: bool = cfg!(feature = "transcribe");

/// The real-engine tests run one at a time. Each run puts several busy threads on every core, so
/// letting the test harness run them side by side on a small machine (a 4-vCPU CI runner) makes
/// them fight for the cores and take several times longer, and nothing they check needs overlap.
static ONE_ENGINE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn one_engine_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    // a test that failed while holding it must not fail every test after it
    ONE_ENGINE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner())
}

// ------------------------------------------------------------------------------------ stubs

const STUB_FFPROBE: &str = r#"#!/bin/sh
{ printf 'ffprobe'; for a in "$@"; do printf ' [%s]' "$a"; done; printf '\n'; } >> "$STUB_LOG"
case " $* " in
  *" a:0 "*)
    [ -n "${STUB_PROBE_EXIT:-}" ] && { echo "ffprobe: stub failure" >&2; exit "$STUB_PROBE_EXIT"; }
    [ "${STUB_NO_AUDIO:-}" = 1 ] || printf 'audio\n' ;;
  *stream=r_frame_rate*|*stream=avg_frame_rate*) printf '5/1\n' ;;
esac
"#;

/// Audio requests (output `pipe:1`) get `STUB_AUDIO_BYTES` bytes of a steady loud tone (silence if
/// `STUB_AUDIO_SILENT=1`); image requests get a stand-in image written to the last argument.
const STUB_FFMPEG: &str = r#"#!/bin/sh
{ printf 'ffmpeg'; for a in "$@"; do printf ' [%s]' "$a"; done; printf '\n'; } >> "$STUB_LOG"
for last; do :; done
if [ "$last" = "pipe:1" ]; then
  [ -n "${STUB_AUDIO_EXIT:-}" ] && { echo "ffmpeg: stub audio failure" >&2; exit "$STUB_AUDIO_EXIT"; }
  if [ "${STUB_AUDIO_SILENT:-}" = 1 ]; then head -c "${STUB_AUDIO_BYTES:-64000}" /dev/zero; else head -c "${STUB_AUDIO_BYTES:-64000}" /dev/zero | tr '\0' '\100'; fi
  exit 0
fi
out=${last#file:}
printf '\377\330\377\340stub-image\377\331' > "$out"
"#;

/// `--help` describes the options; a run records its arguments and how many bytes arrived on
/// standard input, then prints `STUB_SRT` (a file) as SRT or exits with `STUB_CLI_EXIT`.
const STUB_WHISPER_CLI: &str = r#"#!/bin/sh
{ printf 'whisper-cli'; for a in "$@"; do printf ' [%s]' "$a"; done; printf '\n'; } >> "$STUB_LOG"
case " $* " in
  *" --help "*)
    if [ "${STUB_CLI_JUNK:-}" = 1 ]; then echo "this is some other program"; exit 0; fi
    echo "usage: whisper-cli [options] file0 file1 ..."
    echo "  -m FNAME,  --model FNAME   model path"
    echo "  -osrt,     --output-srt    output result in a srt file"
    exit 0 ;;
esac
n=$(wc -c)
printf 'stdin-bytes %s\n' "$n" >> "$STUB_LOG"
if [ -n "${STUB_CLI_EXIT:-}" ]; then echo "whisper_init: failed to load the model" >&2; exit "$STUB_CLI_EXIT"; fi
[ -n "${STUB_SRT:-}" ] && cat "$STUB_SRT"
exit 0
"#;

/// Copies `STUB_CURL_FILE` to the file named after `--output`, fails with `STUB_CURL_EXIT`, or
/// (`STUB_CURL_HANG`) writes part of a file and then waits. With `STUB_CURL_PIDFILE` it first
/// writes its own pid there (`exec` keeps the pid, so it is the waiting `sleep`'s pid too).
const STUB_CURL: &str = r#"#!/bin/sh
{ printf 'curl'; for a in "$@"; do printf ' [%s]' "$a"; done; printf '\n'; } >> "$STUB_LOG"
[ -n "${STUB_CURL_PIDFILE:-}" ] && echo $$ > "$STUB_CURL_PIDFILE"
[ -n "${STUB_CURL_EXIT:-}" ] && { echo "curl: (22) stub failure" >&2; exit "$STUB_CURL_EXIT"; }
out=
while [ $# -gt 0 ]; do
  if [ "$1" = "--output" ]; then out=$2; fi
  shift
done
# a download that never finishes: part of the file is there, then nothing more arrives
if [ -n "${STUB_CURL_HANG:-}" ]; then printf 'partial' > "$out"; exec sleep 8; fi
cat "$STUB_CURL_FILE" > "$out"
"#;

struct Fx<'a> {
    cx: &'a Cx,
    video: PathBuf,
    out: PathBuf,
    bin: PathBuf,
    log: PathBuf,
}

impl<'a> Fx<'a> {
    fn new(cx: &'a Cx) -> Fx<'a> {
        let root = cx.scratch.root().to_path_buf();
        let video = cx.scratch.write("v/clip.mp4", b"");
        let bin = cx.scratch.mkdir("stub-bin");
        for (name, body) in [("ffprobe", STUB_FFPROBE), ("ffmpeg", STUB_FFMPEG), ("whisper-cli", STUB_WHISPER_CLI), ("curl", STUB_CURL)] {
            let p = bin.join(name);
            fs::write(&p, body).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        Fx { cx, video, out: root.join("out"), bin, log: root.join("stub.log") }
    }

    fn path(&self) -> String {
        format!("{}:{}", self.bin.display(), std::env::var("PATH").unwrap_or_default())
    }

    fn vf(&self, args: &[&str]) -> Cmd<'a> {
        self.cx.cmd().args(args.iter().map(OsString::from)).env("PATH", self.path()).env("STUB_LOG", &self.log).env("LC_ALL", "C").cwd(self.cx.scratch.root())
    }

    /// `vframe frames <video> 2 8 3 -o out --transcript <extra...>`
    fn transcribe(&self, extra: &[&str]) -> Cmd<'a> {
        let v = self.video.to_str().unwrap().to_string();
        let o = self.out.to_str().unwrap().to_string();
        let mut a = vec!["frames", &v, "2", "8", "3", "-o", &o, "--transcript"];
        a.extend_from_slice(extra);
        self.vf(&a)
    }

    fn model(&self) -> PathBuf {
        self.cx.scratch.write("m/ggml-test.bin", b"stand-in for a model file")
    }

    fn srt(&self, text: &str) -> PathBuf {
        self.cx.scratch.write("stub.srt", text)
    }

    fn log(&self) -> String {
        fs::read_to_string(&self.log).unwrap_or_default().replace(self.cx.scratch.root().to_str().unwrap(), "<S>")
    }

    fn stem(&self) -> PathBuf {
        self.out.join("clip")
    }

    /// Names in the stem directory that are transcript files or their temporaries.
    fn transcript_files(&self) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(self.stem()).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains("transcript")).collect()).unwrap_or_default();
        v.sort();
        v
    }
}

const TWO_SEGMENTS: &str = "1\n00:00:00,000 --> 00:00:01,500\n Hello there.\n\n2\n00:00:02,000 --> 00:00:03,250\n General Kenobi.\n\n";

fn fail(o: &Out, needle: &str) {
    let err = o.stderr_str();
    assert_eq!(o.code, Some(1), "{err}");
    assert!(err.starts_with("vframe: ") || err.contains("\nvframe: "), "{err}");
    assert!(err.contains(needle), "stderr lacks {needle:?}: {err}");
}

// ------------------------------------------------------------------- flags and refusals (both engines)

#[test]
fn help_has_the_transcription_section_and_the_base_help_is_unchanged() {
    case(|cx| {
        let o = Fx::new(cx).vf(&["help"]).run();
        assert_eq!(o.code, Some(0));
        let h = o.stdout_str();
        assert_eq!(h, vframe::HELP);
        assert!(h.contains("Transcription (speech to text") && h.contains("vframe model install"), "{h}");
    });
}

#[test]
fn frame_and_crop_do_not_take_the_transcription_flags() {
    case(|cx| {
        let fx = Fx::new(cx);
        let v = fx.video.to_str().unwrap();
        let o = fx.out.to_str().unwrap();
        for args in [vec!["frame", v, "1", "-o", o, "--transcript"], vec!["crop", v, "1", "1", "1", "-o", o, "--transcript"], vec!["frame", v, "1", "-o", o, "--model", "x"]] {
            let r = fx.vf(&args).run();
            fail(&r, "unknown flag: ");
        }
        assert!(!fx.out.exists());
    });
}

#[test]
fn model_and_language_need_transcript() {
    case(|cx| {
        let fx = Fx::new(cx);
        let v = fx.video.to_str().unwrap();
        let o = fx.out.to_str().unwrap();
        fail(&fx.vf(&["frames", v, "0", "2", "1", "-o", o, "--model", "/x"]).run(), "--model is for --transcript");
        fail(&fx.vf(&["frames", v, "0", "2", "1", "-o", o, "--language", "en"]).run(), "--language is for --transcript");
        fail(&fx.vf(&["frames", v, "0", "2", "1", "-o", o, "--transcript", "--language", "English"]).run(), "bad language: English");
        fail(&fx.vf(&["frames", v, "0", "2", "1", "-o", o, "--transcript", "--model"]).run(), "--model needs a value");
        assert!(!fx.out.exists(), "a refusal wrote the output directory");
    });
}

#[test]
fn a_transcript_needs_an_end_after_the_start_and_nothing_is_written() {
    case(|cx| {
        let fx = Fx::new(cx);
        let m = fx.model();
        let v = fx.video.to_str().unwrap();
        let o = fx.out.to_str().unwrap();
        let r = fx.vf(&["frames", v, "5", "5", "1", "-o", o, "--transcript", "--model", m.to_str().unwrap()]).run();
        fail(&r, "--transcript needs <end> after <start>");
        assert!(!fx.out.exists());
    });
}

#[test]
fn a_missing_model_names_the_path_and_the_install_command_and_fetches_nothing() {
    case(|cx| {
        let fx = Fx::new(cx);
        let r = fx.transcribe(&[]).run();
        fail(&r, "no speech model is installed");
        let err = r.stderr_str();
        assert!(err.contains(&format!("{MODEL_DIR_UNDER_HOME}/")), "{err}");
        assert!(err.contains("vframe model install") && err.contains("--from FILE"), "{err}");
        assert!(!fx.out.exists(), "a refusal wrote the output directory");
        assert!(!fx.log().contains("curl"), "something was fetched:\n{}", fx.log());
        assert!(!fx.cx.scratch.exists("home/.local"), "something was created in the data directory");
    });
}

#[test]
fn a_named_model_that_is_missing_is_an_error_not_a_fall_through() {
    case(|cx| {
        let fx = Fx::new(cx);
        let real = fx.model();
        let missing = fx.cx.scratch.path("nope.bin");
        let r = fx.transcribe(&["--model", missing.to_str().unwrap()]).env("VFRAME_WHISPER_MODEL", &real).run();
        fail(&r, "(from --model)");
        assert!(r.stderr_str().contains("nope.bin"));
        let r = fx.transcribe(&[]).env("VFRAME_WHISPER_MODEL", &missing).run();
        fail(&r, "(from VFRAME_WHISPER_MODEL)");
        assert!(!fx.out.exists());
        assert!(!fx.log().contains("curl"));
    });
}

#[test]
fn a_video_with_no_audio_stream_is_refused_before_anything_is_written() {
    case(|cx| {
        let fx = Fx::new(cx);
        let m = fx.model();
        let r = fx.transcribe(&["--model", m.to_str().unwrap()]).env("STUB_NO_AUDIO", "1").env("STUB_SRT", fx.srt(TWO_SEGMENTS)).run();
        fail(&r, "no audio stream in clip.mp4");
        assert!(!fx.out.exists(), "a refusal wrote the output directory");
        let r = fx.transcribe(&["--model", m.to_str().unwrap()]).env("STUB_PROBE_EXIT", "3").run();
        fail(&r, "ffprobe failed while checking clip.mp4 for an audio stream");
        assert!(!fx.out.exists());
    });
}

// ------------------------------------------------------------ the whole run, with stub engine

fn external_only(f: impl Fn(&Cx)) {
    if REAL_ENGINE {
        return; // the whisper-cli stub is not this build's engine
    }
    case(f);
}

#[test]
fn external_a_run_writes_frames_then_both_transcripts_with_video_times() {
    external_only(|cx| {
        let fx = Fx::new(cx);
        let m = fx.model();
        let r = fx.transcribe(&["--model", m.to_str().unwrap(), "--language", "de"]).env("STUB_SRT", fx.srt(TWO_SEGMENTS)).run();
        assert_eq!(r.code, Some(0), "{}", r.stderr_str());
        let out = r.stdout_str();
        assert!(out.contains("vframe: frame at 2.000s") && out.contains("vframe: frame at 5.000s") && out.contains("vframe: frame at 8.000s"), "{out}");
        assert!(out.contains("transcribing 6.000s of clip.mp4 with "), "{out}");
        assert!(out.contains("transcript-2.000-8.000.txt") && out.contains("transcript-2.000-8.000.srt"), "{out}");
        assert!(out.contains("done \u{2014} 3 frames"), "{out}");
        assert_eq!(fx.transcript_files(), vec!["transcript-2.000-8.000.srt", "transcript-2.000-8.000.txt"]);
        let txt = fs::read_to_string(fx.stem().join("transcript-2.000-8.000.txt")).unwrap();
        assert_eq!(txt, "Hello there.\nGeneral Kenobi.\n");
        let srt = fs::read_to_string(fx.stem().join("transcript-2.000-8.000.srt")).unwrap();
        assert_eq!(srt, "1\n00:00:02,000 --> 00:00:03,500\nHello there.\n\n2\n00:00:04,000 --> 00:00:05,250\nGeneral Kenobi.\n\n");
        for f in ["transcript-2.000-8.000.txt", "transcript-2.000-8.000.srt"] {
            let mode = fs::metadata(fx.stem().join(f)).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{f}");
        }
        assert!(fx.stem().join("2.000/full.jpg").exists() && fx.stem().join("8.000/full.jpg").exists());
        let log = fx.log();
        // the audio is a pipe, decoded to 16 kHz mono, over exactly the span
        assert!(log.contains("-ss] [2.000] [-t] [6.000] [-i] [file:") && log.contains("[-ac] [1] [-ar] [16000] [-f] [s16le]") && log.contains("[pipe:1]"), "{log}");
        // the engine gets the model, the language and a WAV stream on standard input: 44 header + 64000 bytes
        assert!(log.contains("-l] [de] [-m] [<S>/m/ggml-test.bin] [-f] [-]"), "{log}");
        assert!(log.contains("stdin-bytes 64044"), "{log}");
    });
}

#[test]
fn external_the_language_defaults_to_detection_and_the_model_variable_is_used() {
    external_only(|cx| {
        let fx = Fx::new(cx);
        let m = fx.model();
        let r = fx.transcribe(&[]).env("VFRAME_WHISPER_MODEL", &m).env("STUB_SRT", fx.srt(TWO_SEGMENTS)).run();
        assert_eq!(r.code, Some(0), "{}", r.stderr_str());
        let log = fx.log();
        assert!(log.contains("[-l] [auto] [-m] [<S>/m/ggml-test.bin]"), "{log}");
        // this engine cannot say which language it heard, and vframe says that it cannot
        assert!(r.stderr_str().contains("vframe: detected language: not reported"), "{}", r.stderr_str());
        assert!(!r.stderr_str().contains("warning"), "{}", r.stderr_str());
    });
}

#[test]
fn external_no_recognized_speech_is_a_refusal_that_writes_no_transcript() {
    external_only(|cx| {
        let fx = Fx::new(cx);
        let m = fx.model();
        let silent = "1\n00:00:00,000 --> 00:00:05,000\n [BLANK_AUDIO]\n\n2\n00:00:05,000 --> 00:00:06,000\n (music)\n\n";
        for srt in ["", silent] {
            let r = fx.transcribe(&["--model", m.to_str().unwrap()]).env("STUB_SRT", fx.srt(srt)).run();
            fail(&r, "no speech recognized in 2.000..8.000 of clip.mp4. No transcript was written");
            assert_eq!(fx.transcript_files(), Vec::<String>::new());
            // the frames were pulled first and stay
            assert!(fx.stem().join("2.000/full.jpg").exists());
        }
    });
}

#[test]
fn external_failures_are_loud_and_leave_no_transcript_or_temporary_file() {
    external_only(|cx| {
        let fx = Fx::new(cx);
        let m = fx.model();
        let ms = m.to_str().unwrap();
        let r = fx.transcribe(&["--model", ms]).env("STUB_CLI_EXIT", "3").run();
        fail(&r, "the speech engine failed: ");
        assert!(r.stderr_str().contains("whisper_init: failed to load the model") && r.stderr_str().contains("No transcript was written"), "{}", r.stderr_str());
        assert_eq!(fx.transcript_files(), Vec::<String>::new());
        // ffmpeg cannot decode the audio
        let r = fx.transcribe(&["--model", ms]).env("STUB_AUDIO_EXIT", "1").env("STUB_SRT", fx.srt(TWO_SEGMENTS)).run();
        fail(&r, "ffmpeg failed: decoding the audio of clip.mp4. No transcript was written");
        assert_eq!(fx.transcript_files(), Vec::<String>::new());
        // the audio is digital silence: refused without asking the engine, which would invent words
        let before = fx.log().matches("whisper-cli").count();
        let r = fx.transcribe(&["--model", ms]).env("STUB_AUDIO_SILENT", "1").env("STUB_SRT", fx.srt(TWO_SEGMENTS)).run();
        fail(&r, "the audio is silent. No transcript was written");
        assert_eq!(fx.transcript_files(), Vec::<String>::new());
        assert_eq!(fx.log().matches("whisper-cli").count(), before + 1, "the engine ran on silence: {}", fx.log()); // only the --help check
        // the span has no audio at all
        let r = fx.transcribe(&["--model", ms]).env("STUB_AUDIO_BYTES", "0").env("STUB_SRT", fx.srt(TWO_SEGMENTS)).run();
        fail(&r, "no audio in 2.000..8.000 of clip.mp4");
        assert_eq!(fx.transcript_files(), Vec::<String>::new());
    });
}

#[test]
fn external_an_engine_loop_is_refused_and_writes_no_transcript() {
    external_only(|cx| {
        let fx = Fx::new(cx);
        let m = fx.model();
        let looped = "1\n00:00:00,000 --> 00:00:01,000\n Thank you.\n\n2\n00:00:01,000 --> 00:00:02,000\n Thank you.\n\n3\n00:00:02,000 --> 00:00:03,000\n Thank you.\n\n";
        let r = fx.transcribe(&["--model", m.to_str().unwrap()]).env("STUB_SRT", fx.srt(looped)).run();
        fail(&r, "the speech engine repeated itself at 2.000..5.000; the transcript would be wrong. No transcript was written");
        assert_eq!(fx.transcript_files(), Vec::<String>::new());
        // the frames were pulled first and stay
        assert!(fx.stem().join("2.000/full.jpg").exists());
        // two in a row is speech
        let twice = "1\n00:00:00,000 --> 00:00:01,000\n Go.\n\n2\n00:00:01,000 --> 00:00:02,000\n Go.\n\n";
        let r = fx.transcribe(&["--model", m.to_str().unwrap()]).env("STUB_SRT", fx.srt(twice)).run();
        assert_eq!(r.code, Some(0), "{}", r.stderr_str());
    });
}

#[test]
fn external_a_long_stretch_with_sound_and_no_speech_warns_and_still_writes_the_transcript() {
    external_only(|cx| {
        let fx = Fx::new(cx);
        let m = fx.model();
        let v = fx.video.to_str().unwrap().to_string();
        let o = fx.out.to_str().unwrap().to_string();
        // 40 s of loud audio, speech only in the first two seconds
        let one = "1\n00:00:00,000 --> 00:00:02,000\n Hello there.\n\n";
        let r = fx.vf(&["frames", &v, "0", "40", "40", "-o", &o, "--transcript", "--model", m.to_str().unwrap()]).env("STUB_AUDIO_BYTES", "1280000").env("STUB_SRT", fx.srt(one)).run();
        assert_eq!(r.code, Some(0), "{}", r.stderr_str());
        assert!(r.stderr_str().contains("vframe: warning: no speech recognized in 2.000..40.000 although there is sound there; the transcript may be missing words in that stretch. If the recording switches language, run that span on its own with its own --language"), "{}", r.stderr_str());
        assert_eq!(fs::read_to_string(fx.stem().join("transcript-0.000-40.000.txt")).unwrap(), "Hello there.\n");
        // the same speech over a stretch that is short enough says nothing
        let r = fx.transcribe(&["--model", m.to_str().unwrap()]).env("STUB_SRT", fx.srt(one)).run();
        assert_eq!(r.code, Some(0), "{}", r.stderr_str());
        assert!(!r.stderr_str().contains("warning"), "{}", r.stderr_str());
    });
}

#[test]
fn external_a_gap_of_a_few_seconds_warns_and_a_shorter_one_does_not() {
    external_only(|cx| {
        let fx = Fx::new(cx);
        let m = fx.model();
        let v = fx.video.to_str().unwrap().to_string();
        let o = fx.out.to_str().unwrap().to_string();
        let run = |srt: &str, bytes: &str| fx.vf(&["frames", &v, "0", "10", "100", "-o", &o, "--transcript", "--model", m.to_str().unwrap()]).env("STUB_AUDIO_BYTES", bytes).env("STUB_SRT", fx.srt(srt)).run();
        // 10 s of loud audio, words at 0..2 s and at 6..8 s: a gap of 4 s between them, and 2 s after
        let both = "1\n00:00:00,000 --> 00:00:02,000\n First.\n\n2\n00:00:06,000 --> 00:00:08,000\n Second.\n\n";
        let r = run(both, "320000");
        assert_eq!(r.code, Some(0), "{}", r.stderr_str());
        let err = r.stderr_str();
        assert!(err.contains("vframe: warning: no speech recognized in 2.000..6.000 although there is sound there"), "{err}");
        assert!(!err.contains("8.000"), "the 2 s after the last words is not a gap: {err}");
        assert_eq!(fs::read_to_string(fx.stem().join("transcript-0.000-10.000.txt")).unwrap(), "First.\nSecond.\n");
        // words at 0..2 s and 4..6 s, then 4 s more: a gap of 2 s between them says nothing, the tail does
        let near = "1\n00:00:00,000 --> 00:00:02,000\n First.\n\n2\n00:00:04,000 --> 00:00:06,000\n Second.\n\n";
        let r = run(near, "320000");
        assert_eq!(r.code, Some(0), "{}", r.stderr_str());
        assert!(r.stderr_str().contains("no speech recognized in 6.000..10.000 ") && !r.stderr_str().contains("2.000..4.000"), "{}", r.stderr_str());
    });
}

#[test]
fn external_a_span_past_the_end_of_the_audio_is_a_note_and_the_transcript_is_written() {
    external_only(|cx| {
        let fx = Fx::new(cx);
        let m = fx.model();
        // the span is 2..8 and there are 2 seconds of audio in it
        let r = fx.transcribe(&["--model", m.to_str().unwrap()]).env("STUB_AUDIO_BYTES", "64000").env("STUB_SRT", fx.srt(TWO_SEGMENTS)).run();
        assert_eq!(r.code, Some(0), "{}", r.stderr_str());
        assert!(r.stderr_str().contains("vframe: note: the audio ends at 4.000s; the transcript covers 2.000..4.000"), "{}", r.stderr_str());
        assert!(fx.stem().join("transcript-2.000-8.000.txt").exists());
    });
}

#[test]
fn external_a_missing_or_unusable_whisper_cli_is_refused_before_anything_is_written() {
    external_only(|cx| {
        let fx = Fx::new(cx);
        let m = fx.model();
        let ms = m.to_str().unwrap();
        // not on PATH at all
        let bare = cx.scratch.mkdir("bare-bin");
        for n in ["ffmpeg", "ffprobe"] {
            fs::copy(fx.bin.join(n), bare.join(n)).unwrap();
        }
        let r = fx.transcribe(&["--model", ms]).env("PATH", bare.to_str().unwrap()).run();
        fail(&r, "whisper-cli was not found");
        let err = r.stderr_str();
        assert!(err.contains("brew install whisper-cpp") && err.contains("cmake -S whisper.cpp-1.9.6") && err.contains("VFRAME_WHISPER_CLI"), "{err}");
        assert!(!fx.out.exists(), "a refusal wrote the output directory");
        // present but not whisper-cli (or too old to describe --output-srt)
        let r = fx.transcribe(&["--model", ms]).env("STUB_CLI_JUNK", "1").run();
        fail(&r, "is not a usable whisper-cli");
        assert!(r.stderr_str().contains("version 1.9 or newer"), "{}", r.stderr_str());
        assert!(!fx.out.exists());
        // VFRAME_WHISPER_CLI names the program
        let r = fx.transcribe(&["--model", ms]).env("VFRAME_WHISPER_CLI", "/nonexistent/whisper-cli").run();
        fail(&r, "/nonexistent/whisper-cli was not found");
    });
}

// ------------------------------------------------------------------------ vframe model (both engines)

fn approved_model_file() -> Option<PathBuf> {
    match std::env::var_os("VFRAME_TEST_MODEL") {
        Some(p) if !p.is_empty() => Some(PathBuf::from(p)),
        _ => {
            assert!(std::env::var("VFRAME_SKIP_ENGINE_TESTS").as_deref() == Ok("1"), "VFRAME_TEST_MODEL is not set: it must name the approved model file (set VFRAME_SKIP_ENGINE_TESTS=1 to skip these cases on purpose)");
            eprintln!("skipped: no VFRAME_TEST_MODEL");
            None
        }
    }
}

/// Where the per-user model directory sits under $HOME on this platform (no XDG_DATA_HOME in the tests).
#[cfg(target_os = "macos")]
const MODEL_DIR_UNDER_HOME: &str = "Library/Application Support/vframe/models";
#[cfg(not(target_os = "macos"))]
const MODEL_DIR_UNDER_HOME: &str = ".local/share/vframe/models";

fn model_dir(fx: &Fx) -> PathBuf {
    fx.cx.scratch.path(&format!("home/{MODEL_DIR_UNDER_HOME}"))
}

#[test]
fn model_path_and_status_say_where_and_whether() {
    case(|cx| {
        let fx = Fx::new(cx);
        let r = fx.vf(&["model", "path"]).run();
        assert_eq!(r.code, Some(0));
        let line = r.stdout_str();
        assert!(line.trim_end().ends_with(&format!("{MODEL_DIR_UNDER_HOME}/{}", vframe_model_file())), "{line}");
        assert!(!model_dir(&fx).exists(), "`model path` created the directory");
        let r = fx.vf(&["model", "status"]).run();
        assert_eq!(r.code, Some(1));
        assert!(r.stdout_str().contains("not installed (run: vframe model install)"), "{}", r.stdout_str());
        // XDG_DATA_HOME moves it on Linux; macOS ignores it
        let x = cx.scratch.path("xdg");
        let r = fx.vf(&["model", "path"]).env("XDG_DATA_HOME", &x).run();
        if cfg!(target_os = "macos") {
            assert!(!r.stdout_str().starts_with(x.to_str().unwrap()), "{}", r.stdout_str());
        } else {
            assert!(r.stdout_str().starts_with(x.to_str().unwrap()), "{}", r.stdout_str());
        }
        // bad subcommands
        for a in [vec!["model"], vec!["model", "frob"], vec!["model", "path", "x"], vec!["model", "install", "--from"], vec!["model", "install", "x"], vec!["model", "install", "--from", "a", "b"]] {
            let r = fx.vf(&a).run();
            fail(&r, "usage: vframe model install [--from FILE] | vframe model path | vframe model status");
            assert!(r.stdout.is_empty());
        }
    });
}

fn vframe_model_file() -> String {
    // the file name is the last path component `vframe model path` prints; read it from the binary
    let out = Command::new(env!("CARGO_BIN_EXE_vframe")).args(["model", "path"]).env_clear().env("HOME", "/h").stdin(Stdio::null()).output().unwrap();
    let p = String::from_utf8(out.stdout).unwrap();
    Path::new(p.trim_end()).file_name().unwrap().to_string_lossy().into_owned()
}

#[test]
fn install_refuses_a_download_that_does_not_match_and_leaves_nothing() {
    case(|cx| {
        let fx = Fx::new(cx);
        let junk = cx.scratch.write("junk.bin", b"not the approved model at all");
        let r = fx.vf(&["model", "install"]).env("STUB_CURL_FILE", &junk).run();
        fail(&r, "sha256 mismatch: the downloaded file is not the approved model");
        assert!(r.stderr_str().contains("Nothing was installed"), "{}", r.stderr_str());
        let leftovers: Vec<_> = fs::read_dir(model_dir(&fx)).map(|d| d.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
        assert!(leftovers.is_empty(), "left behind: {leftovers:?}");
        let log = fx.log();
        // the one network command: curl, first argument -q, https only, one URL, nothing else fetched
        let curl_lines: Vec<&str> = log.lines().filter(|l| l.starts_with("curl")).collect();
        assert_eq!(curl_lines.len(), 1, "{log}");
        let c = curl_lines[0];
        assert!(c.starts_with("curl [-q] [--fail]"), "{c}");
        assert!(c.contains("[--proto] [=https] [--proto-redir] [=https]") && c.contains("[--max-filesize]") && c.contains("[--] [https://"), "{c}");
        // a failing curl is an error too
        let r = fx.vf(&["model", "install"]).env("STUB_CURL_EXIT", "22").run();
        fail(&r, "curl failed");
        assert!(r.stderr_str().contains("--from FILE"), "{}", r.stderr_str());
        let leftovers: Vec<_> = fs::read_dir(model_dir(&fx)).map(|d| d.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
        assert!(leftovers.is_empty(), "left behind: {leftovers:?}");
    });
}

#[test]
fn an_interrupted_install_leaves_no_partial_file_and_the_temporary_name_has_the_pid() {
    case(|cx| {
        let fx = Fx::new(cx);
        let dir = model_dir(&fx);
        let mut child = Command::new(env!("CARGO_BIN_EXE_vframe"))
            .args(["model", "install"])
            .env_clear()
            .env("HOME", cx.scratch.path("home"))
            .env("PATH", fx.path())
            .env("STUB_LOG", &fx.log)
            .env("STUB_CURL_HANG", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let part = dir.join(format!(".{}.{}.part", vframe_model_file(), child.id()));
        let mut waited = 0;
        while !part.exists() {
            assert!(waited < 100, "the download never started: {:?}", fs::read_dir(&dir).map(|d| d.flatten().map(|e| e.file_name()).collect::<Vec<_>>()));
            assert!(child.try_wait().unwrap().is_none(), "vframe exited before the download started");
            std::thread::sleep(std::time::Duration::from_millis(100));
            waited += 1;
        }
        assert!(Command::new("kill").args(["-INT", &child.id().to_string()]).status().unwrap().success());
        let status = child.wait().unwrap();
        assert_eq!(std::os::unix::process::ExitStatusExt::signal(&status), None, "the process was killed instead of cleaning up: {status:?}");
        assert_eq!(status.code(), Some(130), "{status:?}");
        let left: Vec<_> = fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
        assert!(left.is_empty(), "left behind: {left:?}");
    });
}

/// True while `pid` is a live process: a zombie waiting to be reaped is already dead.
fn process_alive(pid: u32) -> bool {
    match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(_) => false,
        Ok(s) => s.rsplit(')').next().map(|rest| !rest.trim_start().starts_with('Z')).unwrap_or(false),
    }
}

#[test]
fn a_terminate_sent_to_vframe_alone_stops_curl_and_leaves_no_partial_file() {
    if !Path::new("/proc/self/stat").exists() {
        return; // the stub's death is read from /proc
    }
    for sig in ["-TERM", "-HUP"] {
        case(|cx| {
            let fx = Fx::new(cx);
            let dir = model_dir(&fx);
            let pidfile = cx.scratch.path("curl.pid");
            let mut child = Command::new(env!("CARGO_BIN_EXE_vframe"))
                .args(["model", "install"])
                .env_clear()
                .env("HOME", cx.scratch.path("home"))
                .env("PATH", fx.path())
                .env("STUB_LOG", &fx.log)
                .env("STUB_CURL_HANG", "1")
                .env("STUB_CURL_PIDFILE", &pidfile)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let part = dir.join(format!(".{}.{}.part", vframe_model_file(), child.id()));
            // the stub has written its pid and then its partial file: the download is under way
            let mut waited = 0;
            let stub_pid = loop {
                if part.exists() {
                    if let Some(p) = fs::read_to_string(&pidfile).ok().and_then(|s| s.trim().parse::<u32>().ok()) {
                        break p;
                    }
                }
                assert!(waited < 100, "the download never started");
                assert!(child.try_wait().unwrap().is_none(), "vframe exited before the download started");
                std::thread::sleep(std::time::Duration::from_millis(100));
                waited += 1;
            };
            assert!(process_alive(stub_pid), "the stub was not running");
            // to vframe's pid alone, not its process group
            assert!(Command::new("kill").args([sig, &child.id().to_string()]).status().unwrap().success());
            let status = child.wait().unwrap();
            let mut tries = 0;
            while process_alive(stub_pid) && tries < 40 {
                std::thread::sleep(std::time::Duration::from_millis(50));
                tries += 1;
            }
            let alive = process_alive(stub_pid);
            if alive {
                let _ = Command::new("kill").args(["-KILL", &stub_pid.to_string()]).status();
            }
            assert!(!alive, "curl was left running after {sig} to vframe alone");
            assert_eq!(std::os::unix::process::ExitStatusExt::signal(&status), None, "{status:?}");
            assert_eq!(status.code(), Some(if sig == "-TERM" { 143 } else { 129 }), "{status:?}");
            assert!(!part.exists(), "the partial file is still there");
            let left: Vec<_> = fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
            assert!(left.is_empty(), "left behind: {left:?}");
        });
    }
}

#[test]
fn install_without_curl_says_how_to_do_it_by_hand() {
    case(|cx| {
        let fx = Fx::new(cx);
        let empty = cx.scratch.mkdir("no-tools");
        let r = fx.vf(&["model", "install"]).env("PATH", empty.to_str().unwrap()).run();
        fail(&r, "curl: command not found");
        assert!(r.stderr_str().contains("vframe model install --from FILE"), "{}", r.stderr_str());
    });
}

#[test]
fn install_from_a_wrong_file_is_refused_and_the_file_is_untouched() {
    case(|cx| {
        let fx = Fx::new(cx);
        let mine = cx.scratch.write("mine.bin", b"some other model");
        let r = fx.vf(&["model", "install", "--from", mine.to_str().unwrap()]).run();
        fail(&r, "sha256 mismatch");
        assert!(r.stderr_str().contains("mine.bin"), "{}", r.stderr_str());
        assert_eq!(fs::read(&mine).unwrap(), b"some other model");
        let r = fx.vf(&["model", "install", "--from", "/nonexistent/file.bin"]).run();
        fail(&r, "cannot read /nonexistent/file.bin");
        assert!(!fx.log().contains("curl"), "--from fetched something");
    });
}

#[test]
fn install_of_the_approved_model_by_download_and_by_file_then_status_and_a_transcript_lookup() {
    let Some(model) = approved_model_file() else { return };
    case(|cx| {
        let fx = Fx::new(cx);
        // by download (the stub curl serves the real file)
        let r = fx.vf(&["model", "install"]).env("STUB_CURL_FILE", &model).run();
        assert_eq!(r.code, Some(0), "{}", r.stderr_str());
        assert!(r.stdout_str().contains("installed and verified (sha256 matches)"), "{}", r.stdout_str());
        let dest = model_dir(&fx).join(vframe_model_file());
        assert!(dest.is_file());
        assert_eq!(fs::metadata(&dest).unwrap().permissions().mode() & 0o777, 0o600);
        let names: Vec<_> = fs::read_dir(model_dir(&fx)).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names.len(), 1, "{names:?}");
        // status
        let r = fx.vf(&["model", "status"]).run();
        assert_eq!(r.code, Some(0));
        assert!(r.stdout_str().contains("installed and verified"), "{}", r.stdout_str());
        // a second install is a no-op that does not fetch again
        let before = fx.log().matches("curl").count();
        let r = fx.vf(&["model", "install"]).env("STUB_CURL_FILE", &model).run();
        assert_eq!(r.code, Some(0));
        assert!(r.stdout_str().contains("already installed and verified"), "{}", r.stdout_str());
        assert_eq!(fx.log().matches("curl").count(), before, "fetched again");
        // damage it: status says so, and an install puts it right, by file this time
        fs::write(&dest, b"damaged").unwrap();
        let r = fx.vf(&["model", "status"]).run();
        assert_eq!(r.code, Some(1));
        assert!(r.stdout_str().contains("NOT the approved model"), "{}", r.stdout_str());
        let r = fx.vf(&["model", "install", "--from", model.to_str().unwrap()]).run();
        assert_eq!(r.code, Some(0), "{}", r.stderr_str());
        assert_eq!(fs::read(&dest).unwrap(), fs::read(&model).unwrap());
        let curls_after = fx.log().matches("curl").count();
        assert_eq!(curls_after, before, "--from fetched");
    });
}

// ----------------------------------------------------------------------- the built-in engine, for real

/// A video with a spoken English phrase, made with a text-to-speech program; `None` if told to skip.
fn spoken_clip(dir: &Path, phrase: &str, silent: bool) -> Option<PathBuf> {
    spoken_clip_in(dir, "en", phrase, silent)
}

/// [`spoken_clip`] in the espeak-ng voice `voice` (`pl` for Polish). Only espeak-ng has the
/// non-English voices.
fn spoken_clip_in(dir: &Path, voice: &str, phrase: &str, silent: bool) -> Option<PathBuf> {
    if std::env::var("VFRAME_SKIP_ENGINE_TESTS").as_deref() == Ok("1") || std::env::var("VFRAME_SKIP_FFMPEG_TESTS").as_deref() == Ok("1") {
        eprintln!("skipped: engine tests are switched off");
        return None;
    }
    let on_path = |n: &str| std::env::var_os("PATH").map_or(false, |p| std::env::split_paths(&p).any(|d| d.join(n).is_file()));
    assert!(on_path("ffmpeg") && on_path("ffprobe"), "ffmpeg/ffprobe not on PATH (set VFRAME_SKIP_ENGINE_TESTS=1 to skip the real-engine cases on purpose)");
    fs::create_dir_all(dir).unwrap();
    let wav = dir.join("speech.wav");
    if !silent {
        let ok = if on_path("espeak-ng") {
            Command::new("espeak-ng").args(["-v", voice, "-s", "130", "-w"]).arg(&wav).arg(phrase).stdin(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
        } else if voice == "en" && on_path("flite") {
            Command::new("flite").args(["-t", phrase, "-o"]).arg(&wav).stdin(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
        } else {
            panic!("espeak-ng is not on PATH (flite for English only) (set VFRAME_SKIP_ENGINE_TESTS=1 to skip the real-engine cases on purpose)");
        };
        assert!(ok, "the text-to-speech program failed");
    }
    let video = dir.join("clip.mp4");
    let mut c = Command::new("ffmpeg");
    c.args(["-nostdin", "-v", "error", "-f", "lavfi", "-i", "testsrc=size=64x48:rate=5:duration=12"]);
    if silent {
        c.args(["-f", "lavfi", "-i", "anullsrc=r=16000:cl=mono", "-map", "0:v", "-map", "1:a"]);
    } else {
        c.arg("-i").arg(&wav).args(["-filter_complex", "[1:a]adelay=1000|1000,apad=whole_dur=12[a]", "-map", "0:v", "-map", "[a]"]);
    }
    c.args(["-c:v", "mpeg4", "-c:a", "aac", "-t", "12", "-y"]).arg(&video);
    assert!(c.stdin(Stdio::null()).status().expect("run ffmpeg").success(), "ffmpeg could not make the clip");
    Some(video)
}

fn real_run<'a>(fx: &Fx<'a>, video: &Path, model: &Path, extra: &[&str]) -> Out {
    let v = video.to_str().unwrap();
    let o = fx.out.to_str().unwrap();
    let mut a = vec!["frames", v, "0", "11", "10", "-o", o, "--transcript", "--model", model.to_str().unwrap()];
    a.extend_from_slice(extra);
    // the real tools, not the stubs
    fx.cx.cmd().args(a.iter().map(OsString::from)).env("LC_ALL", "C").cwd(fx.cx.scratch.root()).timeout(std::time::Duration::from_secs(600)).run()
}

#[test]
fn real_a_spoken_phrase_is_transcribed_with_times_in_the_video() {
    if !REAL_ENGINE {
        return;
    }
    let _one = one_engine_at_a_time();
    let Some(model) = approved_model_file() else { return };
    case(|cx| {
        let fx = Fx::new(cx);
        let Some(video) = spoken_clip(&cx.scratch.path("real"), "Hello world. This is a test of the speech engine.", false) else { return };
        let r = real_run(&fx, &video, &model, &[]);
        assert_eq!(r.code, Some(0), "{}", r.stderr_str());
        let stem = cx.scratch.path("out/clip");
        let txt = fs::read_to_string(stem.join("transcript-0.000-11.000.txt")).unwrap().to_lowercase();
        assert!(txt.contains("hello") && txt.contains("test"), "transcript was {txt:?}");
        // the language it heard is always said
        assert!(r.stderr_str().contains("vframe: detected language: en ("), "{}", r.stderr_str());
        let srt = fs::read_to_string(stem.join("transcript-0.000-11.000.srt")).unwrap();
        assert!(srt.starts_with("1\n00:00:0"), "{srt}");
        assert!(stem.join("0.000/full.jpg").exists());
        let names: Vec<String> = fs::read_dir(&stem).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains(".part")).collect();
        assert!(names.is_empty(), "{names:?}");
    });
}

#[test]
fn real_silence_is_a_refusal_that_writes_no_transcript() {
    if !REAL_ENGINE {
        return;
    }
    let _one = one_engine_at_a_time();
    let Some(model) = approved_model_file() else { return };
    case(|cx| {
        let fx = Fx::new(cx);
        let Some(video) = spoken_clip(&cx.scratch.path("real"), "", true) else { return };
        let r = real_run(&fx, &video, &model, &[]);
        fail(&r, "no speech recognized in 0.000..11.000 of clip.mp4");
        assert!(r.stderr_str().contains("No transcript was written"), "{}", r.stderr_str());
        let names: Vec<String> = fs::read_dir(cx.scratch.path("out/clip")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains("transcript")).collect();
        assert!(names.is_empty(), "{names:?}");
    });
}

#[test]
fn real_an_unknown_language_is_refused_before_anything_is_written() {
    if !REAL_ENGINE {
        return;
    }
    let _one = one_engine_at_a_time();
    case(|cx| {
        let fx = Fx::new(cx);
        let m = fx.model();
        let r = fx.transcribe(&["--model", m.to_str().unwrap(), "--language", "zz"]).run();
        fail(&r, "unknown language: zz");
        assert!(!fx.out.exists(), "a refusal wrote the output directory");
        // a language the engine knows gets past this check (and stops at the stand-in model file)
        let r = fx.transcribe(&["--model", m.to_str().unwrap(), "--language", "de"]).run();
        assert!(!r.stderr_str().contains("unknown language"), "{}", r.stderr_str());
    });
}

#[test]
fn real_a_corrupt_or_foreign_model_file_is_refused_loudly() {
    if !REAL_ENGINE {
        return;
    }
    let _one = one_engine_at_a_time();
    let Some(model) = approved_model_file() else { return };
    case(|cx| {
        let fx = Fx::new(cx);
        let Some(video) = spoken_clip(&cx.scratch.path("real"), "Hello world.", false) else { return };
        let bytes = fs::read(&model).unwrap();
        // cut short, garbage, and the right start with the middle destroyed
        let cut = cx.scratch.write("cut.bin", &bytes[..bytes.len() / 2]);
        let garbage = cx.scratch.write("garbage.bin", b"definitely not a model");
        let mut mangled = bytes.clone();
        for b in mangled.iter_mut().skip(64).take(4096) {
            *b = 0xFF;
        }
        let mangled = cx.scratch.write("mangled.bin", mangled);
        for bad in [cut, garbage] {
            let r = real_run(&fx, &video, &bad, &[]);
            fail(&r, "cannot load the speech model");
            assert!(r.stderr_str().contains("No transcript was written"), "{}", r.stderr_str());
        }
        // a damaged model that still loads (its mel filters overwritten, so the engine computes
        // nothing but NaN) is refused quickly and loudly: it is never decoded, and no transcript
        // is written
        let started = std::time::Instant::now();
        let r = real_run(&fx, &video, &mangled, &[]);
        let took = started.elapsed();
        fail(&r, "the speech model gives no usable output (not a number): the file is damaged");
        assert!(r.stderr_str().contains("No transcript was written"), "{}", r.stderr_str());
        assert!(!r.stderr_str().contains("detected language: nl"), "{}", r.stderr_str());
        assert!(took < std::time::Duration::from_secs(60), "the damaged model took {took:?} to refuse");
        no_transcript(cx);
    });
}

// --------------------------------------------------------------- the spoken language, for real

const POLISH: &str = "Dzień dobry. Dzisiaj jest bardzo ładna pogoda, więc idziemy na spacer do parku.";

/// No transcript file (or temporary) of any kind in `<out>/clip/`.
fn no_transcript(cx: &Cx) {
    let names: Vec<String> = fs::read_dir(cx.scratch.path("out/clip")).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains("transcript")).collect()).unwrap_or_default();
    assert!(names.is_empty(), "{names:?}");
}

#[test]
fn real_the_language_heard_is_said_and_a_polish_phrase_is_transcribed_in_polish() {
    if !REAL_ENGINE {
        return;
    }
    let _one = one_engine_at_a_time();
    let Some(model) = approved_model_file() else { return };
    case(|cx| {
        let fx = Fx::new(cx);
        let Some(video) = spoken_clip_in(&cx.scratch.path("real"), "pl", POLISH, false) else { return };
        // no language asked: never refused, transcribed in what was heard, which is said on stderr
        let r = real_run(&fx, &video, &model, &[]);
        assert_eq!(r.code, Some(0), "{}", r.stderr_str());
        assert!(r.stderr_str().contains("vframe: detected language: pl ("), "{}", r.stderr_str());
        let txt = fs::read_to_string(cx.scratch.path("out/clip/transcript-0.000-11.000.txt")).unwrap().to_lowercase();
        assert!(txt.contains("dobry") || txt.contains("pogoda"), "transcript was {txt:?}");
        // asking for the language that is spoken is fine
        let r = real_run(&fx, &video, &model, &["--language", "pl"]);
        assert_eq!(r.code, Some(0), "{}", r.stderr_str());
        assert!(r.stderr_str().contains("vframe: detected language: pl ("), "{}", r.stderr_str());
        // asking for another language is refused, loudly, with no transcript: not a wrong one
        fs::remove_dir_all(cx.scratch.path("out")).unwrap();
        let r = real_run(&fx, &video, &model, &["--language", "en"]);
        fail(&r, "the audio is not in en: in the stretch it checked the speech engine hears pl (");
        assert!(r.stderr_str().contains("--language en would make a wrong transcript, so none was written"), "{}", r.stderr_str());
        no_transcript(cx);
        // the frames were pulled first and stay
        assert!(cx.scratch.path("out/clip/0.000/full.jpg").exists());
    });
}

#[test]
fn real_english_audio_named_as_polish_is_refused_and_writes_no_transcript() {
    if !REAL_ENGINE {
        return;
    }
    let _one = one_engine_at_a_time();
    let Some(model) = approved_model_file() else { return };
    case(|cx| {
        let fx = Fx::new(cx);
        let Some(video) = spoken_clip(&cx.scratch.path("real"), "Hello world. This is a test of the speech engine.", false) else { return };
        let r = real_run(&fx, &video, &model, &["--language", "pl"]);
        fail(&r, "the audio is not in pl: in the stretch it checked the speech engine hears en (");
        no_transcript(cx);
    });
}

/// A recording of about a minute that switches language: English, then Polish, then English, made
/// of synthetic speech, so the first switch falls inside the engine's first 30 seconds and the
/// second one inside its next 30.
fn mixed_clip(dir: &Path) -> Option<PathBuf> {
    if std::env::var("VFRAME_SKIP_ENGINE_TESTS").as_deref() == Ok("1") || std::env::var("VFRAME_SKIP_FFMPEG_TESTS").as_deref() == Ok("1") {
        eprintln!("skipped: engine tests are switched off");
        return None;
    }
    let on_path = |n: &str| std::env::var_os("PATH").map_or(false, |p| std::env::split_paths(&p).any(|d| d.join(n).is_file()));
    assert!(on_path("ffmpeg") && on_path("espeak-ng"), "ffmpeg and espeak-ng must be on PATH (set VFRAME_SKIP_ENGINE_TESTS=1 to skip the real-engine cases on purpose)");
    fs::create_dir_all(dir).unwrap();
    let parts = [
        ("en", "Good morning. Today the weather is very nice, so we are going for a walk in the park. At the shop we bought bread, milk, eggs and some fruit for dinner. The train to Boston leaves from platform two at nine o'clock in the morning."),
        ("pl", "Dzień dobry. Dzisiaj jest bardzo ładna pogoda, więc idziemy na spacer do parku. W sklepie kupiliśmy chleb, mleko, jajka i trochę owoców na obiad. Pociąg do Krakowa odjeżdża z peronu drugiego o godzinie dziewiątej rano. Muzeum jest otwarte od wtorku do niedzieli, od dziewiątej do siedemnastej."),
        ("en", "Please close the door when you leave the house, because it is starting to rain. The museum is open from Tuesday to Sunday, from nine until five. Thank you very much for your help today."),
    ];
    let mut c = Command::new("ffmpeg");
    c.args(["-nostdin", "-v", "error", "-f", "lavfi", "-i", "testsrc=size=64x48:rate=5:duration=58"]);
    for (i, (voice, text)) in parts.iter().enumerate() {
        let wav = dir.join(format!("part{i}.wav"));
        let ok = Command::new("espeak-ng").args(["-v", voice, "-s", "130", "-w"]).arg(&wav).arg(text).stdin(Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
        assert!(ok, "espeak-ng failed");
        c.arg("-i").arg(wav);
    }
    let video = dir.join("clip.mp4");
    c.args(["-filter_complex", "[1:a][2:a][3:a]concat=n=3:v=0:a=1,aresample=16000[a]", "-map", "0:v", "-map", "[a]", "-c:v", "mpeg4", "-c:a", "aac", "-t", "58", "-y"]).arg(&video);
    assert!(c.stdin(Stdio::null()).status().expect("run ffmpeg").success(), "ffmpeg could not make the clip");
    Some(video)
}

#[test]
fn real_a_recording_that_switches_language_is_never_refused_for_someone_who_named_no_language() {
    if !REAL_ENGINE {
        return;
    }
    let _one = one_engine_at_a_time();
    let Some(model) = approved_model_file() else { return };
    case(|cx| {
        let fx = Fx::new(cx);
        let Some(video) = mixed_clip(&cx.scratch.path("real")) else { return };
        let stem = cx.scratch.path("out/clip");
        let span = |extra: &[&str]| {
            let (v, o) = (video.to_str().unwrap(), fx.out.to_str().unwrap());
            let mut a = vec!["frames", v, "0", "57.5", "1000000", "-o", o, "--transcript", "--model", model.to_str().unwrap()];
            a.extend_from_slice(extra);
            fx.cx.cmd().args(a.iter().map(OsString::from)).env("LC_ALL", "C").cwd(fx.cx.scratch.root()).timeout(std::time::Duration::from_secs(600)).run()
        };
        // no language asked: a transcript of the whole recording, and a line saying what was heard
        let r = span(&[]);
        assert_eq!(r.code, Some(0), "{}", r.stderr_str());
        // ... listening to both of its stretches, not only the first 30 seconds
        assert!(r.stderr_str().contains("2 stretches checked") || r.stderr_str().contains("(stretches of up to 30 s)"), "{}", r.stderr_str());
        let srt = fs::read_to_string(stem.join("transcript-0.000-57.500.srt")).unwrap();
        let last_end = srt.lines().filter(|l| l.contains(" --> ")).last().and_then(|l| l.split(" --> ").nth(1)).unwrap().to_string();
        assert!(last_end.starts_with("00:00:5"), "the transcript stops at {last_end}: {srt}");
        // naming English: the English parts come out right, and nothing is refused
        let r = span(&["--language", "en"]);
        assert_eq!(r.code, Some(0), "{}", r.stderr_str());
        let txt = fs::read_to_string(stem.join("transcript-0.000-57.500.txt")).unwrap().to_lowercase();
        assert!(txt.contains("weather") && txt.contains("train"), "transcript was {txt:?}");
        // the run uses the language decided from the stretches, not the engine's guess from its
        // first 30 s: this span starts in Polish, and English was asked for
        fs::remove_dir_all(cx.scratch.path("out")).unwrap();
        let (v, o) = (video.to_str().unwrap(), fx.out.to_str().unwrap());
        let r = fx.cx.cmd().args(["frames", v, "17", "57.5", "1000000", "-o", o, "--transcript", "--model", model.to_str().unwrap(), "--language", "en"].iter().map(OsString::from)).env("LC_ALL", "C").cwd(fx.cx.scratch.root()).timeout(std::time::Duration::from_secs(600)).run();
        assert_eq!(r.code, Some(0), "{}", r.stderr_str());
        assert!(r.stderr_str().contains("1 of 2 checked stretches do not sound like en"), "{}", r.stderr_str());
        let txt = fs::read_to_string(stem.join("transcript-17.000-57.500.txt")).unwrap().to_lowercase();
        assert!(txt.contains("thank you") || txt.contains("door"), "transcript was {txt:?}");
        // naming Polish: either the engine hears Polish somewhere and the run goes on, or it is
        // refused with its reason and no transcript; never an empty or partial transcript
        fs::remove_dir_all(cx.scratch.path("out")).unwrap();
        let r = span(&["--language", "pl"]);
        if r.code == Some(0) {
            let txt = fs::read_to_string(stem.join("transcript-0.000-57.500.txt")).unwrap();
            assert!(!txt.trim().is_empty());
        } else {
            fail(&r, "the audio is not in pl: ");
            assert!(r.stderr_str().contains("pull each language's span as its own run"), "{}", r.stderr_str());
            no_transcript(cx);
        }
    });
}

/// A short recording (the length of its speech) made of one synthetic voice after another, at
/// espeak-ng's own speaking rate:
/// `(espeak-ng voice, text)` for each part.
fn voices_clip(dir: &Path, parts: &[(&str, &str)]) -> Option<PathBuf> {
    if std::env::var("VFRAME_SKIP_ENGINE_TESTS").as_deref() == Ok("1") || std::env::var("VFRAME_SKIP_FFMPEG_TESTS").as_deref() == Ok("1") {
        eprintln!("skipped: engine tests are switched off");
        return None;
    }
    let on_path = |n: &str| std::env::var_os("PATH").map_or(false, |p| std::env::split_paths(&p).any(|d| d.join(n).is_file()));
    assert!(on_path("ffmpeg") && on_path("espeak-ng"), "ffmpeg and espeak-ng must be on PATH (set VFRAME_SKIP_ENGINE_TESTS=1 to skip the real-engine cases on purpose)");
    fs::create_dir_all(dir).unwrap();
    let mut c = Command::new("ffmpeg");
    c.args(["-nostdin", "-v", "error", "-f", "lavfi", "-i", "testsrc=size=64x48:rate=5:duration=60"]);
    for (i, (voice, text)) in parts.iter().enumerate() {
        let wav = dir.join(format!("part{i}.wav"));
        let ok = Command::new("espeak-ng").args(["-v", voice, "-w"]).arg(&wav).arg(text).stdin(Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
        assert!(ok, "espeak-ng failed");
        c.arg("-i").arg(wav);
    }
    let inputs: String = (1..=parts.len()).map(|i| format!("[{i}:a]")).collect();
    let video = dir.join("clip.mp4");
    c.args(["-filter_complex", &format!("{inputs}concat=n={}:v=0:a=1[a]", parts.len()), "-map", "0:v", "-map", "[a]", "-c:v", "mpeg4", "-c:a", "aac", "-shortest", "-y"]).arg(&video);
    assert!(c.stdin(Stdio::null()).status().expect("run ffmpeg").success(), "ffmpeg could not make the clip");
    Some(video)
}

/// The seconds in the first `vframe: warning: no speech recognized in A..B ` line of `err`.
fn unheard_range(err: &str) -> Option<(f64, f64)> {
    let rest = err.split("vframe: warning: no speech recognized in ").nth(1)?;
    let (a, rest) = rest.split_once("..")?;
    let b: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    Some((a.parse().ok()?, b.parse().ok()?))
}

const ENGLISH_SENTENCE: &str = "The quick brown fox jumps over the lazy dog. Please close the door when you leave the house.";
const POLISH_SENTENCE: &str = "Dzisiaj jest bardzo ładna pogoda, więc idziemy na spacer do parku.";

#[test]
fn real_a_short_switch_of_language_is_never_dropped_silently() {
    if !REAL_ENGINE {
        return;
    }
    let _one = one_engine_at_a_time();
    let Some(model) = approved_model_file() else { return };
    case(|cx| {
        let fx = Fx::new(cx);
        let Some(video) = voices_clip(&cx.scratch.path("real"), &[("en", ENGLISH_SENTENCE), ("pl", POLISH_SENTENCE)]) else { return };
        let r = fx.cx.cmd().args(["frames", video.to_str().unwrap(), "0", "9.6", "100", "-o", fx.out.to_str().unwrap(), "--transcript", "--model", model.to_str().unwrap()].iter().map(OsString::from)).env("LC_ALL", "C").cwd(fx.cx.scratch.root()).timeout(std::time::Duration::from_secs(600)).run();
        // a warning, not a refusal: the run is a success and the transcript is written
        assert_eq!(r.code, Some(0), "{}", r.stderr_str());
        let txt = fs::read_to_string(cx.scratch.path("out/clip/transcript-0.000-9.600.txt")).unwrap().to_lowercase();
        assert!(txt.contains("fox") && txt.contains("door"), "the English is in the transcript: {txt:?}");
        // The engine, told nothing, hears English. What it does with the Polish depends on the voice
        // and the encoding (docs/languages.md, A short switch): it either drops it, and then the warning must
        // name the Polish span and say what to do, or writes it out as misheard text after the
        // English. What must never happen is the Polish span vanishing with no word on stderr.
        let err = r.stderr_str();
        let after_english = txt.split("house.").nth(1).unwrap_or("").trim();
        match unheard_range(&err) {
            Some((a, b)) => {
                assert!((4.0..6.0).contains(&a) && b > 8.5, "the range {a}..{b} is not the Polish span, which is about 5 s to 9.5 s: {err}");
                assert!(err.contains("If the recording switches language, run that span on its own with its own --language"), "{err}");
            }
            None => assert!(!after_english.is_empty(), "the Polish span left no text and no warning (transcript {txt:?}): {err}"),
        }
    });
}

#[test]
fn real_speech_in_one_language_says_no_warning() {
    if !REAL_ENGINE {
        return;
    }
    let _one = one_engine_at_a_time();
    let Some(model) = approved_model_file() else { return };
    case(|cx| {
        let fx = Fx::new(cx);
        let Some(video) = voices_clip(&cx.scratch.path("real"), &[("en", ENGLISH_SENTENCE), ("en", "Thank you very much for your help today. The museum is open from Tuesday to Sunday.")]) else { return };
        let r = fx.cx.cmd().args(["frames", video.to_str().unwrap(), "0", "12", "100", "-o", fx.out.to_str().unwrap(), "--transcript", "--model", model.to_str().unwrap()].iter().map(OsString::from)).env("LC_ALL", "C").cwd(fx.cx.scratch.root()).timeout(std::time::Duration::from_secs(600)).run();
        assert_eq!(r.code, Some(0), "{}", r.stderr_str());
        assert!(!r.stderr_str().contains("warning"), "{}", r.stderr_str());
        let txt = fs::read_to_string(cx.scratch.path("out/clip/transcript-0.000-12.000.txt")).unwrap().to_lowercase();
        assert!(txt.contains("fox") && txt.contains("museum"), "{txt:?}");
    });
}
