# Stage 5: Initial Zoom Out Review

* **Target:** `docs/designs/speech-to-text.md` (lines 1 to 1473)
* **Date:** 2026-11-30
* **Mode:** uninterrupted, single pass
* **Code baseline:** `dev` checkout (read-only worktree). The `/data/personal_projects/teams-in-rust` tree is 478 commits behind `dev` and was not used for code facts.
* **GoldfishContext:** `docs/egm/concepts_brief.md`, `docs/egm/stt_probe_plan.md`, `docs/designs/mcp-attachments-and-transcripts.md`, `docs/egm/egm_lite_alternatives_mcp_voicemail.md`

## Reviewer Status

| Reviewer | Status |
| --- | --- |
| `egm-zoom-out` (standard `zoom-out-standard`) | completed |
| `egm-inventive-catalyst` (Mode: REVIEW) | completed |

## Failed Reviewers

None.

## Verdict

Revise, then proceed. There are no Blockers. The objective, motivation and the settled choices (out-of-process helper, separate transcripts file read-only from MCP, pinned downloads, on-click trigger) hold up. Most Major findings fall into two groups:

1. The design reinvents something that already exists in `dev`, or puts state in the wrong layer (M1, M3, M5, M6, M7, M8, M9).
2. The wait after a click, which is the user's stated main requirement, is not minimized: window cliff, queueing, model load, no failure handling (C1, C2, C3, C5).

The catalyst found false compromises, so the "No false compromise detected" line does not apply.

## Findings Summary

| Severity | Count |
| --- | --- |
| Blocker | 0 |
| Major | 15 |
| Nit | 11 |

Finding ids: `M#` and `N#` come from the zoom-out reviewer, `C#` from the inventive catalyst.

---

## Major

### M1. The Teams `transcript_info` check is never resolved
* **Reviewer:** zoom-out
* **Section:** The Problem (line 35); Alternatives A and B
* **Problem:** Line 35 says "Teams gives no transcript for chat voice messages." The code says otherwise. `docs/protocol.md:139` records that voice AMS objects carry `"transcript_info":{…}` and that "Teams fills `transcript_info` itself". `crates/teams-proto/src/ams.rs:16` says the same. `concepts_brief.md` made this check staging step 1 ("free and gives a baseline"). `stt_probe_plan.md` listed it as a non-goal ("a separate 30-minute check"). The design reports no result and lists no alternative for it.
* **Fix:** Run the 30-minute `ironteams-cli ams-meta` check on a live voice message and record the result. Add it as Alternative "Z: Teams' own `transcript_info`" with the reason for rejection. If the check is still not done, list it under Open Questions as required before slice 6. Even if its Egyptian Arabic quality is poor, it is a free baseline and fallback.

### M2. Release 1 includes GPU and all three platforms, which the goals do not require
* **Reviewer:** zoom-out
* **Section:** Decisions table (lines 180-182); §1 Builds (231-241); §3 (281-294); Alternatives H/I/J; slice 1 item 4
* **Problem:** The Goals (lines 61-63) are set against CPU numbers the probe already meets (3.0 s and 15.4 s medians). The GPU evidence is 3 messages, with "no gain on short ones". The success criterion is one user's Linux machine, and macOS cannot be tested (Open Questions, line 114). Release 1 still carries six helper builds, Vulkan loader fallback, `--list-devices`, a per-device stage-2 test, iGPU-versus-CPU selection and stage-1 GPU probing.
* **Fix:** Release 1 ships CPU builds only (Linux and Windows x86_64 AVX2, macOS arm64 where Metal is whisper.cpp's default). Vulkan, device enumeration and stage-2 device selection move to a later slice, triggered only if verification step 2 (lines 1464-1465) misses the 16 s goal on the user's machine. Restate Alternatives H and J with this cost listed so the author can re-decide. See C7 for the opposing view (tune GPU and threads further); if M2 is taken, C7 is deferred with the GPU work.

### M3. The "hidden segment" rule cannot be implemented with the specified helper protocol
* **Reviewer:** zoom-out
* **Section:** §6 Display (line 344); §1 Output (226-230); item 16 `mark(segments, speech_ms)`
* **Problem:** A segment is hidden when it "matches a hallucination phrase and has no detected speech under it." The helper emits only total `speech_ms`, not VAD speech intervals. VAD has already removed silence before Whisper runs, so "no speech under it" is undefined. The `hidden` column, `hidden_parts` column, `hidden-count`, the "N unclear parts hidden" UI and the MCP omission rule all depend on this rule.
* **Fix:** Choose one. (a) Drop hiding: keep hallucination-phrase matches as `low` marks only; "No speech found" already covers whole-silence cases. This removes about five artifacts. (b) Add one protocol line, for example `{"t":"vad","spans":[[t0,t1],…]}`, and pass the spans to `mark`. Option (a) is simpler.

### M4. Two uncertainty displays are planned on an unmeasured signal
* **Reviewer:** zoom-out
* **Section:** §6 (330-349); Open Questions (line 108); Alternatives R/S
* **Problem:** The probe validated only the per-message signal (ρ = -0.67). The design builds five per-segment rules with thresholds not yet chosen, clickable marks, and a per-message fallback. That is two display modes on a signal that is not measured.
* **Fix:** Release 1 ships the per-message warning from `mean_p` (measured), plus the deterministic rules (repetition and hallucination phrase) as segment marks. Add `p`/`no_speech` threshold marks after the 10-message check (line 1467) shows they separate correct from wrong text. The schema can keep the `p` column for later.

### M5. Playback from an offset reinvents an existing command
* **Reviewer:** zoom-out
* **Section:** item 35 (lines 1215-1219); item 34 `play-from`
* **Problem:** Item 35 says "`VoiceCmd::Play` gains `start_ms`… seeks by skipping samples." `VoiceCmd::Play` does not exist. `VoiceCmd::Seek(key, url, fraction)` already starts playback at `fraction` through `voice::Player::seek` (`crates/ironteams/src/backend/voice_messages.rs:56` and `:441-454`).
* **Fix:** Delete item 35. Map `play-from(key, t0-ms)` to `VoiceCmd::Seek(key, url, t0_ms / duration_ms)`. The row already holds `duration-ms`.

### M6. The speed-test choice is stored per account, but the install is per machine
* **Reviewer:** zoom-out
* **Section:** item 23 (line 1109); §2 (line 272)
* **Problem:** Item 23 stores `speech-choice` in the store kv. That store is the per-account `cache*.sqlite` (`store::get_kv`/`set_kv`, `crates/store/src/lib.rs:1246`), while the helper and models are "shared by all accounts". After an account switch the status is not `Ready` and the test reruns, or accounts disagree.
* **Fix:** Store the choice next to the install (`<data dir>/models/whisper/choice.json`) or in machine-wide prefs (`backend/settings/prefs.rs::Local`, which already holds device choices). Key it on helper version and model, so the rerun rule in §3 (line 295) follows without extra code.

### M7. The compatibility claim conflicts with the updater's backup and restore
* **Reviewer:** zoom-out
* **Section:** NFR Compatibility (lines 785-787); §7 "What it survives"
* **Problem:** `crates/ironteams/src/updater/backup.rs` copies every top-level `*.sqlite*` in the data dir at each version change. On a downgrade, `restore` deletes all of them first, then restores the older backup. A rollback to a pre-STT version therefore removes `transcripts*.sqlite` instead of ignoring it. The design's own forward-compat mechanism ("newer `user_version` opens read-only") duplicates what the store gets from this backup/restore pattern.
* **Fix:** State the interaction (transcripts are backed up and removed on rollback). Either accept that, or exclude `transcripts*` in `is_db_file`. Drop the bespoke read-only-when-newer path, or justify keeping both.

### M8. Deletion hooks are scattered and still miss server-side deletes
* **Reviewer:** zoom-out
* **Section:** item 38 (lines 1233-1239); §7 Deletions (383-384)
* **Problem:** Item 38 hooks six call sites. `delete_message_local` is called only for the user's own delete (`backend/mod.rs:1026`). A voice message the sender deletes arrives through the upsert with `deleted = 1` (`store/src/lib.rs:180`) and is not caught. Its transcript stays and, in release 2, is searchable.
* **Fix:** Make the store authoritative. Filter transcript search hits against the store at query time (message exists, `deleted = 0`). Run a sweep on account open (or Settings > Speech load) that drops refs whose message is gone or deleted. This replaces most of item 38; keep only the account-removal deletion (item 39).

### M9. The MCP lookup bypasses the gateway's `Backend` seam
* **Reviewer:** zoom-out
* **Section:** item 41 (lines 1259-1270); item 44
* **Problem:** `Gateway` reaches every external resource through `trait Backend` (`crates/mcp/src/gateway.rs:142`), and `testing.rs` and `gateway/tests.rs` fake it. Item 41 has the gateway open `TranscriptDb::open_ro(paths…)` directly. That breaks the pattern and makes item 44's test ("refused before any database read") hard to write.
* **Fix:** Add `async fn voice_transcript(&self, object_id: &str) -> BResult<Option<Transcript>>` to `Backend`. The real backend opens the file read-only; the fakes return fixtures.

### C1. The 30 s window cliff, and no early text for typical messages
* **Reviewer:** inventive-catalyst
* **Section:** Goals (lines 64-65); §1 `--audio-ctx` "omitted for audio of 30 s or more" (225); §5 Audio context and Streaming (316-318, 327-328); Verification E2E (1459-1461)
* **Problem:** The design accepts that early text appears only for messages over 30 s, and that a sized audio context helps only messages under 30 s. Most messages are 6 to 45 s (124 of 151 in the probe), so their text all arrives at the end, because whisper.cpp emits segments only after a 30 s window finishes. A 31 to 45 s message pays for two full 1500-context windows, the second padded with silence, so its wait is about twice that of a 29 s message. The helper already sets `no_context=true` (line 852), so splitting the audio loses almost no text context. The E2E check (line 1460) runs on the 30 s bundled clip, a single window, so "first segment before `done`" is always true and proves nothing about streaming.
* **Fix:** Segmentation in the helper. It already runs `whisper_vad_*` (line 851). Group speech parts into chunks of at most about 10-15 s, cut at silences. Run `whisper_full` per chunk with `audio_ctx` sized to the chunk by the §5 formula, shift timestamps back to the original audio, and emit segments after each chunk. A 30 s message then shows text after about a third of the total time. Change the E2E clip to more than 30 s, or assert time-to-first-segment below 50% of the total.
* **Secondary liabilities:** A reduced audio context for every message must be re-measured on the 30-message sample (the probe measured 5-18% text difference on only 2 messages). A speech run longer than the chunk limit needs a fixed-length split with overlap and de-duplication. More C++ and timestamp-mapping code to test.
* **Related (zoom-out N7):** If the author keeps the current design, add the 6-45 s fact to Alternative E so the streaming trade-off is explicit.

### C2. A click waits behind a running backfill job or an earlier click
* **Reviewer:** inventive-catalyst
* **Section:** §5 Concurrency (lines 320-321); §10 Backfill (436-444); Slice 11 item 60 (1412-1413)
* **Problem:** "Only one job at a time" means a click that arrives during a backfill job waits for it, up to about 30 s for a long message. "Runs jobs only when no click job is waiting" covers only the next job, not the one already running. Two clicks run in arrival order, so a 5 s message clicked after a 60 s one waits more than 30 s.
* **Fix:** Preempt. Jobs are already disposable processes. On a click, kill the running backfill job and return it to the head of the backfill. Order click jobs by most recent click, or shortest audio first (`VoiceData.duration_ms` is known from the row). Add a test: a click during backfill gets first text within the click budget.
* **Secondary liabilities:** Killed backfill work is lost. Repeated clicks could starve backfill, so bound how many times one message can be preempted. Shortest-first can surprise a user who expects first-come order.

### C3. A job failure is shown, not handled (no GPU fallback, no hang watchdog)
* **Reviewer:** inventive-catalyst
* **Section:** §1 Builds (lines 240-241) and One process per job (242-246); §8 Failed state (400); Slice 3 `engine.rs` (1001-1005); `concepts_brief.md` line 92 (timeouts were part of the protocol and were dropped)
* **Problem:** The GPU build is checked only during the speed test. After that, a GPU failure at job time ends as "Failed / Try again", and the retry runs the same failing build (driver update, full 4 GB VRAM, GPU unavailable). No timeout or progress watchdog exists, so a hung helper (stuck GPU driver, blocked pipes) leaves the row in "Running" until the user cancels. Jobs run one at a time, so a hang also blocks every later click and the backfill.
* **Fix:** Circuit breaker: if a GPU-build job exits non-zero, crashes, or sends no line within T seconds, rerun it once on the CPU build without asking. After K consecutive GPU failures, switch the stored choice to CPU and show "GPU stopped working, using CPU; run the speed test again". Watchdog: kill the helper when no `segment` or `progress` line arrives within a stall timeout scaled to the audio length (speed-test seconds per 30 s times 3 as the base).
* **Secondary liabilities:** A fallback roughly doubles that job's wait. Breaker state must be stored and a reset rule chosen. A too-tight timeout kills slow healthy jobs, so derive it from the measured speed, not a constant.
* **Note:** If M2 is taken (no GPU in release 1), the fallback part is deferred with the GPU work; the watchdog still applies to the CPU build.

### C4. "The first macOS user is the test", although CI can run the real model on macOS and Windows
* **Reviewer:** inventive-catalyst
* **Section:** Open Questions, macOS (line 114); Alternative J (600-601); Slice 1 workflow jobs (873-884); Verification Plan (1441-1443, 1456-1461)
* **Problem:** `whisper-helper.yml` already runs on `macos-latest`, `macos-15-intel` and `windows-latest`, but only a 2 s silence smoke test runs there. The real-model test (model, VAD, streaming segments, JSON protocol) runs on Linux CPU only. Windows has the same gap.
* **Fix:** In each `whisper-helper.yml` build job, run the real-model test on the bundled clip with `--cpu` where the runner has no usable GPU. Cache the 874 MB model with `actions/cache` keyed on its SHA-256. Run `cargo test -p stt` (small, pure crate) on a macOS and a Windows runner to cover spawn, pipe and priority code (`nice` / below-normal class, `CREATE_NO_WINDOW`).
* **Secondary liabilities:** More runner minutes and a roughly 1 GB cache. Metal and Vulkan paths stay untested on hosted runners. A second platform matrix to maintain.
* **Tension with N5:** N5 says the real-model job is too heavy for `ci.yml` on `feat/**`. Both are met by running it only in `whisper-helper.yml` (not in `ci.yml`), with the model cached.

### C5. The model load stays on the critical path
* **Reviewer:** inventive-catalyst
* **Section:** Goals (lines 62-63, "almost no margin", 3.0 s median against a 4 s goal); §1 What it does (212-214) and One process per job (243); Alternative G (559-567)
* **Problem:** Alternative G rejects a kept-loaded model because a 0.2 to 0.9 s load is "small next to 3 to 30 s". For a message up to 6 s the margin is 1 s, so the load can use up to 90% of it. The helper reads stdin to end of input and then processes, so the model load likely starts only after the app has downloaded, decoded and resampled the audio.
* **Fix:** No new protocol. (a) The helper loads the model and VAD model first, then reads stdin, so the load overlaps the app's decode and resample. (b) Start the helper on an intent signal (chat with an untranscribed voice message opened, or hover/focus on "Transcribe"); pass `--audio-ctx` then, since the row already knows the duration (`voice_rows` caches `duration_ms`). On click, write the PCM. If no click arrives in about 30-60 s, kill the helper. This keeps one process per job and removes Alternative G's "request protocol" and "1 GB while idle" cons.
* **Secondary liabilities:** About 1.2 GB RAM during the warm window, even when no click follows. Wasted loads on chats the user does not transcribe. An idle timer to own. No warm-up during a call or on a low-RAM verdict.

### C6. Dictation (release 3) puts the whole transcription after Stop
* **Reviewer:** inventive-catalyst
* **Section:** Non-Goals, live text (line 99); §11 (446-454); Slice 12 item 63 (1431-1437); `concepts_brief.md` lines 238-240
* **Problem:** The design follows the brief's "one CPU model cannot both stay accurate and show text live" and moves all work to after Stop. The wait after Stop is then about 0.5x the dictation length on CPU, about 15 s for 30 s of speech, every time. Not showing live text does not require waiting until Stop to start work.
* **Fix:** While recording, cut audio at VAD-detected pauses (the "samples since" reader the brief already requires). Transcribe each finished chunk in the background, one job at a time. Insert the text only at Stop, so the no-live-text UX and per-chunk accuracy stay the same. After Stop only the last chunk remains, typically 2 to 5 s.
* **Secondary liabilities:** CPU load while recording. Words cut at chunk boundaries when VAD misses a pause. Several jobs per dictation, joined in order. Cancel must kill in-flight chunk jobs.

---

## Nit

### N1. The transcript schema is stated twice, differently
* **Reviewer:** zoom-out
* **Section:** §7 schema (lines 365-371) vs item 20 (1054-1056)
* **Problem:** §7 puts `conversation_id`/`message_id` on `transcript`. Item 20 moves them to `transcript_ref` with ref-counting. Implementers will follow one or the other.
* **Fix:** Put the `transcript_ref` form in §7, which is the contract. Make item 20 a pointer to it.

### N2. The `object_key` facts are stale and contradict each other
* **Reviewer:** zoom-out
* **Section:** items 30, 41, 43
* **Problem:** `object_key` is already `pub(crate)` (`voice_messages.rs:141`). Item 41 says the rule is "copied" into `teams_proto::voice`; item 43 says it is moved and the app calls it. `object_key` falls back to `"media"` for a URL without `/objects/`.
* **Fix:** Use item 43's wording everywhere. Base the new `teams_proto` function on the URL parsing in `images.rs::ams_base`. Require `is_ams_url` in `Gateway::voice` before the lookup.

### N3. Stage 1 probes free RAM on three OSes to produce a warning only
* **Reviewer:** zoom-out
* **Section:** §3 (lines 279-286); item 23 (1098-1103); decision at line 824
* **Problem:** A low-RAM verdict still allows the download, and OOM ends only one job thanks to crash isolation. The workspace has no RAM or disk probing; neither `fs2` nor `statvfs` is present, so "whichever the workspace already has" resolves to nothing.
* **Fix:** Stage 1 checks AVX2, cores and free disk only; stage 2 measures the rest. Name the single crate added for free disk space.

### N4. `Engine::in_flight()` is the wrong tool for the call check
* **Reviewer:** zoom-out (catalyst confirmed `calls.in_call()` is lighter)
* **Section:** §5 (line 326); item 29
* **Problem:** `in_flight()` is the account-switch query and locks the store to count the outbox (`backend/inflight.rs:109-134`).
* **Fix:** Use `self.calls.running_call()` (or `calls.in_call()`) and `voice_recording()` directly.

### N5. The workspace CI job running the real model is heavy
* **Reviewer:** zoom-out
* **Section:** Verification (lines 1459-1461)
* **Problem:** It downloads 874 MB and runs the large model. The design itself notes CI runners already run out of memory.
* **Fix:** Run it only in `whisper-helper.yml`, not in `ci.yml` on `feat/**`. See C4.

### N6. The architecture test is the wrong place for crate-dependency rules
* **Reviewer:** zoom-out
* **Section:** lines 1451-1453
* **Problem:** `crates/ironteams/src/architecture_tests.rs` is a source-text scan inside the `ironteams` crate. It does not check crate manifests.
* **Fix:** Assert the `stt` and `mcp` dependency rules with a `cargo metadata`/`cargo tree` step in CI, or a small test in `crates/stt` that reads its own `Cargo.toml`.

### N7. Altitude and minor YAGNI items
* **Reviewer:** zoom-out
* **Section:** §5 (line 317); §1 argument list; items 55-63; item 6; item 13; Alternative Y (line 753); Open Questions (lines 111-113); slice 7
* **Problem and fix, by item:**
  * Implementation detail in the Technical Plan: the audio-context formula (§5 line 317) and the exact argument list (§1) belong in code; the formula already lives in item 15. Keep the rule in prose. File-level plans for releases 2-3 (items 55-63) will drift; keep them at component level and give them their own draft.
  * `Problem` moving out of `ffmpeg_tool.rs` (item 6) carries user-facing strings that say "ffmpeg" (`ffmpeg_tool.rs:116-135`). Split it into a generic error plus per-caller text.
  * `pins::available()` (item 13) needs a new release anyway, so it is not a kill switch. Name it for what it is, or drop it.
  * Alternative Y's "10-minute check" (line 753) is an open action item. Move it to Open Questions for release 3.
  * The MCP open question (lines 111-113) decides whether slice 7 has any value in release 1. The author controls `IRONTEAMS_MCP`, so resolve it. If MCP stays off, move slice 7 to release 2.

### C7. One global (build, device) choice and a fixed thread formula
* **Reviewer:** inventive-catalyst
* **Section:** Decisions table, GPU (line 181); §3 Stage 2 (287-297); §5 Threads (313-315); Slice 3 `speed.rs` (1019-1027)
* **Problem:** The probe found Vulkan about 2x faster on long messages and no faster on short ones, yet Stage 2 times one 30 s clip and picks one winner for all lengths. The thread formula (`2/3 x logical, max 8`) is calibrated on one hybrid CPU; 8 threads matching the P-core threads on the i5-12450HX may not hold elsewhere. During a call the design halves CPU threads but never prefers the GPU, which would spare the call's CPU.
* **Fix:** Stage 2 times a short slice (about 5 s) and the 30 s clip, tries thread counts {P-core threads, 2/3 of logical, all}, and stores a choice per duration class plus a "during a call" choice that prefers a discrete GPU.
* **Secondary liabilities:** A longer speed test. Behaviour is harder to predict and to explain in `speech.txt`. Results vary with thermal state. Not needed if M2 removes GPU from release 1.

### C8. The MCP "not transcribed yet" reply is a dead end
* **Reviewer:** inventive-catalyst
* **Section:** §9 What it returns (lines 418-419); `concepts_brief.md` open question 4 (line 323)
* **Problem:** The design treats this as binary: the AI triggers Whisper (rejected in Alternative W) or the miss is fixed text. The user never learns that an AI wanted a transcript.
* **Fix:** The MCP server already writes the access log with outcome `not_transcribed` (line 1270). The app reads those rows and shows "AI asked for N voice messages in this chat - Transcribe them". One user click queues them. The on-click rule holds and the MCP server stays read-only on the transcripts file.
* **Secondary liabilities:** The access log becomes an input, so its format becomes a contract. Ids in the log are hashed (`mcp-attachments-and-transcripts.md` line 77), so mapping them back needs a lookup or an extra field. New notification UI.

### C9. Search recall is limited to a hand-made term list
* **Reviewer:** inventive-catalyst
* **Section:** §10 The index (lines 427-431); Slice 10 item 55 (1369-1371); `concepts_brief.md` line 194 (three-letter fragments dropped without a recorded reason)
* **Problem:** Matching between Arabic-script and Latin-script spellings works only for words in `TERMS`, seeded with 30 entries. Whisper's inconsistent spelling of dialect words gets no partial-match fallback, so missed terms fail silently. The coverage line counts transcribed messages, not recall.
* **Fix:** Add a second FTS5 table with `tokenize='trigram'` over the folded body, used only when the main query returns few hits. Optionally propose new `TERMS` pairs from Latin words that appear next to Arabic-script variants across stored transcripts, for the user to confirm.
* **Secondary liabilities:** The trigram index is about 3x larger and noisier, so rank it below exact hits. Proposed pairs need a review step. Record the reason if the fragment idea is dropped on purpose.

### C10. Background transcription is treated as all or nothing
* **Reviewer:** inventive-catalyst (advisory; it respects the user's recorded decision)
* **Section:** Overview (lines 25-26); Non-Goals (94-95); Alternative O (647-656); `concepts_brief.md` line 328 (battery-aware pausing dropped)
* **Problem:** Readiness and laptop load are framed as either "always in the background" or "only on click". The brief's Ideal Final Result ("its text is already there") is given up entirely, though the load objection applies mainly on battery and during active use.
* **Fix:** An opt-in setting, off by default: "Transcribe new voice messages while plugged in and idle". Gate it on AC power, user idle time and no call (`in_flight()`), and let any click preempt it (see C2). The default behaviour and the user's decision stay as they are.
* **Secondary liabilities:** New battery and idle detection on three operating systems. Less predictable scheduling. Fan noise when plugged in. A second trigger to explain on the Settings page.

---

## Reuse Confirmed (no action)

* The existing resamplers are unfiltered linear ones (`sounds/wav.rs:124`, `voice/native_aac.rs:18`, `calling/audio/resample.rs:3`), so adding `rubato` is justified.
* `ffmpeg_tool.rs` refuses redirects (line 278) and names its `.part` file with the pid (line 386), so a generic downloader is justified.
* `Paths::db_path_for` and `Config::db_file_name` (`session/src/lib.rs:574` and `:643`) are the right model for `transcripts_path_for`.
* `mcp` already depends on `session` under `server`. `store` uses `rusqlite 0.43` with `bundled`.
* The media cache default is 500 MB (`cache_ops.rs:17`).
* Release builds take MCP only with `vars.IRONTEAMS_MCP` (`release.yml:141-146`).
* `update_check` uses `/releases/latest`, so a pre-release helper tag is ignored, as the design says.
* In `dev`, `voice_rows` already downloads and decodes every clip and caches `duration_ms`; `voice_bytes` and `object_key` exist as the design describes.
