//! Finding the speech model, and installing the approved one.
//!
//! Lookup order for a transcription: `--model PATH`, then `VFRAME_WHISPER_MODEL`, then the approved
//! model in the per-user data directory. Whichever is chosen first is the only one tried: a named
//! file that is missing is an error, never a quiet fall-through to the next place.
//!
//! Installing is explicit only (`vframe model install`). The download is `curl` run as a
//! subprocess, the only network code in vframe, and it fetches only the approved model from
//! [`approved::MODEL_URL`]. The bytes are checked against [`approved::MODEL_SHA256`] in this
//! process, in a temporary file beside the destination, and renamed into place only on a match.

use std::ffi::{c_char, CString, OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, AtomicPtr, Ordering};

use super::approved;
use super::sha256;

/// Where the model named for a transcription came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Flag,
    Env,
    Installed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chosen {
    pub path: PathBuf,
    pub source: Source,
}

/// Look up an environment variable the way the rest of vframe does: an empty value is unset.
pub type EnvFn<'a> = &'a dyn Fn(&str) -> Option<OsString>;

fn non_empty(env: EnvFn, name: &str) -> Option<OsString> {
    env(name).filter(|v| !v.is_empty())
}

/// The per-user directory the approved model is installed into: `<data>/vframe/models`, where
/// `<data>` is `$XDG_DATA_HOME` or `~/.local/share` on Linux and `~/Library/Application Support`
/// on macOS.
pub fn model_dir(env: EnvFn, macos: bool) -> Result<PathBuf, String> {
    let home = || -> Result<PathBuf, String> {
        match non_empty(env, "HOME") {
            Some(h) if Path::new(&h).is_absolute() => Ok(PathBuf::from(h)),
            _ => Err("cannot find the per-user data directory: HOME is not set to an absolute path (pass --model PATH instead)".to_string()),
        }
    };
    let base = if macos {
        home()?.join("Library").join("Application Support")
    } else {
        match non_empty(env, "XDG_DATA_HOME") {
            Some(x) if Path::new(&x).is_absolute() => PathBuf::from(x),
            _ => home()?.join(".local").join("share"),
        }
    };
    Ok(base.join("vframe").join("models"))
}

/// The path the approved model is (or would be) installed at.
pub fn installed_path(env: EnvFn, macos: bool) -> Result<PathBuf, String> {
    Ok(model_dir(env, macos)?.join(approved::MODEL_FILE))
}

/// Which model a transcription uses, by the lookup order. Existence is checked separately by
/// [`require_file`]; this only decides which path counts.
pub fn choose(flag: Option<&OsStr>, env: EnvFn, macos: bool) -> Result<Chosen, String> {
    if let Some(f) = flag.filter(|f| !f.is_empty()) {
        return Ok(Chosen { path: PathBuf::from(f), source: Source::Flag });
    }
    if let Some(v) = non_empty(env, "VFRAME_WHISPER_MODEL") {
        return Ok(Chosen { path: PathBuf::from(v), source: Source::Env });
    }
    Ok(Chosen { path: installed_path(env, macos)?, source: Source::Installed })
}

/// The refusal text for a missing model file, naming the path that was tried and what to do.
pub fn missing_message(c: &Chosen) -> String {
    let shown = c.path.display();
    match c.source {
        Source::Flag => format!("speech model not found: {shown} (from --model)"),
        Source::Env => format!("speech model not found: {shown} (from VFRAME_WHISPER_MODEL)"),
        Source::Installed => format!(
            "no speech model is installed: {shown} does not exist\n  Install the approved model (it is downloaded once, with curl):   vframe model install\n  or, if you downloaded the file yourself:                       vframe model install --from FILE\n  or point --model PATH, or VFRAME_WHISPER_MODEL, at a whisper.cpp ggml model file.\n  Nothing is downloaded unless you run the install command."
        ),
    }
}

/// `Ok` if the chosen path is a readable regular file.
pub fn require_file(c: &Chosen) -> Result<(), String> {
    match fs::metadata(&c.path) {
        Ok(m) if m.is_file() => Ok(()),
        Ok(_) => Err(format!("speech model is not a regular file: {}", c.path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(missing_message(c)),
        Err(e) => Err(format!("cannot read the speech model {}: {e}", c.path.display())),
    }
}

/// What is at the approved install path.
#[derive(Debug, PartialEq, Eq)]
pub enum State {
    NotInstalled,
    /// The right size and the right hash.
    Verified,
    /// Present but not the approved file; `why` says how it differs.
    Different { why: String },
}

/// SHA-256 of the file at `path`, and its length.
fn hash_file(path: &Path) -> std::io::Result<(String, u64)> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    Ok((sha256::hex_of_reader(&mut f)?, len))
}

pub fn check_installed(path: &Path) -> Result<State, String> {
    match fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(State::NotInstalled),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        Ok(m) if !m.is_file() => return Ok(State::Different { why: "it is not a regular file".to_string() }),
        Ok(_) => {}
    }
    let (hash, len) = hash_file(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if hash == approved::MODEL_SHA256 {
        Ok(State::Verified)
    } else {
        Ok(State::Different { why: format!("its sha256 is {hash} ({len} bytes), not the approved {}", approved::MODEL_SHA256) })
    }
}

extern "C" {
    fn signal(sig: i32, handler: usize) -> usize;
    fn unlink(path: *const c_char) -> i32;
    fn kill(pid: i32, sig: i32) -> i32;
    fn _exit(status: i32) -> !;
}

const SIGHUP: i32 = 1;
const SIGINT: i32 = 2;
const SIGTERM: i32 = 15;
const SIG_DFL: usize = 0;

/// The temporary file a signal handler removes: null when there is none.
static PENDING: AtomicPtr<c_char> = AtomicPtr::new(std::ptr::null_mut());

/// The running `curl` child while a download is in progress: 0 when there is none. Never negative
/// or the process group's 0 for `kill`: the handler signals it only when it is positive.
static CHILD: AtomicI32 = AtomicI32::new(0);

/// Ctrl-C, a hangup or a terminate while the model is being fetched: stop `curl`, remove the
/// half-written file and exit as a shell reports a process killed by that signal. A signal sent to
/// this process alone does not reach `curl`, which would otherwise keep downloading (and could
/// create the file again after it was removed), so `curl` is stopped first. Destructors do not run
/// on a signal, so without this the file stays behind. Only async-signal-safe calls (`kill`,
/// `unlink`, `_exit`).
extern "C" fn on_signal(sig: i32) {
    let child = CHILD.load(Ordering::SeqCst);
    let p = PENDING.load(Ordering::SeqCst);
    // SAFETY: `p` is null or points at the NUL-terminated path held by the live `Temp`, which clears
    // it before freeing the path; kill(2), unlink(2) and _exit(2) are async-signal-safe.
    unsafe {
        if child > 0 {
            kill(child, SIGTERM);
        }
        if !p.is_null() {
            unlink(p);
        }
        _exit(128 + sig)
    }
}

/// A file under construction beside its destination; removed on drop unless [`Temp::disarm`] ran,
/// and removed by [`on_signal`] if the process is interrupted while it exists. The name carries the
/// process id, so two installs at once do not share a file.
struct Temp {
    path: PathBuf,
    armed: bool,
    /// The path as a C string, for the signal handler; `PENDING` points into it.
    c_path: Option<CString>,
}

impl Temp {
    fn new(dir: &Path) -> Temp {
        let path = dir.join(format!(".{}.{}.part", approved::MODEL_FILE, std::process::id()));
        let c_path = CString::new(path.as_os_str().as_bytes()).ok();
        if let Some(c) = &c_path {
            PENDING.store(c.as_ptr().cast_mut(), Ordering::SeqCst);
            // SAFETY: signal(2) with a handler that only calls async-signal-safe functions.
            unsafe {
                for sig in [SIGINT, SIGTERM, SIGHUP] {
                    signal(sig, on_signal as extern "C" fn(i32) as usize);
                }
            }
        }
        Temp { path, armed: true, c_path }
    }
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        if self.c_path.is_some() {
            PENDING.store(std::ptr::null_mut(), Ordering::SeqCst);
            // SAFETY: restoring the default action.
            unsafe {
                for sig in [SIGINT, SIGTERM, SIGHUP] {
                    signal(sig, SIG_DFL);
                }
            }
        }
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Where a model install gets its bytes.
pub enum Install<'a> {
    /// `vframe model install`: run `curl` on the approved URL.
    Download,
    /// `vframe model install --from FILE`: a file the person fetched themselves.
    From(&'a Path),
}

#[derive(Debug)]
pub enum Outcome {
    AlreadyInstalled(PathBuf),
    Installed(PathBuf),
}

/// Install the approved model into `dir`. The temporary file, and the final file, are in `dir`.
/// On any failure no temporary file is left behind and nothing replaces an existing model.
pub fn install(dir: &Path, how: Install, progress_bar: bool) -> Result<Outcome, String> {
    let dest = dir.join(approved::MODEL_FILE);
    fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    if let State::Verified = check_installed(&dest)? {
        return Ok(Outcome::AlreadyInstalled(dest));
    }
    let mut temp = Temp::new(dir);
    match how {
        Install::From(src) => copy_limited(src, &temp.path)?,
        Install::Download => download(&temp.path, progress_bar)?,
    }
    let (hash, len) = hash_file(&temp.path).map_err(|e| format!("cannot read back {}: {e}", temp.path.display()))?;
    if hash != approved::MODEL_SHA256 || len != approved::MODEL_BYTES {
        return Err(mismatch_message(&hash, len, &how));
    }
    fs::rename(&temp.path, &dest).map_err(|e| format!("cannot move the verified model into place as {}: {e}", dest.display()))?;
    temp.disarm();
    Ok(Outcome::Installed(dest))
}

fn mismatch_message(hash: &str, len: u64, how: &Install) -> String {
    let what = match how {
        Install::Download => "the downloaded file".to_string(),
        Install::From(p) => format!("{}", p.display()),
    };
    format!(
        "sha256 mismatch: {what} is not the approved model\n  got      {hash} ({len} bytes)\n  expected {} ({} bytes)\n  Nothing was installed.{}",
        approved::MODEL_SHA256,
        approved::MODEL_BYTES,
        match how {
            Install::Download => " The download was deleted. Try again, or download the file yourself and use: vframe model install --from FILE",
            Install::From(_) => " Your file was not changed; check you have the approved model.",
        }
    )
}

/// Copy `src` to `to`, stopping early if the file is longer than the approved model. The copy is
/// checked afterwards by reading `to` back, so what is verified is what was written.
fn copy_limited(src: &Path, to: &Path) -> Result<(), String> {
    let meta = fs::metadata(src).map_err(|e| format!("cannot read {}: {e}", src.display()))?;
    if !meta.is_file() {
        return Err(format!("not a regular file: {}", src.display()));
    }
    let mut input = File::open(src).map_err(|e| format!("cannot read {}: {e}", src.display()))?;
    let mut out = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(to).map_err(|e| format!("cannot write {}: {e}", to.display()))?;
    let mut buf = vec![0u8; 1 << 20];
    let mut total: u64 = 0;
    loop {
        let n = match input.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("cannot read {}: {e}", src.display())),
        };
        total += n as u64;
        if total > approved::MODEL_BYTES {
            return Err(format!("{} is longer than the approved model ({} bytes), so it is not the approved model. Nothing was installed.", src.display(), approved::MODEL_BYTES));
        }
        out.write_all(&buf[..n]).map_err(|e| format!("cannot write {}: {e}", to.display()))?;
    }
    out.sync_all().map_err(|e| format!("cannot write {}: {e}", to.display()))
}

/// `curl` the approved model into `to`. The arguments:
///
/// * `-q` first, so no `.curlrc` can change what is fetched;
/// * `--fail`, so an HTTP error is an error and not a saved error page;
/// * `--proto =https --proto-redir =https`, so neither the URL nor a redirect can leave HTTPS;
/// * `--max-filesize`, so a wrong server cannot fill the disk.
fn download(to: &Path, progress_bar: bool) -> Result<(), String> {
    let mut c = Command::new("curl");
    c.arg("-q").args(["--fail", "--location", "--max-redirs", "5", "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "30"]);
    c.arg("--max-filesize").arg(approved::MODEL_BYTES.to_string());
    if progress_bar {
        c.arg("--progress-bar");
    } else {
        c.args(["--silent", "--show-error"]);
    }
    c.arg("--output").arg(to).arg("--").arg(approved::MODEL_URL);
    c.stdin(Stdio::null());
    let mut child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err("curl: command not found. `vframe model install` needs curl to download the model.\n  Install curl, or download the file yourself and use: vframe model install --from FILE".to_string()),
        Err(e) => return Err(format!("cannot run curl: {e}")),
    };
    CHILD.store(child.id() as i32, Ordering::SeqCst);
    let waited = child.wait();
    // cleared as soon as the child is reaped, so the handler never signals a pid that is gone
    CHILD.store(0, Ordering::SeqCst);
    match waited {
        Ok(st) if st.success() => Ok(()),
        Ok(st) => Err(format!("curl failed ({st}) fetching the model. Nothing was installed. Check your network, or download the file yourself and use: vframe model install --from FILE")),
        Err(e) => Err(format!("cannot run curl: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let m: Vec<(String, String)> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |k: &str| m.iter().find(|(n, _)| n == k).map(|(_, v)| OsString::from(v))
    }

    #[test]
    fn the_flag_beats_the_variable_beats_the_installed_model() {
        let env = env_of(&[("VFRAME_WHISPER_MODEL", "/e/m.bin"), ("HOME", "/h")]);
        let c = choose(Some(OsStr::new("/f/m.bin")), &env, false).unwrap();
        assert_eq!(c, Chosen { path: "/f/m.bin".into(), source: Source::Flag });
        let c = choose(None, &env, false).unwrap();
        assert_eq!(c, Chosen { path: "/e/m.bin".into(), source: Source::Env });
        let env = env_of(&[("HOME", "/h")]);
        let c = choose(None, &env, false).unwrap();
        assert_eq!(c.source, Source::Installed);
        assert_eq!(c.path, Path::new("/h/.local/share/vframe/models").join(approved::MODEL_FILE));
    }

    #[test]
    fn an_empty_flag_or_variable_counts_as_unset() {
        let env = env_of(&[("VFRAME_WHISPER_MODEL", ""), ("HOME", "/h")]);
        let c = choose(Some(OsStr::new("")), &env, false).unwrap();
        assert_eq!(c.source, Source::Installed);
    }

    #[test]
    fn data_directories() {
        let env = env_of(&[("HOME", "/h"), ("XDG_DATA_HOME", "/x")]);
        assert_eq!(model_dir(&env, false).unwrap(), Path::new("/x/vframe/models"));
        // macOS ignores XDG_DATA_HOME
        assert_eq!(model_dir(&env, true).unwrap(), Path::new("/h/Library/Application Support/vframe/models"));
        // a relative or empty XDG_DATA_HOME is ignored, as the XDG spec says
        let env = env_of(&[("HOME", "/h"), ("XDG_DATA_HOME", "rel")]);
        assert_eq!(model_dir(&env, false).unwrap(), Path::new("/h/.local/share/vframe/models"));
        let env = env_of(&[("HOME", "/h"), ("XDG_DATA_HOME", "")]);
        assert_eq!(model_dir(&env, false).unwrap(), Path::new("/h/.local/share/vframe/models"));
    }

    #[test]
    fn no_home_is_an_error_that_names_the_way_out() {
        for env in [env_of(&[]), env_of(&[("HOME", "")]), env_of(&[("HOME", "relative")])] {
            let e = model_dir(&env, false).unwrap_err();
            assert!(e.contains("HOME") && e.contains("--model"), "{e}");
            assert!(model_dir(&env, true).is_err());
        }
        // an explicit model does not need a home at all
        let env = env_of(&[]);
        assert!(choose(Some(OsStr::new("/f")), &env, false).is_ok());
    }

    #[test]
    fn the_missing_messages_name_the_path_and_the_command() {
        let flag = missing_message(&Chosen { path: "/a/b.bin".into(), source: Source::Flag });
        assert_eq!(flag, "speech model not found: /a/b.bin (from --model)");
        let env = missing_message(&Chosen { path: "/a/c.bin".into(), source: Source::Env });
        assert!(env.contains("/a/c.bin") && env.contains("VFRAME_WHISPER_MODEL"), "{env}");
        let inst = missing_message(&Chosen { path: "/h/m.bin".into(), source: Source::Installed });
        assert!(inst.contains("/h/m.bin") && inst.contains("vframe model install") && inst.contains("--from FILE"), "{inst}");
        assert!(inst.contains("Nothing is downloaded unless"), "{inst}");
    }

    #[test]
    fn require_file_distinguishes_missing_from_not_a_file() {
        let d = std::env::temp_dir().join(format!("vframe-model-req-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let missing = Chosen { path: d.join("nope.bin"), source: Source::Flag };
        assert!(require_file(&missing).unwrap_err().contains("not found"));
        let dir = Chosen { path: d.clone(), source: Source::Flag };
        assert!(require_file(&dir).unwrap_err().contains("not a regular file"));
        fs::write(d.join("m.bin"), b"x").unwrap();
        assert!(require_file(&Chosen { path: d.join("m.bin"), source: Source::Flag }).is_ok());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_missing_install_is_not_installed_and_a_wrong_file_is_different() {
        let d = std::env::temp_dir().join(format!("vframe-model-state-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        assert_eq!(check_installed(&d.join("none")).unwrap(), State::NotInstalled);
        fs::write(d.join("wrong"), b"not the model").unwrap();
        match check_installed(&d.join("wrong")).unwrap() {
            State::Different { why } => assert!(why.contains("sha256"), "{why}"),
            other => panic!("{other:?}"),
        }
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn installing_from_a_wrong_file_is_refused_and_leaves_no_temporary_file() {
        let d = std::env::temp_dir().join(format!("vframe-model-from-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let src = d.join("source.bin");
        fs::write(&src, b"not the approved model").unwrap();
        let dir = d.join("models");
        let e = install(&dir, Install::From(&src), false).unwrap_err();
        assert!(e.contains("sha256 mismatch") && e.contains(approved::MODEL_SHA256), "{e}");
        assert!(fs::read_dir(&dir).unwrap().next().is_none(), "left files in the model directory");
        assert!(src.exists(), "the person's own file was touched");
        fs::remove_dir_all(&d).unwrap();
    }
}
