# transcribe

## Overview
One voice message through the speech-to-text engine the user chose in IronTeams Settings › Speech to text. The desktop app's Transcribe queue (`ironteams/src/backend/speech.rs`) and the MCP server's `transcribe_voice` (`mcp/src/transcriber.rs`) both run an `Engine` through `Engine::transcribe`, so they share one dispatch path. Engines: Whisper on this computer (the `ironteams-whisper` helper and the models the app's Settings page installed) and ElevenLabs (the user's own key; the audio leaves the computer). Design: docs/designs/speech-to-text.md, docs/designs/elevenlabs-stt.md; the MCP side: docs/mcp.md.

A new engine is one more `Engine` variant with its module, and one arm in `select`; the MCP server takes its engine from `select` and needs no change.

## Interface
- [lib.rs] `Engine {Whisper(whisper::Whisper), ElevenLabs(elevenlabs::ElevenLabs)}`: `stored_name()` (the `stt::db` engine value), `async transcribe(Input, cancel: Arc<AtomicBool>, Watch) -> Result<stt::db::Stored, JobError>` (the transcript to store; storing is the caller's). `Input {object_id, bytes, audio_ms: Option<u64>, max_ms: Option<u64>}`. `Seen {Segment(&Segment), Progress(u8), Retry, Upload(u8)}`, `Watch = Arc<dyn Fn(Seen) + Send + Sync>`, `quiet()`. `JobError {NoAudio, ClipTooLong, TooLong, Failed, Cancelled, Cloud(elevenlabs::Failure)}` with `text()` (fixed sentences: `NO_AUDIO`, `CLIP_TOO_LONG`, `TOO_LONG`, `FAILED`, the ElevenLabs failure texts). `in_use(chosen: SttEngine, has_key) -> SttEngine` (ElevenLabs only with a saved key; the app's `Keys::engine` asks here too). `select(Setup {config_dir, data_dir, read_key, threads, cloud}) -> Result<Engine, NotReady>` (blocking): `general.json`'s `stt_engine` and `elevenlabs_host`, the key through `read_key` only when ElevenLabs is the saved choice, Whisper when `whisper::installed`. `NotReady {Whisper, ElevenLabsKey}` with `what()` (what to set up, for a sentence).
- [whisper.rs] `Whisper {layout, threads}` and its `transcribe` (decode with `voice::decode`, `stt::audio::to_16k`, the `choice.json` pick for the length, `run_plan` with `Runner::start` in `spawn_blocking` under `runner::deadline`, the GPU count saved in `choice.json`, `stored`). The install layout: `Layout {new, data_dir, tools, helper_root, helper(build), archive(build), models, model_file(pin)}`, `PROGRAM`, `HELPER_DIR_PREFIX`, `build_name`, `helpers_here`, `Files {builds, model, vad_model, missing_bytes}` (`read`, `complete`), `installed(layout)`. The job loop: `JobEvents` (implemented for `stt::runner::Job`; tests script it), `Done`, `Outcome`, `drive`, `run_plan`, `Plan`, `plan(choice, audio_ms, builds)`, `count_gpu`, `stored`, `spec`, `RATE`, `UNMEASURED_SPEED`. The app's Settings page (`speech_install.rs`) and dictation use the layout, `plan` and `spec`.
- [elevenlabs.rs] The client moved from the app's `backend/cloud_stt.rs` (which now re-exports it): `Cloud::new(suppressed)` (the app passes `external::suppressed()`: tests and demo mode send nothing), `find_host`, `check_permission`, `transcribe(key, host, Audio, cancel, progress)`, `cooling`, `clear_cool_off`, `Audio {M4a, Pcm16}`, `Failure` with `text()` and `cools_off()`, `CloudText`, `HOSTS`, `MODEL`, `region_name`, `deadline`, `client_builder`, `cloud_stored`. `ElevenLabs::new(cloud, key, host)` and `on_host(f)` (told when the key's host is found or changes; the app writes it to `general.json`, the MCP server does not), and its `transcribe` (the length from `Input.audio_ms` or one decode, the cap, the host search when none is known, one request with the `.m4a` as it is; the upload's share as `Seen::Upload`). No `Debug` on `ElevenLabs`: it holds the key.
- [elevenlabs/testing.rs] (feature `testing`, and this crate's tests): the loopback HTTP server (`Server::{start, on, requests}`, `Req`, `reply`, `find`), the synthetic answers (`ANSWER`, `MODELS`, `NO_CREDITS`, ...), `KEY` and `Cloud::loopback(port)`. The app's tests and the `mcp` tests use it.

## Invariants
- **One dispatch path.** The app and the MCP server both run `Engine::transcribe`; what differs is around it (the app's queue, rows, ElevenLabs-to-Whisper fallback and the host kept in `general.json`; the server's one job at a time, caps and timeout).
- **The engine is the user's choice.** `select` follows `in_use`, the rule of the app's Transcribe button; the keyring is read only when ElevenLabs is the saved choice. Nothing here downloads or installs an engine.
- **The ElevenLabs key** never reaches a log line, an error or a returned value (`ElevenLabs` has no `Debug`; the request header is marked sensitive; see the client's own rules in [elevenlabs.rs]).
- **Fixed failures.** `JobError::text` is a fixed sentence; the helper's error text, a server body or a network error is logged by class only and never returned.
- **One-way dependencies:** `stt`, `voice`, `appearance`, `teams-proto`; never `store`, `ironteams` or `slint` (`scripts/check-stt-layers.sh`), so the MCP server may depend on it.

## Side Effects
- `select`: reads `general.json`, calls `read_key` (the keyring) for ElevenLabs, stats the installed files.
- `Whisper::transcribe`: decodes in `spawn_blocking`, runs one `ironteams-whisper` helper per run (lower priority, stderr discarded, killed on cancel or deadline), may rewrite `choice.json` (GPU count).
- `ElevenLabs::transcribe`: network to ElevenLabs (`GET /v1/models` per host when no host is known, one `POST /v1/speech-to-text`).
- Nothing here writes the transcripts file: the caller stores the `Stored` it gets.

## Logging
- `speech:` lines: engine selected (chosen and in use), a job's start (audio length, threads, pick), done (audio, wall and speech time), deadline, failure class, the length cap; `elevenlabs: request` (host, status, audio seconds, bytes, time, tries, failure class). Never the transcript's text or the key.

## Verification
- CI only: `cargo test -p transcribe` (the choice table, `select` on temp folders, ElevenLabs through the dispatch against the loopback server with the speed test's clip, the length cap, Whisper's fixed failures, and the moved client tests in `elevenlabs/tests.rs`), plus the app's `speech`, `speech_key`, `speech_install` and `dictation` tests and the `mcp` transcriber tests.

Parent crate contract: [crates](../EGM.md)
