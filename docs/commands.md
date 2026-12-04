# Commands

[vframe](../README.md) · [Install](install.md) · **Commands** · [Transcription](transcription.md) · [Languages and limits](languages.md) · [Design](design.md)

---

An output directory is required: pass `-o DIR` or set `VFRAME_OUTPUT_DIR`. There is no default, so a dropped flag fails loudly instead of writing into the current directory. The examples below assume `VFRAME_OUTPUT_DIR` is set.

> [!IMPORTANT]
> `frames` takes four positional arguments, in that order: `vframe frames <video> <start> <end> <every>`. `<every>` is the number of seconds between frames: `1` is a frame a second, `0.5` is two a second; there is no `--every`, `--interval` or `--fps` flag, and passing one is an error that says so.

Timestamps are seconds (`42.5`), `MM:SS` or `HH:MM:SS`.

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

# Frames every 5 seconds from 1:00 to 3:00, and a transcript of those two minutes
vframe frames clip.mp4 1:00 3:00 5 --transcript
```

## Full usage

Every command, flag, default and environment variable, exactly as a release binary's `vframe help` prints it. This block is not written by hand: a test compares it with the program's own help text and fails on any difference, and `VFRAME_BLESS_DOCS=1 cargo test --locked --test cli help_the_docs_carry_the_release_help` rewrites it.

<!-- help:begin -->
```text
vframe — video frame extraction tool

Usage:
  vframe frame  <video> <timestamp> [flags]                 Pull one frame
  vframe frames <video> <start> <end> <every> [flags]       Pull frames at interval
  vframe crop   <video> <timestamp> <x> <y> [flags]         Point crop around (x,y)
  vframe help                                               This message
  vframe version                                            Print the version (also --version)

Everything in <angle brackets> is a positional argument, in that order. Flags
only add options; none of them names a positional.

frames: <start> and <end> are timestamps, and <every> is the gap between
frames in SECONDS, as the fourth positional (1 = a frame a second, 0.5 = two
a second, 5 = one every five seconds). There is no --every, --interval or
--fps flag.
  vframe frames clip.mp4 1:00 3:00 5 -o out/       every 5 s from 1:00 to 3:00
  vframe frames clip.mp4 12:04 12:12 0.5 -o out/   two a second over 8 s

Flags (all commands):
  -o, --output-dir DIR       Output root. Required: pass -o or set
                             VFRAME_OUTPUT_DIR. Must be a local path.
  -q, --quality N            JPEG quality 1-31, lower=better (default: 2)

Flags (frame/frames):
  -b, --bands [T:M:B]        Enable band cropping. Optional ratio (default: 30:40:30)
                             Each band must be > 0 and the three must sum to 100
  -s, --sharpen BAND         Sharpen a band: full, far, center, near (repeatable)
  --sharpen-filter FILTER    Custom ffmpeg filter; a single unsharp filter only
                             (default: unsharp=5:5:1.0:5:5:0.5)

Flags (frames only):
  --max-frames N             Refuse a pull of more than N frames, before writing
                             anything (default: 3000, or VFRAME_MAX_FRAMES).
                             1 fps over a 25 minute period is 1501 frames.

Flags (crop):
  --size WxH                 Crop box size (default: 400x300)
  -s, --sharpen              Sharpen the crop
  --sharpen-filter FILTER    As above

Timestamps:
  Accepts seconds (42.5), MM:SS (1:23), or HH:MM:SS (1:02:33)

Output structure:
  <output_dir>/<video_stem>/<seconds>/
    full.jpg                 Whole frame    (frame/frames)
    far.jpg                  Top band       (only with --bands)
    center.jpg               Middle band    (only with --bands)
    near.jpg                 Bottom band    (only with --bands)
    crop-<x>x<y>-WxH.jpg    Point crop     (only with crop command)
  <seconds> is the timestamp normalized to seconds with 3 decimals, so
  5, 0:05 and 5.000 all land in 5.000/ in every command.
  <output_dir>/<video_stem>/.vframe-source records which video the directory
  belongs to (its full path). Pulling a different video with the same file
  name into the same output dir is refused, never mixed: use another -o.

Environment:
  VFRAME_OUTPUT_DIR          Output root (required unless -o is given)
  VFRAME_QUALITY             Default JPEG quality
  VFRAME_MAX_FRAMES          Default frame cap for the frames command
  VFRAME_SHARPEN             Default unsharp filter

Notes:
  - frames refuses a pull of more than 3000 frames (a start/end/interval typo
    would otherwise write without limit). Raise it with --max-frames N
  - Files are written mode 0600, directories 0700
  - crop pulls straight from the video (never reuses full.jpg) and writes
    only the crop file; the box is clamped to the frame edges
  - Video names that would make an unsafe directory (empty, dot-leading,
    containing / or control characters) are refused: rename the file
  - One video per <video_stem> directory: two different files both named
    final.mp4 cannot share an output dir (the second pull fails and names both
    paths). Re-pulling the same file is fine. A <video_stem> directory made by
    an older vframe has no record: it is adopted with a WARNING, and the frames
    already in it are unverified. The record is the path, not the contents:
    replacing the file at the same path is not detected; delete the
    <video_stem> directory before pulling from a replaced file
  - Warns on variable framerate (common with phone/gimbal footage)
  - Seeks before input (-ss before -i) for speed
  - Uses -accurate_seek for frame-honest timestamps

Transcription (speech to text, built into this vframe; nothing leaves your machine):
  vframe frames <video> <start> <end> <every> --transcript [flags]
                             Also write what is said between <start> and <end>
  vframe model install [--from FILE]   Install the approved speech model
  vframe model path                    Print where the model is installed
  vframe model status                  Say whether it is installed and verified
                                       (exit 0 if so, 1 if not)

Flags (frames, with --transcript):
  --transcript               Write the transcript of <start>..<end> next to the
                             frames, as plain text and as SRT. Needs <end> after
                             <start>, a video with an audio stream, and the model
  --model PATH               Use this whisper.cpp ggml model file for this run
  --language CODE            Spoken language, such as en or de (default: detect it).
                             vframe always says on stderr which language it heard.
                             With a code, audio that is clearly in another language
                             is refused; without one, nothing is refused on language.
                             A model that only knows English always uses en, warns,
                             and refuses any other code

Transcript output:
  <output_dir>/<video_stem>/transcript-<start>-<end>.txt    one line per segment
  <output_dir>/<video_stem>/transcript-<start>-<end>.srt    with times
  <start> and <end> are in seconds with 3 decimals, as in the frame directories,
  and the SRT times are times in the video, not in the span.

Transcription rules:
  - The model is the first one named of: --model, VFRAME_WHISPER_MODEL, the
    installed model (see vframe model path). A named file that is missing is an
    error; vframe never falls back to the next one
  - Nothing is downloaded unless you run vframe model install. That command runs
    curl, fetches the one approved model, checks its SHA-256 and installs it only
    if it matches. vframe model install --from FILE installs a copy you
    downloaded yourself, after the same check
  - A transcript is written only when it is complete: a failure, or a span with
    no recognized speech, is an error and writes no transcript file. The frames
    are still pulled first
  - An engine that repeats itself (three identical segments in a row) is an
    error and writes no transcript. A stretch of 3 seconds or more with sound
    in it and no recognized speech is a warning on stderr (it names the
    times), as is a span that runs past the end of the audio; the transcript
    is still written
  - A run transcribes in one language. In a recording that switches language,
    speech in the other language is translated into it, comes out wrong, or
    is dropped (that is the warning above): transcribe each language's span on
    its own, with its own --language
  - The audio is decoded by ffmpeg through a pipe; no audio file is written
  - The speech engine is built into this vframe. It needs an x86-64 CPU with
    AVX2, FMA, F16C and BMI2 (Intel Haswell 2013 or AMD Excavator 2015 and
    newer), or Apple Silicon. Without them the frame commands still work and
    --transcript refuses

Environment (transcription):
  VFRAME_WHISPER_MODEL       Path to a whisper.cpp ggml model file
```
<!-- help:end -->

A build from source without the `transcribe` feature prints only the part above "Transcription", and has no `model` command and no `--transcript`.

A flag outranks its variable, and an empty variable counts as unset.

## Output files

Frames are written to `<dir>/<video_stem>/<seconds>/`, where `<seconds>` is the timestamp normalized to seconds with three decimals, so `5`, `0:05` and `5.000` all land in `5.000/`, in every command.

| File | Written by |
|------|-----------|
| `full.jpg` | `frame`, `frames` |
| `far.jpg`, `center.jpg`, `near.jpg` | `frame`, `frames` with `--bands` |
| `crop-<x>x<y>-<W>x<H>.jpg` | `crop` |
| `transcript-<start>-<end>.txt`, `.srt` | `frames` with `--transcript`, in `<dir>/<video_stem>/` |

`<dir>/<video_stem>/.vframe-source` records the full path of the video the directory belongs to. Pulling a different video with the same file name into the same output directory is refused rather than mixed: use another `-o`, or rename one of the files. Re-pulling the same file is fine. The record is the path, not the contents, so replacing the file at the same path is not detected; delete the `<video_stem>` directory before pulling from a replaced file.

> [!WARNING]
> A `<video_stem>` directory made by an older `vframe` has no record. It is adopted with a warning, and the frames already in it are unverified.

## Bands and sharpening

<p align="center"><img src="anatomy.png" width="840" alt="Top: one frame split into far, center and near bands by dashed lines, beside the three band files at 1920x324, 1920x432 and 1920x324. Bottom: a 480x270 box centered on a point in the frame, beside the crop file it produces."></p>

`--bands` splits the frame into three horizontal strips: far (top), center (middle), near (bottom). The default ratio is 30:40:30; a ratio is three whole percentages, each above 0, that sum to 100. Each band is cropped at **native resolution**, with no scaling.

Bands exist because a 30-pixel subject on a contact sheet is unreadable, but the same subject in a native-resolution crop of the relevant band gives you real detail.

`--sharpen far` applies an unsharp mask to the far band only (the one with the smallest subjects). `--sharpen` takes `full`, `far`, `center` or `near` and can be repeated; on `frame` and `frames`, `-s` with no value (last on the line, or followed by another flag) means `full`. On `crop`, `-s` takes no value and sharpens the crop. The filter is customizable with `--sharpen-filter` (or `VFRAME_SHARPEN`), which accepts a single `unsharp` filter and nothing else.

`crop` never reuses an existing `full.jpg`: it pulls the crop straight from the video (unsharpened unless you pass `-s`) and writes only the crop file. The box is clamped to the frame edges.

## Exit status

| Status | When |
|--------|------|
| `0` | Success, `help` and `version`; `vframe model status` when the model is installed and verified |
| `1` | Every refusal and failure, with a `vframe: ...` line on stderr, every transcription failure included; `vframe model status` when the model is not installed and verified |
| `ffprobe`'s own | `ffprobe` itself fails while reading a frame's height for `--bands` |
| `127`, `126` | `ffprobe` cannot be found (`127`) or cannot be started (`126`) at that same step, as a shell reports it |
| `2` | The output's `<video_stem>` directory exists, has no `.vframe-source` yet, and cannot be listed, as `ls` exits |
| `141` | A write to a closed stdout pipe, as a process killed by SIGPIPE exits in a shell |
| `129`, `130`, `143` | `vframe model install` stopped by a hangup, Ctrl-C or a terminate while fetching: the half-written file is removed, and the status is the one a shell reports for that signal |
