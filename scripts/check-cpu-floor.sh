#!/bin/sh
# Prove the cost of the speech engine's CPU floor stays inside the transcription path: run a built
# Linux x86-64 binary under QEMU as older CPUs and check that
#
#   * on a plain x86-64 CPU (no SSE4.2 even) and on Nehalem (SSE4.2, no AVX) the program starts, the
#     frame commands work, and --transcript refuses by naming the missing CPU features, writing
#     nothing;
#   * on a Haswell CPU the same --transcript run gets past the CPU check (it stops at the model
#     file, which this check does not have).
#
# Usage: check-cpu-floor.sh PATH-TO-VFRAME. Needs qemu-x86_64 (user mode) and ffmpeg.
set -eu
bin=$(cd "$(dirname "${1:?usage: check-cpu-floor.sh VFRAME}")" && pwd)/$(basename "$1")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
ffmpeg -nostdin -v error -f lavfi -i testsrc=size=64x48:rate=5:duration=4 -f lavfi -i sine=frequency=440:duration=4 -c:v mpeg4 -c:a aac -shortest clip.mp4

for cpu in qemu64 Nehalem; do
  echo "== $cpu"
  qemu-x86_64 -cpu "$cpu" "$bin" help | head -n 1
  rm -rf out
  qemu-x86_64 -cpu "$cpu" "$bin" frames clip.mp4 0 2 2 -o out
  test -s out/clip/0.000/full.jpg && test -s out/clip/2.000/full.jpg
  rm -rf out
  if qemu-x86_64 -cpu "$cpu" "$bin" frames clip.mp4 0 2 2 -o out --transcript --model /nonexistent/model.bin 2> err.txt; then
    echo "--transcript succeeded on $cpu" >&2
    exit 1
  fi
  cat err.txt
  grep -q 'this CPU cannot run the speech engine: it lacks .*avx2' err.txt
  test ! -e out || { echo "the refusal wrote $PWD/out" >&2; exit 1; }
done

echo "== Haswell"
rm -rf out
if qemu-x86_64 -cpu Haswell "$bin" frames clip.mp4 0 2 2 -o out --transcript --model /nonexistent/model.bin 2> err.txt; then
  echo "--transcript succeeded without a model" >&2
  exit 1
fi
cat err.txt
grep -q 'speech model not found' err.txt
if grep -q 'CPU cannot run' err.txt; then
  echo "Haswell was refused by the CPU check" >&2
  exit 1
fi
echo "cpu floor: ok"
