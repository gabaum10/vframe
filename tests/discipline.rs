//! Exit discipline of the executable: a refusal is exit 1 and writes nothing to stdout, and a stdout
//! that cannot be written to is an exit status, not a panic.

mod common;

use common::Scratch;
use std::process::{Command, Stdio};

fn vframe() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_vframe"));
    c.env_clear().stdin(Stdio::null());
    c
}

#[test]
fn refusals_exit_1_and_write_no_stray_stdout() {
    let s = Scratch::new("discipline");
    let video = s.write("v.mp4", b"");
    let v = video.to_str().unwrap().to_string();
    let out = s.path("out");
    let out = out.to_str().unwrap().to_string();
    for bad in [
        vec!["--nope"],
        vec!["frame"],
        vec!["frame", "--nope"],
        vec!["frame", &v, "1", "-q", "0", "-o", &out],
        vec!["frame", &v, "1", "-o"],
        vec!["frames", &v, "0", "1", "--every", "2"],
        vec!["crop", &v, "1", "x", "2", "-o", &out],
        vec!["frame", "/nonexistent-video.mp4", "1", "-o", &out],
    ] {
        let o = vframe().args(&bad).output().unwrap();
        let stderr = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(1), "{bad:?}: {stderr}");
        assert!(o.stdout.is_empty(), "{bad:?} wrote {:?}", String::from_utf8_lossy(&o.stdout));
        assert!(stderr.starts_with("vframe: "), "{bad:?}: {stderr}");
    }
    assert!(!s.exists("out"), "a refusal wrote the output directory");
    // positive control: the same invocation shape on a path that must succeed
    for h in [&["help"][..], &[]] {
        let o = vframe().args(h).output().unwrap();
        assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
        assert!(o.stdout.starts_with("vframe \u{2014} video frame extraction tool\n".as_bytes()), "{:?}", String::from_utf8_lossy(&o.stdout));
    }
}

#[test]
fn a_stdout_that_cannot_be_written_is_an_exit_not_a_panic() {
    // a pipe whose reader is gone: EPIPE, which a shell sees as a process killed by SIGPIPE (141)
    let (r, w) = std::io::pipe().unwrap();
    drop(r);
    let o = vframe().arg("help").stdout(w).stderr(Stdio::piped()).output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(141), "{err}");
    assert!(!err.contains("panicked") && !err.contains("INTERNAL ERROR"), "{err}");
    // a full device: ENOSPC is a refusal with a reason
    #[cfg(target_os = "linux")]
    {
        let full = std::fs::OpenOptions::new().write(true).open("/dev/full").unwrap();
        let o = vframe().arg("help").stdout(full).stderr(Stdio::piped()).output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(1), "{err}");
        assert!(err.contains("write error: No space left on device"), "{err}");
        assert!(!err.contains("panicked"), "{err}");
    }
    // a stdout closed before the process starts (`>&-`): the runtime reopens it on /dev/null, so
    // nothing is written, nothing panics and the run carries on
    let o = Command::new("sh").args(["-c", "exec \"$0\" help >&-", env!("CARGO_BIN_EXE_vframe")]).env_clear().stdin(Stdio::null()).stderr(Stdio::piped()).output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(0), "{err}");
    assert!(!err.contains("panicked") && !err.contains("INTERNAL ERROR"), "{err}");
    // positive control: the same command with a readable stdout
    let o = vframe().arg("help").output().unwrap();
    assert_eq!(o.status.code(), Some(0));
    assert!(!o.stdout.is_empty());
}
