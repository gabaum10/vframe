//! The file operations a shell implementation leaves to `mkdir -p`, `rm -f`, `rmdir` and `ls -A`, with the
//! errors those programs print (their text, in the C-locale form or the UTF-8 form the environment
//! names) and the exit status they give a `set -e` script.

use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::errno::strerror;
use crate::sh::{coreutils_quote, shell_escape_quote, utf8_locale, B};

fn os(p: &[u8]) -> &Path {
    Path::new(std::ffi::OsStr::from_bytes(p))
}

fn errno_text(e: &io::Error) -> String {
    match e.raw_os_error() {
        Some(n) => strerror(n),
        None => e.to_string(),
    }
}

/// A failed coreutils command: the line it prints and the status it exits with.
#[derive(Debug)]
pub struct ToolError {
    pub line: B,
    pub status: i32,
}

fn tool_error(tool: &str, what: &str, name: &[u8], e: &io::Error, status: i32) -> ToolError {
    let mut line = format!("{tool}: {what} ").into_bytes();
    // mkdir quotes in the locale's style; ls and rm use the shell-escape style
    let quoted = if tool == "mkdir" { coreutils_quote(name, utf8_locale()) } else { shell_escape_quote(name, utf8_locale()) };
    line.extend_from_slice(&quoted);
    line.extend_from_slice(format!(": {}", errno_text(e)).as_bytes());
    ToolError { line, status }
}

/// `mkdir -p -- path`. On failure the error names the component `mkdir` would name: the one it
/// could not create, or the existing directory it could not enter.
pub fn mkdir_p(path: &[u8]) -> Result<(), ToolError> {
    let mut ends: Vec<usize> = Vec::new();
    let mut i = 0;
    while i < path.len() {
        while i < path.len() && path[i] == b'/' {
            i += 1;
        }
        if i >= path.len() {
            break;
        }
        while i < path.len() && path[i] != b'/' {
            i += 1;
        }
        ends.push(i);
    }
    for (k, &end) in ends.iter().enumerate() {
        let last = k + 1 == ends.len();
        let prefix = &path[..end];
        let shown = if last { path } else { prefix };
        match fs::metadata(os(prefix)) {
            Ok(m) if m.is_dir() => {
                if !last {
                    let probe = [prefix, b"/."].concat();
                    if let Err(e) = fs::metadata(os(&probe)) {
                        return Err(tool_error("mkdir", "cannot create directory", prefix, &e, 1));
                    }
                }
            }
            Ok(_) => {
                let e = io::Error::from_raw_os_error(if last { 17 } else { 20 });
                return Err(tool_error("mkdir", "cannot create directory", shown, &e, 1));
            }
            Err(_) => match fs::create_dir(os(prefix)) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && fs::metadata(os(prefix)).map_or(false, |m| m.is_dir()) => {}
                Err(e) => return Err(tool_error("mkdir", "cannot create directory", shown, &e, 1)),
            },
        }
    }
    Ok(())
}

/// `rm -f -- path`: a missing file (or a missing directory above it) is fine, anything else is not.
pub fn rm_f(path: &[u8]) -> Result<(), ToolError> {
    match fs::remove_file(os(path)) {
        Ok(()) => Ok(()),
        Err(e) if matches!(e.raw_os_error(), Some(2) | Some(20)) => Ok(()),
        Err(e) => Err(tool_error("rm", "cannot remove", path, &e, 1)),
    }
}

/// `rmdir -- path 2>/dev/null || true`
pub fn rmdir_quiet(path: &[u8]) {
    let _ = fs::remove_dir(os(path));
}

/// Whether `ls -A -- dir` would print anything a command substitution keeps: its output is the
/// names, newline-separated, and the substitution drops trailing newlines.
pub fn ls_a_has_output(dir: &[u8]) -> Result<bool, ToolError> {
    let rd = fs::read_dir(os(dir)).map_err(|e| tool_error("ls", "cannot open directory", dir, &e, 2))?;
    let mut out: B = Vec::new();
    for ent in rd.flatten() {
        out.extend_from_slice(ent.file_name().as_bytes());
        out.push(b'\n');
    }
    Ok(!crate::sh::strip_nl(out).is_empty())
}

pub fn is_regular_file(p: &[u8]) -> bool {
    fs::metadata(os(p)).map_or(false, |m| m.is_file())
}

pub fn exists(p: &[u8]) -> bool {
    fs::metadata(os(p)).is_ok()
}

/// `[[ -s path ]]`
pub fn non_empty(p: &[u8]) -> bool {
    fs::metadata(os(p)).map_or(false, |m| m.len() > 0)
}

pub fn path_of(p: &[u8]) -> &Path {
    os(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("vframe-fsx-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }
    fn b(p: &Path) -> B {
        p.as_os_str().as_bytes().to_vec()
    }
    fn msg(e: ToolError) -> String {
        String::from_utf8_lossy(&e.line).into_owned()
    }

    #[test]
    fn mkdir_p_makes_parents_and_tolerates_what_exists() {
        let d = tmp("mk");
        let deep = d.join("a/b/c");
        assert!(mkdir_p(&b(&deep)).is_ok());
        assert!(deep.is_dir());
        assert!(mkdir_p(&b(&deep)).is_ok());
        assert!(mkdir_p(&[b(&deep), b"/".to_vec()].concat()).is_ok());
        assert!(mkdir_p(b"").is_ok());
        let link = d.join("link");
        std::os::unix::fs::symlink(&deep, &link).unwrap();
        assert!(mkdir_p(&b(&link)).is_ok());
    }

    // The wording is what GNU `mkdir -p` printed for the same paths (LC_ALL=C).
    #[test]
    fn mkdir_p_errors_name_what_mkdir_names() {
        let d = tmp("mkerr");
        let f = d.join("file");
        fs::write(&f, b"").unwrap();
        let name = b(&f);
        let q = |s: &[u8]| String::from_utf8_lossy(&coreutils_quote(s, utf8_locale())).into_owned();
        assert_eq!(msg(mkdir_p(&[name.clone(), b"/a/b".to_vec()].concat()).unwrap_err()), format!("mkdir: cannot create directory {}: Not a directory", q(&name)));
        assert_eq!(msg(mkdir_p(&name).unwrap_err()), format!("mkdir: cannot create directory {}: File exists", q(&name)));
        let with_slash = [name.clone(), b"/".to_vec()].concat();
        assert_eq!(msg(mkdir_p(&with_slash).unwrap_err()), format!("mkdir: cannot create directory {}: File exists", q(&with_slash)));
        let dangling = d.join("dangling");
        std::os::unix::fs::symlink(d.join("nowhere"), &dangling).unwrap();
        assert_eq!(msg(mkdir_p(&b(&dangling)).unwrap_err()), format!("mkdir: cannot create directory {}: File exists", q(&b(&dangling))));
    }

    #[test]
    fn rm_f_ignores_the_missing_and_names_the_rest() {
        let d = tmp("rm");
        assert!(rm_f(&b(&d.join("nope"))).is_ok());
        let f = d.join("f");
        fs::write(&f, b"x").unwrap();
        assert!(rm_f(&b(&f.join("under"))).is_ok());
        assert!(rm_f(&b(&f)).is_ok() && !f.exists());
        let sub = d.join("sub");
        fs::create_dir(&sub).unwrap();
        let e = rm_f(&b(&sub)).unwrap_err();
        assert_eq!(e.status, 1);
        // unlink(2) on a directory says EISDIR on Linux; other systems word it differently
        #[cfg(target_os = "linux")]
        assert!(msg(e).ends_with(": Is a directory"));
        #[cfg(not(target_os = "linux"))]
        let _ = msg(e);
    }

    #[test]
    fn ls_sees_content_the_way_a_command_substitution_does() {
        let d = tmp("ls");
        assert!(!ls_a_has_output(&b(&d)).unwrap());
        fs::write(d.join(".hidden"), b"").unwrap();
        assert!(ls_a_has_output(&b(&d)).unwrap());
        let e = ls_a_has_output(&b(&d.join("missing"))).err().unwrap();
        assert_eq!(e.status, 2);
        assert!(msg(e).starts_with("ls: cannot open directory "));
        // a single entry named "\n" prints "\n\n", which the substitution turns into nothing
        let d2 = tmp("ls2");
        fs::write(d2.join("\n"), b"").unwrap();
        assert!(!ls_a_has_output(&b(&d2)).unwrap());
    }
}
