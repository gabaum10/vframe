//! `vframe`, black box: every case runs the built `vframe` executable (`CARGO_BIN_EXE_vframe`) and
//! looks at its exit status, stdout, stderr and the files it leaves behind.
//!
//! Three kinds of case:
//!
//! * the real-ffmpeg cases generate tiny videos with `ffmpeg` and need `ffmpeg`/`ffprobe` on `PATH`.
//!   If they are missing the suite FAILS (a machine that cannot run it never looks green);
//!   `VFRAME_SKIP_FFMPEG_TESTS=1` skips them on purpose;
//! * the stub cases put a recording `ffmpeg`/`ffprobe` ahead on `PATH`, so the exact arguments,
//!   environment and file effects of every call are checked, with no video at all;
//! * the table cases are command lines that must be refused before anything runs.

mod common;

use common::{case, Cmd, Cx, Out};
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const HELP: &str = vframe::HELP;
const SYNTAX: &str = "vframe frames <video> <start> <end> <every>";

// ------------------------------------------------------------------------------------ fixtures

fn on_path(name: &str) -> bool {
    std::env::var_os("PATH").map_or(false, |p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

/// True when the real-ffmpeg cases should run. Missing tools fail the suite unless the skip is asked
/// for by name.
fn real_ffmpeg() -> bool {
    if std::env::var("VFRAME_SKIP_FFMPEG_TESTS").as_deref() == Ok("1") {
        eprintln!("skipped: VFRAME_SKIP_FFMPEG_TESTS=1");
        return false;
    }
    assert!(
        on_path("ffmpeg") && on_path("ffprobe"),
        "ffmpeg/ffprobe not on PATH: the vframe tests cannot run here (set VFRAME_SKIP_FFMPEG_TESTS=1 to skip them on purpose)"
    );
    true
}

/// A 3 second, 5 fps, 64x48 video. Different `source` strings give different pictures.
fn make_video(path: &Path, source: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let st = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i", source, "-c:v", "mpeg4", "-q:v", "2", "-y"])
        .arg(path)
        .stdin(Stdio::null())
        .status()
        .expect("run ffmpeg");
    assert!(st.success(), "ffmpeg could not make {}", path.display());
}

const SRC_A: &str = "testsrc=size=64x48:rate=5:duration=3";
const SRC_B: &str = "color=c=red:size=64x48:rate=5:duration=3";

macro_rules! v {
    ($fx:expr, $($a:expr),* $(,)?) => { $fx.vf(vec![$(OsString::from($a)),*]) };
}

struct Fx<'a> {
    cx: &'a Cx,
    tmp: PathBuf,
    out: PathBuf,
    vid_a: PathBuf,
    vid_b: PathBuf,
}

impl<'a> Fx<'a> {
    /// Two different videos named `final.mp4` in different directories, made by ffmpeg.
    fn real(cx: &'a Cx) -> Fx<'a> {
        let fx = Fx::bare(cx);
        make_video(&fx.vid_a, SRC_A);
        make_video(&fx.vid_b, SRC_B);
        fx
    }

    /// The same two paths as empty regular files: enough for everything that is refused or stubbed.
    fn bare(cx: &'a Cx) -> Fx<'a> {
        let tmp = cx.scratch.root().to_path_buf();
        let fx = Fx { cx, out: tmp.join("out"), vid_a: tmp.join("a/final.mp4"), vid_b: tmp.join("b/final.mp4"), tmp };
        cx.scratch.mkdir("home");
        for p in [&fx.vid_a, &fx.vid_b] {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, b"").unwrap();
        }
        fx
    }

    /// A command: the scratch directory as cwd, a C locale, nothing else of the environment.
    fn vf(&self, args: Vec<OsString>) -> Cmd<'a> {
        self.cx.cmd().args(args).env("LC_ALL", "C").cwd(&self.tmp)
    }

    fn run(&self, args: &[&str]) -> Out {
        self.vf(args.iter().map(OsString::from).collect()).run()
    }

    fn frame_path(&self, secs: &str, name: &str) -> PathBuf {
        self.out.join("final").join(secs).join(name)
    }

    /// Install recording stubs for ffmpeg and ffprobe ahead on `PATH`; returns the log they append to.
    fn stubs(&self) -> Stubs {
        let bin = self.cx.scratch.mkdir("stub-bin");
        let write = |name: &str, body: &str| {
            let p = bin.join(name);
            fs::write(&p, body).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        };
        write("ffmpeg", STUB_FFMPEG);
        write("ffprobe", STUB_FFPROBE);
        let real = std::env::var("PATH").unwrap_or_default();
        Stubs { path: format!("{}:{real}", bin.display()), log: self.tmp.join("stub.log") }
    }

    /// A command that runs with the stubs.
    fn vfs(&self, st: &Stubs, args: Vec<OsString>) -> Cmd<'a> {
        self.vf(args).env("PATH", &st.path).env("STUB_LOG", &st.log)
    }
}

struct Stubs {
    path: String,
    log: PathBuf,
}

impl Stubs {
    /// The log with the scratch root spelled `<S>`.
    fn text(&self, fx: &Fx) -> String {
        let t = fs::read_to_string(&self.log).unwrap_or_default();
        t.replace(fx.tmp.to_str().unwrap(), "<S>")
    }
}

/// Logs its arguments and environment, then writes a stand-in image to the last argument.
/// `STUB_FFMPEG_EXIT` makes it fail (after writing, with `STUB_FFMPEG_PARTIAL=1`), `STUB_FFMPEG_EMPTY=1` makes it
/// write nothing, `STUB_FFMPEG_WRITE=short|truncated|text` makes it exit 0 after writing 4 bytes of text or a JPEG
/// that stops before its end marker (the default output is a minimal JPEG-shaped file),
/// `STUB_FFMPEG_FAIL_ON=<name>` and `STUB_FFMPEG_WRITE_ON=<name>` limit a failure or a bad write to an output
/// ending in that name.
const STUB_FFMPEG: &str = r#"#!/bin/sh
{
  printf 'ffmpeg'
  for a in "$@"; do printf ' [%s]' "$a"; done
  printf '\n'
  printf 'env LC_NUMERIC=%s umask=%s\n' "${LC_NUMERIC-unset}" "$(umask)"
} >> "$STUB_LOG"
for last; do :; done
out=${last#file:}
fail=${STUB_FFMPEG_EXIT:-0}
if [ -n "${STUB_FFMPEG_FAIL_ON:-}" ]; then
  case "$out" in *"$STUB_FFMPEG_FAIL_ON") fail=1 ;; esac
fi
if [ "$fail" != 0 ]; then
  [ "${STUB_FFMPEG_PARTIAL:-}" = 1 ] && printf 'partial\n' > "$out"
  echo "ffmpeg: stub failure" >&2
  exit "$fail"
fi
[ "${STUB_FFMPEG_EMPTY:-}" = 1 ] && exit 0
mode=${STUB_FFMPEG_WRITE:-}
if [ -n "${STUB_FFMPEG_WRITE_ON:-}" ]; then
  case "$out" in *"$STUB_FFMPEG_WRITE_ON") ;; *) mode= ;; esac
fi
case "$mode" in
  short) printf 'FAKE' > "$out" ;;
  truncated) printf '\377\330\377\340stub-image' > "$out" ;;
  text) printf 'not a jpeg\377\331' > "$out" ;;
  *) printf '\377\330\377\340stub-image\377\331' > "$out" ;;
esac
"#;

const STUB_FFPROBE: &str = r#"#!/bin/sh
{
  printf 'ffprobe'
  for a in "$@"; do printf ' [%s]' "$a"; done
  printf '\n'
} >> "$STUB_LOG"
case " $* " in
  *stream=height*)
    if [ -n "${STUB_HEIGHT_EXIT:-}" ]; then echo "ffprobe: stub failure" >&2; exit "$STUB_HEIGHT_EXIT"; fi
    printf '%s\n' "${STUB_HEIGHT-48}" ;;
  *stream=r_frame_rate*)
    [ -z "${STUB_RATE_EXIT:-}" ] || exit "$STUB_RATE_EXIT"
    printf '%s\n' "${STUB_R_RATE-5/1}" ;;
  *stream=avg_frame_rate*)
    [ -z "${STUB_RATE_EXIT:-}" ] || exit "$STUB_RATE_EXIT"
    printf '%s\n' "${STUB_AVG_RATE-5/1}" ;;
esac
"#;

fn over(n: &str, cap: &str) -> String {
    format!("this pull is {n} frames, over the limit of {cap}. Nothing was written.\nRaise the limit with --max-frames N (or VFRAME_MAX_FRAMES=N), or use a larger interval or a shorter span.")
}

fn visible(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with('.')).collect();
    v.sort();
    v
}

/// Every path under `root`, relative, sorted.
fn tree(root: &Path) -> Vec<String> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            out.push(p.strip_prefix(base).unwrap().to_string_lossy().into_owned());
            if p.is_dir() {
                walk(base, &p, out);
            }
        }
    }
    let mut v = Vec::new();
    walk(root, root, &mut v);
    v.sort();
    v
}

fn ok(o: &Out) {
    assert_eq!(o.code, Some(0), "stderr: {}", o.stderr_str());
}

fn realpath(p: &Path) -> String {
    fs::canonicalize(p).unwrap().to_string_lossy().into_owned()
}

fn bytes(p: &Path) -> Vec<u8> {
    fs::read(p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
}

/// Height in pixels of a JPEG, asked of ffprobe.
fn height_of(p: &Path) -> u32 {
    let o = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=height", "-of", "csv=p=0"])
        .arg(format!("file:{}", p.display()))
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).trim().parse().unwrap_or_else(|_| panic!("no height for {}", p.display()))
}

// ============================================================================ output layout

#[test]
fn layout_ordinary_pull_lands_where_callers_read_it() {
    if !real_ffmpeg() {
        return;
    }
    case(|cx| {
        let fx = Fx::real(cx);
        let r = v!(fx, "frame", &fx.vid_a, "1", "-o", &fx.out).run();
        ok(&r);
        assert!(fs::metadata(fx.frame_path("1.000", "full.jpg")).unwrap().len() > 0);
        // <out>/<stem>/<seconds>/full.jpg, and nothing else visible in the stem dir
        assert_eq!(visible(&fx.out.join("final")), ["1.000"]);
    });
}

#[test]
fn layout_every_timestamp_form_lands_in_the_same_seconds_dir() {
    if !real_ffmpeg() {
        return;
    }
    case(|cx| {
        let fx = Fx::real(cx);
        for ts in ["1", "0:01", "1.000"] {
            ok(&v!(fx, "frame", &fx.vid_a, ts, "-o", &fx.out).run());
        }
        assert_eq!(visible(&fx.out.join("final")), ["1.000"]);
    });
}

#[test]
fn layout_frames_and_crop_land_in_the_same_layout() {
    if !real_ffmpeg() {
        return;
    }
    case(|cx| {
        let fx = Fx::real(cx);
        ok(&v!(fx, "frames", &fx.vid_a, "0", "1", "0.5", "-o", &fx.out).run());
        ok(&v!(fx, "crop", &fx.vid_a, "1", "32", "24", "--size", "20x20", "-o", &fx.out).run());
        assert_eq!(visible(&fx.out.join("final")), ["0.000", "0.500", "1.000"]);
        assert_eq!(visible(&fx.out.join("final/1.000")), ["crop-32x24-20x20.jpg", "full.jpg"]);
    });
}

// ============================================================================ one source video per output directory

#[test]
fn collision_control_the_two_videos_really_give_different_frames() {
    if !real_ffmpeg() {
        return;
    }
    case(|cx| {
        // Without this, "the frames were not overwritten" could pass on identical pictures.
        let fx = Fx::real(cx);
        let (out_a, out_b) = (fx.tmp.join("ctl-a"), fx.tmp.join("ctl-b"));
        ok(&v!(fx, "frame", &fx.vid_a, "1", "-o", &out_a).run());
        ok(&v!(fx, "frame", &fx.vid_b, "1", "-o", &out_b).run());
        assert_ne!(bytes(&out_a.join("final/1.000/full.jpg")), bytes(&out_b.join("final/1.000/full.jpg")));
    });
}

#[test]
fn collision_second_video_with_the_same_name_is_refused_and_nothing_changes() {
    if !real_ffmpeg() {
        return;
    }
    case(|cx| {
        let fx = Fx::real(cx);
        ok(&v!(fx, "frame", &fx.vid_a, "1", "-o", &fx.out).run());
        let before_hash = bytes(&fx.frame_path("1.000", "full.jpg"));
        let before_tree = tree(&fx.out);
        let b = fx.vid_b.to_str().unwrap().to_string();
        let lines: [Vec<&str>; 4] = [
            vec!["frame", &b, "1"], // same seconds dir: the overwrite
            vec!["frame", &b, "2"], // new seconds dir: the silent mix
            vec!["frames", &b, "0", "1", "0.5"],
            vec!["crop", &b, "1", "32", "24"],
        ];
        for line in &lines {
            let mut args = line.clone();
            args.extend(["-o", fx.out.to_str().unwrap()]);
            let r = fx.run(&args);
            assert_ne!(r.code, Some(0), "{line:?} was accepted");
            let e = r.stderr_str();
            assert!(e.contains("collision"), "{e}");
            assert!(e.contains(&realpath(&fx.vid_a)), "{e}"); // names both paths
            assert!(e.contains(&realpath(&fx.vid_b)), "{e}");
            assert!(e.contains("-o"), "{e}"); // says what to do
        }
        assert_eq!(bytes(&fx.frame_path("1.000", "full.jpg")), before_hash);
        assert_eq!(tree(&fx.out), before_tree);
    });
}

#[test]
fn collision_the_other_video_gets_its_own_output_dir() {
    if !real_ffmpeg() {
        return;
    }
    case(|cx| {
        let fx = Fx::real(cx);
        ok(&v!(fx, "frame", &fx.vid_a, "1", "-o", &fx.out).run());
        let out2 = fx.tmp.join("out2");
        ok(&v!(fx, "frame", &fx.vid_b, "1", "-o", &out2).run());
        assert_ne!(bytes(&fx.frame_path("1.000", "full.jpg")), bytes(&out2.join("final/1.000/full.jpg")));
    });
}

#[test]
fn collision_same_source_repull_proceeds() {
    if !real_ffmpeg() {
        return;
    }
    case(|cx| {
        let fx = Fx::real(cx);
        ok(&v!(fx, "frame", &fx.vid_a, "1", "-o", &fx.out).run());
        let first = bytes(&fx.frame_path("1.000", "full.jpg"));
        // again by absolute path, by relative path, and through a symlink of the same name
        let link_dir = fx.tmp.join("links");
        fs::create_dir_all(&link_dir).unwrap();
        std::os::unix::fs::symlink(&fx.vid_a, link_dir.join("final.mp4")).unwrap();
        let videos: [(PathBuf, &str); 3] = [(fx.vid_a.clone(), "abs"), (PathBuf::from("a/final.mp4"), "rel"), (link_dir.join("final.mp4"), "link")];
        for (video, how) in &videos {
            for cmd in [&["frame", "1"][..], &["frame", "2"], &["frames", "0", "1", "1"]] {
                let mut args: Vec<OsString> = vec![cmd[0].into(), video.into()];
                args.extend(cmd[1..].iter().map(OsString::from));
                args.extend([OsString::from("-o"), fx.out.clone().into()]);
                let r = fx.vf(args).run();
                assert_eq!(r.code, Some(0), "{how} {cmd:?}: {}", r.stderr_str());
                assert!(!r.stderr_str().contains("WARNING"));
            }
        }
        assert_eq!(bytes(&fx.frame_path("1.000", "full.jpg")), first);
    });
}

#[test]
fn collision_the_record_names_the_source_and_is_private() {
    if !real_ffmpeg() {
        return;
    }
    case(|cx| {
        let fx = Fx::real(cx);
        ok(&v!(fx, "frame", &fx.vid_a, "1", "-o", &fx.out).run());
        let rec = fx.out.join("final/.vframe-source");
        assert_eq!(fs::read_to_string(&rec).unwrap().trim(), realpath(&fx.vid_a));
        assert_eq!(fs::metadata(&rec).unwrap().permissions().mode() & 0o077, 0);
    });
}

#[test]
fn collision_pre_existing_dir_with_no_record_is_adopted_loudly() {
    if !real_ffmpeg() {
        return;
    }
    case(|cx| {
        let fx = Fx::real(cx);
        // what an older vframe left behind: frames, no record
        let legacy = fx.out.join("final/5.000");
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("full.jpg"), b"old").unwrap();
        let r = v!(fx, "frame", &fx.vid_a, "1", "-o", &fx.out).run();
        ok(&r);
        let e = r.stderr_str();
        assert!(e.contains("WARNING"), "{e}");
        assert!(e.contains(fx.out.join("final").to_str().unwrap()), "{e}");
        assert!(e.contains(&realpath(&fx.vid_a)), "{e}");
        // the warning is once: the dir is recorded now, and a different source is refused
        let r = v!(fx, "frame", &fx.vid_a, "2", "-o", &fx.out).run();
        assert_eq!((r.code, r.stderr_str().contains("WARNING")), (Some(0), false));
        let r = v!(fx, "frame", &fx.vid_b, "1", "-o", &fx.out).run();
        assert_ne!(r.code, Some(0));
        assert!(r.stderr_str().contains("collision"));
    });
}

#[test]
fn collision_new_or_empty_stem_dir_is_claimed_without_a_warning() {
    if !real_ffmpeg() {
        return;
    }
    case(|cx| {
        let fx = Fx::real(cx);
        fs::create_dir_all(fx.out.join("final")).unwrap();
        let r = v!(fx, "frame", &fx.vid_a, "1", "-o", &fx.out).run();
        ok(&r);
        assert!(!r.stderr_str().contains("WARNING"));
    });
}

#[test]
fn collision_failed_pull_past_the_end_still_fails_loudly() {
    if !real_ffmpeg() {
        return;
    }
    case(|cx| {
        let fx = Fx::real(cx);
        let r = v!(fx, "frame", &fx.vid_a, "99", "-o", &fx.out).run();
        assert_ne!(r.code, Some(0));
        // whichever way ffmpeg fails (an error, or no frame), the message names the second and the file
        assert!(r.stderr_str().contains("frame at 99.000s in final.mp4 (past end of video?)"), "{}", r.stderr_str());
    });
}

// ============================================================================ the frame cap

/// `vid_a` is 3 s at 5 fps. `frames vid 0 2.9 0.5` pulls t = 0, .5, ... 2.5: six frames.
const SPAN: [&str; 3] = ["0", "2.9", "0.5"];

#[test]
fn cap_over_the_cap_is_refused_before_anything_is_written() {
    case(|cx| {
        let fx = Fx::bare(cx);
        let r = v!(fx, "frames", &fx.vid_a, SPAN[0], SPAN[1], SPAN[2], "-o", &fx.out, "--max-frames", "5").run();
        assert_ne!(r.code, Some(0));
        let e = r.stderr_str();
        assert!(e.contains('6'), "{e}"); // names the count
        assert!(e.contains("--max-frames"), "{e}"); // names the flag
        assert!(e.contains("VFRAME_MAX_FRAMES"), "{e}");
        assert!(!fx.out.exists(), "refusal wrote {:?}", tree(&fx.out));
    });
}

#[test]
fn cap_refusal_leaves_an_existing_output_dir_untouched() {
    if !real_ffmpeg() {
        return;
    }
    case(|cx| {
        let fx = Fx::real(cx);
        ok(&v!(fx, "frame", &fx.vid_a, "1", "-o", &fx.out).run());
        let before = tree(&fx.out);
        let r = v!(fx, "frames", &fx.vid_a, SPAN[0], SPAN[1], SPAN[2], "-o", &fx.out, "--max-frames", "5").run();
        assert_ne!(r.code, Some(0));
        assert_eq!(tree(&fx.out), before);
    });
}

#[test]
fn cap_exactly_at_the_cap_is_allowed() {
    if !real_ffmpeg() {
        return;
    }
    case(|cx| {
        let fx = Fx::real(cx);
        let r = v!(fx, "frames", &fx.vid_a, SPAN[0], SPAN[1], SPAN[2], "-o", &fx.out, "--max-frames", "6").run();
        ok(&r);
        assert_eq!(visible(&fx.out.join("final")).len(), 6);
    });
}

#[test]
fn cap_default_refuses_a_tiny_interval_over_a_long_span() {
    case(|cx| {
        // 0.001 s steps over an hour: 3,600,001 frames. Must be refused by arithmetic, fast.
        let fx = Fx::bare(cx);
        let r = v!(fx, "frames", &fx.vid_a, "0", "1:00:00", "0.001", "-o", &fx.out).run();
        assert_ne!(r.code, Some(0));
        let e = r.stderr_str();
        assert!(e.contains("3600001"), "{e}");
        assert!(e.contains("3000"), "{e}"); // the default limit
        assert!(e.contains("--max-frames"), "{e}");
        assert!(!fx.out.exists());
    });
}

#[test]
fn cap_default_is_not_hit_by_a_full_period_at_one_fps() {
    case(|cx| {
        // 25 min at 1 fps = 1501 frames; 2 fps over 12 min = 1441. Both must pass the cap. The cap
        // check runs before any write, so ask for a cap one below the count and read the number it
        // reports, then confirm the default is far above it.
        let fx = Fx::bare(cx);
        for (span, every, expect) in [(("0", "25:00"), "1", 1501), (("0", "12:00"), "0.5", 1441)] {
            let cap = (expect - 1).to_string();
            let r = v!(fx, "frames", &fx.vid_a, span.0, span.1, every, "-o", &fx.out, "--max-frames", &cap).run();
            assert_ne!(r.code, Some(0));
            assert!(r.stderr_str().contains(&expect.to_string()), "{}", r.stderr_str());
        }
        let h = fx.run(&["help"]);
        assert!(h.stdout_str().contains("default: 3000"));
    });
}

#[test]
fn cap_env_sets_the_default_and_the_flag_wins() {
    if !real_ffmpeg() {
        return;
    }
    case(|cx| {
        let fx = Fx::real(cx);
        let r = v!(fx, "frames", &fx.vid_a, SPAN[0], SPAN[1], SPAN[2], "-o", &fx.out).env("VFRAME_MAX_FRAMES", "2").run();
        assert_ne!(r.code, Some(0));
        assert!(!fx.out.exists());
        let r = v!(fx, "frames", &fx.vid_a, SPAN[0], SPAN[1], SPAN[2], "-o", &fx.out, "--max-frames", "6").env("VFRAME_MAX_FRAMES", "2").run();
        ok(&r);
    });
}

#[test]
fn cap_bad_cap_values_are_rejected() {
    case(|cx| {
        let fx = Fx::bare(cx);
        for bad in ["0", "-1", "abc", "1.5", "1000000000"] {
            let r = v!(fx, "frames", &fx.vid_a, SPAN[0], SPAN[1], SPAN[2], "-o", &fx.out, "--max-frames", bad).run();
            assert_ne!(r.code, Some(0), "{bad}");
            assert!(!fx.out.exists(), "{bad}");
        }
    });
}

// ============================================================================ help and the interval syntax

#[test]
fn help_states_the_positional_form_plainly() {
    case(|cx| {
        let fx = Fx::bare(cx);
        for args in [&["help"][..], &["--help"], &["-h"], &[]] {
            let r = fx.run(args);
            assert_eq!(r.code, Some(0), "{args:?}");
            let o = r.stdout_str();
            assert!(o.contains(SYNTAX), "{args:?}");
            assert!(o.contains("positional"));
            assert!(o.contains("SECONDS"));
            assert!(o.contains("There is no --every"));
        }
    });
}

#[test]
fn help_subcommand_help_flag_prints_usage() {
    case(|cx| {
        let fx = Fx::bare(cx);
        for cmd in ["frame", "frames", "crop"] {
            let r = fx.run(&[cmd, "--help"]);
            assert_eq!(r.code, Some(0), "{cmd}");
            assert!(r.stdout_str().contains(SYNTAX));
        }
    });
}

#[test]
fn help_interval_flags_fail_with_the_right_syntax_and_write_nothing() {
    case(|cx| {
        let fx = Fx::bare(cx);
        for flag in [&["--every", "2"][..], &["--every=2"], &["--interval", "2"], &["--fps", "1"]] {
            let mut args = vec!["frames", fx.vid_a.to_str().unwrap(), "0", "1"];
            args.extend(flag);
            args.extend(["-o", fx.out.to_str().unwrap()]);
            let r = fx.run(&args);
            assert_ne!(r.code, Some(0), "{flag:?}");
            let e = r.stderr_str();
            assert!(e.contains("fourth positional"), "{e}");
            assert!(e.contains("<every>"), "{e}");
            assert!(!fx.out.exists(), "{flag:?}");
        }
    });
}

#[test]
fn help_missing_interval_error_says_it_is_positional() {
    case(|cx| {
        let fx = Fx::bare(cx);
        let r = v!(fx, "frames", &fx.vid_a, "0", "1", "-o", &fx.out).run();
        assert_ne!(r.code, Some(0));
        assert!(r.stderr_str().contains("positional"));
    });
}

#[test]
fn help_the_positional_form_works() {
    if !real_ffmpeg() {
        return;
    }
    case(|cx| {
        let fx = Fx::real(cx);
        let r = v!(fx, "frames", &fx.vid_a, "0", "1", "0.5", "-o", &fx.out).run();
        ok(&r);
        assert!(r.stdout_str().contains("3 frames"));
    });
}

#[test]
fn help_the_docs_and_help_give_the_same_form() {
    case(|cx| {
        let fx = Fx::bare(cx);
        let page = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/commands.md")).unwrap();
        assert!(page.contains(SYNTAX));
        assert!(page.contains("there is no `--every`"));
        assert!(fx.run(&["help"]).stdout_str().contains(SYNTAX));
    });
}

/// The help a release binary prints (the built-in engine): what `docs/commands.md` must carry
/// verbatim between its help markers. Built from the same files `vframe::HELP` is, so it does not
/// depend on which features this test was compiled with.
const RELEASE_HELP: &str = concat!(include_str!("../src/help.txt"), include_str!("../src/help-transcribe.txt"), include_str!("../src/help-embedded.txt"));

/// `docs/commands.md` carries the release help exactly, and is never hand-edited: with
/// `VFRAME_BLESS_DOCS=1` this test rewrites the block from the help text instead of checking it.
#[test]
fn help_the_docs_carry_the_release_help() {
    const BEGIN: &str = "<!-- help:begin -->\n```text\n";
    const END: &str = "```\n<!-- help:end -->";
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/commands.md");
    let page = fs::read_to_string(&path).unwrap();
    let b = page.find(BEGIN).expect("docs/commands.md has no help:begin marker") + BEGIN.len();
    let e = b + page[b..].find(END).expect("docs/commands.md has no help:end marker");
    if std::env::var_os("VFRAME_BLESS_DOCS").is_some_and(|v| v == "1") {
        assert!(std::env::var_os("CI").is_none(), "VFRAME_BLESS_DOCS rewrites docs/commands.md and is for a local run; CI must check it, not rewrite it");
        fs::write(&path, format!("{}{}{}", &page[..b], RELEASE_HELP, &page[e..])).unwrap();
        return;
    }
    assert!(page[b..e] == *RELEASE_HELP, "docs/commands.md's full usage differs from the help text; regenerate it: VFRAME_BLESS_DOCS=1 cargo test --locked --test cli help_the_docs_carry_the_release_help");
    #[cfg(feature = "transcribe")]
    assert_eq!(HELP, RELEASE_HELP);
}

// ============================================================================ help and the command line

#[test]
fn cli_help_is_the_same_text_however_it_is_asked_for() {
    case(|cx| {
        let fx = Fx::bare(cx);
        // stdout carries exactly the text, exit 0, nothing on stderr; anything after `help` is ignored
        for args in [
            &[][..], &[""], &["help"], &["-h"], &["--help"], &["help", "frames", "--bogus"], &["--help", "x"], &["frame", "-h"], &["frame", "--help"],
            &["frames", "-o", "x", "-h"], &["frames", "--help", "--bogus"], &["crop", "--size", "1x1", "--help"], &["crop", "-h"],
            &["frame", "v", "1", "-s", "-h"],
        ] {
            let r = fx.run(args);
            assert_eq!(r.code, Some(0), "{args:?}");
            assert_eq!(r.stdout_str(), HELP, "{args:?}");
            assert_eq!(r.stderr_str(), "", "{args:?}");
        }
    });
}

/// `--version` and `version` print one line, `vframe <Cargo version>`, to stdout and exit 0; what
/// follows them is ignored, as it is after `help`, and the help names the command.
#[test]
fn cli_version_is_one_line_from_the_package_version() {
    case(|cx| {
        let fx = Fx::bare(cx);
        let want = format!("vframe {}\n", env!("CARGO_PKG_VERSION"));
        for args in [&["--version"][..], &["version"], &["--version", "x"], &["version", "--bogus"]] {
            let r = fx.run(args);
            assert_eq!(r.code, Some(0), "{args:?}");
            assert_eq!(r.stdout_str(), want, "{args:?}");
            assert_eq!(r.stderr_str(), "", "{args:?}");
        }
        assert!(fx.run(&["help"]).stdout_str().contains("vframe version"));
        // only the exact spellings: a near miss is still an unknown command
        for bad in ["-V", "--Version", "VERSION"] {
            let r = fx.run(&[bad]);
            assert_eq!(r.code, Some(1), "{bad}");
            assert_eq!(r.stdout_str(), "", "{bad}");
        }
    });
}

/// Command lines that are refused before a single file is written, and the exact refusal.
#[test]
fn cli_refusals_are_exact() {
    case(|cx| {
        let fx = Fx::bare(cx);
        fs::write(fx.tmp.join("v.mp4"), b"").unwrap();
        for name in [".hidden.mp4", "..x.mp4", ".mp4", "a\nb.mp4", "tab\tname.mp4", ".sp ace.mp4", ".\u{e9}.mp4", "x\u{7f}y.mp4"] {
            fs::write(fx.tmp.join(name), b"").unwrap();
        }
        const FRAME_USAGE: &str = "usage: vframe frame <video> <timestamp> [flags]";
        const FRAMES_USAGE: &str = "usage: vframe frames <video> <start> <end> <every> [flags]  (all four are positional; <every> is seconds between frames, e.g. 0.5)";
        const CROP_USAGE: &str = "usage: vframe crop <video> <timestamp> <x> <y> [flags]";
        const NO_SUCH: &str = ". The interval is the fourth positional argument, in seconds between frames: vframe frames <video> <start> <end> <every> (0.5 = two a second; see: vframe help)";
        let nines = "9".repeat(400);
        let rows: Vec<(Vec<&str>, String)> = vec![
            // the command word
            (vec!["bogus"], "unknown command: bogus (try: vframe help)".into()),
            (vec!["--bogus"], "unknown command: --bogus (try: vframe help)".into()),
            (vec!["FRAME"], "unknown command: FRAME (try: vframe help)".into()),
            (vec![" frame"], "unknown command:  frame (try: vframe help)".into()),
            // frame: shape
            (vec!["frame"], FRAME_USAGE.into()),
            (vec!["frame", "v.mp4"], FRAME_USAGE.into()),
            (vec!["frame", "", "1"], FRAME_USAGE.into()),
            (vec!["frame", "v.mp4", ""], FRAME_USAGE.into()),
            (vec!["frame", "v.mp4", "1", "2"], "unexpected argument: 2".into()),
            (vec!["frame", "v.mp4", "1", "-o", "x", "extra"], "unexpected argument: extra".into()),
            (vec!["frame", "v.mp4", "1", "--bogus"], "unknown flag: --bogus (try: vframe help)".into()),
            (vec!["frame", "-"], "unknown flag: - (try: vframe help)".into()),
            (vec!["frame", "--"], "unknown flag: -- (try: vframe help)".into()),
            (vec!["frame", "v.mp4", "-1"], "unknown flag: -1 (try: vframe help)".into()),
            (vec!["frame", "--max-frames", "5"], "unknown flag: --max-frames (try: vframe help)".into()),
            (vec!["frame", "-o=x", "v.mp4", "1"], "unknown flag: -o=x (try: vframe help)".into()),
            (vec!["frame", "--quality=3", "v.mp4", "1"], "unknown flag: --quality=3 (try: vframe help)".into()),
            // flags that need a value
            (vec!["frame", "v.mp4", "1", "-o"], "-o needs a value".into()),
            (vec!["frame", "v.mp4", "1", "--output-dir", ""], "--output-dir needs a value".into()),
            (vec!["frame", "v.mp4", "1", "-o", "-x"], "-o needs a value".into()),
            (vec!["frame", "v.mp4", "1", "-o", "-"], "-o needs a value".into()),
            (vec!["frame", "v.mp4", "1", "-q"], "-q needs a value".into()),
            (vec!["frame", "v.mp4", "1", "--quality", "-3"], "--quality needs a value".into()),
            (vec!["frame", "v.mp4", "1", "--sharpen-filter"], "--sharpen-filter needs a value".into()),
            (vec!["frames", "v.mp4", "0", "1", "1", "--max-frames"], "--max-frames needs a value".into()),
            (vec!["crop", "v.mp4", "1", "2", "3", "--size"], "--size needs a value".into()),
            // quality, sharpen, bands
            (vec!["frame", "v.mp4", "1", "-q", "0", "-o", "o"], "quality must be 1-31 (got: 0)".into()),
            (vec!["frame", "v.mp4", "1", "-q", "32", "-o", "o"], "quality must be 1-31 (got: 32)".into()),
            (vec!["frame", "v.mp4", "1", "-q", "05", "-o", "o"], "quality must be 1-31 (got: 05)".into()),
            (vec!["frame", "v.mp4", "1", "-q", "abc", "-o", "o"], "quality must be 1-31 (got: abc)".into()),
            (vec!["frame", "v.mp4", "1", "-q", "2.5", "-o", "o"], "quality must be 1-31 (got: 2.5)".into()),
            (vec!["frame", "v.mp4", "1", "-s", "bogus"], "unknown band: bogus (expected full, far, center, near)".into()),
            (vec!["frame", "v.mp4", "1", "-s", ""], "unknown band:  (expected full, far, center, near)".into()),
            (vec!["frame", "-s", "v.mp4", "1"], "unknown band: v.mp4 (expected full, far, center, near)".into()),
            (vec!["frames", "v.mp4", "0", "1", "1", "--sharpen", "FULL"], "unknown band: FULL (expected full, far, center, near)".into()),
            (vec!["frame", "v.mp4", "1", "--sharpen-filter", "scale=1:1", "-o", "o"], "sharpen filter must be a single unsharp filter (got: scale=1:1)".into()),
            (vec!["frame", "v.mp4", "1", "--sharpen-filter", "unsharp=1;rm", "-o", "o"], "sharpen filter must be a single unsharp filter (got: unsharp=1;rm)".into()),
            (vec!["crop", "v.mp4", "1", "2", "3", "--sharpen-filter", "x", "-o", "o"], "sharpen filter must be a single unsharp filter (got: x)".into()),
            (vec!["frame", "v.mp4", "1", "-b", "0:50:50", "-o", "o"], "each band must be greater than 0 (got 0:50:50)".into()),
            (vec!["frame", "v.mp4", "1", "-b", "50:0:50", "-o", "o"], "each band must be greater than 0 (got 50:0:50)".into()),
            (vec!["frame", "v.mp4", "1", "--bands", "000:100:000", "-o", "o"], "each band must be greater than 0 (got 0:100:0)".into()),
            (vec!["frame", "v.mp4", "1", "-b", "10:10:10", "-o", "o"], "band percentages must sum to 100 (got 30)".into()),
            (vec!["frame", "v.mp4", "1", "-b", "099:002:001", "-o", "o"], "band percentages must sum to 100 (got 102)".into()),
            (vec!["frame", "v.mp4", "1", "-b", "1000:1:1", "-o", "o"], "unexpected argument: 1000:1:1".into()),
            (vec!["frame", "v.mp4", "1", "-b", "30:40", "-o", "o"], "unexpected argument: 30:40".into()),
            (vec!["frames", "v.mp4", "0", "1", "1", "-b", "5:5:5", "-o", "o"], "band percentages must sum to 100 (got 15)".into()),
            (vec!["crop", "v.mp4", "1", "2", "3", "-b"], "unknown flag: -b (try: vframe help)".into()),
            // which check comes first
            (vec!["frame", "v.mp4", "1", "-q", "99", "--sharpen-filter", "bad", "-o", "o"], "sharpen filter must be a single unsharp filter (got: bad)".into()),
            (vec!["frame", "v.mp4", "1", "-q", "99", "-b", "1:1:1", "-o", "o"], "quality must be 1-31 (got: 99)".into()),
            (vec!["frame", "missing.mp4", "1", "-q", "99"], "video not found: missing.mp4".into()),
            (vec!["frames", "v.mp4", "0", "1", "1", "-q", "99", "--max-frames", "0"], "quality must be 1-31 (got: 99)".into()),
            (vec!["frames", "v.mp4", "0", "1", "1", "--max-frames", "0", "-b", "1:1:1"], "max frames must be a positive integer (got: 0)".into()),
            // the video
            (vec!["frame", "nonexistent.mp4", "1", "-o", "o"], "video not found: nonexistent.mp4".into()),
            (vec!["frame", ".", "1", "-o", "o"], "video not found: .".into()),
            (vec!["frame", "/tmp", "1", "-o", "o"], "video not found: /tmp".into()),
            (vec!["frames", "nonexistent.mp4", "0", "1", "1"], "video not found: nonexistent.mp4".into()),
            (vec!["crop", "nonexistent.mp4", "1", "2", "3"], "video not found: nonexistent.mp4".into()),
            // timestamps
            (vec!["frame", "v.mp4", "bad", "-o", "o"], "bad timestamp: bad (expected seconds, MM:SS, or HH:MM:SS)".into()),
            (vec!["frame", "v.mp4", "1:2:3:4", "-o", "o"], "bad timestamp: 1:2:3:4 (expected seconds, MM:SS, or HH:MM:SS)".into()),
            (vec!["frame", "v.mp4", "1e3", "-o", "o"], "bad timestamp: 1e3 (expected seconds, MM:SS, or HH:MM:SS)".into()),
            (vec!["frame", "v.mp4", ".5", "-o", "o"], "bad timestamp: .5 (expected seconds, MM:SS, or HH:MM:SS)".into()),
            (vec!["frame", "v.mp4", "5.", "-o", "o"], "bad timestamp: 5. (expected seconds, MM:SS, or HH:MM:SS)".into()),
            (vec!["frame", "v.mp4", "1.5:30", "-o", "o"], "bad timestamp: 1.5:30 (expected seconds, MM:SS, or HH:MM:SS)".into()),
            (vec!["frame", "v.mp4", "1:", "-o", "o"], "bad timestamp: 1: (expected seconds, MM:SS, or HH:MM:SS)".into()),
            (vec!["frame", "v.mp4", " 1", "-o", "o"], "bad timestamp:  1 (expected seconds, MM:SS, or HH:MM:SS)".into()),
            (vec!["frame", "v.mp4", "0x10", "-o", "o"], "bad timestamp: 0x10 (expected seconds, MM:SS, or HH:MM:SS)".into()),
            (vec!["frame", "v.mp4", "1", "-o", ""], "-o needs a value".into()),
            // the output directory
            (vec!["frame", "v.mp4", "1"], "no output dir: pass -o DIR or set VFRAME_OUTPUT_DIR".into()),
            (vec!["frames", "v.mp4", "0", "1", "1"], "no output dir: pass -o DIR or set VFRAME_OUTPUT_DIR".into()),
            (vec!["crop", "v.mp4", "1", "2", "3"], "no output dir: pass -o DIR or set VFRAME_OUTPUT_DIR".into()),
            (vec!["frame", "v.mp4", "1", "-o", "http://x"], "output dir looks like a URL: http://x (must be a local path; use ./ for a relative dir with a colon)".into()),
            (vec!["frame", "v.mp4", "1", "-o", "out:dir"], "output dir looks like a URL: out:dir (must be a local path; use ./ for a relative dir with a colon)".into()),
            (vec!["frame", "v.mp4", "1", "-o", "x:y z"], "output dir looks like a URL: x:y\\ z (must be a local path; use ./ for a relative dir with a colon)".into()),
            (vec!["frame", "v.mp4", "1", "-o", "a+b.c-d:"], "output dir looks like a URL: a+b.c-d: (must be a local path; use ./ for a relative dir with a colon)".into()),
            // names that would make an unsafe directory
            (vec!["frame", ".hidden.mp4", "1", "-o", "o"], "unsafe video name: ./.hidden.mp4 (rename the file)".into()),
            (vec!["frame", "..x.mp4", "1", "-o", "o"], "unsafe video name: ./..x.mp4 (rename the file)".into()),
            (vec!["frame", ".mp4", "1", "-o", "o"], "unsafe video name: ./.mp4 (rename the file)".into()),
            (vec!["frame", ".sp ace.mp4", "1", "-o", "o"], "unsafe video name: ./.sp\\ ace.mp4 (rename the file)".into()),
            (vec!["frame", "a\nb.mp4", "1", "-o", "o"], "unsafe video name: $'./a\\nb.mp4' (rename the file)".into()),
            (vec!["frame", "tab\tname.mp4", "1", "-o", "o"], "unsafe video name: $'./tab\\tname.mp4' (rename the file)".into()),
            (vec!["frame", ".\u{e9}.mp4", "1", "-o", "o"], "unsafe video name: $'./.\\303\\251.mp4' (rename the file)".into()),
            (vec!["frame", "x\u{7f}y.mp4", "1", "-o", "o"], "unsafe video name: $'./x\\177y.mp4' (rename the file)".into()),
            (vec!["frames", ".hidden.mp4", "0", "1", "1", "-o", "o"], "unsafe video name: ./.hidden.mp4 (rename the file)".into()),
            (vec!["crop", ".hidden.mp4", "1", "2", "3", "-o", "o"], "unsafe video name: ./.hidden.mp4 (rename the file)".into()),
            // frames: shape and arithmetic
            (vec!["frames"], FRAMES_USAGE.into()),
            (vec!["frames", "v.mp4", "0", "1"], FRAMES_USAGE.into()),
            (vec!["frames", "v.mp4", "0", "1", "1", "2"], FRAMES_USAGE.into()),
            (vec!["frames", "v.mp4", "0", "1", "x"], "bad interval: x".into()),
            (vec!["frames", "v.mp4", "0", "1", "1e1"], "bad interval: 1e1".into()),
            (vec!["frames", "v.mp4", "0", "1", ".5"], "bad interval: .5".into()),
            (vec!["frames", "v.mp4", "0", "1", "1:00"], "bad interval: 1:00".into()),
            (vec!["frames", "v.mp4", "0", "1", "0"], "interval must be at least 0.001 (got 0)".into()),
            (vec!["frames", "v.mp4", "0", "1", "0.0009"], "interval must be at least 0.001 (got 0.0009)".into()),
            (vec!["frames", "v.mp4", "0", "1", "0.0000"], "interval must be at least 0.001 (got 0.0000)".into()),
            (vec!["frames", "v.mp4", "5", "1", "1"], "start (5) is after end (1)".into()),
            (vec!["frames", "v.mp4", "1:00", "59.999", "1"], "start (1:00) is after end (59.999)".into()),
            (vec!["frames", "v.mp4", "x", "y", "1"], "bad timestamp: x (expected seconds, MM:SS, or HH:MM:SS)".into()),
            (vec!["frames", "v.mp4", "0", "y", "1"], "bad timestamp: y (expected seconds, MM:SS, or HH:MM:SS)".into()),
            (vec!["frames", "v.mp4", "0", "1", "1", "--every", "2"], format!("no such flag: --every{NO_SUCH}")),
            (vec!["frames", "v.mp4", "0", "1", "--every=2"], format!("no such flag: --every{NO_SUCH}")),
            (vec!["frames", "v.mp4", "0", "1", "--interval=2=3"], format!("no such flag: --interval{NO_SUCH}")),
            (vec!["frames", "v.mp4", "0", "1", "--step"], format!("no such flag: --step{NO_SUCH}")),
            (vec!["frames", "v.mp4", "0", "1", "--fps=1"], format!("no such flag: --fps{NO_SUCH}")),
            (vec!["frames", "v.mp4", "0", "1", "--every-x"], "unknown flag: --every-x (try: vframe help)".into()),
            (vec!["frames", "v.mp4", "0", "1", "1", "--max-frames", "abc", "-o", "o"], "max frames must be a positive integer (got: abc)".into()),
            (vec!["frames", "v.mp4", "0", "1", "1", "--max-frames", "1000000000", "-o", "o"], "max frames must be a positive integer (got: 1000000000)".into()),
            // the frame cap
            (vec!["frames", "v.mp4", "0", "10", "1", "-o", "o", "--max-frames", "5"], over("11", "5")),
            (vec!["frames", "v.mp4", "0", "10", "1", "-o", "o", "--max-frames", "10"], over("11", "10")),
            (vec!["frames", "v.mp4", "0", "2.9", "0.5", "-o", "o", "--max-frames", "5"], over("6", "5")),
            (vec!["frames", "v.mp4", "0", "1", "0.0625", "-o", "o", "--max-frames", "5"], over("about 17", "5")),
            (vec!["frames", "v.mp4", "0", "1", "0.3333", "-o", "o", "--max-frames", "2"], over("about 4", "2")),
            (vec!["frames", "v.mp4", "0", "1", "0.333", "-o", "o", "--max-frames", "2"], over("4", "2")),
            (vec!["frames", "v.mp4", "0", "1:00:00", "0.001", "-o", "o"], over("3600001", "3000")),
            (vec!["frames", "v.mp4", "0", "99999999999999999999", "1", "-o", "o"], over("100000000000000000000", "3000")),
            (vec!["frames", "v.mp4", "0", &nines, "1", "-o", "o"], over("+inf", "3000")),
            (vec!["frames", "v.mp4", &nines, &nines, "1", "-o", "o"], "internal: bad timestamp directory: +inf".into()),
            // crop
            (vec!["crop"], CROP_USAGE.into()),
            (vec!["crop", "v.mp4", "1", "2"], CROP_USAGE.into()),
            (vec!["crop", "v.mp4", "1", "2", "3", "4"], CROP_USAGE.into()),
            (vec!["crop", "v.mp4", "1", "abc", "3", "-o", "o"], "x must be a non-negative integer (got: abc)".into()),
            (vec!["crop", "v.mp4", "1", "2", "3x", "-o", "o"], "y must be a non-negative integer (got: 3x)".into()),
            (vec!["crop", "v.mp4", "1", "123456", "3", "-o", "o"], "x must be a non-negative integer (got: 123456)".into()),
            (vec!["crop", "v.mp4", "1", "2", "", "-o", "o"], "y must be a non-negative integer (got: )".into()),
            (vec!["crop", "v.mp4", "1", "1.5", "3", "-o", "o"], "x must be a non-negative integer (got: 1.5)".into()),
            (vec!["crop", "v.mp4", "1", "2", "3", "--size", "0x5"], "bad size: 0x5 (expected WxH, e.g. 400x300)".into()),
            (vec!["crop", "v.mp4", "1", "2", "3", "--size", "05x5"], "bad size: 05x5 (expected WxH, e.g. 400x300)".into()),
            (vec!["crop", "v.mp4", "1", "2", "3", "--size", "100000x5"], "bad size: 100000x5 (expected WxH, e.g. 400x300)".into()),
            (vec!["crop", "v.mp4", "1", "2", "3", "--size", "5X5"], "bad size: 5X5 (expected WxH, e.g. 400x300)".into()),
            (vec!["crop", "v.mp4", "1", "2", "3", "--size", "5x"], "bad size: 5x (expected WxH, e.g. 400x300)".into()),
            (vec!["crop", "v.mp4", "1", "2", "3", "--max-frames", "5"], "unknown flag: --max-frames (try: vframe help)".into()),
            (vec!["crop", "v.mp4", "1", "2", "3", "-q", "0", "-o", "o"], "quality must be 1-31 (got: 0)".into()),
            (vec!["crop", "v.mp4", "x", "2", "3", "-o", "o"], "bad timestamp: x (expected seconds, MM:SS, or HH:MM:SS)".into()),
        ];
        let mut refused = 0;
        for (args, want) in &rows {
            let r = fx.run(args);
            assert_eq!(r.code, Some(1), "{args:?}: stderr {:?}", r.stderr_str());
            assert_eq!(r.stdout_str(), "", "{args:?}");
            assert_eq!(r.stderr_str(), format!("vframe: {want}\n"), "{args:?}");
            refused += 1;
        }
        assert!(refused > 100, "{refused}");
        assert!(!fx.out.exists() && !fx.tmp.join("o").exists(), "a refusal wrote something");
    });
}

/// The environment variables, with the same refusals.
#[test]
fn cli_environment_defaults_and_overrides() {
    case(|cx| {
        let fx = Fx::bare(cx);
        fs::write(fx.tmp.join("v.mp4"), b"").unwrap();
        let refuse = |args: &[&str], env: &[(&str, &str)], want: &str| {
            let mut c = fx.vf(args.iter().map(OsString::from).collect());
            for (k, val) in env {
                c = c.env(*k, *val);
            }
            let r = c.run();
            assert_eq!((r.code, r.stdout_str(), r.stderr_str()), (Some(1), String::new(), format!("vframe: {want}\n")), "{args:?} {env:?}");
        };
        refuse(&["frame", "v.mp4", "1", "-o", "o"], &[("VFRAME_QUALITY", "0")], "quality must be 1-31 (got: 0)");
        refuse(&["frame", "v.mp4", "1", "-o", "o"], &[("VFRAME_QUALITY", "abc")], "quality must be 1-31 (got: abc)");
        refuse(&["frame", "v.mp4", "1", "-o", "o"], &[("VFRAME_SHARPEN", "bad")], "sharpen filter must be a single unsharp filter (got: bad)");
        refuse(&["frames", "v.mp4", "0", "1", "1", "-o", "o"], &[("VFRAME_MAX_FRAMES", "abc")], "max frames must be a positive integer (got: abc)");
        refuse(&["frames", "v.mp4", "0", "1", "1", "-o", "o"], &[("VFRAME_MAX_FRAMES", "0")], "max frames must be a positive integer (got: 0)");
        refuse(&["frame", "v.mp4", "1"], &[("VFRAME_OUTPUT_DIR", "")], "no output dir: pass -o DIR or set VFRAME_OUTPUT_DIR");
        refuse(&["frame", "v.mp4", "1"], &[("VFRAME_OUTPUT_DIR", "http://x")], "output dir looks like a URL: http://x (must be a local path; use ./ for a relative dir with a colon)");
        // a flag outranks the variable; an empty variable is the same as none
        refuse(&["frame", "v.mp4", "1", "-q", "0", "-o", "o"], &[("VFRAME_QUALITY", "5")], "quality must be 1-31 (got: 0)");
        refuse(&["frames", "v.mp4", "0", "5", "1", "-o", "o", "--max-frames", "3"], &[("VFRAME_MAX_FRAMES", "100")], &over("6", "3"));
        refuse(&["frames", "v.mp4", "0", "5", "1", "-o", "o"], &[("VFRAME_MAX_FRAMES", "3")], &over("6", "3"));
        refuse(&["frames", "v.mp4", "0", "5", "1", "-o", "o", "--max-frames", "2"], &[("VFRAME_MAX_FRAMES", "")], &over("6", "2"));
        refuse(&["frames", "v.mp4", "0", "3001", "1", "-o", "o"], &[("VFRAME_MAX_FRAMES", "")], &over("3002", "3000"));
    });
}

// ============================================================================ stub ffmpeg and ffprobe

#[test]
fn stub_frame_calls_ffprobe_then_ffmpeg_with_exactly_these_arguments() {
    case(|cx| {
        let fx = Fx::bare(cx);
        fs::write(fx.tmp.join("v.mp4"), b"").unwrap();
        let st = fx.stubs();
        let r = fx.vfs(&st, vec!["frame".into(), "v.mp4".into(), "1:23".into(), "-o".into(), "out".into()]).run();
        ok(&r);
        assert_eq!(r.stdout_str(), "vframe: pulling frame at 1:23 from v.mp4\nvframe: done \u{2192} ./out/v/83.000/full.jpg\n");
        assert_eq!(r.stderr_str(), "");
        assert_eq!(
            st.text(&fx),
            "ffprobe [-v] [error] [-select_streams] [v:0] [-show_entries] [stream=r_frame_rate] [-of] [csv=p=0] [file:./v.mp4]\n\
             ffprobe [-v] [error] [-select_streams] [v:0] [-show_entries] [stream=avg_frame_rate] [-of] [csv=p=0] [file:./v.mp4]\n\
             ffmpeg [-nostdin] [-hide_banner] [-loglevel] [warning] [-accurate_seek] [-ss] [83.000] [-i] [file:./v.mp4] [-frames:v] [1] [-q:v] [2] [-update] [1] [-y] [file:./out/v/83.000/full.jpg]\n\
             env LC_NUMERIC=C umask=0077\n"
        );
        assert_eq!(bytes(&fx.tmp.join("out/v/83.000/full.jpg")), b"\xff\xd8\xff\xe0stub-image\xff\xd9");
        assert_eq!(fs::read_to_string(fx.tmp.join("out/v/.vframe-source")).unwrap(), format!("{}\n", realpath(&fx.tmp.join("v.mp4"))));
    });
}

#[test]
fn stub_sharpen_quality_and_absolute_paths_reach_ffmpeg() {
    case(|cx| {
        let fx = Fx::bare(cx);
        let st = fx.stubs();
        let abs = fx.vid_a.to_str().unwrap().to_string();
        let r = fx.vfs(&st, vec!["frame".into(), (&abs).into(), "5.5".into(), "-o".into(), (&fx.out).into(), "-s".into(), "--sharpen-filter".into(), "unsharp=3:3:0.5".into(), "-q".into(), "31".into()]).run();
        ok(&r);
        let log = st.text(&fx);
        let want = "ffmpeg [-nostdin] [-hide_banner] [-loglevel] [warning] [-accurate_seek] [-ss] [5.500] [-i] [file:<S>/a/final.mp4] [-frames:v] [1] [-vf] [unsharp=3:3:0.5] [-q:v] [31] [-update] [1] [-y] [file:<S>/out/final/5.500/full.jpg]\n";
        assert!(log.contains(want), "{log}");
        // environment: the quality and sharpen defaults, and an empty variable is "unset"
        let r = fx.vfs(&st, vec!["frame".into(), (&abs).into(), "6".into(), "-o".into(), (&fx.out).into(), "-s".into()]).env("VFRAME_QUALITY", "9").env("VFRAME_SHARPEN", "unsharp=1:1:1").run();
        ok(&r);
        let r = fx.vfs(&st, vec!["frame".into(), (&abs).into(), "7".into(), "-o".into(), (&fx.out).into(), "-s".into(), "-q".into(), "4".into()]).env("VFRAME_QUALITY", "9").env("VFRAME_SHARPEN", "").run();
        ok(&r);
        let log = st.text(&fx);
        assert!(log.contains("[-ss] [6.000] [-i] [file:<S>/a/final.mp4] [-frames:v] [1] [-vf] [unsharp=1:1:1] [-q:v] [9]"), "{log}");
        assert!(log.contains("[-ss] [7.000] [-i] [file:<S>/a/final.mp4] [-frames:v] [1] [-vf] [unsharp=5:5:1.0:5:5:0.5] [-q:v] [4]"), "{log}");
    });
}

#[test]
fn stub_bands_split_the_height_with_integer_arithmetic() {
    case(|cx| {
        let fx = Fx::bare(cx);
        let st = fx.stubs();
        // 1081 * 33 / 100 = 356 (truncated), the remainder goes to the near band: 1081 - 356 - 356 = 369
        fs::write(fx.tmp.join("v.mp4"), b"").unwrap();
        let r = fx
            .vfs(&st, vec!["frame".into(), "v.mp4".into(), "1".into(), "-o".into(), "out".into(), "--bands".into(), "33:33:34".into(), "-s".into(), "far".into(), "-s".into(), "near".into(), "-q".into(), "7".into(), "--sharpen-filter".into(), "unsharp=3:3:0.5".into()])
            .env("STUB_HEIGHT", "1081")
            .run();
        ok(&r);
        assert_eq!(r.stdout_str(), "vframe: pulling frame at 1 from v.mp4\nvframe: done \u{2192} ./out/v/1.000/\n  full.jpg    far.jpg    center.jpg    near.jpg\n");
        let log = st.text(&fx);
        let lines: Vec<&str> = log.lines().filter(|l| l.starts_with("ffmpeg") || l.contains("stream=height")).collect();
        assert_eq!(
            lines,
            [
                "ffmpeg [-nostdin] [-hide_banner] [-loglevel] [warning] [-accurate_seek] [-ss] [1.000] [-i] [file:./v.mp4] [-frames:v] [1] [-q:v] [7] [-update] [1] [-y] [file:./out/v/1.000/full.jpg]",
                "ffprobe [-v] [error] [-select_streams] [v:0] [-show_entries] [stream=height] [-of] [csv=p=0] [file:./out/v/1.000/full.jpg]",
                "ffmpeg [-nostdin] [-hide_banner] [-loglevel] [warning] [-i] [file:./out/v/1.000/full.jpg] [-vf] [crop=iw:356:0:0,unsharp=3:3:0.5] [-q:v] [7] [-update] [1] [-y] [file:./out/v/1.000/far.jpg]",
                "ffmpeg [-nostdin] [-hide_banner] [-loglevel] [warning] [-i] [file:./out/v/1.000/full.jpg] [-vf] [crop=iw:356:0:356] [-q:v] [7] [-update] [1] [-y] [file:./out/v/1.000/center.jpg]",
                "ffmpeg [-nostdin] [-hide_banner] [-loglevel] [warning] [-i] [file:./out/v/1.000/full.jpg] [-vf] [crop=iw:369:0:712,unsharp=3:3:0.5] [-q:v] [7] [-update] [1] [-y] [file:./out/v/1.000/near.jpg]",
            ]
        );
        // the default ratio (a bare -b) on a small frame, a leading-zero ratio, and a thin one
        for (ratio, h, want) in [(None, "48", ["14:0", "19:14", "15:33"]), (Some("020:060:020"), "48", ["9:0", "28:9", "11:37"]), (Some("1:1:98"), "100", ["1:0", "1:1", "98:2"])] {
            let mut a: Vec<OsString> = vec!["frame".into(), "v.mp4".into(), "2".into(), "-o".into(), "out2".into(), "-b".into()];
            if let Some(r) = ratio {
                a.push(r.into());
            }
            let r = fx.vfs(&st, a).env("STUB_HEIGHT", h).run();
            ok(&r);
            let log = st.text(&fx);
            let tail: Vec<String> = log.lines().rev().filter(|l| l.contains("out2/v/2.000") && l.contains("[-vf]")).take(3).map(String::from).collect();
            for (band, w) in ["near", "center", "far"].iter().zip(want.iter().rev()) {
                let (hh, y) = w.split_once(':').unwrap();
                let need = format!("[crop=iw:{hh}:0:{y}]");
                assert!(tail.iter().any(|l| l.contains(&need) && l.contains(&format!("{band}.jpg"))), "{band} {need} in {tail:?}");
            }
        }
    });
}

#[test]
fn stub_frames_step_with_the_loops_own_rounding() {
    case(|cx| {
        let fx = Fx::bare(cx);
        fs::write(fx.tmp.join("v.mp4"), b"").unwrap();
        let st = fx.stubs();
        let times = |args: &[&str]| -> (Vec<String>, String) {
            let mut a: Vec<OsString> = vec!["frames".into(), "v.mp4".into()];
            a.extend(args.iter().map(OsString::from));
            a.extend(["-o".into(), "out".into()]);
            let r = fx.vfs(&st, a).run();
            ok(&r);
            let t = r.stdout_str().lines().filter_map(|l| l.strip_prefix("vframe: frame at ").and_then(|s| s.strip_suffix('s'))).map(String::from).collect();
            (t, r.stdout_str().lines().last().unwrap_or("").to_string())
        };
        // 0.1 accumulates 0.30000000000000004; the loop re-rounds each step to three decimals
        let (t, last) = times(&["0", "0.5", "0.1"]);
        assert_eq!(t, ["0.000", "0.100", "0.200", "0.300", "0.400", "0.500"]);
        assert_eq!(last, "vframe: done \u{2014} 6 frames \u{2192} ./out/v/");
        let (t, last) = times(&["0", "1", "0.3"]);
        assert_eq!(t, ["0.000", "0.300", "0.600", "0.900"]);
        assert_eq!(last, "vframe: done \u{2014} 4 frames \u{2192} ./out/v/");
        // exact binary ties round to even: 0.0625 -> 0.062, then 0.062 + 0.0625 = 0.1245 -> 0.124 or 0.125
        let (t, _) = times(&["0", "0.5", "0.0625"]);
        assert_eq!(t.first().map(String::as_str), Some("0.000"));
        assert_eq!(t.get(1).map(String::as_str), Some("0.062"));
        let (t, _) = times(&["10", "10", "5"]);
        assert_eq!(t, ["10.000"]);
        let (t, _) = times(&["1:00", "1:03.5", "1.25"]);
        assert_eq!(t, ["60.000", "61.250", "62.500"]);
        let (t, _) = times(&["0", "0", "0.001"]);
        assert_eq!(t, ["0.000"]);
        let (t, _) = times(&["1:02:03", "1:02:04", "0.5"]);
        assert_eq!(t, ["3723.000", "3723.500", "3724.000"]);
    });
}

#[test]
fn stub_crop_builds_the_clamping_filter() {
    case(|cx| {
        let fx = Fx::bare(cx);
        fs::write(fx.tmp.join("v.mp4"), b"").unwrap();
        let st = fx.stubs();
        let r = fx.vfs(&st, vec!["crop".into(), "v.mp4".into(), "90".into(), "007".into(), "0005".into(), "--size".into(), "20x30".into(), "-s".into(), "-o".into(), "out".into()]).run();
        ok(&r);
        assert_eq!(
            r.stdout_str(),
            "vframe: pulling crop at 90 from v.mp4\nvframe: crop \u{2192} ./out/v/90.000/crop-7x5-20x30.jpg\n  box: 20x30 centered on (7,5), clamped to the frame edges\n"
        );
        let log = st.text(&fx);
        let want = "ffmpeg [-nostdin] [-hide_banner] [-loglevel] [warning] [-accurate_seek] [-ss] [90.000] [-i] [file:./v.mp4] [-frames:v] [1] [-vf] [crop=20:30:max(0\\,min(iw-ow\\,7-ow/2)):max(0\\,min(ih-oh\\,5-oh/2)),unsharp=5:5:1.0:5:5:0.5] [-q:v] [2] [-update] [1] [-y] [file:./out/v/90.000/crop-7x5-20x30.jpg]";
        assert!(log.lines().any(|l| l == want), "{log}");
        // the default box, no sharpening
        let r = fx.vfs(&st, vec!["crop".into(), "v.mp4".into(), "0:01".into(), "0".into(), "99999".into(), "-o".into(), "out".into()]).run();
        ok(&r);
        assert!(r.stdout_str().contains("crop-0x99999-400x300.jpg\n  box: 400x300 centered on (0,99999), clamped"), "{}", r.stdout_str());
        assert!(st.text(&fx).contains("[crop=400:300:max(0\\,min(iw-ow\\,0-ow/2)):max(0\\,min(ih-oh\\,99999-oh/2))] [-q:v] [2]"));
    });
}

#[test]
fn stub_ffmpeg_failures_remove_what_they_wrote_and_say_so() {
    case(|cx| {
        let fx = Fx::bare(cx);
        fs::write(fx.tmp.join("v.mp4"), b"").unwrap();
        let st = fx.stubs();
        let go = |extra: &[(&str, &str)], args: &[&str]| -> Out {
            let mut c = fx.vfs(&st, args.iter().map(OsString::from).collect());
            for (k, val) in extra {
                c = c.env(*k, *val);
            }
            c.run()
        };
        // ffmpeg exits nonzero after a partial write: the file and its (now empty) directory go
        let r = go(&[("STUB_FFMPEG_EXIT", "1"), ("STUB_FFMPEG_PARTIAL", "1")], &["frame", "v.mp4", "3", "-o", "out"]);
        assert_eq!(r.code, Some(1));
        assert_eq!(r.stdout_str(), "vframe: pulling frame at 3 from v.mp4\n");
        assert_eq!(r.stderr_str(), "ffmpeg: stub failure\nvframe: ffmpeg failed: frame at 3.000s in v.mp4 (past end of video?)\n");
        assert_eq!(tree(&fx.tmp.join("out")), ["v", "v/.vframe-source"]);
        // ffmpeg exits 0 but writes nothing
        let r = go(&[("STUB_FFMPEG_EMPTY", "1")], &["frame", "v.mp4", "3", "-o", "out"]);
        assert_eq!((r.code, r.stderr_str()), (Some(1), "vframe: no output written: frame at 3.000s in v.mp4 (past end of video?)\n".to_string()));
        assert_eq!(tree(&fx.tmp.join("out")), ["v", "v/.vframe-source"]);
        // ffmpeg exits 0 but leaves a file that is not a whole JPEG: same failure, same cleanup
        for (mode, why) in [("short", "too short to be a JPEG: 4 bytes"), ("truncated", "does not end like a JPEG, so it looks cut short"), ("text", "does not start like a JPEG")] {
            let r = go(&[("STUB_FFMPEG_WRITE", mode)], &["frame", "v.mp4", "3", "-o", "out"]);
            assert_eq!(r.code, Some(1), "{mode}");
            assert_eq!(r.stdout_str(), "vframe: pulling frame at 3 from v.mp4\n");
            assert_eq!(r.stderr_str(), format!("vframe: ffmpeg wrote a bad image: ./out/v/3.000/full.jpg ({why})\n"), "{mode}");
            assert_eq!(tree(&fx.tmp.join("out")), ["v", "v/.vframe-source"], "{mode}");
        }
        // a crop and a later frame in a run are held to the same check
        let r = go(&[("STUB_FFMPEG_WRITE", "short"), ("STUB_FFMPEG_WRITE_ON", "1.000/full.jpg")], &["frames", "v.mp4", "0", "2", "1", "-o", "out"]);
        assert_eq!(r.code, Some(1));
        assert_eq!(r.stdout_str(), "vframe: frame at 0.000s\nvframe: frame at 1.000s\n");
        assert!(r.stderr_str().contains("ffmpeg wrote a bad image: ./out/v/1.000/full.jpg"), "{}", r.stderr_str());
        assert_eq!(tree(&fx.tmp.join("out/v/0.000")), ["full.jpg"]);
        fs::remove_dir_all(fx.tmp.join("out/v/0.000")).unwrap();
        let r = go(&[("STUB_FFMPEG_WRITE", "truncated")], &["crop", "v.mp4", "2", "5", "6", "-o", "out"]);
        assert_eq!(r.code, Some(1));
        assert!(r.stderr_str().ends_with("(does not end like a JPEG, so it looks cut short)\n"), "{}", r.stderr_str());
        assert_eq!(tree(&fx.tmp.join("out")), ["v", "v/.vframe-source"]);
        // a stub that writes a bad file only for the bands: the frame before it stays, the bad band goes
        let r = go(&[("STUB_FFMPEG_WRITE", "short"), ("STUB_FFMPEG_WRITE_ON", "center.jpg")], &["frame", "v.mp4", "4", "--bands", "-o", "out"]);
        assert_eq!(r.code, Some(1));
        assert!(r.stderr_str().contains("ffmpeg wrote a bad image: ./out/v/4.000/center.jpg"), "{}", r.stderr_str());
        assert_eq!(tree(&fx.tmp.join("out/v/4.000")), ["far.jpg", "full.jpg"]);
        fs::remove_dir_all(fx.tmp.join("out/v/4.000")).unwrap();
        // a failure with other files in the second's directory keeps the directory
        fs::create_dir_all(fx.tmp.join("out/v/3.000")).unwrap();
        fs::write(fx.tmp.join("out/v/3.000/keep.txt"), b"k").unwrap();
        let r = go(&[("STUB_FFMPEG_EXIT", "9")], &["frame", "v.mp4", "3", "-o", "out"]);
        assert_eq!(r.code, Some(1));
        assert_eq!(tree(&fx.tmp.join("out")), ["v", "v/.vframe-source", "v/3.000", "v/3.000/keep.txt"]);
        // a band that fails names the band, and the frames before it stay
        let r = go(&[("STUB_FFMPEG_FAIL_ON", "center.jpg")], &["frame", "v.mp4", "4", "--bands", "-o", "out"]);
        assert_eq!(r.code, Some(1));
        assert_eq!(r.stdout_str(), "vframe: pulling frame at 4 from v.mp4\n");
        assert!(r.stderr_str().ends_with("vframe: ffmpeg failed: band center.jpg\n"), "{}", r.stderr_str());
        assert_eq!(tree(&fx.tmp.join("out/v/4.000")), ["far.jpg", "full.jpg"]);
        // the frames loop stops at the first failure and writes no summary
        let r = go(&[("STUB_FFMPEG_FAIL_ON", "1.000/full.jpg")], &["frames", "v.mp4", "0", "2", "1", "-o", "out"]);
        assert_eq!(r.code, Some(1));
        assert_eq!(r.stdout_str(), "vframe: frame at 0.000s\nvframe: frame at 1.000s\n");
        // crop names the box
        let r = go(&[("STUB_FFMPEG_EXIT", "1")], &["crop", "v.mp4", "2", "5", "6", "-o", "out"]);
        assert_eq!(r.code, Some(1));
        assert!(r.stderr_str().ends_with("vframe: ffmpeg failed: crop at 2.000s in v.mp4 (past end of video, or box larger than frame?)\n"), "{}", r.stderr_str());
    });
}

#[test]
fn stub_a_failing_height_probe_ends_the_run_with_ffprobes_own_status() {
    case(|cx| {
        let fx = Fx::bare(cx);
        fs::write(fx.tmp.join("v.mp4"), b"").unwrap();
        let st = fx.stubs();
        let go = |extra: &[(&str, &str)]| -> Out {
            let mut c = fx.vfs(&st, ["frame", "v.mp4", "1", "-b", "-o", "out"].iter().map(OsString::from).collect());
            for (k, val) in extra {
                c = c.env(*k, *val);
            }
            c.run()
        };
        let r = go(&[("STUB_HEIGHT_EXIT", "3")]);
        assert_eq!(r.code, Some(3));
        assert_eq!(r.stdout_str(), "vframe: pulling frame at 1 from v.mp4\n");
        assert_eq!(r.stderr_str(), "ffprobe: stub failure\n");
        for bad in ["N/A", "", "48x", "-5", "1.5"] {
            let r = go(&[("STUB_HEIGHT", bad)]);
            assert_eq!((r.code, r.stderr_str()), (Some(1), "vframe: could not read frame height from ./out/v/1.000/full.jpg\n".to_string()), "{bad:?}");
        }
    });
}

#[test]
fn stub_variable_framerate_warns_once_and_a_failed_probe_is_silent() {
    case(|cx| {
        let fx = Fx::bare(cx);
        fs::write(fx.tmp.join("v.mp4"), b"").unwrap();
        let st = fx.stubs();
        let go = |extra: &[(&str, &str)]| -> Out {
            let mut c = fx.vfs(&st, ["frame", "v.mp4", "1", "-o", "out"].iter().map(OsString::from).collect());
            for (k, val) in extra {
                c = c.env(*k, *val);
            }
            c.run()
        };
        let r = go(&[("STUB_R_RATE", "10/1"), ("STUB_AVG_RATE", "315/29")]);
        ok(&r);
        assert_eq!(r.stderr_str(), "vframe: WARNING \u{2014} variable framerate detected (r=10/1 avg=315/29)\nvframe: timestamps may not land on exact frames\n");
        for quiet in [&[][..], &[("STUB_R_RATE", "")], &[("STUB_AVG_RATE", "")], &[("STUB_RATE_EXIT", "1")], &[("STUB_R_RATE", "30000/1001"), ("STUB_AVG_RATE", "30000/1001")]] {
            let r = go(quiet);
            ok(&r);
            assert_eq!(r.stderr_str(), "", "{quiet:?}");
        }
    });
}

#[test]
fn stub_a_missing_ffmpeg_fails_the_pull_and_says_why() {
    case(|cx| {
        let fx = Fx::bare(cx);
        fs::write(fx.tmp.join("v.mp4"), b"").unwrap();
        // a PATH that holds neither ffmpeg nor ffprobe (nor anything else: nothing else is run)
        let bin = cx.scratch.mkdir("tools");
        let r = fx.vf(vec!["frame".into(), "v.mp4".into(), "1".into(), "-o".into(), "out".into()]).env("PATH", &bin).run();
        assert_eq!(r.code, Some(1), "{}", r.stderr_str());
        assert_eq!(r.stdout_str(), "vframe: pulling frame at 1 from v.mp4\n");
        let e = r.stderr_str();
        assert!(e.contains("ffmpeg: command not found"), "{e}");
        assert!(e.ends_with("vframe: ffmpeg failed: frame at 1.000s in v.mp4 (past end of video?)\n"), "{e}");
        assert_eq!(tree(&fx.tmp.join("out")), ["v", "v/.vframe-source"]);
    });
}

#[test]
fn stub_the_record_survives_odd_states() {
    case(|cx| {
        let fx = Fx::bare(cx);
        let st = fx.stubs();
        let go = |args: &[&str]| -> Out { fx.vfs(&st, args.iter().map(OsString::from).collect()).run() };
        let stem = fx.out.join("final");
        // an empty record is waited for and then refused
        fs::create_dir_all(&stem).unwrap();
        fs::write(stem.join(".vframe-source"), b"").unwrap();
        let t = std::time::Instant::now();
        let r = go(&["frame", "a/final.mp4", "1", "-o", "out"]);
        assert_eq!(r.code, Some(1));
        assert!(t.elapsed() >= std::time::Duration::from_millis(1800), "{:?}", t.elapsed());
        assert_eq!(r.stderr_str(), "vframe: source record is empty: ./out/final/.vframe-source (delete it and pull again)\n");
        // a record with the right path but extra trailing newlines still matches
        fs::write(stem.join(".vframe-source"), format!("{}\n\n\n", realpath(&fx.vid_a))).unwrap();
        ok(&go(&["frame", "a/final.mp4", "1", "-o", "out"]));
        // a record that is a directory reads as empty (as a shell's `$(<dir)` does: the read fails and
        // the value is empty)
        fs::remove_file(stem.join(".vframe-source")).unwrap();
        fs::create_dir(stem.join(".vframe-source")).unwrap();
        let r = go(&["frame", "a/final.mp4", "1", "-o", "out"]);
        assert_eq!(r.code, Some(1));
        assert_eq!(r.stderr_str(), "vframe: source record is empty: ./out/final/.vframe-source (delete it and pull again)\n");
        fs::remove_dir(stem.join(".vframe-source")).unwrap();
        // a record that cannot be read: the cause is named first, then the refusal
        let refused_read = |why: &str| {
            let r = fx.vfs(&st, ["frame", "a/final.mp4", "1", "-o", "out"].iter().map(OsString::from).collect()).run();
            assert_eq!(r.code, Some(1));
            assert!(
                r.stderr_str().ends_with(&format!("./out/final/.vframe-source: {why}\nvframe: cannot read the source record: ./out/final/.vframe-source\n")),
                "{}",
                r.stderr_str()
            );
        };
        std::os::unix::fs::symlink("nowhere", stem.join(".vframe-source")).unwrap();
        refused_read("No such file or directory");
        fs::remove_file(stem.join(".vframe-source")).unwrap();
        fs::write(stem.join(".vframe-source"), b"x\n").unwrap();
        fs::set_permissions(stem.join(".vframe-source"), fs::Permissions::from_mode(0)).unwrap();
        // root reads a file whatever its mode
        let root = Command::new("id").arg("-u").output().map_or(false, |o| String::from_utf8_lossy(&o.stdout).trim() == "0");
        if !root {
            refused_read("Permission denied");
        }
        fs::remove_file(stem.join(".vframe-source")).unwrap();
        // an output dir that is a file
        fs::write(fx.tmp.join("blocked"), b"").unwrap();
        let r = go(&["frame", "a/final.mp4", "1", "-o", "blocked"]);
        assert_eq!(r.code, Some(1));
        assert_eq!(
            r.stderr_str(),
            "mkdir: cannot create directory './blocked': Not a directory\nvframe: cannot create output dir: ./blocked/final\n",
        );
    });
}

// ============================================================================ real ffmpeg

#[test]
fn real_bands_have_the_computed_heights_and_sharpening_changes_pixels() {
    if !real_ffmpeg() {
        return;
    }
    case(|cx| {
        let fx = Fx::real(cx);
        ok(&v!(fx, "frame", &fx.vid_a, "1", "-o", &fx.out, "--bands").run());
        let d = fx.out.join("final/1.000");
        assert_eq!((height_of(&d.join("far.jpg")), height_of(&d.join("center.jpg")), height_of(&d.join("near.jpg"))), (14, 18, 14)); // 48 * 30/40/30 % = 14, 19, 15 rows asked for; 4:2:0 chroma rounds an odd height down
        ok(&v!(fx, "frame", &fx.vid_a, "2", "-o", &fx.out, "--bands", "20:60:20", "--sharpen", "far", "--sharpen", "full").run());
        let d2 = fx.out.join("final/2.000");
        assert_eq!((height_of(&d2.join("far.jpg")), height_of(&d2.join("center.jpg")), height_of(&d2.join("near.jpg"))), (8, 28, 10)); // 9, 28, 11 asked for
        // control: the same second pulled plain gives different bytes from the sharpened full frame
        let plain = fx.tmp.join("plain");
        ok(&v!(fx, "frame", &fx.vid_a, "2", "-o", &plain).run());
        assert_ne!(bytes(&d2.join("full.jpg")), bytes(&plain.join("final/2.000/full.jpg")));
    });
}

#[test]
fn real_crop_clamps_to_the_frame_and_an_oversize_box_fails_loudly() {
    if !real_ffmpeg() {
        return;
    }
    case(|cx| {
        let fx = Fx::real(cx);
        for (x, y) in [("0", "0"), ("63", "47"), ("1000", "1000"), ("32", "24")] {
            ok(&v!(fx, "crop", &fx.vid_a, "1", x, y, "--size", "20x20", "-s", "-o", &fx.out).run());
        }
        assert_eq!(visible(&fx.out.join("final/1.000")).len(), 4);
        let r = v!(fx, "crop", &fx.vid_a, "1", "32", "24", "-o", &fx.out).run(); // default 400x300 box > 64x48 frame
        assert_eq!(r.code, Some(1));
        assert!(r.stderr_str().contains("vframe: ffmpeg failed: crop at 1.000s in final.mp4 (past end of video, or box larger than frame?)"), "{}", r.stderr_str());
        assert!(!fx.out.join("final/1.000/crop-32x24-400x300.jpg").exists());
    });
}

#[test]
fn real_frames_with_bands_and_quality() {
    if !real_ffmpeg() {
        return;
    }
    case(|cx| {
        let fx = Fx::real(cx);
        let hi = fx.tmp.join("hi");
        let lo = fx.tmp.join("lo");
        ok(&v!(fx, "frames", &fx.vid_a, "0", "1", "1", "-o", &hi, "-q", "1", "--bands", "50:25:25").run());
        ok(&v!(fx, "frames", &fx.vid_a, "0", "1", "1", "-o", &lo, "-q", "31").env("VFRAME_QUALITY", "2").run());
        assert_eq!(visible(&hi.join("final/1.000")), ["center.jpg", "far.jpg", "full.jpg", "near.jpg"]);
        assert_eq!(visible(&lo.join("final/1.000")), ["full.jpg"]);
        assert!(fs::metadata(hi.join("final/1.000/full.jpg")).unwrap().len() > fs::metadata(lo.join("final/1.000/full.jpg")).unwrap().len());
    });
}

#[test]
fn real_variable_framerate_video_warns_and_still_pulls() {
    if !real_ffmpeg() {
        return;
    }
    case(|cx| {
        let fx = Fx::real(cx);
        let vfr = fx.tmp.join("vfr.mp4");
        let st = Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i", "testsrc=size=64x48:rate=30:duration=2", "-vf", "select=not(mod(n\\,3))+eq(n\\,4)", "-fps_mode", "vfr", "-c:v", "mpeg4", "-q:v", "2", "-y"])
            .arg(&vfr)
            .stdin(Stdio::null())
            .status()
            .unwrap();
        assert!(st.success());
        let r = v!(fx, "frame", &vfr, "0.5", "-o", &fx.out).run();
        ok(&r);
        assert!(r.stderr_str().starts_with("vframe: WARNING \u{2014} variable framerate detected (r="), "{}", r.stderr_str());
        assert!(r.stderr_str().ends_with("vframe: timestamps may not land on exact frames\n"));
        // control: the constant-framerate video does not warn
        let r = v!(fx, "frame", &fx.vid_a, "0.5", "-o", &fx.out).run();
        ok(&r);
        assert_eq!(r.stderr_str(), "");
    });
}

#[test]
fn real_odd_names_relative_paths_and_nested_output_dirs() {
    if !real_ffmpeg() {
        return;
    }
    case(|cx| {
        let fx = Fx::real(cx);
        fs::copy(&fx.vid_a, fx.tmp.join("my clip.v2.mp4")).unwrap();
        fs::copy(&fx.vid_a, fx.tmp.join("-dash.mp4")).unwrap();
        fs::copy(&fx.vid_a, fx.tmp.join("noext")).unwrap();
        fs::copy(&fx.vid_a, fx.tmp.join("c:d.mp4")).unwrap();
        for (video, o) in [("my clip.v2.mp4", "deep/er/out/"), ("./-dash.mp4", "o2//"), ("noext", "o3"), ("c:d.mp4", "o4")] {
            let r = v!(fx, "frame", video, "0:01", "-o", o).run();
            ok(&r);
        }
        assert_eq!(visible(&fx.tmp.join("deep/er/out")), ["my clip.v2"]);
        assert_eq!(visible(&fx.tmp.join("o2")), ["-dash"]);
        assert_eq!(visible(&fx.tmp.join("o3")), ["noext"]);
        assert_eq!(visible(&fx.tmp.join("o4")), ["c:d"]);
    });
}

// ============================================================================ locale

/// With a UTF-8 locale installed, a bad name is quoted the way bash's `printf %q` quotes it
/// there (printable multibyte characters stay as they are, C1 controls count as control characters).
#[test]
fn utf8_locale_names_are_quoted_for_a_utf8_locale() {
    let have = Command::new("locale").arg("-a").output().map_or(false, |o| String::from_utf8_lossy(&o.stdout).lines().any(|l| matches!(l.trim(), "en_US.utf8" | "en_US.UTF-8")));
    if !have {
        eprintln!("skipped: no en_US.utf8 locale on this machine");
        return;
    }
    case(|cx| {
        let fx = Fx::bare(cx);
        for (name, shown) in [
            (".\u{e9}.mp4", "./.\u{e9}.mp4"),
            (".\u{65e5}\u{672c} x.mp4", "./.\u{65e5}\u{672c}\\ x.mp4"),
            (".a\u{85}b.mp4", "$'./.a\\302\\205b.mp4'"),
            (".a\u{2028}b.mp4", "$'./.a\\342\\200\\250b.mp4'"),
            ("x\u{85}y.mp4", "$'./x\\302\\205y.mp4'"),
            ("x\u{2029}y.mp4", "$'./x\\342\\200\\251y.mp4'"),
        ] {
            fs::write(fx.tmp.join(name), b"").unwrap();
            let r = v!(fx, "frame", name, "1", "-o", "o").env("LC_ALL", "en_US.utf8").run();
            assert_eq!((r.code, r.stdout_str()), (Some(1), String::new()), "{name:?}");
            assert_eq!(r.stderr_str(), format!("vframe: unsafe video name: {shown} (rename the file)\n"), "{name:?}");
        }
        // the same C1 character is not a control character in a C locale
        let r = v!(fx, "frame", "x\u{85}y.mp4", "1").env("LC_ALL", "C").run();
        assert_eq!(r.stderr_str(), "vframe: no output dir: pass -o DIR or set VFRAME_OUTPUT_DIR\n");
    });
}
