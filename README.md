<p align="center"><img src="docs/hero.png" width="840" alt="A strip of seven grayscale frames from a zooming Mandelbrot test clip, pulled every 1.5 seconds by vframe frames, each labelled with its output path, 0.000/full.jpg through 9.000/full.jpg."></p>

<h1 align="center">vframe</h1>
<p align="center"><b>Pull still frames out of video, and the words spoken over them.</b><br>
One timestamp, an interval, three horizontal bands, or a box around a point. Sharpened if you ask. A transcript, made on your machine, if you want one.</p>
<p align="center"><sub>One self-contained binary · drives <code>ffmpeg</code> · speech-to-text built in · Linux x86-64 and macOS Apple Silicon · MIT</sub></p>

<p align="center"><a href="#quick-start">Quick start</a> · <a href="docs/commands.md">Commands</a> · <a href="docs/transcription.md">Transcription</a> · <a href="docs/languages.md">Languages and limits</a> · <a href="docs/README.md">All docs</a></p>

---

## At a glance

```bash
export VFRAME_OUTPUT_DIR=frames
vframe frame  clip.mp4 1:30                          # one frame
vframe frames clip.mp4 0 60 5                        # a frame every 5 seconds
vframe frame  clip.mp4 1:30 --bands --sharpen far    # the frame plus three band crops
vframe crop   clip.mp4 1:30 960 200                  # a box centered on a point
vframe frames clip.mp4 0 60 5 --transcript           # the frames, plus what is said from 0 to 60
```

Every frame lands at `<dir>/<video_stem>/<seconds>/`, so `5`, `0:05` and `5.000` all mean the same folder. A transcript lands beside them, in `<dir>/<video_stem>/`. What bands and crops look like: [Commands](docs/commands.md#bands-and-sharpening).

## Quick start

From nothing to a transcript, on Linux x86-64 or a Mac with Apple Silicon. Other systems, building from source, and the macOS quarantine flag: [Install](docs/install.md).

**1. Get `curl`.** A minimal Debian or Ubuntu does not have it; a Mac does. As root (or put `sudo` in front):

<!-- proof:curl-linux:begin -->
```bash
apt-get update
apt-get install -y curl ca-certificates
```
<!-- proof:curl-linux:end -->

**2. Install `vframe`** from the release, checking it against `SHA256SUMS`:

<!-- proof:install:begin -->
```bash
version=v0.3.1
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

**3. Get `ffmpeg`.** It and its `ffprobe` are what `vframe` runs; `curl` is only for the model download. On Debian and Ubuntu, as root (or put `sudo` in front), with `curl` for the model download:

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

**4. Install the speech model, then transcribe.** The model is a one-time download of about 264 MB, checked against a SHA-256 built into `vframe`. `clip.mp4` is any video with speech in it; `0` and `10` are the start and end of the span, in seconds, and `5` is the gap between frames:

<!-- proof:transcribe:begin -->
```bash
vframe model install
vframe frames clip.mp4 0 10 5 -o out --transcript
cat out/clip/transcript-0.000-10.000.txt
```
<!-- proof:transcribe:end -->

Frames alone need everything but step 4.

> [!IMPORTANT]
> **One language per run.** A recording that switches language is not transcribed properly in both: the other language comes out translated, misheard, or, on a short switch, not at all. Nothing here promises accuracy on real speech in a noisy room. What was measured, and how to transcribe a mixed recording: [Languages and limits](docs/languages.md).

## Docs

The release tarball carries this page only; the pages below are in the repository on GitHub.

| Page | For |
|------|-----|
| [Install](docs/install.md) | Release tarballs, the macOS quarantine flag, building from source, what it needs at run time |
| [Commands](docs/commands.md) | The full usage as `vframe help` prints it, output files, bands and sharpening, exit status |
| [Transcription](docs/transcription.md) | The speech model, CPU and memory needs, a whole-video transcript, how it fails |
| [Languages and limits](docs/languages.md) | Language detection, mixed-language recordings, the short-switch warning, what this does not promise |
| [Design](docs/design.md) | Why it is built the way it is, wrapping it, the old shell version |

## License

MIT. See [LICENSE](LICENSE). A build with transcription also contains whisper.cpp and ggml (MIT) and, in the Linux binary, musl libc and the GCC C++ runtime; their notices are in [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md), which ships in every release tarball. The speech model is a separate file with its own publisher's license, and is not part of `vframe`.
