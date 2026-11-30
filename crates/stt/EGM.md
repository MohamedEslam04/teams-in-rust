# stt

## Overview
On-device speech-to-text for voice messages ([design](../../docs/designs/speech-to-text.md)). The crate holds the parts of transcription that need neither Teams nor the UI: the table of pinned downloads, the 16 kHz resampler, the runner that drives the `ironteams-whisper` helper, the rules that mark uncertain text, and the setup gate and speed-test choice. The helper program itself is C++ and lives in `tools/whisper-helper/` ([contract](../../tools/whisper-helper/EGM.md)).

This is the engine half. Slice 4 adds a `db` feature (the transcripts database) and later slices a `summary` module.

The crate never knows about Teams or the UI. It depends on no workspace crate and never may on `teams-proto`, `store`, `session`, `voice`, `ironteams` or `slint` (`scripts/check-stt-layers.sh`, run in CI). The app (`ironteams`, slice 5 on) gathers facts, downloads files, decodes audio and queues jobs; this crate decides and runs.

## Features
- `engine` (default): `rubato` and, on Unix, `libc`. Gates every module below and `SPEED_TEST_CLIP`. Without it the crate is empty, which is what a build that only wants the later `db` feature gets.

## Interface
- Pins [pins.rs]: `Pin {name, url, bytes, sha256}`, `Target {LinuxX64, WindowsX64, MacArm64, MacX64}` with `Target::here() -> Option<Target>`, `Build {Cpu, Vulkan, Metal}` (serde, lower case), `HelperPin {target, build, pin}`, `HELPER_VERSION` (`1.9.6-1`, must equal what `ironteams-whisper --version` prints after its name), `HELPERS` (empty until the helper is published: an empty list for a target means "not available on this system"), `helpers_for(Target)`, `MODEL`, `VAD_MODEL`.
- Resampling [audio.rs]: `to_16k(samples, rate) -> Vec<f32>` (mono; windowed sinc by `rubato`; equal rates pass through; exact output length `len * 16000 / rate`).
- Runner [runner.rs]:
  - `Device {Cpu, Gpu(u32)}`, `JobSpec {helper, model, vad_model, device, threads, beam_size}`, `Segment {i, t0_ms, t1_ms, text, p, no_speech}`, `Event {Ready{load_ms}, Segment, Progress(u8), Done{speech_ms, mean_p}, Error{code, msg}, Exited(Option<i32>)}`, `GpuInfo {index, name, integrated, mem_mb}`, `RunError {NotFound, Io, Protocol}`.
  - `Runner::start(&JobSpec, pcm16k: Vec<f32>) -> Result<Job, RunError>`; `Job::recv_timeout(Duration)` (an `mpsc` receive), `Job::cancel()` (kills the process); dropping a `Job` kills it.
  - `version(helper) -> Result<String>` (trimmed `--version` output), `list_devices(helper) -> Result<Vec<GpuInfo>>`.
  - `threads_for(logical, in_call)` (`min(8, max(1, logical * 2 / 3))`, halved, at least 1, in a call), `deadline(audio_ms, secs_per_audio_sec)` (audio × speed × 3 + 30 s).
- Rules [rules.rs]: `MEAN_P_WARN` (0.0: never warns until the D8 run sets it), `MAX_CHARS_PER_SEC` (25), `REPEAT_WORDS`/`REPEAT_TIMES` (3 and 3), `fold`, `repeats`, `too_fast`, `is_hallucination`, `low(&Segment)`, `warn(mean_p)`. The phrase list is `hallucinations.txt`, read with `include_str!`.
- Speed [speed.rs]: `MachineFacts`, `missing_instructions()`, `Gate {Supported, NotSupported(Reason), NotAvailable}`, `Reason {Instructions, Disk}`, `stage1(&MachineFacts)`, `Trial`, `Pick`, `Choice`, `SHORT_MAX_MS` (10 000), `stage2(&[Trial]) -> Option<Choice>`, `Band {Usable, Slow, TooSlow}`, `band(secs_per_30s)`, `CHOICE_FILE` (`choice.json`), `load_choice(dir)`, `save_choice(dir, &Choice)`.
- `SPEED_TEST_CLIP`: the bundled clip the speed test times each build on [assets/speed-test.m4a].
- `stt-fake-helper` (a binary of this crate, for tests only): prints recorded helper lines. `--scenario stream|no-speech|error|hang`, or the value of `--model` when there is no `--scenario` (`JobSpec` has no argument for it); in `hang` a non-empty `--vad-model` is a file it appends a byte to every 20 ms.

## Invariants
- **The parser matches the helper's protocol and nothing else.** One JSON object per line; `ready`, `segment`, `progress`, `done`, `error` and (for `--list-devices`) `device` are known; any other `t` is skipped, so a newer helper may add types. A line is parsed only when complete (bytes are collected up to `\n`, then decoded, so a read that ends inside a multi-byte character is harmless); a trailing `\r` is ignored; a damaged line is logged and skipped; a final line without `\n` still counts at end of input. A bare `{"t":"done"}` (the end of `--list-devices`) is accepted.
- **`Exited` is always last** and arrives after every event the process wrote; then the channel closes. Events are delivered while the process runs, not after it ends.
- **A job is one process.** Stderr is null (an unread pipe cannot block the helper); stdin gets the PCM from its own thread as little-endian `f32` and is then closed; `cancel` and `Drop` kill the process; the process runs at lower priority (`setpriority(…, 5)` right after spawn on Unix; `BELOW_NORMAL_PRIORITY_CLASS | CREATE_NO_WINDOW` as creation flags on Windows).
- **`version` and `list_devices` cannot hang the caller**: 15 s and 30 s limits, then the helper is killed and the answer is `RunError::Protocol`.
- **A resampler error never yields wrong-rate samples**: `to_16k` returns an empty vector (and logs) instead.
- **Nothing is hidden.** A marked segment (`rules::low`) is only a mark (D4). `MEAN_P_WARN = 0.0` never warns; the per-segment constants are provisional.
- **`fold` is the one normal form** for phrase matching: lower case, Arabic diacritics (U+064B–U+065F, U+0670) and tatweel removed, alef forms (أ إ آ ٱ) unified to ا, every character that is not a letter or digit a space, spaces collapsed. Both the text and the phrase file are folded; a phrase matches anywhere in a segment.
- **`stage2` picks the fastest by whole-job time** (model load included) separately for trials of at most `SHORT_MAX_MS` and longer ones; a tie goes to the CPU, so a slower integrated GPU never wins; no long trial means no choice. `load_choice` returns `None` for a missing or damaged file and for a choice made for another `HELPER_VERSION` or model SHA-256; `save_choice` writes a temporary file and renames it.
- **One-way dependencies:** no workspace crate. `crates/mcp` never depends on `store` either, so it reads transcripts through this crate.

## Side Effects
- `Runner::start`, `version`, `list_devices`: spawn the helper process; `start` also spawns two threads (PCM writer, stdout reader that reaps the process).
- `save_choice` / `load_choice`: read and write `choice.json` in the given directory.
- Logging via `tracing`: `warn!` for a damaged helper line or a failed resample, `debug!` when the priority could not be lowered.
- No network, no other disk access. The app gathers disk and CPU facts (`stt` makes no disk call); `missing_instructions()` only reads CPU feature flags.

## Verification
- Run (CI only; see the repository rules): `cargo test -p stt`. Unit tests [src/tests.rs]: `threads_for` (1, 2, 12, 32 cores, in a call or not), `deadline`, helper arguments, `to_16k` (length, constant signal, a tone, tiny input), the line parser (every line type, unknown type, CRLF, a line split mid-character, invalid UTF-8, `--list-devices`), every rule (including a zero-length segment and the phrase file matching itself), `stage1` per gate, `stage2` per band and CPU over a slower iGPU, `band` at 16.0/16.1/40.0/40.1, `load_choice` for another helper version or model, the pins. Integration test [tests/runner.rs] against `stt-fake-helper`: events in order and before exit, a long recording written whole, no-speech, an error line and exit code, `cancel` ending a `hang`, dropping a `Job` killing the child, a missing helper, `version`, `list_devices`. No test needs the model or the real helper.
- `scripts/check-stt-layers.sh` (run in CI).
- `assets/speed-test.m4a` in the repository is a 3 s synthetic placeholder until the author records the real clip (about 30 s of Egyptian Arabic with English terms, about 250 KB).

Parent crate contract: [crates](../EGM.md)
