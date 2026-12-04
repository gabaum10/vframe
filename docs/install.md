# Install

[vframe](../README.md) · **Install** · [Commands](commands.md) · [Transcription](transcription.md) · [Languages and limits](languages.md) · [Design](design.md)

---

## From a release

Each release has one tarball per platform and a `SHA256SUMS` file:

| Platform | Tarball |
|----------|---------|
| Linux, x86-64 (static) | `vframe-<version>-x86_64-unknown-linux-musl.tar.gz` |
| macOS, Apple Silicon | `vframe-<version>-aarch64-apple-darwin.tar.gz` |

Download the tarball for your platform and `SHA256SUMS`, verify, unpack and put the binary on your `PATH`. The steps, `curl` included, are in the [Quick start](../README.md#quick-start); they are the same on Linux and macOS, apart from the `target=` line. The release workflow runs those steps as written on a bare Debian and a bare Mac before a release is published, with the download address pointed at the tarball it has just built.

> [!NOTE]
> **macOS.** The binary is not signed or notarized. A file downloaded with `curl` runs as is. A file downloaded with a web browser carries a quarantine flag, and Gatekeeper will refuse to run it ("cannot be opened because the developer cannot be verified"). After checking the checksum, if it is flagged (`xattr -l ~/.local/bin/vframe` lists `com.apple.quarantine`), clear the flag once:
>
> ```bash
> xattr -d com.apple.quarantine ~/.local/bin/vframe
> ```
>
> Or build from source, below.

## From source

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

## What it needs

- **`ffmpeg` and `ffprobe` on your `PATH`.** These are the only programs `vframe` runs, apart from `curl`, which only `vframe model install` runs (see [Transcription](transcription.md)). It does not use a shell, `awk`, `sed` or any coreutils program, and the Linux build is statically linked, so it also runs on distributions without a standard C library layout (NixOS, Alpine, minimal containers).
- A video file `ffmpeg` can read.
- For transcription only: a speech model file (a one-time download), and `curl` if you let `vframe` do that download for you. Nothing else. The release binaries include the speech engine; a build from source includes it only if you ask for it. The CPU and memory it needs: [Transcription](transcription.md#what-it-needs).
- A Unix-like system. Pre-built binaries are provided for Linux on x86-64 and for macOS on Apple Silicon; anything else can build from source. Windows is not supported.

`vframe` never reads your standard input, so it is safe inside a `while read` loop.
