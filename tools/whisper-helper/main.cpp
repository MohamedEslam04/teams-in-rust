// ironteams-whisper: transcribes one voice message per process with whisper.cpp.
//
// The app writes 16 kHz mono f32 little-endian PCM to stdin and reads one JSON object per line
// from stdout. Silero VAD finds the speech, the speech is grouped into 10 to 15 s chunks cut at
// silences, and each chunk's segments are written as soon as the chunk is done, with times on the
// original audio. The protocol, arguments and exit codes are in EGM.md next to this file.

#include "ggml-backend.h"
#include "ggml.h"
#include "whisper.h"

#include <algorithm>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <string>
#include <thread>
#include <vector>

#ifdef _WIN32
#define NOMINMAX
#define WIN32_LEAN_AND_MEAN
#include <fcntl.h>
#include <io.h>
#include <windows.h>
#endif

#ifndef IRONTEAMS_WHISPER_VERSION
#error "IRONTEAMS_WHISPER_VERSION is set by CMakeLists.txt"
#endif

namespace {

constexpr int EXIT_FAIL = 1;
constexpr int EXIT_BAD_INPUT = 2;
constexpr int EXIT_MODEL = 3;
constexpr int EXIT_NO_GPU_RUNTIME = 4;

constexpr int SAMPLE_RATE = WHISPER_SAMPLE_RATE;   // 16 kHz
constexpr int64_t CHUNK_MIN_MS = 10000;            // a chunk this long closes at the next silence
constexpr int64_t CHUNK_MAX_MS = 15000;            // no chunk is longer
constexpr int64_t OVERLAP_MS = 1000;               // overlap of the pieces of a long speech run
constexpr int AUDIO_CTX_MAX = 1500;                // Whisper's full 30 s window

constexpr int64_t OWN_ALL_FROM = std::numeric_limits<int64_t>::min();
constexpr int64_t OWN_ALL_TO = std::numeric_limits<int64_t>::max();

// A speech span from VAD, in ms of the original audio.
struct Span {
    int64_t t0_ms;
    int64_t t1_ms;
};

// One contiguous range of the original audio, transcribed by one whisper_full call. A segment
// belongs to the chunk when its midpoint lies in [own_from_ms, own_to_ms); only the pieces of a
// split speech run own less than everything.
struct Chunk {
    int64_t t0_ms;
    int64_t t1_ms;
    int64_t own_from_ms;
    int64_t own_to_ms;
};

// Audio context (encoder frames) for a chunk of d_ms: the chunk plus 2 s, in steps of 64 frames
// (1500 frames = 30 s), capped at 1500. Integer arithmetic, so the steps are exact:
// ceil((d_ms + 2000) / 30000 * 1500 / 64) == ceil((d_ms + 2000) * 25 / 32000).
int audio_ctx_for(int64_t d_ms) {
    const int64_t units = ((std::max<int64_t>(d_ms, 0) + 2000) * 25 + 31999) / 32000;
    return (int) std::min<int64_t>(AUDIO_CTX_MAX, units * 64);
}

// Groups sorted VAD spans into chunks (design section 1, step 4). Spans are added while the chunk
// stays at most 15 s long; a chunk of 10 s or more closes at the next silence. A span longer than
// 15 s is cut into 15 s pieces overlapping by 1 s; the middle of each overlap splits ownership.
std::vector<Chunk> group_spans(const std::vector<Span> & spans) {
    std::vector<Chunk> out;
    Chunk cur{};
    bool open = false;
    for (const Span & s : spans) {
        if (s.t1_ms <= s.t0_ms) {
            continue;
        }
        if (open && (cur.t1_ms - cur.t0_ms >= CHUNK_MIN_MS || s.t1_ms - cur.t0_ms > CHUNK_MAX_MS)) {
            out.push_back(cur);
            open = false;
        }
        if (s.t1_ms - s.t0_ms > CHUNK_MAX_MS) {
            int64_t start = s.t0_ms;
            int64_t own_from = OWN_ALL_FROM;
            for (;;) {
                const int64_t end = std::min(start + CHUNK_MAX_MS, s.t1_ms);
                if (end == s.t1_ms) {
                    out.push_back({start, end, own_from, OWN_ALL_TO});
                    break;
                }
                const int64_t next = end - OVERLAP_MS;
                const int64_t mid = next + (end - next) / 2;
                out.push_back({start, end, own_from, mid});
                own_from = mid;
                start = next;
            }
            continue;
        }
        if (open) {
            cur.t1_ms = s.t1_ms;
        } else {
            cur = {s.t0_ms, s.t1_ms, OWN_ALL_FROM, OWN_ALL_TO};
            open = true;
        }
    }
    if (open) {
        out.push_back(cur);
    }
    return out;
}

bool owns(const Chunk & c, int64_t mid_ms) {
    return mid_ms >= c.own_from_ms && mid_ms < c.own_to_ms;
}

// ---- output ----

void put_line(const std::string & line) {
    std::fwrite(line.data(), 1, line.size(), stdout);
    std::fputc('\n', stdout);
    std::fflush(stdout);
}

// Length of the valid UTF-8 sequence at s[i], or 0 when it is not valid.
size_t utf8_len(const std::string & s, size_t i) {
    const auto b = [&](size_t k) { return (unsigned char) s[k]; };
    const unsigned char c = b(i);
    size_t n;
    if (c < 0x80) {
        return 1;
    } else if (c >= 0xC2 && c <= 0xDF) {
        n = 2;
    } else if (c >= 0xE0 && c <= 0xEF) {
        n = 3;
    } else if (c >= 0xF0 && c <= 0xF4) {
        n = 4;
    } else {
        return 0;
    }
    if (i + n > s.size()) {
        return 0;
    }
    for (size_t k = 1; k < n; ++k) {
        if ((b(i + k) & 0xC0) != 0x80) {
            return 0;
        }
    }
    const unsigned char c1 = b(i + 1);
    if ((c == 0xE0 && c1 < 0xA0) || (c == 0xED && c1 > 0x9F) || (c == 0xF0 && c1 < 0x90) ||
        (c == 0xF4 && c1 > 0x8F)) {
        return 0;  // overlong, surrogate or above U+10FFFF
    }
    return n;
}

// A JSON string literal. Whisper can cut a multi-byte character between tokens; invalid UTF-8
// becomes U+FFFD so every line stays valid UTF-8 JSON.
std::string json_str(const std::string & s) {
    std::string out = "\"";
    for (size_t i = 0; i < s.size();) {
        const unsigned char c = (unsigned char) s[i];
        const size_t n = utf8_len(s, i);
        if (n == 0) {
            out += "\xEF\xBF\xBD";
            i += 1;
            continue;
        }
        if (n > 1) {
            out.append(s, i, n);
        } else if (c == '"') {
            out += "\\\"";
        } else if (c == '\\') {
            out += "\\\\";
        } else if (c == '\n') {
            out += "\\n";
        } else if (c == '\r') {
            out += "\\r";
        } else if (c == '\t') {
            out += "\\t";
        } else if (c < 0x20 || c == 0x7F) {
            char buf[8];
            std::snprintf(buf, sizeof buf, "\\u%04x", c);
            out += buf;
        } else {
            out += (char) c;
        }
        i += n;
    }
    out += "\"";
    return out;
}

std::string num(double v) {
    char buf[32];
    std::snprintf(buf, sizeof buf, "%.4f", v);
    return buf;
}

int fail(const char * code, const std::string & msg, int exit_code) {
    put_line(std::string("{\"t\":\"error\",\"code\":") + json_str(code) + ",\"msg\":" + json_str(msg) + "}");
    return exit_code;
}

void quiet_log(enum ggml_log_level, const char *, void *) {}

// ---- --self-test ----

int self_test() {
    int failures = 0;
    int cases = 0;
    const auto check = [&](bool ok, const std::string & what) {
        ++cases;
        if (!ok) {
            ++failures;
            put_line("{\"t\":\"error\",\"code\":\"self-test\",\"msg\":" + json_str(what) + "}");
        }
    };
    const auto same = [](const Chunk & c, int64_t t0, int64_t t1) { return c.t0_ms == t0 && c.t1_ms == t1; };

    check(audio_ctx_for(5000) == 384, "audio_ctx 5 s = 384");
    check(audio_ctx_for(15000) == 896, "audio_ctx 15 s = 896");
    check(audio_ctx_for(27500) == 1500, "audio_ctx 27.5 s = 1500 (cap)");
    check(audio_ctx_for(29900) == 1500, "audio_ctx 29.9 s = 1500 (cap)");

    {
        const auto c = group_spans({{0, 2000}, {3000, 5000}, {6000, 8000}});
        check(c.size() == 1 && same(c[0], 0, 8000), "short spans merge into one chunk");
        check(c.size() == 1 && owns(c[0], OWN_ALL_FROM) && owns(c[0], OWN_ALL_TO - 1), "a whole chunk owns every segment");
    }
    {
        const auto c = group_spans({{0, 4000}, {5000, 9000}, {9500, 11000}, {12000, 14000}, {15000, 17000}});
        check(c.size() == 2 && same(c[0], 0, 11000) && same(c[1], 12000, 17000), "cut at the first silence after 10 s");
    }
    {
        const auto c = group_spans({{0, 8000}, {9000, 17000}});
        check(c.size() == 2 && same(c[0], 0, 8000) && same(c[1], 9000, 17000), "no chunk over 15 s");
    }
    {
        const auto c = group_spans({{0, 15000}});
        check(c.size() == 1 && same(c[0], 0, 15000), "a 15 s span stays whole");
    }
    {
        const auto c = group_spans({{1000, 3000}, {4000, 44000}});
        const bool shape = c.size() == 4 && same(c[0], 1000, 3000) && same(c[1], 4000, 19000) &&
                           same(c[2], 18000, 33000) && same(c[3], 32000, 44000);
        check(shape, "a 40 s span splits into 15 s pieces overlapping by 1 s");
        if (shape) {
            check(owns(c[1], 18499) && !owns(c[2], 18499), "overlap: before its middle, the earlier piece");
            check(!owns(c[1], 18500) && owns(c[2], 18500), "overlap: from its middle, the later piece");
            check(owns(c[2], 32499) && !owns(c[3], 32499) && owns(c[3], 32500), "second overlap splits at its middle");
            check(owns(c[1], 4000) && owns(c[3], 44000), "pieces own their outer ends");
        }
    }
    check(group_spans({}).empty(), "no spans, no chunks");

    if (failures != 0) {
        return EXIT_FAIL;
    }
    put_line("{\"t\":\"done\",\"cases\":" + std::to_string(cases) + "}");
    return 0;
}

// ---- --list-devices ----

int list_devices() {
    int index = 0;
    for (size_t i = 0; i < ggml_backend_dev_count(); ++i) {
        ggml_backend_dev_t dev = ggml_backend_dev_get(i);
        const enum ggml_backend_dev_type type = ggml_backend_dev_type(dev);
        if (type != GGML_BACKEND_DEVICE_TYPE_GPU && type != GGML_BACKEND_DEVICE_TYPE_IGPU) {
            continue;
        }
        size_t free_b = 0;
        size_t total_b = 0;
        ggml_backend_dev_memory(dev, &free_b, &total_b);
        const char * desc = ggml_backend_dev_description(dev);
        // `i` is the GPU's index among GPUs, which is what --device takes (whisper's gpu_device).
        put_line("{\"t\":\"device\",\"i\":" + std::to_string(index) + ",\"name\":" +
                 json_str(desc ? desc : ggml_backend_dev_name(dev)) +
                 ",\"integrated\":" + (type == GGML_BACKEND_DEVICE_TYPE_IGPU ? "true" : "false") +
                 ",\"mem_mb\":" + std::to_string(total_b / (1024 * 1024)) + "}");
        ++index;
    }
    put_line("{\"t\":\"done\"}");
    return 0;
}

// ---- transcription ----

struct Args {
    std::string model;
    std::string vad_model;
    std::string language = "ar";
    int threads = 0;
    int device = 0;
    bool cpu = false;
    int beam_size = 0;  // 0: greedy
    bool list_devices = false;
    bool version = false;
    bool self_test = false;
};

bool parse_int(const char * s, int lo, int hi, int & out) {
    char * end = nullptr;
    const long v = std::strtol(s, &end, 10);
    if (end == s || *end != '\0' || v < lo || v > hi) {
        return false;
    }
    out = (int) v;
    return true;
}

// Returns an empty string on success, else what is wrong.
std::string parse_args(int argc, char ** argv, Args & a) {
    for (int i = 1; i < argc; ++i) {
        const std::string arg = argv[i];
        const bool has_value = i + 1 < argc;
        if (arg == "--version") {
            a.version = true;
        } else if (arg == "--self-test") {
            a.self_test = true;
        } else if (arg == "--list-devices") {
            a.list_devices = true;
        } else if (arg == "--cpu") {
            a.cpu = true;
        } else if (arg == "--model" && has_value) {
            a.model = argv[++i];
        } else if (arg == "--vad-model" && has_value) {
            a.vad_model = argv[++i];
        } else if (arg == "--language" && has_value) {
            a.language = argv[++i];
        } else if (arg == "--threads" && has_value) {
            if (!parse_int(argv[++i], 1, 256, a.threads)) {
                return "--threads takes 1 to 256";
            }
        } else if (arg == "--device" && has_value) {
            if (!parse_int(argv[++i], 0, 255, a.device)) {
                return "--device takes 0 to 255";
            }
        } else if (arg == "--beam-size" && has_value) {
            if (!parse_int(argv[++i], 1, 16, a.beam_size)) {
                return "--beam-size takes 1 to 16";
            }
        } else {
            return "unknown or incomplete argument: " + arg;
        }
    }
    return "";
}

bool read_stdin(std::vector<float> & samples) {
#ifdef _WIN32
    _setmode(_fileno(stdin), _O_BINARY);
#endif
    std::vector<unsigned char> bytes;
    unsigned char buf[1 << 16];
    size_t n;
    while ((n = std::fread(buf, 1, sizeof buf, stdin)) > 0) {
        bytes.insert(bytes.end(), buf, buf + n);
    }
    if (std::ferror(stdin) || bytes.empty() || bytes.size() % sizeof(float) != 0) {
        return false;
    }
    samples.resize(bytes.size() / sizeof(float));
    std::memcpy(samples.data(), bytes.data(), bytes.size());  // every target is little-endian
    return true;
}

int64_t ms_of_samples(size_t n) {
    return (int64_t) n * 1000 / SAMPLE_RATE;
}

int transcribe(const Args & a) {
    using clock = std::chrono::steady_clock;
    const auto t_load = clock::now();

    whisper_context_params cparams = whisper_context_default_params();
    cparams.use_gpu = !a.cpu;
    cparams.gpu_device = a.device;
    whisper_context * ctx = whisper_init_from_file_with_params(a.model.c_str(), cparams);
    if (ctx == nullptr) {
        return fail("model-load", "could not load the model: " + a.model, EXIT_MODEL);
    }
    whisper_vad_context_params vcparams = whisper_vad_default_context_params();
    vcparams.n_threads = a.threads;
    vcparams.use_gpu = false;  // a tiny model; the CPU is fast enough and always there
    whisper_vad_context * vctx = whisper_vad_init_from_file_with_params(a.vad_model.c_str(), vcparams);
    if (vctx == nullptr) {
        whisper_free(ctx);
        return fail("model-load", "could not load the VAD model: " + a.vad_model, EXIT_MODEL);
    }
    const auto load_ms = std::chrono::duration_cast<std::chrono::milliseconds>(clock::now() - t_load).count();
    put_line("{\"t\":\"ready\",\"load_ms\":" + std::to_string(load_ms) + "}");

    std::vector<float> samples;
    if (!read_stdin(samples)) {
        whisper_vad_free(vctx);
        whisper_free(ctx);
        return fail("bad-input", "stdin must be 16 kHz mono f32 little-endian PCM, at least one sample", EXIT_BAD_INPUT);
    }
    const int64_t total_ms = std::max<int64_t>(ms_of_samples(samples.size()), 1);

    // Speech spans. VAD times are in centiseconds of the original audio.
    whisper_vad_params vparams = whisper_vad_default_params();
    whisper_vad_segments * vsegs =
        whisper_vad_segments_from_samples(vctx, vparams, samples.data(), (int) samples.size());
    if (vsegs == nullptr) {
        whisper_vad_free(vctx);
        whisper_free(ctx);
        return fail("vad-failed", "voice activity detection failed", EXIT_FAIL);
    }
    std::vector<Span> spans;
    int64_t speech_ms = 0;
    for (int i = 0; i < whisper_vad_segments_n_segments(vsegs); ++i) {
        const int64_t t0 = (int64_t) (whisper_vad_segments_get_segment_t0(vsegs, i) * 10.0f);
        const int64_t t1 = std::min<int64_t>((int64_t) (whisper_vad_segments_get_segment_t1(vsegs, i) * 10.0f), total_ms);
        if (t1 > t0) {
            spans.push_back({t0, t1});
            speech_ms += t1 - t0;
        }
    }
    whisper_vad_free_segments(vsegs);
    whisper_vad_free(vctx);

    const std::vector<Chunk> chunks = group_spans(spans);
    const whisper_token eot = whisper_token_eot(ctx);
    double p_sum = 0.0;
    int64_t p_count = 0;
    int seg_index = 0;

    for (const Chunk & c : chunks) {
        const size_t s0 = std::min(samples.size(), (size_t) (c.t0_ms * SAMPLE_RATE / 1000));
        const size_t s1 = std::min(samples.size(), (size_t) (c.t1_ms * SAMPLE_RATE / 1000));
        if (s1 <= s0) {
            continue;
        }
        whisper_full_params wp = whisper_full_default_params(
            a.beam_size > 0 ? WHISPER_SAMPLING_BEAM_SEARCH : WHISPER_SAMPLING_GREEDY);
        wp.n_threads = a.threads;
        wp.language = a.language.c_str();
        wp.detect_language = false;
        wp.translate = false;
        wp.no_context = true;
        wp.initial_prompt = nullptr;
        wp.print_progress = false;
        wp.print_realtime = false;
        wp.print_special = false;
        wp.print_timestamps = false;
        wp.audio_ctx = audio_ctx_for(c.t1_ms - c.t0_ms);
        if (a.beam_size > 0) {
            wp.beam_search.beam_size = a.beam_size;
        }
        if (whisper_full(ctx, wp, samples.data() + s0, (int) (s1 - s0)) != 0) {
            whisper_free(ctx);
            return fail("whisper-failed", "whisper_full failed", EXIT_FAIL);
        }
        // Segment times are in centiseconds of the chunk.
        const int64_t base_ms = (int64_t) s0 * 1000 / SAMPLE_RATE;
        for (int i = 0; i < whisper_full_n_segments(ctx); ++i) {
            const int64_t t0 = base_ms + whisper_full_get_segment_t0(ctx, i) * 10;
            const int64_t t1 = base_ms + whisper_full_get_segment_t1(ctx, i) * 10;
            if (!owns(c, t0 + (t1 - t0) / 2)) {
                continue;
            }
            double seg_p = 0.0;
            int seg_tokens = 0;
            for (int k = 0; k < whisper_full_n_tokens(ctx, i); ++k) {
                if (whisper_full_get_token_id(ctx, i, k) >= eot) {
                    continue;  // special and timestamp tokens
                }
                seg_p += whisper_full_get_token_p(ctx, i, k);
                ++seg_tokens;
            }
            p_sum += seg_p;
            p_count += seg_tokens;
            const char * text = whisper_full_get_segment_text(ctx, i);
            put_line("{\"t\":\"segment\",\"i\":" + std::to_string(seg_index++) + ",\"t0_ms\":" + std::to_string(t0) +
                     ",\"t1_ms\":" + std::to_string(t1) + ",\"text\":" + json_str(text ? text : "") +
                     ",\"p\":" + num(seg_tokens > 0 ? seg_p / seg_tokens : 0.0) +
                     ",\"no_speech\":" + num(whisper_full_get_segment_no_speech_prob(ctx, i)) + "}");
        }
        const int64_t pct = std::min<int64_t>(100, c.t1_ms * 100 / total_ms);
        put_line("{\"t\":\"progress\",\"pct\":" + std::to_string(pct) + "}");
    }

    whisper_free(ctx);
    put_line("{\"t\":\"done\",\"speech_ms\":" + std::to_string(speech_ms) +
             ",\"mean_p\":" + num(p_count > 0 ? p_sum / (double) p_count : 0.0) + "}");
    return 0;
}

}  // namespace

int main(int argc, char ** argv) {
#ifdef _WIN32
    _setmode(_fileno(stdout), _O_BINARY);  // "\n" line ends, not "\r\n"
#endif
    Args a;
    const std::string bad = parse_args(argc, argv, a);
    if (!bad.empty()) {
        return fail("bad-args", bad, EXIT_BAD_INPUT);
    }
    if (a.version) {
        put_line("ironteams-whisper " IRONTEAMS_WHISPER_VERSION);
        return 0;
    }
    if (a.self_test) {
        return self_test();
    }

#ifdef IRONTEAMS_DELAYLOAD_VULKAN
    // vulkan-1.dll is delay-loaded: check it here, before ggml touches it, with no error box.
    SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOOPENFILEERRORBOX);
    if (LoadLibraryW(L"vulkan-1.dll") == nullptr) {
        return fail("no-gpu-runtime", "vulkan-1.dll is missing: no Vulkan driver is installed", EXIT_NO_GPU_RUNTIME);
    }
#endif

    whisper_log_set(quiet_log, nullptr);  // also sets ggml's log callback

    if (a.list_devices) {
        return list_devices();
    }
    if (a.model.empty() || a.vad_model.empty()) {
        return fail("bad-args", "--model and --vad-model are required", EXIT_BAD_INPUT);
    }
    if (whisper_lang_id(a.language.c_str()) < 0) {
        return fail("bad-args", "unknown language: " + a.language, EXIT_BAD_INPUT);
    }
    if (a.threads == 0) {
        a.threads = (int) std::max(1u, std::min(4u, std::thread::hardware_concurrency()));
    }
    return transcribe(a);
}
