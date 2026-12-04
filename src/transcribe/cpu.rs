//! The CPU check that runs before the speech engine is used for the first time.
//!
//! The engine's compute code is built for x86-64 with SSE4.2, AVX, F16C, FMA, AVX2 and BMI2 (about
//! Intel Haswell, 2013, or AMD Excavator, 2015, and later). The rest of the program is built for
//! the plain x86-64 baseline, so the frame commands run on any x86-64 CPU. This module is the line
//! between them: the engine is not touched until [`missing`] returns an empty list.

/// The features the engine's compute code needs on x86-64, as `std` names them.
pub const REQUIRED: [&str; 6] = ["sse4.2", "avx", "f16c", "fma", "avx2", "bmi2"];

/// The required features that `has` does not report.
pub fn missing_with(has: impl Fn(&str) -> bool) -> Vec<&'static str> {
    REQUIRED.iter().copied().filter(|f| !has(f)).collect()
}

/// The required features this CPU lacks. Always empty off x86-64 (Apple Silicon has what the engine
/// needs).
#[cfg(target_arch = "x86_64")]
pub fn missing() -> Vec<&'static str> {
    missing_with(|f| match f {
        "sse4.2" => is_x86_feature_detected!("sse4.2"),
        "avx" => is_x86_feature_detected!("avx"),
        "f16c" => is_x86_feature_detected!("f16c"),
        "fma" => is_x86_feature_detected!("fma"),
        "avx2" => is_x86_feature_detected!("avx2"),
        "bmi2" => is_x86_feature_detected!("bmi2"),
        _ => false,
    })
}

#[cfg(not(target_arch = "x86_64"))]
pub fn missing() -> Vec<&'static str> {
    Vec::new()
}

/// The refusal for a CPU that lacks `missing` features.
pub fn refusal(missing: &[&str]) -> String {
    format!(
        "this CPU cannot run the speech engine: it lacks {}\n  Transcription needs an x86-64 CPU with AVX2, FMA, F16C and BMI2 (Intel Haswell, 2013, or AMD Excavator, 2015, and newer).\n  Nothing was written. The frame commands do not need these features and still work here.",
        missing.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cpu_with_everything_lacks_nothing() {
        assert!(missing_with(|_| true).is_empty());
    }

    #[test]
    fn missing_features_are_named_in_order() {
        let none_of_avx = missing_with(|f| !matches!(f, "avx" | "avx2" | "fma"));
        assert_eq!(none_of_avx, vec!["avx", "fma", "avx2"]);
        assert_eq!(missing_with(|_| false).len(), REQUIRED.len());
    }

    #[test]
    fn the_refusal_names_each_missing_feature() {
        let r = refusal(&["avx2", "bmi2"]);
        assert!(r.contains("lacks avx2, bmi2"), "{r}");
        assert!(r.contains("frame commands"), "{r}");
    }
}
