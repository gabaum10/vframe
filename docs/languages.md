# Languages and limits

[vframe](../README.md) · [Install](install.md) · [Commands](commands.md) · [Transcription](transcription.md) · **Languages and limits** · [Design](design.md)

---

> [!IMPORTANT]
> **The short version.** A run transcribes in one language. A recording that switches language is not transcribed properly in both: the other language comes out translated, misheard, or, on a short switch, not at all. Only a dropped stretch is warned about. For a mixed recording, transcribe each language's span as its own run with its own `--language`. Nothing here promises accuracy on real speech in a noisy room.

## Detection and `--language`

The approved model is multilingual: it detects the spoken language and transcribes in many languages, English included (`--language` takes any code whisper.cpp knows). It is a `small` model, quantized to q8_0, and what it gets right in one language says little about another.

Before it transcribes, `vframe` has the model listen for the language, in stretches of up to 30 seconds (at most 12 of them, spread evenly over the span; silent ones are skipped; about two seconds each on the machine this was measured on), and **always says what it heard**, in one line on stderr:

```
vframe: detected language: pl (94% sure; 1 stretch checked)
```

- **With no `--language`, `vframe` never refuses on language.** It transcribes in the language most of the checked stretches sound like (the surer one on a tie), and says which. If the stretches disagree, or the model is not sure of them (under 70%), it adds a warning or a note saying so.
- **With `--language X`, it refuses audio that is clearly in another language, and writes no transcript.** "Clearly" is: in every stretch checked, the language the model thinks most likely is not X, and it is at least 50% sure. The refusal says what the model heard, exits `1`, and leaves the frames, instead of returning a transcript in the wrong language. If the model is unsure, or some stretch is X, it is not a refusal: the run goes on in X as asked, with a warning on stderr for the stretches that did not sound like X.
- **A model that only knows English** (whisper's `.en` files, which `--model` can point at) cannot tell languages apart, so there is nothing to check: `vframe` warns on stderr that the model is English-only and that speech in any other language will come out wrong, and transcribes as English. `--language` naming anything but `en` is refused for such a model, because it cannot do it.

The 50% and 70% lines rest on one synthetic clip, the mixed recording below; they were not tuned on real recordings. On that clip the less sure stretch came out between 51% and 59%, just above the 50% line, so the `--language pl` refusal in the table is close to its edge.

## A recording that switches language

**A run transcribes in one language, so a recording that switches language is not transcribed properly in both.** The engine is given one language for the whole run, and it does not follow a switch. Speech in the other language comes out translated into the run's language, loosely and often wrongly, or as misheard sounds, or, on a short stretch, it is dropped altogether: nothing of it is in the transcript. Dropped speech is the one case `vframe` can see, and it warns about it (see [A short switch](#a-short-switch-the-other-languages-span-can-be-dropped)); translated or misheard speech is text, and nothing flags it.

For a recording that mixes languages, transcribe each language's span as its own run with its own `--language`, or name none and let `vframe` use the language most of the checked stretches sound like. Naming a language that is not the top language in any checked stretch is refused, even if part of the recording is in it, because forcing it would garble the rest.

Measured with synthetic speech (a text-to-speech voice): one recording of 58 seconds, English for 17 seconds, then Polish for about 26½, then English for 14, so that the first switch falls inside the first 30-second window and the second inside the next:

| `--language` | What `vframe` did | The transcript |
|---|---|---|
| none | heard English in both stretches (51% to 69% sure on one machine, 59% to 69% on another machine and an earlier take of the clip: the synthetic voice changes with the espeak-ng build), said it was not sure, transcribed as English | Text runs from the first second to the last. The English parts are right. The Polish part is English that is a loose, partly wrong translation ("The train to Krakow is leaving from Peron on the second hour of the ninth morning"). |
| `en` | the same | the same transcript |
| `pl` | refused: it heard English in both stretches, and no transcript was written | The engine on its own, told `pl`, has text from the first second to the last too: the Polish part is right apart from misrecognized words, and the English parts become Polish that is a loose, partly wrong translation ("Dzisiaj jest bardzo mięso" for a sentence about the weather). |

The percentages and quoted words above are from one machine; on another, with a different espeak-ng build, the same clip gave the same refusals and transcript languages, with sureness a few points to ten points different and different words in the translated parts.

So a recording that switches language is never refused for someone who named no language, and the transcript's language is the one most of it sounds like, but only that language's parts can be trusted, and on a short switch the other language's part may not be there at all. To get each language right, pull each language's span as its own run, with its own `--language`, and join the results yourself. The Polish span of the same recording, run alone, was heard as Polish (76% to 83% sure) and transcribed in Polish; the same span with `--language en` was refused. Cut across a switch (the first 29.5 seconds, which end in Polish), the Polish came out as English-looking sounds ("Yen dobre" for "Dzień dobry"), and `--language pl` was refused because the model heard English there too (77% sure). How the other language comes out, translated or as misheard sounds, depends on where the 30-second windows fall, and nothing here promises which.

> [!WARNING]
> **What this does not promise.** The Polish results above came from a synthetic voice and contained misspellings and misheard words even so, so nothing here promises accuracy on real speech in a noisy room, in Polish or any other language.
>
> The language check is the model's own guess from at most 30 seconds at a time. It mostly reflects the start of each stretch: on the recording above, 13 seconds of Polish at the end of the first stretch were heard as about 2% Polish. A switch can go unnoticed, so the switch warning is not a promise that a recording does not switch. The check can be unsure (the line says how sure) and it can be wrong, and speech in a noisy room, or music, may be heard as a language other than the one spoken. It refuses only when it is at least 50% sure of another language in every stretch, so an unsure model lets a wrong `--language` through rather than refuse a right one.

## A short switch: the other language's span can be dropped

On a short recording the other language's span can vanish from the transcript, with no sign of it in the text. Measured with synthetic speech (espeak-ng's own speaking rate): an English sentence of 5.1 seconds, then a Polish sentence of 4.5 seconds, 9.6 seconds in all, with no `--language`. The engine heard English (73% sure, one stretch checked) and the transcript held only the English sentence: its one segment ended at 4.88 seconds, and nothing at all of the Polish. The same Polish span run alone with `--language pl` was transcribed in Polish. The result is not stable across encodings of the same speech: the same two sentences in another encoding of the audio came out with the Polish as misheard English-looking sounds instead, which is text, so there was nothing to warn about.

`vframe` cannot tell what was said, but it can tell that there was sound where no words were recognized. So a stretch with no recognized speech is reported on stderr when it is **3 seconds or more long and has sound in it**, wherever it falls: before the first words, between two segments, or after the last, up to the end of the span. On the recording above, the run exits `0`, writes the transcript, and says:

```
vframe: warning: no speech recognized in 4.880..9.553 although there is sound there; the transcript may be missing words in that stretch. If the recording switches language, run that span on its own with its own --language
```

The times are times in the video, so they can be used as the `<start>` and `<end>` of the next run, with `--language` naming the language of that span. It is a warning, never a refusal: a recording that switches language is not refused for someone who named no language, and the transcript that was made is still written.

"Has sound in it" is a loudness test and nothing more: at least one second of the stretch, counted in tenths of a second, is at about -40 dBFS RMS or louder. Silence, and a quiet room, a fan or hiss quieter than about -40 dBFS, do not warn, and neither does a click or a cough. How loud a room comes out depends on the recording: a phone or camera that turns up a quiet room can lift its noise past that line, and then it warns like any other sound. **It cannot tell speech from other sound.** Music, applause, a crowd, and loud background noise are as loud as speech and warn as well, whenever the engine writes nothing for them (with the built-in engine it wrote nothing for a synthetic chord, for pink noise and for applause-like noise, and each of them warned), so a warning means "listen to this stretch", not "words are missing". The three seconds and the loudness line are judgment calls, not measurements, and were not tuned on real recordings: three seconds is longer than the pauses between sentences of ordinary speech, and short enough for a dropped sentence of four or five seconds to count. A dropped stretch shorter than 3 seconds, or one with less than a second of sound in it (a single short word), is not reported.
