//! The one speech model `vframe model install` will fetch.
//!
//! Everything about the approved model is in this file: change the four constants together, and
//! nothing else. The hash must be the publisher's own checksum for exactly the file at the URL.
//!
//! The approved model is whisper's multilingual `small`, quantized to q8_0 (about 264 MB). It
//! detects the spoken language and transcribes in many languages, English included; whisper's
//! English-only `.en` models do neither, and vframe says so when one is used.

/// The file name the model is installed under, inside the per-user model directory.
pub const MODEL_FILE: &str = "ggml-small-q8_0.bin";

/// Where `vframe model install` fetches it from. Must be an `https` URL.
pub const MODEL_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small-q8_0.bin";

/// The model's SHA-256, lower-case hex, from the publisher's own listing of the file.
pub const MODEL_SHA256: &str = "49c8fb02b65e6049d5fa6c04f81f53b867b5ec9540406812c643f177317f779f";

/// The model's exact size in bytes. A download is refused if it is longer than this.
pub const MODEL_BYTES: u64 = 264_464_607;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_docs_name_this_model_exactly() {
        let readme = include_str!("../../docs/transcription.md");
        for (what, v) in [("file", MODEL_FILE), ("address", MODEL_URL), ("sha256", MODEL_SHA256)] {
            assert!(readme.contains(&format!("`{v}`")), "docs/transcription.md does not carry the approved model's {what} ({v}): update it with approved.rs");
        }
    }

    #[test]
    fn the_constants_are_well_formed() {
        assert!(MODEL_URL.starts_with("https://"));
        assert!(MODEL_URL.ends_with(MODEL_FILE));
        assert_eq!(MODEL_SHA256.len(), 64);
        assert!(MODEL_SHA256.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)));
        assert!(MODEL_BYTES > 0);
        assert!(!MODEL_FILE.contains('/') && !MODEL_FILE.starts_with('.'));
    }
}
