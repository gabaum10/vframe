//! What the black-box tests share: a scratch directory per case and a runner for the built `vframe`
//! binary. A case never calls the code it tests; it runs the executable with an environment and files
//! it built, then looks at the exit status, stdout, stderr and the files left behind.
#![allow(dead_code)]

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// A fresh directory under cargo's per-run temp dir, removed on drop (set `VFRAME_KEEP_SCRATCH=1` to
/// keep it for inspection).
pub struct Scratch {
    root: PathBuf,
}

impl Scratch {
    pub fn new(label: &str) -> Scratch {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let dir = base.join(format!("{label}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        // canonical, so a path the tool reports (after resolving links) compares equal
        Scratch { root: std::fs::canonicalize(&dir).expect("canonicalize scratch dir") }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    pub fn exists(&self, rel: &str) -> bool {
        self.path(rel).exists()
    }

    pub fn mkdir(&self, rel: &str) -> PathBuf {
        let p = self.path(rel);
        std::fs::create_dir_all(&p).expect("mkdir");
        p
    }

    /// Write `bytes` to `<root>/<rel>`, creating parents; returns the path.
    pub fn write(&self, rel: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let p = self.path(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).expect("mkdir parent");
        }
        std::fs::write(&p, bytes).expect("write");
        p
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if std::env::var_os("VFRAME_KEEP_SCRATCH").is_none() {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

/// The context of one case.
pub struct Cx {
    pub scratch: Scratch,
}

/// Run `f` with a fresh context.
pub fn case<F: Fn(&Cx)>(f: F) {
    f(&Cx { scratch: Scratch::new("case") });
}

impl Cx {
    /// A command for the built binary. Its environment is cleared and rebuilt: only `PATH` as the test
    /// process has it and a `HOME` inside the scratch.
    pub fn cmd(&self) -> Cmd<'_> {
        let home = self.scratch.mkdir("home");
        Cmd {
            _cx: self,
            args: Vec::new(),
            env: vec![("PATH".into(), std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into())), ("HOME".into(), home.into())],
            cwd: None,
            timeout: Duration::from_secs(60),
        }
    }
}

pub struct Cmd<'a> {
    _cx: &'a Cx,
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    cwd: Option<PathBuf>,
    timeout: Duration,
}

/// What a finished command did.
#[derive(Clone, Debug)]
pub struct Out {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Out {
    pub fn stdout_str(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
    pub fn stderr_str(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

impl<'a> Cmd<'a> {
    pub fn args<I, S>(mut self, it: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        self.args.extend(it.into_iter().map(Into::into));
        self
    }

    pub fn env(mut self, k: impl Into<OsString>, v: impl Into<OsString>) -> Self {
        let k = k.into();
        self.env.retain(|(n, _)| *n != k);
        self.env.push((k, v.into()));
        self
    }

    pub fn timeout(mut self, d: Duration) -> Self {
        self.timeout = d;
        self
    }

    pub fn cwd(mut self, p: impl Into<PathBuf>) -> Self {
        self.cwd = Some(p.into());
        self
    }

    /// Run to completion. A run that outlasts the timeout is killed and fails the case.
    pub fn run(self) -> Out {
        let mut c = Command::new(env!("CARGO_BIN_EXE_vframe"));
        c.args(&self.args).env_clear();
        for (k, v) in &self.env {
            c.env(k, v);
        }
        if let Some(d) = &self.cwd {
            c.current_dir(d);
        }
        c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().unwrap_or_else(|e| panic!("cannot start vframe: {e}"));
        let started = Instant::now();
        let out = Reader::start(child.stdout.take().expect("piped"));
        let err = Reader::start(child.stderr.take().expect("piped"));
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) => {
                    if started.elapsed() >= self.timeout {
                        kill(&mut child);
                        panic!("vframe timed out after {:?}", self.timeout);
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(e) => panic!("waiting for vframe: {e}"),
            }
        };
        Out { code: status.code(), stdout: out.finish("stdout"), stderr: err.finish("stderr") }
    }
}

fn kill(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Reads one of a child's pipes on a thread, keeping what it has read so far where the case can see it.
struct Reader {
    buf: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    handle: std::thread::JoinHandle<()>,
}

impl Reader {
    fn start<R: Read + Send + 'static>(mut pipe: R) -> Reader {
        let buf = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let shared = buf.clone();
        let handle = std::thread::spawn(move || {
            let mut chunk = [0u8; 8192];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => shared.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(&chunk[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        });
        Reader { buf, handle }
    }

    /// The bytes read, once the pipe has closed. A descendant that outlives the tool and holds the pipe
    /// open would make the output unknowable: after three seconds the case fails and shows what was read.
    fn finish(self, stream: &str) -> Vec<u8> {
        let until = Instant::now() + Duration::from_secs(3);
        while !self.handle.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
        let got = self.buf.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if !self.handle.is_finished() {
            panic!("vframe exited but a descendant still holds its {stream} pipe after 3s. Read so far: {:?}", String::from_utf8_lossy(&got));
        }
        let _ = self.handle.join();
        got
    }
}
