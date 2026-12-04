# Third-party notices

vframe is MIT licensed (`LICENSE`). The release binaries, and any build with the `transcribe`
feature, also contain the software below. Each is under a license that permits inclusion in an MIT
program; the notices they ask to be carried follow.

## whisper.cpp and ggml (MIT)

The speech engine. Vendored at release v1.9.6 in `vendor/whisper.cpp/`, exactly as published
(`scripts/vendor-whisper.sh --check` compares it with the upstream tarball). Its license, verbatim:

```
MIT License

Copyright (c) 2023-2026 The ggml authors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## YaRN rotary-embedding code (MIT), inside ggml's CPU backend

`vendor/whisper.cpp/ggml/src/ggml-cpu/ops.cpp` carries the notice "MIT licensed. Copyright (c) 2023
Jeffrey Quesnelle and Bowen Peng." for its YaRN code. Under the same MIT terms as above, with that
copyright holder in place of the ggml authors.

## musl libc (MIT), in the Linux binary

The Linux release binary is statically linked against musl libc, Copyright (c) 2005-2020 Rich
Felker, et al., under the MIT license. The notice and the list of contributors are in musl's
`COPYRIGHT` file: <https://git.musl-libc.org/cgit/musl/tree/COPYRIGHT>.

## GCC runtime libraries (GPL-3.0-or-later with the GCC Runtime Library Exception), in the Linux binary

The Linux release binary statically links libstdc++ and libgcc. Their license carries the GCC
Runtime Library Exception, which allows linking them into a program under any license:
<https://www.gnu.org/licenses/gcc-exception-3.1.html>.

## macOS

The macOS binary links Apple's system libraries and the Accelerate framework dynamically. Nothing
of them is redistributed.

## The speech model

The speech model is not part of vframe, this repository or any release: it is a separate download
under its publisher's own license.
