# Intermediate Zoom Out Report: speech-to-text.md

Stage 8 of the EGM review of [docs/designs/speech-to-text.md](../designs/speech-to-text.md).
Reviewer: `egm-zoom-out` with the zoom-out standard. Inputs:

- the full target (lines 1–1473);
- the four context files;
- the Stage 5, 6 and 7 reports ([zoom_out_report.md](zoom_out_report.md),
  [comprehension_report.md](comprehension_report.md), [critic_report.md](critic_report.md));
- code facts from current `dev` (aa2ea161).

The document was not edited between stages.

**Verdict:** apply Stage 5's scope cuts first, then apply Stage 6 and 7 fixes only where they
survive those cuts. About a third of the Stage 6/7 fixes add detail to features that Stage 5 removes
from release 1, or add new mechanisms where a removal would do. One Stage 5 fix (M8's sweep) would
itself destroy data.

There are no Blockers. Findings F1–F9 are Major and F10–F20 are Nits.

## Major

### F1. Stage 5 M8's "sweep" would delete every transcript after Clear cache

- **Where:** Stage 5 M8; Stage 7 M2 ("Exclude `clear_cache` explicitly"); design line 376.
- **Problem:** M8 proposes a sweep that "drops refs whose message is gone". In dev,
  `Store::clear_cache` runs `DELETE FROM messages` (`crates/store/src/lib.rs:1189-1191`). After the
  user clicks Clear cache, every message is "gone", so the sweep removes every transcript. Line 376
  promises the opposite: transcripts survive Clear cache because they are slow to rebuild. Stage 7
  M2 noticed the clash but answered it with more hooks: one on the upsert `deleted = 1` path and one
  on clip removal at edit time.
- **Recommendation:**
  - Do not sweep on absence. Delete or hide a transcript only on positive evidence: the store row
    exists with `deleted = 1`.
  - Filter at query time (search join and row build), as M8 already proposes.
  - Drop Stage 7 M2's upsert and edit hooks. Rows are only built for messages that exist. MCP
    fetches the message itself from the server.

### F2. Stage 6 #8 and Stage 7 N6 build out ref-counting that Stage 5 M8 makes unnecessary

- **Where:** Stage 6 #8 ("name the callers of `add_ref` and `all_refs`"); Stage 7 N6 ("allow
  several message rows per object"); design lines 825-826, 1054-1056, 1065-1069, 1076, 1233-1239.
- **Problem:** Once the store is authoritative (M8, corrected as in F1), the links between a
  transcript and its messages can be derived from the store. That covers which messages hold an
  object id, and whether they are deleted. The `transcript_ref` table, `add_ref`,
  `drop_refs_for_*`, `all_refs`, the shared-object ref-count test and the six deletion hooks then
  have no job left. Stage 6 asks for more detail on this machinery instead of questioning it.
- **Recommendation:**
  - One `transcript` table keyed by object id, with no `conversation_id`/`message_id` columns.
  - Release 2 search resolves object id to messages through the store, with `deleted = 0`.
  - Delete the ref API and the ref tests.
  - This also settles Stage 5 N1 (two schemas), because only one schema is left.

### F3. Stage 6 #6 and Stage 7 M3 keep hallucination hiding alive against Stage 5 M3(a)

- **Where:** Stage 6 #6 ("define as `no_speech > NO_SPEECH_HIGH`"); Stage 7 M3 (add a VAD-spans
  protocol line, or the same `no_speech` predicate); Stage 5 M3/M4; design lines 344-345, 369,
  371, 390-392, 416, 1016, 1191-1192, 1205, 1293.
- **Problem:** Both repairs keep the hide feature and its five artifacts:
  - the `hidden` column;
  - `hidden_parts`;
  - `hidden-count`;
  - "N unclear parts hidden";
  - the MCP omission rule plus its test.

  The `no_speech` predicate depends on `NO_SPEECH_HIGH`, a per-segment threshold that the probe
  never measured and that Stage 5 M4 defers. The VAD-spans option adds a protocol message.
- **Recommendation:**
  - Take Stage 5 M3(a): hallucination-phrase matches become low-confidence marks, and nothing is
    hidden. Reject both repairs.
  - Keep one item from Stage 7 M3 as a one-line check in slice 1: segment timestamps after VAD map
    back to the original audio. Play-from-`t0` and the release-2 search jump depend on it.

### F4. Stage 6 #5 and #21 and Stage 7 M19 specify thresholds and a fallback test that Stage 5 M4 removes from release 1

- **Where:** design lines 108-110, 334-335, 340, 347-349, 1014, 1467-1468.
- **Problem:**
  - Stage 6 #5 and Stage 7 M19 ask for values and sources for `P_LOW`/`NO_SPEECH_HIGH`.
  - Stage 6 #21 and Stage 7 M19 ask for a pass/fail cut-off for "switch to the per-message
    warning".
  - Under Stage 5 M4 the per-message warning is the release 1 display and the per-segment
    `p`/`no_speech` marks come later. The thresholds do not exist in release 1, and the "fallback"
    becomes the primary display.
- **Recommendation:**
  - Reword lines 108-110 and 347-349 for the M4 order.
  - Give one measurable rule, the one Stage 7 M19 suggests, for when per-segment marks are added
    later.
  - Do not fill in threshold values or a fallback trigger for release 1.

### F5. Stage 6 and 7 add release 2 and 3 detail that Stage 5 N7 moves to separate drafts

- **Where:** design lines 425-454 and 1360-1437; Stage 5 N7.
- **Problem:** Several fixes deepen exactly the scope N7 wants out of this document:
  - Stage 6 #13 (backfill restart semantics), #14 (FTS triggers, 1→2 reindex migration, indexing
    hidden segments), #15 (term-list size), #23 (a dictation latency goal, and a queue position
    for dictation);
  - Stage 6's Verification gap ("CUJ 5 and 6 have no check");
  - Stage 7 M4's "dictation, then click, then backfill" order, M11 (paging server history during
    backfill, retry with backoff, bypassing the media cache) and N12 (dictation cursor anchor,
    length cap).

  Stage 7 M11's server paging alone is a new data-flow component: bulk history fetch across all
  conversations, plus rate limiting.
- **Recommendation:**
  - Record these findings as inputs for the release 2 and 3 drafts. Do not apply them here.
  - Keep three things in this document:
    - one scope line per later release;
    - Stage 7 M11's wording fix ("voice messages on this computer"), as a one-line scope decision;
    - the release-1 hooks that the later releases rely on: the object id key and the schema
      `user_version`.

### F6. GPU and macOS detail added by Stage 6 and 7 is moot under Stage 5 M2

- **Where:**
  - GPU items: Stage 6 #3 (name the stage-1 GPU facility), Stage 7 B3 (re-argue Alt I), M6
    (per-length build choice, GPU start-up measurement), M7 (Vulkan DLL delay-load,
    `SEM_FAILCRITICALERRORS`, `--list-devices` after install) and N1 (build counts).
  - macOS items: Stage 7 M8 (signing, notarization, quarantine, a per-platform kill switch, CI
    real-model runs).
  - Design lines 181-182, 219-223, 231-241, 281-282, 290-292, 593-601, 1006.
- **Problem:**
  - If M2 is taken (CPU only), every GPU item above disappears.
  - Of Stage 7 M7, only the CPU-build baseline is left. Item 1 already partly covers it:
    ubuntu-22.04 floor, no OpenMP, static ggml.
  - Stage 7 M8's macOS work exists only because macOS stays in release 1. In dev, the app's own
    macOS build is an opt-in add-on (`RELEASE_ADD_PLATFORMS`, `.github/workflows/release.yml:243-251`),
    and no tester exists (line 114).
- **Recommendation:**
  - For Stage 6 #3, choose "delete the GPU bullet".
  - Reduce Stage 7 M7 to one line in item 1: static libstdc++ and `/MT`.
  - Follow the release.yml precedent: no macOS helper pins until the macOS add-on has a user. This
    removes the signing, quarantine and kill-switch work.
  - If the author keeps macOS arm64, Stage 7 M8's signing line is the only addition worth keeping.

### F7. The stage-1 verdict keeps growing (Stage 6 #1, #2, #4; Stage 7 M9, M15)

- **Where:** design lines 71-73, 277-286, 770-771, 821-824, 1023-1027, 1098-1103, 1134.
- **Problem:** The fixes stack more mechanism onto an estimate that cannot be accurate before the
  download:
  - Stage 6 #1: a five-row gate table and a new `speech-warning` property.
  - Stage 6 #2: a scaling formula.
  - Stage 7 M9: a pre-download "too slow" verdict, physical-core detection (a new dependency) and a
    threshold table.
  - Stage 7 M15: measuring the helper's peak memory on three operating systems.

  Stage 7 M9 itself shows the core-scaling model is invalid: 12 threads ran 4× slower than 8.
  Stage 5 N3 already drops the RAM probe.
- **Recommendation:** Stage 1 is a gate, not an estimate.
  - "Not supported" for a missing instruction set or not enough disk. Download is blocked.
  - Otherwise "Supported". Add one fixed sentence: "On a 12-thread laptop CPU this takes about 15 s
    per 30-second message; your speed is measured after the download."
  - Only stage 2 uses the usable/slow/too-slow table, with Stage 6 #4's boundary fix.
  - `speech-can-download` stays a boolean.
  - Drop the scaling formula, physical-core detection, the RAM verdict and peak-memory
    measurement. Mark 1.2 GB as an estimate.

### F8. Stage 5 C1 and Stage 6 #7 / Stage 7 N11 pull the custom helper in opposite directions; Stage 5 did not see what the combination implies

- **Where:** Goals lines 64-65; §1 lines 208-210; lines 327-328; Alt E lines 536-546; item 5
  lines 890-894.
- **Problem:**
  - Stage 6 #7 and Stage 7 N11 establish that streaming helps only messages over 30 s: 16 of 151
    in the probe data.
  - Stage 5 C1 instead adds VAD chunking to the helper so that streaming helps every message.
  - If C1 is not taken, and Stage 5 M2 (no `--list-devices`) and M4 (per-message `mean_p` only)
    are, the custom C++ helper is left with one job: early text for about 11% of messages.
  - Pinned `whisper-cli` covers the rest: VAD, `-pp` progress, JSON output with token
    probabilities and kill-to-cancel. The probe workflow `whisper-cli.yml` already builds it, and
    item 5 deletes that workflow.
- **Recommendation:**
  - Decide C1 first.
  - If C1 is rejected, reopen Alt E with that reduced requirement. Either drop goal lines 64-65 for
    release 1 and reuse the probe's `whisper-cli` build, or keep the helper and state plainly that
    it exists for long messages.
  - If C1 is accepted, Stage 6 #7's proposed sentence ("streaming helps only messages over 30 s")
    becomes false and must not be added.
  - Before choosing, check that `whisper-cli` can read audio from stdin. If it cannot, a temporary
    WAV file is the cost.

### F9. Stage 7 M5's "refuse during calls by default" works against the root problem

- **Where:** design lines 32, 322-326; Stage 7 M5.
- **Problem:** The Problem section says a voice message "cannot be done in a meeting". Reading
  voice messages during a call is a main reason for the feature. A default refusal plus a
  "Transcribe anyway" choice adds a dialog and blocks the main use.
- **Recommendation:**
  - Keep the design: run at reduced threads during a call.
  - Take only M5's verification step (a 30 s transcription during a test call, checking for audio
    underruns) and its call check (`calls.in_call()`, which Stage 5 N4 also names).

## Nit

### F10. Stage 6 #11 asks to spell out "Transcribe again", which is not needed

- **Where:** design lines 381-382, 398, 1159 (`Retranscribe`), 1211.
- **Problem:** There is one pinned model and greedy decoding is deterministic. Running a
  transcript again gives the same text unless the model or helper version changes. Stage 5 missed
  this.
- **Recommendation:** Remove "Transcribe again", `Retranscribe` and the row-menu item. "Try
  again" on a failed row sends the plain `Transcribe` command. Reduce "Model changes" to "old
  transcripts are kept as they are".

### F11. Stage 6 #12 and Stage 7 N10 add MCP text and log outcomes for a `failed` status that release 1 does not need to store

- **Where:** design lines 367, 369 (`failures`), 400, 442.
- **Problem:** Only the release-2 backfill uses a failure count.
- **Recommendation:**
  - Release 1 keeps `failed` in memory only (the row shows the error), and stores `done` and
    `no_speech`.
  - MCP then needs no `failed` wording.
  - The backfill draft adds a failure count if it needs one.

### F12. Stage 7 M4 adds speech jobs, downloads and the backfill to `InFlight`

- **Problem:** `InFlight` is "what a switch would cut short"
  (`crates/ironteams/src/backend/inflight.rs:48-58`). It lists work that would be lost, such as
  unsent messages and uploads. Nothing here is lost: a cut job is redone with one click, a
  download resumes from `.part`, and backfill progress is stored.
- **Recommendation:** Kill the helper when `Job` is dropped. Leave `InFlight` alone.

### F13. Stage 7 M4's deadline and Stage 5 C3's stall watchdog are two timeout mechanisms for one failure

- **Recommendation:** Use one overall deadline: audio length × measured speed × 3, plus a
  constant. Do not track a per-line stall timer.
- **Also keep** M4's stderr fix, which is required: set the helper's stderr to null or a log file,
  because an undrained pipe can hang the helper.

### F14. Stage 7 N13's one-time notice for existing MCP users is not needed

- **Problem:** In dev the switch label already reads "Let AI open images, files and voice
  messages" (`crates/ironteams/ui/organisms/ai_access.slint:117`, `:432`). Users who turned it on
  agreed to voice messages.
- **Recommendation:** Item 46 becomes a one-string change to `attachments-warning`
  (`ai_access.slint:120`). Add no notice UI.

### F15. Stage 7 N6's re-keying of local transcripts at upload solves a case nobody needs

- **Problem:** Locally sent clips use the key `local-<client id>` (`voice_messages.rs:652`).
- **Recommendation:** Show no Transcribe button on `local-` rows. The sender knows what they said,
  and the button appears once the message has an AMS URL.

### F16. Stage 7 N10 and Stage 6 #25 build on mechanisms that Stage 5 removes

- Stage 7 N10 specifies MCP behaviour for a newer `user_version`. Stage 5 M7 drops the
  read-only-when-newer path.
- Stage 6 #25 uses `available = false` as the gate for slices 3–8. Stage 5 N7 drops
  `pins::available()`.
- **Recommendation:**
  - Treat an empty helper pin list for a target as "not available".
  - Take Stage 6 #24: the file is created on first write, and a missing file means no transcripts.
    That one rule covers MCP's missing-file case.

### F17. Stage 7 N8 is a simplification and should be taken

- **Problem:** The SHA-256 pin already guarantees integrity, so per-file host allowlists add
  configuration, two tests and breakage when a CDN moves. Hugging Face's Xet hosts are an example.
- **Recommendation:** Follow redirects to any HTTPS host. Remove `allowed_hosts` and
  `ALLOWED_HOSTS` (lines 260-261, 902, 919, 983). Keep N9's re-hash of `.part` on resume.

### F18. Document-growth fixes should stay small

- **Risks table.** Stage 7 M12 asks for a Risks table with Likelihood and Owner columns. In a
  one-person project the Owner column is noise. Use a short list that points to the sections that
  already hold the mitigations.
- **New alternatives.** Stage 7 M14 asks for four new Alternatives entries. Use one rationale
  sentence inline instead. The hide-versus-strike entry disappears under F3.
- **Glossary nits.** Stage 6 has many. Use one Terms block of no more than 8 lines, or links to
  `docs/protocol.md` and the EGM.md contracts, not a definition at each use.

### F19. Stage 6 #18 wants storage for "the last 20 jobs" in `speech.txt`

- **Recommendation:** Drop the per-job list from §13 (line 479). Counts by status plus the
  speed-test result are enough for a diagnostics bundle. If timings are kept, add a single
  `wall_ms` column. Do not add a ring buffer.

### F20. Stage 7 B1 should be one release gate, not a new probe phase

- **Recommendation:**
  - Take the wording fixes.
  - Before slice 6, run the shipped settings once (greedy, sized context, VAD) on the existing 30
    clips with the probe scripts.
  - Do not add a "beam vs greedy" alternative that needs a new speed measurement. Probe lines
    92–96 already give the greedy numbers, so one sentence citing them is enough.
  - Apply Stage 7 M1's `min(1500, …)` cap as written. It is a real defect and costs one
    expression.

## Stage 6/7 fixes to take as written (small or needed)

- **Stage 6:** #9 (rename only; Stage 5 N4 removes `in_flight`), #10, #16, #17, #19, #20, #22,
  #24.
- **Stage 7:** B2, M1, M13 (CUJ 7, and battery pausing listed under Non-Goals), M16, M17, M18, N9.

## Code facts cited (dev aa2ea161)

- `crates/store/src/lib.rs:1189-1191`: `clear_cache` deletes all message rows.
- `crates/ironteams/src/backend/inflight.rs:48-58`: what `InFlight` covers.
- `crates/ironteams/ui/organisms/ai_access.slint:117`, `:120`, `:432`: the switch label already
  names voice messages; the warning mentions only images and files.
- `crates/ironteams/src/backend/voice_messages.rs:141` (`object_key`) and `:652` (`local-` key).
- `.github/workflows/release.yml:243-251`: macOS is an opt-in add-on platform.
