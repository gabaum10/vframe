#!/bin/sh
# Check that a build with transcription behaves exactly like a build without it when the new flag is
# not used: run the same command lines with both binaries, against stand-in ffmpeg and ffprobe
# programs, and compare exit status, standard output, standard error and the files left behind.
# Left out on purpose: `help`, to which the build with transcription adds a section, and the new
# flags and command themselves (`frames --transcript`, `--model`, `--language`, `model ...`), which
# only that build has. `frame` and `crop` do not take the new flags in either build, and that is
# compared. Both blind spots of a plain run are covered: a case with VFRAME_OUTPUT_DIR set (and
# one where -o outranks it), and cases where ffmpeg or ffprobe fails.
#
# Usage: compare-builds.sh PLAIN-VFRAME TRANSCRIBE-VFRAME
set -eu
plain=$(cd "$(dirname "${1:?usage: compare-builds.sh PLAIN FEATURE}")" && pwd)/$(basename "$1")
feature=$(cd "$(dirname "${2:?usage: compare-builds.sh PLAIN FEATURE}")" && pwd)/$(basename "$2")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin" "$work/vid"
printf 'x' > "$work/vid/game.mp4"
cat > "$work/bin/ffmpeg" <<'STUB'
#!/bin/sh
[ -n "${STUB_FFMPEG_FAIL:-}" ] && { echo "ffmpeg: stub failure" >&2; exit 1; }
for last; do :; done
printf 'stub-image\n' > "${last#file:}"
STUB
cat > "$work/bin/ffprobe" <<'STUB'
#!/bin/sh
case " $* " in
  *stream=height*) [ -n "${STUB_FFPROBE_FAIL:-}" ] && { echo "ffprobe: stub failure" >&2; exit 3; }; echo 48 ;;
  *stream=r_frame_rate*) echo 5/1 ;;
  *stream=avg_frame_rate*) echo 25/6 ;;
esac
STUB
chmod +x "$work/bin/ffmpeg" "$work/bin/ffprobe"

# What a case adds to the environment: `CASE_OUT` is the value of VFRAME_OUTPUT_DIR (empty by
# default, so a dropped -o fails the same way in both builds) and `CASE_ENV` is more NAME=VALUE words.
CASE_OUT=
CASE_ENV=
n=0
run_case() {
  n=$((n + 1))
  for which in plain feature; do
    d="$work/run-$which-$n"
    mkdir -p "$d"
    ( set +e; cd "$d" && env PATH="$work/bin:$PATH" LC_ALL=C HOME="$d" "VFRAME_OUTPUT_DIR=$CASE_OUT" $CASE_ENV \
        "$(eval echo \$$which)" "$@" > stdout.txt 2> stderr.txt < /dev/null; echo $? > status.txt
      find . -mindepth 1 ! -name stdout.txt ! -name stderr.txt ! -name status.txt ! -name tree.txt -print | sort > tree.txt )
    sed -i "s#$d#<D>#g" "$d/stdout.txt" "$d/stderr.txt" "$d/tree.txt"
  done
  for f in status.txt stdout.txt stderr.txt tree.txt; do
    if ! cmp -s "$work/run-plain-$n/$f" "$work/run-feature-$n/$f"; then
      echo "DIFFERENT $f for: $*" >&2
      diff "$work/run-plain-$n/$f" "$work/run-feature-$n/$f" >&2 || true
      exit 1
    fi
  done
  echo "same ($(cat "$work/run-plain-$n/status.txt")): $*"
}

# run_case with a different environment: with_env CASE_OUT CASE_ENV args...
with_env() {
  CASE_OUT=$1
  CASE_ENV=$2
  shift 2
  run_case "$@"
  CASE_OUT=
  CASE_ENV=
}

v="$work/vid/game.mp4"
run_case frame "$v" 14 -o out
run_case frame "$v" 1:05 -o out --bands --sharpen far
run_case frames "$v" 0 3 1 -o out
run_case frames "$v" 0 1 0.5 -o out --bands 20:60:20 -s full
run_case frames "$v" 0 9 1 --max-frames 3 -o out
run_case crop "$v" 5 100 100 -o out --size 20x10 -s
run_case frame "$v" 1 -o out --transcript
run_case frame "$v" 1 -o out --model x
run_case frame
run_case frames "$v" 0 3 --every 2
run_case frame "$work/vid/none.mp4" 1 -o out
run_case bogus
with_env envout "" frame "$v" 2
with_env envout "" frames "$v" 0 2 1 --bands
with_env envout "" frames "$v" 0 2 1 -o flagout
with_env "" "STUB_FFMPEG_FAIL=1" frame "$v" 3 -o out
with_env "" "STUB_FFMPEG_FAIL=1" frames "$v" 0 2 1 -o out
with_env "" "STUB_FFPROBE_FAIL=1" frame "$v" 1 -o out --bands
echo "no-flag behaviour is identical"
