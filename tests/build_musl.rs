//! `scripts/build-musl.sh` gives what it writes under `/out` to whoever owns `/out`.
//!
//! The script runs here with every tool that needs a container or a privilege replaced by a stub:
//! `apk`, `rustup-init`, `rustc`, `g++` and `cargo` do nothing but leave the files the real build
//! leaves, and `id`, `stat` and `chown` report the ids a case asks for and record what was asked.

mod common;

use common::Scratch;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const STUBS: &[(&str, &str)] = &[
    ("apk", "exit ${APK_EXIT:-0}"),
    ("rustup-init", "exit 0"),
    ("rustc", "echo rustc stub"),
    ("g++", "echo g++ stub"),
    (
        "cargo",
        r#"d="$CARGO_TARGET_DIR/x86_64-unknown-linux-musl/release"; mkdir -p "$d"
[ "${CARGO_EXIT:-0}" = 0 ] || exit "$CARGO_EXIT"
echo binary >"$d/vframe""#,
    ),
    ("id", "echo \"$SELF_UID\""),
    ("stat", "case \"$2\" in %u) echo \"$OWNER_UID\" ;; %u:%g) echo \"$OWNER_UID:$OWNER_GID\" ;; *) exit 1 ;; esac"),
    ("chown", "echo \"$*\" >>\"$CHOWN_LOG\"; exit ${CHOWN_EXIT:-0}"),
];

struct Ran {
    status: i32,
    stderr: String,
    chowned: Vec<String>,
    out: PathBuf,
}

fn run(mode: &str, owner: (u32, u32), env: &[(&str, &str)]) -> Ran {
    let s = Scratch::new("build-musl");
    let bin = s.mkdir("bin");
    for (name, body) in STUBS {
        let p = s.write(&format!("bin/{name}"), format!("#!/bin/sh\n{body}\n"));
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let (src, out, home) = (s.mkdir("src"), s.mkdir("out"), s.mkdir("home"));
    let log = s.path("chown.log");
    let path = std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let mut c = Command::new("sh");
    c.arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/build-musl.sh"))
        .arg(mode)
        .env_clear()
        .env("PATH", path)
        .env("HOME", &home)
        .env("SRC", &src)
        .env("OUT", &out)
        .env("RUST_TOOLCHAIN", "stub")
        .env("SELF_UID", "0")
        .env("OWNER_UID", owner.0.to_string())
        .env("OWNER_GID", owner.1.to_string())
        .env("CHOWN_LOG", &log)
        .stdin(Stdio::null());
    for (k, v) in env {
        c.env(k, v);
    }
    let o = c.output().expect("run build-musl.sh");
    Ran {
        status: o.status.code().expect("an exit status"),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        chowned: std::fs::read_to_string(&log).unwrap_or_default().lines().map(str::to_string).collect(),
        out,
    }
}

fn handed_back(r: &Ran, names: &[&str]) -> Vec<String> {
    names.iter().map(|n| format!("-R -h 1000:100 {}", r.out.join(n).display())).collect()
}

#[test]
fn a_build_hands_its_output_to_the_owner_of_out() {
    let r = run("build", (1000, 100), &[]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(r.chowned, handed_back(&r, &["target", "vframe"]));
}

#[test]
fn a_failed_build_still_hands_back_and_keeps_its_status() {
    let r = run("build", (1000, 100), &[("CARGO_EXIT", "101")]);
    assert_eq!(r.status, 101, "{}", r.stderr);
    assert_eq!(r.chowned, handed_back(&r, &["target"]));
}

#[test]
fn a_test_run_hands_back_too_passing_or_failing() {
    for status in [0, 101] {
        let r = run("test", (1000, 100), &[("CARGO_EXIT", &status.to_string())]);
        assert_eq!(r.status, status, "{}", r.stderr);
        assert_eq!(r.chowned, handed_back(&r, &["target"]));
    }
}

#[test]
fn nothing_is_changed_when_out_already_belongs_to_the_builder() {
    let r = run("build", (0, 0), &[]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(r.chowned, Vec::<String>::new());
}

#[test]
fn a_hand_back_that_fails_warns_and_leaves_the_status_alone() {
    for status in [0, 101] {
        let r = run("build", (1000, 100), &[("CARGO_EXIT", &status.to_string()), ("CHOWN_EXIT", "1")]);
        assert_eq!(r.status, status, "{}", r.stderr);
        assert!(r.stderr.contains("warning: could not give"), "{}", r.stderr);
    }
}

#[test]
fn a_failure_before_anything_is_written_changes_nothing() {
    let r = run("build", (1000, 100), &[("APK_EXIT", "7")]);
    assert_eq!(r.status, 7, "{}", r.stderr);
    assert_eq!(r.chowned, Vec::<String>::new());
}
