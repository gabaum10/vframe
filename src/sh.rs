//! The bits of bash, coreutils and the locale that the tool's messages and checks depend on:
//! `printf %q`, `[[:cntrl:]]`, `basename`, `$(...)` newline stripping, and the quoting `mkdir`, `ls`
//! and `rm` give a name in their errors.
//!
//! Bash decides "printable" and "control" with the locale's wide-character classes. Whether the
//! locale is a UTF-8 one is read from the environment the way `setlocale` would (`LC_ALL`, then
//! `LC_CTYPE`, then `LANG`); the character classes themselves are approximated (see the tests).
//! Everything here takes the flag as a parameter so it can be tested without touching the
//! environment.

use std::sync::OnceLock;

pub type B = Vec<u8>;

/// True when the locale the environment names is a UTF-8 one.
pub fn utf8_locale() -> bool {
    static U: OnceLock<bool> = OnceLock::new();
    *U.get_or_init(|| {
        for name in ["LC_ALL", "LC_CTYPE", "LANG"] {
            if let Some(v) = std::env::var_os(name) {
                if !v.is_empty() {
                    let v = v.to_string_lossy().to_ascii_lowercase();
                    return v.contains("utf-8") || v.contains("utf8");
                }
            }
        }
        false
    })
}

/// `$(...)`: command substitution drops every trailing newline.
pub fn strip_nl(mut v: B) -> B {
    while v.last() == Some(&b'\n') {
        v.pop();
    }
    v
}

/// `basename -- path` as a command substitution returns it.
pub fn basename(path: &[u8]) -> B {
    let mut end = path.len();
    while end > 1 && path[end - 1] == b'/' {
        end -= 1;
    }
    let p = &path[..end];
    let out = if p.iter().all(|&c| c == b'/') && !p.is_empty() {
        b"/".to_vec()
    } else {
        match p.iter().rposition(|&c| c == b'/') {
            Some(i) => p[i + 1..].to_vec(),
            None => p.to_vec(),
        }
    };
    strip_nl(out)
}

/// `dirname -- path`.
pub fn dirname(path: &[u8]) -> B {
    let mut end = path.len();
    while end > 1 && path[end - 1] == b'/' {
        end -= 1;
    }
    let p = &path[..end];
    match p.iter().rposition(|&c| c == b'/') {
        None => b".".to_vec(),
        Some(i) => {
            let mut d = i;
            while d > 0 && p[d - 1] == b'/' {
                d -= 1;
            }
            if d == 0 {
                b"/".to_vec()
            } else {
                p[..d].to_vec()
            }
        }
    }
}

/// The characters of `s` in UTF-8 mode: `Ok(char, len)` for a valid sequence, `Err(())` for a byte
/// that starts none.
fn next_char(s: &[u8]) -> Result<(char, usize), ()> {
    let n = match s[0] {
        0..=0x7f => 1,
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return Err(()),
    };
    if s.len() < n {
        return Err(());
    }
    match std::str::from_utf8(&s[..n]) {
        Ok(t) => Ok((t.chars().next().unwrap_or('\0'), n)),
        Err(_) => Err(()),
    }
}

/// `iswcntrl`: C0, DEL, C1, and the two Unicode line/paragraph separators.
fn wide_cntrl(c: char) -> bool {
    matches!(c as u32, 0..=0x1f | 0x7f..=0x9f | 0x2028 | 0x2029)
}

/// `iswprint`, approximated: every valid character that is not a control. (glibc also calls
/// unassigned code points unprintable; those are not told apart here.)
fn wide_print(c: char) -> bool {
    !wide_cntrl(c)
}

/// `[[ s == *[[:cntrl:]]* ]]`
pub fn has_cntrl(s: &[u8], utf8: bool) -> bool {
    if !utf8 {
        return s.iter().any(|&c| c < 0x20 || c == 0x7f);
    }
    let mut i = 0;
    while i < s.len() {
        match next_char(&s[i..]) {
            Ok((c, n)) => {
                if wide_cntrl(c) {
                    return true;
                }
                i += n;
            }
            Err(()) => i += 1,
        }
    }
    false
}

/// Bytes of `s` that bash's `printf %q` would write unquoted-as-is inside `$'...'`: the printable
/// characters. Returns the length of the printable unit at the start of `s`, or 0.
fn printable_unit(s: &[u8], utf8: bool) -> usize {
    if utf8 {
        match next_char(s) {
            Ok((c, n)) if (c as u32) >= 0x20 && wide_print(c) => n,
            _ => 0,
        }
    } else if (0x20..0x7f).contains(&s[0]) {
        1
    } else {
        0
    }
}

fn all_printable(s: &[u8], utf8: bool) -> bool {
    let mut i = 0;
    while i < s.len() {
        let n = printable_unit(&s[i..], utf8);
        if n == 0 {
            return false;
        }
        i += n;
    }
    true
}

/// `printf '%q' "$s"` (bash 5.3): `''` for empty, `$'...'` when any character is unprintable,
/// otherwise backslashes before the shell-special characters.
pub fn bash_q(s: &[u8], utf8: bool) -> B {
    if s.is_empty() {
        return b"''".to_vec();
    }
    let mut o = B::new();
    if !all_printable(s, utf8) {
        o.extend_from_slice(b"$'");
        let mut i = 0;
        while i < s.len() {
            let n = printable_unit(&s[i..], utf8);
            if n > 0 {
                let c = s[i];
                if n == 1 && (c == b'\\' || c == b'\'') {
                    o.push(b'\\');
                }
                o.extend_from_slice(&s[i..i + n]);
                i += n;
                continue;
            }
            let c = s[i];
            match c {
                7 => o.extend_from_slice(b"\\a"),
                8 => o.extend_from_slice(b"\\b"),
                9 => o.extend_from_slice(b"\\t"),
                10 => o.extend_from_slice(b"\\n"),
                11 => o.extend_from_slice(b"\\v"),
                12 => o.extend_from_slice(b"\\f"),
                13 => o.extend_from_slice(b"\\r"),
                27 => o.extend_from_slice(b"\\E"),
                _ => o.extend_from_slice(format!("\\{c:03o}").as_bytes()),
            }
            i += 1;
        }
        o.push(b'\'');
        return o;
    }
    for (i, &c) in s.iter().enumerate() {
        let special = matches!(c, b' ' | b'!' | b'"' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b',' | b';' | b'<' | b'>' | b'?' | b'[' | b'\\' | b']' | b'^' | b'`' | b'{' | b'|' | b'}')
            || (c == b'#' && i == 0)
            || (c == b'~' && (i == 0 || s[i - 1] == b':' || s[i - 1] == b'='));
        if special {
            o.push(b'\\');
        }
        o.push(c);
    }
    o
}

/// How coreutils writes a file name in an error message (`quote()` in the locale's quoting style):
/// single quotes in a C locale, curly quotes in a UTF-8 one, with C-style escapes inside.
pub fn coreutils_quote(s: &[u8], utf8: bool) -> B {
    let (l, r): (&[u8], &[u8]) = if utf8 { ("\u{2018}".as_bytes(), "\u{2019}".as_bytes()) } else { (b"'", b"'") };
    let mut o = l.to_vec();
    let mut i = 0;
    while i < s.len() {
        let n = printable_unit(&s[i..], utf8);
        if n > 0 {
            let c = s[i];
            if n == 1 && (c == b'\\' || (!utf8 && c == b'\'')) {
                o.push(b'\\');
            }
            o.extend_from_slice(&s[i..i + n]);
            i += n;
            continue;
        }
        match s[i] {
            7 => o.extend_from_slice(b"\\a"),
            8 => o.extend_from_slice(b"\\b"),
            9 => o.extend_from_slice(b"\\t"),
            10 => o.extend_from_slice(b"\\n"),
            11 => o.extend_from_slice(b"\\v"),
            12 => o.extend_from_slice(b"\\f"),
            13 => o.extend_from_slice(b"\\r"),
            c => o.extend_from_slice(format!("\\{c:03o}").as_bytes()),
        }
        i += 1;
    }
    o.extend_from_slice(r);
    o
}

/// How `ls` and `rm` write a file name in an error message (coreutils' shell-escape quoting):
/// `'name'`, `"it's"` for a name with an apostrophe, and a run of unprintable characters as
/// `$'\\303\\251'` between quoted pieces.
pub fn shell_escape_quote(s: &[u8], utf8: bool) -> B {
    let printable = |i: usize| printable_unit(&s[i..], utf8);
    let all_print = {
        let mut i = 0;
        let mut ok = true;
        while i < s.len() {
            let n = printable(i);
            if n == 0 {
                ok = false;
                break;
            }
            i += n;
        }
        ok
    };
    // Characters the shells treat specially (observed from `ls`): any of them keeps the single-quote
    // form; `#` and `~` count only after the first character.
    let special = |i: usize, c: u8| {
        matches!(c, b'!' | b'"' | b'$' | b'&' | b'(' | b')' | b'*' | b';' | b'<' | b'=' | b'>' | b'?' | b'[' | b'\\' | b'^' | b'`' | b'{' | b'|' | b'}') || (i > 0 && matches!(c, b'#' | b'~'))
    };
    if all_print && s.contains(&b'\'') && !s.iter().enumerate().any(|(i, &c)| special(i, c)) {
        return [&b"\""[..], s, b"\""].concat();
    }
    let mut o = B::from(&b"'"[..]);
    let (mut in_single, mut in_dollar) = (true, false);
    let mut i = 0;
    while i < s.len() {
        let n = printable(i);
        if n > 0 {
            if in_dollar {
                o.extend_from_slice(b"''");
                in_dollar = false;
                in_single = true;
            }
            if s[i] == b'\'' {
                o.extend_from_slice(b"'\\''");
            } else {
                o.extend_from_slice(&s[i..i + n]);
            }
            i += n;
            continue;
        }
        if in_single {
            o.push(b'\'');
            in_single = false;
        }
        if !in_dollar {
            o.extend_from_slice(b"$'");
            in_dollar = true;
        }
        match s[i] {
            7 => o.extend_from_slice(b"\\a"),
            8 => o.extend_from_slice(b"\\b"),
            9 => o.extend_from_slice(b"\\t"),
            10 => o.extend_from_slice(b"\\n"),
            11 => o.extend_from_slice(b"\\v"),
            12 => o.extend_from_slice(b"\\f"),
            13 => o.extend_from_slice(b"\\r"),
            c => o.extend_from_slice(format!("\\{c:03o}").as_bytes()),
        }
        i += 1;
    }
    if in_single || in_dollar {
        o.push(b'\'');
    }
    o
}

/// `^[A-Za-z][A-Za-z0-9+.-]*:` (a URL scheme at the start).
pub fn looks_like_url(s: &[u8]) -> bool {
    if !s.first().map_or(false, u8::is_ascii_alphabetic) {
        return false;
    }
    for &c in &s[1..] {
        if c == b':' {
            return true;
        }
        if !(c.is_ascii_alphanumeric() || matches!(c, b'+' | b'.' | b'-')) {
            return false;
        }
    }
    false
}

/// `^[0-9]{min,max}$`
pub fn digits_between(s: &[u8], min: usize, max: usize) -> bool {
    s.len() >= min && s.len() <= max && s.iter().all(u8::is_ascii_digit)
}

/// `^unsharp(=[A-Za-z0-9_.:=-]*)?$`
pub fn is_unsharp_filter(s: &[u8]) -> bool {
    match s.strip_prefix(b"unsharp") {
        None => false,
        Some([]) => true,
        Some([b'=', rest @ ..]) => rest.iter().all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b':' | b'=' | b'-')),
        Some(_) => false,
    }
}

/// `^([1-9]|[12][0-9]|3[01])$`
pub fn is_quality(s: &[u8]) -> bool {
    matches!(s, [b'1'..=b'9'] | [b'1' | b'2', b'0'..=b'9'] | [b'3', b'0' | b'1'])
}

/// `^[1-9][0-9]{0,8}$`
pub fn is_max_frames(s: &[u8]) -> bool {
    !s.is_empty() && s.len() <= 9 && (b'1'..=b'9').contains(&s[0]) && s.iter().all(u8::is_ascii_digit)
}

/// `^[0-9]+(\.[0-9]+)?$`
pub fn is_plain_decimal(s: &[u8]) -> bool {
    let int = |p: &[u8]| !p.is_empty() && p.iter().all(u8::is_ascii_digit);
    match s.iter().position(|&c| c == b'.') {
        None => int(s),
        Some(i) => int(&s[..i]) && int(&s[i + 1..]),
    }
}

/// `\.[0-9]{4,}` somewhere in `s`.
pub fn has_four_decimals(s: &[u8]) -> bool {
    s.iter().enumerate().any(|(i, &c)| c == b'.' && s[i + 1..].iter().take_while(|d| d.is_ascii_digit()).count() >= 4)
}

/// Decimal value of an all-digit string, wrapping like bash's 64-bit arithmetic.
pub fn dec_i64(s: &[u8]) -> i64 {
    s.iter().fold(0i64, |a, &c| a.wrapping_mul(10).wrapping_add(i64::from(c - b'0')))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(s: &str) -> String {
        String::from_utf8(bash_q(s.as_bytes(), false)).unwrap()
    }
    fn qb(s: &[u8], utf8: bool) -> String {
        String::from_utf8_lossy(&bash_q(s, utf8)).into_owned()
    }

    // Expected strings are what `printf %q` printed under bash 5.3.15 (LC_ALL=C and en_US.utf8).
    #[test]
    fn q_matches_bash_in_a_c_locale() {
        for (i, w) in [
            ("", "''"), ("abc", "abc"), ("a b", "a\\ b"), ("a\tb", "$'a\\tb'"), ("a\nb", "$'a\\nb'"), ("~x", "\\~x"), ("x~", "x~"),
            ("#x", "\\#x"), ("x#", "x#"), ("a\\b", "a\\\\b"), ("$x", "\\$x"), ("é", "$'\\303\\251'"), ("a'b", "a\\'b"), ("!", "\\!"),
            ("{a,b}", "\\{a\\,b\\}"), ("a=b", "a=b"), ("a:b", "a:b"), ("x%y", "x%y"), ("^x", "\\^x"), ("a-b", "a-b"), ("a.b", "a.b"),
            ("a@b", "a@b"), ("+x", "+x"), ("*", "\\*"), ("?", "\\?"), ("[a]", "\\[a\\]"), ("<>", "\\<\\>"), ("|&;", "\\|\\&\\;"),
            ("()", "\\(\\)"), ("`", "\\`"), ("\"", "\\\""), ("\u{1}", "$'\\001'"), ("\u{7f}", "$'\\177'"), ("a/b", "a/b"), ("a_b", "a_b"),
            ("a=~b", "a=\\~b"), ("a:~b", "a:\\~b"), ("~", "\\~"), ("~/x", "\\~/x"), ("a b~", "a\\ b~"), ("#", "\\#"), ("x # y", "x\\ #\\ y"),
            ("=~", "=\\~"), ("x\u{7}y", "$'x\\ay'"), ("x\u{8}y", "$'x\\by'"), ("x\u{b}y", "$'x\\vy'"), ("x\u{c}y", "$'x\\fy'"),
            ("x\ry", "$'x\\ry'"), ("x\u{1b}y", "$'x\\Ey'"), ("x\u{e}y", "$'x\\016y'"), ("\t\\ q", "$'\\t\\\\ q'"), ("\t'", "$'\\t\\''"),
            ("é\t$!", "$'\\303\\251\\t$!'"),
        ] {
            assert_eq!(q(i), w, "{i:?}");
        }
        assert_eq!(qb(b"x\xffy", false), "$'x\\377y'");
        assert_eq!(qb(b"a\xe2\x80\xa8b", false), "$'a\\342\\200\\250b'");
    }

    #[test]
    fn q_matches_bash_in_a_utf8_locale() {
        for (i, w) in [("é", "é"), ("日本", "日本"), ("é\t日", "$'é\\t日'"), ("\u{a0}", "\u{a0}"), ("x\u{ad}x", "x\u{ad}x"), ("\u{200b}", "\u{200b}"),
            ("\u{1F600}", "\u{1F600}"), ("\u{85}", "$'\\302\\205'"), ("\u{2028}", "$'\\342\\200\\250'"), ("\u{feff}", "\u{feff}"), ("a b é", "a\\ b\\ é")] {
            assert_eq!(qb(i.as_bytes(), true), w, "{i:?}");
        }
        assert_eq!(qb(b"\xff\t", true), "$'\\377\\t'");
        assert_eq!(qb("é".as_bytes(), true).as_bytes(), "é".as_bytes());
        assert_eq!(qb(b"\xc3\xa9\xff", true), "$'é\\377'");
    }

    #[test]
    fn cntrl_matches_bash() {
        for (s, c_locale, utf8) in [
            ("abc", false, false), ("a\nb", true, true), ("a\u{7f}b", true, true), ("a\u{85}b", false, true), ("a\u{2028}b", false, true),
            ("a\u{2029}b", false, true), ("a\u{ad}b", false, false), ("a\u{200b}b", false, false), ("a\u{80}b", false, true), ("a\u{9f}b", false, true),
            ("a\u{a0}b", false, false),
        ] {
            assert_eq!(has_cntrl(s.as_bytes(), false), c_locale, "C {s:?}");
            assert_eq!(has_cntrl(s.as_bytes(), true), utf8, "UTF-8 {s:?}");
        }
        assert!(!has_cntrl(b"a\xffb", true));
        assert!(!has_cntrl(b"a\x80b", false));
    }

    #[test]
    fn coreutils_names_are_quoted_like_the_tools_do() {
        let cq = |s: &[u8], u| String::from_utf8_lossy(&coreutils_quote(s, u)).into_owned();
        // from `mkdir -p` errors under LC_ALL=C and en_US.utf8
        assert_eq!(cq(b"sp ace", false), "'sp ace'");
        assert_eq!(cq(b"it's", false), "'it\\'s'");
        assert_eq!(cq(b"it's", true), "\u{2018}it's\u{2019}");
        assert_eq!(cq(b"a\nb", false), "'a\\nb'");
        assert_eq!(cq(b"t\tab", true), "\u{2018}t\\tab\u{2019}");
        assert_eq!(cq("é".as_bytes(), false), "'\\303\\251'");
        assert_eq!(cq("é".as_bytes(), true), "\u{2018}é\u{2019}");
        assert_eq!(cq(b"\xff", false), "'\\377'");
        assert_eq!(cq(b"back\\slash", false), "'back\\\\slash'");
    }

    // from `ls -A` and `rm -f` errors under LC_ALL=C and en_US.utf8
    #[test]
    fn ls_and_rm_names_are_quoted_like_the_tools_do() {
        let q = |s: &[u8], u| String::from_utf8_lossy(&shell_escape_quote(s, u)).into_owned();
        for (name, c_form, utf8_form) in [
            ("sp ace", "'sp ace'", "'sp ace'"), ("it's", "\"it's\"", "\"it's\""), ("a\nb", "'a'$'\\n''b'", "'a'$'\\n''b'"), ("t\tab", "'t'$'\\t''ab'", "'t'$'\\t''ab'"),
            ("\u{e9}", "''$'\\303\\251'", "'\u{e9}'"), ("back\\slash", "'back\\slash'", "'back\\slash'"), ("$x", "'$x'", "'$x'"), ("a\"b", "'a\"b'", "'a\"b'"),
            ("~h", "'~h'", "'~h'"), ("ok", "'ok'", "'ok'"), ("x\u{85}y", "'x'$'\\302\\205''y'", "'x'$'\\302\\205''y'"),
        ] {
            assert_eq!(q(name.as_bytes(), false), c_form, "C {name:?}");
            assert_eq!(q(name.as_bytes(), true), utf8_form, "UTF-8 {name:?}");
        }
        assert_eq!(q(b"\xff", false), "''$'\\377'");
        assert_eq!(q(b"\xff", true), "''$'\\377'");
        // an apostrophe: double quotes when nothing else is special, otherwise '\''
        for (name, want) in [
            ("it's x", "\"it's x\""), ("./it's out/;x", "'./it'\\''s out/;x'"), ("a/it's.", "\"a/it's.\""), ("it's;", "'it'\\''s;'"), ("it's$", "'it'\\''s$'"),
            ("it's~", "'it'\\''s~'"), ("~it's", "\"~it's\""), ("#it's", "\"#it's\""), ("it's#", "'it'\\''s#'"), ("it's]", "\"it's]\""), ("it's%+@:,-", "\"it's%+@:,-\""),
            ("{it's", "'{it'\\''s'"), ("it's?", "'it'\\''s?'"), ("it's\\", "'it'\\''s\\'"), ("it'\"s", "'it'\\''\"s'"),
        ] {
            assert_eq!(q(name.as_bytes(), false), want, "{name:?}");
        }
        assert_eq!(q("it's \u{e9}".as_bytes(), false), "'it'\\''s '$'\\303\\251'");
        assert_eq!(q(b"it's\ttab", false), "'it'\\''s'$'\\t''tab'");
    }

    #[test]
    fn names_split_like_gnu_basename_and_dirname() {
        for (p, b, d) in [("./x.mp4", "x.mp4", "."), ("/a/b/c", "c", "/a/b"), ("a/b/", "b", "a"), ("x", "x", "."), ("/", "/", "/"), ("//", "/", "/"), ("/x", "x", "/"), ("a//b", "b", "a"), ("a/b\n", "b", "a")] {
            assert_eq!(String::from_utf8(basename(p.as_bytes())).unwrap(), b.to_string(), "basename {p:?}");
            if !p.ends_with('\n') {
                assert_eq!(String::from_utf8(dirname(p.as_bytes())).unwrap(), d.to_string(), "dirname {p:?}");
            }
        }
    }

    #[test]
    fn the_regex_shapes() {
        assert!(looks_like_url(b"http://x") && looks_like_url(b"a:b") && looks_like_url(b"a+b.c-d:") && looks_like_url(b"out:x"));
        assert!(!looks_like_url(b"/a:b") && !looks_like_url(b"./a:b") && !looks_like_url(b"a/b:c") && !looks_like_url(b"1a:") && !looks_like_url(b"abc") && !looks_like_url(b":x"));
        assert!(is_unsharp_filter(b"unsharp") && is_unsharp_filter(b"unsharp=5:5:1.0:5:5:0.5") && is_unsharp_filter(b"unsharp="));
        assert!(!is_unsharp_filter(b"unsharp=5;x") && !is_unsharp_filter(b"unsharpx") && !is_unsharp_filter(b"scale=1:1,unsharp") && !is_unsharp_filter(b"unsharp=a b"));
        for q in ["1", "3", "9", "10", "29", "30", "31"] {
            assert!(is_quality(q.as_bytes()), "{q}");
        }
        for q in ["0", "32", "00", "", "01", "100", "-1", "a"] {
            assert!(!is_quality(q.as_bytes()), "{q}");
        }
        assert!(is_max_frames(b"1") && is_max_frames(b"999999999") && !is_max_frames(b"1000000000") && !is_max_frames(b"0") && !is_max_frames(b"01") && !is_max_frames(b""));
        assert!(is_plain_decimal(b"0") && is_plain_decimal(b"0.5") && !is_plain_decimal(b".5") && !is_plain_decimal(b"5.") && !is_plain_decimal(b"1e3") && !is_plain_decimal(b""));
        assert!(has_four_decimals(b"0.1234") && !has_four_decimals(b"0.123") && has_four_decimals(b"1.00001"));
        assert!(digits_between(b"123", 1, 3) && !digits_between(b"1234", 1, 3) && !digits_between(b"", 1, 3) && !digits_between(b"1a", 1, 3));
        assert_eq!(dec_i64(b"007"), 7);
    }
}
