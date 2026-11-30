# whisper-helper

## Overview
`ironteams-whisper`, a C++ program built against whisper.cpp v1.9.6 (commit `96ec4d98`), transcribes one voice message per process for IronTeams (docs/designs/speech-to-text.md, Technical Plan section 1). It is not part of the Cargo workspace: CI builds it (`.github/workflows/whisper-helper.yml`) for seven targets and publishes the archives as a `whisper-helper-v<version>` pre-release; the app downloads the build for its system by pinned URL, size and SHA-256. Files: `CMakeLists.txt` (fetches whisper.cpp, build options), `main.cpp` (the program), `ci_check.py` (the CI fixtures and checks).

## Interface
- Arguments [main.cpp:parse_args]:
  - `--model <path>`, `--vad-model <path>`: the Whisper model (`ggml-large-v3-turbo-q8_0.bin`) and the Silero VAD model (`ggml-silero-v6.2.0.bin`); required for a job.
  - `--threads <n>` (1 to 256; default min(4, logical cores)), `--device <n>` (GPU index from `--list-devices`, default 0) or `--cpu`, `--language <code>` (default `ar`), `--beam-size <n>` (1 to 16; beam search instead of greedy, for the D8 accuracy run only).
  - `--version`: prints `ironteams-whisper 1.9.6-1`, which must equal `HELPER_VERSION` in `crates/stt`.
  - `--self-test`: runs the chunking and audio-context cases; prints `{"t":"done","cases":N}` and exits 0, or one `error` line per failed case and exits 1.
  - `--list-devices`: one line per GPU, then `{"t":"done"}`. `i` is the GPU's index among GPUs (whisper's `gpu_device`, what `--device` takes), `name` the device description, `integrated` true for an integrated GPU, `mem_mb` its total memory: `{"t":"device","i":0,"name":"…","integrated":false,"mem_mb":4096}`.
- Input (a job): 16 kHz mono `f32` little-endian PCM on stdin until end of input, read after the models load [main.cpp:read_stdin].
- Output: one JSON object per line on stdout, valid UTF-8 (invalid bytes from Whisper become U+FFFD), flushed after each line [main.cpp:put_line, json_str]:
  - `{"t":"ready","load_ms":N}`: both models loaded; written before stdin is read.
  - `{"t":"segment","i":N,"t0_ms":N,"t1_ms":N,"text":"…","p":F,"no_speech":F}`: times in ms of the original audio; `p` is the mean probability of the segment's text tokens (ids below EOT), `no_speech` Whisper's no-speech probability. `text` is Whisper's text as is (it usually starts with a space). `i` counts from 0 over the message.
  - `{"t":"progress","pct":N}`: after each chunk, the chunk's end over the audio length, 0 to 100.
  - `{"t":"done","speech_ms":N,"mean_p":F}`: `speech_ms` is the summed length of the VAD spans (0 when there is no speech, with no segment); `mean_p` the mean over all text tokens of the message.
  - `{"t":"error","code":"…","msg":"…"}`, then a non-zero exit. Codes: `bad-args`, `bad-input`, `model-load`, `no-gpu-runtime`, `vad-failed`, `whisper-failed`, `self-test`.
- Exit codes: 0 success, 1 VAD or Whisper failed (or a self-test case), 2 bad arguments or input (stdin empty or not a whole number of `f32` samples), 3 a model did not load, 4 the GPU runtime is missing (Windows Vulkan build without `vulkan-1.dll`) [main.cpp:main].
- Build: `cmake -S tools/whisper-helper -B build -DCMAKE_BUILD_TYPE=Release -DIRONTEAMS_GPU=none|vulkan|metal`, `cmake --build build --config Release`; the program is `build/bin/ironteams-whisper[.exe]` [CMakeLists.txt].
- CI: `python3 ci_check.py fixtures <speech.wav> <dir>` and `python3 ci_check.py check --bin … --models … --fixtures … --version …` [ci_check.py].

## Invariants
- Chunking [main.cpp:group_spans]: a chunk is one contiguous range of the original audio, from its first VAD span's start to its last span's end. Spans are added while the chunk stays at most 15 s long; once it is 10 s or longer it closes at the next silence. A span longer than 15 s becomes its own 15 s pieces overlapping by 1 s; a segment whose midpoint lies before the middle of an overlap belongs to the earlier piece, the rest to the later one [main.cpp:owns]. Other chunks keep every segment.
- Each chunk runs `whisper_full` with the language given, greedy decoding (or beam search), `no_context`, no prompt, and `audio_ctx = min(1500, ceil((d_ms + 2000) * 25 / 32000) * 64)`, the chunk plus 2 s in 64-frame steps (5 s: 384, 15 s: 896, 27.5 s and 29.9 s: 1500) [main.cpp:audio_ctx_for, transcribe].
- Segment times are shifted by the chunk's start, so they refer to the original audio [main.cpp:transcribe].
- VAD uses whisper.cpp's default VAD parameters and runs on the CPU; VAD times are centiseconds, converted to ms [main.cpp:transcribe].
- whisper.cpp and ggml logging is off (`whisper_log_set` with a no-op, which also sets ggml's). Some ggml backends (Vulkan) can still write to stderr; the app sets stderr to null, so nothing must be read from it.
- Order in `main`: arguments, `--version`, `--self-test` (none needs a GPU runtime), then on the Windows Vulkan build the `vulkan-1.dll` check (`SetErrorMode`, `LoadLibraryW`; exit 4, no error box), then `--list-devices`, then the job.
- Linking: whisper.cpp and ggml static; libstdc++ and libgcc static on Linux (glibc floor of ubuntu-22.04); static MSVC runtime on Windows (`/MT`, with `CMP0091` forced NEW for whisper.cpp's old minimum CMake version); `vulkan-1.dll` delay-loaded on Windows; `libvulkan.so.1` dynamic on Linux (no RUNPATH); macOS deployment target 11.0 with the Metal library embedded; no OpenMP; no BLAS (on macOS ggml's BLAS backend links Accelerate's macOS 13.3+ LAPACK symbols, and CI fails a macOS build that links any `NEWLAPACK` symbol); ggml-metal calls one macOS 12 API (`waitUntilSignaledValue:timeoutMS:`) only for backend events, which whisper's scheduler does not use; x86_64 builds use AVX, AVX2, FMA, F16C and BMI2 and no AVX-512 [CMakeLists.txt].
- Metal builds compile ggml's embedded Metal library (shipped as source) when ggml's backends register, which is at the first device query of every process, also with `--cpu` and for `--list-devices`. Measured in CI (paravirtual GPUs): the first start takes 17.8 s on the macOS arm64 runner and 37 to 47 s on the macOS Intel runner; later starts take about 1.2 to 1.5 s, because the system caches the compiled library (a start killed before the compile finished caches nothing). `load_ms` includes it, so the speed test's first run on a Mac pays it.
- Version: `IRONTEAMS_WHISPER_VERSION` in `CMakeLists.txt` = `HELPER_VERSION` in `whisper-helper.yml` = `HELPER_VERSION` in `crates/stt`.

## Side Effects
- Reads the two model files and stdin; writes stdout (and possibly stderr). No files, no network, no environment changes.
- The process priority is the app's job (`setpriority` / `BELOW_NORMAL_PRIORITY_CLASS` after spawn), not the helper's.

## Bumping whisper.cpp
1. In `CMakeLists.txt`, change the commit in the `FetchContent_Declare` URL and its `URL_HASH` (the SHA-256 of `https://github.com/ggml-org/whisper.cpp/archive/<commit>.tar.gz`), and `IRONTEAMS_WHISPER_VERSION`.
2. In `whisper-helper.yml`, change `WHISPER_COMMIT` (the test speech comes from it) and `HELPER_VERSION`; check that whisper.h's VAD and segment functions used in `main.cpp` still exist.
3. Run the workflow manually with `tag=whisper-helper-v<new version>`, then copy `pins.txt` into the pins and `HELPER_VERSION` of `crates/stt`.
A build-only change (no new whisper.cpp) bumps only the number after the dash.

## Verification
- CI only: `.github/workflows/whisper-helper.yml` builds every target and runs `ci_check.py check`: `--version`, `--self-test`, `--list-devices` (exit 0 or 4 within 30 s; 90 s for the macOS Intel Metal build, see above), 2 s of silence (no segment, `speech_ms` 0), the real model with `--cpu` on a ~60 s fixture (segments before `done`, the first before half of the time after `ready`, at least two chunks) and the time shift (5 s of silence in front moves the first segment by 5000 ms, within 300 ms). The fixtures are built from whisper.cpp's public-domain `samples/jfk.wav` (English, so the checks pass `--language en`).
- Do not build it locally (the build is memory-heavy); push and read the workflow run.
