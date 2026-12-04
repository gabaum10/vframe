// The boundary between vframe (Rust) and the whisper.cpp speech engine.
//
// Rust calls only the functions in this file, through a plain C interface. Every one of them
// catches every C++ exception and turns it into an error code and a message, so nothing foreign
// ever unwinds into Rust. This file is built with the baseline x86-64 flags (no AVX2): the only
// code in the program built for newer CPUs is the ggml CPU backend, and it runs only after Rust has
// checked that the CPU has the features it needs.
//
// Interface summary (all return 0 on success unless noted; `err` receives a NUL-terminated message
// of at most `errlen` bytes on failure):
//   vfw_init      load a model file
//   vfw_lang_known   1 if a language code is one the engine knows, else 0
//   vfw_is_multilingual   1 if the loaded model can detect and transcribe other languages than English
//   vfw_detect    detect the spoken language of (the first 30 s of) the samples
//   vfw_check     one encoder pass and one decoder step, to prove the model gives numbers (any model)
//   vfw_run       transcribe 16 kHz mono float samples
//   vfw_n_segments / vfw_segment   read the result
//   vfw_free      release the model
//   vfw_selftest_exception   proves a thrown C++ exception comes back as an error code

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <exception>
#include <mutex>
#include <new>
#include <string>
#include <vector>

#if defined(__linux__)
#include <pthread.h>
#endif
#include <unistd.h>

#include "ggml.h"
#include "whisper.h"

namespace {

std::mutex g_log_mutex;
std::string g_last_error;  // the engine's most recent error-level log line

void log_callback(ggml_log_level level, const char * text, void *) {
    if (level != GGML_LOG_LEVEL_ERROR || text == nullptr) {
        return;
    }
    std::string line(text);
    while (!line.empty() && (line.back() == '\n' || line.back() == '\r' || line.back() == ' ')) {
        line.pop_back();
    }
    if (line.empty()) {
        return;
    }
    std::lock_guard<std::mutex> lock(g_log_mutex);
    g_last_error = line;
}

std::string take_last_error() {
    std::lock_guard<std::mutex> lock(g_log_mutex);
    std::string s;
    s.swap(g_last_error);
    return s;
}

// ggml calls this before it aborts the process on an internal failure. The default behaviour
// prints a backtrace by running a debugger, if one is installed; this prints one line instead.
void abort_callback(const char * message) {
    static const char head[] = "vframe: internal error in the speech engine: ";
    ssize_t r = write(2, head, sizeof(head) - 1);
    if (message != nullptr) {
        r = write(2, message, strlen(message));
    }
    r = write(2, "\n", 1);
    (void) r;
}

void put_error(char * err, size_t errlen, const std::string & msg) {
    if (err == nullptr || errlen == 0) {
        return;
    }
    size_t n = msg.size() < errlen - 1 ? msg.size() : errlen - 1;
    memcpy(err, msg.data(), n);
    err[n] = '\0';
}

// Run `f` and convert any C++ exception into error code 2 with a message.
template <typename F>
int guarded(char * err, size_t errlen, F f) {
    try {
        return f();
    } catch (const std::exception & e) {
        put_error(err, errlen, std::string("the speech engine raised an exception: ") + e.what());
    } catch (...) {
        put_error(err, errlen, "the speech engine raised an unknown exception");
    }
    return 2;
}

void prepare_process() {
    static bool done = false;
    if (done) {
        return;
    }
    done = true;
    // Never let the engine start a debugger or print a backtrace on its own.
    setenv("GGML_NO_BACKTRACE", "1", 1);
    // whisper.cpp reads this variable on Apple Silicon to switch to an optional encoder that loads
    // a library the variable names. That code is not built into vframe (csrc/vframe_aneforge_stub.cpp),
    // and a variable left over from another tool must not turn into a failed model load here.
    unsetenv("ANEFORGE_ENCODER");
    ggml_set_abort_callback(abort_callback);
    whisper_log_set(log_callback, nullptr);
#if defined(__linux__)
    // The engine runs its workers on threads with the default stack size, which is only 128 KiB on
    // musl libc. Give every thread the 8 MiB that glibc gives.
    pthread_attr_t attr;
    if (pthread_attr_init(&attr) == 0) {
        pthread_attr_setstacksize(&attr, 8u * 1024u * 1024u);
        pthread_setattr_default_np(&attr);
        pthread_attr_destroy(&attr);
    }
#endif
}

// What a model that loads but computes nothing but NaN (a damaged file whose header still parses)
// is called in every message about it.
const char kUnusable[] = "the speech model gives no usable output (not a number): the file is damaged";

typedef void (*progress_fn)(int percent);

struct progress_state {
    progress_fn fn;
    int last;
};

void on_progress(struct whisper_context *, struct whisper_state *, int progress, void * user_data) {
    progress_state * st = static_cast<progress_state *>(user_data);
    if (st == nullptr || st->fn == nullptr) {
        return;
    }
    // The engine's own figure can stray outside 0..100 (seen: 273); what reaches the caller never does.
    progress = progress < 0 ? 0 : (progress > 100 ? 100 : progress);
    if (progress >= st->last + 10 || (progress >= 100 && st->last < 100)) {
        st->last = progress;
        st->fn(progress);
    }
}

[[noreturn]] void throw_for_selftest() {
    throw std::bad_alloc();
}

}  // namespace

struct vfw_ctx {
    whisper_context * ctx;
};

extern "C" {

int vfw_init(const char * model_path, vfw_ctx ** out, char * err, size_t errlen) {
    return guarded(err, errlen, [&]() -> int {
        if (model_path == nullptr || out == nullptr) {
            put_error(err, errlen, "bad arguments");
            return 3;
        }
        *out = nullptr;
        prepare_process();
        take_last_error();
        whisper_context_params cp = whisper_context_default_params();
        cp.use_gpu = false;
        whisper_context * c = whisper_init_from_file_with_params(model_path, cp);
        if (c == nullptr) {
            std::string why = take_last_error();
            put_error(err, errlen, why.empty() ? std::string("the file could not be loaded as a speech model") : why);
            return 1;
        }
        vfw_ctx * h = new (std::nothrow) vfw_ctx{c};
        if (h == nullptr) {
            whisper_free(c);
            put_error(err, errlen, "out of memory");
            return 2;
        }
        *out = h;
        return 0;
    });
}

// 1 if `code` names a language the engine knows (a two or three letter code such as `en`), else 0.
// Needs no model.
int vfw_lang_known(const char * code) {
    try {
        if (code == nullptr) {
            return 0;
        }
        int id = whisper_lang_id(code);
        take_last_error();  // the engine logs unknown codes; the answer is the return value
        return id >= 0 ? 1 : 0;
    } catch (...) {
        return 0;
    }
}

// 1 if the model can work in more than one language, 0 if it only knows English (whisper's `.en`
// models).
int vfw_is_multilingual(vfw_ctx * h) {
    try {
        return h != nullptr && whisper_is_multilingual(h->ctx) ? 1 : 0;
    } catch (...) {
        return 0;
    }
}

// Detect the spoken language of `samples`, at most the first 30 s of them (whisper's own language
// detection: one pass of the encoder and one step of the decoder). `top` receives the code of the
// most likely language (NUL-terminated, at most `toplen` bytes, which must be at least 8) and
// `top_prob` its probability. Fails (code 1) on a model that only knows English: it has no
// language to detect.
int vfw_detect(vfw_ctx * h, const float * samples, int n_samples, int n_threads, char * top, size_t toplen, float * top_prob, char * err, size_t errlen) {
    return guarded(err, errlen, [&]() -> int {
        if (h == nullptr || samples == nullptr || n_samples <= 0 || top == nullptr || toplen < 8 || top_prob == nullptr) {
            put_error(err, errlen, "bad arguments");
            return 3;
        }
        if (!whisper_is_multilingual(h->ctx)) {
            put_error(err, errlen, "the model only knows English: it cannot detect a language");
            return 1;
        }
        take_last_error();
        if (whisper_pcm_to_mel(h->ctx, samples, n_samples, n_threads > 0 ? n_threads : 1) != 0) {
            std::string why = take_last_error();
            put_error(err, errlen, why.empty() ? std::string("the engine could not read the audio for language detection") : why);
            return 1;
        }
        std::vector<float> probs(whisper_lang_max_id() + 1, 0.0f);
        int id = whisper_lang_auto_detect(h->ctx, 0, n_threads > 0 ? n_threads : 1, probs.data());
        if (id < 0) {
            std::string why = take_last_error();
            put_error(err, errlen, why.empty() ? std::string("language detection failed (code ") + std::to_string(id) + ")" : why);
            return 1;
        }
        // A damaged model can load and still compute only NaN, which whisper reports as a language
        // with a nonsense probability. That is a refusal here, before anything is decoded.
        for (float p : probs) {
            if (!std::isfinite(p) || p < 0.0f || p > 1.0f + 1e-4f) {
                put_error(err, errlen, kUnusable);
                return 1;
            }
        }
        const char * code = whisper_lang_str(id);
        if (code == nullptr || strlen(code) >= toplen) {
            put_error(err, errlen, "language detection returned an unusable code");
            return 1;
        }
        memcpy(top, code, strlen(code) + 1);
        *top_prob = probs[id];
        return 0;
    });
}

// Prove that the loaded model computes real numbers, whatever kind of model it is: one second of
// a tone through the encoder and one step of the decoder, then every logit tested. This is the
// same work language detection does (one 30 s encoder window and one decoder step), so it costs
// the same, but it also covers a model that only knows English, which skips detection. A model
// whose mel filters or weights were overwritten with non-finite floats still loads, and without
// this check would run its whole decode, and the whole temperature fallback, on NaN.
int vfw_check(vfw_ctx * h, int n_threads, char * err, size_t errlen) {
    return guarded(err, errlen, [&]() -> int {
        if (h == nullptr) {
            put_error(err, errlen, "bad arguments");
            return 3;
        }
        const int threads = n_threads > 0 ? n_threads : 1;
        std::vector<float> tone(16000);
        for (size_t i = 0; i < tone.size(); i++) {
            tone[i] = 0.1f * std::sin(2.0f * 3.14159265f * 440.0f * static_cast<float>(i) / 16000.0f);
        }
        take_last_error();
        if (whisper_pcm_to_mel(h->ctx, tone.data(), static_cast<int>(tone.size()), threads) != 0 || whisper_encode(h->ctx, 0, threads) != 0) {
            std::string why = take_last_error();
            put_error(err, errlen, why.empty() ? std::string("the engine could not run the model on a test tone") : why);
            return 1;
        }
        const whisper_token sot = whisper_token_sot(h->ctx);
        if (whisper_decode(h->ctx, &sot, 1, 0, threads) != 0) {
            std::string why = take_last_error();
            put_error(err, errlen, why.empty() ? std::string("the engine could not run the model on a test tone") : why);
            return 1;
        }
        const float * logits = whisper_get_logits(h->ctx);
        const int n = whisper_n_vocab(h->ctx);
        if (logits == nullptr || n <= 0) {
            put_error(err, errlen, "the engine gave no output for a test tone");
            return 1;
        }
        for (int i = 0; i < n; i++) {
            if (!std::isfinite(logits[i])) {
                put_error(err, errlen, kUnusable);
                return 1;
            }
        }
        return 0;
    });
}

// `language` is a two-letter code or NULL/"auto". A model that only knows English always runs as
// English; for any other model an unknown code is an error, not a guess. `progress` may be NULL; it
// is called with 10, 20, ... 100.
int vfw_run(vfw_ctx * h, const float * samples, int n_samples, int n_threads, const char * language, progress_fn progress, char * err, size_t errlen) {
    return guarded(err, errlen, [&]() -> int {
        if (h == nullptr || samples == nullptr || n_samples <= 0) {
            put_error(err, errlen, "bad arguments");
            return 3;
        }
        take_last_error();
        whisper_full_params p = whisper_full_default_params(WHISPER_SAMPLING_GREEDY);
        p.n_threads = n_threads > 0 ? n_threads : 1;
        p.print_progress = false;
        p.print_realtime = false;
        p.print_timestamps = false;
        p.print_special = false;
        p.translate = false;
        p.suppress_nst = true;
        p.detect_language = false;
        // No conditioning on the text of earlier windows: the usual cure for the engine repeating
        // itself for the rest of a long recording (whisper-cli's `-mc 0`).
        p.n_max_text_ctx = 0;
        // Never true: a measurement with this engine found that it drops whole utterances on long
        // audio, because decoding without timestamp tokens makes the 30 s windows skip ahead.
        p.no_timestamps = false;
        if (!whisper_is_multilingual(h->ctx)) {
            p.language = "en";
        } else if (language == nullptr || language[0] == '\0') {
            p.language = "auto";
        } else {
            p.language = language;
            if (strcmp(p.language, "auto") != 0 && whisper_lang_id(p.language) < 0) {
                take_last_error();
                put_error(err, errlen, std::string("unknown language code: ") + p.language);
                return 1;
            }
        }
        progress_state st{progress, 0};
        if (progress != nullptr) {
            p.progress_callback = on_progress;
            p.progress_callback_user_data = &st;
        }
        int rc = whisper_full(h->ctx, p, samples, n_samples);
        if (rc != 0) {
            std::string why = take_last_error();
            if (why.empty()) {
                why = "the engine failed (code " + std::to_string(rc) + ")";
            }
            put_error(err, errlen, why);
            return 1;
        }
        return 0;
    });
}

int vfw_n_segments(vfw_ctx * h) {
    try {
        return h == nullptr ? 0 : whisper_full_n_segments(h->ctx);
    } catch (...) {
        return 0;
    }
}

// Segment times are in units of 10 ms, from the start of the audio that was passed to vfw_run.
// `no_speech` is the engine's probability that the segment is not speech. The text pointer stays
// valid until the next vfw_run or vfw_free.
int vfw_segment(vfw_ctx * h, int i, int64_t * t0, int64_t * t1, const char ** text, float * no_speech) {
    try {
        if (h == nullptr || t0 == nullptr || t1 == nullptr || text == nullptr || no_speech == nullptr || i < 0 || i >= whisper_full_n_segments(h->ctx)) {
            return 3;
        }
        *t0 = whisper_full_get_segment_t0(h->ctx, i);
        *t1 = whisper_full_get_segment_t1(h->ctx, i);
        *no_speech = whisper_full_get_segment_no_speech_prob(h->ctx, i);
        *text = whisper_full_get_segment_text(h->ctx, i);
        return *text == nullptr ? 3 : 0;
    } catch (...) {
        return 2;
    }
}

void vfw_free(vfw_ctx * h) {
    try {
        if (h != nullptr) {
            whisper_free(h->ctx);
            delete h;
        }
    } catch (...) {
    }
}

const char * vfw_engine_version(void) {
    return whisper_version();
}

// Throws a C++ exception inside the guarded wrapper, so a test can prove the exception comes back
// as error code 2 and a message instead of unwinding into the caller.
int vfw_selftest_exception(char * err, size_t errlen) {
    return guarded(err, errlen, []() -> int {
        throw_for_selftest();
    });
}

}  // extern "C"
