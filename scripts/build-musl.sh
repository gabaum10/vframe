#!/bin/sh
# Build, or test, the static Linux binary with the speech engine, inside an Alpine Linux container.
#
# Alpine's compiler and C++ library are built for musl, so C, C++ and Rust all link against one
# libc and the result is a single static executable that runs on any x86-64 Linux, glibc or not.
#
# Run it inside an `alpine` container with the checkout mounted (read-only is fine) and an output
# directory mounted writable:
#
#   mkdir -p out    # first: docker creates a missing one as root
#   docker run --rm -v "$PWD":/build-src:ro -v "$PWD/out":/out -e RUST_TOOLCHAIN=1.97.1 \
#       alpine@sha256:49340b346798875b5592e5d420241f2f9cfba5f47e62ebb1446a1b34734e898f \
#       sh /build-src/scripts/build-musl.sh build
#
# That image is alpine:3.22, named by digest (the workflows use the same one): a tag can be moved, a
# digest cannot. To look a digest up again, ask the registry for the tag's manifest list and read the
# `docker-content-digest` header, or hash the body it returns:
#
#   token=$(curl -fsS "https://auth.docker.io/token?service=registry.docker.io&scope=repository:library/alpine:pull" | jq -r .token)
#   curl -fsSI -H "Authorization: Bearer $token" \
#       -H "Accept: application/vnd.oci.image.index.v1+json" \
#       https://registry-1.docker.io/v2/library/alpine/manifests/3.22
#
# `build` leaves the binary at /out/vframe (and cargo's build directory in /out/target).
#
# What it writes under /out is given to whoever owns /out, when it ends and also when it fails, so a
# rootful engine does not leave root-owned files behind on the host. (A container that is killed
# outright gets no chance to.) Under rootless podman /out already belongs to the container's root and
# nothing is changed.
#
# `test` runs the unit tests and the transcription cases with the engine on, against the musl build. It also needs
# VFRAME_TEST_MODEL, the path (inside the container) of the approved model file.
set -eu

: "${RUST_TOOLCHAIN:?set RUST_TOOLCHAIN to the Rust version to build with}"
src=${SRC:-/build-src}
out=${OUT:-/out}
target=x86_64-unknown-linux-musl

mode=${1:-build}
case "$mode" in build | test) ;; *) echo "usage: $0 build|test" >&2; exit 2 ;; esac

hand_back() {
  [ -d "$out" ] || return 0
  [ "$(stat -c %u "$out")" != "$(id -u)" ] || return 0
  owner=$(stat -c %u:%g "$out")
  for made in "$out/target" "$out/vframe"; do
    [ -e "$made" ] || continue
    chown -R -h "$owner" "$made" || echo "warning: could not give $made to $owner" >&2
  done
}
trap hand_back EXIT

apk add --no-cache build-base curl rustup >/dev/null
if [ "$mode" = test ]; then
  # the tools the real-engine cases need: ffmpeg to make and read clips, espeak-ng to speak in them
  apk add --no-cache ffmpeg espeak-ng >/dev/null
fi
rustup-init -y --profile minimal --default-toolchain "$RUST_TOOLCHAIN" --no-modify-path >/dev/null 2>&1
export PATH="$HOME/.cargo/bin:$PATH"
rustc --version
g++ --version | head -n 1

export CARGO_TARGET_DIR="$out/target"
# keep the checkout, the build directory and the tool directories out of the binary
export RUSTFLAGS="--remap-path-prefix=$src=/build --remap-path-prefix=$HOME/.cargo=/cargo --remap-path-prefix=$HOME/.rustup=/rustup"
cd "$src"
if [ "$mode" = test ]; then
  # the engine and its unit tests, and every transcription case; the rest of the suite runs on the
  # distribution runners (it depends on how a given ffmpeg words its warnings)
  # not exec: the shell has to outlive cargo to hand /out back
  cargo test --release --locked --features transcribe --target "$target" --lib --test transcribe
  exit
fi
cargo build --release --locked --features transcribe --target "$target"
cp "$CARGO_TARGET_DIR/$target/release/vframe" "$out/vframe"
ls -l "$out/vframe"
