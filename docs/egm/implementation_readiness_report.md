# Goldfish Review Report: Implementation Readiness (Stage 9)

**Target:** `/data/personal_projects/teams-in-rust/docs/designs/speech-to-text.md` (lines 811..1473: Detailed Implementation Plan and Verification Plan)

**Mode:** uninterrupted, single pass.
**Code baseline:** `dev` at aa2ea161, checked out read-only at `/tmp/claude-1000/-data-personal-projects-teams-in-rust/034e34bd-c1e8-4230-8d9e-c2ac672e4ce0/scratchpad/wt-dev`. Below, `DEV/` means that directory. The `/data/personal_projects/teams-in-rust` tree was not used for code.

**Verdict: not ready to implement.** The plan breaks the Zero-Decision Rule in many places, names symbols that do not exist in `dev`, orders slices so that an early slice cannot compile, and omits files that must change for CI to pass.

## Reviewer Status

| Reviewer | Status |
| --- | --- |
| `egm-implementation-readiness` | completed |
| `egm-codebase-details` | completed |
| `egm-style` | completed |

Failed Reviewers: none.

## Severity Count

- Blocker: 9
- Major: 22
- Nit: 25

Each finding lists the reviewers that reported it. Where reviewers rated the same issue differently, the higher rating is used.

---

# Blockers

### B1. Dependencies are not declared, and the plan names crates that do not exist in the workspace - Severity: Blocker
* **Reviewers:** `egm-implementation-readiness` (B1, M11), `egm-codebase-details` (B3, M3, M4), `egm-style` (M2)
* **Lines:** 944-954, 989-990, 1002, 1098-1103, 1154+, 1252-1253, 1378-1379
* **Problem:**
  * `crates/ironteams/Cargo.toml` is not listed as modified in any slice. It has no `stt` dependency, so slices 5 and 6 cannot compile (`DEV/crates/ironteams/Cargo.toml:10-57`).
  * L1103 and L1002 say "`fs2` or `statvfs`, whichever the workspace already has". Neither exists in any workspace manifest or source file. `fs4` and `sysinfo` do not exist either.
  * `libc` appears only in `devices` (optional) and `webhost`. `windows-sys` appears only in `crates/tray` (`DEV/crates/tray/Cargo.toml:34`). `GlobalMemoryStatusEx`, `sysctl`, `statvfs`, `setpriority` and `GetDiskFreeSpaceExW` therefore all need new dependencies.
  * The `stt` manifest says `log`, but the workspace uses `tracing` (`DEV/crates/ironteams/Cargo.toml:53`). It says "`thiserror` or `anyhow`, whichever the workspace already uses", but both are used (store uses `thiserror`, mcp and ironteams use `anyhow`; the library crates use `thiserror` 2.0.21). `rubato` has no version and no sinc parameters.
  * Release 2 needs FTS triggers that call Rust folding. The store does this with `create_scalar_function` (`DEV/crates/store/src/fts.rs:22-25`, `migrations.rs:131-150`), which needs rusqlite's `functions` feature (`DEV/crates/store/Cargo.toml:10`). The plan lists only `bundled`.
  * The `mcp` dependency line must also add `"dep:stt"` to `server = [...]` (`DEV/crates/mcp/Cargo.toml:34-44`).
  * `cargo machete` runs in CI (`DEV/.github/workflows/ci.yml:64`), so an unused or missing dependency fails the slice.
* **Fix:** add `crates/ironteams/Cargo.toml` (Modify) to slice 5 with `stt = { version = "0.0.0", path = "../stt" }`. Pick and pin the crates: `libc` (unix) for `statvfs`, `sysctl`, `setpriority`; `windows-sys` with `Win32_System_SystemInformation`, `Win32_Storage_FileSystem`, `Win32_System_Threading` for `GlobalMemoryStatusEx`, `GetDiskFreeSpaceExW`, `BELOW_NORMAL_PRIORITY_CLASS` (0x4000, OR-ed with `CREATE_NO_WINDOW`, as `DEV/crates/voice/src/encode.rs:122-129` does). Use `tracing = "0.1.44"`, `thiserror = "2.0.21"`, a pinned `rubato` with explicit sinc parameters, and `rusqlite = { version = "0.43", features = ["bundled","functions"] }`. Follow the workspace convention `version = "0.0.0", path = ...` and `edition.workspace = true`. Add the `mcp` optional dependency line. State how stage 1 detects GPUs (design L281; the plan omits it).

### B2. `VoiceCmd::Play` does not exist, and `play-from` has no `url` - Severity: Blocker
* **Reviewers:** `egm-implementation-readiness` (B2), `egm-codebase-details` (B1), `egm-style` (M12)
* **Lines:** 1204, 1215-1219
* **Problem:** `VoiceCmd` has `Toggle(String,String)`, `Seek(String,String,f32)`, `CycleSpeed`, recorder and preview variants, `DownloadFfmpeg` (`DEV/crates/ironteams/src/backend/voice_messages.rs:52-67`). There is no `Play`. Rust enum variants have no defaults, so "`start_ms: u32`, defaulting to 0" cannot be written. Seeking already works: `voice_seek` (`voice_messages.rs:441`) and `voice_play(key,url,fraction)` (`:461-507`) pass a start `Duration` to `Player::play(key, clip, at, speed)`. "Seeks by skipping samples" re-invents it. `VoiceStore.play-from(key, t0-ms)` has no `url`, but every play path needs one to fetch an uncached clip (`voice_bytes(key,url)`, `:284`). Item 35 repeats the file path of item 30.
* **Fix:** delete item 35. Choose one of: (a) map `play-from(key, url, t0-ms)` to `VoiceCmd::Seek(key, url, t0_ms / duration_ms)`; (b) add `VoiceCmd::PlayFrom(String, String, u32)` and refactor `voice_play` to take an `at: Duration`. In both cases add `callback play-from(string, string, int)` to `VoiceStore` (`DEV/crates/ironteams/ui/molecules/voice_player.slint:10`) and wire it in `DEV/crates/ironteams/src/ui/voice.rs:37-69`. Keep one file path for the change.

### B3. MCP gateway has no way to reach the transcripts file, and the MCP change list is incomplete - Severity: Blocker
* **Reviewers:** `egm-implementation-readiness` (B3, M7), `egm-codebase-details` (M7, B3), `egm-style` (M11)
* **Lines:** 1255-1295
* **Problem:**
  * `Gateway` stores no `Paths` or `Config` (`DEV/crates/mcp/src/gateway.rs:446-456`). `connect` loads `cfg` and drops it (`:549-577`). `Gateway::new` has three call sites: `gateway.rs:564`, `DEV/crates/mcp/src/testing.rs:550`, `DEV/crates/mcp/src/gateway/tests.rs:657`. `testing.rs` is in no file list.
  * `Gateway::voice` has no return type; `Gateway::image` returns `Result<Opened<T>, String>`.
  * Behaviour is undefined when the transcripts file is missing or `open_ro` fails.
  * The success outcome is named `ok`; the existing name is `returned` (`gateway.rs:1051`). The `failed`-status output is undefined. An out-of-range index should use the existing `missing` outcome.
  * Texts and tests that change but are not listed: `ATTACHMENT_LATER` ("only images can be opened", `gateway.rs:76`); tool descriptions in `DEV/crates/mcp/src/server/read.rs:184, 212`; the test `files_and_voice_messages_pass_the_same_gate_then_are_not_available` asserts voice returns `ATTACHMENT_LATER` and fails once voice is served (`DEV/crates/mcp/src/server/tests.rs:1512-1540`); `DEV/docs/mcp.md:76, 217, 294` and its sync marker (`:303`).
  * L1262-1263 says the rule is "copied ... so the app and MCP share one implementation". A copy is not shared; item 43 (L1281-1282) says it moves.
* **Fix:** add `transcripts: Option<PathBuf>` and `with_transcripts(path)` to `Gateway` (pattern: `with_legacy_notice`, `gateway.rs:537`). Set it in `connect` from `paths.transcripts_path_for(&cfg)` and set a temp path in `testing.rs`. Give `pub async fn voice(&self, p:&Permit, message_id:&str, index:u32) -> Result<Opened<String>, String>`. Map a missing or unopenable file to `VOICE_NOT_TRANSCRIBED`. Use outcomes `returned`, `not_transcribed`, `no_speech`, `missing`; define the `failed` text. Reword `ATTACHMENT_LATER` to files only, update the read.rs descriptions, rewrite the test at `server/tests.rs:1512` to File-only plus a new voice test, and add `docs/mcp.md` and `testing.rs` to slice 7's file list. Write "moved into `teams_proto::voice`" instead of "copied".

### B4. `SpeechCmd` is split across two files, and slice 2 refers to a type created in slice 5 - Severity: Blocker
* **Reviewers:** `egm-implementation-readiness` (B4), `egm-codebase-details` (M9, M18), `egm-style` (M9)
* **Lines:** 926-927, 965-968, 1093-1097, 1158-1159
* **Problem:** Slice 2 (item 8) adds `Cmd::Speech(SpeechCmd)`, but `SpeechCmd` first appears in slice 5 (item 23). Each slice is its own PR built in CI, so slice 2 does not compile. Slice 5 defines `SpeechCmd` in `speech_install.rs` and slice 6 "adds" variants from `speech.rs`; one Rust enum cannot be split across files. Dispatch is unspecified: the `Engine::handle` match (`DEV/crates/ironteams/src/backend/mod.rs:1153`, next to `Cmd::Voice`), the lane in `store_lane` (`DEV/crates/ironteams/src/backend/in_order.rs:54-76`, not listed), and the new `Engine` fields for the job queue and open DB. `backend/mod.rs` is listed only in slice 2, but slices 5, 6, 11 and 12 also edit it (`mod` lines, `Cmd::Speech`, dispatch arm, `Engine` field). `lib.rs` (item 12, L965-968) re-exports `db` (slice 4) and `search_key` (slice 10) in slice 3, and omits `speed` (item 17) and `summary` (item 47).
* **Fix:** define one `#[derive(Debug, Clone)] pub enum SpeechCmd` in `backend/speech.rs`, created in slice 5 with every release-1 variant; `speech_install.rs` handles a subset. Move `Cmd::Speech` and the `speech`/`speech_install` module declarations to slice 5 and delete "and later" in L926. Add `Cmd::Speech(c) => self.speech_cmd(c).await?` and the lane `"speech"`. List `in_order.rs` and the `Engine` struct and `Engine::new` changes. List `backend/mod.rs` in every slice that edits it. State that `lib.rs` gains each `mod` in the slice that creates the module, and which feature gates each.

### B5. New `VoiceItem` and `VoiceData` fields break struct literals the plan does not list - Severity: Blocker
* **Reviewers:** `egm-implementation-readiness` (B5), `egm-codebase-details` (B3)
* **Lines:** 1181-1192
* **Problem:** `VoiceData` has no `Default`. Literals exist at `DEV/crates/ironteams/src/ui.rs:1169` (a test), the `VoiceData` to `VoiceItem` mapping at `ui.rs:443-450`, and `VoiceItem` literals at `DEV/crates/ironteams/src/ui_tests/fix_ui.rs:74` and `ui_tests/shortcuts.rs:434`. `row_fingerprint.rs:105-117` destructures exhaustively (listed). The field types of `VoiceItem` and `TranscriptPart` are not fully defined; `stt-label`, `hidden`, progress and error text are inconsistent with section 8 (L388-392).
* **Fix:** add `ui.rs`, `ui_tests/fix_ui.rs`, `ui_tests/shortcuts.rs` to slice 6 with the exact edit (for example `ui.rs:443` maps `stt_state`, `segments`, `hidden_count`). Define `TranscriptPart { text: string, low: bool, t0-ms: int }` and the full `VoiceItem` field list including `stt-progress: int` and `stt-error: string`. State once that `hidden` exists only in `SegmentData`.

### B6. Helper packaging and installation are not specified - Severity: Blocker
* **Reviewers:** `egm-implementation-readiness` (B6), `egm-codebase-details` (M5)
* **Lines:** 866-888, 1104-1107
* **Problem:** Item 4 "uploads the archive" without giving the format, the layout inside it, or the DLLs included for Windows Vulkan. Item 23 sends helper builds through `pinned_download`, but no step unpacks them, sets the executable bit (compare `DEV/crates/ironteams/src/backend/ffmpeg_tool.rs:343-352`), places them in `<data dir>/tools/ironteams-whisper-<version>/<build>/`, or checks the result. "Run `--version`" does not say what is compared.
* **Fix:** use one archive format on every OS. `tar.xz` lets the code reuse `ffmpeg_tool::extract_entry` (generic over `impl Read`, `:226-251`) and `lzma_rust2::XzReader` (`:334`). Give the entry path for each build. State the temp-file, rename and `0o755` steps as ffmpeg's `place` does (`:332-341`). Define the `--version` output, for example `ironteams-whisper 1.9.6-1`, and require it to equal `HELPER_VERSION`.

### B7. Required constants depend on private data the implementer cannot see - Severity: Blocker
* **Reviewers:** `egm-implementation-readiness` (B7), `egm-codebase-details` (M22), `egm-style` (N17)
* **Lines:** 1014-1016, 1369-1370 (also design L339-340)
* **Problem:** `P_LOW` and `NO_SPEECH_HIGH` "start from the probe data"; probe outputs never leave the user's machine (`stt_probe_plan.md`, Privacy section). `TERMS` is "seeded with the probe's 30 terms and their Arabic spellings", but those terms are not in the repo, and the probe plan says "about 30" and produced no Arabic spellings. `HALLUCINATIONS` is given only as "such as ...".
* **Fix:** write the numeric thresholds, the full hallucination list and the full term table into the plan, or name a fixture file the author supplies before slice 3 (constants) or slice 10 (terms). Until then, state the placeholder value and mark the slice as blocked on that input.

### B8. Settings search registration is in the wrong file - Severity: Blocker
* **Reviewers:** `egm-codebase-details` (B2), `egm-implementation-readiness` (M19)
* **Lines:** 1146-1150
* **Problem:** The registry is `DEV/crates/ironteams/src/backend/settings/index.rs`: `PAGES: [(&str,&str); 14]` at `:4` must become 15, rows go in `INDEX` at `:30`. `src/ui/settings.rs` only imports `SFind` (`:41`); `command.rs:47-55` fills it from `st::find`. Also affected: `DEV/crates/ironteams/src/ui_tests/settings_shots.rs:23` (hard-coded `PAGES: [&str; 14]`) and `backend/settings/EGM.md:50`. The pattern to follow is the test at `backend/settings/tests.rs:503-522`. The nav entry needs an icon; `ui/icons/mic.svg` exists.
* **Fix:** change the item to `backend/settings/index.rs`: add `("speech","Speech to text")` to `PAGES` and `INDEX` rows for "transcribe whisper speech". Add `ui_tests/settings_shots.rs` and `backend/settings/EGM.md` to the file list. Name the icon `ui/icons/mic.svg`.

### B9. "Download anyway" contradicts the earlier sections on low RAM - Severity: Blocker
* **Reviewer:** `egm-style` (B1)
* **Lines:** 822-824, 1026-1028 (also L284, L770-771)
* **Problem:** The plan says a low-RAM verdict "shows a warning and still allows the download". Technical Plan section 3 (L284) says "Will not work: ... under 3 GB of free RAM". The NFR section (L770-771) says Stage 1 "refuses machines with under 3 GB of free RAM". Item 17 uses a third vocabulary ("usable", "slow", "too slow"). A reader cannot tell whether under 3 GB blocks the download, a decision with an out-of-memory consequence. The same bullet says the helper "would crash"; the failure is an illegal-instruction start error.
* **Fix:** state one rule in one place, for example: "No AVX2 or too little disk: download disabled. Under 3 GB free RAM, 'slow' or 'too slow': warning, download allowed." Align L284, L770 and item 17 to it. Replace "would crash" with "fails to start with an illegal-instruction error".

---

# Majors

### M1. The generic downloader is underspecified and conflicts with the code it replaces - Severity: Major
* **Reviewers:** `egm-implementation-readiness` (M1), `egm-codebase-details` (M1, M2), `egm-style` (M1, M13)
* **Lines:** 898-940
* **Problem:**
  * The API is shown without `async`, but the existing code is async reqwest (`DEV/crates/ironteams/src/backend/ffmpeg_tool.rs:273`) and `reqwest` has no `blocking` feature (`ironteams/Cargo.toml:32`).
  * Resume with a streaming SHA-256 must first re-hash the existing `.part` prefix; not stated.
  * ffmpeg writes `.ffmpeg-<ver>-<arch>.<pid>.part` and deletes it in every case (`ffmpeg_tool.rs:385-399`). "Behaviour is unchanged apart from resume" (L918-921) understates the change: the downloader now follows redirects to allowed hosts, hashes while streaming, checks free space. It does not say which `dest_dir` and `name` ffmpeg passes, or whether the archive is still deleted on failure.
  * `Problem::text()` messages say "ffmpeg" (`:116-135`). The `Cancelled` text is undefined, and the test `every_message_is_plain_language` (`:660-693`) lists every variant.
  * The calls the moved code must keep are not named: `teams_proto::client::install_crypto_provider()` (`:274`) and the `crate::external::suppressed()` guard (`:426`); without the guard, tests and demo mode could download 874 MB. Whether the single `RUNNING` guard (`:269`) covers speech downloads is undecided.
  * Tests: "the pattern already used for ffmpeg if present; otherwise a `tokio` test server" is a hedge. The ffmpeg tests (`:463-694`) never touch the network and build tar fixtures. The downloader is `https_only(true)` (`:277`), so a plain-HTTP local server is refused. Redirects between named hosts need DNS overrides. "Injected free-space function" has no parameter in the signature.
* **Fix:** `pub(super) async fn download(pin:&PinnedFile, dest:&Path, progress:impl Fn(u64,u64)+Sync, cancel:&AtomicBool, env:&DownloadEnv) -> Result<PathBuf,Problem>` with `DownloadEnv { https_only: bool, free_space: fn(&Path)->io::Result<u64> }`, or `download_with(client: reqwest::Client, ...)` where tests build a client with `https_only(false)` and `.resolve("allowed.test", 127.0.0.1:port)`. Name the server: a hand-written `tokio::net::TcpListener` responder, as in `DEV/crates/ironteams-cli/src/spike.rs`. Keep message text in callers (`Problem` gets no `text()`). Define the ffmpeg `.part` name and keep-or-delete rules, and restate both guards.

### M2. `Engine::in_flight()` is the wrong call-state check - Severity: Major
* **Reviewers:** `egm-implementation-readiness` (M2), `egm-codebase-details` (M19)
* **Lines:** 1163-1164, 1413
* **Problem:** `in_flight()` returns the account-switch `InFlight { call, recording, unsent, uploads }` and locks the store to count the outbox (`DEV/crates/ironteams/src/backend/inflight.rs:109-134`). Used as a pause condition it pauses backfill whenever the outbox is not empty.
* **Fix:** use `self.calls.in_call()` (`DEV/crates/ironteams/src/backend/call/global.rs:7`) under `#[cfg(feature = "calls")]`, as `voice_messages.rs:523-524` does.

### M3. The transcribe command cannot get the ids it needs, and queue rules are missing - Severity: Major
* **Reviewers:** `egm-implementation-readiness` (M3), `egm-codebase-details` (M9), `egm-style` (N9)
* **Lines:** 1158-1159, 1211-1212, 1170-1171
* **Problem:** `Transcribe { key, url, conversation_id, message_id }` needs ids, but `VoiceItem` holds only `key` and `url` (`DEV/crates/ironteams/ui/tokens/types.slint:78`), as does `VoiceData` (`data.rs:106-118`). `Retranscribe { key, … }` leaves fields undefined. Missing queue rules: dedupe of a second click, what a queued row shows (`stt-state` has no `queued`), cancelling a queued job versus the running one. "In memory, holding one running job at a time" is unclear. Pending local voice messages use the key `local-<id>` (`voice_messages.rs:652`), which changes after upload. "Switches on account change" is unneeded: an account switch relaunches the process (`inflight.rs:1-7`, `ui/settings/hooks.rs:163-169`).
* **Fix:** either add `message-id` to `VoiceItem` or resolve message and conversation in the engine from the current view plus the row id. Define every variant's fields; `Retranscribe` takes the same fields as `Transcribe`. Add a `queued` state or state that queued rows show `running` at 0%. Say "one running job and a FIFO of waiting jobs, in memory". Disable Transcribe for `local-` keys. Delete the account-change sentence.

### M4. Streaming text is lost when a row is rebuilt, and the row model has no update path - Severity: Major
* **Reviewers:** `egm-implementation-readiness` (M4), `egm-codebase-details` (M9)
* **Lines:** 1167-1178, 1213
* **Problem:** Rows are rebuilt by `voice_rows` on every `mark(messages)` (`DEV/crates/ironteams/src/backend/voice_messages.rs:205`), and the plan has it read only the DB. Segments reach the DB only at `Done`, so any render during a job resets the row to `none` and wipes partial text. `UiHandle::voice_transcript` "updates the matching row model in place", but `ui/voice.rs` only sets globals (`:12-33`) and nested `Msg.voices` models have no update path.
* **Fix:** keep running-job state (key, partial segments, progress) in `speech.rs` memory, have `voice_rows` merge it before reading the DB, and redraw with `self.mark(|d| d.messages = true)` as `fetch_voice` does (`voice_messages.rs:334`). Drop the in-place model update.

### M5. Speed-test choice and job timings have no workable store - Severity: Major
* **Reviewers:** `egm-implementation-readiness` (M5), `egm-codebase-details` (M6)
* **Lines:** 1109-1110, 1312-1321, 1315 (design section 13)
* **Problem:** `kv speech-choice` lives in the per-account message store, but the helper and models are shared by all accounts and Remove deletes them for all. Other accounts keep a stale `Ready` or must each rerun the speed test. `bundle_text(data_dir, choice, db)` is called from `DEV/crates/ironteams/src/main.rs:502-510` (`--report-problem`, before any engine or store exists) and `ui/settings/hooks.rs:173-184`; both have only `Paths`. `stt` may not depend on `store`. The "last 20 jobs" timings have no storage in the plan.
* **Fix:** store the choice and a ring of the last 20 job timings as JSON in `<data dir>/models/whisper/speech-state.json`. Signature: `stt::summary::bundle_text(data_dir:&Path, transcripts:Option<&Path>) -> String`; call sites compute the path from `paths.load_config()`.

### M6. Deletion and lifecycle rules are incomplete - Severity: Major
* **Reviewers:** `egm-implementation-readiness` (M6), `egm-codebase-details` (M12, nits)
* **Lines:** 1233-1245, 1059, 1066
* **Problem:** Hooks cover only `delete_message_local` (`DEV/crates/ironteams/src/backend/mod.rs:1022-1028`, the user's own delete) and `delete_conversation`. Sender-side deletions arrive through `upsert` with `deleted = excluded.deleted` (`DEV/crates/store/src/lib.rs:180`), so the transcript survives and release 2 search would still return it (the store's own search excludes them, `:551, :584`; concepts brief rule 6). `SpeechCmd::DeleteTranscripts` while `speech.rs` holds an open read-write connection fails on Windows; close-then-delete versus `DELETE FROM` is undecided. `open_rw` on a file at a newer `user_version` is undefined. `remove_account_cache` (`ui/settings/misc.rs:177-198`) deletes only one DB, so guest-tenant `transcripts-<label>-<tenant>.sqlite` files remain; the order relative to the early return at `misc.rs:187-192` is unstated. Refs are deleted by `message_id` alone (`store/src/lib.rs:435`), not scoped to the conversation.
* **Fix:** add a hook where an upserted message turns `deleted = 1`, or filter search hits against the store's deleted flag. Specify: close the connection, delete the file with `-wal` and `-shm`, reopen. `open_rw` falls back to `open_ro` when the version is newer. `forget_*` does nothing and does not create the file when no transcripts file exists. State the guest-tenant file handling and the ordering around the early return.

### M7. The AI-access warning is in a different file, and no new text is given - Severity: Major
* **Reviewers:** `egm-implementation-readiness` (M8), `egm-codebase-details` (M8), `egm-style` (M15)
* **Lines:** 1305-1308
* **Problem:** The warning is `AiAccessWords.attachments-warning()` in `DEV/crates/ironteams/ui/organisms/ai_access.slint:119-121` (used at `:205, :217, :432`). `mcp_access.rs` has only `CHANNEL_ATTACHMENTS` and unrelated constants (`:33-42`). It is asserted in `src/ui_tests/ai_access.rs:397` and quoted in `docs/mcp.md:62`. The plan's wording ("voice messages are shared as their transcripts") differs from design section 9 ("spoken content will reach the AI app", L423).
* **Fix:** name `ai_access.slint`, `ui_tests/ai_access.rs` and `docs/mcp.md`; write the exact new sentence once and use it in both places.

### M8. `object_id` and `object_key` disagree - Severity: Major
* **Reviewers:** `egm-implementation-readiness` (M9), `egm-style` (M11, M14)
* **Lines:** 1178, 1278-1282
* **Problem:** `object_key` returns `String` with a `"media"` fallback and character filtering (`DEV/crates/ironteams/src/backend/voice_messages.rs:141-151`). Cache file names depend on it and `voice_rows` skips empty keys (`:209`). The proposed `Option<String>` changes that and the plan does not say what the app does on `None`. L1178 says `object_key` "becomes `pub(crate)`"; it already is. L1178 and item 43 conflict.
* **Fix:** keep `fn object_id(url:&str) -> String` with identical rules and move the existing test (`voice_messages.rs:770-776`) to teams-proto, or specify `None` maps to `"media"`. Delete the `pub(crate)` bullet and replace it with "`object_key` calls `teams_proto::voice::object_id`".

### M9. Helper workflow and C++ program have unspecified build and test details - Severity: Major
* **Reviewers:** `egm-implementation-readiness` (M10), `egm-codebase-details` (M15)
* **Lines:** 832-888
* **Problem:**
  * The smoke test needs `--model` and `--vad-model`; the plan does not say which model each of the seven jobs downloads (874 MB each, or a pinned `ggml-tiny`), or whether the helper skips loading the model when VAD finds no speech.
  * GitHub runners have no Vulkan GPU and Metal on macOS runners is unreliable; the smoke test on GPU builds should use `--cpu`.
  * `glslc` is, as far as the reviewers know, not packaged for ubuntu-22.04 (whisper.cpp's CI uses the LunarG SDK). Neither reviewer verified this; confirm it. The Windows LunarG "pinned action version" is not named.
  * Windows needs `CMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded` or the VC++ redistributable. Metal needs `GGML_METAL_EMBED_LIBRARY=ON` for a single-file helper. The macOS deployment target is unset. "Statically" is not a CMake option: state `BUILD_SHARED_LIBS=OFF` and `WHISPER_BUILD_EXAMPLES=OFF`.
  * The `--list-devices` output format is undefined, but `list_devices` must parse it.
  * `whisper-helper.yml` triggers only on `workflow_dispatch` and `ci/whisper-helper-*`, so the slice 1 PR into `dev` is never built, contradicting the "checked by CI" rule at L813.
* **Fix:** specify the model and `--cpu` for the smoke test, name the Vulkan SDK source and action version, add the CMake flags and deployment target, define the `--list-devices` format, and add a `pull_request` trigger with `paths: [tools/whisper-helper/**, .github/workflows/whisper-helper.yml]`.

### M10. Running VAD separately loses the original timestamps - Severity: Major
* **Reviewers:** `egm-codebase-details` (M16), `egm-implementation-readiness` (M10)
* **Lines:** 851-852
* **Problem:** If the helper calls `whisper_vad_*` and feeds only speech samples to `whisper_full`, `t0_ms` refers to the cut audio. Play-from (L1204) and search seeking (L1395) would land in the wrong place. The plan leaves "`whisper_vad_*` then `whisper_full`" versus whisper.cpp's integrated `params.vad` / `vad_model_path` undecided.
* **Fix:** set `whisper_full_params.vad = true` and `vad_model_path` so whisper.cpp maps segments back to the original audio. Use `whisper_vad_*` only to compute `speech_ms` and to exit early on no speech.

### M11. "Pre-release, so app updates ignore it" is not true, and the download page would show it - Severity: Major
* **Reviewers:** `egm-codebase-details` (M17), `egm-implementation-readiness` (M10), `egm-style` (N3)
* **Lines:** 885-887
* **Problem:** The app ships pre-releases (version 0.2.0-beta.1; `DEV/.github/workflows/release.yml:23-24`). The updater passes `beta` to Velopack's `GithubSource` (`DEV/crates/ironteams/src/updater/installed.rs:64`, `updater/mod.rs:8`), so beta-channel users read pre-releases. The download page lists every non-draft release and, with beta on, uses the newest pre-release as `latest` (`DEV/site/js/releases.js:102, :126, :150`); it would show "Latest beta: whisper-helper-v1.9.6-1". How Velopack treats a release without its `releases.<channel>.json` feed asset is unverified.
* **Fix:** filter on the `v` tag prefix in `site/js/releases.js` (add it to the file list), confirm Velopack skips releases without a feed asset, or publish helper builds elsewhere. At minimum reword to "ignored by users not on the beta channel".

### M12. Many `stt` types, constants and mechanisms are left to the implementer - Severity: Major
* **Reviewers:** `egm-implementation-readiness` (M11), `egm-codebase-details` (M22), `egm-style` (N5, N7)
* **Lines:** 944-1046, 983, 998-1007, 1025, 1046, 1345
* **Problem:** Undefined: `Segment` (`i`, `t0_ms`, `t1_ms`, `text`, `p`, `no_speech`, `low`, `hidden`), `Event` payloads, `Device`, `GpuDevice`, `MachineFacts`, `Verdict`, `Choice`, `Build`, the pin struct, the `target` type of `available(target)`, `Transcript`, `Ref`, and the return type of `get()`. The job channel (std or tokio) and spawn-error return are open. Lower priority is unchosen (`nice` versus `setpriority`; Windows `BELOW_NORMAL_PRIORITY_CLASS` with `CREATE_NO_WINDOW`). `ALLOWED_HOSTS` values are absent although security-relevant (`huggingface.co`, the HF CDN or Xet bridge hosts, `github.com`, `objects.githubusercontent.com` / `release-assets.githubusercontent.com`). The MODEL URL and repo are missing; only the VAD repo is named. No `rubato` pin. The fake helper is "a small test binary or script": a script does not run on the Windows test job, and `CARGO_BIN_EXE_*` exists only for integration tests. L998 is a fragment; "the formula in section 5" lacks "Technical Plan"; thread rounding and the floor of 1 when halving are unstated. "`site/`" (L1345) is a directory, not a file list.
* **Fix:** write the structs with field types, state the job channel and error type, name the priority mechanism per OS, list `ALLOWED_HOSTS`, the model URL and the repo. Choose one fake-helper form, a test-only `[[bin]]` located by an integration test, and name its path. Write `threads_for(logical, in_call) = min(8, max(1, logical * 2 / 3))`, halved (minimum 1) when `in_call`. Name the exact doc files for the sync marker (it exists in 12 files).

### M13. The "hidden" rule cannot be implemented with this protocol - Severity: Major
* **Reviewer:** `egm-implementation-readiness` (M12)
* **Lines:** 1016 (design L344, L226-230)
* **Problem:** "Matches a hallucination phrase and has no detected speech under it" needs per-segment VAD coverage. The helper emits only a total `speech_ms`.
* **Fix:** define the rule from available signals, for example `no_speech > NO_SPEECH_HIGH`, or add per-segment `speech_ms` to the segment line.

### M14. The architecture test the plan relies on does not check crate dependencies - Severity: Major
* **Reviewers:** `egm-implementation-readiness` (M13), `egm-codebase-details` (M21), `egm-style` (M3)
* **Lines:** 1450-1453
* **Problem:** `DEV/crates/ironteams/src/architecture_tests.rs:55-97` scans `ironteams/src` text for `crate::ui` and `crate::backend` only. It asserts nothing about `stt` or `mcp` dependencies, and no plan item adds it. The file is not in the file list. "`cargo clippy --workspace -- -D warnings`" does not match CI, which runs split per-package clippy steps (`ci.yml:99-125`).
* **Fix:** list `architecture_tests.rs` as Modify and add a test that reads `crates/stt/Cargo.toml` and `crates/mcp/Cargo.toml` and asserts the forbidden names are absent, or add `scripts/check-stt-layers.sh` run from `ci.yml` next to `check-mcp-layers.sh` (`ci.yml:68`). Write "clippy as `ci.yml` runs it".

### M15. The verification plan describes CI coverage the repository does not provide - Severity: Major
* **Reviewers:** `egm-implementation-readiness` (M14), `egm-codebase-details` (M15, M20), `egm-style` (M4, M7)
* **Lines:** 1439-1469
* **Problem:**
  * L1441-1443 says "six helper builds"; the plan lists seven (Linux CPU and Vulkan, Windows CPU and Vulkan, macOS arm64 Metal, macOS x86_64 CPU and Metal).
  * On `feat/**` and `fix/**`, `ci.yml` runs the Linux gate only; Windows and macOS tests run only on manual dispatch (`ci.yml:199-206`). Windows and macOS code paths (`GlobalMemoryStatusEx`, `sysctl`, `CREATE_NO_WINDOW`, macOS helper builds) get no check.
  * L1459 adds "A CI job runs the Linux CPU helper with the real model". No slice creates it, no workflow file is named (outside the allowlist), and it would download 874 MB per run with no cache plan.
  * `cargo test -p mcp` does not build the gateway; CI runs `cargo nextest run -p mcp --features server` (`ci.yml:188`).
  * Slices 5, 6, 8, 10, 11, 12 list no test cases. Missing: Settings commands and page, job queue and cancel, `speech_install` status machine, `voice_rows` with stored and running transcripts, deletion hooks and `remove_account_cache`, fingerprint change, `bundle_text` holding no text, store `voice_messages` and `count_voice_messages`, search merge and filters, backfill pause and give-up, dictation insert.
  * Verification covers release 1 only; releases 2 and 3 (slices 10-12) have no user-level check.
  * Release 3 "inserted at the cursor saved on stop" gives no way to get the Slint `TextEdit` cursor into the engine (reuse `composer.rs::splice`, `:69`).
* **Fix:** write "seven", and state which checks run where, for example "Windows and macOS compile and tests run via `gh workflow run CI --ref <branch>` before each release slice merges". Add the real-model job as a file item (workflow file, slice, model cache) or move it to a later slice. Use `--features server` for mcp. List each test file and its cases per slice. Add a release 2 and a release 3 check (search finds a known phrase and plays from `t0`; backfill pauses during a call; dictation inserts at the cursor), or state that those lists are written when the slices start.

### M16. Release 2 search and backfill details do not fit the find code - Severity: Major
* **Reviewers:** `egm-implementation-readiness` (M15), `egm-codebase-details` (M13, M14), `egm-style` (N18, N19)
* **Lines:** 1362-1403, 1366-1367, 1380-1383
* **Problem:**
  * `TranscriptHit` has no time or sender, so find filters (in-conversation, person, date at `DEV/crates/ironteams/src/backend/find/search.rs:30-37`) cannot be honoured and hits cannot be "ordered by message time".
  * The UI struct is `HitRow` (`DEV/crates/ironteams/ui/stores/find_store.slint:7`); `HitItem` is a component (`ui/pages/find.slint:41`), so "HitItem gains voice-t0-ms" is wrong. `Hit` (`backend/find/model.rs:218`, id format `:239-243`) needs `t0_ms` and is not listed; nor is the open-and-play path (`backend/find/goto.rs`, `navigate.rs`).
  * The FTS body column and the v1 to v2 migration (indexing existing segments) are not specified. Which tab shows voice hits, whether In/Person/Date filters apply, and which store property holds the coverage line are not stated.
  * `store::fts::fold` is `pub(crate)` (`DEV/crates/store/src/fts.rs:145`) and `stt` may not depend on `store`, so "a test compares both on shared fixtures" has no home.
  * The `kelma-media:` marker also matches video clips (`DEV/crates/teams-proto/src/cards.rs:304-315`, "Video"), inflating the coverage count M and queueing videos.
  * `backfill_state(...)` has no return type, and its storage (new table or kv rows) is not stated.
* **Fix:** add `sender`, `ts` and `t0_ms` to `TranscriptHit`; use `HitRow`; list `find/model.rs`, `goto.rs`, `navigate.rs`; define the id format and the filter behaviour. Make `fold` `pub`, put the comparison test in `ironteams` (which sees both) and list `store/src/fts.rs`. Match `<p><b>🎤 Voice message` (`cards.rs:328`) and count clips with `split_voice` (`cards.rs:335`). Give `backfill_state` a return type and storage.

### M17. The voice-row UI has no workable construction in Slint - Severity: Major
* **Reviewers:** `egm-implementation-readiness` (M16), `egm-codebase-details` (M9, M10)
* **Lines:** 1194-1237, 1201-1204, 1230
* **Problem:** A wrapping paragraph with per-segment colour, a dotted underline and click areas cannot be one plain `Text`. The repo draws rich runs with `StyledText` and `link-clicked` (`DEV/crates/ironteams/ui/organisms/message_row.slint:134-142, :507-517`, Markdown from `src/markdown.rs`) and draws spellcheck underlines as Rectangles. "Transcribe again" lives in the row menu (design L398) but `ui/molecules/message_menu.slint` and its wiring are not listed; "Needs model, open Settings" has no command. "Room to grow" (L1230) is vague. "Low parts" and "caption style" are undefined.
* **Fix:** render segments as StyledText Markdown with low-confidence parts as links `seg:<t0_ms>` handled in `link-clicked`, or one `Text` plus `TouchArea` per segment in a `VerticalLayout` with `rtl` computed in Rust. Drop "dotted underline" or state how it is drawn. List `message_menu.slint` and its Rust wiring, define the Settings-open command, name the existing text-style token, and delete "Room to grow".

### M18. Speed thresholds contradict the design goal and overlap - Severity: Major
* **Reviewers:** `egm-implementation-readiness` (M17), `egm-style` (M8)
* **Lines:** 1023, 1026-1028 (design L61-63)
* **Problem:** "15 s or less" and "15-40 s" overlap at 15. The user's measured 15.4 s per 30 s (design L61-63) falls in "slow", while the goal accepts 16 s, so the success machine is "slow". The stage 1 estimate formula and GPU detection are unspecified. Stage 1 checks only AVX2, but the build needs FMA, F16C and BMI2 (L842).
* **Fix:** write "up to 15 s / over 15 to 40 s / over 40 s" and state why 15 and not 16, or align the table with the goal. State the estimate formula. Check AVX2, FMA, F16C and BMI2 in stage 1, or build with AVX2 only.

### M19. Slices are not each testable, and one row appears twice - Severity: Major
* **Reviewers:** `egm-implementation-readiness` (M18), `egm-style` (N8)
* **Lines:** 1118-1123, 1352-1358, 1417-1420
* **Problem:** Helper pins stay empty until slice 9, but item 13 does not say `available()` returns false meanwhile, so slice 5's Download path cannot be exercised. The backfill row appears in item 24 (slice 5, "Release 2. The backfill row") and item 61 (slice 11). The `whisper-helper-v1.9.6-1` release must be published (by `workflow_dispatch` after slice 1 merges) before pins can be filled; not stated.
* **Fix:** state in item 13 that helper pins are placeholders and `available` returns false until slice 9. Delete the backfill row from item 24. State the publish prerequisite in item 54.

### M20. The streaming check uses a clip that cannot show streaming - Severity: Major
* **Reviewer:** `egm-style` (M5)
* **Lines:** 1030-1033, 1459-1461 (design L64, L327-328)
* **Problem:** The bundled clip is about 30 s, one Whisper window. Streaming applies to messages over 30 s, so the first segment and `done` arrive nearly together and "time to the first segment is less than the total" is unverified or flaky.
* **Fix:** use a clip over 30 s (or concatenate the clip twice), or assert only event order (`segment` before `done`).

### M21. Verification step 4 has no measurable pass criterion - Severity: Major
* **Reviewer:** `egm-style` (M6)
* **Lines:** 1464, 1467-1468
* **Problem:** "If they fall on correct text as often as on wrong text, switch to the per-message warning" does not say who judges or what "as often" means. Step 2 states no pass condition.
* **Fix:** "The user marks each flagged segment right or wrong. If fewer than half of flagged segments are wrong, switch to the per-message warning." Write step 2 as "at most 4 s and at most 16 s".

### M22. Two transcript schemas now exist in one document - Severity: Major
* **Reviewer:** `egm-style` (M10)
* **Lines:** 1054-1056 (design L359-380, L366, item 11 at L963)
* **Problem:** Item 20 moves `conversation_id` and `message_id` from `transcript` to `transcript_ref`; Technical Plan section 7 still defines them on `transcript`. Item 11 cites section 7 as the contract.
* **Fix:** update section 7 in this edit, or add it to the file list, so one schema remains.

### M23. Row fingerprint hashes only the segment count - Severity: Major
* **Reviewer:** `egm-codebase-details` (M11)
* **Lines:** 1221-1225
* **Problem:** "Transcribe again" can produce the same count and state with different text or `low` flags, so rows go stale (`DEV/crates/ironteams/src/ui/row_fingerprint.rs:105-118`).
* **Fix:** hash each segment's text, `low` and `t0_ms` in `voice()`.

### M24. EGM contracts changed by the plan are not all listed - Severity: Major
* **Reviewer:** `egm-codebase-details` (M23)
* **Lines:** 1328-1332
* **Problem:** Missing: `session/EGM.md` (`Paths` methods, `:10`), `store/EGM.md`, `teams-proto/EGM.md` (new `voice::object_id`), `ironteams/src/ui/EGM.md` (`:37`, voice.rs line, add `voice_transcript`), `backend/settings/EGM.md` (`:50`), `backend/find/EGM.md`, `diag/EGM.md`.
* **Fix:** add each file to item 50 with the line to change.

---

# Nits

| # | Reviewer | Lines | Problem and fix |
| --- | --- | --- | --- |
| N1 | `egm-style` | 836-837 | "with `FetchContent`, using a pinned `GIT_TAG` commit hash" repeats the commit already named. Write "Fetches whisper.cpp with `FetchContent`, `GIT_TAG` = commit `96ec4d98`". |
| N2 | `egm-style` | 848 | "about 300 lines" informs no decision. Drop it. |
| N3 | `egm-style` | 890-894 | Item 5 is headed "(Not merged)" but lists "Files to Create/Modify". Remove it or move it to a one-line note under slice 1. |
| N4 | `egm-style` | 903-904 | The `fn` signature wraps awkwardly with `->` starting a line. Put the full signature in one code span. |
| N5 | `egm-style` | 1007 | "It uses `CREATE_NO_WINDOW`" has no antecedent. Write "`engine.rs` uses...". |
| N6 | `egm-style` | 1034 | "licence-clean" is jargon. Write "recorded by the author, so no third-party licence applies". Place the asset behind the `engine` feature so the MCP build does not embed it (`egm-codebase-details`). |
| N7 | `egm-style` | 1046 | "a small test binary or script" is undecided; see M12. |
| N8 | `egm-style` | 825 | "A voice message shared by several conversations" is imprecise. Write "A voice object referenced by several messages (for example, forwarded)". |
| N9 | `egm-style` | 1441 vs 813 | "CI only, never locally" repeats the preamble. Keep one. |
| N10 | `egm-style` | 1190-1191 vs 388-392 | Item 32 omits `hidden` and `stt-label` that section 8 lists; align (see B5). |
| N11 | `egm-style` | 1239 | "Each is one line" is a forecast. Drop it. |
| N12 | `egm-style` | 1259-1260 | "with the same paging" does not say as what. Write "with the same paging as `Gateway::image`". |
| N13 | `egm-style` | 1318-1319 | `("speech.txt", …)` hides the second tuple element. Name it. |
| N14 | `egm-style` | 1334-1337 | Item 51 "The final version of this draft" is process language and the file exists. Drop it or change it to "set Status to Accepted". |
| N15 | `egm-style` | 1369-1370 | "the probe's 30 terms" is unsupported (see B7). |
| N16 | `egm-codebase-details` | 1262-1263, 1281-1282 | "copied" versus "app calls it": pick one (see B3, M8). |
| N17 | `egm-codebase-details` | 1243-1245 | State whether transcripts deletion happens before or after the early return at `ui/settings/misc.rs:187-192`. |
| N18 | `egm-codebase-details` | 1437 | Reuse `composer.rs::splice` (`:69`) for inserting at the cursor. |
| N19 | `egm-codebase-details` | 1128 | Name the nav icon: `ui/icons/mic.svg` exists. |
| N20 | `egm-codebase-details` | 1394 | Reuse `ui/icons/mic.svg` for the find voice hit. |
| N21 | `egm-codebase-details` | 1345 | "`README.md` and `site/`" should name the exact files; the "Docs synced" marker exists in 12 files. |
| N22 | `egm-codebase-details` | 1328-1332 | `crates/ironteams/src/ui/EGM.md:37` should mention `voice_transcript` (see M24). |
| N23 | `egm-codebase-details` | 1066 | Refs deleted by `message_id` alone match `store/src/lib.rs:435` but are not conversation-scoped (see M6). |
| N24 | `egm-implementation-readiness` | 968 | `lib.rs` re-exports omit `speed` and `summary` and give no feature gates (see B4). |
| N25 | `egm-implementation-readiness` | 1252 | Write `stt = { version = "0.0.0", path = "../stt", default-features = false, features = ["db"], optional = true }` (see B1). |

---

## Deduplication Notes

* `Cmd::Speech` / `SpeechCmd` placement was reported by all three reviewers and is B4.
* The `ironteams/Cargo.toml` omission was reported by `egm-implementation-readiness` and `egm-codebase-details`; it is B1.
* Findings reported by only one reviewer and kept as given: B9, M13, M20, M21, M22 (`egm-style` or `egm-implementation-readiness`), M23, M24 (`egm-codebase-details`).
* Unverified claim carried forward: whether `glslc` is packaged for ubuntu-22.04 (M9); both reviewers stated this without checking.
