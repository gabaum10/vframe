//! The arithmetic a shell implementation would hand to awk, reproduced as gawk 5.4 computes it: numeric strings, `printf
//! "%.3f"`, `printf "%d"` and the non-finite spellings gawk gives.
//!
//! Rust's `{:.3}` is the exact decimal expansion of the double rounded half to even, which is what
//! glibc's printf (and so gawk) prints; `str::parse::<f64>` is correctly rounded like `strtod`.

/// The value awk gives a numeric string (a `-v` assignment or a `string + 0`). gawk reads only the
/// signed spellings `+inf`, `-inf`, `+nan`, `-nan` as special values, which is what `fmt3` writes.
pub fn num(s: &str) -> f64 {
    match s {
        "+inf" => f64::INFINITY,
        "-inf" => f64::NEG_INFINITY,
        "+nan" => f64::NAN,
        "-nan" => -f64::NAN,
        _ => s.parse::<f64>().unwrap_or(0.0),
    }
}

fn non_finite(x: f64) -> Option<&'static str> {
    if x.is_nan() {
        Some(if x.is_sign_negative() { "-nan" } else { "+nan" })
    } else if x.is_infinite() {
        Some(if x < 0.0 { "-inf" } else { "+inf" })
    } else {
        None
    }
}

/// `printf "%.3f", x`
pub fn fmt3(x: f64) -> String {
    match non_finite(x) {
        Some(s) => s.to_string(),
        None => format!("{x:.3}"),
    }
}

/// `printf "%d", x` for a double: the integer part, or (beyond 64 bits) every digit of the value.
pub fn fmt_d(x: f64) -> String {
    if let Some(s) = non_finite(x) {
        return s.to_string();
    }
    let t = x.trunc();
    if t.abs() < 9.223372036854775807e18 {
        format!("{}", t as i64)
    } else {
        format!("{t:.0}")
    }
}

/// `sprintf("%.3f", x) + 0`: the loop's own rounding of a time to millisecond precision.
pub fn round3(x: f64) -> f64 {
    num(&fmt3(x))
}

/// Seconds from `S`, `M:S` or `H:M:S` (`S` may carry a fraction), as `ts_to_seconds` computes them
/// in awk doubles, formatted with three decimals. `None` when the text is not a timestamp.
pub fn ts_to_seconds(ts: &[u8]) -> Option<String> {
    let parts: Vec<&[u8]> = ts.split(|&c| c == b':').collect();
    let int = |p: &[u8]| !p.is_empty() && p.iter().all(u8::is_ascii_digit);
    let dec = |p: &[u8]| {
        let (a, b) = match p.iter().position(|&c| c == b'.') {
            Some(i) => (&p[..i], Some(&p[i + 1..])),
            None => (p, None),
        };
        int(a) && b.map_or(true, int)
    };
    let f = |p: &[u8]| num(std::str::from_utf8(p).unwrap_or("0"));
    match parts.as_slice() {
        [s] if dec(s) => Some(fmt3(f(s))),
        [m, s] if int(m) && dec(s) => Some(fmt3(f(m) * 60.0 + f(s))),
        [h, m, s] if int(h) && int(m) && dec(s) => Some(fmt3(f(h) * 3600.0 + f(m) * 60.0 + f(s))),
        _ => None,
    }
}

/// How many frames the `frames` loop would pull, by the loop's own arithmetic,
/// stopping once it passes `max`. `Some(count)` is the number to report for a pull that is over the
/// limit, `None` a pull that fits.
pub fn over_limit(start: &str, end: &str, step: &str, max: &str) -> Option<String> {
    let (s, e, step, max) = (num(start), num(end), num(step), num(max));
    let mut t = s;
    let mut n = 0.0f64;
    while t <= e {
        n += 1.0;
        if n > max {
            // int((e - s) / step + 1e-9) + 1, forced above max
            let mut c = ((e - s) / step + 1e-9).trunc() + 1.0;
            if c <= max {
                c = max + 1.0;
            }
            return Some(fmt_d(c));
        }
        t = round3(t + step);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    // Expected values come from gawk 5.4.1 (`awk 'BEGIN { printf "%.3f", ... }'`).
    #[test]
    fn three_decimals_match_gawk_on_ties_and_big_values() {
        // exactly representable ties: round half to even, as glibc does
        for (x, want) in [(0.0625, "0.062"), (0.1875, "0.188"), (0.3125, "0.312"), (0.4375, "0.438"), (2.0005, "2.001"), (0.0005, "0.001"), (1.5, "1.500"), (0.0, "0.000")] {
            assert_eq!(fmt3(x), want, "{x}");
        }
        assert_eq!(fmt3(1e300), "1000000000000000052504760255204420248704468581108159154915854115511802457988908195786371375080447864043704443832883878176942523235360430575644792184786706982848387200926575803737830233794788090059368953234970799945081119038967640880074652742780142494579258788820056842838115669472196386865459400540160.000");
        assert_eq!(fmt3(f64::INFINITY), "+inf");
        assert_eq!(fmt3(f64::NEG_INFINITY), "-inf");
    }

    #[test]
    fn d_format_is_gawks() {
        assert_eq!(fmt_d(1e30), "1000000000000000019884624838656");
        assert_eq!(fmt_d(3600001.0), "3600001");
        assert_eq!(fmt_d(3.999999), "3");
        assert_eq!(fmt_d(f64::INFINITY), "+inf");
        assert_eq!(fmt_d(f64::NEG_INFINITY), "-inf");
    }

    #[test]
    fn timestamps_normalize_like_awk() {
        for (ts, want) in [("5", "5.000"), ("0:05", "5.000"), ("5.000", "5.000"), ("1:23", "83.000"), ("1:02:33", "3753.000"), ("12:04", "724.000"), ("0.1", "0.100"), ("1:00:00.25", "3600.250"), ("007", "7.000"), ("99999999999999999999", "100000000000000000000.000")] {
            assert_eq!(ts_to_seconds(ts.as_bytes()).as_deref(), Some(want), "{ts}");
        }
        for bad in ["", ".5", "5.", "1:", ":5", "1:2:3:4", "1.5:30", "-1", "1e3", "a", " 1", "1 ", "1:2.5:3", "0x10"] {
            assert_eq!(ts_to_seconds(bad.as_bytes()), None, "{bad:?}");
        }
        assert_eq!(ts_to_seconds("9".repeat(400).as_bytes()).as_deref(), Some("+inf"));
    }

    #[test]
    fn the_frame_count_uses_the_loops_own_rounding() {
        // 0 .. 2.9 step 0.5 is six frames: a cap of 6 passes, 5 does not (and reports 6)
        assert_eq!(over_limit("0.000", "2.900", "0.5", "6"), None);
        assert_eq!(over_limit("0.000", "2.900", "0.5", "5").as_deref(), Some("6"));
        assert_eq!(over_limit("0.000", "3600.000", "0.001", "3000").as_deref(), Some("3600001"));
        assert_eq!(over_limit("0.000", "1500.000", "1", "1500").as_deref(), Some("1501"));
        assert_eq!(over_limit("0.000", "720.000", "0.5", "1440").as_deref(), Some("1441"));
        // an end that is infinite is over any cap, and says so the way awk does
        assert_eq!(over_limit("0.000", "+inf", "1", "3000").as_deref(), Some("+inf"));
    }
}
