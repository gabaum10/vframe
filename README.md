# vframe

Video frame extraction tool. Pull frames from video at timestamps, optionally crop into bands and sharpen.

Generic: knows nothing about where it lives. Takes a video, a timestamp, and flags. Output goes wherever you tell it.

## Install

```bash
# Clone and symlink
git clone git@github.com:gabaum10/vframe.git
ln -s "$(pwd)/vframe/vframe" ~/.local/bin/vframe

# Or just copy the script
curl -o ~/.local/bin/vframe https://raw.githubusercontent.com/gabaum10/vframe/main/vframe
chmod +x ~/.local/bin/vframe
```

Requires: `ffmpeg`, `ffprobe`, `bash 4+`, `awk`.

## Usage

An output directory is required: pass `-o DIR` or set `VFRAME_OUTPUT_DIR`. There is no default, so a dropped flag fails loudly instead of writing into the current directory. The examples below assume `VFRAME_OUTPUT_DIR` is set.

```bash
# Pull one frame at a timestamp
vframe frame game.mp4 14:32

# Pull frames every 5 seconds from 1:00 to 3:00
vframe frames game.mp4 1:00 3:00 5

# Pull frame with band crops (far/center/near) + sharpen the far band
vframe frame game.mp4 14:32 --bands --sharpen far

# Point crop: 400x300 box centered on pixel (960, 200)
vframe crop game.mp4 14:32 960 200

# Explicit output directory (overrides VFRAME_OUTPUT_DIR)
vframe frame game.mp4 14:32 -o ~/analysis/frames/

# Custom band ratios (top 20%, middle 60%, bottom 20%)
vframe frame game.mp4 14:32 --bands 20:60:20 --sharpen far
```

## Commands

| Command | What it does |
|---------|-------------|
| `frame` | Pull one frame at a timestamp |
| `frames` | Pull frames at interval over a range |
| `crop` | Point-crop a region centered on (x, y), pulled straight from the video; writes only the crop file |
| `help` | Show full usage |

## Band mode

`--bands` splits the frame into three horizontal strips: far (top), center (middle), near (bottom). Default ratio is 30:40:30. Each band is cropped at **native resolution** — no scaling.

This exists because a 30-pixel subject on a contact sheet is unreadable, but the same subject in a native-res crop of the relevant band gives you real detail.

`--sharpen far` applies an unsharp mask to the far band only (the one with the smallest subjects). Customizable with `--sharpen-filter` (or `VFRAME_SHARPEN`), which accepts a single `unsharp` filter and nothing else.

## Environment

| Variable | Default | What it does |
|----------|---------|-------------|
| `VFRAME_OUTPUT_DIR` | (required unless `-o` is given) | Output root; must be a local path |
| `VFRAME_QUALITY` | `2` | JPEG quality (1-31, lower = better) |
| `VFRAME_SHARPEN` | `unsharp=5:5:1.0:5:5:0.5` | Default sharpening filter |

## Design

- **Seek-before-input** (`-ss` before `-i`) for speed on long videos
- **`-accurate_seek`** for frame-honest timestamps
- **`-q:v 2`** near-lossless JPEG (default-75 smears fine detail)
- **Variable framerate warning** — detects phone/gimbal VFR footage
- **Timestamps** accept seconds (`42.5`), `MM:SS`, or `HH:MM:SS`
- **Output** organized as `<dir>/<video_stem>/<seconds>/`. The directory is the timestamp normalized to seconds with 3 decimals, so `5`, `0:05` and `5.000` all land in `5.000/`, in every command
- **`crop`** never reuses an existing `full.jpg`: it pulls the crop straight from the video (unsharpened source; sharpened only with `-s`) and writes only the crop file. The box is clamped to the frame edges
- **Contained**: writes only under `<dir>/<video_stem>/<seconds>/`, no temp files, files mode 0600 and directories 0700. Video names that would make an unsafe directory (empty, leading dot, containing `/` or control characters) and output dirs that look like URLs are refused
- **Batch-safe**: ffmpeg never reads the caller's stdin, so it is safe inside `while read` loops. A frame that can't be pulled (for example past the end of the video) is a loud error, never a silent skip

## Wrapping for your workflow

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
