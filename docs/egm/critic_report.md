# Critic Review Report

**Target:** `/data/personal_projects/teams-in-rust/docs/designs/speech-to-text.md` (lines 1-810; the Detailed Implementation Plan at 811-1473 was not reviewed)
**Mode:** uninterrupted, single pass
**Code baseline:** `dev` tree at `/tmp/claude-1000/-data-personal-projects-teams-in-rust/034e34bd-c1e8-4230-8d9e-c2ac672e4ce0/scratchpad/wt-dev`
**Standard:** `feature-spec-standard.md` (design and structural reviewers); style reviewer used no standard.

## Reviewer Status

| Reviewer | Status |
| --- | --- |
| `egm-design` | completed |
| `egm-structural` | completed |
| `egm-style` | completed |

Failed Reviewers: none.

## Totals

3 Blocker, 19 Major, 18 Nit (40 findings after deduplication). Where two reviewers rated the same problem differently, the higher rating is kept unless a note says otherwise. Code names cited by the document (`ATTACHMENT_LATER`, `split_voice`, `VoiceItem`, `row_fingerprint.rs`, `voice_player.slint`, `store/src/fts.rs`, `ffmpeg_tool.rs` redirect refusal, store migration v9) were checked in `dev` and exist. `transcripts_path_for` and `crates/stt` do not exist yet, which is expected for a proposed design.

---

## Blockers

### B1. The settings the design ships were never rated for quality
- **Reviewers:** `egm-design` (Blocker), `egm-style` (Major, items 2, 2a, 6)
- **Lines:** 42-48, 61-63, 104, 176-179, 316-318, 629-630
- **Problem:** The "about 92% correct" rating in `stt_probe_plan.md` (lines 81-85) was given to `large-v3-turbo` q8_0 with beam search, the full 30 s audio context and no VAD. The design ships greedy decoding, an audio context cut to message length, and Silero VAD. The probe's own table (line 96) shows greedy differs from the rated output by a median 13% and keeps 7 of 9 English terms, not 9 of 9. The shorter audio context changed 5-18% of the text on the 2 messages tried (probe lines 117-118); the design drops that caveat. VAD was never in the probe. The rho = -0.67 figure measures drift from the beam output, not error against a human-checked text. The probe's pass mark (median error at most 25%, at least 80% usable) was never applied, yet line 42 says the probe "settled what was unknown" and line 104 says only q8_0 "met the quality bar". Lines 629-630 (Alt M) repeat "9 of 9" without saying it is the beam reference run.
- **Fix:** Before release 1, have the user rate the exact shipped pipeline (greedy, sized context, VAD) on the same 30 clips with the existing probe scripts, and record the result in The Problem. Add "beam versus greedy" as an alternative with its measured speed cost. Rewrite line 42 as "measured on 30 voice messages from one user". Rewrite lines 45-47 to say the 41% and 42% figures are differences from q8 output, with no independent transcript. Rewrite line 104 as "q8_0 is the only model rated acceptable; no other model was rated". State the sample size (2) and the 5-18% text change next to the audio-context rule. Use the table value (7 of 9) at lines 629-630 or state the differing conditions.

### B2. The privacy claim contradicts the MCP feature
- **Reviewer:** `egm-style` (Blocker)
- **Lines:** 11-12, 78-79, 421-423, 760-763
- **Problem:** Line 12 says "Nothing is sent to a cloud service" and line 761 says audio and transcripts "never leave the machine". Line 763 and section 9 send transcripts to an AI app, which may forward them to a cloud model. Line 423 changes the toggle wording, but the Overview and the NFR never connect it to the claim.
- **Fix:** Overview: "Speech recognition runs locally; IronTeams sends no audio or transcript over the network." NFR: "Transcript text leaves the machine only when the user enables MCP access for a conversation. The AI app that receives it may send it onward."

### B3. Fourteen alternatives are rejected "by author" with no link and often no reason
- **Reviewers:** `egm-structural` (Blocker), `egm-design` (Major, M12), `egm-style` (Nit, items 23-24)
- **Lines:** 94, 176-184 (Source column "Author"), 497, 509, 523, 533, 578, 590, 600, 655, 664, 672, 682, 690, 744
- **Problem:** The Alternatives rule forbids attributing a rejection to a maintainer without a link to the issue, discussion or PR, and requires a concrete trade-off. Q (672), R (682) and X (744) say only "Rejected by author." D, I, P, S, T and others give a short reason or none. Alt I's own pros (choose the CPU code path at run time, no failure when Vulkan is missing) would answer B-level problems M7 and the non-AVX2 refusal at line 284, and the rejection gives no counter-argument. The label "Reason for Rejection: Rejected by author:" repeats itself.
- **Fix:** Replace each "by author" with the deciding trade-off. Where a user decision is the reason, link where it is recorded: `stt_probe_plan.md` line 87 for O, and the `concepts_brief.md` decision list for C, F, T, U, W. Give Q, R and X a stated cost (for example R fails the explicit requirement that the user see where text is unsure; X: Whisper translates only into English). Re-argue I against the runtime-library problem (M7 below). Rename the field "Reason". Replace "Author" in the table with a link or a reason.

---

## Majors

### M1. The audio-context formula exceeds Whisper's limit
- **Reviewer:** `egm-design`
- **Lines:** 316-318
- **Problem:** `ceil((d+2)/30 * 1500/64) * 64` gives 1536 for messages of about 27.5-30 s. The model maximum is 1500, and whisper.cpp refuses a larger `audio_ctx` (confirm against v1.9.6). Messages near 30 s are the most common length.
- **Fix:** Use `min(1500, ...)`. Add unit tests at d = 27.5 s and d = 29.9 s.

### M2. Transcripts outlive messages the sender deleted
- **Reviewer:** `egm-design`
- **Lines:** 375-384, 376
- **Problem:** In `dev`, `delete_message_local` runs only for the user's own `Cmd::Delete` (backend/mod.rs:1026). A message deleted by the sender stays as `messages.deleted = 1` (store/src/migrations.rs 40, 132-151; the v7 FTS triggers skip deleted rows). Under the "matched when deleted from the store" rule its transcript stays, and with release 2 stays searchable. `Store::clear_cache` also deletes message rows, yet line 376 says Clear cache keeps transcripts, so a hook on "row deleted" gets both cases wrong.
- **Fix:** Delete or hide the transcript when a message becomes `deleted = 1` or its clip disappears on edit. Exclude `clear_cache` explicitly. Make the search join hide transcripts whose message is deleted.

### M3. The hallucination-hiding rule cannot be built from the helper output
- **Reviewer:** `egm-design`
- **Lines:** 213, 226-230, 342-344, 433
- **Problem:** The rule hides a segment that matches a hallucination phrase "and has no detected speech under it". The helper emits only a per-segment `no_speech` probability and a total `speech_ms`, with no VAD intervals. Because VAD drops silence before Whisper runs (line 213), every segment comes from audio VAD kept, so "no speech under it" is always false. The same mapping question applies to "play from `t0_ms`".
- **Fix:** Either add VAD spans to the output (`{"t":"vad","spans":[[t0,t1],...]}`) and confirm whisper.cpp maps segment times back to original audio after VAD, or restate the rule in terms of `no_speech > NO_SPEECH_HIGH`.

### M4. Job control has no timeout, no queue order and no stderr handling
- **Reviewer:** `egm-design`
- **Lines:** 242-247, 311-326, 461
- **Problem:** The concepts brief listed timeouts as part of the process protocol; the design has none. A helper hung on a GPU driver, or blocked because stderr is never drained (whisper.cpp logs heavily), holds the one-job queue until Cancel, and during a backfill nobody presses Cancel. A click queued behind a 60-80 s backfill job waits about 30 s more, which breaks the first goal.
- **Fix:** Kill the helper after a deadline (for example 3x the speed-test estimate for that length plus 10 s). Always drain or discard stderr. Order the queue: dictation, then click, then backfill, with a click allowed to pre-empt and requeue the backfill job. Kill the helper on app exit or account-switch relaunch, and add running jobs, downloads and the backfill to `InFlight`.

### M5. Running Whisper during a call is assumed safe and uses the wrong check
- **Reviewer:** `egm-design`
- **Lines:** 322-326, 767
- **Problem:** A click during a call runs 4 threads at `nice 5` with about 1.2 GB and heavy memory bandwidth next to live call audio and video. Nothing measures call audio glitches, though the brief's ideal was "without slowing calls". The call check at 326 names `Engine::in_flight()`, which is the account-switch summary (it locks the store and counts the outbox). `record_start` uses `self.calls.in_call()` (feature `calls`) at backend/voice_messages.rs:524.
- **Fix:** Add a verification step (a 30 s transcription during a test call, checking for underruns), or refuse during calls by default with a "Transcribe anyway" choice. Use `self.calls.in_call()`.

### M6. The GPU decision rests on 3 messages and can slow short messages
- **Reviewers:** `egm-design`, `egm-style` (item 7)
- **Lines:** 49-51, 181, 287-294, 559-567, 571-579
- **Problem:** The probe found Vulkan about twice as fast on long messages and no gain on short ones. The design drops the second half. The "twice as fast" figure is an encoder-step result from 3 messages, not end-to-end. One process per job means every job pays Vulkan start-up and model upload; the 0.2-0.9 s load time that rejects Alt G was measured on CPU only. The speed test picks one build from one 30 s clip, so a GPU pick can miss the 4 s goal for short messages. The design doubles the build count on this evidence.
- **Fix:** Measure GPU start-up and load time per job. Run the speed test on a short and a long clip and pick a build per length band, or ship CPU-first and add the GPU build after a full-sample run shows the gain. At line 50-51 say "encoding about twice as fast on long messages (3 messages); end-to-end not measured".

### M7. GPU fallback is unproven and runtime libraries are unspecified
- **Reviewer:** `egm-design`
- **Lines:** 231-241
- **Problem:** On Windows a child process missing `vulkan-1.dll` can raise a modal "System Error" box unless the error mode is suppressed or the DLL is delay-loaded. The design does not state the Linux glibc and libstdc++ baseline (static or not; the ffmpeg precedent is static), the MSVC runtime linkage (`/MT`), or whether OpenMP is used (the probe build used none). A helper built on a new CI image fails silently on older distros and in the Flatpak runtime.
- **Fix:** Specify the baseline: old glibc, static libstdc++, `/MT`, no OpenMP. Delay-load Vulkan or spawn with `SEM_FAILCRITICALERRORS`. Run `--version` and `--list-devices` once after install, as `ffmpeg_tool.rs` does with `-version`.

### M8. macOS is called untestable without considering CI or signing
- **Reviewers:** `egm-design`, `egm-structural` (finding 2)
- **Lines:** 114, 182, 593-601
- **Problem:** GitHub macOS and Windows runners can run each helper's CPU path on the bundled clip. The concepts brief lists "macOS signing" as a cost (`concepts_brief.md` line 94); the words "sign" and "notarize" never appear in lines 1-810. Windows SmartScreen for a downloaded executable is also absent. The macOS item sits in Open Questions but is a risk.
- **Fix:** Add a CI smoke test per helper build (`--version`, then transcribe the bundled clip and check for non-empty JSON lines). State the macOS signing approach (ad-hoc or Developer ID) and quarantine handling. Ship macOS behind the per-platform kill switch, set to "unavailable" until one user confirms it works. Move the item out of Open Questions.

### M9. The before-download verdict has no "too slow" outcome and rests on an untested scaling model
- **Reviewers:** `egm-design`, `egm-style` (items 5, 16)
- **Lines:** 71-73, 279-286, 314-315, 770-771
- **Problem:** Every machine with AVX2 and 3 GB free gets "Likely usable". The estimate is "scaled from ... 12 logical cores", but the probe ran 12 threads 4x slower than 8, so scaling by logical cores is not a valid model. The thread rule "two thirds of logical cores, at most 8" comes from one 12-thread CPU comparing only 8 and 12. "Will not work" for no AVX2 or under 3 GB comes from one AVX2 machine with 15 GB; the 3 GB limit rests on the unmeasured 1.2 GB peak. ggml with `GGML_NATIVE=OFF` also enables FMA, F16C and BMI2, not just AVX2. Line 71 promises "whether it will work", which stage 1 cannot deliver (line 297 says it measures speed, never accuracy).
- **Fix:** Add a "Too slow to be pleasant" verdict above a stated threshold (for example over 45 s per 30 s message) with a threshold table. Base the estimate on physical cores with a wide range. Check every instruction set the CPU build uses. Use `MemAvailable` on Linux. Rename the verdict "Not supported" and explain the 3 GB figure. Line 71: "whether it is likely to be fast enough". Write the thread rule as "8 was faster than 12 on the author's 12-thread CPU (4x); other counts were not measured; the two-thirds rule is an untested extrapolation checked by the stage 2 speed test".

### M10. "Teams gives no transcript for chat voice messages" was never checked
- **Reviewers:** `egm-design`, `egm-style` (item 12)
- **Lines:** 35, 497
- **Problem:** `teams-proto/src/ams.rs:16` and `docs/protocol.md:139` record that Teams adds a `transcript_info` slot to voice-message objects. The brief made checking it staging step 1; the probe left it out (probe line 73). The design neither reports a result nor lists it as an alternative. If Teams fills the slot it is a free baseline.
- **Fix:** Run the 30-minute check and record the result in The Problem, or state "No transcript was found; the `transcript_info` slot was not checked" and add it to Alternatives as an open item.

### M11. Backfill and coverage cover only the local message cache
- **Reviewer:** `egm-design`
- **Lines:** 434-441, CUJ 5
- **Problem:** M is "messages with voice clips" in the store, which is a cache (`cache.sqlite`, cleared by Clear cache). Older messages not cached are never found, though CUJ 5 promises old voice messages, and "N of M searchable" overstates coverage. Bulk AMS downloads (line 439) have no rate-limit or 429 handling and evict other media under the 500 MB budget. The decision on backfill scope (brief open item 6) appears only in the out-of-scope plan (line 820), not the body.
- **Fix:** State the scope (cached history only) or page history from the server during backfill. Word coverage as "of the voice messages on this computer". Add retry with backoff. Decide whether backfill audio bypasses the media cache. Put the backfill-scope decision in section 10.

### M12. No Risks and Mitigations section
- **Reviewers:** `egm-structural`, `egm-design` (M13)
- **Lines:** whole document; scattered at 63, 106-114, 240-241, 344, 347, 375-380, 600-601, 758-787
- **Problem:** The standard requires failure modes, security implications, scalability limits and mitigations. Missing or only implicit: quality of the shipped settings (B1), helper hangs (M4), call impact (M5), runtime and DLL failures (M7), untested macOS and signing (M8), deleted-message transcripts (M2), plaintext SQLite transcripts of coworkers' speech that survive model removal and Clear cache, hiding hallucinated segments also hiding real speech, spoken prompt injection reaching an AI (the sibling design has an "Untrusted content" section; this one has none), CDN and host changes (N4 below), latency goals with almost no margin (line 63).
- **Fix:** Add an H2 "Risks & Mitigations" before Non-Functional Requirements. Use a table: Risk, Likelihood, Impact, Mitigation, Owner, one row per item above.

### M13. Failure paths and brief open items are missing from the journeys and body
- **Reviewers:** `egm-structural` (finding 3), `egm-design` (N12)
- **Lines:** 116-170, 283-286, 436-444
- **Problem:** CUJs 1-6 cover only happy paths, apart from the silent clip (CUJ 3). No journey covers the "Will not work" verdict, a SHA-256 mismatch or failed download, a helper that fails to start, or a click during a call. Brief open item 8 (pause on battery) appears nowhere. Open item 9 (what "download anyway" does after "Will not work") is undecided at 283-286.
- **Fix:** Add CUJ 7, "Unsupported or failed setup". State in section 3 whether Download is blocked or allowed after "Will not work". List battery pausing under Non-Goals or Open Questions.

### M14. Alternative Y is not a rejection, and inline decisions have no alternatives entry
- **Reviewer:** `egm-structural`
- **Lines:** 746-753, 213, 258, 304-306, 344
- **Problem:** Alt Y's "Reason for Rejection" is "Not enough on its own. A 10-minute check ... is still worth doing", an action item with no owner and unclear status. These decisions are made in the body without a weighed alternative: hide versus strike through for hallucinated segments, `rubato` versus the existing resamplers (only partly argued), Silero VAD versus other detection, extending `ffmpeg_tool.rs` versus a new downloader.
- **Fix:** Mark Y "Deferred" or "Rejected for release 1" and move the check to Open Questions. Add short entries for the four decisions or point to where each is justified.

### M15. Figures are presented as probe results or facts without a source
- **Reviewer:** `egm-style`
- **Lines:** 243, 541-542, 566, 770, 772, 30-31
- **Problem:** "Model load took 0.2 to 0.9 s in the probe" (243, 566) and "peak memory about 1.2 GB" (770) are not in `stt_probe_plan.md`. Alt E (541-542) says "The probe measured time to first text equal to the total time"; the probe (line 119) says it was not measured. Line 772's "5 to 30 MB per helper build" and "about 1 KB per minute of audio" are not derived: Arabic text is 2 bytes per character, about 700 characters per minute is 1.4 KB before the segment table and FTS index. Message length (30-31) says "about 30 seconds on average, sometimes 1.5 to 2 minutes"; the probe data is 151 messages in 59 minutes (about 23 s), none over 80 s, so the 1.5-2 minute case is untested.
- **Fix:** Mark each as "estimate, not measured" or cite the measurement; better, have the stage 2 speed test report peak memory as the brief promised. Alt E: "whisper-cli buffers its output when piped (observed in the probe; time to first text not timed)". Lines 30-31: "average about 23 s (151 messages in the cache)", drop "long", and add a goal or note for 2-minute messages (about 60 s wait at the measured rate).

### M16. Latency goals lack a percentile and mix incompatible units
- **Reviewers:** `egm-style` (items 7, 8), `egm-design` (N1)
- **Lines:** 49-51, 61-63, 565-578, 621-622
- **Problem:** "Within 4 s" and "within 16 s" give no median, p95 or maximum; with a 15.4 s figure against a 16 s goal, a p95 reading fails the probe itself. Line 63 reports "a median of 3.0 s and 15.4 s", but 15.4 s is seconds per 30 s of audio, not a median over 30 s messages. Line 49 calls 9 s "typical". Alt L's "1.5x the audio length against about 1x" is not comparable to q8's 15.4 s per 30 s (about 0.5x) without stated threads and context.
- **Fix:** Write "median at most 4 s for messages up to 6 s; median at most 16 s for 30 s; p95 reported, not gated" (or the intended rule), say how it is measured, and say what happens when a target is missed. Line 49: "9 s median for 6-45 s messages; 15.4 s per 30 s of audio". Line 63: "3.0 s median (up to 6 s); 15.4 s per 30 s of audio". Re-measure q5_0 under the click settings or state the conditions of the 1.5x figure.

### M17. Untested claims stated as fact in Alternatives and Goals
- **Reviewer:** `egm-style`
- **Lines:** 38-40, 508, 553, 605-611, 642-643, 497, 509
- **Problem:** Lines 39-40 say cloud services "handle Egyptian dialect poorly"; Alt B (508) says quality is "unknown". Alt N (642-643) says an English-only message "still comes out readable with `ar`" with no probe evidence (the sample was Egyptian Arabic with English terms), and conflicts with the Pro "Would handle a message in English". Alt A/B say it "most likely does not handle Egyptian Arabic", and Alt B says "fast on any machine", with no test. Alt F says "heaviest compile of all options" and "GPU support on Vulkan is weaker" with no source. Alt K compares `medium` q5_0 and unquantised `small` to q8 without naming them.
- **Fix:** Delete the quality claim at 39-40 and keep the privacy reason. Alt N: "Not tested; an English-only message may come out transliterated into Arabic or not readable." Replace "most likely" and "fast on any machine" with "not tested". Say how Alt F's claims were learned or soften them. Name the model files in Alt K.

### M18. "Nothing changes" and the kill switch are overstated
- **Reviewers:** `egm-style` (item 13), `egm-design` (N10)
- **Lines:** 393-395, 780-782
- **Problem:** Line 780 says nothing changes for a user who never opens Settings, but every voice-message row gains a Transcribe button that opens Settings in the Needs-model state. Line 781 says each platform has a kill switch; the switch needs a new release, so installed helpers keep running until users update. Old `ironteams-whisper-<version>` folders after an upgrade are not addressed.
- **Fix:** "Existing behaviour is unchanged except that voice-message rows show a Transcribe button." "A platform can be disabled in the next release." State when old helper folders are deleted.

### M19. Fallback and threshold triggers have no measurable test or data source
- **Reviewer:** `egm-style` (item 14)
- **Lines:** 108-110, 335-340, 347-349, 690-691
- **Problem:** "Start from the probe data" is wrong for per-segment thresholds; the probe measured per-message confidence only. "If segment marks prove random" and "fall on correct text as often as on wrong text" give no test, sample or cut-off. The "25 characters per second" and "3-word sequence three times" rules are unexplained constants. The reference to the "verification plan" at line 110 points outside this scope.
- **Fix:** Line 108-110: "The probe has no per-segment data. `P_LOW` and `NO_SPEECH_HIGH` start as placeholders and are set in the verification plan" (link the section). Lines 347-349: "If, on the author's 30 messages, fewer than X% of marked segments contain errors, switch to one warning per message", with X and the error-counting method filled in. Say where the two constants come from or call them provisional.

---

## Nits

### N1. Build counts disagree
- **Reviewers:** `egm-structural` (5), `egm-style` (15; rated Major, lowered to Nit as an arithmetic mismatch)
- **Lines:** 181, 233-238, 594-596
- **Problem:** Line 181 says "two builds per OS family"; the table lists Linux 2, Windows 2, macOS arm64 1, macOS x86_64 2 (7 total). Alt J says "instead of 6".
- **Fix:** Use 7 in Alt J, and align line 181 with the table.

### N2. "Stops during calls" and "pauses" conflict
- **Reviewer:** `egm-style` (17; lowered to Nit)
- **Lines:** 86, 323-324, 440
- **Fix:** Use "pauses and resumes after the call" everywhere.

### N3. Heading nesting and rules
- **Reviewer:** `egm-structural` (6)
- **Lines:** 7, 756, 789, 791, 801, 809
- **Problem:** "Additional Resources" and "Future Improvements" are H3 under Non-Functional Requirements. Horizontal rules appear at only four places.
- **Fix:** Promote both to H2. Use rules consistently or drop them.

### N4. "Components" mixes behaviours; `Engine` and "the user" each name two things
- **Reviewers:** `egm-structural` (7), `egm-style`
- **Lines:** 11-13, 42-57, 61, 94, 104, 113-114, 186, 326, 461
- **Problem:** Items 3, 5, 6, 7, 10, 11 and 13 under "Components" are behaviours. Release scope is tagged only on items 10 and 11. `Engine::in_flight()` (326) is `backend::Engine`, while line 461 calls the `stt` job runner "Engine". "The user" means both the author (one person, one laptop) and the product's user.
- **Fix:** Rename the heading "Components and behaviour" or split it, and tag each item with its release. Write `backend::Engine::in_flight()` and rename the `stt` type (for example `Runner`). Say "the author" where the author is meant.

### N5. Bullet style and missing links and labels
- **Reviewer:** `egm-structural` (8)
- **Lines:** 61-114, 206-481, 489-754, 760-787, 799
- **Problem:** Bullets switch between `*   ` with 4-space indent and `- ` with 2-space indent. The whisper.cpp reference at 799 is plain text. Goals for MCP, honest output and download carry no release label while Search and Dictation do.
- **Fix:** Pick one bullet style, link the release URL at 799, label each goal with its release.

### N6. `object_key` visibility, local-send key and forwarded objects
- **Reviewer:** `egm-design` (N2)
- **Lines:** 361-362, 412
- **Problem:** `object_key` is `pub(crate)` in crates/ironteams/src/backend/voice_messages.rs:141, so `crates/mcp` cannot call it. Locally sent messages use `local-<client id>`, so a transcript made before upload is orphaned. With `object_id` as primary key and one `message_id`/`conversation_id`, an AMS object forwarded into another conversation breaks the model.
- **Fix:** Move the function to `teams-proto` or `stt` with a shared test. Re-key local transcripts on upload. Allow several message rows per object.

### N7. `fold` is `pub(crate)` and `stt` must not depend on `store`
- **Reviewer:** `egm-design` (N3)
- **Lines:** 427-428, 458
- **Problem:** `fold` is `pub(crate)` at store/src/fts.rs:145. The brief's three-letter fragments were dropped without a note.
- **Fix:** Say whether `fold` moves to a leaf crate or is copied, with a test that both stay equal. Note the dropped fragments.

### N8. Compiled-in model host allowlist breaks on CDN change
- **Reviewer:** `egm-design` (N4)
- **Lines:** 260-261
- **Problem:** Hugging Face redirects to Xet hosts (for example `cas-bridge.xethub.hf.co`). A fixed host list breaks downloads whenever the CDN moves, and the SHA-256 pin already gives integrity.
- **Fix:** Allow any HTTPS redirect target, or mirror the 874 MB model on this repository's release as a fallback.

### N9. Resume details are unstated
- **Reviewer:** `egm-design` (N5)
- **Lines:** 262-265
- **Fix:** State that the `.part` file is re-hashed on resume, handle a server answering a Range request with 200, and always resume from the original URL because signed redirect URLs expire.

### N10. MCP behaviour for missing, newer or failed transcripts is unspecified
- **Reviewer:** `egm-design` (N6)
- **Lines:** 413-419
- **Fix:** Say what MCP returns when the transcripts file is missing, has a newer `user_version`, or the status is `failed`. Note a read-only open in WAL mode needs the `-shm` file.

### N11. `whisper-cli` rejection ignores a cheaper patch
- **Reviewer:** `egm-design` (N7)
- **Lines:** 536-546
- **Problem:** The streaming benefit applies only to messages over 30 s (about 11% of the cached sample). A one-line `setvbuf` patch to `whisper-cli` is not discussed.
- **Fix:** Argue the custom helper on all its features and mention the patch.

### N12. Dictation cursor offset shifts under edits
- **Reviewer:** `egm-design` (N8)
- **Lines:** 450-452
- **Fix:** Use an anchor that moves with edits and cap dictation length.

### N13. Existing MCP users start sending spoken content with no new notice
- **Reviewer:** `egm-design` (N11)
- **Lines:** 423
- **Problem:** The attachments switch already names voice messages, but the "no silent widening" principle in `egm_lite_alternatives_mcp_voicemail.md` calls for notice. The "Wording" bullet at 423 is a dangling fragment.
- **Fix:** Add a one-time notice. Rewrite the bullet: "The toggle's warning text changes to say that spoken content will reach the AI app."

### N14. Egyptian-Arabic Whisper fine-tunes are not considered
- **Reviewer:** `egm-design` (N13)
- **Lines:** 483-754
- **Fix:** Add an alternative: fine-tunes use the same whisper.cpp engine; state why they are or are not used.

### N15. Spelling and size inconsistencies
- **Reviewer:** `egm-style` (20, 29)
- **Lines:** 11-13, 255, 772, 18, 355, 342, 590, 664, 690
- **Problem:** Model size appears as "about 870 MB", "About 875 MB" and 874,188,075 bytes. "labeled" and "labelled", "colour", "favour" are mixed.
- **Fix:** Use one size figure and one spelling variant.

### N16. Process narration and vague wording
- **Reviewer:** `egm-style` (18, 19, 21, 22, 30)
- **Lines:** 21-22, 26, 57, 94-95, 114, 129-130, 174, 277, 545, 566, 722
- **Problem:** "so the laptop stays free", "load the laptop", "fill the search in one go", "annoy them", "The first macOS user is the test", "Decisions taken while drafting", "Rejected while drafting / during the brainstorm" are informal or describe process, not reasons. Line 277's "reads values only, and runs nothing heavy" is redundant. "The first sentences appear before the end" is ambiguous.
- **Fix:** Say "no CPU or battery use unless the user starts a job". Replace process phrases with the reason. Keep one clause at 277. Say "before transcription finishes".

### N17. Alternative details that need tightening
- **Reviewer:** `egm-style` (26-28)
- **Lines:** 631, 701
- **Problem:** Alt M's leak risk applies to a prompt built from other chats, but the described alternative is a fixed software-term list. Alt T says "The MCP process may not open the main store" without citing the contract that forbids it.
- **Fix:** Separate the two prompt variants in Alt M. State the Alt T point as a rule and cite the contract.

### N18. Backfill example number
- **Reviewer:** `egm-style` (31)
- **Lines:** 443-444
- **Problem:** "About 340 messages, about 85 minutes" comes from the brief, whose own estimate was about 25 minutes.
- **Fix:** Label it an example or replace it with the formula: messages times measured seconds per message.
