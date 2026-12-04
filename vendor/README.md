# vendor/

`whisper.cpp/` is the speech engine behind vframe's `transcribe` feature: the whisper.cpp release
**v1.9.6** (<https://github.com/ggml-org/whisper.cpp>, MIT), vendored unmodified.

- The upstream release tarball is pinned by SHA-256 in `scripts/vendor-whisper.sh`.
- `whisper.cpp.files` lists the files copied out of it: exactly what `build.rs` compiles (the
  whisper core, ggml's base and CPU backends for x86-64 and Apple Silicon, and the BLAS backend
  that uses Apple's Accelerate), plus the headers they include, plus `LICENSE`. Nothing else from
  upstream is here: no GPU backends, no examples, no tests, no models. One listed file is not
  compiled: `src/aneforge/whisper-aneforge.cpp`, the optional Apple Neural Engine backend, which
  loads a library named by an environment variable. `csrc/vframe_aneforge_stub.cpp` takes its
  place with upstream's own no-op entry points for other platforms, so the file stays byte-exact
  and only its header is used.
- `scripts/vendor-whisper.sh` refreshes the directory from the tarball; with `--check` it compares
  the directory with a fresh copy of the tarball and fails on any difference. CI runs the check.
- To move to another release, change the tag and hash in the script, re-run it, and review the
  diff against the previous release.

Nothing in `whisper.cpp/` is edited by hand. vframe's own code that talks to it is `csrc/` and
`src/transcribe/`.
