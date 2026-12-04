//! The external engine: the `whisper-cli` program from whisper.cpp, run as a subprocess (cargo
//! feature `transcribe-external`).
//!
//! The audio goes to its standard input as a WAV stream (16 kHz mono 16-bit), so no audio file is
//! written. The result comes back on its standard output as SRT, which is parsed into segments.
//! Checked against whisper.cpp 1.9.5; other versions are not claimed.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use super::backend::{Failure, Heard, Options, Raw, Transcriber};

pub struct External {
    program: String,
}

impl External {
    /// `VFRAME_WHISPER_CLI` if set and non-empty, else `whisper-cli` from `PATH`.
    pub fn from_env() -> External {
        External::new(std::env::var("VFRAME_WHISPER_CLI").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "whisper-cli".to_string()))
    }

    pub fn new(program: String) -> External {
        External { program }
    }

    fn missing_message(&self) -> String {
        format!(
            "{} was not found. This build of vframe runs whisper.cpp's whisper-cli program to transcribe.\n  macOS:                          brew install whisper-cpp\n  Debian, Ubuntu (no package):    build it once (needs about 5 minutes):\n      sudo apt-get install -y build-essential cmake curl\n      curl -fsSL https://github.com/ggml-org/whisper.cpp/archive/refs/tags/v1.9.6.tar.gz | tar xz\n      cmake -S whisper.cpp-1.9.6 -B whisper-build -DCMAKE_BUILD_TYPE=Release && cmake --build whisper-build -j --target whisper-cli\n      install -m 755 whisper-build/bin/whisper-cli ~/.local/bin/\n  or point VFRAME_WHISPER_CLI at a whisper-cli you already have.",
            self.program
        )
    }

    fn unusable_message(&self, why: &str) -> String {
        format!("{} is not a usable whisper-cli: {why}\n  vframe needs whisper.cpp's whisper-cli, version 1.9 or newer (it must accept --model, --output-srt and audio on standard input).\n  Install a current one, or point VFRAME_WHISPER_CLI at it.", self.program)
    }
}

/// A 44-byte WAV header for `n` 16-bit mono 16 kHz samples, followed by the samples.
pub fn wav_bytes(samples: &[f32]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut v = Vec::with_capacity(44 + samples.len() * 2);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes()); // PCM
    v.extend_from_slice(&1u16.to_le_bytes()); // mono
    v.extend_from_slice(&16_000u32.to_le_bytes());
    v.extend_from_slice(&32_000u32.to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        let q = (s * 32768.0).round().clamp(-32768.0, 32767.0) as i16;
        v.extend_from_slice(&q.to_le_bytes());
    }
    v
}

/// `HH:MM:SS,mmm` as centiseconds.
fn srt_cs(t: &str) -> Option<i64> {
    let (hms, ms) = t.trim().split_once(',')?;
    let mut it = hms.split(':');
    let (h, m, s): (i64, i64, i64) = (it.next()?.parse().ok()?, it.next()?.parse().ok()?, it.next()?.parse().ok()?);
    if it.next().is_some() || ms.len() != 3 {
        return None;
    }
    let ms: i64 = ms.parse().ok()?;
    Some(((h * 3600 + m * 60 + s) * 1000 + ms) / 10)
}

/// Parse SubRip text into segments. Anything that is not a well-formed block is skipped.
pub fn parse_srt(text: &str) -> Vec<Raw> {
    let mut out = Vec::new();
    let norm = text.replace("\r\n", "\n");
    for block in norm.split("\n\n") {
        let mut lines = block.trim_matches('\n').lines();
        let first = lines.next().unwrap_or("");
        // the counter line may be absent in a block that starts with the times
        let times = if first.contains("-->") { first } else { lines.next().unwrap_or("") };
        let Some((a, b)) = times.split_once("-->") else { continue };
        let (Some(t0), Some(t1)) = (srt_cs(a), srt_cs(b)) else { continue };
        let body: Vec<&str> = lines.collect();
        out.push(Raw { t0_cs: t0, t1_cs: t1, text: body.join(" "), no_speech: 0.0 });
    }
    out
}

/// The last few lines of a program's error output, for a message.
fn tail(s: &str) -> String {
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    let from = lines.len().saturating_sub(4);
    lines[from..].join("\n    ")
}

impl Transcriber for External {
    fn name(&self) -> &'static str {
        "whisper-cli"
    }

    fn check(&self) -> Result<(), String> {
        let out = match Command::new(&self.program).arg("--help").stdin(Stdio::null()).output() {
            Ok(o) => o,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(self.missing_message()),
            Err(e) => return Err(self.unusable_message(&format!("it could not be run ({e})"))),
        };
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if text.contains("--output-srt") && text.contains("--model") {
            Ok(())
        } else {
            Err(self.unusable_message("its --help does not describe whisper-cli's options (too old, or a different program)"))
        }
    }

    fn transcribe(&mut self, model: &Path, samples: &[f32], opts: &Options) -> Result<Vec<Raw>, Failure> {
        // whisper-cli does not say which language it heard, so there is nothing to check
        let language = (opts.judge)(&Heard::Unknown).map_err(Failure::Refused)?;
        let mut child = Command::new(&self.program)
            .args(["-np", "-osrt", "-t"])
            .arg(opts.threads.to_string())
            .arg("-l")
            .arg(language.as_deref().unwrap_or("auto"))
            .arg("-m")
            .arg(model)
            .args(["-f", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| Failure::Run(format!("cannot run {}: {e}", self.program)))?;
        let wav = wav_bytes(samples);
        let mut stdin = child.stdin.take().expect("piped stdin");
        let mut stderr = child.stderr.take().expect("piped stderr");
        // feed the audio and drain stderr on their own threads, so no pipe fills while another is read
        let writer = std::thread::spawn(move || {
            // the program may exit early (a bad model); the exit status says so, not this write
            let _ = stdin.write_all(&wav);
        });
        let err_reader = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = stderr.read_to_string(&mut s);
            s
        });
        let mut out = String::new();
        let read = child.stdout.take().expect("piped stdout").read_to_string(&mut out);
        let status = child.wait();
        let _ = writer.join();
        let err_text = err_reader.join().unwrap_or_default();
        if let Err(e) = read {
            return Err(Failure::Run(format!("cannot read the output of {}: {e}", self.program)));
        }
        match status {
            Ok(st) if st.success() => Ok(parse_srt(&out)),
            Ok(st) => Err(Failure::Run(format!("{} exited with {st}\n    {}\n  (a corrupt, cut-short or non-whisper.cpp model file fails this way too)", self.program, tail(&err_text)))),
            Err(e) => Err(Failure::Run(format!("cannot wait for {}: {e}", self.program))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srt_parses_into_centiseconds() {
        let srt = "1\n00:00:00,000 --> 00:00:05,600\n The quick brown fox.\n\n2\n01:02:03,450 --> 01:02:04,000\n Two\n lines.\n\n";
        let segs = parse_srt(srt);
        assert_eq!(segs, vec![Raw { t0_cs: 0, t1_cs: 560, text: " The quick brown fox.".into(), no_speech: 0.0 }, Raw { t0_cs: 372_345, t1_cs: 372_400, text: " Two  lines.".into(), no_speech: 0.0 }]);
        assert!(parse_srt("").is_empty());
        assert!(parse_srt("garbage\n\nmore garbage\n").is_empty());
        assert_eq!(parse_srt("1\r\n00:00:01,000 --> 00:00:02,000\r\nHi\r\n\r\n").len(), 1);
    }

    #[test]
    fn the_wav_stream_has_a_correct_header() {
        let w = wav_bytes(&[0.0, 0.5, -1.0, 1.0]);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(&w[8..16], b"WAVEfmt ");
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()), 36 + 8);
        assert_eq!(u32::from_le_bytes(w[24..28].try_into().unwrap()), 16_000);
        assert_eq!(&w[36..40], b"data");
        assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()), 8);
        assert_eq!(w.len(), 44 + 8);
        let s: Vec<i16> = w[44..].chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(s, vec![0, 16384, -32768, 32767]);
    }

    #[test]
    fn a_missing_program_names_the_install_commands() {
        let e = External::new("vframe-no-such-whisper-cli".into());
        let msg = e.check().unwrap_err();
        assert!(msg.contains("was not found") && msg.contains("brew install whisper-cpp") && msg.contains("cmake") && msg.contains("VFRAME_WHISPER_CLI"), "{msg}");
    }
}
