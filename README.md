# vframe

Pull still frames out of a video at a timestamp or at an interval, optionally cropped into bands or around a point, optionally sharpened. `vframe` is a single self-contained program that drives `ffmpeg`.

It is a plain utility: it takes a video, a timestamp and flags, and writes JPEGs where you tell it to. It knows nothing about what the video is or what you do with the frames.

## What it needs at run time

- **`ffmpeg` and `ffprobe` on your `PATH`.** These are the only programs `vframe` runs. It does not use a shell, `awk`, `sed` or any coreutils program, and the Linux build is statically linked, so it also runs on distributions without a standard C library layout (NixOS, Alpine, minimal containers).
- A video file `ffmpeg` can read.
- A Unix-like system. Pre-built binaries are provided for Linux on x86-64 and for macOS on Apple Silicon; anything else can build from source. Windows is not supported.

`vframe` never reads your standard input, so it is safe inside a `while read` loop.

## Install

### From a GitHub release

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

**macOS:** the binary is not signed or notarized. A file downloaded with `curl` runs as is. A file downloaded with a web browser carries a quarantine flag, and Gatekeeper will refuse to run it ("cannot be opened because the developer cannot be verified"). After checking the checksum, if it is flagged (`xattr -l ~/.local/bin/vframe` lists `com.apple.quarantine`), clear the flag once:

```bash
xattr -d com.apple.quarantine ~/.local/bin/vframe
```

(or build from source, below).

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

## Usage

An output directory is required: pass `-o DIR` or set `VFRAME_OUTPUT_DIR`. There is no default, so a dropped flag fails loudly instead of writing into the current directory. The examples below assume `VFRAME_OUTPUT_DIR` is set.

```bash
# Pull one frame at a timestamp
vframe frame game.mp4 14:32

# Pull frames every 5 seconds from 1:00 to 3:00
vframe frames game.mp4 1:00 3:00 5

# Pull a frame with band crops (far/center/near) and sharpen the far band
vframe frame game.mp4 14:32 --bands --sharpen far

# Point crop: a 400x300 box centered on pixel (960, 200)
vframe crop game.mp4 14:32 960 200

# Explicit output directory (overrides VFRAME_OUTPUT_DIR)
vframe frame game.mp4 14:32 -o ~/analysis/frames/

# Custom band ratios (top 20%, middle 60%, bottom 20%)
vframe frame game.mp4 14:32 --bands 20:60:20 --sharpen far
```

`frames` takes four positional arguments: `vframe frames <video> <start> <end> <every>`, where `<every>` is the number of seconds between frames (`1` is a frame a second, `0.5` is two a second); there is no `--every`, `--interval` or `--fps` flag, and passing one is an error that says so.

Timestamps are seconds (`42.5`), `MM:SS` or `HH:MM:SS`. `vframe help` prints the full usage.

## Commands

| Command | What it does |
|---------|-------------|
| `frame` | Pull one frame at a timestamp |
| `frames` | Pull frames at an interval over a range |
| `crop` | Point-crop a region centered on (x, y), pulled straight from the video; writes only the crop file |
| `help` | Show full usage |

## Output

Frames are written to `<dir>/<video_stem>/<seconds>/`, where `<seconds>` is the timestamp normalized to seconds with three decimals, so `5`, `0:05` and `5.000` all land in `5.000/`, in every command.

| File | Written by |
|------|-----------|
| `full.jpg` | `frame`, `frames` |
| `far.jpg`, `center.jpg`, `near.jpg` | `frame`, `frames` with `--bands` |
| `crop-<x>x<y>-<W>x<H>.jpg` | `crop` |

`<dir>/<video_stem>/.vframe-source` records the full path of the video the directory belongs to. Pulling a different video with the same file name into the same output directory is refused rather than mixed: use another `-o`, or rename one of the files. Re-pulling the same file is fine. The record is the path, not the contents, so replacing the file at the same path is not detected; delete the `<video_stem>` directory before pulling from a replaced file.

## Band mode

`--bands` splits the frame into three horizontal strips: far (top), center (middle), near (bottom). The default ratio is 30:40:30; a ratio is three whole percentages, each above 0, that sum to 100. Each band is cropped at **native resolution**, with no scaling.

This exists because a 30-pixel subject on a contact sheet is unreadable, but the same subject in a native-resolution crop of the relevant band gives you real detail.

`--sharpen far` applies an unsharp mask to the far band only (the one with the smallest subjects). `--sharpen` takes `full`, `far`, `center` or `near` and can be repeated. The filter is customizable with `--sharpen-filter` (or `VFRAME_SHARPEN`), which accepts a single `unsharp` filter and nothing else.

## Environment

| Variable | Default | What it does |
|----------|---------|-------------|
| `VFRAME_OUTPUT_DIR` | (required unless `-o` is given) | Output root; must be a local path |
| `VFRAME_QUALITY` | `2` | JPEG quality (1-31, lower is better) |
| `VFRAME_SHARPEN` | `unsharp=5:5:1.0:5:5:0.5` | Sharpening filter |
| `VFRAME_MAX_FRAMES` | `3000` | Most frames a single `frames` pull may produce |

A flag outranks its variable, and an empty variable counts as unset.

## Exit status

`0` on success and for `help`. `1` for every refusal and failure, with a `vframe: ...` line on stderr. If `ffprobe` itself fails while reading a frame's height for `--bands`, `vframe` exits with `ffprobe`'s own status. If the output's `<video_stem>` directory exists but cannot be listed, it exits `2`, as `ls` does. A write to a closed stdout pipe exits `141`, as a process killed by SIGPIPE does in a shell.

## Design

- **Seek before input** (`-ss` before `-i`) for speed on long videos, with **`-accurate_seek`** for frame-honest timestamps.
- **`-q:v 2`** by default: near-lossless JPEG (the encoder's default quality smears fine detail).
- **Variable framerate warning**: detects phone and gimbal footage whose frame timestamps will not land on exact frames.
- **Contained**: writes only under `<dir>/<video_stem>/<seconds>/`, uses no temporary files, and creates files with mode 0600 and directories with mode 0700. Video names that would make an unsafe directory (empty, leading dot, containing `/` or control characters) and output directories that look like URLs are refused.
- **Loud on failure**: a frame that cannot be pulled (for example, one past the end of the video) is an error that removes any partial output, never a silent skip.
- **Capped**: `frames` refuses a pull of more than 3000 frames (or `--max-frames N`) before it writes anything, so a typo in the start, end or interval cannot write without limit.
- `crop` never reuses an existing `full.jpg`: it pulls the crop straight from the video (unsharpened unless you pass `-s`) and writes only the crop file. The box is clamped to the frame edges.

## Wrapping it for your workflow

The tool is generic. Wrap it with your own defaults. `--bands` and `--sharpen far` are `frame`/`frames` flags only, so a wrapper that forwards `crop` must not append them:

```bash
#!/bin/bash
# Example: a wrapper that always bands and sharpens, and keeps output in one place
export VFRAME_OUTPUT_DIR="$HOME/.local/share/vframe-frames"
case "$1" in
    frame|frames) vframe "$@" --bands --sharpen far ;;
    *)            vframe "$@" ;;
esac
```

## The shell version

The original shell implementation is still in this repository as the file `vframe`. It is unmaintained and older than this program: it lacks, among other things, the `--max-frames` cap and the source record. Use the binary.

## License

MIT. See `LICENSE`.
