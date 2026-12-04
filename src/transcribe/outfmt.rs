//! What a transcript looks like on disk, and how it gets there: plain text and SRT, each written
//! to a temporary name in its final directory and renamed only when complete.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// One recognized stretch of speech, in milliseconds from the start of the video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// Collapse every run of whitespace (newlines included) to one space and trim the ends.
pub fn clean(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// True for text that is no speech: nothing, or only a sound annotation the model writes for
/// silence and noise, such as `[BLANK_AUDIO]`, `[MUSIC]`, `(upbeat music)`, `*applause*` or a run of
/// note symbols.
pub fn is_non_speech(cleaned: &str) -> bool {
    let t = cleaned.trim();
    if t.is_empty() {
        return true;
    }
    let (first, last) = (t.chars().next().unwrap_or(' '), t.chars().last().unwrap_or(' '));
    let wrapped = t.chars().count() >= 2 && matches!((first, last), ('[', ']') | ('(', ')') | ('*', '*'));
    let only_symbols = t.chars().all(|c| matches!(c, '\u{266a}' | '\u{266b}' | '\u{266c}' | '#' | '-' | '.' | '_' | ' ' | '*'));
    wrapped || only_symbols
}

/// `HH:MM:SS,mmm`, the SRT time format.
pub fn srt_time(ms: u64) -> String {
    let (h, rem) = (ms / 3_600_000, ms % 3_600_000);
    let (m, rem) = (rem / 60_000, rem % 60_000);
    format!("{h:02}:{m:02}:{:02},{:03}", rem / 1000, rem % 1000)
}

/// One line per segment, no times.
pub fn to_text(segs: &[Segment]) -> String {
    let mut s = String::new();
    for g in segs {
        s.push_str(&g.text);
        s.push('\n');
    }
    s
}

/// SubRip: a counter, the time range, the text, a blank line, for every segment.
pub fn to_srt(segs: &[Segment]) -> String {
    let mut s = String::new();
    for (i, g) in segs.iter().enumerate() {
        s.push_str(&format!("{}\n{} --> {}\n{}\n\n", i + 1, srt_time(g.start_ms), srt_time(g.end_ms.max(g.start_ms)), g.text));
    }
    s
}

struct Staged {
    temp: PathBuf,
    target: PathBuf,
}

/// Write every `(path, bytes)` pair so that either all of them exist afterwards, complete, or none
/// of them changed. Each file is written whole to a hidden temporary name in the same directory
/// (mode 0600, flushed to disk) and renamed over its final name only when every temporary is
/// complete. A file that was already there is set aside under a hidden name first; if a rename
/// fails, the files already renamed are put back as they were (the earlier file restored, or the
/// new one removed if there was none), and on success the set-aside files are removed.
pub fn write_all_or_nothing(files: &[(PathBuf, Vec<u8>)]) -> Result<(), String> {
    let pid = std::process::id();
    let mut staged: Vec<Staged> = Vec::new();
    let cleanup = |staged: &[Staged]| {
        for s in staged {
            let _ = fs::remove_file(&s.temp);
        }
    };
    for (target, bytes) in files {
        let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let temp = target.with_file_name(format!(".{name}.{pid}.part"));
        let written = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temp).and_then(|mut f| {
            f.write_all(bytes)?;
            f.sync_all()
        });
        match written {
            Ok(()) => staged.push(Staged { temp, target: target.clone() }),
            Err(e) => {
                let _ = fs::remove_file(&temp);
                cleanup(&staged);
                return Err(format!("cannot write {}: {e}", temp.display()));
            }
        }
    }
    // (target, where the file that was there before is now), for each file renamed into place
    let mut done: Vec<(&Path, Option<PathBuf>)> = Vec::new();
    let put_back = |done: &[(&Path, Option<PathBuf>)]| {
        for (target, old) in done.iter().rev() {
            match old {
                Some(old) => {
                    let _ = fs::rename(old, target);
                }
                None => {
                    let _ = fs::remove_file(target);
                }
            }
        }
    };
    for (i, s) in staged.iter().enumerate() {
        // an existing file (not a directory: that rename is left to fail) is moved aside, not lost
        let aside = match fs::symlink_metadata(&s.target) {
            Ok(m) if !m.is_dir() => {
                let name = s.target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let old = s.target.with_file_name(format!(".{name}.{pid}.old"));
                match fs::rename(&s.target, &old) {
                    Ok(()) => Some(old),
                    Err(e) => {
                        put_back(&done);
                        cleanup(&staged[i..]);
                        return Err(format!("cannot replace the transcript {}: {e}", s.target.display()));
                    }
                }
            }
            _ => None,
        };
        if let Err(e) = fs::rename(&s.temp, &s.target) {
            if let Some(old) = &aside {
                let _ = fs::rename(old, &s.target);
            }
            put_back(&done);
            cleanup(&staged[i..]);
            return Err(format!("cannot move the transcript into place as {}: {e}", s.target.display()));
        }
        done.push((&s.target, aside));
    }
    for (_, old) in &done {
        if let Some(old) = old {
            let _ = fs::remove_file(old);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vframe-outfmt-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn names(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    #[test]
    fn srt_times() {
        assert_eq!(srt_time(0), "00:00:00,000");
        assert_eq!(srt_time(61_005), "00:01:01,005");
        assert_eq!(srt_time(3_723_450), "01:02:03,450");
        assert_eq!(srt_time(100 * 3_600_000 + 999), "100:00:00,999");
    }

    #[test]
    fn the_two_formats() {
        let segs = vec![Segment { start_ms: 1_000, end_ms: 2_500, text: "Hello there.".into() }, Segment { start_ms: 3_000, end_ms: 3_000, text: "Bye.".into() }];
        assert_eq!(to_text(&segs), "Hello there.\nBye.\n");
        assert_eq!(to_srt(&segs), "1\n00:00:01,000 --> 00:00:02,500\nHello there.\n\n2\n00:00:03,000 --> 00:00:03,000\nBye.\n\n");
    }

    #[test]
    fn cleaning_and_non_speech() {
        assert_eq!(clean("  hello \n  world\t!  "), "hello world !");
        for quiet in ["", "   ", "[BLANK_AUDIO]", "[ Silence ]", "[MUSIC]", "(upbeat music)", "*applause*", "\u{266a}", "\u{266a} \u{266a}", "..."] {
            assert!(is_non_speech(&clean(quiet)), "{quiet:?}");
        }
        for speech in ["Hello.", "I said [pause] and left", "(Yes.) No.", "*Really* now", "a", "42"] {
            assert!(!is_non_speech(&clean(speech)), "{speech:?}");
        }
    }

    #[test]
    fn a_complete_write_leaves_only_the_files() {
        let d = scratch("ok");
        write_all_or_nothing(&[(d.join("t.txt"), b"one\n".to_vec()), (d.join("t.srt"), b"two\n".to_vec())]).unwrap();
        assert_eq!(names(&d), vec!["t.srt", "t.txt"]);
        assert_eq!(fs::read(d.join("t.txt")).unwrap(), b"one\n");
        let mode = std::os::unix::fs::PermissionsExt::mode(&fs::metadata(d.join("t.txt")).unwrap().permissions()) & 0o777;
        assert_eq!(mode & 0o077, 0, "mode {mode:o} is open to others");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_failure_part_way_leaves_nothing_behind() {
        // the second target is a directory with something in it, so its rename must fail
        let d = scratch("fail");
        fs::create_dir_all(d.join("t.srt")).unwrap();
        fs::write(d.join("t.srt").join("keep"), b"x").unwrap();
        let err = write_all_or_nothing(&[(d.join("t.txt"), b"one\n".to_vec()), (d.join("t.srt"), b"two\n".to_vec())]).unwrap_err();
        assert!(err.contains("t.srt"), "{err}");
        assert_eq!(names(&d), vec!["t.srt"], "the first file or a temporary file was left behind");
        assert!(d.join("t.srt").join("keep").exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_failure_part_way_keeps_the_transcripts_it_would_have_replaced() {
        let d = scratch("keep");
        fs::write(d.join("t.txt"), b"the earlier transcript\n").unwrap();
        fs::create_dir_all(d.join("t.srt")).unwrap();
        fs::write(d.join("t.srt").join("keep"), b"x").unwrap();
        write_all_or_nothing(&[(d.join("t.txt"), b"new\n".to_vec()), (d.join("t.srt"), b"two\n".to_vec())]).unwrap_err();
        assert_eq!(fs::read(d.join("t.txt")).unwrap(), b"the earlier transcript\n", "the earlier transcript was lost");
        assert_eq!(names(&d), vec!["t.srt", "t.txt"], "a temporary or set-aside file was left behind");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_complete_write_replaces_earlier_transcripts_and_leaves_nothing_else() {
        let d = scratch("replace");
        fs::write(d.join("t.txt"), b"old\n").unwrap();
        fs::write(d.join("t.srt"), b"old\n").unwrap();
        write_all_or_nothing(&[(d.join("t.txt"), b"one\n".to_vec()), (d.join("t.srt"), b"two\n".to_vec())]).unwrap();
        assert_eq!(fs::read(d.join("t.txt")).unwrap(), b"one\n");
        assert_eq!(fs::read(d.join("t.srt")).unwrap(), b"two\n");
        assert_eq!(names(&d), vec!["t.srt", "t.txt"]);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_unwritable_directory_is_an_error_and_leaves_nothing() {
        let d = scratch("nodir");
        let err = write_all_or_nothing(&[(d.join("a.txt"), b"1".to_vec()), (d.join("missing").join("b.txt"), b"2".to_vec())]).unwrap_err();
        assert!(err.contains("cannot write"), "{err}");
        assert!(names(&d).is_empty(), "{:?}", names(&d));
        fs::remove_dir_all(&d).unwrap();
    }
}
