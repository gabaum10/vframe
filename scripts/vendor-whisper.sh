#!/bin/sh
# Copy the pinned whisper.cpp release into vendor/whisper.cpp/, or check that the copy in the
# repository is exactly what upstream published.
#
#   scripts/vendor-whisper.sh           refresh vendor/whisper.cpp/ from the release tarball
#   scripts/vendor-whisper.sh --check   compare vendor/whisper.cpp/ with the release tarball;
#                                       exit non-zero on any difference
#
# Needs: curl, tar, and sha256sum (or shasum). The tarball's SHA-256 is pinned below, so a changed
# or substituted download is refused before anything is copied.
set -eu

TAG=v1.9.6
SHA256=7ab15dc88022d2425ad94dcffd8abbf1b6d7018089b4e48d6b40780738e0b445
URL="https://github.com/ggml-org/whisper.cpp/archive/refs/tags/$TAG.tar.gz"

root=$(cd "$(dirname "$0")/.." && pwd)
dest="$root/vendor/whisper.cpp"
list="$root/vendor/whisper.cpp.files"
mode=${1:-refresh}
case "$mode" in refresh | --check) ;; *) echo "usage: $0 [--check]" >&2; exit 2 ;; esac

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

curl -fsSL -o "$work/src.tar.gz" "$URL"
if command -v sha256sum >/dev/null 2>&1; then
  got=$(sha256sum "$work/src.tar.gz" | cut -d' ' -f1)
else
  got=$(shasum -a 256 "$work/src.tar.gz" | cut -d' ' -f1)
fi
if [ "$got" != "$SHA256" ]; then
  echo "the $TAG tarball has sha256 $got, expected $SHA256" >&2
  exit 1
fi
mkdir "$work/up"
tar -xzf "$work/src.tar.gz" -C "$work/up" --strip-components=1

mkdir "$work/out"
grep -v '^#' "$list" | grep -v '^$' | while IFS= read -r f; do
  mkdir -p "$work/out/$(dirname "$f")"
  cp "$work/up/$f" "$work/out/$f"
done

if [ "$mode" = --check ]; then
  diff -r "$work/out" "$dest"
  echo "vendor/whisper.cpp matches whisper.cpp $TAG"
else
  rm -rf "$dest"
  mkdir -p "$dest"
  cp -R "$work/out/." "$dest/"
  echo "vendored whisper.cpp $TAG into vendor/whisper.cpp"
fi
