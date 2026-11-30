# Consolidated Review: speech-to-text.md

Final report of the EGM design review of
[docs/designs/speech-to-text.md](../designs/speech-to-text.md) (on-device Whisper speech-to-text
for IronTeams voice messages). FeatureRange is lines 1..810. The Detailed Implementation Plan is
lines 811..1473. Line numbers below refer to the design as reviewed; it was not edited between
stages.

Inputs:

| Stage | Report | Ids |
| --- | --- | --- |
| 5 | [zoom_out_report.md](zoom_out_report.md) (zoom-out and inventive catalyst) | M1–M9, C1–C10, N1–N7 |
| 6 | [comprehension_report.md](comprehension_report.md) | #1–#25, nits n1–n21 |
| 7 | [critic_report.md](critic_report.md) (design, structural, style) | B1–B3, M1–M19, N1–N18 |
| 8 | [intermediate_zoom_out_report.md](intermediate_zoom_out_report.md) | F1–F20 |
| 9 | [implementation_readiness_report.md](implementation_readiness_report.md) | B1–B9, M1–M24, N1–N25 |

## 1. Bottom line

**Not ready to implement.** Stage 9 found 9 Blockers in the Detailed Implementation Plan: slices
that cannot compile in order, symbols that do not exist in `dev`, manifests and files missing from
the slice lists, and constants that depend on private probe data. Before any slice starts, the
author must take decisions D1–D9 below. They decide whether about a third of all findings apply.
Then run the Teams `transcript_info` check (D7) and one accuracy run of the shipped settings (D8),
and revise the document for the 12 Blockers (A1–A12). The default ordering follows Stage 8: apply
the scope cuts first, then fix only what survives them.

## 2. Author decisions needed first

Stage 8's resolution is shown as the default for each decision. It is a recommendation, not a
settled choice.

| Id | Question | Stage 8 default | Main items affected |
| --- | --- | --- | --- |
| D1 | GPU (Vulkan) builds in release 1? | CPU only | A3, A10, A14, A33, A37, A46 |
| D2 | macOS helper builds in release 1? | No macOS pins until the macOS add-on has a user | A15, A33, A37 |
| D3 | Custom C++ helper or pinned `whisper-cli`; VAD chunking (S5 C1)? | Decide C1 first; no default | A10, A16, A17, A33, A49, A57 |
| D4 | Hide hallucinated segments, or mark only? | Mark only | A9, A18, A46, A48 |
| D5 | Per-segment confidence marks or a per-message warning in release 1? | Per-message warning plus deterministic marks | A11, A19 |
| D6 | Do releases 2 and 3 stay in this document? | Move to their own drafts | A5, A11, A37, A45 |
| D7 | Is Teams' own `transcript_info` usable? | Run the check (no reviewer opposed it) | A13 |
| D8 | One accuracy run of the shipped greedy settings before slice 6? | One run, no new probe phase | A1, A16, A20 |
| D9 | MCP read access (slice 7) in release 1? | Not addressed by Stage 8 | A2, A7, A31, A32, A58 |

### D1. GPU (Vulkan) builds in release 1

- **Question:** Does release 1 ship Vulkan helper builds, device listing and per-device selection?
- **Options:**
  - **A. CPU only.** Vulkan, `--list-devices` and stage-2 device selection move to a later slice.
    That slice starts only if verification step 2 misses the 16 s goal on the author's machine.
  - **B. Keep Vulkan, with the fixes it needs:** measure GPU start-up and model upload per job;
    choose the build per message length; rerun on CPU after a GPU failure; suppress the Windows
    "System Error" box for a missing `vulkan-1.dll`; define the `--list-devices` format; settle
    the Vulkan toolchain on the CI image.
  - **C. Alternative I** (`GGML_BACKEND_DL`, one build that loads CPU and GPU parts at run time),
    argued again against the runtime-library problems.
- **Who argued what:** For A: S5 M2, S7 M6 (second option), S8 F6. For B or more GPU tuning: S5
  C7 (per-length and per-call choice), S5 C3 (CPU fallback), S7 M6 (first option), S7 M7. For C:
  S7 B3 (the rejection of Alt I gives no counter-argument).
- **Evidence:** The CPU probe already meets the goals (3.0 s and 15.4 s medians). The GPU figure
  is an encoder-only result from 3 messages, with no gain on short messages.
- **If A:** S6 #3, S7 M6, S7 M7 (except one line on static libstdc++ and `/MT`), S7 N1, S5 C7,
  the fallback half of S5 C3, the Vulkan parts of S9 M9, the Vulkan DLL part of S9 B6,
  `Device`/`GpuDevice` in S9 M12 and the GPU-detection sentence in S9 B1 become moot.
- **Open fact (S9 M9):** Whether `glslc` is packaged for ubuntu-22.04 is unverified. The only
  evidence is that the probe's Vulkan `whisper-cli` build ran on ubuntu-24.04
  (`apt-get install libvulkan-dev glslc spirv-headers`). The app's Linux release builds on
  ubuntu-22.04. This matters only under B or C.

### D2. macOS helper builds in release 1

- **Question:** Does release 1 publish macOS helper pins?
- **Options:**
  - **A. No macOS pins** until the app's macOS build, an opt-in add-on today
    (`RELEASE_ADD_PLATFORMS`, `release.yml:243-251`), has a user.
  - **B. macOS arm64 only**, CPU plus Metal (whisper.cpp's default there), with one line on
    signing.
  - **C. Both macOS builds**, with signing, notarization, quarantine handling, a per-platform
    switch and a real-model CI run.
- **Who argued what:** A: S8 F6. B: S5 M2 (keeps macOS arm64 in its CPU-only release); S8 F6 says
  that if arm64 stays, S7 M8's signing line is the only addition worth keeping. C: S7 M8, S5 C4.
- **If A:** S7 M8, the macOS part of S5 C4, and the Metal flags and deployment target in S9 M9
  become moot. Build counts in A14, A33 and A37 drop.

### D3. Custom C++ helper or pinned `whisper-cli` (tied to VAD chunking, S5 C1)

- **Question:** What does the custom helper buy, and is it worth its C++ code, workflow and
  packaging?
- **Options:**
  - **A. Accept C1.** The helper groups speech into chunks of at most 10–15 s, cut at silences,
    runs `whisper_full` per chunk with a sized audio context, shifts timestamps back and emits
    each chunk's segments. Early text then helps every message, not only those over 30 s. Cost:
    more C++, an overlap split for long speech runs, and the accuracy run in D8 must cover
    chunking. S6 #7's sentence ("streaming helps only messages over 30 s") must then not be added.
  - **B. Reject C1, keep the helper.** State that it exists for early text on messages over 30 s
    (16 of 151 in the probe data). Add S6 #7's sentence and the 6–45 s fact to Alternative E.
  - **C. Reject C1, use a pinned `whisper-cli`.** The probe's `whisper-cli.yml` already builds
    it. It covers VAD, `-pp` progress, JSON output with token probabilities and kill-to-cancel.
    Either drop goal lines 64-65 for release 1 or apply a one-line `setvbuf` patch (S7 N11).
    First check that `whisper-cli` reads audio from stdin; if not, a temporary WAV file is the
    cost.
- **Who argued what:** A: S5 C1. B or C: S6 #7, S7 N11, S9 M20 (streaming only matters over
  30 s). S8 F8: decide C1 first; if it is rejected, and D1 = A and D5 = A, the helper is left
  with one job, so reopen Alternative E.
- **Affects:** A10 (packaging), A16, A17 (VAD timestamps), A33 (build spec), A49 (model load
  before stdin is only possible in the custom helper), A57 (`whisper-cli.yml`).

### D4. Hide hallucinated segments, or mark only

- **Question:** Does release 1 hide segments, or only mark them?
- **Options:**
  - **A. Mark only.** Hallucination-phrase matches become low-confidence marks. Nothing is hidden.
    The `hidden` column, `hidden_parts`, `hidden-count`, "N unclear parts hidden", and the MCP
    omission rule and its test go away.
  - **B. Hide, with VAD spans** added to the helper protocol
    (`{"t":"vad","spans":[[t0,t1],…]}`).
  - **C. Hide, with the predicate `no_speech > NO_SPEECH_HIGH`.** That threshold was never
    measured.
- **Who argued what:** A: S5 M3(a), S8 F3. B: S5 M3(b), S7 M3. C: S6 #6, S7 M3, S9 M13.
- **In every option:** a slice-1 check that segment timestamps after VAD map to the original
  audio (A17).
- **If A:** the hide parts of S6 #6, S6 #14, S9 B5, S9 N10, S6 n11, the "hiding real speech" risk
  in S7 M12 and the hide-versus-strike alternative in S7 M14 become moot.

### D5. Per-segment confidence marks or a per-message warning in release 1

- **Question:** Which uncertainty display ships in release 1?
- **Options:**
  - **A. Per-message warning** from `mean_p`, the only signal the probe measured, plus
    deterministic segment marks (repetition, hallucination phrase, characters per second). Marks
    from `p`/`no_speech` thresholds come later, added by one measurable rule (the S7 M19 / S9 M21
    form). The user's requirement to see where text is unsure is still met by the deterministic
    marks.
  - **B. Per-segment `p`/`no_speech` marks** in release 1, with placeholder thresholds and a
    measurable fallback rule.
- **Who argued what:** A: S5 M4, S8 F4. B is implied by S6 #5, S6 #21, S7 M19, S9 B7 and S9 M21,
  which ask for the thresholds and the fallback test to be made concrete.
- **If A:** threshold values (S6 #5, the `P_LOW`/`NO_SPEECH_HIGH` part of S9 B7) and the
  release-1 fallback trigger (S6 #21, step 4 of S9 M21) become moot.

### D6. Do releases 2 and 3 stay in this document

- **Question:** Does this document keep file-level plans for search, backfill and dictation
  (§10, §11, items 55–63)?
- **Options:**
  - **A. Move them out.** Keep one scope line per later release, the release-1 hooks they rely on
    (object id key, schema `user_version`) and the coverage wording "voice messages on this
    computer". Record the related findings as inputs to the release 2 and 3 drafts.
  - **B. Keep and complete them:** backfill restart rules, the FTS mechanism and v1→v2 reindex,
    the term list, a dictation latency goal and queue position, server paging and retry for
    backfill, find-code integration, release 2 and 3 checks.
- **Who argued what:** A: S5 N7, S8 F5. B is implied by S6 #13, #14, #15, #23; S7 M4 (queue
  order), M11, N7, N12, N18; S9 M15 (release 2/3 checks), M16, B7 (`TERMS`), B1 (rusqlite
  `functions`); S5 C2 (backfill preemption), C6, C9.
- **If A:** every finding in that list is moot here and becomes an input to the later drafts.

### D7. Teams `transcript_info`

- **Question:** Does Teams fill `transcript_info` for chat voice messages, and is the text usable
  for Egyptian Arabic?
- **Options:** A. Run the 30-minute `ironteams-cli ams-meta` check on a live voice message now
  and record the result as "Alternative Z". B. List it under Open Questions as required before
  slice 6.
- **Who argued what:** S5 M1 and S7 M10 both ask for the check. No reviewer argued against it. The
  concept brief made it staging step 1; the probe plan listed it as a non-goal.
- **Fan-out:** If Teams fills it with usable text, line 35 ("Teams gives no transcript") is wrong
  and the on-device pipeline may become a fallback. Even poor text is a free baseline for D8.

### D8. One accuracy run of the shipped settings before slice 6

- **Question:** The 92% rating was given to beam search, a full 30 s audio context and no VAD.
  The design ships greedy decoding, a sized audio context and Silero VAD. Is a new run needed?
- **Options:**
  - **A. One run** of the shipped pipeline on the existing 30 clips with the probe scripts, before
    slice 6. Cite the probe's greedy numbers (probe lines 92–96) instead of adding a new
    alternative.
  - **B. A full re-rating**, plus a "beam versus greedy" alternative with a new speed measurement.
  - **C. Ship on current evidence.** No reviewer proposed this.
- **Who argued what:** A: S8 F20. B: S7 B1 (rated Blocker).
- **Interactions:** If D3 = A (chunking), the run must use chunking, since it changes the audio
  context per chunk (S5 C1 secondary liability). The `min(1500, …)` fix (A20) must be in place
  before the run.

### D9. MCP read access (slice 7) in release 1

- **Question:** Does slice 7 ship in release 1?
- **Options:** A. Keep slice 7 in release 1, as written. B. Move slice 7 to release 2 if MCP
  stays off in release builds. Release builds include MCP only with `vars.IRONTEAMS_MCP`
  (`release.yml:141-146`).
- **Who argued what:** S5 N7 asks the author to resolve the Open Question at lines 111-113. No
  other stage addressed it.
- **Fan-out:** A7 (S9 B3, a Blocker), A31, A32 (moving `object_key` is needed only for MCP), the
  MCP half of A2, and A58 (S5 C8).

## 3. Prioritized action items

Counts: 12 Blocker, 37 Major, 10 Nit. Each item lists its source findings. "Depends on" names the
decision that changes or removes the item.

### 🔴 Blocker

**A1. The shipped settings were never rated for quality.**
- Problem: The 92% rating, the 41%/42% figures and ρ = −0.67 come from a beam-search, full-context,
  no-VAD run measured against q8 output, not against an independent transcript, yet the design
  ships greedy decoding, a sized context and VAD.
- Fix: Run the shipped pipeline once per D8 and record the result in The Problem. Define each probe
  metric in one line (what was rated, against which reference, which correlation). Rewrite line 42
  as "measured on 30 voice messages from one user", line 104 as "q8_0 is the only model rated
  acceptable; no other model was rated", and use "7 of 9" (the greedy value) at lines 629-630.
  State the 2-message sample and the 5–18% change next to the audio-context rule.
- Lines: 42-48, 61-63, 104, 176-179, 316-318, 629-630.
- Depends on: D8, D3.
- Sources: S7-B1, S6-#20, S8-F20.

**A2. The privacy claim contradicts the MCP feature.**
- Problem: Lines 12 and 761 say nothing leaves the machine, while section 9 sends transcripts to
  an AI app that may forward them to a cloud model.
- Fix: Overview: "Speech recognition runs locally; IronTeams sends no audio or transcript over the
  network." NFR: "Transcript text leaves the machine only when the user enables MCP access for a
  conversation. The AI app that receives it may send it onward."
- Lines: 11-12, 78-79, 421-423, 760-763.
- Depends on: D9 (the NFR sentence is needed only if MCP ships).
- Sources: S7-B2.

**A3. Fourteen alternatives are rejected "by author" with no link and often no reason.**
- Problem: Q, R and X give no reason, others give a short one, and the label "Reason for
  Rejection: Rejected by author:" repeats itself.
- Fix: Replace each "by author" with the deciding trade-off. Where a user decision is the reason,
  link it (`stt_probe_plan.md` line 87 for O; the `concepts_brief.md` decision list for C, F, T,
  U, W). R: it fails the requirement that the user sees where text is unsure. X: Whisper translates
  only into English. Rename the field "Reason". Replace "Author" in the Decisions table's Source
  column with a link or a reason. Argue Alternative I again only if D1 ≠ A.
- Lines: 94, 176-184, 497, 509, 523, 533, 578, 590, 600, 655, 664, 672, 682, 690, 744.
- Depends on: D1 (Alt I part).
- Sources: S7-B3.

**A4. The download gate and verdict are stated three different ways.**
- Problem: Lines 284 and 770-771 refuse machines under 3 GB free RAM, lines 821-824 warn and allow
  ("Download anyway"), item 17 uses a third vocabulary with overlapping bands at 15 s, and the
  author's own machine (15.4 s) lands in "slow".
- Fix (Stage 8 F7): Stage 1 is a gate, not an estimate. "Not supported" when the CPU lacks an
  instruction set the CPU build uses (AVX2, FMA, F16C, BMI2; or build with AVX2 only) or disk is
  short; download blocked. Otherwise "Supported" with one fixed sentence: "On a 12-thread laptop
  CPU this takes about 15 s per 30-second message; your speed is measured after the download."
  No RAM probe, no scaling formula, no physical-core detection, no peak-memory measurement; mark
  1.2 GB as an estimate. Only stage 2 uses the usable/slow/too-slow table, with non-overlapping
  bounds aligned to the 16 s goal ("under 16 s / 16–40 s / over 40 s"). `speech-can-download`
  stays a boolean; no `speech-warning`. Lines 12 and 71: "likely fast enough; the real speed is
  measured after the download". Replace "would crash" with "fails to start with an
  illegal-instruction error". Align lines 284, 770-771, 821-824 and item 17 to this one rule.
- Lines: 12-13, 71-73, 277-297, 770-772, 821-824, 1019-1028, 1098-1103, 1134.
- Sources: S6-#1, S6-#2, S6-#4, S9-B9, S9-M18, S7-M9, S7-M13 (Download-anyway part), S7-M15
  (1.2 GB), S5-N3, S8-F7.

**A5. Dependencies are not declared, and the plan names crates that do not exist.**
- Problem: `crates/ironteams/Cargo.toml` is in no slice, so slices 5 and 6 cannot compile; `fs2`,
  `statvfs`, `fs4` and `sysinfo` are not in the workspace; the `stt` manifest says `log` (the
  workspace uses `tracing`) and "thiserror or anyhow"; `cargo machete` in CI fails on unused or
  missing crates.
- Fix: Add `crates/ironteams/Cargo.toml` (Modify) to slice 5 with
  `stt = { version = "0.0.0", path = "../stt" }`. Name the one crate used for free disk space:
  `libc` (unix, `statvfs`, `setpriority`) and `windows-sys` (`GetDiskFreeSpaceExW`,
  `BELOW_NORMAL_PRIORITY_CLASS` OR-ed with `CREATE_NO_WINDOW`, as `voice/src/encode.rs:122-129`
  does). Under A4, no RAM probe means no `GlobalMemoryStatusEx` or `sysctl`. Use
  `tracing = "0.1.44"`, `thiserror = "2.0.21"`, a pinned `rubato` with explicit sinc parameters,
  workspace conventions (`version = "0.0.0", path = …`, `edition.workspace = true`). In
  `crates/mcp/Cargo.toml` write
  `stt = { version = "0.0.0", path = "../stt", default-features = false, features = ["db"], optional = true }`
  and add `"dep:stt"` to `server = [...]`. rusqlite's `functions` feature is needed only for
  release 2.
- Lines: 944-954, 989-990, 1002, 1098-1103, 1249-1253, 1378-1379.
- Depends on: D6 (rusqlite `functions`), D9 (mcp line).
- Sources: S9-B1, S9-N25, S5-N3, S6-n13.

**A6. `VoiceCmd::Play` does not exist, and `play-from` has no `url`.**
- Problem: Item 35 extends a non-existent variant with a defaulted field (not possible in Rust)
  and re-implements seeking that `VoiceCmd::Seek` and `voice_play(key, url, fraction)` already
  provide; every play path needs `url` to fetch an uncached clip.
- Fix: Delete item 35. Either map `play-from(key, url, t0-ms)` to
  `VoiceCmd::Seek(key, url, t0_ms / duration_ms)` (the row holds `duration-ms`), or add
  `VoiceCmd::PlayFrom(String, String, u32)` and refactor `voice_play` to take `at: Duration`. Add
  `callback play-from(string, string, int)` to `VoiceStore` (`voice_player.slint:10`) and wire it
  in `ui/voice.rs:37-69`.
- Lines: 1204, 1207-1219.
- Sources: S9-B2, S5-M5.

**A7. The MCP gateway cannot reach the transcripts file, and the MCP change list is incomplete.**
- Problem: `Gateway` keeps no `Paths` or `Config`, item 41 opens the database directly and bypasses
  the `Backend` seam that `testing.rs` and `gateway/tests.rs` fake, outcomes and texts do not match
  the existing ones, and a test that asserts voice returns `ATTACHMENT_LATER` will fail.
- Fix: Add `async fn voice_transcript(&self, object_id: &str) -> BResult<Option<Transcript>>` to
  `trait Backend` (S5 M9). The real backend gets the path from `paths.transcripts_path_for(&cfg)`
  in `connect` (S9 B3's `with_transcripts` pattern, `gateway.rs:537`); fakes in `testing.rs`
  return fixtures. Signature:
  `pub async fn voice(&self, p: &Permit, message_id: &str, index: u32) -> Result<Opened<String>, String>`,
  with the same paging as `Gateway::image`. A missing or unopenable file means "not transcribed
  yet" (A44). Outcomes: `returned`, `not_transcribed`, `no_speech`, `missing`. Release 1 does not
  store `failed` (S8 F11), so MCP needs no `failed` text. Require `is_ams_url` before the lookup.
  Reword `ATTACHMENT_LATER` to files only, update `server/read.rs:184, 212`, rewrite
  `server/tests.rs:1512-1540` as a file-only test plus a new voice test, and add `testing.rs` and
  `docs/mcp.md` (lines 76, 217, 294 and the marker at 303) to slice 7.
- Lines: 405-423, 1247-1295.
- Depends on: D9.
- Sources: S9-B3, S5-M9, S6-#12, S7-N10, S8-F11, S8-F16 (missing file).

**A8. `SpeechCmd` is split across two files, and slice 2 uses a type created in slice 5.**
- Problem: Each slice is its own CI-checked PR, so slice 2 does not compile; one Rust enum cannot
  span `speech_install.rs` and `speech.rs`; dispatch, lane and `Engine` fields are not listed;
  `lib.rs` re-exports modules from later slices and omits `speed` and `summary`.
- Fix: Define one `#[derive(Debug, Clone)] pub enum SpeechCmd` in `backend/speech.rs`, created in
  slice 5 with every release-1 variant. Move `Cmd::Speech` and the module declarations to slice 5;
  delete "and later" at line 926. Add the arm `Cmd::Speech(c) => self.speech_cmd(c).await?`
  (`backend/mod.rs:1153`) and the lane `"speech"` in `in_order.rs:54-76`. List the `Engine`
  struct and `Engine::new` changes, and list `backend/mod.rs` in every slice that edits it.
  `lib.rs` gains each `mod` in the slice that creates it; state the feature gate for each
  (`pins`, `audio`, `rules`, `speed`, `summary`, `db`).
- Lines: 456-470, 923-927, 965-968, 1089-1097, 1154-1159.
- Sources: S9-B4, S9-N24, S6-n10.

**A9. New `VoiceItem` and `VoiceData` fields break struct literals the plan does not list.**
- Problem: `VoiceData` has no `Default`, literals exist in `ui.rs:443-450`, `ui.rs:1169`,
  `ui_tests/fix_ui.rs:74` and `ui_tests/shortcuts.rs:434`, and the field lists in section 8 and
  item 32 disagree (`hidden`, `stt-label`, progress, error text).
- Fix: Add `ui.rs`, `ui_tests/fix_ui.rs` and `ui_tests/shortcuts.rs` to slice 6 with the exact
  edit. Define `TranscriptPart { text: string, low: bool, t0-ms: int }` and the full `VoiceItem`
  field list, including `stt-progress: int` and `stt-error: string`. State the final list once.
  Remove `stt-label` if the label is constant. Under D4 = A there is no `hidden` field anywhere.
- Lines: 386-400, 1181-1192.
- Depends on: D4.
- Sources: S9-B5, S9-N10, S6-n11.

**A10. Helper packaging and installation are not specified.**
- Problem: Item 4 uploads "the archive" with no format, inner layout or Windows DLL list, and no
  step unpacks it, sets the executable bit, places it under
  `<data dir>/tools/ironteams-whisper-<version>/<build>/` or checks it.
- Fix: Use `tar.xz` on every OS so the code reuses `ffmpeg_tool::extract_entry` (`:226-251`) and
  `lzma_rust2::XzReader` (`:334`). Give the entry path per build. State the temp-file, rename and
  `0o755` steps as ffmpeg's `place` does (`:332-341`). Define `--version` output (for example
  `ironteams-whisper 1.9.6-1`) and require it to equal `HELPER_VERSION`. Vulkan DLLs only if
  D1 ≠ A. If D3 = C, the same applies to the pinned `whisper-cli` archive.
- Lines: 231-241, 866-888, 1104-1107.
- Depends on: D1, D3.
- Sources: S9-B6.

**A11. Required constants depend on data the implementer cannot see.**
- Problem: `P_LOW` and `NO_SPEECH_HIGH` "start from the probe data", but the probe kept its outputs
  private and measured no per-segment data; `HALLUCINATIONS` is given only as "such as …";
  `TERMS` cites "the probe's 30 terms", which are not in the repository; the 25 characters per
  second and "3-word sequence three times" constants are unexplained.
- Fix: Write the full hallucination list into the plan, or name a fixture file the author supplies
  before slice 3. Mark the repetition and characters-per-second constants as provisional, with
  the duration used defined as `chars / ((t1_ms − t0_ms) / 1000)`. Under D5 = A, `P_LOW` and
  `NO_SPEECH_HIGH` are not in release 1; delete "start from the probe data". Under D6 = A,
  `TERMS` moves to the release 2 draft.
- Lines: 334-341, 1010-1016, 1369-1370.
- Depends on: D5, D6.
- Sources: S9-B7, S9-N15, S6-#5, S6-#15, S7-M19 (constants), S8-F4.

**A12. The Settings search registration is in the wrong file.**
- Problem: Item 28 edits `src/ui/settings.rs`, but the registry is `backend/settings/index.rs`
  (`PAGES: [(&str,&str); 14]` at `:4`, `INDEX` at `:30`), and a test hard-codes 14 pages.
- Fix: Change item 28 to `backend/settings/index.rs`: add `("speech","Speech to text")` to
  `PAGES` (now 15) and `INDEX` rows for "transcribe whisper speech". Add
  `ui_tests/settings_shots.rs:23` and `backend/settings/EGM.md:50` to the slice. Follow the test
  at `backend/settings/tests.rs:503-522`. Use `ui/icons/mic.svg` for the nav entry.
- Lines: 1128, 1146-1150.
- Sources: S9-B8, S9-N19.

### 🟡 Major

**A13. The Teams `transcript_info` check is never resolved.**
- Problem: Line 35 says Teams gives no transcript, but `docs/protocol.md:139` and
  `teams-proto/src/ams.rs:16` record a `transcript_info` slot that Teams fills itself; no result
  and no alternative are given.
- Fix: Per D7, run the check and add "Alternative Z: Teams' own `transcript_info`" with the result,
  or list it as an Open Question required before slice 6.
- Lines: 35, 106-114, 487-510.
- Depends on: D7.
- Sources: S5-M1, S7-M10.

**A14. GPU scope for release 1.**
- Problem: Release 1 carries Vulkan builds, loader fallback, `--list-devices`, per-device speed
  tests and stage-1 GPU probing on evidence from 3 messages, while the CPU probe already meets the
  goals.
- Fix if D1 = A: remove the Vulkan builds, device listing, device selection and the stage-1 GPU
  bullet (lines 281-282); restate Alternatives H and J with the cost; keep one line in item 1:
  static libstdc++ and `/MT`. Fix if D1 = B: measure GPU start-up and model upload per job; time a
  short and a long clip and choose per length band (S5 C7, S7 M6); rerun once on the CPU build
  after a GPU failure and switch the stored choice after K failures (S5 C3); delay-load Vulkan or
  spawn with `SEM_FAILCRITICALERRORS`; run `--version` and `--list-devices` once after install;
  define the `--list-devices` format; name the Vulkan SDK source and action version; confirm
  `glslc` on ubuntu-22.04 (unverified, see D1); use one build count everywhere (the table lists 7;
  line 181 says two per OS family; Alt J says 6). In both cases, line 50-51 says "encoding about
  twice as fast on long messages (3 messages); end-to-end not measured".
- Lines: 49-51, 180-182, 219-241, 281-294, 569-601, 866-888, 1006, 1441-1443.
- Depends on: D1.
- Sources: S5-M2, S5-C3 (fallback), S5-C7, S6-#3, S7-M6, S7-M7, S7-N1, S8-F6, S9-M9 (Vulkan),
  S9-B1 (GPU detection), S9-M12 (`Device`, `GpuDevice`).

**A15. macOS scope for release 1.**
- Problem: macOS is called untestable (line 114), but signing, notarization, quarantine and
  SmartScreen are never mentioned, and CI runners could run the CPU path.
- Fix if D2 = A: remove the macOS rows from the build table and pins, and move the Open Question to
  Future Improvements. If D2 = B: add one line on signing (ad-hoc or Developer ID) and
  `GGML_METAL_EMBED_LIBRARY=ON` plus a deployment target. If D2 = C: also add quarantine
  handling, a CI smoke test per macOS build and `cargo test -p stt` on a macOS runner. In all
  cases, state SmartScreen behaviour for the Windows helper.
- Lines: 114, 182, 233-238, 593-601, 866-888.
- Depends on: D2.
- Sources: S7-M8, S5-C4 (macOS part), S8-F6, S9-M9 (Metal flags).

**A16. The streaming promise and its test do not match how whisper.cpp emits text.**
- Problem: whisper.cpp emits a 30 s window's segments together, so messages under 30 s get all
  text at the end, a 31–45 s message pays for two full windows, and the CI test on the 30 s
  bundled clip cannot show streaming.
- Fix: Per D3. A: add VAD chunking to the helper and assert time-to-first-segment below 50% of the
  total. B: add "Whisper decodes in 30-second windows; streaming helps only messages over 30 s"
  and the 6–45 s fact to Alternative E. C: reopen Alternative E and drop or patch the goal at
  lines 64-65. In A and B, use a clip over 30 s (or the clip twice) or assert only event order.
- Lines: 64-65, 206-230, 327-328, 536-546, 845-856, 1030-1033, 1459-1461.
- Depends on: D3.
- Sources: S5-C1, S6-#7, S7-N11, S9-M20, S8-F8.

**A17. Running VAD separately loses the original timestamps.**
- Problem: If the helper feeds only VAD-kept samples to `whisper_full`, `t0_ms` refers to the cut
  audio, so play-from and search seeking land in the wrong place.
- Fix: Set `whisper_full_params.vad = true` and `vad_model_path` so whisper.cpp maps segments back
  to the original audio; use `whisper_vad_*` only for `speech_ms` and early exit on no speech.
  Add a slice-1 check that segment times match the original audio. If D3 = C, check the same for
  `whisper-cli --vad`.
- Lines: 213, 851-852, 1204.
- Depends on: D3.
- Sources: S9-M10, S7-M3 (mapping question), S8-F3 (kept check).

**A18. The hallucination-hiding rule cannot be computed from the helper output.**
- Problem: "No detected speech under it" needs per-segment VAD coverage, but the helper emits only
  per-segment `no_speech` and a total `speech_ms`, and VAD has already removed silence.
- Fix: Per D4. Default A: phrase matches become low-confidence marks; remove the `hidden` column,
  `hidden_parts`, `hidden-count`, "N unclear parts hidden", and the MCP omission rule and test.
  Under B or C, add the VAD spans line or the `no_speech` predicate.
- Lines: 226-230, 342-345, 369-371, 390-392, 416, 1016, 1191-1192, 1205, 1293.
- Depends on: D4.
- Sources: S5-M3, S6-#6, S7-M3, S9-M13, S8-F3.

**A19. Two uncertainty displays rest on an unmeasured signal, with no measurable switch rule.**
- Problem: The probe measured only per-message confidence, yet the design builds per-segment
  threshold marks and a per-message fallback whose trigger ("as often on right text as on wrong")
  has no pass line.
- Fix: Per D5. Default A: release 1 ships the per-message warning from `mean_p` plus the
  deterministic marks; reword lines 108-110 and 347-349 for that order. State one measurable rule
  for adding per-segment marks later: "the user marks each flagged segment right or wrong on 10
  messages; per-segment marks ship only if more than half of flagged segments are wrong". Under
  B, give placeholder values and the same rule as the fallback trigger.
- Lines: 108-110, 330-349, 674-691, 1010-1016, 1464-1468.
- Depends on: D5.
- Sources: S5-M4, S6-#5, S6-#21, S7-M19, S9-M21 (step 4), S8-F4.

**A20. The audio-context formula exceeds Whisper's limit.**
- Problem: `ceil((d+2)/30 × 1500/64) × 64` gives 1536 for messages of about 27.5–30 s, above the
  model maximum of 1500, and those lengths are common.
- Fix: Use `min(1500, …)`. Add unit tests at d = 27.5 s and d = 29.9 s. Confirm the limit against
  whisper.cpp v1.9.6.
- Lines: 316-318, 992-1007.
- Sources: S7-M1, S8-F20.

**A21. Deletion rules miss sender deletes and must not sweep on absence.**
- Problem: Hooks catch only the user's own delete, so a transcript of a message the sender deleted
  (upsert with `deleted = 1`) survives and becomes searchable; Stage 5's proposed sweep would
  delete every transcript after Clear cache, because `clear_cache` runs `DELETE FROM messages`
  (`store/src/lib.rs:1189-1191`).
- Fix (Stage 8 F1): Hide or delete a transcript only on positive evidence: the store row exists
  with `deleted = 1`. Filter at query time (row build and, in release 2, the search join). No
  sweep, no upsert or edit hooks; drop the item 38 hooks. Exclude `clear_cache` explicitly. Keep
  account removal (item 39): delete every `transcripts-<label>*.sqlite` file including guest
  tenants, state the order relative to the early return at `ui/settings/misc.rs:187-192`, and on
  Windows close the connection, delete the file with `-wal` and `-shm`, then reopen.
  `forget_*` does nothing and creates no file when none exists.
- Lines: 375-384, 1233-1245.
- Sources: S5-M8, S7-M2, S9-M6, S9-N17, S8-F1.

**A22. Two transcript schemas exist, and the ref table has no job left.**
- Problem: Section 7 puts `conversation_id`/`message_id` on `transcript`; item 20 moves them to a
  ref-counted `transcript_ref` whose callers are unnamed; once the store is authoritative (A21)
  the links can be derived from it.
- Fix (Stage 8 F2): One `transcript` table keyed by object id, with no `conversation_id` or
  `message_id` columns. Delete `transcript_ref`, `add_ref`, `drop_refs_for_*`, `all_refs` and the
  ref tests. Section 7 is the only schema; item 20 points to it. Release 2 search resolves object
  id to messages through the store with `deleted = 0`. Line 825: "a voice object referenced by
  several messages (for example, forwarded)".
- Lines: 359-380, 825-826, 1050-1076.
- Sources: S5-N1, S6-#8, S7-N6 (several rows per object), S9-M22, S9-N8, S9-N23, S8-F2.

**A23. The compatibility claim ignores the updater's backup and restore.**
- Problem: `updater/backup.rs` copies every top-level `*.sqlite*` at each version change and, on a
  downgrade, deletes them all before restoring, so a rollback removes `transcripts*.sqlite`; the
  design adds its own "newer `user_version` opens read-only" path on top.
- Fix: State the interaction. Choose (a) accept that a downgrade removes transcripts, or (b)
  exclude `transcripts*` in `is_db_file`. Drop the read-only-when-newer path, unless (b) is chosen
  and a downgrade between two schema versions must be handled; then state that rule in one line.
- Lines: 375-384, 785-787.
- Sources: S5-M7, S9-M6 (newer version), S7-N10 (newer version), S8-F16.

**A24. The speed-test choice is stored per account, and diagnostics read storage that does not
exist.**
- Problem: `kv speech-choice` lives in the per-account store while the helper and models are per
  machine; `bundle_text(data_dir, choice, db)` is called before any engine or store exists; "the
  last 20 jobs" has no storage.
- Fix: Store the choice in `<data dir>/models/whisper/choice.json`, keyed on helper version and
  model, so the rerun rule (line 295) follows. Signature:
  `stt::summary::bundle_text(data_dir: &Path, transcripts: Option<&Path>) -> String`; the callers
  (`main.rs:502-510`, `ui/settings/hooks.rs:173-184`) compute the path. Drop the per-job list from
  §13; counts by status plus the speed-test result are enough. If timings are kept, add one
  `wall_ms` column, not a ring buffer.
- Lines: 272, 295, 472-481, 1109-1110, 1312-1321.
- Sources: S5-M6, S9-M5, S6-#18, S8-F19.

**A25. Job control has no deadline, no stderr handling and no queue rules.**
- Problem: A hung helper or an undrained stderr pipe holds the one-job queue until Cancel; a
  second click has no `queued` state, no dedupe and no order; cancelled jobs leave unstated state.
- Fix: One overall deadline: audio length × measured seconds per second × 3, plus a constant;
  kill the helper when it expires (no per-line stall timer). Set the helper's stderr to null or a
  log file. Add `queued` to `stt-state` ("Waiting…", with Cancel). Write "one running job and a
  queue of waiting jobs, in memory"; pick one order (FIFO, or S5 C2's most-recent or
  shortest-audio first) and state it; ignore a second click on a queued or running key; Cancel on
  a queued row removes it and leaves no stored state. Kill the helper when `Job` is dropped; do
  not add jobs, downloads or backfill to `InFlight`. Delete "switches on account change" (a switch
  relaunches the process). Backfill preemption and dictation order go to the release 2/3 drafts.
- Lines: 242-247, 311-326, 389-400, 1154-1171.
- Depends on: D6 (backfill and dictation order).
- Sources: S5-C2, S5-C3 (watchdog), S7-M4, S6-#10, S6-n12, S9-M3 (queue rules), S8-F12, S8-F13.

**A26. The Transcribe command and row actions carry more than they need.**
- Problem: `Transcribe { key, url, conversation_id, message_id }` needs ids the row does not hold;
  "Transcribe again", `Retranscribe` and the row menu are specified in one place and missing in
  another; locally sent clips use a `local-` key that changes on upload.
- Fix: With A22, `Transcribe { key, url }` is enough. Greedy decoding with one pinned model is
  deterministic, so remove "Transcribe again", `Retranscribe` and the row-menu item; "Try again"
  on a failed row sends `Transcribe`. Reduce "Model changes" to "old transcripts are kept as
  they are". Show no Transcribe button on `local-` rows.
- Lines: 381-382, 395-400, 1158-1159, 1194-1205, 1211.
- Sources: S9-M3 (ids), S6-#11, S7-N6 (local key), S8-F10, S8-F15.

**A27. Streaming text is lost when a row is rebuilt.**
- Problem: `voice_rows` rebuilds rows on every `mark(messages)` from the database only, segments
  reach the database only at `Done`, and nested `Msg.voices` models have no in-place update path.
- Fix: Keep running-job state (key, partial segments, progress) in `speech.rs` memory, have
  `voice_rows` merge it before reading the database, and redraw with
  `self.mark(|d| d.messages = true)` as `fetch_voice` does (`voice_messages.rs:334`). Drop the
  in-place model update.
- Lines: 1167-1178, 1207-1213.
- Sources: S9-M4.

**A28. The call check uses the wrong function, and call impact is not measured.**
- Problem: `Engine::in_flight()` is the account-switch summary, which locks the store and counts
  the outbox, and nothing checks that a transcription during a call leaves call audio intact.
- Fix: Use `self.calls.in_call()` under `#[cfg(feature = "calls")]`, as
  `voice_messages.rs:523-524` does. Keep running at reduced threads during calls (do not refuse by
  default; reading voice messages in a meeting is a main use). Add a verification step: a 30 s
  transcription during a test call, checking for audio underruns.
- Lines: 322-326, 767, 1163-1164, 1456-1469.
- Sources: S5-N4, S7-M5, S9-M2, S6-#9 (`in_flight` undefined), S8-F9.

**A29. Names and scope terms are ambiguous.**
- Problem: "Engine" names both the `stt` job runner and `backend::Engine`; "the user" means both
  the author on one laptop and any IronTeams user; accounts, labels, `default` and guest tenants
  are used without definition.
- Fix: Rename the `stt` type (`Runner`) and write `backend::Engine` for the app backend. Add one
  line under Overview: "'The user' means the product owner, who is also the author; the goals are
  measured on that machine; other machines are covered by the speed check." Use "the author"
  where the author is meant. Add: "IronTeams can hold several signed-in accounts; each has a
  label (`default` for the first); a guest tenant is an extra sign-in to another organization."
- Lines: 57, 94, 96, 104, 326, 353-360, 461, 497, 509, 523, 996.
- Sources: S6-#9, S6-#17, S6-#22, S7-N4 (names).

**A30. The generic downloader is underspecified and conflicts with the code it replaces.**
- Problem: The API is shown sync while the code is async reqwest; resume does not re-hash the
  `.part` prefix; "behaviour is unchanged apart from resume" hides new redirects, hashing and
  space checks; `Problem::text()` says "ffmpeg"; guards are not named; the test plan hedges; the
  host allowlist breaks when Hugging Face moves its CDN.
- Fix: `pub(super) async fn download(pin: &PinnedFile, dest: &Path, progress: impl Fn(u64,u64) + Sync, cancel: &AtomicBool, env: &DownloadEnv) -> Result<PathBuf, Problem>`
  with `DownloadEnv { https_only, free_space }`, or a `download_with(client, …)` that tests build
  with `https_only(false)` and `.resolve(...)`. Test server: a hand-written
  `tokio::net::TcpListener` responder, as in `ironteams-cli/src/spike.rs`. Re-hash the `.part`
  file on resume, handle a 200 answer to a Range request, always resume from the original URL.
  Follow redirects to any HTTPS host and remove `allowed_hosts`/`ALLOWED_HOSTS` (the SHA-256 pin
  gives integrity). Keep message text in callers (no `Problem::text()`), define `Cancelled`, and
  update `every_message_is_plain_language`. Keep `install_crypto_provider()` and the
  `external::suppressed()` guard; say whether the `RUNNING` guard covers speech downloads. State
  the current ffmpeg behaviour, its `.part` name and keep-or-delete rule, and where its pin comes
  from.
- Lines: 249-268, 898-940.
- Sources: S9-M1, S6-#16, S7-N8, S7-N9, S5-N7 (ffmpeg strings), S9-M12 (`ALLOWED_HOSTS`), S8-F17.

**A31. The AI-access warning is in another file, and no new text is given.**
- Problem: The warning is `AiAccessWords.attachments-warning()` in `ai_access.slint:119-121`, not
  in `mcp_access.rs`, and the plan's wording differs from section 9.
- Fix: Make item 46 a one-string change in `ai_access.slint:120`; write the new sentence once and
  use it in section 9 too; update `ui_tests/ai_access.rs:397` and `docs/mcp.md:62`. Add no notice
  UI: the switch label already names voice messages (`ai_access.slint:117`).
- Lines: 421-423, 1305-1308.
- Depends on: D9.
- Sources: S9-M7, S7-N13 (notice rejected), S8-F14.

**A32. `object_id` and `object_key` disagree, and the facts about them are stale.**
- Problem: `object_key` is already `pub(crate)`, returns `String` with a `"media"` fallback that
  cache names depend on, and the plan both "copies" and "moves" it, with a new `Option` return.
- Fix: Move it to `teams_proto::voice::object_id(url: &str) -> String` with identical rules,
  based on `images.rs::ams_base`, and move its test (`voice_messages.rs:770-776`). Replace the
  `pub(crate)` bullet with "`object_key` calls `teams_proto::voice::object_id`". Write "moved"
  everywhere. Use one name (object id) in prose.
- Lines: 354, 361-362, 412, 1173-1179, 1261-1263, 1278-1282.
- Depends on: D9 (the move is needed only for MCP).
- Sources: S9-M8, S5-N2, S7-N6 (visibility), S6-n9, S9-N16.

**A33. The helper workflow and C++ build details are unspecified.**
- Problem: The smoke test's model source is not named, CMake flags and runtime linkage are not
  stated, and the workflow never runs on the slice-1 PR into `dev`.
- Fix: Name the smoke-test model per job (a pinned small model, or the 874 MB model cached with
  `actions/cache` keyed on its SHA-256). State `BUILD_SHARED_LIBS=OFF`,
  `WHISPER_BUILD_EXAMPLES=OFF`, `CMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded`, static libstdc++, no
  OpenMP, ubuntu-22.04 as the glibc floor. Add a `pull_request` trigger with
  `paths: [tools/whisper-helper/**, .github/workflows/whisper-helper.yml]`. GPU items (Vulkan SDK,
  `glslc` on ubuntu-22.04, `--cpu` smoke on GPU builds, `--list-devices` format) apply only if
  D1 ≠ A; Metal items only if D2 ≠ A; the whole item applies to `whisper-cli` instead if D3 = C.
- Lines: 832-888.
- Depends on: D1, D2, D3.
- Sources: S9-M9, S7-M7 (baseline).

**A34. "Pre-release, so app updates ignore it" is not true.**
- Problem: The app ships pre-releases, the updater passes `beta` to Velopack's `GithubSource`, and
  the download page shows the newest pre-release as "latest" when beta is on.
- Fix: Filter on the `v` tag prefix in `site/js/releases.js` (add it to the file list), confirm
  that Velopack skips releases without a `releases.<channel>.json` asset, or publish helper builds
  elsewhere. At minimum write "ignored by users not on the beta channel".
- Lines: 885-887.
- Sources: S9-M11.

**A35. Many `stt` types, constants and mechanisms are left to the implementer.**
- Problem: `Segment`, `Event`, `MachineFacts`, `Verdict`, `Choice`, `Build`, the pin struct,
  `Transcript` and the `get()` return type are undefined; the job channel, spawn error, priority
  mechanism, fake helper form and thread rounding are open; several items hedge ("if present",
  "whichever the workspace already has").
- Fix: Write each struct with field types. State the channel (std or tokio) and error type. Name
  the priority call per OS. Choose one fake helper: a test-only `[[bin]]` located by an
  integration test through `CARGO_BIN_EXE_*`, with its path. Write
  `threads_for(logical, in_call) = min(8, max(1, logical * 2 / 3))`, halved (minimum 1) when
  `in_call`. Remove every hedge. Put the bundled clip behind the `engine` feature.
- Lines: 929-930, 944-1046, 1345.
- Sources: S9-M12, S9-N7, S6-n13.

**A36. The architecture test does not check crate dependencies.**
- Problem: `architecture_tests.rs` scans `ironteams/src` text for `crate::ui` and
  `crate::backend`; it cannot assert that `stt` avoids `store` or that `mcp` avoids `store`.
- Fix: Add `scripts/check-stt-layers.sh` run from `ci.yml` next to `check-mcp-layers.sh`
  (`ci.yml:68`), or a test in `crates/stt` that reads `crates/stt/Cargo.toml` and
  `crates/mcp/Cargo.toml`. Write "clippy as `ci.yml` runs it" instead of
  `cargo clippy --workspace`.
- Lines: 1450-1453.
- Sources: S5-N6, S9-M14.

**A37. The Verification Plan describes CI coverage the repository does not have.**
- Problem: It says six builds, assumes Windows and macOS run on `feat/**` (they run only on manual
  dispatch), names no file or model source for the real-model job, uses `cargo test -p mcp`
  without `--features server`, and lists no test cases for slices 5, 6 and 8.
- Fix: Use the build count that D1/D2 leave. State where each check runs, for example "Windows and
  macOS tests run via `gh workflow run CI --ref <branch>` before each release slice merges". Run
  the real-model test only in `whisper-helper.yml`, not in `ci.yml`, as a file item in a named
  slice, with the model cached; run it on Windows (and macOS if D2 ≠ A) with `--cpu`; run
  `cargo test -p stt` on a Windows runner. Use `cargo nextest run -p mcp --features server`. List
  each test file and its cases per slice (Settings commands, job queue and cancel, install state
  machine, `voice_rows` with stored and running transcripts, deletion, fingerprint, `bundle_text`
  holding no transcript text). Assert the fixed-label wording. Say that release 2 and 3 checks are
  written with their drafts (D6).
- Lines: 1439-1469.
- Depends on: D1, D2, D6.
- Sources: S9-M15, S5-C4, S5-N5, S6-n20, S7-N1 (count).

**A38. Slices are not each testable, and the pin prerequisite is unwritten.**
- Problem: Helper pins stay empty until slice 9, `available()` behaviour meanwhile is unstated,
  the `whisper-helper-v1.9.6-1` release must exist before slice 9, the model's repository is not
  named, and the backfill row appears in both slice 5 and slice 11.
- Fix: An empty helper pin list for a target means "not available"; drop `pins::available()` (it
  is not a kill switch). State that slices 3–8 ship with empty helper pins. In item 54, state the
  prerequisite: run `whisper-helper.yml` by `workflow_dispatch` for tag `whisper-helper-v1.9.6-1`
  after slice 1 merges. Give the model's Hugging Face repository id and URL. Delete the backfill
  row from item 24.
- Lines: 255, 971-984, 1115-1123, 1352-1358.
- Sources: S9-M19, S6-#25, S5-N7 (`available`), S9-M12 (model URL), S8-F16.

**A39. The voice-row UI has no workable construction in Slint.**
- Problem: A wrapping paragraph with per-segment colour, dotted underline and click areas cannot be
  one plain `Text`; "low parts", "caption style" and "Room to grow" are undefined; "Needs model,
  open Settings" has no command.
- Fix: Render segments as `StyledText` Markdown with low-confidence parts as links `seg:<t0_ms>`
  handled in `link-clicked` (as `message_row.slint:134-142, 507-517` do), or one `Text` plus
  `TouchArea` per segment with `rtl` computed in Rust. Drop the dotted underline or say how it is
  drawn. Define the Settings-open command. Name the text-style token. Delete "Room to grow". The
  row-menu part goes with A26.
- Lines: 1194-1205, 1227-1231.
- Sources: S9-M17.

**A40. The row fingerprint hashes only the segment count.**
- Problem: Text or `low` flags can change with the same count and state, so rows go stale.
- Fix: Hash each segment's text, `low` and `t0_ms` in `row_fingerprint.rs::voice()`.
- Lines: 1221-1225.
- Sources: S9-M23.

**A41. EGM contracts and docs files changed by the plan are not all listed.**
- Problem: Item 50 omits several EGM.md files, and "`README.md` and `site/`" names a directory
  while the "Docs synced" marker is in 12 files.
- Fix: Add to item 50, with the line to change: `session/EGM.md` (`:10`), `store/EGM.md`,
  `teams-proto/EGM.md`, `ironteams/src/ui/EGM.md` (`:37`, add `voice_transcript`),
  `backend/settings/EGM.md` (`:50`), `backend/find/EGM.md` (if D6 = B), `diag/EGM.md`. Name each
  doc file that carries the marker.
- Lines: 1296, 1328-1345.
- Sources: S9-M24, S9-N21, S9-N22.

**A42. Latency goals lack a percentile and mix units.**
- Problem: "Within 4 s" and "within 16 s" have no median or p95; 15.4 s is seconds per 30 s of
  audio, not a median; "9 s typical" is a wait, not a length; Alt L's "1.5× against about 1×"
  does not match q8's 0.5×; lines 30-31 claim 30 s averages and 2-minute messages the probe data
  does not contain.
- Fix: "Median at most 4 s for messages up to 6 s; median at most 16 s for 30 s messages; p95
  reported, not gated", with how it is measured and what happens on a miss. Line 63: "3.0 s median
  (up to 6 s); 15.4 s per 30 s of audio". Line 49: "9 s median for 6–45 s messages". Re-measure
  q5_0 under the click settings or state the conditions of the 1.5×. Lines 30-31: "average about
  23 s (151 messages in the cache), none over 80 s", plus a note for 2-minute messages (about
  60 s wait). Verification step 2: "at most 4 s and at most 16 s".
- Lines: 30-31, 49-51, 61-63, 615-622, 1464-1465.
- Sources: S7-M16, S6-#19, S9-M21 (step 2).

**A43. Untested claims and figures are stated as fact.**
- Problem: Cloud services "handle Egyptian dialect poorly", English-only messages "come out
  readable", "fast on any machine", Alt F's compile and Vulkan claims, the 0.2–0.9 s model load,
  the 1.2 GB peak, the size figures at line 772, "the probe measured time to first text", and the
  two-thirds thread rule are stated without measurement.
- Fix: Delete the quality claim at 39-40 and keep the privacy reason. Write "not tested" for Alt N
  and Alt A/B claims. Source or soften Alt F. Name the model files in Alt K. Alt E: "whisper-cli
  buffers its output when piped (observed; time to first text not timed)". Mark load time, peak
  memory and line 772 sizes as estimates or cite the measurement. Thread rule: "8 was faster than
  12 on the author's 12-thread CPU; other counts were not measured; the stage 2 speed test checks
  the rule".
- Lines: 38-40, 243, 313-315, 497-510, 541-553, 566, 605-611, 642-643, 770, 772.
- Sources: S7-M17, S7-M15, S7-M9 (thread rule).

**A44. "Nothing changes" and the kill switch are overstated.**
- Problem: Every voice row gains a Transcribe button; the per-platform switch needs a new release;
  `open_rw` per account creates a transcripts file for users who never used the feature; old
  helper folders are never cleaned.
- Fix: Line 780: "Existing behaviour is unchanged except that voice-message rows show a Transcribe
  button." Line 781: "A platform can be disabled in the next release." The transcripts file is
  created on first write; a missing file means no transcripts (this also covers MCP). State when
  old `ironteams-whisper-<version>` folders are deleted.
- Lines: 393-395, 780-782, 1170-1179.
- Sources: S7-M18, S6-#24, S8-F16.

**A45. Releases 2 and 3 carry file-level detail that will drift.**
- Problem: Items 55–63 and §10–§11 plan search, backfill and dictation at file level, and the
  reviews added more detail to them (server paging, FTS triggers, dictation goals).
- Fix: Per D6. Default A: keep one scope line per later release, the object id key and schema
  `user_version` hooks, and the scope decision "coverage counts the voice messages on this
  computer". Move items 55–63 and §10–§11 detail to their own drafts, with the findings listed as
  "moot if D6 = A" in the matrix as their inputs.
- Lines: 81-88, 156-170, 425-454, 1360-1437.
- Depends on: D6.
- Sources: S5-N7 (items 55–63), S7-M11 (wording), S8-F5.

**A46. There is no Risks section.**
- Problem: Failure modes and their mitigations are scattered or missing (shipped-settings quality,
  helper hangs, call impact, runtime library failures, deleted-message transcripts, plaintext
  transcripts of coworkers' speech that survive model removal and Clear cache, spoken prompt
  injection reaching an AI app, small latency margin).
- Fix: Add an H2 "Risks" before Non-Functional Requirements as a short list, one line per risk,
  each pointing to the section or action item that holds the mitigation. No Likelihood or Owner
  columns. Add an "Untrusted content" note for transcripts read through MCP, as the sibling MCP
  design has. Drop the GPU, macOS and hiding risks if D1, D2 or D4 remove them.
- Lines: new section before 758.
- Depends on: D1, D2, D4.
- Sources: S7-M12, S8-F18.

**A47. Journeys cover only happy paths.**
- Problem: No journey covers "Not supported", a failed or mismatched download, a helper that fails
  to start, or a click during a call; battery pausing (brief open item 8) is not mentioned.
- Fix: Add CUJ 7, "Unsupported or failed setup". List battery pausing under Non-Goals.
- Lines: 92-104, 116-170, 283-286.
- Sources: S7-M13.

**A48. Alternative Y is an action item, and inline decisions have no rationale.**
- Problem: Alt Y's "reason" is a check still to do, with no status; `rubato` versus existing
  resamplers, Silero VAD and a new downloader versus extending `ffmpeg_tool.rs` are decided
  without a stated reason.
- Fix: Mark Y "Rejected for release 1" and move the 10-minute check to the release 3 draft (or
  Open Questions if D6 = B). Add one rationale sentence inline for each body decision; Stage 5's
  reuse notes give the reasons for `rubato` (existing resamplers are unfiltered linear) and the
  downloader (`ffmpeg_tool.rs` refuses redirects). The hide-versus-strike entry goes away under
  D4 = A.
- Lines: 213, 258, 304-306, 746-753.
- Depends on: D4, D6.
- Sources: S7-M14, S5-N7 (Alt Y), S6-n17, S8-F18.

**A49. The model load stays on the critical path.**
- Problem: For messages up to 6 s the margin is 1 s, and the helper loads the model only after
  reading stdin, so the load does not overlap the app's download, decode and resample.
- Fix: (a) The helper loads the model and VAD model first, then reads stdin. This needs the custom
  helper (D3 = A or B). (b) Optional, author's choice: start the helper on an intent signal (chat
  with an untranscribed voice message opened) and kill it after 30–60 s without a click; cost about
  1.2 GB RAM while warm; never during a call. Measure the load time either way (the 0.2–0.9 s
  figure is not in the probe).
- Lines: 212-214, 242-246, 559-567.
- Depends on: D3.
- Sources: S5-C5.

### 🟢 Nit

**A50. Undefined terms.**
- Problem: MCP, the AI-access switch, `ATTACHMENT_LATER`, permit, AMS object id, `UiHandle`, kv,
  data dir, the `kelma-media:` marker, EGM.md, VAD versus "silence check", `key`, the `mcp`
  versus `server` features and `IRONTEAMS_MCP` are used without definition; "Settings" also means
  Whisper parameters; Arabic examples have no gloss.
- Fix: One Terms block of at most 8 lines, or links to `docs/protocol.md` and the EGM.md
  contracts. Call the probe and §5 settings "Whisper parameters". Gloss each Arabic example in
  English.
- Lines: 19, 36, 38-39, 53-54, 78, 111-112, 160, 192, 202, 301, 339, 1109, 1252, 1259, 1403.
- Sources: S6-n1, S6-n2, S6-n3, S6-n4, S6-n6, S6-n7, S6-n8, S6-n16, S8-F18.

**A51. "Clear cache" and "Clear media cache" are not described.**
- Fix: Say what each deletes, and that transcripts survive both (A21).
- Lines: 376.
- Sources: S6-n5.

**A52. Size and spelling are inconsistent.**
- Fix: One model size (874,188,075 bytes, "about 874 MB") and one spelling variant (labeled or
  labelled, colour, favour).
- Lines: 12, 18, 255, 342, 355, 590, 664, 690, 772.
- Sources: S6-n21, S7-N15.

**A53. Structure and formatting.**
- Fix: Promote "Additional Resources" and "Future Improvements" to H2. Use horizontal rules
  consistently or not at all. Use one bullet style. Rename "Components" to "Components and
  behaviour" or split it. Tag each component and goal with its release. Link the whisper.cpp
  release at line 799.
- Lines: 7, 61-114, 186-205, 756-809.
- Sources: S7-N3, S7-N4 (Components heading), S7-N5.

**A54. "Stops during calls" and "pauses" conflict.**
- Fix: "Pauses and resumes after the call" everywhere.
- Lines: 86, 323-324, 440.
- Sources: S7-N2, S6-#13 (wording part).

**A55. FeatureRange wording and altitude.**
- Fix: Replace process narration ("Decisions taken while drafting", "Rejected while drafting",
  "during the brainstorm") with the reason. Replace informal phrases ("so the laptop stays free",
  "annoy them") with "no CPU or battery use unless the user starts a job". Keep one clause at line
  277. Write "before transcription finishes" for "before the end". Keep the audio-context formula
  and the argument list in item 15 and the code; keep the rule in prose in §1 and §5. State the
  reason for "nothing is built locally" at line 813.
- Lines: 21-22, 26, 57, 94-95, 114, 129-130, 174, 206-230, 277, 316-318, 545, 566, 722, 813.
- Sources: S7-N16, S5-N7 (altitude), S6-n18.

**A56. Alternatives that need tightening.**
- Fix: Alt M: separate the fixed term list from a prompt built from other chats. Alt T: state "the
  MCP process may not open the main store" as a rule and cite the contract. Add an alternative for
  Egyptian-Arabic Whisper fine-tunes (same whisper.cpp engine) with the reason for or against.
- Lines: 483-754, 624-634, 695-704.
- Sources: S7-N17, S7-N14.

**A57. `whisper-cli.yml` is listed as a file but marked "Not merged".**
- Fix: Remove item 5 from the file list or make it a one-line note under slice 1. If D3 = C, it
  becomes the kept workflow instead.
- Lines: 890-894.
- Depends on: D3.
- Sources: S6-n19, S9-N3.

**A58. Two ideas belong in Future Improvements.**
- Fix: Add (1) the app reads the MCP access log's `not_transcribed` rows and offers "AI asked for N
  voice messages in this chat – Transcribe them" (needs a mapping from hashed ids); (2) an opt-in
  setting, off by default, "Transcribe new voice messages while plugged in and idle". No
  release-1 work.
- Lines: 413-419, 647-656, 801-809.
- Depends on: D9 (first idea).
- Sources: S5-C8, S5-C10.

**A59. Detailed-plan wording.**
- Fix: Line 836-837: "`GIT_TAG` = commit `96ec4d98`". Drop "about 300 lines" (848), "Each is one
  line" (1239) and the duplicate "CI only, never locally" (1441). Put the signature at 903-904 in
  one code span. Line 1007: "`engine.rs` uses `CREATE_NO_WINDOW`". Line 1034: "recorded by the
  author, so no third-party licence applies". Line 1259-1260: "the same paging as
  `Gateway::image`". Line 1318-1319: name the second tuple element. Item 51: "set Status to
  Accepted".
- Lines: 836-837, 848, 903-904, 1007, 1034, 1239, 1259-1260, 1318-1319, 1334-1337, 1441.
- Sources: S9-N1, S9-N2, S9-N4, S9-N5, S9-N6, S9-N9, S9-N11, S9-N12, S9-N13, S9-N14.

## 4. Traceability matrix

Every raw finding from every stage appears once. Stage 6's unnumbered "Minor and nits" bullets are
numbered n1–n21 in report order. Stage 9's summary says 22 Majors, but its body lists M1–M24; all
24 are mapped. "Moot if Dn = X" means the finding needs no action in this document when the author
takes option X; the default ordering (Stage 8) assumes it is taken. "Rejected by S8" means Stage 8
showed the proposed fix conflicts with another finding or with the design's goal.

Total raw findings: 190 (Stage 5: 26, Stage 6: 46, Stage 7: 40, Stage 8: 20, Stage 9: 58).

### Stage 5 (zoom-out and catalyst)

| Raw id | Severity | Finding | Maps to | Note |
| --- | --- | --- | --- | --- |
| S5-M1 | Major | Teams `transcript_info` never checked | A13 | D7 |
| S5-M2 | Major | GPU and three platforms in release 1 | A14, A15 | Basis of D1 and D2 |
| S5-M3 | Major | Hidden-segment rule not implementable | A18 | Option (a) is the default of D4 |
| S5-M4 | Major | Two uncertainty displays on an unmeasured signal | A19 | Basis of D5 |
| S5-M5 | Major | Play from offset reinvents `VoiceCmd::Seek` | A6 | Merged with S9-B2 |
| S5-M6 | Major | Speed-test choice stored per account | A24 | |
| S5-M7 | Major | Updater backup/restore vs compatibility claim | A23 | |
| S5-M8 | Major | Deletion hooks miss server-side deletes | A21 | Sweep rejected by S8 (F1): it deletes all transcripts after Clear cache; query-time filter kept |
| S5-M9 | Major | MCP lookup bypasses the `Backend` seam | A7 | |
| S5-C1 | Major | 30 s window cliff; VAD chunking | A16 | Basis of D3 |
| S5-C2 | Major | Click waits behind backfill or earlier click | A25 | Click order kept; backfill preemption moot if D6 = A |
| S5-C3 | Major | No GPU fallback, no hang watchdog | A25, A14 | Stall watchdog replaced by one deadline (S8 F13); fallback moot if D1 = A |
| S5-C4 | Major | CI can run the real model on macOS and Windows | A37, A15 | macOS part moot if D2 = A |
| S5-C5 | Major | Model load on the critical path | A49 | Part (a) depends on D3 |
| S5-C6 | Major | Dictation waits until Stop | Moot if D6 = A | Input for the release 3 draft |
| S5-N1 | Nit | Schema stated twice | A22 | |
| S5-N2 | Nit | `object_key` facts stale | A32 | |
| S5-N3 | Nit | Stage 1 RAM probe gives only a warning | A4, A5 | |
| S5-N4 | Nit | `in_flight()` wrong for the call check | A28 | |
| S5-N5 | Nit | Real-model CI job too heavy for `ci.yml` | A37 | |
| S5-N6 | Nit | Architecture test cannot check crate deps | A36 | |
| S5-N7 | Nit | Altitude and YAGNI items | A55, A30, A38, A48, A45 | MCP open-question bullet is D9; items 55–63 bullet is D6 |
| S5-C7 | Nit | One global build choice, fixed thread formula | A14 | Moot if D1 = A |
| S5-C8 | Nit | MCP "not transcribed yet" is a dead end | A58 | D9 |
| S5-C9 | Nit | Search recall limited to a term list | Moot if D6 = A | Input for the release 2 draft |
| S5-C10 | Nit | Background transcription all or nothing | A58 | Advisory; user decision unchanged |

### Stage 6 (comprehension)

| Raw id | Severity | Finding | Maps to | Note |
| --- | --- | --- | --- | --- |
| S6-#1 | Blocker | Download gate stated three ways | A4 | `speech-warning` property rejected by S8 (F7) |
| S6-#2 | Major | "Fast enough" is not what stage 1 does | A4 | Scaling formula rejected by S8 (F7); wording kept |
| S6-#3 | Major | Stage 1 GPU detection never planned | A14 | Moot if D1 = A (delete the bullet) |
| S6-#4 | Major | Author's machine gets "slow"; 15 s in two bands | A4 | |
| S6-#5 | Major | `P_LOW`, `NO_SPEECH_HIGH` have no values | A11, A19 | Values moot if D5 = A |
| S6-#6 | Major | Hidden rule not computable; chars per second undefined | A18, A11 | Predicate moot if D4 = A; chars-per-second definition kept |
| S6-#7 | Major | Streaming promise unclear | A16 | D3; the proposed sentence must not be added if D3 = A |
| S6-#8 | Major | Two schemas; `add_ref` callers unnamed | A22 | Ref callers moot under S8 F2 |
| S6-#9 | Major | Two "Engine"s; `in_flight()` undefined | A29, A28 | |
| S6-#10 | Major | UI states omit `queued` | A25 | |
| S6-#11 | Major | "Transcribe again" and "Try again" missing in plan | A26 | Specifying "Transcribe again" rejected by S8 (F10): remove it |
| S6-#12 | Major | `failed` status never handled outside the row | A7 | Release 1 does not store `failed` (S8 F11) |
| S6-#13 | Major | Backfill restart vs on-click rule | Moot if D6 = A; A54 | "Pauses" wording kept in A54 |
| S6-#14 | Major | FTS index mechanism unexplained | Moot if D6 = A | Input for the release 2 draft |
| S6-#15 | Major | Cross-script search covers only listed terms | Moot if D6 = A; A11 | Term list goes to the release 2 draft |
| S6-#16 | Major | "Behaviour unchanged" for ffmpeg not supported | A30 | |
| S6-#17 | Major | Multi-account naming undefined | A29 | |
| S6-#18 | Major | "Last 20 jobs" has no storage | A24 | Storage rejected by S8 (F19): drop the list |
| S6-#19 | Major | Alt L contradicts probe numbers | A42 | |
| S6-#20 | Major | Probe metrics undefined | A1 | |
| S6-#21 | Major | Fallback test not measurable | A19 | Release-1 trigger moot if D5 = A |
| S6-#22 | Major | "The user" vs "the author" | A29 | |
| S6-#23 | Major | No dictation performance goal | Moot if D6 = A | Input for the release 3 draft |
| S6-#24 | Major | Database created for users who never used the feature | A44 | |
| S6-#25 | Major | Pin ordering dependency unwritten | A38 | `available = false` replaced by empty pin list (S8 F16) |
| S6-n1 | Nit | `ATTACHMENT_LATER`, AI switch, permit, MCP undefined | A50 | |
| S6-n2 | Nit | `IRONTEAMS_MCP` vs `mcp` vs `server` features | A50 | D9 |
| S6-n3 | Nit | AMS object id and `UiHandle` undefined | A50 | |
| S6-n4 | Nit | kv, data dir, `kelma-media:`, EGM.md undefined | A50 | |
| S6-n5 | Nit | Clear cache vs Clear media cache | A51 | |
| S6-n6 | Nit | "Settings" also means Whisper parameters | A50 | |
| S6-n7 | Nit | VAD and "silence check" not linked | A50 | |
| S6-n8 | Nit | `key` undefined | A50 | |
| S6-n9 | Nit | Three names for the object id | A32 | |
| S6-n10 | Nit | §12 omits `speed.rs`, `summary.rs`; feature gates | A8 | |
| S6-n11 | Nit | Item 32 vs §8 field lists | A9 | `hidden` part moot if D4 = A |
| S6-n12 | Nit | Cancelled and queued job state | A25 | |
| S6-n13 | Nit | Hedged decisions | A35, A5 | |
| S6-n14 | Nit | Backfill estimate has no formula | Moot if D6 = A | Same as S7-N18 |
| S6-n15 | Nit | Coverage line unit | Moot if D6 = A | Input for the release 2 draft |
| S6-n16 | Nit | Arabic examples without gloss | A50 | |
| S6-n17 | Nit | Alt Y rejected or deferred | A48 | |
| S6-n18 | Nit | "Nothing is built locally" has no reason | A55 | |
| S6-n19 | Nit | `whisper-cli.yml` listed but not merged | A57 | |
| S6-n20 | Nit | Verification coverage gaps | A37 | CUJ 5/6 checks moot if D6 = A |
| S6-n21 | Nit | 870 MB vs 875 MB | A52 | |

### Stage 7 (critic)

| Raw id | Severity | Finding | Maps to | Note |
| --- | --- | --- | --- | --- |
| S7-B1 | Blocker | Shipped settings never rated | A1 | D8; beam-vs-greedy alternative replaced by a citation (S8 F20) |
| S7-B2 | Blocker | Privacy claim contradicts MCP | A2 | |
| S7-B3 | Blocker | Alternatives rejected "by author" | A3 | Alt I part depends on D1 |
| S7-M1 | Major | Audio-context formula exceeds 1500 | A20 | |
| S7-M2 | Major | Transcripts outlive sender-deleted messages | A21 | Upsert and edit hooks rejected by S8 (F1) |
| S7-M3 | Major | Hiding rule not buildable from output | A18, A17 | Both repairs moot if D4 = A; timestamp check kept |
| S7-M4 | Major | No timeout, queue order or stderr handling | A25 | `InFlight` part rejected by S8 (F12); one deadline (F13); dictation order moot if D6 = A |
| S7-M5 | Major | Whisper during a call; wrong check | A28 | Refuse-by-default rejected by S8 (F9) |
| S7-M6 | Major | GPU decision rests on 3 messages | A14 | Moot if D1 = A except line 50-51 wording |
| S7-M7 | Major | GPU fallback and runtime libraries unspecified | A14, A33 | Reduced to static libstdc++ and `/MT` if D1 = A |
| S7-M8 | Major | macOS untestable claim; no signing | A15 | Moot if D2 = A |
| S7-M9 | Major | Verdict has no "too slow"; scaling model untested | A4, A43 | Pre-download "too slow" and physical-core detection rejected by S8 (F7); instruction-set check kept |
| S7-M10 | Major | Teams transcript never checked | A13 | D7 |
| S7-M11 | Major | Backfill covers only the local cache | A45 | Wording kept; paging, retry and cache bypass moot if D6 = A |
| S7-M12 | Major | No Risks section | A46 | Table reduced to a short list (S8 F18) |
| S7-M13 | Major | Failure paths missing from journeys | A47, A4 | |
| S7-M14 | Major | Alt Y not a rejection; inline decisions | A48 | Four new entries reduced to inline sentences (S8 F18) |
| S7-M15 | Major | Figures without a source | A43, A4, A42 | Peak-memory measurement rejected by S8 (F7) |
| S7-M16 | Major | Latency goals lack percentile; units mixed | A42 | |
| S7-M17 | Major | Untested claims stated as fact | A43 | |
| S7-M18 | Major | "Nothing changes" and kill switch overstated | A44 | |
| S7-M19 | Major | Fallback and threshold triggers not measurable | A19, A11 | Thresholds moot if D5 = A; the measurable rule is kept |
| S7-N1 | Nit | Build counts disagree | A14, A37 | |
| S7-N2 | Nit | "Stops" vs "pauses" | A54 | |
| S7-N3 | Nit | Heading nesting and rules | A53 | |
| S7-N4 | Nit | "Components" mixes behaviours; two Engines; user | A53, A29 | |
| S7-N5 | Nit | Bullet style, links, release labels | A53 | |
| S7-N6 | Nit | `object_key` visibility, local key, forwarded objects | A32, A26, A22 | Local re-key rejected by S8 (F15); several rows per object rejected by S8 (F2) |
| S7-N7 | Nit | `fold` is `pub(crate)`; fragments dropped | Moot if D6 = A | Input for the release 2 draft |
| S7-N8 | Nit | Host allowlist breaks on CDN change | A30 | Taken as written (S8 F17) |
| S7-N9 | Nit | Resume details unstated | A30 | |
| S7-N10 | Nit | MCP for missing, newer or failed transcripts | A7, A44, A23 | Newer-version case moot once the read-only path is dropped (S8 F16) |
| S7-N11 | Nit | `whisper-cli` rejection ignores `setvbuf` patch | A16 | D3 |
| S7-N12 | Nit | Dictation cursor offset | Moot if D6 = A | Input for the release 3 draft |
| S7-N13 | Nit | One-time notice for existing MCP users | A31 | Notice rejected by S8 (F14); string change kept |
| S7-N14 | Nit | Egyptian-Arabic fine-tunes not considered | A56 | |
| S7-N15 | Nit | Spelling and size inconsistencies | A52 | |
| S7-N16 | Nit | Process narration and vague wording | A55 | |
| S7-N17 | Nit | Alt M and Alt T need tightening | A56 | |
| S7-N18 | Nit | Backfill example number | Moot if D6 = A | Same as S6-n14 |

### Stage 8 (intermediate zoom-out)

| Raw id | Severity | Finding | Maps to | Note |
| --- | --- | --- | --- | --- |
| S8-F1 | Major | S5 M8's sweep deletes every transcript after Clear cache | A21 | Default resolution for deletion |
| S8-F2 | Major | Ref-counting unnecessary once the store is authoritative | A22 | |
| S8-F3 | Major | Hiding kept alive against S5 M3(a) | A18, A17 | Default of D4 |
| S8-F4 | Major | Thresholds and fallback test removed by S5 M4 | A19, A11 | Default of D5 |
| S8-F5 | Major | Release 2/3 detail belongs in separate drafts | A45 | Default of D6 |
| S8-F6 | Major | GPU and macOS detail moot under S5 M2 | A14, A15 | Defaults of D1 and D2 |
| S8-F7 | Major | Stage-1 verdict keeps growing | A4 | |
| S8-F8 | Major | C1 vs streaming-only-over-30 s; helper vs `whisper-cli` | A16 | Basis of D3 |
| S8-F9 | Major | Refuse-during-calls works against the root problem | A28 | |
| S8-F10 | Nit | "Transcribe again" not needed | A26 | |
| S8-F11 | Nit | `failed` need not be stored in release 1 | A7 | |
| S8-F12 | Nit | Do not add speech work to `InFlight` | A25 | |
| S8-F13 | Nit | Two timeout mechanisms for one failure | A25 | |
| S8-F14 | Nit | One-time MCP notice not needed | A31 | |
| S8-F15 | Nit | Re-keying local transcripts not needed | A26 | |
| S8-F16 | Nit | Fixes built on mechanisms S5 removes | A38, A44, A7, A23 | |
| S8-F17 | Nit | Drop the host allowlist | A30 | |
| S8-F18 | Nit | Keep document-growth fixes small | A46, A48, A50 | |
| S8-F19 | Nit | No storage for "last 20 jobs" | A24 | |
| S8-F20 | Nit | B1 as one release gate; take the 1500 cap | A1, A20 | Basis of D8 |

### Stage 9 (implementation readiness)

| Raw id | Severity | Finding | Maps to | Note |
| --- | --- | --- | --- | --- |
| S9-B1 | Blocker | Dependencies undeclared; non-existent crates | A5, A14 | RAM-probe crates moot under A4; rusqlite `functions` moot if D6 = A; GPU detection moot if D1 = A |
| S9-B2 | Blocker | `VoiceCmd::Play` missing; `play-from` has no `url` | A6 | |
| S9-B3 | Blocker | Gateway cannot reach the transcripts file | A7 | D9 |
| S9-B4 | Blocker | `SpeechCmd` split; slice 2 uses a slice-5 type | A8 | |
| S9-B5 | Blocker | New fields break struct literals | A9 | `hidden` part moot if D4 = A |
| S9-B6 | Blocker | Helper packaging and install unspecified | A10 | Vulkan DLL part moot if D1 = A |
| S9-B7 | Blocker | Constants depend on private data | A11 | Thresholds moot if D5 = A; `TERMS` moot if D6 = A |
| S9-B8 | Blocker | Settings search registration in the wrong file | A12 | |
| S9-B9 | Blocker | "Download anyway" contradicts earlier sections | A4 | |
| S9-M1 | Major | Generic downloader underspecified | A30 | |
| S9-M2 | Major | `Engine::in_flight()` wrong call check | A28 | |
| S9-M3 | Major | Transcribe lacks ids; queue rules missing | A25, A26 | Ids not needed once the schema is keyed by object id (S8 F2) |
| S9-M4 | Major | Streaming text lost on row rebuild | A27 | |
| S9-M5 | Major | Speed-test choice and timings have no store | A24 | Ring of 20 timings rejected by S8 (F19) |
| S9-M6 | Major | Deletion and lifecycle rules incomplete | A21, A23 | Ref scoping moot under S8 F2 |
| S9-M7 | Major | AI-access warning in another file | A31 | D9 |
| S9-M8 | Major | `object_id` vs `object_key` | A32 | |
| S9-M9 | Major | Helper workflow and build details; `glslc` on ubuntu-22.04 | A33, A14, A15 | `glslc` unverified for 22.04 (probe built Vulkan on ubuntu-24.04 only); moot if D1 = A |
| S9-M10 | Major | Separate VAD loses original timestamps | A17 | |
| S9-M11 | Major | Pre-release claim not true | A34 | |
| S9-M12 | Major | `stt` types and constants left open | A35, A30, A38 | `ALLOWED_HOSTS` removed (S8 F17); `Device`/`GpuDevice` moot if D1 = A |
| S9-M13 | Major | Hidden rule not implementable | A18 | D4 |
| S9-M14 | Major | Architecture test does not check crate deps | A36 | |
| S9-M15 | Major | Verification describes CI coverage that does not exist | A37 | Release 2/3 checks and dictation cursor moot if D6 = A |
| S9-M16 | Major | Release 2 search and backfill do not fit find code | Moot if D6 = A | Input for the release 2 draft |
| S9-M17 | Major | Voice-row UI not buildable in Slint | A39 | Row-menu part moot under S8 F10 |
| S9-M18 | Major | Speed thresholds overlap and contradict goal | A4 | |
| S9-M19 | Major | Slices not each testable; duplicate row | A38 | |
| S9-M20 | Major | Streaming check clip cannot show streaming | A16 | D3 |
| S9-M21 | Major | Verification step 4 not measurable | A19, A42 | Step 4 becomes the later rule if D5 = A |
| S9-M22 | Major | Two transcript schemas | A22 | |
| S9-M23 | Major | Fingerprint hashes only segment count | A40 | |
| S9-M24 | Major | EGM contracts not all listed | A41 | |
| S9-N1 | Nit | `FetchContent` wording repeats commit | A59 | |
| S9-N2 | Nit | "About 300 lines" | A59 | |
| S9-N3 | Nit | Item 5 "(Not merged)" in file list | A57 | |
| S9-N4 | Nit | Signature wraps awkwardly | A59 | |
| S9-N5 | Nit | "It uses" has no antecedent | A59 | |
| S9-N6 | Nit | "licence-clean"; asset feature gate | A59, A35 | |
| S9-N7 | Nit | "Test binary or script" undecided | A35 | |
| S9-N8 | Nit | "Shared by several conversations" imprecise | A22 | |
| S9-N9 | Nit | "CI only, never locally" repeated | A59 | |
| S9-N10 | Nit | Item 32 omits `hidden`, `stt-label` | A9 | |
| S9-N11 | Nit | "Each is one line" | A59 | |
| S9-N12 | Nit | "With the same paging" | A59 | |
| S9-N13 | Nit | Hidden tuple element | A59 | |
| S9-N14 | Nit | "Final version of this draft" | A59 | |
| S9-N15 | Nit | "The probe's 30 terms" unsupported | A11 | Moot if D6 = A |
| S9-N16 | Nit | "Copied" vs "app calls it" | A32 | |
| S9-N17 | Nit | Deletion order vs early return | A21 | |
| S9-N18 | Nit | Reuse `composer.rs::splice` | Moot if D6 = A | Input for the release 3 draft |
| S9-N19 | Nit | Name the nav icon | A12 | |
| S9-N20 | Nit | `mic.svg` for find voice hit | Moot if D6 = A | Input for the release 2 draft |
| S9-N21 | Nit | Name exact doc files for the marker | A41 | |
| S9-N22 | Nit | `ui/EGM.md:37` should mention `voice_transcript` | A41 | |
| S9-N23 | Nit | Refs deleted by `message_id` alone | A22 | Moot once refs are removed (S8 F2) |
| S9-N24 | Nit | `lib.rs` re-exports omit `speed`, `summary` | A8 | |
| S9-N25 | Nit | Exact `stt` dependency line for mcp | A5 | |

## 5. Failed reviewers

None. All stages ran (5, 6, 7, 8 and 9), and every reviewer in each stage completed.
