# Speech-to-text design: revision log

Revision of [speech-to-text.md](../designs/speech-to-text.md) on 2026-11-30 after the EGM review
([consolidated_review_report.md](consolidated_review_report.md)), under the author's decisions in
[stt_review_decisions.md](stt_review_decisions.md), including the author update of 2026-11-30 at
its end. The design went from 1473 to 1886 lines. Line numbers below refer to the revised design.
"Item N" refers to the renumbered Detailed Implementation Plan (items 1–80, slices 1–10). Code
facts were checked against `dev` at `aa2ea161`.

Counts: 59 applied (8 of them with a part that is moot under a decision, noted in the row), 0
moot as a whole, 0 not applied. Two applied items contain a choice the reviewers left open; they
are listed under "Needs the author".

## Action items

| Id | What changed |
| --- | --- |
| A1 | "What the probe measured" (75–105): the sample is "30 voice messages from one user's chats"; each metric defined in one line; "q8_0 is the only model rated acceptable; no other model was rated"; greedy 13% and 7 of 9 cited from probe lines 92–96. New "Gate D8" (107–123) with the run, the pass mark, and a result placeholder. Alt M (850–860) says 9 of 9 is the beam reference and greedy keeps 7 of 9. The 2-message, 5–18% caveat sits next to the audio-context rule (§5, 462). |
| A2 | Overview (14–16): "Speech recognition runs locally; IronTeams sends no audio or transcript over the network to do it", plus the MCP exception. NFR Privacy (1001–1007): "Transcript text leaves the machine only when the user enables MCP access … The AI app that receives it may send it onward." |
| A3 | Every alternative's field renamed "Reason" with the deciding trade-off or a link: D1–D9 (stt_review_decisions.md), probe plan line 87 (O), concepts brief "Alternatives Weighed" (A, F, T, U, W), `crates/mcp/EGM.md` (T). R: fails the "see where text is unsure" requirement. X: Whisper translates only into English. Q: D6. Decisions table (263–279) has a Reason column instead of "Author". Alt I argued again (808–819), since D1 = B. |
| A4 | §3 Stage 1 is a gate (418–432): "Not supported" for missing AVX2/FMA/F16C/BMI2 (illegal-instruction wording) or disk, Download disabled; else "Supported" with the fixed sentence; no RAM probe; 1.2 GB marked as an estimate. Only stage 2 has bands: up to 16 s / over 16 to 40 s / over 40 s (439). Goals (148–150) and CUJ 6 aligned; the "Download anyway" bullet is gone; `speech-can-download` stays a boolean (item 40); item 20 `band()`. |
| A5 | Item 9 (`libc`, `windows-sys` for free space in `ironteams`), item 12 (`stt` manifest: workspace conventions, `tracing = "0.1.44"`, `thiserror = "2.0.21"`, `rubato = "5.1.0"`, `libc` for `setpriority`), item 16 (explicit sinc parameters), item 26 (`rusqlite` 0.43 `bundled`), item 32 (`stt` in `ironteams`), item 66 (exact `mcp` line plus `"dep:stt"` in `server`). No `fs2`/`statvfs` crate/`sysinfo`; no RAM probe crates. Moot part: rusqlite `functions` (D6 = A). |
| A6 | Old item 35 deleted. Clicking a marked segment calls the existing `VoiceStore.seek(key, url, t0 / duration)` (§9, 604–606; item 59). No new `VoiceCmd` variant and no new callback needed. |
| A7 | §10 (614–646) and item 67: `Backend` gains `voice_transcript` and `voice_teams_transcript`; `Live` holds the transcripts path from `paths.transcripts_path_for(&cfg)` in `connect`; signature `voice(&self, p, message_id, index) -> Result<Opened<VoiceText>, String>` with the paging of `Gateway::image`; missing/unopenable file = no transcript; `is_ams_url` required; outcomes `returned`, `returned_teams`, `no_speech`, `not_transcribed`, `missing`, `refused`, `failed`; no stored `failed`. `ATTACHMENT_LATER` reworded for files (item 67); `read.rs:184, 212` (item 68); `server/tests.rs:1513` rewritten (item 70); `testing.rs` `Fake` and `gateway/tests.rs` `Down` (item 69); `docs/mcp.md` 62, 76, 217, 294, marker 303 (items 71, 80). |
| A8 | One `SpeechCmd` enum in `backend/speech.rs` (item 33), created in slice 5 with the variants slice 5 constructs; slice 7 adds `Transcribe`/`CancelJob` to the same enum (item 57). Reason stated in the plan preamble (1062–1066): unused variants fail clippy `-D warnings`. `Cmd::Speech`, the dispatch arm at `mod.rs:1153`, the `Engine` field and `Engine::new` init in item 36; lane `"speech"` in item 37. `lib.rs` gains each module in the slice that creates it, with its feature (items 14, 27, 73). `backend/mod.rs` listed in slices 2 and 5. |
| A9 | Items 49–53: `SegmentData` and the full `VoiceData`/`VoiceItem` lists (§9, 582–596) including `stt-progress: int` and `stt-error: string`; `ui.rs:443–450` and `:1169`, `ui_tests/fix_ui.rs:74`, `ui_tests/shortcuts.rs:434`. No `stt-label` (labels are constant strings in the component). Moot part: `hidden` (D4 = A). |
| A10 | §2 Helper install (399–410) and item 4 step 8: one `tar.xz` per build with `ironteams-whisper[.exe]` at its root; extract with `extract_entry` and `XzReader`, temp file, `0o755`, `--version` must print `ironteams-whisper 1.9.6-1` (= `HELPER_VERSION`), rename into `tools/ironteams-whisper-1.9.6-1/<build>/`. Windows Vulkan ships no DLL; `vulkan-1.dll` comes from the driver and is delay-loaded. |
| A11 | Hallucination list is a file the author supplies before slice 3 (§6 490–501; items 18, 19). Repetition and characters-per-second constants marked provisional; duration defined as `max(0.5, (t1_ms − t0_ms) / 1000)`. `P_LOW`/`NO_SPEECH_HIGH` removed (D5 = A); `MEAN_P_WARN` is 0.0 until set from the D8 run (Open Question 3, item 63). Moot part: `TERMS` (D6 = A). |
| A12 | Item 42: `backend/settings/index.rs` `PAGES` to 15 with `("speech","Speech to text")`, `INDEX` rows, a test like `tests.rs:503–522`, `ui_tests/settings_shots.rs:23`; item 43: `backend/settings/EGM.md:50`; item 39: icon `ui/icons/mic.svg`. |
| A13 | Done per D7: line 35's claim rewritten in The Problem (56–68) with the live check; Alternative Z added (691–702). |
| A14 | D1 = B fixes: GPU load time from the `ready` line and the speed test (§1 366–372, §3 433–436); per-length-band choice (§3 433–437, item 20); CPU retry and GPU-off after 3 failures (§3 441–444, item 57); Windows delay-load plus `SEM_FAILCRITICALERRORS`, no error box (§1 359–364, item 2); `--list-devices` format (§1 333–335); Vulkan SDK by `humbletim/setup-vulkan-sdk` at a pinned commit, `glslc` on ubuntu-22.04 noted as unverified and avoided (item 4); one build count, 7, everywhere. Stage-1 GPU detection dropped: stage 2 finds GPUs with `--list-devices`. GPU line in The Problem: "encoded about twice as fast … end-to-end time not measured" (98–100). |
| A15 | D2 = C: signing and notarization (item 4 step 7) with the `release-add.yml` secrets and an ad-hoc fallback; quarantine removal (§2 402–404, item 34); per-platform off switch = an empty pin list (§2 381–382, NFR rollout); real-model CI run with `--cpu` on both macOS runners (item 4 step 5); `cargo test --workspace` on macOS and Windows via `gh workflow run CI` (Verification); `GGML_METAL_EMBED_LIBRARY=ON` and deployment target 11.0 (item 1). SmartScreen stated (Risks). Old macOS Open Question removed. Apple Developer account written as a risk with the unsigned behaviour (Risks). |
| A16 | D3 = A: chunking in the helper (§1 312–323; item 2); goal reworded (135–137); streaming test uses a 60 s fixture and asserts the first segment before half the total (item 4 step 5; Verification step 2). S6 #7's sentence not added. |
| A17 | Chunks are contiguous ranges of the original audio and times are shifted by the chunk start (§1 step 5); slice-1 check with a 5 s silence prefix (item 4 step 6). The integrated `params.vad` route of the review's fix is replaced by this, because chunking (D3) runs `whisper_full` per chunk. |
| A18 | D4 = A: nothing hidden (§6 502); phrase matches are marks; `hidden` column, `hidden_parts`, `hidden-count`, "N unclear parts hidden", MCP omission rule and its test removed. |
| A19 | D5 = A: per-message warning from `mean_p` plus fixed-rule marks (§6 487–501, Goals 141–144); Alt S reworded (901–907); the measurable rule for later per-segment marks (§6 503–506). No thresholds or fallback trigger in release 1. |
| A20 | `min(1500, …)` in item 2, with `--self-test` cases at 27.5 s and 29.9 s run in CI (item 4 step 2); prose rule "capped at 1500, Whisper's limit" in §1 and §5. |
| A21 | §8 Deleted messages (569–573): positive evidence only (`deleted = 1`), filtered at row build (item 47, 48) and in MCP (already skips deleted); no sweep (Clear cache reason given), no upsert/edit hooks, old item 38 deleted. Account removal: item 61 (guest-tenant files, before the early return at `misc.rs:187–192`, locked-file case on Windows). `DeleteTranscripts` closes then deletes (items 33, 57). Missing file: nothing created (§8 538–539; item 28 `open_ro`). |
| A22 | One `transcript` table keyed by object id, no conversation/message ids, no `transcript_ref` or ref API (§8 543–558, item 28). Forwarded wording (556–557). |
| A23 | §8 Updater backup (574–578) and item 62: option (b), `transcripts*` excluded from `is_db_file`; one-line rule for a newer `user_version` (treat as absent, never write). Choice flagged below. |
| A24 | Choice in `<data dir>/models/whisper/choice.json` keyed on helper version and model SHA-256 (§3 436–438, item 20); `bundle_text(data_dir, transcripts: Option<&Path>)` with callers computing the path (items 73, 74); per-job list dropped; one `wall_ms` column (schema) and its median in `speech.txt` (§12). |
| A25 | §5 Queue and Deadline (465–473): FIFO in memory, duplicate clicks ignored, cancel of waiting/running stores nothing, kill on drop, not in `InFlight`, one deadline (audio × speed × 3 + 30 s); stderr null (§1 344–346); `queued` state (§9). Account-switch sentence deleted. Moot part: backfill preemption and dictation order (D6 = A). |
| A26 | `Transcribe { key, url }` (item 57); "Transcribe again", `Retranscribe` and the row-menu item removed; "Try again" sends `Transcribe` (§5 479–481); "Model changes" reduced (567–568); no button on `local-` rows (§5 482–484, `can_transcribe`). |
| A27 | §5 Streaming (477–478) and items 57, 58: running state in `speech.rs`, merged by `voice_rows`, redraw with `self.mark(|d| d.messages = true)`; no in-place model update. |
| A28 | `self.calls.in_call()` under `calls` (§5 474–476, item 57); runs at half threads; CUJ 7; Verification step 6 (call audio during a 30 s job). |
| A29 | `stt` job runner renamed `Runner` (`stt::runner`, items 17, §11); `backend::Engine` named as such; Terms block defines "the author", accounts, labels and guest tenants (39–48); "the author" used where meant. |
| A30 | §2 Downloader rules (384–398) and items 6–8: async signature with `DownloadEnv` (test client with `https_only(false)` and `.resolve`), `TcpListener` responder as in `spike.rs`, `.part` re-hashed on resume, 200-to-Range, resume from the pinned URL, redirects to any HTTPS host (no `allowed_hosts`/`ALLOWED_HOSTS`), no `Problem::text()` in the downloader (`DownloadError`, `Cancelled`), `every_message_is_plain_language` kept, `install_crypto_provider()` and `suppressed()` kept, ffmpeg's own `RUNNING`, ffmpeg's `.part` name and keep/delete rule and what changes for it. |
| A31 | §10 Warning text (639–642) and item 72: one sentence in `ai_access.slint:120`, `ui_tests/ai_access.rs:397`, `docs/mcp.md:62` (item 71); no notice UI. |
| A32 | `teams_proto::voice::object_id(url) -> String` moved with identical rules and its test, based on `images.rs::ams_base` (items 44, 45, 47); `object_key` calls it; "moved" everywhere; "object id" in prose. |
| A33 | Items 1 and 4: smoke-test model = the real q8 and VAD models in `actions/cache` keyed on SHA-256 (cross-OS); `BUILD_SHARED_LIBS=OFF`, `WHISPER_BUILD_EXAMPLES=OFF`, `/MT`, static libstdc++, no OpenMP, ubuntu-22.04; `pull_request` and `dev` push triggers with the paths filter; GPU builds tested with `--cpu`. |
| A34 | Item 5: `site/js/releases.js` keeps only `v` tags; item 4 records a Velopack check (beta-channel IronTeams must not offer the helper release) before slice 10; publish uses `--prerelease --latest=false`; Risks line. |
| A35 | Items 15–20, 28, 57: every struct and enum with field types; `std::sync::mpsc` channel and `RunError`; priority call per OS; fake helper = `[[bin]]` `stt-fake-helper` found via `CARGO_BIN_EXE_*` (item 23); `threads_for` formula with the minimum of 1; clip behind `engine` (item 14); hedges removed. |
| A36 | Item 24: `scripts/check-stt-layers.sh` run from `ci.yml` after `check-mcp-layers.sh`; Verification says "clippy as `ci.yml` runs it". |
| A37 | Verification Plan (1848–1886): build count 7; where each check runs (Linux gate; Windows/macOS via `gh workflow run CI` before slices 2, 3, 5, 7, 8; helper workflow); real-model test only in `whisper-helper.yml`, cached model, `--cpu`, Windows and macOS included; `cargo nextest run -p mcp --features server`; tests per slice; fixed labels asserted; releases 2 and 3 checks written with their designs. |
| A38 | Empty `HELPERS` = not available, no `available()` (§2 381–382, item 15); slices 3–9 ship with empty pins (slice 10 preamble); `workflow_dispatch` prerequisite stated; model repository and full URLs (item 15); backfill row gone. |
| A39 | §9 (588–606), items 51, 54, 59: `StyledText` Markdown with marked parts as links handled in `link-clicked`; `rtl` from `render::base_direction`; dotted underline dropped; Settings opens with `SettingsStore.show("speech")`; `Theme.font-body`/`font-small` named; "Room to grow" deleted (old item 37 gone). |
| A40 | §9 (610–612), item 53: hash every segment's text, `low` and `t0_ms` of both texts, plus warning, progress and error. |
| A41 | EGM.md and docs files listed per slice: `session/EGM.md:10` (item 31), `teams-proto/EGM.md` (46), `ui/EGM.md:37` with the voice wiring (65), `backend/settings/EGM.md:50` (43), `diag/EGM.md` (75), `crates/EGM.md` (25), `stt/EGM.md` (13, 31), `tools/whisper-helper/EGM.md` (3), `mcp/EGM.md` (71), backend and settings UI contracts (11, 43, 56, 65). Marker files named (item 80). `store/EGM.md` not changed: no `store` code changes in the revision. Moot part: `backend/find/EGM.md` (D6 = A). |
| A42 | Goals (127–134): medians at most 4 s and 16 s, p95 reported not gated, how measured, what happens on a miss, 2-minute note; The Problem speed line in units per 30 s of audio and medians per band (93–95); line 30–31 claim replaced by "about 23 s (151 messages), none over 80 s" (52–54); Alt L states the conditions of the 1.5× (841–848); Verification step 2 "at most 4 s and at most 16 s". |
| A43 | Cloud "poorly" claim deleted (privacy reason kept); Alt A/B "not tested"; Alt F claims softened to "not measured here"; Alt K names the model files; Alt E "buffers its output when piped (observed; time to first text was not timed)"; load time measured by the helper instead of the unsourced 0.2–0.9 s; 1.2 GB and disk sizes marked estimates (NFR); thread rule worded as measured on the author's CPU (§5 459–461); Alt N "Not tested". |
| A44 | NFR rollout (1024–1030): "unchanged except that voice-message rows show a Transcribe button and, where Teams has one, Teams' transcript"; "can be disabled in the next release"; file created on first write and a missing file means none (§8 537–539); old helper folders deleted after a new version passes (§2 409–410). |
| A45 | D6 = A: §10, §11, CUJ 5/6 (old), goals and items 55–63 removed; §13 Later releases (674–685) keeps one scope line per release, the hooks (object id key, `user_version`; helper protocol, `Runner`, `to_16k`), "voice messages on this computer", and a pointer to the report. |
| A46 | New "Risks" (970–998) before NFRs: one line per risk pointing to the mitigation, no Likelihood/Owner; Untrusted content note in §10 (643–646). GPU and macOS risks kept (D1 = B, D2 = C); hiding risk dropped (D4 = A). |
| A47 | CUJ 6 "Unsupported or failed setup" (242–253) and CUJ 7 "Transcribe during a call" (255–259); battery pausing under Non-Goals (162). |
| A48 | Alt Y "Rejected for release 1", check moved to the release 3 design (960–968); inline reasons: `rubato` (§4 452–454), new downloader (§2 384–386), VAD (The Problem, silence result), nothing hidden (§6 502). Moot part: hide-versus-strike entry (D4 = A). |
| A49 | (a) applied: the helper loads the model and VAD model, prints `ready` with `load_ms`, then reads stdin (§1 309–311; item 2). (b) not in release 1: listed under Future Improvements (1054–1056) with its cost; flagged below. |
| A50 | Terms block of 8 lines (39–48) covering MCP, attachments switch, permit, AMS object id, `key`, data dir, EGM.md, VAD, `IRONTEAMS_MCP`, accounts; "Whisper parameters" used for the probe and job settings. Arabic examples removed instead of glossed (probe privacy rule: no quoted speech). |
| A51 | §8 What it survives (560–566): what "Clear cache" and "Clear media cache" delete, and that transcripts survive both. |
| A52 | One size: 874,188,075 bytes, "about 874 MB"; British spelling throughout (labelled, colour, behaviour). |
| A53 | "Additional Resources" and "Future Improvements" are H2; horizontal rules removed; one bullet style (`-`); "Components" renamed "Components and behaviour"; release tagging stated once (all goals and components are release 1); whisper.cpp commit linked (1041–1042). |
| A54 | "pauses during calls and resumes after the call" in the release 2 scope line (§13); "stops during calls" gone. Moot part: the backfill body text (D6 = A). |
| A55 | Process narration replaced by reasons ("Decisions" table, alternatives); informal phrases replaced by "no CPU or battery use unless the user starts a job"; stage-1 clause kept once; "before transcription finishes" (CUJ 2); the audio-context formula only in item 2 and the code, prose rule in §1 and §5; reason for "nothing is built locally" (plan preamble). The helper's argument list stays in §1: it is the interface between the app and the helper. |
| A56 | Alt M separates the fixed term list from a prompt built from other chats (850–860); Alt T states the rule and cites `crates/mcp/EGM.md` (911–919); Alternative AA, Egyptian-Arabic fine-tunes (785–793). |
| A57 | Old item 5 removed from the file list; one-line note under slice 1 (after item 5). D3 = A, so `whisper-cli.yml` is not kept. |
| A58 | Future Improvements (1044–1056): "AI asked for N voice messages … Transcribe them" (with the hashed-id mapping need) and the opt-in "plugged in and idle" setting. |
| A59 | Item 1 `GIT_TAG` = commit `96ec4d98`; "about 300 lines" dropped; signature in one code span (item 6); "`runner.rs` sets …" (item 17); "recorded by the author, so no third-party licence applies" (item 21); duplicate "CI only, never locally" dropped; "the same paging as `Gateway::image`" (§10, item 67); second tuple element named (item 74); item 77 "Set Status to Accepted". "Each is one line" went with old item 38. |

## Other changes

- **D7b (Teams preview)**: new §7 (507–527), CUJ 3, row fields for both texts (§9), MCP order
  (§10), slice 6 (items 44–56) with `Client::voice_teams_transcript` reusing
  `teams_proto::recaps::parse_vtt` (the WebVTT parser already in `dev`).
- **Author update of 2026-11-30**: Open Question 1 (how Teams and Whisper text combine, three
  outcomes); gate D8 extended with the three-way rating and the beam wait (107–123); row state and
  storage keep both texts (§7 display rule, §8 note, §9 row data), so no outcome needs a schema
  change. The helper gained `--beam-size` for that run.
- **Slice order**: 10 release-1 slices. Teams preview and the row fields are slice 6, Whisper
  transcription is slice 7 (the "slice 6" of D8 in the decisions file is this slice 7), MCP
  slice 8, diagnostics and docs slice 9, pins slice 10. Each slice adds only what it uses, so
  each compiles with clippy `-D warnings` (plan preamble).
- **Probe privacy**: the document holds no transcript text and no quoted speech. The two Arabic
  examples and the Arabic hallucination phrases were removed; the phrases go into a file the
  author supplies.

## Needs the author

1. **`hallucinations.txt`** (item 19): the phrase list, before slice 3. The design describes its
   kinds but quotes none.
2. **`MEAN_P_WARN`** (Open Question 3, item 63): a value from the D8 run's numbers, before slice 7.
3. **Gate D8 result**, including the three-way Teams / greedy / beam rating that settles Open
   Question 1 and, through it, the MCP order.
4. **Updater backup choice (A23)**: the revision chose (b), excluding transcripts from the
   updater's backup and restore, so a downgrade keeps them. Confirm, or choose (a), accepting
   that a downgrade deletes them.
5. **Warm start (A49 b)**: left out of release 1 and listed under Future Improvements. Confirm.
6. **Teams `transcript_info` timing** (Open Question 2): whether Teams adds the transcript after
   the message arrives; the design rechecks a "none" answer once, an hour later.
7. **Apple Developer account and Windows certificate**: whether the secrets of `release-add.yml`
   will exist when slice 1 publishes; without them the helpers ship ad-hoc signed (macOS) and
   unsigned (Windows), as written under Risks.
8. **`speed-test.m4a`** (item 21): the author records the 30 s clip.
9. **Unverified facts carried into the design**: the whisper.cpp v1.9.6 VAD function names used in
   item 2, Velopack skipping a release without a feed asset (checked in item 4 before slice 10),
   and `glslc` on ubuntu-22.04 (avoided by using the LunarG SDK).
