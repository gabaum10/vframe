<p align="center"><img src="docs/hero.png" width="840" alt="A strip of seven grayscale frames from a zooming Mandelbrot test clip, pulled every 1.5 seconds by vframe frames, each labelled with its output path, 0.000/full.jpg through 9.000/full.jpg."></p>

<h1 align="center">vframe</h1>
<p align="center"><b>Pull still frames out of video.</b><br>
One timestamp, an interval, three horizontal bands, or a box around a point. Sharpened if you ask.</p>
<p align="center"><sub>One self-contained binary · drives <code>ffmpeg</code> · Linux x86-64 and macOS Apple Silicon · MIT</sub></p>

<p align="center"><a href="#install">Install</a> · <a href="#usage">Usage</a> · <a href="#reference">Reference</a> · <a href="#design">Design</a></p>

---

## At a glance

```bash
export VFRAME_OUTPUT_DIR=frames
vframe frame  clip.mp4 1:30                          # one frame
vframe frames clip.mp4 0 60 5                        # a frame every 5 seconds
vframe frame  clip.mp4 1:30 --bands --sharpen far    # the frame plus three band crops
vframe crop   clip.mp4 1:30 960 200                  # a box centered on a point
```

Every frame lands at `<dir>/<video_stem>/<seconds>/`, so `5`, `0:05` and `5.000` all mean the same folder.

<p align="center"><img src="docs/anatomy.png" width="840" alt="Top: one frame split into far, center and near bands by dashed lines, beside the three band files at 1920x324, 1920x432 and 1920x324. Bottom: a 480x270 box centered on a point in the frame, beside the crop file it produces."></p>

Bands exist because a 30-pixel subject on a contact sheet is unreadable, but the same subject in a native-resolution crop of the relevant band gives you real detail.

## Install

### From a release

Each release has one tarball per platform and a `SHA256SUMS` file:

| Platform | Tarball |
|----------|---------|
| Linux, x86-64 (static) | `vframe-<version>-x86_64-unknown-linux-musl.tar.gz` |
| macOS, Apple Silicon | `vframe-<version>-aarch64-apple-darwin.tar.gz` |

Download the tarball for your platform and `SHA256SUMS`, verify, unpack and put the binary on your `PATH`:

```bash
version=v0.2.0
target=x86_64-unknown-linux-musl     # or aarch64-apple-darwin
base=https://github.com/gabaum10/vframe/releases/download/$version

curl -fsSLO "$base/vframe-$version-$target.tar.gz"
curl -fsSLO "$base/SHA256SUMS"

# verify (on macOS use `shasum -a 256 -c -` in place of `sha256sum -c -`)
grep " vframe-$version-$target.tar.gz\$" SHA256SUMS | sha256sum -c -

tar xzf "vframe-$version-$target.tar.gz"
mkdir -p ~/.local/bin
install -m 755 "vframe-$version-$target/vframe" ~/.local/bin/vframe    # any directory on your PATH
vframe help
```

> [!NOTE]
> **macOS.** The binary is not signed or notarized. A file downloaded with `curl` runs as is. A file downloaded with a web browser carries a quarantine flag, and Gatekeeper will refuse to run it ("cannot be opened because the developer cannot be verified"). After checking the checksum, if it is flagged (`xattr -l ~/.local/bin/vframe` lists `com.apple.quarantine`), clear the flag once:
>
> ```bash
> xattr -d com.apple.quarantine ~/.local/bin/vframe
> ```
>
> Or build from source, below.

### From source

You need a Rust toolchain, version 1.87 or newer (<https://rustup.rs>). `vframe` has no crate dependencies.

```bash
cargo install --git https://github.com/gabaum10/vframe --locked
```

or from a checkout:

```bash
git clone https://github.com/gabaum10/vframe
cd vframe
cargo build --release --locked        # the binary is target/release/vframe
```

### What it needs

- **`ffmpeg` and `ffprobe` on your `PATH`.** These are the only programs `vframe` runs. It does not use a shell, `awk`, `sed` or any coreutils program, and the Linux build is statically linked, so it also runs on distributions without a standard C library layout (NixOS, Alpine, minimal containers).
- A video file `ffmpeg` can read.
- A Unix-like system. Pre-built binaries are provided for Linux on x86-64 and for macOS on Apple Silicon; anything else can build from source. Windows is not supported.

`vframe` never reads your standard input, so it is safe inside a `while read` loop.

## Usage

An output directory is required: pass `-o DIR` or set `VFRAME_OUTPUT_DIR`. There is no default, so a dropped flag fails loudly instead of writing into the current directory. The examples below assume `VFRAME_OUTPUT_DIR` is set.

| Command | Signature | What it does |
|---------|-----------|--------------|
| `frame` | `vframe frame <video> <timestamp> [flags]` | Pull one frame at a timestamp |
| `frames` | `vframe frames <video> <start> <end> <every> [flags]` | Pull frames at an interval over a range |
| `crop` | `vframe crop <video> <timestamp> <x> <y> [flags]` | Point-crop a region centered on (x, y), pulled straight from the video; writes only the crop file |
| `help` | `vframe help` | Show full usage |

> [!IMPORTANT]
> `frames` takes four positional arguments, in that order: `<video> <start> <end> <every>`. `<every>` is the number of seconds between frames: `1` is a frame a second, `0.5` is two a second; there is no `--every`, `--interval` or `--fps` flag, and passing one is an error that says so.

Timestamps are seconds (`42.5`), `MM:SS` or `HH:MM:SS`. `vframe help` prints the full usage.

```bash
# Pull one frame at a timestamp
vframe frame clip.mp4 14:32

# Pull frames every 5 seconds from 1:00 to 3:00
vframe frames clip.mp4 1:00 3:00 5

# Pull a frame with band crops (far/center/near) and sharpen the far band
vframe frame clip.mp4 14:32 --bands --sharpen far

# Point crop: a 400x300 box centered on pixel (960, 200)
vframe crop clip.mp4 14:32 960 200

# Explicit output directory (overrides VFRAME_OUTPUT_DIR)
vframe frame clip.mp4 14:32 -o ~/stills/

# Custom band ratios (top 20%, middle 60%, bottom 20%)
vframe frame clip.mp4 14:32 --bands 20:60:20 --sharpen far
```

## Reference

### Flags

| Flag | Commands | Default | What it does |
|------|----------|---------|--------------|
| `-o`, `--output-dir DIR` | all | none; required unless `VFRAME_OUTPUT_DIR` is set | Output root. Must be a local path. |
| `-q`, `--quality N` | all | `2` | JPEG quality, 1-31, lower is better. |
| `-b`, `--bands [T:M:B]` | `frame`, `frames` | off; ratio `30:40:30` | Also write `far.jpg`, `center.jpg` and `near.jpg`. The optional ratio is three whole percentages, each above 0, summing to 100. |
| `-s`, `--sharpen BAND` | `frame`, `frames` | off | Sharpen one piece: `full`, `far`, `center` or `near`. Repeatable. With no value (last on the line, or followed by another flag), `full`. |
| `--sharpen-filter FILTER` | `frame`, `frames`, `crop` | `unsharp=5:5:1.0:5:5:0.5` | The sharpening filter. A single `unsharp` filter and nothing else. |
| `--max-frames N` | `frames` | `3000` | Refuse a pull of more than N frames, before writing anything. |
| `--size WxH` | `crop` | `400x300` | Crop box size. |
| `-s`, `--sharpen` | `crop` | off | Sharpen the crop. Takes no value. |

### Output files

Frames are written to `<dir>/<video_stem>/<seconds>/`, where `<seconds>` is the timestamp normalized to seconds with three decimals, so `5`, `0:05` and `5.000` all land in `5.000/`, in every command.

| File | Written by |
|------|-----------|
| `full.jpg` | `frame`, `frames` |
| `far.jpg`, `center.jpg`, `near.jpg` | `frame`, `frames` with `--bands` |
| `crop-<x>x<y>-<W>x<H>.jpg` | `crop` |

`<dir>/<video_stem>/.vframe-source` records the full path of the video the directory belongs to. Pulling a different video with the same file name into the same output directory is refused rather than mixed: use another `-o`, or rename one of the files. Re-pulling the same file is fine. The record is the path, not the contents, so replacing the file at the same path is not detected; delete the `<video_stem>` directory before pulling from a replaced file.

> [!WARNING]
> A `<video_stem>` directory made by an older `vframe` has no record. It is adopted with a warning, and the frames already in it are unverified.

### Bands and sharpening

`--bands` splits the frame into three horizontal strips: far (top), center (middle), near (bottom). The default ratio is 30:40:30; a ratio is three whole percentages, each above 0, that sum to 100. Each band is cropped at **native resolution**, with no scaling.

`--sharpen far` applies an unsharp mask to the far band only (the one with the smallest subjects). `--sharpen` takes `full`, `far`, `center` or `near` and can be repeated. The filter is customizable with `--sharpen-filter` (or `VFRAME_SHARPEN`), which accepts a single `unsharp` filter and nothing else.

### Environment

| Variable | Default | What it does |
|----------|---------|--------------|
| `VFRAME_OUTPUT_DIR` | (required unless `-o` is given) | Output root; must be a local path |
| `VFRAME_QUALITY` | `2` | JPEG quality (1-31, lower is better) |
| `VFRAME_SHARPEN` | `unsharp=5:5:1.0:5:5:0.5` | Sharpening filter |
| `VFRAME_MAX_FRAMES` | `3000` | Most frames a single `frames` pull may produce |

A flag outranks its variable, and an empty variable counts as unset.

### Exit status

| Status | When |
|--------|------|
| `0` | Success, and `help` |
| `1` | Every refusal and failure, with a `vframe: ...` line on stderr |
| `ffprobe`'s own | `ffprobe` itself fails while reading a frame's height for `--bands` |
| `127`, `126` | `ffprobe` cannot be found (`127`) or cannot be started (`126`) at that same step, as a shell reports it |
| `2` | The output's `<video_stem>` directory exists, has no `.vframe-source` yet, and cannot be listed, as `ls` exits |
| `141` | A write to a closed stdout pipe, as a process killed by SIGPIPE exits in a shell |

## Design

- **Seek before input.** `-ss` goes before `-i` for speed on long videos, with **`-accurate_seek`** for frame-honest timestamps.
- **Near-lossless JPEG.** `-q:v 2` by default; the encoder's default quality smears fine detail.
- **Variable framerate warning.** Detects phone and gimbal footage whose frame timestamps will not land on exact frames.
- **Contained.** Writes only under `<dir>/<video_stem>/`, uses no temporary files, and creates files with mode 0600 and directories with mode 0700. Video names that would make an unsafe directory (empty, leading dot, containing `/` or control characters) and output directories that look like URLs are refused.
- **Loud on failure.** A frame that cannot be pulled (for example, one past the end of the video) is an error that removes the partial output, never a silent skip. Every file `ffmpeg` writes is checked afterwards: if it is missing, empty, or not a whole JPEG (it must start with `FF D8 FF` and end with `FF D9`), the run fails the same way, even when `ffmpeg` exited 0.
- **Capped.** `frames` refuses a pull of more than 3000 frames (or `--max-frames N`) before it writes anything, so a typo in the start, end or interval cannot write without limit.
- **Crop stands alone.** `crop` never reuses an existing `full.jpg`: it pulls the crop straight from the video (unsharpened unless you pass `-s`) and writes only the crop file. The box is clamped to the frame edges.

## Wrapping it

It is a plain utility: it takes a video, a timestamp and flags, and writes JPEGs where you tell it to. It knows nothing about what the video is or what you do with the frames.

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

The original shell implementation is still in this repository as the file [`vframe`](vframe). It is unmaintained and older than this program: it lacks, among other things, the `--max-frames` cap and the source record. Use the binary.

<sub>The pictures above are vframe's own output from a synthetic Mandelbrot clip generated with ffmpeg's `mandelbrot` source.</sub>

## License

MIT. See [LICENSE](LICENSE).
