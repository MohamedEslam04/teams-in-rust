# Comprehension Report: speech-to-text.md

Stage 6 (Comprehension Test) of the EGM review of
[docs/designs/speech-to-text.md](../designs/speech-to-text.md). Reviewer: `egm-comprehension`,
with no context files and no document standard. FeatureRange is lines 1..810, DetailedRange is
lines 811..1473.

## Paraphrase of the FeatureRange (lines 1..810)

**What this proposes.** IronTeams is, as far as I can infer, a desktop client for Microsoft Teams.
The document never says so. It gets on-device speech-to-text for Teams voice messages, using
OpenAI's Whisper model (`large-v3-turbo`, 8-bit) run through whisper.cpp. Nothing goes to a cloud
service. In Settings the user first sees a verdict, produced by a cheap spec check (CPU, RAM,
disk), on whether the machine can cope. The user then downloads a small helper program plus the
model and a silence-detection model (about 870 MB in total). After the download a timed run on a
bundled clip replaces the estimate with a measured seconds-per-30-second-message figure.

In release 1 the user clicks "Transcribe" under a voice message. The app decodes and resamples
the audio and pipes it to a separate C++ helper process. The helper streams JSON lines, one per
recognized segment, back to the app. The app drops likely-invented text, marks low-confidence
segments, shows the text under the message with a fixed "automatic, may be wrong" label, and
stores it in a per-account SQLite file. AI tools can read the stored text through the MCP
server's `read_attachment(kind=voice)`, only in conversations where the "AI may open attachments"
switch is on. The MCP server never runs Whisper.

Release 2 adds search over transcripts and a user-started "Transcribe older voice messages"
backfill. Release 3 adds dictation into the composer. Transcription only ever runs on a click or
on the backfill button. The main constraint is that the wait after a click stays short. The
target is 4 s for a message up to 6 s and 16 s for a 30 s message, on the author's i5-12450HX.

**How the existing system works, per this document.** Chat voice messages are `.m4a` files at
44.1 kHz. They are fetched into a media cache by `voice_bytes`, decoded by `voice::decode`, and
played by a `VoicePlayer` row. The app already downloads ffmpeg with a private downloader in
`ffmpeg_tool.rs`. The message store is per account, and it has full-text search with a `fold`
normalizer. A separate MCP server process (`--mcp-serve`) already serves `read_chat` and
`read_attachment`. For voice it returns a "later" stub, `ATTACHMENT_LATER`. The document describes
this existing system only through code identifiers, not in prose.

## Paraphrase of the DetailedRange (lines 811..1473)

**What this proposes.** The work is split into 12 slices, each one pull request into `dev` that
CI alone checks. Slices 1–9 are release 1, slices 10–11 are release 2, and slice 12 is release 3.
Slice 1 adds the C++ helper (CMake, `main.cpp`) and a GitHub workflow that builds six helper
variants and publishes them as a pre-release with a `pins.txt`. Slice 2 adds a generic pinned
downloader (HTTPS only, allowlisted redirects, resume, streaming SHA-256), and ffmpeg is moved
onto it. Slices 3 and 4 add the `stt` crate: pins, resampler, job runner, uncertainty rules,
speed-test tables and the transcripts database. The database is changed from the Technical Plan
so that `transcript_ref` rows let several messages share one transcript. Slice 5 adds the
Settings "Speech to text" page and its install and speed-test backend.

Slice 6 wires the Transcribe button, streaming, stored transcripts, row rendering, playback from
an offset and deletion hooks. Slice 7 gives the MCP server a read-only view of the transcripts
file through a `Gateway::voice`. Slice 8 covers diagnostics and docs. Slice 9 fills the real
helper pins after the helper release exists. Slices 10–11 add the folded FTS index, merged search
hits, a coverage line and the backfill state machine. Slice 12 adds the dictation button and
commands. The Verification Plan relies on CI plus a manual acceptance run on the author's
machine, and it covers release 1 only.

**How the existing system works, per this document.** The app has a `backend` engine with a
command enum (`Cmd`), a `UiHandle` that pushes state to Slint UI stores, and a `kv` store. It has
per-account `session::Paths` file naming, a settings page chain, row fingerprints for redraw, and
`store` search code that reads a `kelma-media:` marker in `content_html`. The MCP crate has a
`Gateway` with a permit check and an access log. An `architecture_tests.rs` file enforces crate
dependency rules. All of it is named by file and function only.

## Findings

### Blockers

**1. The download gate is stated three different ways.**

- Lines 283–286 (Technical Plan section 3, stage 1): "Will not work" covers no AVX2, under 3 GB
  free RAM, or not enough disk. Lines 770–771 (NFR) say stage 1 "refuses" machines under 3 GB.
- Lines 821–824 (Detailed Plan): only AVX2 and disk block the download. "A low-RAM or 'slow'
  verdict shows a warning and still allows the download", under the name "Download anyway".
- The Technical Plan verdict has two values. `speed.rs` (line 1027) has three: usable, slow, too
  slow. It is not said which of these gate the download.
- Slice 5's `speech-can-download` (line 1134) is a single boolean and cannot express "warn but
  allow".
- A first-time reader cannot tell whether 2 GB of RAM blocks the download.

Fix: add one table in section 3 with columns Condition, Verdict, Download allowed?, Warning text.
Rows: no AVX2, disk short, RAM under 3 GB, estimate over 15 s, estimate over 40 s. Then change
lines 285/771 and line 1134 to match (`speech-can-download` plus `speech-warning`).

### Major

**2. "Fast enough" before the download is not what stage 1 does (lines 12–13, 71–73, 277–286).**

- The Overview says a short check tells the user whether the computer is fast enough. Stage 1
  only reads cores, RAM and disk and then scales the probe's number. Real speed is measured only
  in stage 2, after the 874 MB download.
- The scaling rule is not given, so a reader cannot reproduce "estimate, scaled from 15 s on 12
  cores". The probe also showed that 12 threads is slower than 8.

Fix: line 12 should read "a short check estimates, from the CPU, RAM and disk, whether the
computer is likely fast enough; the real speed is measured after the download". Add the formula
to line 285, or say the estimate is a fixed 15 s × (12 / logical cores).

**3. Stage 1 GPU detection is described and never planned (lines 281–282 vs 1098–1103).**
"Uses OS facilities only" does not say which ones, and the verdict does not use the result. Slice
5's machine facts list no GPU item. Fix: either delete the GPU bullet from stage 1 or name the
facility and the slice file that reads it.

**4. The author's own machine gets "slow" under the verdict table (lines 61–63, 1027).** The goal
is 16 s for 30 s, and the probe median is 15.4 s. The table says "15 s or less" is usable and
"15–40" is slow, so the boundary value 15 sits in two bands. Fix: "usable: under 16 s per 30 s;
slow: 16 to 40 s; too slow: over 40 s". Or state that the author's machine is expected to show
"slow".

**5. `P_LOW` and `NO_SPEECH_HIGH` have no values anywhere (lines 340–341, 1014), and the document
contradicts itself about where they come from.**

- Line 108 says the probe measured confidence per message, not per segment.
- Lines 108–109 and 340–341 then say the segment thresholds "start from the probe data". There is
  no per-segment probe data.

Fix: give the initial numbers, or say "initial values are guesses, set in slice 3, and are tuned
in the release-1 check". Delete "start from the probe data".

**6. The "hidden segment" rule cannot be computed from the stated inputs (lines 343–345, 1016).**

- "Has no detected speech under it" needs per-segment VAD overlap.
- The helper outputs only `no_speech` per segment and `speech_ms` for the whole message.
  `mark(segments, speech_ms)` receives only the whole-message value.
- "25 characters per second of speech" (line 338) does not say which duration is used (segment
  `t1-t0`, or the whole-message `speech_ms`).

Fix: define "no detected speech under it" as an exact predicate, for example
`no_speech > NO_SPEECH_HIGH`. Define chars-per-second as `chars / ((t1_ms − t0_ms)/1000)`.

**7. "Segments as they are produced" is not explained, so the streaming promise is unclear
(lines 64–65, 327–328, 536–546, 1459–1461).**

- The document says only that the first 30-second window shows early. It never says that
  segments for audio under 30 s arrive together, at the end. A reader will assume text trickles
  in on a 6 s message.
- The CI streaming test uses a clip of "about 30 s" (line 1030) and asserts time-to-first-segment
  is less than total. With one window that may fail.

Fix: add the sentence "Whisper decodes in 30-second windows and the helper emits a window's
segments together; streaming therefore helps only messages over 30 s". Make the bundled clip or
the CI test clip longer than 30 s.

**8. The Technical Plan's schema and the Detailed Plan's schema disagree (lines 363–372 vs
1054–1057, 825–826).**

- Section 7, "Schema, version 1", puts `conversation_id` and `message_id` in `transcript`.
  Slice 4 moves them to `transcript_ref` and keeps `user_version = 1`.
- "One transcript shared by several conversations" (line 825) appears only in the Detailed Plan.
  The Technical Plan never says a voice message can be shared by several conversations or how
  that happens.
- `add_ref` and `all_refs` (lines 1068–1069) have no stated caller. When a second message points
  at an already-transcribed object, nothing says who creates its reference. `voice_rows` reads by
  object key and would show the transcript without a reference.

Fix: update the section 7 schema to the `transcript_ref` form and add one sentence on how a voice
file is shared (forwarded messages). Name the callers of `add_ref` and `all_refs` in slices 6 and
11.

**9. The two "Engine" things have the same name (line 326 vs lines 461, 996, 1326).**

- `stt` "Engine" is the job runner.
- `Engine::in_flight()` at line 326 and "Engine module" in the Detailed Plan headings (for
  example lines 1089, 1154, 1173) refer to the app backend.
- `in_flight()` is never defined. A reader cannot tell what it counts: a call, a voice
  recording, or any background job.

Fix: rename the stt one to `JobRunner` in prose, or write "app backend Engine
(`crates/ironteams/src/backend`)". Add one line: "`Engine::in_flight()` is true while a call or a
voice recording is active".

**10. The UI states omit "queued" (lines 389–392, 395–397, 322–323).** A second click queues
behind a running job, but `stt-state` has no `queued` value. The row would look idle or running.
Fix: add `queued` to the state list with its look ("Waiting…", with Cancel).

**11. "Transcribe again" and "Try again" are specified in the Technical Plan but not in the
Detailed Plan (lines 398–400, 1194–1205, 1211).** Item 33 lists the Transcribe button, the
progress bar and Cancel, but not the row-menu "Transcribe again" item or the "Try again" button.
The "row's menu" is never defined. Fix: add both to item 33. State which menu this is.

**12. The `failed` transcript status is stored but never handled outside the row (lines 367–368,
415–419, 1270).** MCP section 9 covers `done`, `no_speech` and "no row". A `failed` row gets no
wording, and the access-log outcomes (line 1270) leave it out too. Fix: add "`failed`: return the
same text as not transcribed yet, plus 'the last attempt failed'", and add `failed` to the log
outcomes. Also state whether a click failure is stored, since the backfill uses `failures >= 2`.

**13. Backfill "continues after a restart" can violate the on-click rule (lines 25–26, 86,
440–441, 1411–1415).**

- It is unclear whether it restarts by itself at app launch (which contradicts "never transcribes
  on its own") or the user presses Start again and it resumes from the stored position.
- Line 86 says it "stops during calls". Lines 440 and 1413 say it pauses and resumes.

Fix: "After a restart the backfill stays paused until the user presses Start; it then continues
from the stored position". Use "pauses" at line 86.

**14. The FTS index mechanism is unexplained (lines 427–432, 1371, 1378).**

- Slice 10 builds the folded body in Rust (`fold`, `strip_al`, `TERMS`, `index_body`). Slice
  10's "insert and delete triggers" are SQL.
- A SQL trigger cannot call that Rust code. Either a SQL function is registered or Rust writes
  the body directly.
- A version 1 to version 2 migration must also index the rows that already exist, and that is not
  mentioned.
- It is not said whether hidden or low-confidence segments are indexed. Hidden segments are
  likely hallucinations.

Fix: say "Rust writes the folded body into `segment_fts` in `put`; no triggers; migration 1→2
reindexes existing segments; hidden segments are not indexed".

**15. The cross-script search covers only listed terms (lines 81–83, 157–163, 430–432, 1369).**

- The Goal reads as general cross-spelling matching. It is only a lookup table seeded with "the
  probe's 30 terms". The probe has 30 messages (line 42) and 9 English terms (line 610), so "30
  terms" is ambiguous.

Fix: write "a hand-kept list of N English software terms with their Arabic spellings; a term not
in the list matches only its own spelling", and say N.

**16. The "Behaviour is unchanged apart from resume" claim for ffmpeg is not supported (lines
258–268, 914–921).**

- The downloader adds redirect following (line 260), a free-space check, a mandatory `sha256` and
  `bytes`, and an allowlist. The text implies the old code did none of these.
- It is not said whether the ffmpeg download is currently pinned. If it is not, "unchanged" is
  false and the source of the pin is missing.

Fix: state the current ffmpeg behaviour in one sentence. State where the ffmpeg pin comes from,
or make `sha256` optional for it.

**17. The multi-account file naming depends on concepts the document never defines (lines
353–360).** "Account labelled `default`", `<label>`, `<tenant>`, "guest tenants" and "the
account's message store" appear with no definition. Fix: add "IronTeams can hold several
signed-in accounts; each has a label (`default` for the first), and a guest tenant is an extra
sign-in to another organization", or link the doc that says so.

**18. Source of the timing figures in `speech.txt` (lines 478–479, 363–372).** "The last 20
jobs: audio length, wait, real-time factor" has no storage. The schema has no wait or wall-time
column, and cancelled and failed jobs are not stored. Fix: add `wall_ms` to `transcript`, or add
a small in-memory or kv ring buffer, and name it in slice 8.

**19. Alternative L contradicts the probe numbers (lines 49–51, 61–63, 620–622).** It says q5_0
is "1.5× the audio length, against about 1×" for q8_0. The other lines say q8_0 takes 15.4 s for
30 s, which is about 0.5×. Fix: correct the "against" figure, or say how the ratio is measured.

**20. The probe's measurements are not defined for a cold reader (lines 44–52, 108).**

- "About 92% correct" is a human rating of what?
- "Differ by 41%" is against which reference? The reference is the q8_0 output itself.
- "ρ = −0.67" is a correlation of what with what (mean confidence with error rate, Spearman or
  Pearson)?
- "9 s for a typical message" is a wait, not a length. Line 31 gives the average message as 30 s,
  which at 15 s per 30 s gives 15 s, not 9.

Fix: add one line per metric defining it, and replace "typical" with a duration.

**21. The "random segment marks" fallback test is not measurable (lines 108–110, 347–349,
1467–1468).** "Fall on correct text as often as on wrong text" has no pass/fail line. Fix: "On 10
messages, count marked segments that are actually wrong; if fewer than half are wrong, switch to
the per-message warning".

**22. "The user" and "the author" are used as two different people but may be one (lines 57, 96,
104, 497, 509, 523).** Non-Goals say "Rejected by the user". The Alternatives say "Rejected by
author". The probe uses "the user's" messages and laptop. The document never says whether this is
a personal-use feature or a product for all IronTeams users, so the Goals (4 s and 16 s on one
laptop) could be read as a spec for everybody. Fix: add a line under Overview: "'The user' means
the product owner, who is also the author, and the test machine is theirs. Other users' machines
are covered by the speed check and verdict."

**23. A dictation performance goal is missing (lines 87–88, 453–454).** A 60 s dictation takes
about 30 s to appear, and nothing says that is acceptable. It is also not stated whether a
dictation job waits behind the backfill or other queued jobs (lines 1412, 1436). Fix: add a goal
(for example 30 s of speech inserted within 16 s), and say that dictation queues ahead of the
backfill.

**24. Real-DB creation versus "nothing changes" (lines 780, 1170–1179).** Slice 6 opens `open_rw`
once per account and has `voice_rows` read transcripts on every chat open. That creates a
transcripts file for users who never opened the feature, which contradicts the NFR. Fix: "The
file is created on the first write; `voice_rows` treats a missing file as no transcripts".

**25. The release 1 pins have an ordering dependency that is not written (lines 1354–1358, 255,
977–984).** Slice 9 needs the slice-1 workflow to be run by hand (`workflow_dispatch`) and the tag
published first. Until then the pin table has no helper entries, and `available(target)`
behaviour is not stated. Slices 5–6 cannot be tested for real downloads before slice 9. The
model's Hugging Face repository name is also missing (lines 255, 977). Fix: add "Run
`whisper-helper.yml` for tag `whisper-helper-v1.9.6-1` after slice 1; slices 3–8 ship with
`available = false`; slice 9 flips it". Give the repo id.

### Minor and nits

- **Line 36 `ATTACHMENT_LATER`, line 78 "AI may open attachments", line 1259 "permit", line 19
  "MCP".** All are used without a definition. Fix: add "MCP (Model Context Protocol): the
  interface through which AI apps such as Claude read the conversations the user shared; the
  switch is a per-conversation setting in the AI access dialog; `ATTACHMENT_LATER` is the current
  'not yet supported' reply; 'permit' is the check that this switch is on".
- **Lines 111–112 (`IRONTEAMS_MCP=1`, `mcp` feature) versus line 1252 (`server` feature of the mcp
  crate).** The Open Question does not say what "build with the mcp feature" is, and it reads as
  two different feature names. Fix: define both once, or add "this reaches the author only if the
  release build includes the `mcp` feature and the user sets `IRONTEAMS_MCP=1`".
- **"AMS object id" (lines 202, 354, 1261) and `UiHandle` (line 192).** Undefined. Fix: "AMS
  (Teams' media service): the id in a voice message's media URL, the same key the media cache
  uses". Define UiHandle as "the object the backend uses to push state to the UI".
- **"kv" (line 1109), "data dir" (many), "`kelma-media:` marker" (line 1403) and "EGM.md" (lines
  858, 956, 1296, 1328).** Undefined. Fix: one glossary line each, for example "EGM.md: the
  contract file kept beside code in this repository".
- **"Clear cache" versus "Clear media cache" (line 376).** Two different buttons are named and
  not described. Fix: say what each deletes.
- **Line 54 "Settings." and section 5 "Settings".** In the probe list and in section 5 these mean
  Whisper parameters, but the Overview uses "Settings" for the app's Settings page. Fix: call them
  "Whisper parameters".
- **VAD (lines 196, 212 vs 53).** "Silence check" and "VAD / Silero" are the same step but are
  never linked. Fix: "silence check (voice activity detection, VAD, using the Silero model)" at
  line 53.
- **`key` (lines 301, 1158–1165, 1204).** It is not defined. Fix: state `key = object_key(url)`
  once.
- **Object id naming (lines 354, 1278 vs 1179).** `object_key`, `object_id` and "AMS object id"
  are three names for one thing. Fix: pick one.
- **Section 12 omits `speed.rs` and `summary.rs` (lines 456–470 vs 1019, 1312).** Section 12's
  list does not contain them, and the feature gating for `pins`, `audio` and `rules` is unstated.
  Fix: add both to the list, and give the feature table.
- **Item 32 versus section 8 (lines 389–392 vs 1190–1191).** `segments` has `hidden` in one and
  `TranscriptPart { text, low, t0-ms }` in the other. `stt-label` is dropped. State the final
  field list once. If the label is constant, remove `stt-label`.
- **Technical Plan versus Detailed Plan on cancelled and queued jobs.** Nothing says whether a
  cancelled job leaves a row or any state.
- **Hedged decisions (lines 929–930, 949, 1103).** "If present", "whichever the workspace already
  has" and "thiserror or anyhow" leave choices open for the implementer. Fix: pick one.
- **Backfill estimate (lines 443–444).** "About 340 messages, about 85 minutes" has no formula.
  Say it is message count × the measured seconds per message.
- **Coverage line unit (lines 434–435, 1401–1402).** "Messages" and "voice messages" may differ
  from voice clips (`split_voice` returns several). Define N and M as clips or messages. Say how
  failed or expired messages are counted: N may never reach M.
- **Arabic examples without gloss (lines 38–39, 160, 339).** Add English glosses, for example
  "send me the PR on the branch".
- **Lines 296 and 750–753 (Alternative Y).** "Not enough on its own" does not say whether it is
  rejected or deferred.
- **Line 813 "nothing is built locally".** The reason is not given.
- **Lines 890–894.** `whisper-cli.yml` is listed as a file but marked "Not merged". Move it out of
  the target-file list.
- **Verification Plan (lines 1439–1469).** Coverage gaps:
  - It covers release 1 only. CUJ 5 and 6 and CUJ 1's cancel and resume have no check.
  - It does not list the CI job that runs the real model (lines 1459–1461). It names no file, and
    it does not say where the 874 MB model comes from.
  - It does not list `architecture_tests.rs` as a changed file (line 1451).
  - The fixed-label wording is not asserted.
- **Line 36 versus 772 (874,188,075 bytes).** "About 870 MB" (line 12) and "About 875 MB" (line
  772) differ. Use one.

Files read by the reviewer: `agents/comprehension.md` (plugin) and
`docs/designs/speech-to-text.md` (lines 1–1473).
