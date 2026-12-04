# Design

[vframe](../README.md) · [Install](install.md) · [Commands](commands.md) · [Transcription](transcription.md) · [Languages and limits](languages.md) · **Design**

---

It is a plain utility: it takes a video, a timestamp and flags, and writes JPEGs (and, if you ask, a transcript) where you tell it to. It knows nothing about what the video is or what you do with the frames.

- **Seek before input.** `-ss` goes before `-i` for speed on long videos, with **`-accurate_seek`** for frame-honest timestamps.
- **Near-lossless JPEG.** `-q:v 2` by default; the encoder's default quality smears fine detail.
- **Variable framerate warning.** Detects phone and gimbal footage whose frame timestamps will not land on exact frames.
- **Contained.** Writes only under `<dir>/<video_stem>/` (frames in `<seconds>/`, transcripts beside them), and creates files with mode 0600 and directories with mode 0700. It never writes an audio or image temporary file: a transcript, and an installed model, are written under a hidden temporary name beside their final place and renamed when complete. Video names that would make an unsafe directory (empty, leading dot, containing `/` or control characters) and output directories that look like URLs are refused.
- **Local.** In the release binaries the speech engine is compiled in, and it runs on your CPU. Audio goes from `ffmpeg` to the engine through a pipe and never leaves your machine. Nothing is downloaded unless you run `vframe model install`.
- **Loud on failure.** A frame that cannot be pulled (for example, one past the end of the video) is an error that removes the partial output, never a silent skip. Every file `ffmpeg` writes is checked afterwards: if it is missing, empty, or not a whole JPEG (it must start with `FF D8 FF` and end with `FF D9`), the run fails the same way, even when `ffmpeg` exited 0.
- **Capped.** `frames` refuses a pull of more than 3000 frames (or `--max-frames N`) before it writes anything, so a typo in the start, end or interval cannot write without limit.
- **Crop stands alone.** `crop` never reuses an existing `full.jpg`: it pulls the crop straight from the video (unsharpened unless you pass `-s`) and writes only the crop file. The box is clamped to the frame edges.
- **Docs that are checked.** The install-to-transcript steps in the [Quick start](../README.md#quick-start) are run as written on a bare Debian and a bare Mac before every release. The [full usage](commands.md#full-usage) is compared with the program's own help text by a test, and so are the approved model's name, address and checksum in [Transcription](transcription.md#installing-it-without-curl).

## Wrapping it

The tool is generic. Wrap it with your own defaults. `--bands` and `--sharpen far` are `frame`/`frames` flags only, so a wrapper that forwards `crop` must not append them:

```bash
#!/bin/bash
# Example: a wrapper that always bands and sharpens, and keeps output in one place
export VFRAME_OUTPUT_DIR="$HOME/.local/share/vframe"
case "$1" in
    frame|frames) vframe "$@" --bands --sharpen far ;;
    *)            vframe "$@" ;;
esac
```

## The shell version

The original shell implementation is still in this repository as the file [`vframe`](../vframe). It is unmaintained and older than this program: it lacks, among other things, the `--max-frames` cap, the source record and transcription. Use the binary.

<sub>The pictures in these docs are vframe's own output from a synthetic Mandelbrot clip generated with ffmpeg's `mandelbrot` source.</sub>
