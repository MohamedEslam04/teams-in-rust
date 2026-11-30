# stt

## Overview
On-device speech-to-text for voice messages ([design](../../docs/designs/speech-to-text.md)). The crate holds the parts of transcription that need neither Teams nor the UI: the table of pinned downloads, the 16 kHz resampler, the runner that drives the `ironteams-whisper` helper, the rules that mark uncertain text, and the setup gate and speed-test choice. The helper program itself is C++ and lives in `tools/whisper-helper/` ([contract](../../tools/whisper-helper/EGM.md)).

The engine half is the `engine` feature; the `db` feature is the transcripts database. A later slice adds a `summary` module.

The crate never knows about Teams or the UI. It depends on no workspace crate and never may on `teams-proto`, `store`, `session`, `voice`, `ironteams` or `slint` (`scripts/check-stt-layers.sh`, run in CI). The app (`ironteams`, slice 5 on) gathers facts, downloads files, decodes audio and queues jobs; this crate decides and runs.

## Features
- `engine` (default): `rubato` and, on Unix, `libc`. Gates every module below except `db`, and `SPEED_TEST_CLIP`.
- `db` (default): `rusqlite` 0.43 with `bundled`, the version `store` uses, so one SQLite is linked. Gates `db`. `crates/mcp` will take this feature alone (`default-features = false`, slice 7), so it builds neither `rubato` nor the bundled clip.

## Interface
- Pins [pins.rs]: `Pin {name, url, bytes, sha256}`, `Target {LinuxX64, WindowsX64, MacArm64, MacX64}` with `Target::here() -> Option<Target>`, `Build {Cpu, Vulkan, Metal}` (serde, lower case), `HelperPin {target, build, pin}`, `HELPER_VERSION` (`1.9.6-1`, must equal what `ironteams-whisper --version` prints after its name), `HELPERS` (empty until the helper is published: an empty list for a target means "not available on this system"), `helpers_for(Target)`, `MODEL`, `VAD_MODEL`.
- Resampling [audio.rs]: `to_16k(samples, rate) -> Vec<f32>` (mono; windowed sinc by `rubato`; equal rates pass through; exact output length `len * 16000 / rate`).
- Runner [runner.rs]:
  - `Device {Cpu, Gpu(u32)}`, `JobSpec {helper, model, vad_model, device, threads, beam_size}`, `Segment {i, t0_ms, t1_ms, text, p, no_speech}`, `Event {Ready{load_ms}, Segment, Progress(u8), Done{speech_ms, mean_p}, Error{code, msg}, Exited(Option<i32>)}`, `GpuInfo {index, name, integrated, mem_mb}`, `RunError {NotFound, Io, Protocol}`.
  - `Runner::start(&JobSpec, pcm16k: Vec<f32>) -> Result<Job, RunError>`; `Job::recv_timeout(Duration)` (an `mpsc` receive), `Job::cancel()` (kills the process); dropping a `Job` kills it.
  - `version(helper) -> Result<String>` (trimmed `--version` output), `list_devices(helper) -> Result<Vec<GpuInfo>>`.
  - `threads_for(logical, in_call)` (`min(8, max(1, logical * 2 / 3))`, halved, at least 1, in a call), `deadline(audio_ms, secs_per_audio_sec)` (audio × speed × 3 + 30 s).
- Rules [rules.rs]: `MEAN_P_WARN` (0.5, a starting value set in slice 7 after gate D8 passed) and `warn(mean_p)`, defined in [lib.rs] outside `engine` so the `db`-only MCP build applies them and re-exported here, `MAX_CHARS_PER_SEC` (25), `REPEAT_WORDS`/`REPEAT_TIMES` (3 and 3), `fold`, `repeats`, `too_fast`, `is_hallucination`, `low(&Segment)`. The phrase list is `hallucinations.txt`, read with `include_str!`.
- Speed [speed.rs]: `MachineFacts`, `missing_instructions()`, `Gate {Supported, NotSupported(Reason), NotAvailable}`, `Reason {Instructions, Disk}`, `stage1(&MachineFacts)`, `Trial`, `Pick`, `Choice`, `SHORT_MAX_MS` (10 000), `stage2(&[Trial]) -> Option<Choice>`, `Band {Usable, Slow, TooSlow}`, `band(secs_per_30s)`, `CHOICE_FILE` (`choice.json`), `load_choice(dir)`, `save_choice(dir, &Choice)`.
- Transcripts database [db.rs, feature `db`]: `TranscriptDb`, `Status {Done, NoSpeech}`, `StoredSegment {idx, t0_ms, t1_ms, text, p, no_speech, low}`, `Stored {object_id, status, model, helper_version, created_ms, audio_ms, speech_ms, mean_p, wall_ms, segments}`, `DbError {Sqlite, Newer(u32)}`, `SCHEMA_VERSION` (1).
  - `TranscriptDb::open_rw(&Path) -> Result<TranscriptDb, DbError>` (creates the file and schema, WAL, `foreign_keys` on, 5 s busy timeout; `Err(Newer(v))` for a newer `user_version`), `open_ro(&Path) -> Result<Option<TranscriptDb>, DbError>` (read-only, never creates; `None` for a missing, newer or schema-less file).
  - `get(&self, object_id) -> Result<Option<Stored>, DbError>`, `put(&self, &Stored)` (replaces the transcript and its segments in one transaction), `count_by_status() -> (done, no_speech)`, `median_wall_per_30s() -> Option<f32>` (milliseconds of job time per 30 s of audio; transcripts with `audio_ms = 0` are left out).
- `SPEED_TEST_CLIP`: the bundled clip the speed test times each build on [assets/speed-test.m4a].
- `stt-fake-helper` (a binary of this crate, for tests only): prints recorded helper lines. `--scenario stream|no-speech|error|hang`, or the value of `--model` when there is no `--scenario` (`JobSpec` has no argument for it); in `hang` a non-empty `--vad-model` is a file it appends a byte to every 20 ms.

## Invariants
- **The parser matches the helper's protocol and nothing else.** One JSON object per line; `ready`, `segment`, `progress`, `done`, `error` and (for `--list-devices`) `device` are known; any other `t` is skipped, so a newer helper may add types. A line is parsed only when complete (bytes are collected up to `\n`, then decoded, so a read that ends inside a multi-byte character is harmless); a trailing `\r` is ignored; a damaged line is logged and skipped; a final line without `\n` still counts at end of input. A bare `{"t":"done"}` (the end of `--list-devices`) is accepted.
- **`Exited` is always last** and arrives after every event the process wrote; then the channel closes. Events are delivered while the process runs, not after it ends.
- **A job is one process.** Stderr is null (an unread pipe cannot block the helper); stdin gets the PCM from its own thread as little-endian `f32` and is then closed; `cancel` and `Drop` kill the process; the process runs at lower priority (`setpriority(…, 5)` right after spawn on Unix; `BELOW_NORMAL_PRIORITY_CLASS | CREATE_NO_WINDOW` as creation flags on Windows).
- **`version` and `list_devices` cannot hang the caller**: 15 s and 30 s limits, then the helper is killed and the answer is `RunError::Protocol`.
- **A resampler error never yields wrong-rate samples**: `to_16k` returns an empty vector (and logs) instead.
- **Nothing is hidden.** A marked segment (`rules::low`) is only a mark (D4). `MEAN_P_WARN = 0.5` is a starting value (gate D8 gave no threshold); the per-segment constants are provisional.
- **`fold` is the one normal form** for phrase matching: lower case, Arabic diacritics (U+064B–U+065F, U+0670) and tatweel removed, alef forms (أ إ آ ٱ) unified to ا, every character that is not a letter or digit a space, spaces collapsed. Both the text and the phrase file are folded; a phrase matches anywhere in a segment.
- **`stage2` picks the fastest by whole-job time** (model load included) separately for trials of at most `SHORT_MAX_MS` and longer ones; a tie goes to the CPU, so a slower integrated GPU never wins; no long trial means no choice. `load_choice` returns `None` for a missing or damaged file and for a choice made for another `HELPER_VERSION` or model SHA-256; `save_choice` writes a temporary file and renames it.
- **Transcript storage** (`PRAGMA user_version = 1`): `transcript(object_id TEXT PRIMARY KEY, status CHECK in ('done','no_speech'), model, helper_version, created_ms, audio_ms, speech_ms, mean_p, wall_ms)` and `segment(object_id REFERENCES transcript ON DELETE CASCADE, idx, t0_ms, t1_ms, text, p, no_speech, low, PRIMARY KEY(object_id, idx))`. The key is the AMS object id (`teams_proto::voice::object_id`, computed by the caller: this crate does not know Teams). Only `Done` and `NoSpeech` are stored; a failed job stays in memory, and Teams' preview text lives in the media cache, not here. `Segment` has no serde, so its fields are columns; `low` is stored so a reader (the MCP server) needs no rules.
- **The file appears on the first write.** `open_rw` creates it, `open_ro` never does, and a missing file means no transcripts. A file with a newer `user_version` is never written to: `open_rw` gives `Newer`, `open_ro` gives `None`. A file with `user_version` 0 (just created, tables not yet written) also reads as `None` from `open_ro`. `put` is one transaction: a failure leaves the old transcript.
- **One-way dependencies:** no workspace crate. `crates/mcp` never depends on `store` either, so it reads transcripts through this crate.

## Side Effects
- `Runner::start`, `version`, `list_devices`: spawn the helper process; `start` also spawns two threads (PCM writer, stdout reader that reaps the process).
- `save_choice` / `load_choice`: read and write `choice.json` in the given directory.
- `TranscriptDb::open_rw` creates the SQLite file (and its `-wal` and `-shm` files next to it); `put` writes it; `open_ro` reads it and may create the `-shm` file of a WAL database.
- Logging via `tracing`: `warn!` for a damaged helper line or a failed resample, `debug!` when the priority could not be lowered.
- No network, no other disk access. The app gathers disk and CPU facts (`stt` makes no disk call); `missing_instructions()` only reads CPU feature flags.

## Verification
- Run (CI only; see the repository rules): `cargo test -p stt`. Unit tests [src/tests.rs]: `threads_for` (1, 2, 12, 32 cores, in a call or not), `deadline`, helper arguments, `to_16k` (length, constant signal, a tone, tiny input), the line parser (every line type, unknown type, CRLF, a line split mid-character, invalid UTF-8, `--list-devices`), every rule (including a zero-length segment and the phrase file matching itself), `stage1` per gate, `stage2` per band and CPU over a slower iGPU, `band` at 16.0/16.1/40.0/40.1, `load_choice` for another helper version or model, the pins. Integration test [tests/runner.rs] against `stt-fake-helper`: events in order and before exit, a long recording written whole, no-speech, an error line and exit code, `cancel` ending a `hang`, dropping a `Job` killing the child, a missing helper, `version`, `list_devices`. No test needs the model or the real helper.
- Database tests [src/db/tests.rs], on real SQLite files in a temp dir: round trip, no-speech with no segments, `put` replacing a transcript and its segments, a failed `put` rolling back, WAL / foreign keys / version 1, cascade delete, the status CHECK, reopening, a writer and a read-only reader on one WAL file, a read-only connection refusing writes, `open_ro` on a missing file (creates nothing) and on a schema-less file, a newer `user_version` (`Newer` / `None`, file untouched), counts and the median (odd, even, zero audio).
- `scripts/check-stt-layers.sh` (run in CI).
- `assets/speed-test.m4a` in the repository is a 3 s synthetic placeholder until the author records the real clip (about 30 s of Egyptian Arabic with English terms, about 250 KB).

Parent crate contract: [crates](../EGM.md)
