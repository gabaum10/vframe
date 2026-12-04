# Transcription

[vframe](../README.md) · [Install](install.md) · [Commands](commands.md) · **Transcription** · [Languages and limits](languages.md) · [Design](design.md)

---

`frames` takes `--transcript`, which also writes what is said between `<start>` and `<end>`, using a speech engine (whisper.cpp) that is part of the program. The transcript is made on your machine, from the same span of the video the frames come from. Audio never leaves your machine.

The shortest path from nothing to a transcript is the [Quick start](../README.md#quick-start). Before you rely on a transcript of a recording in more than one language, read [Languages and limits](languages.md).

## What it needs

- **A `vframe` built with transcription.** Every release binary is. A build from source needs `--features transcribe` (see [From source](install.md#from-source)); without it `--transcript` is an unknown flag.
- **`ffmpeg` and `ffprobe` on your `PATH`**, as for everything else. They decode the audio, through a pipe: no audio file is written.
- **A CPU the engine can use.** On x86-64, one with AVX2, FMA, F16C and BMI2 (Intel Haswell, 2013, or AMD Excavator, 2015, and anything newer). On a Mac, Apple Silicon. `vframe` checks before it uses the engine and, if the CPU lacks them, says which features are missing and does nothing; the frame commands run on any x86-64 CPU either way.
- **A speech model file**, which is not part of `vframe` and is never downloaded unless you ask. `vframe model install` fetches the approved one (whisper `small`, quantized to q8_0: 264,464,607 bytes, about 264 MB; multilingual: it detects the spoken language and transcribes in many languages, English included), once, and needs `curl` for that and for nothing else. If you would rather not use `curl`, download the file yourself and install it from disk, as below.
- **Memory** for the audio of the span: about 230 MB per hour of video, plus the model's own size.

## The model

`vframe model install` downloads the approved model, checks its SHA-256 against the value built into `vframe`, and installs it only if they match. It prints where it went (`vframe model path` prints it again; `vframe model status` says whether it is installed and verified). The model lives in the per-user data directory: `$XDG_DATA_HOME/vframe/models` or `~/.local/share/vframe/models` on Linux, `~/Library/Application Support/vframe/models` on macOS.

### Installing it without `curl`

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

A file with any other hash is refused and nothing is installed. To use a different whisper.cpp `ggml` model for one run, point `--model PATH` (or `VFRAME_WHISPER_MODEL`) at it; `vframe` does not check those files against anything. If that model is one of whisper's English-only `.en` files, `vframe` says so: see [Languages](languages.md). The model a run uses is the first one named of: `--model`, `VFRAME_WHISPER_MODEL`, the installed model. A named file that is missing is an error; `vframe` never falls back to the next one.

## What you get

```
out/clip/transcript-0.000-10.000.txt    one line per segment of speech
out/clip/transcript-0.000-10.000.srt    the same, as SubRip, with times
```

The times are times in the video (a span that starts at `1:00` has its first words near `00:01:00`), the same clock as the frame directories. The frames are pulled first, exactly as without the flag, and then the transcript.

`--language CODE` names the spoken language (`en`, `pl`, `de`, ...); by default `vframe` detects it. A code the engine does not know is refused before anything is written. What happens with languages: [Languages and limits](languages.md).

## A transcript of the whole video

`--transcript` transcribes the span `<start>` to `<end>` of a `frames` pull, so a whole-video transcript is a `frames` pull whose span is the whole video. Two details of `frames` shape the recipe:

- `<end>` is only ever a frame if `<every>` lands exactly on it, and a frame at the very end of the video cannot be pulled (there is nothing after the last frame; `frames` fails with "past end of video?"). So do not let one land there: make `<every>` longer than the whole video. Then the only frame pulled is the one at `<start>`, and `<end>` can be the video's duration itself.
- `<end>` is not capped at the audio: a span that runs past the end is transcribed as far as the audio goes.

```bash
duration=$(ffprobe -v error -show_entries format=duration -of csv=p=0 talk.mp4)
vframe frames talk.mp4 0 "$duration" 1000000 -o out --transcript
```

The transcript is `out/talk/transcript-0.000-<duration>.txt` and `.srt` (with the duration to three decimals, as in every file name here), and the one frame is `out/talk/0.000/full.jpg`; delete that directory if you do not want it. A long video takes a while: the engine runs on your CPU, and `vframe` prints its progress as it goes. To transcribe only part of it, change `0` and the end, and keep `<every>` longer than the span.

## How it fails

It fails loudly and never leaves a partial or empty transcript behind. Each of these is an exit status of `1`, a `vframe: ...` message on stderr, and no transcript file:

- **No model installed.** The message names the path it looked at and gives the exact install command (nothing is fetched as a side effect).
- **A bad model.** A model path you gave that does not exist, a corrupt or cut-short model file, a damaged one that still loads but computes not-a-number values (it is refused in seconds, before any decoding), or a file that is not a whisper.cpp model.
- **Nothing to decode.** `ffmpeg` or `ffprobe` missing, or a video with no audio stream (refused before anything is written).
- **The wrong CPU.** A CPU without the features above (refused before anything is written).
- **No speech.** A span that is silent or in which no speech is recognized: an empty transcript is never written.
- **The wrong language.** A `--language` that the audio is clearly not in (see [Languages](languages.md)), or a `--language` other than English with an English-only model.
- **A looping engine.** An engine that repeats itself (the same text three times in a row), which is what a speech engine does when it loses its place in a long recording: the transcript would be wrong, so none is written. Pull a shorter span around it, or a different model.

Two things are not failures but are said on stderr, because the transcript is still written and may be incomplete:

- `vframe: warning: no speech recognized in <a>..<b> although there is sound there`: a stretch of 3 seconds or more that has sound in it and no recognized words, one range per stretch, in video time. It may be music, applause or a crowd, or it may be words the engine skipped, such as a short stretch in another language than the rest; listen to it before trusting that the transcript has everything. If the recording switches language, run that span on its own with its own `--language` (see [A short switch](languages.md#a-short-switch-the-other-languages-span-can-be-dropped)).
- `vframe: note: the audio ends at <t>s`: the span runs past the end of the audio, and the transcript covers only what is there.

The transcript is written to a temporary name beside its final place and renamed only when complete; the `.txt` and `.srt` appear together or not at all. A failure after the frames were pulled leaves the frames, as a failure partway through any `frames` run does.
