//! The command line: `frame`, `frames`, `crop` and `help`, and everything they do around `ffmpeg`
//! and `ffprobe`.
//!
//! Messages, exit statuses and arithmetic are those of a shell implementation of these commands
//! (bash, awk and a few coreutils calls). The modules beside this one reproduce those details so the
//! output is the same on every system: `awk.rs` is the time arithmetic, with awk's number
//! formatting; `sh.rs` the bash and locale details (`printf %q` quoting, `basename`, character
//! classes); `fsx.rs` the file operations (`mkdir -p`, `rm -f`, `rmdir`, `ls -A`) with the messages
//! those programs print. `ffmpeg` and `ffprobe` are run from `PATH` and are the only programs this
//! tool starts.
//!
//! Exit status: 0 on success and for help; 1 for every refusal and failure (`die`); a step whose
//! failure a shell script under `set -e` would not handle (the frame-height probe, `mkdir`, `rm`,
//! `ls`) exits with that program's own status. A write to a closed pipe exits 141, the status a
//! shell reports for a process killed by SIGPIPE.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::errno::strerror;
use crate::sh::B;
use crate::{awk, entry, fsx, sh, HELP};

const SOURCE_RECORD: &[u8] = b".vframe-source";

/// `Err(status)` means the message has been written and the process should exit with `status`.
pub(crate) type R<T> = Result<T, i32>;

pub(crate) fn cat(parts: &[&[u8]]) -> B {
    parts.concat()
}

/// `die`: `vframe: <msg>` on stderr, exit 1.
pub(crate) fn die<T>(msg: &[u8]) -> R<T> {
    let mut v = b"vframe: ".to_vec();
    v.extend_from_slice(msg);
    v.push(b'\n');
    entry::write_stderr(&v);
    Err(1)
}

/// A line the tool prints to stderr and carries on (warnings). `line` is the whole line.
pub(crate) fn warn(line: &[u8]) {
    let mut v = line.to_vec();
    v.push(b'\n');
    entry::write_stderr(&v);
}

/// Progress on stdout. A closed pipe ends the run the way SIGPIPE ends a shell script. (A stdout
/// closed before the process starts (`>&-`) cannot be told apart here: std reopens it as /dev/null
/// at startup, so the run goes on and its progress lines go nowhere.)
pub(crate) fn say(bytes: &[u8]) -> R<()> {
    match entry::write_stdout(bytes) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Err(141),
        Err(e) => {
            let why = e.raw_os_error().map_or_else(|| e.to_string(), strerror);
            warn(format!("vframe: write error: {why}").as_bytes());
            Err(1)
        }
    }
}

fn tool_failed<T>(e: fsx::ToolError) -> R<T> {
    warn(&e.line);
    Err(e.status)
}

pub(crate) fn os(b: &[u8]) -> OsString {
    OsString::from_vec(b.to_vec())
}

/// The settings the environment supplies and the flags override.
struct Cfg {
    quality: B,
    sharpen: B,
    max_frames: B,
}

fn env_or(name: &str, default: &[u8]) -> B {
    match std::env::var_os(name) {
        Some(v) if !v.is_empty() => v.as_bytes().to_vec(),
        _ => default.to_vec(),
    }
}

pub fn run(args: &[OsString]) -> i32 {
    entry::init_private_process();
    let argv: Vec<B> = args.iter().map(|a| a.as_bytes().to_vec()).collect();
    match dispatch(&argv) {
        Ok(()) => 0,
        Err(code) => code,
    }
}

fn dispatch(argv: &[B]) -> R<()> {
    let mut cfg = Cfg {
        quality: env_or("VFRAME_QUALITY", b"2"),
        sharpen: env_or("VFRAME_SHARPEN", b"unsharp=5:5:1.0:5:5:0.5"),
        max_frames: env_or("VFRAME_MAX_FRAMES", b"3000"),
    };
    let output_dir = env_or("VFRAME_OUTPUT_DIR", b"");
    let cmd: &[u8] = match argv.first() {
        Some(c) if !c.is_empty() => c,
        _ => b"help",
    };
    let rest = argv.get(1..).unwrap_or(&[]);
    match cmd {
        b"frame" => cmd_frame(&mut cfg, output_dir, rest),
        b"frames" => cmd_frames(&mut cfg, output_dir, rest),
        b"crop" => cmd_crop(&mut cfg, output_dir, rest),
        #[cfg(has_transcribe)]
        b"model" => crate::transcribe::cmd_model(rest),
        b"help" | b"-h" | b"--help" => usage(),
        b"version" | b"--version" => say(concat!("vframe ", env!("CARGO_PKG_VERSION"), "\n").as_bytes()),
        _ => die(&cat(&[b"unknown command: ", cmd, b" (try: vframe help)"])),
    }
}

fn usage() -> R<()> {
    say(HELP.as_bytes())
}

// ------------------------------------------------------------------------------------ flags

/// `need FLAG VALUE`: a value-taking flag must be followed by a value that is non-empty and is not
/// itself a flag.
pub(crate) fn need(args: &[B], i: usize) -> R<()> {
    match args.get(i + 1) {
        Some(v) if !v.is_empty() && !v.starts_with(b"-") => Ok(()),
        _ => die(&cat(&[&args[i], b" needs a value"])),
    }
}

/// `-o`, `-q`, `--sharpen-filter`: the flags every command takes with a value.
fn value_flag(cfg: &mut Cfg, output_dir: &mut B, args: &[B], i: &mut usize) -> R<bool> {
    match args[*i].as_slice() {
        b"-o" | b"--output-dir" => {
            need(args, *i)?;
            *output_dir = args[*i + 1].clone();
        }
        b"-q" | b"--quality" => {
            need(args, *i)?;
            cfg.quality = args[*i + 1].clone();
        }
        b"--sharpen-filter" => {
            need(args, *i)?;
            cfg.sharpen = args[*i + 1].clone();
        }
        _ => return Ok(false),
    }
    *i += 2;
    Ok(true)
}

/// What `frame` and `frames` share: the band crops and which pieces to sharpen.
struct Bands {
    on: bool,
    ratio: (i64, i64, i64),
    sharpen_full: bool,
    sharpen_far: bool,
    sharpen_center: bool,
    sharpen_near: bool,
}

impl Bands {
    fn new() -> Bands {
        Bands { on: false, ratio: (30, 40, 30), sharpen_full: false, sharpen_far: false, sharpen_center: false, sharpen_near: false }
    }

    /// `-b|--bands [T:M:B]` and `-s|--sharpen [BAND]`.
    fn flag(&mut self, args: &[B], i: &mut usize) -> R<bool> {
        match args[*i].as_slice() {
            b"-b" | b"--bands" => {
                self.on = true;
                *i += 1;
                if let Some(r) = args.get(*i).and_then(|a| band_ratio(a)) {
                    self.ratio = r;
                    *i += 1;
                }
                Ok(true)
            }
            b"-s" | b"--sharpen" => {
                match args.get(*i + 1) {
                    Some(v) if !v.starts_with(b"-") => {
                        match v.as_slice() {
                            b"full" => self.sharpen_full = true,
                            b"far" => self.sharpen_far = true,
                            b"center" => self.sharpen_center = true,
                            b"near" => self.sharpen_near = true,
                            _ => return die(&cat(&[b"unknown band: ", v, b" (expected full, far, center, near)"])),
                        }
                        *i += 2;
                    }
                    _ => {
                        self.sharpen_full = true;
                        *i += 1;
                    }
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn check(&self) -> R<()> {
        if self.on {
            check_bands(self.ratio)?;
        }
        Ok(())
    }
}

/// `^[0-9]{1,3}:[0-9]{1,3}:[0-9]{1,3}$`, each read in base 10.
fn band_ratio(a: &[u8]) -> Option<(i64, i64, i64)> {
    let p: Vec<&[u8]> = a.split(|&c| c == b':').collect();
    if p.len() == 3 && p.iter().all(|x| sh::digits_between(x, 1, 3)) {
        Some((sh::dec_i64(p[0]), sh::dec_i64(p[1]), sh::dec_i64(p[2])))
    } else {
        None
    }
}

// ------------------------------------------------------------------------------- validation

fn check_sharpen(cfg: &Cfg) -> R<()> {
    if sh::is_unsharp_filter(&cfg.sharpen) {
        Ok(())
    } else {
        die(&cat(&[b"sharpen filter must be a single unsharp filter (got: ", &cfg.sharpen, b")"]))
    }
}

fn check_quality(cfg: &Cfg) -> R<()> {
    if sh::is_quality(&cfg.quality) {
        Ok(())
    } else {
        die(&cat(&[b"quality must be 1-31 (got: ", &cfg.quality, b")"]))
    }
}

fn check_max_frames(cfg: &Cfg) -> R<()> {
    if sh::is_max_frames(&cfg.max_frames) {
        Ok(())
    } else {
        die(&cat(&[b"max frames must be a positive integer (got: ", &cfg.max_frames, b")"]))
    }
}

fn check_bands((t, m, b): (i64, i64, i64)) -> R<()> {
    if !(t > 0 && m > 0 && b > 0) {
        return die(format!("each band must be greater than 0 (got {t}:{m}:{b})").as_bytes());
    }
    if t + m + b != 100 {
        return die(format!("band percentages must sum to 100 (got {})", t + m + b).as_bytes());
    }
    Ok(())
}

fn ts_to_seconds(ts: &[u8]) -> R<String> {
    match awk::ts_to_seconds(ts) {
        Some(s) => Ok(s),
        None => die(&cat(&[b"bad timestamp: ", ts, b" (expected seconds, MM:SS, or HH:MM:SS)"])),
    }
}

/// A named video must be a regular file; a relative name gets `./` so nothing reads it as an option
/// or a URL.
fn check_video(video: &B) -> R<B> {
    if !fsx::is_regular_file(video) {
        return die(&cat(&[b"video not found: ", video]));
    }
    Ok(if video.starts_with(b"/") { video.clone() } else { cat(&[b"./", video]) })
}

/// The single choke point for output directories: `<root>/<stem>/<seconds>`.
fn safe_outdir(root: &[u8], video: &[u8], ts_sec: &str) -> R<B> {
    let utf8 = sh::utf8_locale();
    if root.is_empty() {
        return die(b"no output dir: pass -o DIR or set VFRAME_OUTPUT_DIR");
    }
    if sh::looks_like_url(root) {
        return die(&cat(&[b"output dir looks like a URL: ", &sh::bash_q(root, utf8), b" (must be a local path; use ./ for a relative dir with a colon)"]));
    }
    let mut root = root.to_vec();
    while root.ends_with(b"/") && root.as_slice() != b"/" {
        root.pop();
    }
    if !root.starts_with(b"/") {
        root = cat(&[b"./", &root]);
    }
    let mut stem = sh::basename(video);
    if let Some(dot) = stem.iter().rposition(|&c| c == b'.') {
        stem.truncate(dot);
    }
    if stem.is_empty() || stem.starts_with(b".") || stem.contains(&b'/') || sh::has_cntrl(&stem, utf8) {
        return die(&cat(&[b"unsafe video name: ", &sh::bash_q(video, utf8), b" (rename the file)"]));
    }
    let ok = ts_sec.split_once('.').map_or(false, |(a, b)| !a.is_empty() && a.bytes().all(|c| c.is_ascii_digit()) && b.len() == 3 && b.bytes().all(|c| c.is_ascii_digit()));
    if !ok {
        return die(&cat(&[b"internal: bad timestamp directory: ", ts_sec.as_bytes()]));
    }
    Ok(cat(&[&root, b"/", &stem, b"/", ts_sec.as_bytes()]))
}

/// `${path%/*}`
fn parent(path: &[u8]) -> B {
    match path.iter().rposition(|&c| c == b'/') {
        Some(i) => path[..i].to_vec(),
        None => path.to_vec(),
    }
}

// ----------------------------------------------------------------------------- the source claim

/// Absolute, symlink-resolved path of the video: two names for one file are one source.
fn resolve_source(video: &[u8]) -> Option<B> {
    if let Ok(p) = std::fs::canonicalize(fsx::path_of(video)) {
        let r = sh::strip_nl(p.as_os_str().as_bytes().to_vec());
        if !r.is_empty() {
            return Some(r);
        }
    }
    let dir = std::fs::canonicalize(fsx::path_of(&sh::dirname(video))).ok()?;
    let d = sh::strip_nl(dir.as_os_str().as_bytes().to_vec());
    let mut d = d;
    if d.ends_with(b"/") {
        d.pop();
    }
    Some(cat(&[&d, b"/", &sh::basename(video)]))
}

/// One `<output_dir>/<video_stem>/` belongs to exactly one source video: the first write records
/// the source's resolved path and every later pull must match it. Runs before anything else is
/// written.
fn claim_source(stemdir: &[u8], video: &[u8]) -> R<()> {
    let utf8 = sh::utf8_locale();
    let Some(src) = resolve_source(video) else {
        return die(&cat(&[b"cannot resolve the path of ", &sh::bash_q(video, utf8)]));
    };
    let rec = cat(&[stemdir, b"/", SOURCE_RECORD]);
    if let Err(e) = fsx::mkdir_p(stemdir) {
        warn(&e.line);
        return die(&cat(&[b"cannot create output dir: ", stemdir]));
    }
    if !fsx::exists(&rec) {
        let legacy = fsx::ls_a_has_output(stemdir).or_else(tool_failed)?;
        if create_record(&rec, &src) {
            if legacy {
                warn(&cat(&[b"vframe: WARNING \xe2\x80\x94 ", stemdir, b" already holds frames but has no ", SOURCE_RECORD, b" (made by an older vframe)"]));
                warn(&cat(&[b"vframe: WARNING \xe2\x80\x94 cannot tell which video they came from; recording ", &src, b" as its source"]));
                warn(&cat(&[b"vframe: WARNING \xe2\x80\x94 if those frames are from another video, delete ", stemdir, b" and pull again"]));
            }
            return Ok(());
        }
        // lost the race to a parallel pull: fall through and compare
    }
    let read = |rec: &B| -> R<B> {
        match std::fs::read(fsx::path_of(rec)) {
            Ok(mut v) => {
                v.retain(|&c| c != 0);
                Ok(sh::strip_nl(v))
            }
            // bash's `$(<dir)` opens the directory, fails to read it and carries on with nothing
            Err(e) if e.raw_os_error() == Some(21) => Ok(B::new()),
            Err(e) => {
                // the cause is named first, then the refusal, as a shell does for an unreadable file
                let why = e.raw_os_error().map_or_else(|| e.to_string(), strerror);
                warn(&cat(&[b"vframe: ", rec, format!(": {why}").as_bytes()]));
                die(&cat(&[b"cannot read the source record: ", rec]))
            }
        }
    };
    let mut existing = read(&rec)?;
    // a parallel pull that won the claim may not have finished writing it yet
    let mut tries = 0;
    while existing.is_empty() && tries < 20 {
        std::thread::sleep(Duration::from_millis(100));
        tries += 1;
        existing = read(&rec)?;
    }
    if existing.is_empty() {
        return die(&cat(&[b"source record is empty: ", &rec, b" (delete it and pull again)"]));
    }
    if existing == src {
        return Ok(());
    }
    die(&cat(&[
        b"output collision: ",
        stemdir,
        b" already holds frames from a different video\n  recorded source: ",
        &existing,
        b"\n  this source:     ",
        &src,
        b"\nTwo videos with the same file name share one output directory, so their frames\nwould overwrite each other. Nothing was written. Pull this one into its own\noutput dir (-o), or rename one of the files. If the recorded source is stale\n(the file was moved or replaced), delete ",
        stemdir,
        b" and pull again. If the frames\nthere are from this same video (it was only moved), delete just\n",
        stemdir,
        b"/.vframe-source instead.",
    ]))
}

/// `( set -o noclobber; printf '%s\n' "$src" > "$rec" ) 2>/dev/null`: true when this call created
/// the record and wrote it.
fn create_record(rec: &[u8], src: &[u8]) -> bool {
    use std::io::Write;
    let f = std::fs::OpenOptions::new().write(true).create_new(true).open(fsx::path_of(rec));
    match f {
        Ok(mut f) => f.write_all(&cat(&[src, b"\n"])).is_ok(),
        Err(_) => false,
    }
}

// ------------------------------------------------------------------------------ ffmpeg, ffprobe

/// What a shell says when it cannot start a program: `vframe: <prog>: command not found`.
pub(crate) fn spawn_failed(prog: &str, e: &std::io::Error) -> i32 {
    let (what, code) = if e.kind() == std::io::ErrorKind::NotFound { ("command not found".to_string(), 127) } else { (e.raw_os_error().map_or_else(|| e.to_string(), strerror), 126) };
    warn(format!("vframe: {prog}: {what}").as_bytes());
    code
}

fn exit_status_code(st: std::process::ExitStatus) -> i32 {
    st.code().unwrap_or_else(|| 128 + st.signal().unwrap_or(0))
}

/// `ffprobe -v error -select_streams v:0 -show_entries stream=<field> -of csv=p=0 file:<target>`,
/// stdout captured. `quiet` sends its stderr to /dev/null; otherwise it is the caller's.
fn probe(field: &str, target: &[u8], quiet: bool) -> std::io::Result<std::process::Output> {
    Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries"])
        .arg(format!("stream={field}"))
        .args(["-of", "csv=p=0"])
        .arg(os(&cat(&[b"file:", target])))
        .env("LC_NUMERIC", "C")
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(if quiet { Stdio::null() } else { Stdio::inherit() })
        .output()
}

/// Warn if the video is variable framerate.
fn check_vfr(video: &[u8]) {
    let rate = |field: &str| -> Option<B> {
        let o = probe(field, video, true).ok()?;
        if !o.status.success() {
            return None;
        }
        Some(sh::strip_nl(o.stdout))
    };
    let Some(r) = rate("r_frame_rate") else { return };
    let Some(avg) = rate("avg_frame_rate") else { return };
    if !r.is_empty() && !avg.is_empty() && r != avg {
        warn(&cat(&[b"vframe: WARNING \xe2\x80\x94 variable framerate detected (r=", &r, b" avg=", &avg, b")"]));
        warn(b"vframe: timestamps may not land on exact frames");
    }
}

/// Every ffmpeg call goes through here. It writes exactly one image to `outpath` (always through
/// the `file:` protocol), never reads stdin, and fails loud: a nonzero exit, an empty output or an
/// output that is not a whole JPEG removes the output and dies. (ffmpeg's exit status alone is not
/// proof: a wrapper or a stand-in can exit 0 and leave anything at that path.)
fn run_ffmpeg(outpath: &[u8], what: &[u8], args: &[B]) -> R<()> {
    let dir = parent(outpath);
    fsx::mkdir_p(&dir).or_else(tool_failed)?;
    let mut c = Command::new("ffmpeg");
    c.args(["-nostdin", "-hide_banner", "-loglevel", "warning"]);
    for a in args {
        c.arg(os(a));
    }
    c.args(["-update", "1", "-y"]).arg(os(&cat(&[b"file:", outpath]))).env("LC_NUMERIC", "C").stdin(Stdio::inherit());
    let ok = match c.status() {
        Ok(st) => st.success(),
        Err(e) => {
            spawn_failed("ffmpeg", &e);
            false
        }
    };
    if !ok {
        fsx::rm_f(outpath).or_else(tool_failed)?;
        fsx::rmdir_quiet(&dir);
        return die(&cat(&[b"ffmpeg failed: ", what]));
    }
    if !fsx::non_empty(outpath) {
        fsx::rm_f(outpath).or_else(tool_failed)?;
        fsx::rmdir_quiet(&dir);
        return die(&cat(&[b"no output written: ", what]));
    }
    if let Some(why) = jpeg_problem(outpath) {
        fsx::rm_f(outpath).or_else(tool_failed)?;
        fsx::rmdir_quiet(&dir);
        return die(&cat(&[b"ffmpeg wrote a bad image: ", outpath, b" (", why.as_bytes(), b")"]));
    }
    Ok(())
}

/// What is wrong with the file ffmpeg was asked to write, if anything. A whole JPEG file starts with
/// the SOI marker `FF D8 FF` and ends with the EOI marker `FF D9`; ffmpeg's encoder writes both, and
/// nothing after EOI. This catches a stand-in's stub bytes, text, and an encode cut short, without
/// decoding the image.
fn jpeg_problem(path: &[u8]) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = match std::fs::File::open(fsx::path_of(path)) {
        Ok(f) => f,
        Err(e) => return Some(format!("cannot read it: {}", e.raw_os_error().map_or_else(|| e.to_string(), strerror))),
    };
    let len = match f.metadata() {
        Ok(m) if m.is_file() => m.len(),
        Ok(_) => return Some("not a regular file".to_string()),
        Err(e) => return Some(format!("cannot read it: {}", e.raw_os_error().map_or_else(|| e.to_string(), strerror))),
    };
    // SOI and EOI cannot share a byte in a real JPEG, so anything under five bytes is not one
    if len < 5 {
        return Some(format!("too short to be a JPEG: {len} bytes"));
    }
    let (mut head, mut tail) = ([0u8; 3], [0u8; 2]);
    let read = f.read_exact(&mut head).and_then(|()| f.seek(SeekFrom::End(-2))).and_then(|_| f.read_exact(&mut tail));
    if let Err(e) = read {
        return Some(format!("cannot read it: {}", e.raw_os_error().map_or_else(|| e.to_string(), strerror)));
    }
    if head != [0xFF, 0xD8, 0xFF] {
        return Some("does not start like a JPEG".to_string());
    }
    if tail != [0xFF, 0xD9] {
        return Some("does not end like a JPEG, so it looks cut short".to_string());
    }
    None
}

fn strs(a: &[&[u8]]) -> Vec<B> {
    a.iter().map(|s| s.to_vec()).collect()
}

/// A single full-res frame straight from the video, one ffmpeg pass, filtered if `vf` is set.
fn pull_full_frame(cfg: &Cfg, video: &[u8], ts_sec: &str, outpath: &[u8], vf: Option<&[u8]>) -> R<()> {
    let what = cat(&[b"frame at ", ts_sec.as_bytes(), b"s in ", &sh::basename(video), b" (past end of video?)"]);
    let mut args = strs(&[b"-accurate_seek", b"-ss", ts_sec.as_bytes(), b"-i", &cat(&[b"file:", video]), b"-frames:v", b"1"]);
    if let Some(vf) = vf {
        args.extend(strs(&[b"-vf", vf]));
    }
    args.extend(strs(&[b"-q:v", &cfg.quality]));
    run_ffmpeg(outpath, &what, &args)
}

/// One band cut from the full frame image.
fn crop_band(cfg: &Cfg, input: &[u8], y: i64, h: i64, outpath: &[u8], sharpen: bool) -> R<()> {
    let mut filter = format!("crop=iw:{h}:0:{y}").into_bytes();
    if sharpen {
        filter.push(b',');
        filter.extend_from_slice(&cfg.sharpen);
    }
    let what = cat(&[b"band ", &sh::basename(outpath)]);
    let args = strs(&[b"-i", &cat(&[b"file:", input]), b"-vf", &filter, b"-q:v", &cfg.quality]);
    run_ffmpeg(outpath, &what, &args)
}

/// The three bands of a full frame: far, center, near.
fn generate_bands(cfg: &Cfg, b: &Bands, full: &[u8], outdir: &[u8]) -> R<()> {
    let o = match probe("height", full, false) {
        Ok(o) => o,
        Err(e) => return Err(spawn_failed("ffprobe", &e)),
    };
    if !o.status.success() {
        return Err(exit_status_code(o.status));
    }
    let h = sh::strip_nl(o.stdout);
    if h.is_empty() || !h.iter().all(u8::is_ascii_digit) {
        return die(&cat(&[b"could not read frame height from ", full]));
    }
    let h = sh::dec_i64(&h);
    let (top, mid, _) = b.ratio;
    let far_h = h.wrapping_mul(top) / 100;
    let center_h = h.wrapping_mul(mid) / 100;
    let near_h = h.wrapping_sub(far_h).wrapping_sub(center_h); // the remainder absorbs rounding
    let (center_y, near_y) = (far_h, far_h.wrapping_add(center_h));
    crop_band(cfg, full, 0, far_h, &cat(&[outdir, b"/far.jpg"]), b.sharpen_far)?;
    crop_band(cfg, full, center_y, center_h, &cat(&[outdir, b"/center.jpg"]), b.sharpen_center)?;
    crop_band(cfg, full, near_y, near_h, &cat(&[outdir, b"/near.jpg"]), b.sharpen_near)
}

// ---------------------------------------------------------------------------------- commands

fn cmd_frame(cfg: &mut Cfg, mut output_dir: B, args: &[B]) -> R<()> {
    let (mut video, mut ts_raw) = (B::new(), B::new());
    let mut bands = Bands::new();
    let mut i = 0;
    while i < args.len() {
        if value_flag(cfg, &mut output_dir, args, &mut i)? || bands.flag(args, &mut i)? {
            continue;
        }
        let a = &args[i];
        match a.as_slice() {
            b"-h" | b"--help" => return usage(),
            _ if a.starts_with(b"-") => return die(&cat(&[b"unknown flag: ", a, b" (try: vframe help)"])),
            _ => {
                if video.is_empty() {
                    video = a.clone();
                } else if ts_raw.is_empty() {
                    ts_raw = a.clone();
                } else {
                    return die(&cat(&[b"unexpected argument: ", a]));
                }
                i += 1;
            }
        }
    }
    if video.is_empty() || ts_raw.is_empty() {
        return die(b"usage: vframe frame <video> <timestamp> [flags]");
    }
    let video = check_video(&video)?;
    check_sharpen(cfg)?;
    check_quality(cfg)?;
    bands.check()?;

    let ts_sec = ts_to_seconds(&ts_raw)?;
    let outdir = safe_outdir(&output_dir, &video, &ts_sec)?;
    claim_source(&parent(&outdir), &video)?;
    check_vfr(&video);

    say(&cat(&[b"vframe: pulling frame at ", &ts_raw, b" from ", &sh::basename(&video), b"\n"]))?;

    let full = cat(&[&outdir, b"/full.jpg"]);
    pull_full_frame(cfg, &video, &ts_sec, &full, bands.sharpen_full.then(|| cfg.sharpen.as_slice()))?;

    if bands.on {
        generate_bands(cfg, &bands, &full, &outdir)?;
        say(&cat(&[b"vframe: done \xe2\x86\x92 ", &outdir, b"/\n"]))?;
        say(b"  full.jpg    far.jpg    center.jpg    near.jpg\n")
    } else {
        say(&cat(&[b"vframe: done \xe2\x86\x92 ", &outdir, b"/full.jpg\n"]))
    }
}

fn cmd_frames(cfg: &mut Cfg, mut output_dir: B, args: &[B]) -> R<()> {
    let mut positionals: Vec<B> = Vec::new();
    let mut bands = Bands::new();
    #[cfg(has_transcribe)]
    let mut transcript = crate::transcribe::Opts::default();
    let mut i = 0;
    while i < args.len() {
        if value_flag(cfg, &mut output_dir, args, &mut i)? || bands.flag(args, &mut i)? {
            continue;
        }
        #[cfg(has_transcribe)]
        if crate::transcribe::flag(&mut transcript, args, &mut i)? {
            continue;
        }
        let a = &args[i];
        match a.as_slice() {
            b"--max-frames" => {
                need(args, i)?;
                cfg.max_frames = args[i + 1].clone();
                i += 2;
            }
            b"--every" | b"--interval" | b"--step" | b"--fps" => return no_such_interval_flag(a),
            _ if ["--every=", "--interval=", "--step=", "--fps="].iter().any(|p| a.starts_with(p.as_bytes())) => return no_such_interval_flag(a),
            b"-h" | b"--help" => return usage(),
            _ if a.starts_with(b"-") => return die(&cat(&[b"unknown flag: ", a, b" (try: vframe help)"])),
            _ => {
                positionals.push(a.clone());
                i += 1;
            }
        }
    }
    if positionals.len() != 4 {
        return die(b"usage: vframe frames <video> <start> <end> <every> [flags]  (all four are positional; <every> is seconds between frames, e.g. 0.5)");
    }
    let video = check_video(&positionals[0])?;
    let (start_raw, end_raw, every) = (&positionals[1], &positionals[2], &positionals[3]);
    if !sh::is_plain_decimal(every) {
        return die(&cat(&[b"bad interval: ", every]));
    }
    let every_s = String::from_utf8_lossy(every).into_owned();
    if awk::num(&every_s) < 0.001 {
        return die(&cat(&[b"interval must be at least 0.001 (got ", every, b")"]));
    }
    check_sharpen(cfg)?;
    check_quality(cfg)?;
    check_max_frames(cfg)?;
    bands.check()?;

    let start_sec = ts_to_seconds(start_raw)?;
    let end_sec = ts_to_seconds(end_raw)?;
    if awk::num(&start_sec) > awk::num(&end_sec) {
        return die(&cat(&[b"start (", start_raw, b") is after end (", end_raw, b")"]));
    }
    // fail on an unsafe output dir or video name before any work happens
    let first_outdir = safe_outdir(&output_dir, &video, &start_sec)?;

    // refuse an oversized pull before anything is written (the source claim below is the first write)
    let max_frames = String::from_utf8_lossy(&cfg.max_frames).into_owned();
    if let Some(planned) = awk::over_limit(&start_sec, &end_sec, &every_s, &max_frames) {
        let about: &[u8] = if sh::has_four_decimals(every) { b"about " } else { b"" };
        return die(&cat(&[
            b"this pull is ",
            about,
            planned.as_bytes(),
            b" frames, over the limit of ",
            &cfg.max_frames,
            b". Nothing was written.\nRaise the limit with --max-frames N (or VFRAME_MAX_FRAMES=N), or use a larger interval or a shorter span.",
        ]));
    }

    // with --transcript, every refusal that can be known now comes before the first write
    #[cfg(has_transcribe)]
    let mut transcript_plan = crate::transcribe::preflight(&transcript, &video, &start_sec, &end_sec)?;

    claim_source(&parent(&first_outdir), &video)?;
    check_vfr(&video);

    let vf = bands.sharpen_full.then(|| cfg.sharpen.clone());
    let end = awk::num(&end_sec);
    let step = awk::num(&every_s);
    let (mut count, mut t) = (0u64, start_sec.clone());
    while awk::num(&t) <= end {
        let outdir = safe_outdir(&output_dir, &video, &t)?;
        say(&cat(&[b"vframe: frame at ", t.as_bytes(), b"s\n"]))?;
        let full = cat(&[&outdir, b"/full.jpg"]);
        pull_full_frame(cfg, &video, &t, &full, vf.as_deref())?;
        if bands.on {
            generate_bands(cfg, &bands, &full, &outdir)?;
        }
        count += 1;
        t = awk::fmt3(awk::num(&t) + step);
    }
    #[cfg(has_transcribe)]
    if let Some(plan) = transcript_plan.as_mut() {
        for path in crate::transcribe::run(plan, &parent(&first_outdir))? {
            say(&cat(&[b"vframe: transcript \xe2\x86\x92 ", std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()), b"\n"]))?;
        }
    }
    say(&cat(&[format!("vframe: done \u{2014} {count} frames \u{2192} ").as_bytes(), &parent(&first_outdir), b"/\n"]))
}

fn no_such_interval_flag<T>(flag: &[u8]) -> R<T> {
    let name = flag.split(|&c| c == b'=').next().unwrap_or(flag);
    die(&cat(&[
        b"no such flag: ",
        name,
        b". The interval is the fourth positional argument, in seconds between frames: vframe frames <video> <start> <end> <every> (0.5 = two a second; see: vframe help)",
    ]))
}

/// `^([1-9][0-9]{0,4})x([1-9][0-9]{0,4})$`
fn crop_size(s: &[u8]) -> Option<(B, B)> {
    let (w, h) = s.split_at(s.iter().position(|&c| c == b'x')?);
    let h = &h[1..];
    let side = |p: &[u8]| (b'1'..=b'9').contains(p.first()?).then_some(()).filter(|_| sh::digits_between(p, 1, 5)).map(|_| p.to_vec());
    Some((side(w)?, side(h)?))
}

fn cmd_crop(cfg: &mut Cfg, mut output_dir: B, args: &[B]) -> R<()> {
    let mut positionals: Vec<B> = Vec::new();
    let (mut crop_w, mut crop_h) = (b"400".to_vec(), b"300".to_vec());
    let mut do_sharpen = false;
    let mut i = 0;
    while i < args.len() {
        if value_flag(cfg, &mut output_dir, args, &mut i)? {
            continue;
        }
        let a = &args[i];
        match a.as_slice() {
            b"--size" => {
                need(args, i)?;
                match crop_size(&args[i + 1]) {
                    Some((w, h)) => (crop_w, crop_h) = (w, h),
                    None => return die(&cat(&[b"bad size: ", &args[i + 1], b" (expected WxH, e.g. 400x300)"])),
                }
                i += 2;
            }
            b"-s" | b"--sharpen" => {
                do_sharpen = true;
                i += 1;
            }
            b"-h" | b"--help" => return usage(),
            _ if a.starts_with(b"-") => return die(&cat(&[b"unknown flag: ", a, b" (try: vframe help)"])),
            _ => {
                positionals.push(a.clone());
                i += 1;
            }
        }
    }
    if positionals.len() != 4 {
        return die(b"usage: vframe crop <video> <timestamp> <x> <y> [flags]");
    }
    let video = check_video(&positionals[0])?;
    let (ts_raw, cx, cy) = (&positionals[1], &positionals[2], &positionals[3]);
    if !sh::digits_between(cx, 1, 5) {
        return die(&cat(&[b"x must be a non-negative integer (got: ", cx, b")"]));
    }
    if !sh::digits_between(cy, 1, 5) {
        return die(&cat(&[b"y must be a non-negative integer (got: ", cy, b")"]));
    }
    let (cx, cy) = (sh::dec_i64(cx), sh::dec_i64(cy));
    check_sharpen(cfg)?;
    check_quality(cfg)?;

    let ts_sec = ts_to_seconds(ts_raw)?;
    let outdir = safe_outdir(&output_dir, &video, &ts_sec)?;
    claim_source(&parent(&outdir), &video)?;
    check_vfr(&video);

    // The box is centered on (cx,cy) and clamped to the frame by the crop filter itself (iw/ih are
    // the frame as ffmpeg decodes it, rotation included). A box larger than the frame makes ffmpeg
    // fail loudly.
    let crop_name = cat(&[format!("crop-{cx}x{cy}-").as_bytes(), &crop_w, b"x", &crop_h, b".jpg"]);
    let mut filter = cat(&[b"crop=", &crop_w, b":", &crop_h]);
    filter.extend_from_slice(format!(":max(0\\,min(iw-ow\\,{cx}-ow/2)):max(0\\,min(ih-oh\\,{cy}-oh/2))").as_bytes());
    if do_sharpen {
        filter.push(b',');
        filter.extend_from_slice(&cfg.sharpen);
    }

    let base = sh::basename(&video);
    say(&cat(&[b"vframe: pulling crop at ", ts_raw, b" from ", &base, b"\n"]))?;
    let what = cat(&[b"crop at ", ts_sec.as_bytes(), b"s in ", &base, b" (past end of video, or box larger than frame?)"]);
    let outpath = cat(&[&outdir, b"/", &crop_name]);
    let args = strs(&[b"-accurate_seek", b"-ss", ts_sec.as_bytes(), b"-i", &cat(&[b"file:", &video]), b"-frames:v", b"1", b"-vf", &filter, b"-q:v", &cfg.quality]);
    run_ffmpeg(&outpath, &what, &args)?;

    say(&cat(&[b"vframe: crop \xe2\x86\x92 ", &outdir, b"/", &crop_name, b"\n"]))?;
    say(&cat(&[b"  box: ", &crop_w, b"x", &crop_h, format!(" centered on ({cx},{cy}), clamped to the frame edges\n").as_bytes()]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_help_text_is_the_expected_text() {
        assert!(HELP.starts_with("vframe \u{2014} video frame extraction tool\n\nUsage:\n"));
        // the text of the build without transcription is the first `n` lines in either build
        let n = include_str!("help.txt").lines().count();
        let base: String = HELP.lines().take(n).map(|l| format!("{l}\n")).collect();
        assert!(base.ends_with("  - Uses -accurate_seek for frame-honest timestamps\n"));
        assert_eq!(base, include_str!("help.txt"));
        #[cfg(not(has_transcribe))]
        assert_eq!(HELP.lines().count(), n);
        #[cfg(has_transcribe)]
        assert!(HELP.lines().skip(n).any(|l| l.starts_with("Transcription (speech to text")));
    }

    #[test]
    fn size_and_band_shapes() {
        assert_eq!(crop_size(b"400x300"), Some((b"400".to_vec(), b"300".to_vec())));
        assert_eq!(crop_size(b"1x1"), Some((b"1".to_vec(), b"1".to_vec())));
        assert_eq!(crop_size(b"99999x99999").is_some(), true);
        for bad in ["0x5", "5x0", "05x5", "100000x1", "5x", "x5", "5", "5x5x5", "5X5", ""] {
            assert_eq!(crop_size(bad.as_bytes()), None, "{bad:?}");
        }
        assert_eq!(band_ratio(b"20:60:20"), Some((20, 60, 20)));
        assert_eq!(band_ratio(b"020:060:020"), Some((20, 60, 20)));
        assert_eq!(band_ratio(b"1000:1:1"), None);
        assert_eq!(band_ratio(b"20:60"), None);
        assert_eq!(band_ratio(b"a:b:c"), None);
    }

    #[test]
    fn output_directory_names() {
        let d = |root: &str, video: &str, ts: &str| safe_outdir(root.as_bytes(), video.as_bytes(), ts).map(|b| String::from_utf8(b).unwrap());
        assert_eq!(d("out", "./a/final.mp4", "1.000"), Ok("./out/final/1.000".to_string()));
        assert_eq!(d("/o/", "/a/final.mp4", "1.000"), Ok("/o/final/1.000".to_string()));
        assert_eq!(d("/o///", "/a/final.mp4", "5.250"), Ok("/o/final/5.250".to_string()));
        assert_eq!(d("/", "/a/final.tar.gz", "1.000"), Ok("//final.tar/1.000".to_string()));
        assert_eq!(d("o", "./noext", "1.000"), Ok("./o/noext/1.000".to_string()));
        assert_eq!(d("o", "./trail.", "1.000"), Ok("./o/trail/1.000".to_string()));
        assert_eq!(d("./a:b", "./v.mp4", "1.000"), Ok("././a:b/v/1.000".to_string()));
        for (root, video) in [("", "./v.mp4"), ("http://x", "./v.mp4"), ("o", "./.hidden.mp4"), ("o", "./..x.mp4"), ("o", "./.mp4"), ("o", "./a\nb.mp4"), ("o", "./a\u{7f}.mp4")] {
            assert_eq!(d(root, video, "1.000"), Err(1), "{root:?} {video:?}");
        }
        assert_eq!(d("o", "./v.mp4", "1.00"), Err(1));
        assert_eq!(d("o", "./v.mp4", "+inf"), Err(1));
    }
}
