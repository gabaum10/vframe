//! Decoding the audio of a video span for the engine: `ffmpeg` writes 16 kHz mono 16-bit samples
//! to a pipe and this reads them straight into memory. No audio file is ever written.

use std::io::Read;
use std::process::{Command, Stdio};

pub const SAMPLE_RATE: usize = 16_000;

/// Why the audio could not be produced.
#[derive(Debug)]
pub enum Failure {
    /// `ffmpeg` could not be started.
    Spawn(std::io::Error),
    /// `ffmpeg` started and exited with an error.
    Ffmpeg,
    /// Reading the pipe failed.
    Read(std::io::Error),
}

/// The `ffmpeg` arguments that decode `duration` seconds of the first audio stream of `video`,
/// starting at `start` seconds, to raw samples on standard output. `video` already has `./` in
/// front of a relative name.
pub fn ffmpeg_args(video: &[u8], start: &str, duration: &str) -> Vec<std::ffi::OsString> {
    use std::os::unix::ffi::OsStringExt;
    let mut input = b"file:".to_vec();
    input.extend_from_slice(video);
    let mut v: Vec<std::ffi::OsString> = ["-nostdin", "-hide_banner", "-loglevel", "error", "-ss", start, "-t", duration, "-i"].iter().map(Into::into).collect();
    v.push(std::ffi::OsString::from_vec(input));
    v.extend(["-map", "0:a:0", "-vn", "-sn", "-dn", "-ac", "1", "-ar", "16000", "-f", "s16le", "-acodec", "pcm_s16le", "pipe:1"].iter().map(std::ffi::OsString::from));
    v
}

/// Convert little-endian 16-bit samples to floats in [-1, 1). `carry` holds an odd trailing byte
/// between chunks.
pub fn push_samples(out: &mut Vec<f32>, carry: &mut Option<u8>, chunk: &[u8]) {
    let mut bytes = chunk;
    if let Some(lo) = carry.take() {
        if let Some((&hi, rest)) = bytes.split_first() {
            out.push(f32::from(i16::from_le_bytes([lo, hi])) / 32768.0);
            bytes = rest;
        } else {
            *carry = Some(lo);
            return;
        }
    }
    let pairs = bytes.chunks_exact(2);
    let rem = pairs.remainder();
    out.extend(pairs.map(|p| f32::from(i16::from_le_bytes([p[0], p[1]])) / 32768.0));
    if let [b] = rem {
        *carry = Some(*b);
    }
}

/// Run ffmpeg and collect the samples. `expected_samples` sizes the buffer up front.
pub fn decode(video: &[u8], start: &str, duration: &str, expected_samples: usize) -> Result<Vec<f32>, Failure> {
    let mut child = Command::new("ffmpeg")
        .args(ffmpeg_args(video, start, duration))
        .env("LC_NUMERIC", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(Failure::Spawn)?;
    let mut pipe = child.stdout.take().expect("piped stdout");
    let mut out: Vec<f32> = Vec::with_capacity(expected_samples.min(1 << 28));
    let mut carry: Option<u8> = None;
    let mut buf = vec![0u8; 1 << 16];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => push_samples(&mut out, &mut carry, &buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Failure::Read(e));
            }
        }
    }
    let status = child.wait().map_err(Failure::Read)?;
    if !status.success() {
        return Err(Failure::Ffmpeg);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_convert_across_odd_chunk_boundaries() {
        // 0x0000, 0x4000 (0.5), 0xC000 (-0.5), 0x8000 (-1.0), 0x7FFF
        let bytes: [u8; 10] = [0x00, 0x00, 0x00, 0x40, 0x00, 0xC0, 0x00, 0x80, 0xFF, 0x7F];
        let want = {
            let mut o = Vec::new();
            let mut c = None;
            push_samples(&mut o, &mut c, &bytes);
            assert!(c.is_none());
            o
        };
        assert_eq!(want.len(), 5);
        assert_eq!(&want[..4], &[0.0, 0.5, -0.5, -1.0]);
        assert!((want[4] - 32767.0 / 32768.0).abs() < 1e-9);
        for step in 1..=9 {
            let mut o = Vec::new();
            let mut c = None;
            for ch in bytes.chunks(step) {
                push_samples(&mut o, &mut c, ch);
            }
            assert!(c.is_none(), "step {step}");
            assert_eq!(o, want, "step {step}");
        }
        // a trailing odd byte is carried, not turned into a sample
        let mut o = Vec::new();
        let mut c = None;
        push_samples(&mut o, &mut c, &[0x01]);
        assert!(o.is_empty() && c == Some(1));
    }

    #[test]
    fn the_ffmpeg_command_is_a_pipe_not_a_file() {
        let a: Vec<String> = ffmpeg_args(b"./v.mp4", "60.000", "30.500").iter().map(|s| s.to_string_lossy().into_owned()).collect();
        assert_eq!(a.last().map(String::as_str), Some("pipe:1"));
        let joined = a.join(" ");
        assert!(joined.contains("-nostdin") && joined.contains("-ss 60.000 -t 30.500 -i file:./v.mp4"), "{joined}");
        assert!(joined.contains("-ac 1 -ar 16000 -f s16le"), "{joined}");
        assert!(!joined.contains("-y"), "no output file is written: {joined}");
    }
}
