# vframe

Pull still frames out of a video at a timestamp or at an interval, optionally cropped into bands or around a point, optionally sharpened, and optionally write a transcript of what is said. `vframe` is a single self-contained program that drives `ffmpeg`.

It is a plain utility: it takes a video, a timestamp and flags, and writes JPEGs (and, if you ask, a transcript) where you tell it to. It knows nothing about what the video is or what you do with the frames.

The release binaries include the speech engine, so transcription needs nothing installed beyond `ffmpeg`; a build from source includes it only if you ask for it. Both are described under [Transcription](#transcription-speech-to-text) and [From source](#from-source). Everything runs on your machine: audio never leaves it.

## What it needs at run time

- **`ffmpeg` and `ffprobe` on your `PATH`.** These are the only programs `vframe` runs, apart from `curl`, which only `vframe model install` runs (see [Transcription](#transcription-speech-to-text)). It does not use a shell, `awk`, `sed` or any coreutils program, and the Linux build is statically linked, so it also runs on distributions without a standard C library layout (NixOS, Alpine, minimal containers).
- A video file `ffmpeg` can read.
- For transcription only: a speech model file (a one-time download, below), and `curl` if you let `vframe` do that download for you. Nothing else.
- A Unix-like system. Pre-built binaries are provided for Linux on x86-64 and for macOS on Apple Silicon; anything else can build from source. Windows is not supported.

`vframe` never reads your standard input, so it is safe inside a `while read` loop.

## Install

### From a GitHub release

Each release has one tarball per platform and a `SHA256SUMS` file:

| Platform | Tarball |
|----------|---------|
| Linux, x86-64 (static) | `vframe-<version>-x86_64-unknown-linux-musl.tar.gz` |
| macOS, Apple Silicon | `vframe-<version>-aarch64-apple-darwin.tar.gz` |

Download the tarball for your platform and `SHA256SUMS`, verify, unpack and put the binary on your `PATH`. The steps need `curl`, which a minimal Debian or Ubuntu does not have; a Mac has it. As root (or put `sudo` in front):

<!-- proof:curl-linux:begin -->
```bash
apt-get update
apt-get install -y curl ca-certificates
```
<!-- proof:curl-linux:end -->

Then, on Linux or macOS:

<!-- proof:install:begin -->
```bash
version=v0.3.0
target=x86_64-unknown-linux-musl     # or aarch64-apple-darwin
base=https://github.com/gabaum10/vframe/releases/download/$version

curl -fsSLO "$base/vframe-$version-$target.tar.gz"
curl -fsSLO "$base/SHA256SUMS"

# verify: Linux has sha256sum, a stock Mac has shasum instead
if command -v sha256sum >/dev/null 2>&1; then
  grep " vframe-$version-$target.tar.gz\$" SHA256SUMS | sha256sum -c -
else
  grep " vframe-$version-$target.tar.gz\$" SHA256SUMS | shasum -a 256 -c -
fi

tar xzf "vframe-$version-$target.tar.gz"
mkdir -p ~/.local/bin
install -m 755 "vframe-$version-$target/vframe" ~/.local/bin/vframe    # any directory on your PATH
export PATH="$HOME/.local/bin:$PATH"    # ~/.local/bin is often not on your PATH yet; put this line in your shell profile to keep it
vframe help
```
<!-- proof:install:end -->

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

That build has the frame commands only: no C or C++ is compiled and there is no speech engine. For transcription, add the `transcribe` feature, which compiles the vendored whisper.cpp engine (in `vendor/`) into the binary. It needs a C and a C++ compiler, and builds for x86-64 Linux and for macOS on Apple Silicon:

```bash
cargo build --release --locked --features transcribe
```

The Linux release binary is built with Alpine Linux's musl toolchain so that it is fully static: `scripts/build-musl.sh` shows how. A build on a glibc system with the feature on is dynamically linked, as Rust programs normally are.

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
| `model` | Install and inspect the speech model (builds with transcription only) |
| `help` | Show full usage |

## Output

Frames are written to `<dir>/<video_stem>/<seconds>/`, where `<seconds>` is the timestamp normalized to seconds with three decimals, so `5`, `0:05` and `5.000` all land in `5.000/`, in every command.

| File | Written by |
|------|-----------|
| `full.jpg` | `frame`, `frames` |
| `far.jpg`, `center.jpg`, `near.jpg` | `frame`, `frames` with `--bands` |
| `crop-<x>x<y>-<W>x<H>.jpg` | `crop` |
| `transcript-<start>-<end>.txt`, `.srt` | `frames` with `--transcript` |

`<dir>/<video_stem>/.vframe-source` records the full path of the video the directory belongs to. Pulling a different video with the same file name into the same output directory is refused rather than mixed: use another `-o`, or rename one of the files. Re-pulling the same file is fine. The record is the path, not the contents, so replacing the file at the same path is not detected; delete the `<video_stem>` directory before pulling from a replaced file.

## Transcription (speech to text)

`frames` takes `--transcript`, which also writes what is said between `<start>` and `<end>`, using a speech engine (whisper.cpp) that is part of the program. The transcript is made on your machine, from the same span of the video the frames come from.

### What it needs

- A `vframe` built with transcription: every release binary is. A build from source needs `--features transcribe` (see [From source](#from-source)); without it `--transcript` is an unknown flag.
- `ffmpeg` and `ffprobe` on your `PATH`, as for everything else. They decode the audio, through a pipe: no audio file is written.
- **A CPU the engine can use.** On x86-64, one with AVX2, FMA, F16C and BMI2 (Intel Haswell, 2013, or AMD Excavator, 2015, and anything newer). On a Mac, Apple Silicon. `vframe` checks before it uses the engine and, if the CPU lacks them, says which features are missing and does nothing; the frame commands run on any x86-64 CPU either way.
- **A speech model file**, which is not part of `vframe` and is never downloaded unless you ask. `vframe model install` fetches the approved one (whisper `small`, quantized to q8_0: 264,464,607 bytes, about 264 MB; multilingual: it detects the spoken language and transcribes in many languages, English included), once, and needs `curl` for that and for nothing else. If you would rather not use `curl`, download the file yourself and install it from disk, as below.
- Memory for the audio of the span: about 230 MB per hour of video, plus the model's own size.

### From "I have vframe" to a transcript

On Debian and Ubuntu, as root (or put `sudo` in front), install `ffmpeg` and `curl`:

<!-- proof:linux:begin -->
```bash
apt-get update
apt-get install -y ffmpeg curl ca-certificates
```
<!-- proof:linux:end -->

On a Mac with [Homebrew](https://brew.sh), `curl` is already there:

<!-- proof:macos:begin -->
```bash
brew install ffmpeg
```
<!-- proof:macos:end -->

Install the speech model, then transcribe. `clip.mp4` is any video with speech in it; `0` and `10` are the start and end of the span, in seconds, and `5` is the gap between frames:

<!-- proof:transcribe:begin -->
```bash
vframe model install
vframe frames clip.mp4 0 10 5 -o out --transcript
cat out/clip/transcript-0.000-10.000.txt
```
<!-- proof:transcribe:end -->

`vframe model install` downloads the approved model, checks its SHA-256 against the value built into `vframe`, and installs it only if they match. It prints where it went (`vframe model path` prints it again; `vframe model status` says whether it is installed and verified). The model lives in the per-user data directory: `$XDG_DATA_HOME/vframe/models` or `~/.local/share/vframe/models` on Linux, `~/Library/Application Support/vframe/models` on macOS.

### Installing the model without `curl`

Download the file yourself, any way you like, and install it from disk. `vframe` checks it exactly as it checks its own download:

| | |
|---|---|
| File | `ggml-small-q8_0.bin` |
| Address | `https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small-q8_0.bin` |
| SHA-256 | `49c8fb02b65e6049d5fa6c04f81f53b867b5ec9540406812c643f177317f779f` |
| Size | 264,464,607 bytes |

```bash
vframe model install --from ~/Downloads/ggml-small-q8_0.bin
```

A file with any other hash is refused and nothing is installed. To use a different whisper.cpp `ggml` model for one run, point `--model PATH` (or `VFRAME_WHISPER_MODEL`) at it; `vframe` does not check those files against anything. If that model is one of whisper's English-only `.en` files, `vframe` says so: see [Languages](#languages).

### What you get

```
out/clip/transcript-0.000-10.000.txt    one line per segment of speech
out/clip/transcript-0.000-10.000.srt    the same, as SubRip, with times
```

The times are times in the video (a span that starts at `1:00` has its first words near `00:01:00`), the same clock as the frame directories. The frames are pulled first, exactly as without the flag, and then the transcript.

`--language CODE` names the spoken language (`en`, `pl`, `de`, ...); by default `vframe` detects it. A code the engine does not know is refused before anything is written. What happens with languages is the next section.

### Languages

The approved model is multilingual: it detects the spoken language and transcribes in many languages, English included (`--language` takes any code whisper.cpp knows). It is a `small` model, quantized to q8_0, and what it gets right in one language says little about another.

Before it transcribes, `vframe` has the model listen for the language, in stretches of up to 30 seconds (at most 12 of them, spread evenly over the span; silent ones are skipped; about two seconds each on the machine this was measured on), and **always says what it heard**, in one line on stderr:

```
vframe: detected language: pl (94% sure; 1 stretch checked)
```

- **With no `--language`, `vframe` never refuses on language.** It transcribes in the language most of the checked stretches sound like (the surer one on a tie), and says which. If the stretches disagree, or the model is not sure of them (under 70%), it adds a warning or a note saying so.
- **With `--language X`, it refuses audio that is clearly in another language, and writes no transcript.** "Clearly" is: in every stretch checked, the language the model thinks most likely is not X, and it is at least 50% sure. The refusal says what the model heard, exits `1`, and leaves the frames, instead of returning a transcript in the wrong language. If the model is unsure, or some stretch is X, it is not a refusal: the run goes on in X as asked, with a warning on stderr for the stretches that did not sound like X.
- **A model that only knows English** (whisper's `.en` files, which `--model` can point at) cannot tell languages apart, so there is nothing to check: `vframe` warns on stderr that the model is English-only and that speech in any other language will come out wrong, and transcribes as English. `--language` naming anything but `en` is refused for such a model, because it cannot do it.

**A run transcribes in one language, so a recording that switches language is not transcribed properly in both.** The engine is given one language for the whole run. Speech in the other language is not dropped: it comes out translated into the run's language, loosely and often wrongly, or as misheard sounds. The engine does not follow the switch. Measured with synthetic speech (a text-to-speech voice): one recording of 58 seconds, English for 17 seconds, then Polish for 26, then English for 14, so that the first switch falls inside the first 30-second window and the second inside the next:

| `--language` | What `vframe` did | The transcript |
|---|---|---|
| none | heard English in both stretches (60% to 69% sure), said it was not sure, transcribed as English | All 58 seconds are covered. The English parts are right. The Polish part is English that is a loose, partly wrong translation ("The train to Krakow is leaving from Peron on the second hour of the ninth morning"). |
| `en` | the same | the same transcript |
| `pl` | refused: it heard English in both stretches, and no transcript was written | The engine on its own, told `pl`, covers all 58 seconds too: the Polish part is right apart from misrecognized words, and the English parts become Polish that is a loose, partly wrong translation ("Dzisiaj jest bardzo mięso" for a sentence about the weather). |

So a recording that switches language is never refused for someone who named no language, and the transcript's language is the one most of it sounds like, but only that language's parts can be trusted. To get each language right, pull each language's span as its own run, with its own `--language`, and join the results yourself. The Polish span of the same recording, run alone, was heard as Polish (83% sure) and transcribed in Polish; the same span with `--language en` was refused. Cut across a switch (the first 29.5 seconds, which end in Polish), the Polish came out as English-looking sounds ("Yen dobre" for "Dzień dobry"), and `--language pl` was refused because the model heard English there too (77% sure). How the other language comes out, translated or as misheard sounds, depends on where the 30-second windows fall, and nothing here promises which.

**What this does not promise.** The Polish results above came from a synthetic voice and contained misspellings and misheard words even so, so nothing here promises accuracy on real speech in a noisy room, in Polish or any other language. The language check is the model's own guess from at most 30 seconds at a time. It can be unsure (the line says how sure) and it can be wrong, and speech in a noisy room, or music, may be heard as a language other than the one spoken. The check refuses only when it is at least 50% sure of another language in every stretch, so an unsure model lets a wrong `--language` through rather than refuse a right one.

### A transcript of the whole video

`--transcript` transcribes the span `<start>` to `<end>` of a `frames` pull, so a whole-video transcript is a `frames` pull whose span is the whole video. Two details of `frames` shape the recipe:

- `<end>` is only ever a frame if `<every>` lands exactly on it, and a frame at the very end of the video cannot be pulled (there is nothing after the last frame; `frames` fails with "past end of video?"). So do not let one land there: make `<every>` longer than the whole video. Then the only frame pulled is the one at `<start>`, and `<end>` can be the video's duration itself.
- `<end>` is not capped at the audio: a span that runs past the end is transcribed as far as the audio goes.

```bash
duration=$(ffprobe -v error -show_entries format=duration -of csv=p=0 talk.mp4)
vframe frames talk.mp4 0 "$duration" 1000000 -o out --transcript
```

The transcript is `out/talk/transcript-0.000-<duration>.txt` and `.srt` (with the duration to three decimals, as in every file name here), and the one frame is `out/talk/0.000/full.jpg`; delete that directory if you do not want it. A long video takes a while: the engine runs on your CPU, and `vframe` prints its progress as it goes. To transcribe only part of it, change `0` and the end, and keep `<every>` longer than the span.

### How it fails

It fails loudly and never leaves a partial or empty transcript behind. Each of these is an exit status of `1`, a `vframe: ...` message on stderr, and no transcript file:

- no model installed: the message names the path it looked at and gives the exact install command (nothing is fetched as a side effect);
- a model path you gave that does not exist, a corrupt or cut-short model file, or a file that is not a whisper.cpp model;
- `ffmpeg` or `ffprobe` missing, or a video with no audio stream (refused before anything is written);
- a CPU without the features above (refused before anything is written);
- a span that is silent or in which no speech is recognized: an empty transcript is never written;
- a `--language` that the audio is clearly not in (see [Languages](#languages)), or a `--language` other than English with an English-only model;
- an engine that repeats itself (the same text three times in a row), which is what a speech engine does when it loses its place in a long recording: the transcript would be wrong, so none is written. Pull a shorter span around it, or a different model.

Two things are not failures but are said on stderr, because the transcript is still written and may be incomplete:

- `vframe: warning: no speech recognized in <a>..<b> although there is sound there`: a stretch of 15 seconds or more that has sound in it and no recognized words. It may be music or a crowd, or it may be words the engine skipped; listen to it before trusting that the transcript has everything;
- `vframe: note: the audio ends at <t>s`: the span runs past the end of the audio, and the transcript covers only what is there.

The transcript is written to a temporary name beside its final place and renamed only when complete; the `.txt` and `.srt` appear together or not at all. A failure after the frames were pulled leaves the frames, as a failure partway through any `frames` run does.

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
| `VFRAME_WHISPER_MODEL` | (the installed model) | Speech model file for `--transcript`, unless `--model` is given |

A flag outranks its variable, and an empty variable counts as unset.

## Exit status

`0` on success and for `help`. `1` for every refusal and failure, with a `vframe: ...` line on stderr. If `ffprobe` itself fails while reading a frame's height for `--bands`, `vframe` exits with `ffprobe`'s own status. If the output's `<video_stem>` directory exists but cannot be listed, it exits `2`, as `ls` does. A write to a closed stdout pipe exits `141`, as a process killed by SIGPIPE does in a shell.

## Design

- **Seek before input** (`-ss` before `-i`) for speed on long videos, with **`-accurate_seek`** for frame-honest timestamps.
- **`-q:v 2`** by default: near-lossless JPEG (the encoder's default quality smears fine detail).
- **Variable framerate warning**: detects phone and gimbal footage whose frame timestamps will not land on exact frames.
- **Contained**: writes only under `<dir>/<video_stem>/` (frames in `<seconds>/`, transcripts beside them), and creates files with mode 0600 and directories with mode 0700. It never writes an audio or image temporary file: a transcript, and an installed model, are written under a hidden temporary name beside their final place and renamed when complete. Video names that would make an unsafe directory (empty, leading dot, containing `/` or control characters) and output directories that look like URLs are refused.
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

MIT. See `LICENSE`. A build with transcription also contains whisper.cpp and ggml (MIT) and, in the Linux binary, musl libc and the GCC C++ runtime; their notices are in `THIRD_PARTY_NOTICES.md`, which ships in every release tarball. The speech model is a separate file with its own publisher's license, and is not part of `vframe`.
