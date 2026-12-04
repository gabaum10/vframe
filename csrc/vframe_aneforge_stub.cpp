// whisper.cpp can run its encoder on the Apple Neural Engine through an optional backend that, on
// Apple Silicon, loads a library named by an environment variable. vframe does not use it, so it is
// not built: this file stands in for it, with the same no-op entry points whisper.cpp's own build
// uses on every other platform (vendor/whisper.cpp/src/aneforge/whisper-aneforge.cpp, the branch
// after `#else`). The header stays the vendored one, so the declarations cannot drift.
#include "aneforge/whisper-aneforge.h"

struct whisper_aneforge_context {};

struct whisper_aneforge_context * whisper_aneforge_init(const char *) {
    return nullptr;
}

void whisper_aneforge_encode(struct whisper_aneforge_context *, int64_t, int64_t, const float *, float *) {
}

void whisper_aneforge_free(struct whisper_aneforge_context *) {
}
