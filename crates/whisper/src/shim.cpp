// Lo único de whisper.cpp que se llama desde Rust: así no hace falta copiar
// sus estructuras. Ninguna excepción de C++ sale de aquí.
#include "whisper.h"
#include <cstring>
#include <string>

static void quiet(enum ggml_log_level, const char *, void *) {}

extern "C" {

void * nexara_whisper_open(const void * data, size_t size) {
    try {
        whisper_log_set(quiet, nullptr);
        whisper_context_params params = whisper_context_default_params();
        params.use_gpu = false;
        return whisper_init_from_buffer_with_params(const_cast<void *>(data), size, params);
    } catch (...) {
        return nullptr;
    }
}

void nexara_whisper_close(void * ctx) {
    whisper_free(static_cast<whisper_context *>(ctx));
}

// Escribe en `out` (UTF-8, terminado en 0) lo que se dice en `samples` (16 kHz,
// mono). Devuelve los bytes escritos, o -1.
int nexara_whisper_listen(void * ptr, const float * samples, int count, const char * language, int threads, float * silence, char * out, int room) {
    whisper_context * ctx = static_cast<whisper_context *>(ptr);
    try {
        whisper_full_params p = whisper_full_default_params(WHISPER_SAMPLING_GREEDY);
        p.greedy.best_of = 1;
        p.n_threads = threads;
        p.language = language;
        p.translate = false;
        p.no_context = true;
        p.no_timestamps = true;
        p.single_segment = true;
        p.print_special = false;
        p.print_progress = false;
        p.print_realtime = false;
        p.print_timestamps = false;
        p.suppress_blank = true;
        p.suppress_nst = true;
        p.max_tokens = 96;
        // Sin reintentos: un subtítulo que llega tarde no sirve.
        p.temperature_inc = 0.0f;
        // 1500 son 30 s. Mirar sólo lo que dura la frase, con margen, es mucho más rápido.
        int ctx_len = count / 320 + 64;
        p.audio_ctx = ctx_len < 256 ? 256 : (ctx_len > 1500 ? 1500 : ctx_len);
        if (whisper_full(ctx, p, samples, count) != 0) {
            return -1;
        }
        std::string text;
        *silence = 0.0f;
        for (int i = 0; i < whisper_full_n_segments(ctx); i++) {
            text += whisper_full_get_segment_text(ctx, i);
            float quiet_part = whisper_full_get_segment_no_speech_prob(ctx, i);
            if (quiet_part > *silence) {
                *silence = quiet_part;
            }
        }
        if (static_cast<int>(text.size()) >= room) {
            return -1;
        }
        std::memcpy(out, text.c_str(), text.size() + 1);
        return static_cast<int>(text.size());
    } catch (...) {
        return -1;
    }
}

}
