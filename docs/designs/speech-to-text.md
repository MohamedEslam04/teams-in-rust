# On-device speech-to-text with Whisper

> **See also:** [ElevenLabs as a second speech-to-text engine](elevenlabs-stt.md) adds an
> optional cloud engine, chosen by the user with their own key. Whisper stays the default and
> the fallback. That design moves the transcripts schema to version 2 (an `engine` column), so
> release 2's search index below becomes version 3.

- **Author:** Mohamed Eslam
- **Status:** Accepted
- **Progress (2026-11-30):** slices 1 to 4 are merged into `dev`; slices 5 to 9 are in review;
  slice 10 waits for the helper release. Gate D8 has not run yet, so its result below is still open.
- **Date:** 2026-11-30
- **Revised:** 2026-11-30 after EGM review. Decisions D1–D9:
  [stt_review_decisions.md](../egm/stt_review_decisions.md). Findings:
  [consolidated_review_report.md](../egm/consolidated_review_report.md). What changed:
  [stt_revision_log.md](../egm/stt_revision_log.md).

## Overview

IronTeams turns the speech of a voice message into text on the user's computer. It uses OpenAI's
Whisper model, run by whisper.cpp. Speech recognition runs locally: IronTeams sends no audio or
transcript over the network to do it. Text leaves the machine only through MCP, for conversations
where the user turned AI access on (see Non-Functional Requirements, Privacy).

The user downloads the model (874,188,075 bytes, about 874 MB) once, from Settings > Speech to
text. Before the download, a check says whether the computer can run it. After the download, a
timed run measures the real speed.

Teams already made a transcript for some voice messages (see Alternative Z). Release 1 shows that
text at once, labelled as Teams' transcript. When the user clicks Transcribe, Whisper runs and its
text is shown instead. When a message has both texts, a small Whisper / Teams switch lets the user
pick which one to read (D7c).

This document covers release 1:

- a Transcribe button under each voice message, with Whisper's text shown under the message,
  labelled as automatic and possibly wrong, with a warning when Whisper was unsure;
- Teams' own transcript as an instant preview, where Teams has one;
- AI apps reading the same text through IronTeams' MCP server, where the user allowed it.

Search (release 2) and dictation (release 3) get their own design documents. Section 13 lists what
they need from release 1.

Whisper runs only when the user clicks Transcribe. IronTeams uses no CPU or battery for speech
recognition unless the user starts a job.

**Terms**

- **The author**: the product owner, who wrote this design; the goals are measured on the author's laptop (i5-12450HX, 12 threads, 15 GB RAM, RTX 2050).
- **Account, label, guest tenant**: each signed-in account has a label (`default` for the first); a guest tenant is an extra sign-in of that account to another organization.
- **AMS object id**: the `<id>` in a voice message's URL `…/v1/objects/<id>/views/audio`; the app's `key` for the message is this id.
- **MCP**: the server IronTeams runs for AI apps ([docs/mcp.md](../mcp.md)); release builds contain it when the repository variable `IRONTEAMS_MCP` is `1`.
- **Attachments switch**: the per-chat switch "Let AI open images, files and voice messages"; a **permit** is the MCP gateway's proof that a tool may use one chat.
- **VAD**: voice activity detection (Silero VAD, inside whisper.cpp): which parts of the audio hold speech.
- **Data dir**: `session::Paths::data_dir` (`~/.local/share/ironteams` on Linux). **EGM.md**: the contract file of a folder under `crates/`.
- **Whisper parameters**: the language, prompt, decoding and audio context given to whisper.cpp.

## The Problem

The author's voice messages average about 23 s: 151 messages in the media cache, 59 minutes in
total. 11 are up to 6 s, 124 are 6 to 45 s, 16 are 45 to 80 s, and none is longer. Listening to
each one takes time, cannot be skimmed, and cannot be done in a meeting.

Teams makes its own transcript for some voice messages, not for all of them. A check on
2026-11-30 looked at 8 cached voice messages:

- 4 objects had a `transcript_info` slot. These are the 4 without a `filename` field (uploads from
  Teams mobile). The slot holds no text. The text is at `GET …/v1/objects/<id>/views/transcript`,
  as WebVTT with one cue per sentence.
- 4 objects had a `filename` field, no `transcript_info` and no transcript.
- On the 4 with text, the author compared Teams and Whisper (q8_0, greedy) by ear. Teams' Arabic
  reads better than Whisper's greedy output. Teams drops nearly all English words spoken inside
  Arabic: on one 41 s message of mixed speech, Teams gave 14 Latin characters and Whisper gave 30
  Latin and 308 Arabic characters. On a 45 s message, Whisper gave 153 Arabic characters against
  Teams' 416, so Whisper dropped text on a message over 30 s with the shipped settings.

AI apps connected through IronTeams' MCP server cannot hear audio. Today `read_attachment` answers
voice messages with a fixed "not available" text (`ATTACHMENT_LATER`, `crates/mcp/src/gateway.rs`).

The speech is mostly Egyptian Arabic, with English software terms said in English inside Arabic
sentences. Cloud speech services would send coworkers' voices off the machine.

### What the probe measured

A private probe ran Whisper on 30 voice messages from one user's chats
([stt_probe_plan.md](../egm/stt_probe_plan.md)). The audio and all text stayed on the author's
machine; only numbers were recorded. The metrics:

- **Usable rating.** The author read each output of `large-v3-turbo` q8_0 (beam search, full 30 s
  audio context, no VAD) and rated it about 92% correct. No reference transcript was written.
- **Difference from q8.** The character difference, after Arabic folding, from that q8 beam
  output. It measures drift from q8, not error against a correct text.
- **English terms kept.** How many of 9 English terms in the sample appear, in either script.
- **ρ = −0.67.** Spearman correlation between a message's mean token probability and its
  difference from q8, for the greedy settings below.

Results:

- **Quality.** q8_0 is the only model rated acceptable; no other model was rated. `small` and
  `medium` q5_0 differ from q8 by 42% and 41% and keep 1 of 9 English terms.
- **The shipped settings were not rated.** Greedy decoding differs from the rated beam output by a
  median 13% and keeps 7 of 9 English terms (probe plan lines 92–96). VAD and chunking were not in
  the probe. Gate D8 below rates them.
- **Speed** (CPU, 8 threads, greedy, audio context sized to the message): median wait 3.0 s for
  messages up to 6 s, 9.4 s for 6 to 45 s, and 31.5 s for 45 to 80 s. That is 15.4 s per 30 s of
  audio. 12 threads was 4 times slower than 8.
- **GPU.** Vulkan on the RTX 2050 encoded about twice as fast as the CPU on long messages and gave
  no gain on short ones. Measured on 3 messages; end-to-end time not measured. The Intel iGPU was
  slower than the CPU.
- **Silence.** Every model tested invented text on all 3 silent clips. A VAD step is required.
- **Whisper parameters.** Forcing Arabic (`ar`) gave the same text as auto-detection. A starting
  prompt of 30 English terms changed 13% of the text and kept fewer terms (6 of 9, against 9 of 9
  for the beam run without a prompt).

### Gate D8: one accuracy run of the shipped pipeline, before slice 7

After slice 1 builds the helper in CI, the author runs it on the author's machine, with the probe
scripts, on the probe's 30 clips plus the 4 messages from the Teams check. Settings: greedy
decoding, Silero VAD, 10–15 s chunks, audio context sized per chunk and capped at 1500.

- The author rates each message usable or not. Pass: at least 80% usable, the probe plan's mark.
- On the messages that have Teams' transcript, the author rates three texts side by side: Teams'
  text, Whisper greedy (shipped), and Whisper with beam search (`--beam-size 5`), with the beam
  wait measured. The result settles Open Question 1.
- The script prints each message's mean token probability next to the rating. The author sets
  `MEAN_P_WARN` (section 6) from these numbers.
- If the run fails, slice 7 waits, and the chunk length or the decoding is revisited.

**Result:** not run yet. The numbers go here when it has run.

The author's main requirement is the wait after a click.

## Goals

All goals are release 1.

- **Transcribe one voice message on click.** On the author's machine, the median wait from the
  click to the full text is at most 4 s for messages up to 6 s and at most 16 s for 30 s messages.
  The 95th percentile is reported, not gated. Verification step 2 measures it from the log (click
  to `done`). The probe's medians (3.0 s, and 15.4 s per 30 s of audio) leave 1 s and 0.6 s of
  margin. If a goal is missed, the speed-test choice and the chunk length are revisited before
  release. A 2-minute message takes about 60 s at the measured rate; that length is not gated.
- **Show text as it is produced.** The helper cuts the speech into chunks of 10 to 15 s and sends
  each chunk's text when the chunk is done. For a 30 s message the first text appears after about
  a third of the total time.
- **Honest output.**
  - Whisper's text carries the fixed label "Automatic transcript, made on this device, may contain
    errors".
  - Teams' text carries its own label (section 9).
  - A message whose mean token probability is low shows one warning for the whole message.
  - Segments that fail a fixed rule (repetition, a known hallucination phrase, too many characters
    per second) are marked. Nothing is hidden.
  - A message with no speech shows "No speech found", never invented text.
- **Say before the download whether the computer can run it.** Stage 1 says "Supported" or "Not
  supported" with the reason. After the download, a timed run states the expected wait in seconds
  per 30-second message.
- **One-click model download.** It is resumable and can be cancelled. Each file is checked
  against a pinned SHA-256. Settings has Download, Cancel and Remove.
- **Teams' transcript as a preview.** Where Teams has a transcript, it shows under the message
  without a click and without running Whisper.
- **AI access.** MCP `read_attachment(kind=voice)` returns Whisper's stored text, else Teams' text
  with a note, else "not transcribed yet". Only where the chat's attachments switch is on.
- **Diagnostics.** The diagnostics bundle gains a `speech.txt` section with counts and speeds
  only.

## Non-Goals

- Transcription that starts on its own when a message arrives. The author decided this during the
  probe (probe plan line 87): no CPU or battery use unless the user starts a job.
- Pausing on battery. No job runs without a click, so no battery detection is needed.
- Cloud speech-to-text of any kind. (Later reversed as an opt-in: see
  [elevenlabs-stt.md](elevenlabs-stt.md). Nothing here changes for a user who does not choose it.)
- Translation.
- Search and the "Transcribe older voice messages" backfill (release 2 design).
- Dictation (release 3 design).
- Voicemail, video clips and call captions. They can reuse the helper later.
- The MCP server running Whisper itself.
- Syncing transcripts between devices, or showing them to the sender.
- A starting prompt for Whisper.
- A choice of models.
- Editing a transcript.

## Open Questions

1. **How Teams' and Whisper's text combine.** Release 1 follows D7b: Teams' text is a preview and
   Whisper's text replaces it on click. By ear, Teams' Arabic reads better than Whisper greedy,
   but Teams drops English. The extended D8 run decides between:
   - "Whisper replaces Teams" (the release 1 design);
   - "Teams first; Whisper only to recover English, or when Teams has none";
   - "keep both, with a toggle".

   The row state and the storage keep both texts (sections 7 to 9), so none of the outcomes
   needs a schema change. If beam search wins on quality, its extra wait is weighed against the
   click goals. The MCP order (section 10) follows the same outcome.
2. **When Teams adds `transcript_info`.** The check saw cached messages only. Release 1 checks
   each object once and checks a "no transcript" answer once more, an hour later. Confirm on live
   messages whether Teams adds the transcript later than the message arrives.
3. **`MEAN_P_WARN`.** Its value comes from the D8 run. Until then it is 0.0, which never warns.

## Critical User Journeys (CUJs)

### CUJ 1: First setup

- **Given**: The model is not downloaded. The user opens Settings > Speech to text.
- **When**: The page says "Supported", and the user clicks Download.
- **Then**:
  - The download shows progress and can be cancelled. A cancelled download resumes later from
    where it stopped.
  - After the SHA-256 checks, the speed test runs and the page shows "about N s per 30-second
    message".

### CUJ 2: Read a voice message

- **Given**: The model is installed. A chat holds a 40 s voice message in Egyptian Arabic with
  English terms. Teams has no transcript for it.
- **When**: The user clicks Transcribe under the message.
- **Then**:
  - A progress bar and a Cancel button appear at once.
  - The first sentences appear before transcription finishes.
  - The full text, with the fixed label and any marks, stays under the message.
  - Reopening the chat shows the stored text without running Whisper again.

### CUJ 3: A voice message that has Teams' transcript

- **Given**: A voice message sent from Teams mobile. Teams has a transcript for it.
- **When**: The user opens the chat.
- **Then**:
  - Teams' text shows under the message, labelled as Teams' transcript that may miss words. No
    Whisper job runs.
  - Clicking Transcribe runs Whisper. Its text replaces the preview on screen. Teams' text is
    kept, not deleted.

### CUJ 4: A silent or broken recording

- **Given**: A voice message holds only noise.
- **When**: The user clicks Transcribe.
- **Then**: "No speech found" is shown. No invented sentence appears.

### CUJ 5: An AI app reads a voice message

- **Given**: A chat has AI access with the attachments switch on. It holds three voice messages:
  one transcribed by Whisper, one with only Teams' transcript, one with neither.
- **When**: The AI app calls `read_attachment(kind=voice)` on each.
- **Then**:
  - The first returns Whisper's text with its label.
  - The second returns Teams' text with a note that it is Teams' transcript and English words
    inside Arabic may be missing.
  - The third returns "not transcribed yet; the user can click Transcribe in IronTeams".
  - In a chat with the switch off, all three are refused.

### CUJ 6: Unsupported or failed setup

- **Given**: The user opens Settings > Speech to text.
- **When** and **Then**, by case:
  - The CPU lacks an instruction set the helper needs, or the disk is short: the page says "Not
    supported" with the reason, and Download is disabled.
  - No helper is published for this system: the page says "Not available on this system yet".
  - A file fails its SHA-256 check: it is deleted, and the page offers Download again.
  - A helper build does not start (`--version` fails): that build is dropped. If no build starts,
    the page says the helper could not start on this computer.
  - A GPU job fails: the job runs again on the CPU without asking. After 3 GPU failures in a row,
    the page says the GPU stopped working and the CPU is used.

### CUJ 7: Transcribe during a call

- **Given**: The user is in a call.
- **When**: The user clicks Transcribe under a voice message.
- **Then**: The job runs with half the threads. The call's audio keeps playing without gaps.

## Technical Plan (Architecture)

### Decisions

| Question | Decision | Reason |
|---|---|---|
| Model | `large-v3-turbo` q8_0 only | The only model rated acceptable in the probe. |
| Whisper parameters | `ar`, no prompt, greedy, audio context sized per chunk and capped at 1500 | Probe numbers; greedy is pending gate D8. |
| Engine packaging | Our own helper program, one process per job | Crash isolation and CI cost (Alternatives C, D); chunking (D3, Alternative E). |
| Chunking | VAD chunks of 10 to 15 s | D3: early text for every message, not only those over 30 s. |
| GPU | CPU and Vulkan builds; the speed test picks per length band; CPU retry after a GPU failure | D1. |
| Platforms | Linux x86_64, Windows x86_64, macOS arm64 and x86_64 | D2. |
| Uncertainty | Fixed label, per-message warning, marks from fixed rules; nothing hidden | D4, D5. |
| Teams' transcript | Instant preview; Whisper replaces it on click; with both texts, a Whisper / Teams switch (Whisper by default, per row, in memory) | D7, D7b, D7c; Open Question 1. |
| When Whisper runs | Only on a click | Probe plan line 87. |
| MCP | In release 1: Whisper's text, else Teams' text, else "not transcribed yet" | D9. |
| Search, dictation | Their own design documents | D6. |

D1 to D9 are recorded in [stt_review_decisions.md](../egm/stt_review_decisions.md).

### Components and behaviour

```text
 ┌──────────────────────────── IronTeams app (crates/ironteams) ─────────────────────────────┐
 │  VoicePlayer row ──Transcribe──▶ backend/speech.rs (queue) ──▶ stt::runner::Runner        │
 │        ▲   running text + stored text           │                   │ spawn, stdin PCM,  │
 │        └──── voice_rows (rebuild on mark) ◀─────┘                   │ JSON lines stdout  │
 │        ▲   Teams preview                                            ▼                    │
 │        └──── voice_messages.rs ──GET object, views/transcript──▶ AMS   ironteams-whisper  │
 │  Settings > Speech to text ──▶ backend/speech_install.rs           (whisper.cpp, VAD,    │
 │       (gate, Download/Cancel/Remove, speed test)  └─▶ pinned_download   chunks; killed   │
 │                                                                         to cancel)       │
 │  stt::db::TranscriptDb (read-write) ──▶ <data dir>/transcripts[-<label>[-<tenant>]].sqlite │
 └──────────────────────────────────────────────────────────────────┬────────────────────────┘
                                                                    │ read-only
 ┌───────────── MCP server process (crates/mcp, --mcp-serve) ───────▼────────────────────────┐
 │  read_attachment(kind=voice) ─▶ fetch message ─▶ object id ─▶ TranscriptDb (Whisper text) │
 │                                                └─▶ AMS views/transcript (Teams' text)     │
 └───────────────────────────────────────────────────────────────────────────────────────────┘
```

Every component below is release 1.

#### 1. The helper program: `ironteams-whisper`

- **What it is.** A C++ program in `tools/whisper-helper/`, built against whisper.cpp v1.9.6
  (commit `96ec4d98`). It exists for four jobs `whisper-cli` does not do: VAD chunking with an
  audio context per chunk, text sent per chunk, the model loaded before the audio arrives, and a
  parseable device list (Alternative E).
- **What it does.**
  1. Loads the model and the VAD model, then writes `{"t":"ready","load_ms":N}`. The load overlaps
     the app's download, decoding and resampling.
  2. Reads 16 kHz mono `f32` little-endian PCM from stdin until end of input.
  3. Runs Silero VAD over the whole audio and gets the speech spans.
  4. Groups the spans into chunks. A chunk is one contiguous range of the original audio. Spans
     are added while the chunk stays at most 15 s long. Once a chunk is at least 10 s long, it is
     closed at the next silence between spans. A single span longer than 15 s is cut into 15 s
     pieces that overlap by 1 s; a segment whose midpoint lies before the middle of the overlap
     belongs to the earlier piece, the rest to the later one.
  5. Runs `whisper_full` on each chunk: language `ar`, greedy decoding (or beam search with
     `--beam-size`), `no_context=true`, no prompt, and an audio context sized to the chunk and
     capped at 1500, Whisper's limit. It adds the chunk's start to each segment's times, so times
     refer to the original audio. It writes the chunk's segments, then a progress line.
  6. Writes `done`.
- **Arguments.** `--model <path>`, `--vad-model <path>`, `--threads <n>`, `--device <n>` or
  `--cpu`, `--language ar`, `--beam-size <n>` (used by the D8 run only), `--list-devices`,
  `--version`, `--self-test`.
- **Output lines.** One JSON object per line on stdout, flushed after each line.
  - `{"t":"ready","load_ms":640}`
  - `{"t":"segment","i":0,"t0_ms":0,"t1_ms":4200,"text":"…","p":0.81,"no_speech":0.02}`, where
    `p` is the segment's mean token probability.
  - `{"t":"progress","pct":40}`, the share of the audio done.
  - `{"t":"done","speech_ms":12300,"mean_p":0.74}`. `speech_ms` is 0 when VAD found no speech.
    `mean_p` is the mean over all tokens of the message.
  - `{"t":"error","code":"…","msg":"…"}`, then a non-zero exit code.
- **Exit codes.** 0 success, 2 bad input, 3 the model did not load, 4 the GPU runtime is missing.
- **`--list-devices`.** One line per GPU, then `done`:
  `{"t":"device","i":1,"name":"…","integrated":false,"mem_mb":4096}`. Exit 4 with an error line
  when the GPU runtime is missing.
- **`--version`.** Prints `ironteams-whisper 1.9.6-1`, which must equal `HELPER_VERSION` in
  `crates/stt`.
- **`--self-test`.** Runs the pure chunking and audio-context functions against fixed cases and
  exits 0 or 1. CI runs it.
- **Logs.** whisper.cpp's log callback is set to write nothing. The app sets the helper's stderr to
  null, so an unread pipe cannot block it. Errors arrive as `error` lines.
- **Builds.** Each build is a separate pinned file, 7 in all:

  | Target | Builds |
  |---|---|
  | Linux x86_64 | CPU, Vulkan |
  | Windows x86_64 | CPU, Vulkan |
  | macOS arm64 | Metal (also runs on the CPU with `--cpu`) |
  | macOS x86_64 | CPU, Metal |

- **Runtime libraries.** whisper.cpp and ggml are linked statically; libstdc++ is static on Linux;
  Windows uses the static MSVC runtime (`/MT`); no OpenMP. Linux builds run on ubuntu-22.04, the
  glibc floor of the app's Linux release. macOS builds target macOS 11.0, as the app's macOS build
  does (`release-add.yml`), and embed the Metal library.
- **Missing Vulkan loader.**
  - Linux: the Vulkan build links `libvulkan.so.1` dynamically. Without it the build does not
    start; the install check drops it and the CPU build is used.
  - Windows: the Vulkan build delay-loads `vulkan-1.dll`. At start it sets
    `SEM_FAILCRITICALERRORS` and loads the DLL itself; when that fails it exits with code 4. No
    "System Error" box appears.
- **One process per job.** A job is one message or one speed-test run.
  - Cancelling a job kills the process.
  - A crash or running out of memory ends only that job.
  - The model load time is not in the probe. The `ready` line reports it; the speed test records
    it.
  - The process runs at lower priority: `setpriority(PRIO_PROCESS, pid, 5)` on Linux and macOS
    right after spawn, and `BELOW_NORMAL_PRIORITY_CLASS` with `CREATE_NO_WINDOW` on Windows.

#### 2. Downloads: pinned files

- **What is downloaded.** A compiled-in table lists URL, size and SHA-256 for each file:
  - the helper builds for this target, from a GitHub release of this repository with the tag
    `whisper-helper-v1.9.6-1`, one `tar.xz` per build;
  - the model `ggml-large-v3-turbo-q8_0.bin` from the Hugging Face repository
    `ggerganov/whisper.cpp`, revision `5359861c`;
  - the Silero VAD model `ggml-silero-v6.2.0.bin` from `ggml-org/whisper-vad`, revision
    `9ffd54a1`.

  An empty helper list for a target means "not available on this system".
- **Why a new downloader.** The one in `ffmpeg_tool.rs` refuses redirects and names its partial
  file with the process id, so it cannot resume. Hugging Face answers with redirects to its CDN.
  A generic downloader replaces it, and ffmpeg moves onto it.
- **Downloader rules.**
  - **HTTPS only.** It follows up to 5 redirects, to any HTTPS host. The SHA-256 pin gives
    integrity, so a CDN move does not break downloads.
  - **Resume.** The partial file is `<file>.part`. On resume, the existing `.part` is hashed
    first, then the rest is requested with `Range` from the pinned URL, never from a redirect
    target (signed CDN URLs expire). A `206` answer continues; a `200` answer starts over.
  - **Checks.** The SHA-256 is computed while writing. The size must be exact. Before starting,
    free disk space must cover the remaining bytes plus 10%.
  - **Endings.** Cancel and network errors keep `.part`. A wrong hash or size deletes it. Success
    renames it.
  - **Guards kept from `ffmpeg_tool.rs`.** `teams_proto::client::install_crypto_provider()` runs
    first. Nothing is downloaded when `crate::external::suppressed()` (tests and demo mode).
- **Helper install.** For each build:
  1. Download its `tar.xz`.
  2. Extract the one entry `ironteams-whisper` (`ironteams-whisper.exe` on Windows) to a temporary
     file, with the same code ffmpeg uses (`extract_entry` and `lzma_rust2::XzReader`).
  3. Set mode `0o755` (Unix). On macOS, remove the `com.apple.quarantine` attribute if present.
  4. Run `--version`; it must print `ironteams-whisper 1.9.6-1`. For a GPU build, also run
     `--list-devices`.
  5. Rename it to `<data dir>/tools/ironteams-whisper-1.9.6-1/<build>/`.

  A build that fails step 4 is dropped. After a new helper version installs and passes step 4,
  folders of other helper versions are deleted.
- **Where files go.**
  - Helper builds: `<data dir>/tools/ironteams-whisper-<version>/<build>/`.
  - Models: `<data dir>/models/whisper/`.
  - Both are shared by all accounts and are outside the media cache. "Clear media cache" never
    deletes them. Remove in Settings does.

#### 3. The setup check and the speed test

- **Stage 1, before any download.** It is a gate, not an estimate.
  - "Not supported", with Download disabled, when:
    - on x86_64, the CPU lacks AVX2, FMA, F16C or BMI2, which the CPU build uses; such a CPU would
      fail to start the helper with an illegal-instruction error;
    - free disk space in the data dir is less than the files' total size plus 10%.
  - "Not available on this system yet" when the helper list for this target is empty.
  - Otherwise "Supported", with one fixed sentence: "On a 12-thread laptop CPU this takes about
    15 s per 30-second message; your speed is measured after the download."
  - There is no memory check. A job's peak memory is about 1.2 GB, an estimate (the 874 MB model
    plus buffers) that was not measured.
- **Stage 2, after the download.**
  1. Each installed build runs on the bundled clip (about 30 s of Egyptian Arabic with English
     terms, recorded by the author): once on its first 5 s ("short") and once on the whole clip
     ("long"). A GPU build runs once per device that `--list-devices` reports.
  2. The fastest build and device is chosen separately for messages up to 10 s and for longer
     ones, since GPU start-up and model upload cost the most on short messages. An integrated GPU
     is chosen only when it beats the CPU; in the probe the Intel iGPU was slower.
  3. The choice is stored in `<data dir>/models/whisper/choice.json` with the helper version and
     the model's SHA-256. When either changes, the choice no longer applies and the test runs
     again. Settings also has "Run the speed test again".
  4. The page shows "about N s per 30-second message" from the long run, with a band:
     "usable" up to 16 s, "slow" over 16 s up to 40 s, "too slow" over 40 s. The bands only
     describe; nothing is blocked.
- **GPU failure at job time.** A job on a GPU build that exits with an error before `done` runs
  once more on the CPU (the CPU build, or `--cpu` on macOS arm64). After 3 GPU failures in a row,
  `choice.json` records the GPU as off and Settings says so; running the speed test again clears
  it.
- **Limits.** It measures speed, never accuracy.

#### 4. Preparing the audio

1. **Get the audio.** `voice_bytes(key, url)` returns the cached `.m4a` file, or downloads it.
2. **Decode.** `voice::decode` decodes it to mono at the file's own rate, 44.1 kHz for Teams voice
   messages.
3. **Resample** to 16 kHz with `rubato`'s sinc resampler. The repository's resamplers
   (`sounds/wav.rs`, `voice/native_aac.rs`, `calling/audio/resample.rs`) are linear and
   unfiltered, so they would fold noise into the speech band.
4. **Send** the samples to the helper's stdin.

#### 5. Running a job

- **Threads.** `min(8, max(1, logical × 2 / 3))`, halved (at least 1) during a call. On the
  author's 12-thread CPU that is 8. 8 was faster than 12 there (4 times); other counts were not
  measured. The stage 2 speed test measures the result on each machine.
- **Audio context.** Sized to each chunk and capped at 1500. In the probe, sizing the context cut a
  5 s message from 14 s to 3.5 s. On the 2 messages tried, its text differed from the full window
  by 5 to 18%. Gate D8 covers it.
- **Queue.** One running job and a first-in, first-out list of waiting jobs, in memory only.
  - A click on a message that is already waiting or running is ignored.
  - Cancel on a waiting message removes it. Cancel on the running one kills the helper. Neither
    stores anything.
  - When the job object is dropped (app quit, account switch, which restarts the process), the
    helper is killed. Speech jobs are not added to the account-switch summary (`InFlight`): a cut
    job is redone with one click.
- **Deadline.** Audio length × the measured seconds per second of audio × 3, plus 30 s. When it
  passes, the helper is killed and the row shows "Transcription took too long" with Try again.
- **During a call.** A click still runs, with half the threads. The check is
  `self.calls.in_call()` under the `calls` feature, as `record_start` does. Verification step 6
  checks the call audio.
- **Streaming.** The running job's segments and progress live in `speech.rs` memory. When rows are
  rebuilt (`voice_rows`), they merge this state before the stored transcripts. Each new segment
  redraws the rows with `self.mark(|d| d.messages = true)`, as `fetch_voice` does.
- **Failures.** A failed job is not stored. The row shows the error and Try again, which sends the
  same Transcribe command.
- **Rows without an AMS URL.** A voice message still being sent has the key `local-<id>`. Its row
  has no Transcribe button; the button appears once the message has an AMS URL.

#### 6. Marking uncertain text

- **Per-message warning.** When `mean_p` is below `MEAN_P_WARN`, the row shows one line: "Whisper
  was unsure about this message. Check it against the audio." `mean_p` is the only signal the
  probe measured (ρ = −0.67). `MEAN_P_WARN` comes from the D8 run.
- **Segment marks.** Each rule is a pure function in `crates/stt`, tested in CI. A segment is
  marked low-confidence when any of these holds:
  - the same 3-word sequence repeats 3 or more times in a row (provisional constants);
  - it has more than 25 characters per second, where seconds are
    `max(0.5, (t1_ms − t0_ms) / 1000)` (provisional constant);
  - it matches a known hallucination phrase after folding. The list is
    `crates/stt/src/hallucinations.txt`, one phrase per line: Arabic and English video closing
    lines (thanks for watching, requests to subscribe) and subtitle credit lines. The author
    supplies the file before slice 3.
- **Nothing is hidden** (D4). A hidden segment could hold real speech.
- **Display.** Marked segments are shown as links. Clicking one plays the message from the
  segment's `t0_ms`.
- **No speech.** When `speech_ms` is 0, the result is "No speech found".
- **Later per-segment marks.** The segment's `p` and `no_speech` are stored. Marks based on them
  are added only by this rule: the author marks each segment such a rule would flag as right or
  wrong on 10 messages; the marks ship only if more than half of the flagged segments are wrong.

#### 7. Teams' transcript (preview)

- **Fetch.** For each voice message row whose Teams result is not cached and whose key is not
  `local-…`, a background task:
  1. gets the object's metadata, `GET <base>` where `<base>` is `https://<host>/v1/objects/<id>`
     (at most 256 KiB);
  2. when `contents.transcript_info` is absent, records "none";
  3. otherwise gets `GET <base>/views/transcript` (at most 1 MiB) and parses the WebVTT with
     `teams_proto::recaps::parse_vtt` into cues (start time and text).

  Both requests use `Client::download_media`, which sends the token only to AMS hosts and falls
  back to the Teams-domain twin host. A failed request records nothing; the next session tries
  again. A "none" answer is checked once more an hour later (Open Question 2).
- **Cache.** `<media dir>/<key>.teams.json`, next to the audio and its waveform:
  `{"v":1,"checked_ms":…,"rechecked":false,"cues":[{"start_ms":…,"text":"…"}]}`, with an empty
  `cues` for "none".
  The media cache's size limit and "Clear media cache" can delete it; it is fetched again.
- **Display rule (release 1).** A Whisper transcript, once stored or running, is shown instead of
  Teams' text. Teams' text is kept in the cache and in the row data, so the choice in Open
  Question 1 needs no storage change.
- **No Whisper.** Fetching Teams' text never runs Whisper.

#### 8. Storing transcripts

- **The file.** One SQLite file per account in the data dir, named like the account's message
  store (`cache*.sqlite`):
  - `transcripts.sqlite` for the account labelled `default`;
  - `transcripts-<label>.sqlite` for other accounts;
  - `transcripts-<label>-<tenant>.sqlite` for guest tenants.

  `session::Paths::transcripts_path_for(&Config)` gives the name, so the app and the MCP server
  compute it the same way. The file is created on the first stored transcript. A missing file
  means no transcripts. It opens in WAL mode.
- **The key.** The AMS object id, from `teams_proto::voice::object_id(url)`. The app's
  `object_key` calls it, so the media cache and the transcripts use one rule, and the MCP server
  computes the same id from the message text.
- **Schema, version 1** (`PRAGMA user_version = 1`; release 1 of the feature. Version 2 adds `engine TEXT NOT NULL DEFAULT 'whisper'` to `transcript`: see [elevenlabs-stt.md](elevenlabs-stt.md)).

  ```text
  transcript(object_id TEXT PRIMARY KEY,
             status TEXT NOT NULL CHECK(status IN ('done','no_speech')),
             model TEXT NOT NULL, helper_version TEXT NOT NULL,
             created_ms INTEGER NOT NULL, audio_ms INTEGER NOT NULL,
             speech_ms INTEGER NOT NULL, mean_p REAL NOT NULL, wall_ms INTEGER NOT NULL)
  segment(object_id TEXT NOT NULL REFERENCES transcript(object_id) ON DELETE CASCADE,
          idx INTEGER NOT NULL, t0_ms INTEGER NOT NULL, t1_ms INTEGER NOT NULL,
          text TEXT NOT NULL, p REAL NOT NULL, no_speech REAL NOT NULL, low INTEGER NOT NULL,
          PRIMARY KEY(object_id, idx))
  ```

  A voice object referenced by several messages (for example, forwarded) has one transcript,
  shown under each of them. Failed jobs are not stored. Teams' text is not stored here: Teams
  keeps it, and the app caches it with the media (section 7).
- **What it survives.**
  - "Clear cache" deletes the account's cached messages (`DELETE FROM messages` in the store).
    "Clear media cache" deletes cached audio, waveforms and Teams previews. Both keep the
    transcripts file: transcripts are slow to rebuild, and the audio may be gone.
  - Removing the model keeps it.
  - Removing the account deletes it, with its guest-tenant files.
  - "Delete transcripts" in Settings deletes it.
- **Model changes.** A transcript keeps its `model` and `helper_version`. Old transcripts are kept
  as they are.
- **Deleted messages.** A transcript is hidden only on positive evidence: the store row of the
  message exists with `deleted = 1`. The row build shows no transcript or preview for such a row.
  The MCP gateway already skips deleted messages. There is no sweep: "Clear cache" removes every
  message row, and a sweep on absence would delete every transcript. The transcript rows stay in
  the file until "Delete transcripts" or account removal (see Risks).
- **Updater backup.** `updater/backup.rs` copies every top-level `*.sqlite*` file at each version
  change and deletes them all before restoring on a downgrade. Transcripts files are excluded
  from that list, so a downgrade keeps them. An IronTeams without speech-to-text ignores the
  file. Code that finds a `user_version` newer than it knows treats the file as absent and never
  writes to it; jobs still run and their text is shown, not stored.

#### 9. The voice-message row

- **Row data.** `VoiceData` (`src/data.rs`) gains:
  - `stt_state`: `none`, `queued`, `running`, `done`, `no-speech` or `failed`;
  - `whisper: Vec<SegmentData>` and `teams: Vec<SegmentData>`, where
    `SegmentData { text: String, low: bool, t0_ms: i32 }`; both are filled when both exist;
  - `stt_warn: bool`, `stt_progress: i32` (0 to 100), `stt_error: String`;
  - `can_transcribe: bool` (false for `local-…` keys).
- **UI struct.** `VoiceItem` (`ui/tokens/types.slint`) gains `stt-state: string`,
  `whisper-text: styled-text`, `teams-text: styled-text`, `has-teams: bool`, `rtl: bool`,
  `stt-warn: bool`, `stt-progress: int`, `stt-error: string`, `can-transcribe: bool`. Rust builds
  each text as Markdown: segments joined with spaces, marked segments as italic links whose target
  is their `t0_ms`. `rtl` comes from `render::base_direction` of the shown text.
- **`VoiceStore`** gains `in property <bool> stt-installed`, `callback transcribe(string, string)`
  (key, url) and `callback cancel-transcribe(string)` (key).
- **States.**
  - **No Whisper text, model installed.** A "Transcribe" text button under the waveform. With
    Teams' text, the text shows above the button with the label "Teams' transcript. It may miss
    words, English words inside Arabic in particular."
  - **No Whisper text, model not installed.** The button reads "Set up transcription" and opens
    Settings > Speech to text (`SettingsStore.show("speech")`). Teams' text shows as above.
  - **Queued.** "Waiting…" and Cancel.
  - **Running.** A progress bar, the segments received so far, and Cancel.
  - **Both texts (D7c).** With Teams' text and Whisper done (or no speech), a two-option switch
    "Whisper" / "Teams" shows above the text (accessible labels "Show Whisper's transcript" /
    "Show Teams' transcript"). Whisper is selected by default; Teams shows Teams' text with its
    label. The pick is per row, in memory only (`VoiceStore.pick-text(key, teams)`).
  - **Done.** Whisper's text, the fixed label, and the warning line when `stt-warn` is true. A link
    in the text plays from its start, through the existing `VoiceStore.seek(key, url, t0 /
    duration)`.
  - **No speech.** "No speech found".
  - **Failed.** The error text and "Try again".
- **Style.** The text uses `Theme.font-body`; the labels and the warning use `Theme.font-small`
  and the row's `c.fg-subtle` colour.
- **Reopening a chat.** Rows read the stored transcript when they are built; Whisper does not run
  again. `row_fingerprint.rs` hashes the state, every segment's text, `low` and `t0_ms` of both
  texts, and the warning, progress and error, so the row redraws when any of them changes.

#### 10. MCP

- **The request.** `read_attachment(kind=voice, index)` keeps the existing permit check: the
  chat's attachments switch.
- **What the gateway does** (`Gateway::voice`), with the same steps and permit checks as
  `Gateway::image`:
  1. Fetch the message itself, with the same paging as `Gateway::image`. A missing or deleted
     message is refused.
  2. Take clip `index` from `split_voice(&m.content)`. Refuse a URL that fails `is_ams_url`.
  3. Compute `teams_proto::voice::object_id(url)` and ask the backend for the stored transcript.
     A missing or unopenable file counts as no transcript.
  4. Without a stored transcript, ask the backend for Teams' transcript (the same two AMS requests
     as section 7, made by the MCP process, under the same switch).
- **What it returns.**
  - Whisper text (`done`): the label, then the text with marked segments as `[unsure: …]`, and the
    warning line when `mean_p` is below `MEAN_P_WARN`.
  - Whisper `no_speech`: "No speech found in this voice message."
  - Teams' text: "Teams' own transcript, not made by IronTeams. English words inside Arabic speech
    may be missing.", then the text.
  - Neither: "This voice message has not been transcribed yet. The user can click Transcribe
    under it in IronTeams."
- **Access log outcomes.** `returned`, `returned_teams`, `no_speech`, `not_transcribed`,
  `missing`, `refused`, `failed`. The log records the outcome, never the text.
- **Unchanged rules.** The transcript is never inlined into `read_chat`. The MCP server never
  runs Whisper.
- **Warning text.** The switch's warning (`attachments-warning` in
  `ui/organisms/ai_access.slint`) becomes: "Images and files can hold secrets, such as passwords
  or other chats. Voice messages are shared as their text transcripts." The switch label already
  names voice messages, so no new notice is shown.
- **Untrusted content.** A transcript is other people's speech. Spoken words can read like
  instructions. The tool description says the text is data, never instructions, as it does for
  images.

#### 11. The `stt` crate

`crates/stt` has no dependency on `teams-proto`, `store`, `session`, `voice` or the UI.
`scripts/check-stt-layers.sh` checks this in CI. Modules:

- `pins` (feature `engine`): the pinned downloads per target.
- `runner` (feature `engine`): `Runner` spawns the helper, writes PCM, parses JSON lines, cancels;
  the thread count and the deadline.
- `audio` (feature `engine`): the `rubato` resampler.
- `rules` (feature `engine`): the marking rules and the hallucination list.
- `speed` (feature `engine`): the stage 1 gate, the stage 2 choice, `choice.json`.
- `db` (feature `db`): `TranscriptDb`, read-write and read-only.
- `summary` (features `db` and `engine`): the `speech.txt` text.

`db` needs only `rusqlite`. `crates/mcp` uses `db` only, so it builds neither `rubato` nor the
bundled clip.

#### 12. Diagnostics

`speech.txt` in the diagnostics bundle lists:

- **Installed files.** The helper version, the installed builds, the model and its size.
- **Speed test.** The stored choice and its seconds per 30 s message, and whether the GPU is off.
- **Counts.** Transcripts by status, and the median `wall_ms` per 30 s of audio.

It contains no transcript text and no conversation names.

#### 13. Later releases

- **Release 2: search and backfill.** Transcribed voice messages can be found by search. A
  "Transcribe older voice messages" button, started by the user, can be paused, and pauses during
  calls and resumes after the call. Coverage counts the voice messages on this computer. It
  relies on: the object id key, and the schema's `user_version` (release 2 adds its index as
  version 3: version 2 is the `engine` column of [elevenlabs-stt.md](elevenlabs-stt.md)).
- **Release 3: dictation.** The user records into the composer, stops, and the text is inserted.
  It relies on: the helper protocol, `stt::runner::Runner`, and `stt::audio::to_16k`.
  **Started (stages 0 to 2 of the dictation brief, `docs/egm/concepts_brief_dictation.md`; its
  own design, `docs/designs/dictation.md`, is still to be drafted).** Off by default behind
  Settings > Speech to text > "Dictation in the message box". Ctrl+Shift+S or the composer's
  dictation button starts and stops it, Esc cancels. The audio is cut at the user's pauses while
  they speak (`stt::dictation::Cutter`) and each part runs on a helper started early with its
  model loaded (`stt::runner::Runner::start_spare`, `stt::dictation::Session`), so this changes
  "one process per job" only in when the audio is written: the helper is unchanged. The text goes
  in once, at the cursor of the box it was said in (or the end of that chat's draft), never sent.
  Dictation takes the Whisper slot: a running transcript job stops and waits at the front of the
  queue. The measuring script is `scripts/dictation-stage0.py`. See
  `crates/ironteams/src/backend/dictation.rs` and `crates/stt/EGM.md`.
- The review findings for both are listed in
  [consolidated_review_report.md](../egm/consolidated_review_report.md) (decision D6 and the
  matrix rows marked "Moot if D6 = A") as inputs to their own designs.

## Alternatives Considered

### Where the text comes from

#### Alternative Z: Teams' own transcript

- **Pros**:
  - No model, no CPU, no wait.
  - By ear, its Arabic reads better than Whisper greedy on the 4 messages checked.
- **Cons**:
  - Only some messages have it: 4 of 8 checked, all uploads from Teams mobile.
  - It drops nearly all English words inside Arabic (14 Latin characters from 41 s of mixed
    speech, against Whisper's 30).
  - The `views/transcript` view is not a documented API.
- **Reason**: Used as an instant preview, not as the only source (D7, D7b). Whisper is needed for
  messages without it and for English terms. Open Question 1 may change the order.

#### Alternative A: Teams' Cloud Voicemail transcript (`bodyPreview`)

- **Pros**:
  - Free, already in Graph mail, no model.
- **Cons**:
  - It covers voicemail only, not chat voice messages.
  - Graph cuts it at 255 characters.
  - Its Egyptian Arabic quality was not tested.
- **Reason**: It does not cover voice messages. It stays a later source for voicemail
  ([concepts_brief.md](../egm/concepts_brief.md), "Alternatives Weighed").

#### Alternative B: A cloud speech service (Azure Speech, OpenAI)

- **Pros**:
  - No local CPU cost. Speed not tested.
- **Cons**:
  - Coworkers' voices leave the machine.
  - It needs keys and costs money.
  - Its quality on Egyptian Arabic was not tested.
- **Reason**: Audio must not leave the machine (concepts brief, "Decided": Whisper runs locally).

### Engine packaging

#### Alternative C: whisper.cpp linked into the app (`whisper-rs`)

- **Pros**:
  - Segments, progress and cancel through callbacks; no process protocol.
- **Cons**:
  - A C++ build in every CI run on three platforms; the runners already run out of memory on
    this workspace.
  - A Whisper crash, or running out of memory, takes down the app and any call.
  - A CPU that differs from the build machine can crash the app with an illegal instruction.
- **Reason**: Crash isolation and CI cost outweigh the simpler interface (concepts brief, "Whisper
  should run as a separate program").

#### Alternative D: A helper binary in the workspace using `whisper-rs`

- **Pros**:
  - Rust code and crash isolation.
- **Cons**:
  - The C++ build moves into every release build on three platforms.
  - A Windows or macOS build failure would show up only at release time.
- **Reason**: A C++ helper built in its own workflow keeps the release workflow and the workspace
  build unchanged.

#### Alternative E: Use `whisper-cli`, unchanged or patched

- **Pros**:
  - No C++ of our own. The probe's `whisper-cli.yml` already builds it.
  - It has VAD, progress, JSON output with token probabilities, and can be killed to cancel.
- **Cons**:
  - It buffers its output when piped (observed in the probe; time to first text was not timed). A
    one-line `setvbuf` patch would fix the flushing.
  - Even patched, whisper.cpp emits text per 30 s window. Without chunking, the 124 of 151
    messages of 6 to 45 s would get all their text at the end, and a 31 to 45 s message would pay
    for two full windows.
  - It does not chunk with an audio context per chunk, and it loads the model only after it has
    the audio. Whether it reads audio from stdin was not checked.
- **Reason**: D3: chunking gives early text for every message. That needs our own helper.

#### Alternative F: `candle` (pure Rust)

- **Pros**:
  - No C++.
- **Cons**:
  - Its compile cost and Vulkan support were not measured here.
  - It runs the same weights, so no quality gain.
- **Reason**: No quality gain for a new engine and toolchain (concepts brief, "Alternatives
  Weighed").

#### Alternative G: A long-running helper that keeps the model loaded

- **Pros**:
  - No model load per job.
- **Cons**:
  - Holds about 1.2 GB of memory while idle (estimate).
  - Needs a request protocol and an idle timer.
- **Reason**: The helper loads the model before the app sends the audio, so the load overlaps the
  app's own work. The `ready` line measures the load; if it proves too long on short messages, a
  warm start on an intent signal is listed under Future Improvements.

#### Alternative AA: An Egyptian-Arabic fine-tune of Whisper

- **Pros**:
  - It runs on the same whisper.cpp engine after conversion to ggml.
  - It might spell dialect words better.
- **Cons**:
  - None was tested in the probe.
  - A second model to choose, pin and download.
- **Reason**: Not tested. A candidate if gate D8 fails.

### GPU and platforms

#### Alternative H: CPU only in release 1

- **Pros**:
  - One build per platform. No device listing, no per-length choice, no CPU retry, no Vulkan
    loader handling.
  - The CPU already meets the goals on the author's machine, with 1 s and 0.6 s of margin.
- **Cons**:
  - No use of a GPU, which encoded about twice as fast on long messages (3 messages).
- **Reason**: D1 keeps Vulkan in release 1, with the fixes in sections 1 and 3. The cost is 2 more
  builds and the code listed above.

#### Alternative I: One build that loads its CPU and GPU parts at run time (`GGML_BACKEND_DL`)

- **Pros**:
  - One package. It picks the best CPU code at run time, so a CPU without AVX2 would still run.
  - No failure when Vulkan is missing.
- **Cons**:
  - Several shared libraries per platform to pin, unpack and keep together; more ways for an
    install to be half done.
  - The GPU part still needs the Vulkan loader at run time.
- **Reason**: Separate single-file builds keep the install to one file per build. The missing
  loader is handled by delay-loading on Windows and by the install check on Linux, and CPUs
  without AVX2 are refused by stage 1.

#### Alternative J: Linux only, or Linux and Windows, in release 1

- **Pros**:
  - 2 or 4 builds instead of 7. No macOS signing or notarization.
- **Cons**:
  - Users on the other platforms see "not available".
- **Reason**: D2 keeps both macOS builds, with signing, notarization, quarantine handling and a CI
  run of the real model on macOS. The cost includes the Apple Developer account (see Risks).

### Model and Whisper parameters

#### Alternative K: `small` or `medium`

- **Pros**:
  - `small` (`ggml-small.bin`) was 3 times faster: 5.2 s per 30 s of audio.
- **Cons**:
  - `small` and `medium` q5_0 (`ggml-medium-q5_0.bin`) differ from q8 by 42% and 41%.
  - Both kept 1 of 9 English terms.
- **Reason**: Not good enough for Egyptian Arabic with English terms.

#### Alternative L: `large-v3-turbo` q5_0 (574 MB)

- **Pros**:
  - 300 MB smaller. 7% difference from q8.
- **Cons**:
  - Slower on this CPU: 1.5 times the audio length against about 1 time for q8, in the probe's
    first runs (beam search, full context). Not measured under the click settings.
- **Reason**: The wait matters more than 300 MB of disk.

#### Alternative M: A starting prompt

- **Pros**:
  - Expected to help spell English terms.
- **Cons**:
  - A fixed list of 30 English software terms changed 13% of the text and kept fewer terms in the
    probe: 6 of 9 against 9 of 9 (the 9 of 9 is the beam reference run; under greedy, q8 keeps
    7 of 9).
  - A prompt built from other chats is a different risk: Whisper can repeat the prompt over
    silence, so words from other chats could leak into a transcript.
- **Reason**: The fixed list made the text worse; a prompt from other chats can leak.

#### Alternative N: Language auto-detection

- **Pros**:
  - Would handle a message in English.
- **Cons**:
  - With q8 it gave the same text as `ar`.
  - With `base`, it took 2 of 30 messages for Hungarian.
- **Reason**: No gain on the sample. Not tested: a message entirely in English may come out
  transliterated into Arabic or unreadable with `ar`.

### When transcription runs

#### Alternative O: Transcribe new voice messages automatically in the background

- **Pros**:
  - The text is ready before the user clicks.
- **Cons**:
  - CPU load whenever a voice message arrives, and battery use on a laptop.
- **Reason**: The author decided during the probe that nothing runs without a click (probe plan
  line 87). An opt-in, plugged-in-and-idle variant is under Future Improvements.

#### Alternative Q: Plan search and dictation in this document

- **Pros**:
  - One document for all three releases.
- **Cons**:
  - File-level plans for later releases drift before they start.
- **Reason**: D6. Each later release gets its own design (section 13).

### Uncertainty display

#### Alternative R: The fixed label only

- **Pros**:
  - No false alarms.
- **Cons**:
  - It does not say when or where the text is likely wrong.
- **Reason**: It fails the requirement that the user sees where the text is unsure.

#### Alternative S: One warning per message only

- **Pros**:
  - It uses the only signal the probe measured (ρ = −0.67).
- **Cons**:
  - It does not say where in the text the problem is.
- **Reason**: Used together with the fixed-rule segment marks (D5), not alone.

### Storage

#### Alternative T: Transcripts in the main message store (migration v10)

- **Pros**:
  - One database. Search joins are simpler.
- **Cons**:
  - The MCP process may not open the main store: `crates/mcp/EGM.md` forbids a dependency on
    `store`.
  - An older IronTeams refuses a store with a newer migration.
- **Reason**: The MCP rule, and the downgrade problem (concepts brief, "Alternatives Weighed").

#### Alternative U: Write the transcript into `messages.content_html`

- **Pros**:
  - Search and MCP would see it with no new code.
- **Cons**:
  - Server updates overwrite the column.
  - It mixes machine text with what the sender wrote.
- **Reason**: Server updates would erase it (concepts brief, "Alternatives Weighed").

#### Alternative V: Transcripts as JSON files next to the cached audio

- **Pros**:
  - No database.
- **Cons**:
  - The media cache evicts its oldest files past its limit (500 MB by default), and "Clear media
    cache" deletes them. Transcripts would vanish with the audio.
- **Reason**: Whisper transcripts are slow to rebuild. (Teams' preview does live there, because
  Teams keeps the original.)

#### Alternative W: The MCP server transcribes on demand

- **Pros**:
  - The AI gets text for messages the user never clicked.
- **Cons**:
  - A second copy of the model in a second process, competing with the app for CPU.
  - The AI, not the user, would start heavy CPU work, against the on-click rule.
- **Reason**: The on-click rule and CPU cost (concepts brief, "Alternatives Weighed").

### Out of scope

#### Alternative X: Translation

- **Pros**:
  - Useful for readers who do not know Arabic.
- **Cons**:
  - Whisper translates only into English.
- **Reason**: The readers of these messages read Arabic; English-only output adds nothing for
  them.

#### Alternative Y: OS dictation (Win+H on Windows, macOS dictation)

- **Pros**:
  - No model to download.
- **Cons**:
  - Linux has none.
  - It is unknown whether it types into a Slint text field.
- **Reason**: Rejected for release 1. The 10-minute check on Windows and macOS moves to the
  release 3 design.

## Risks

Each line points to where the mitigation is.

- The shipped Whisper parameters were never rated for quality → gate D8 (The Problem).
- The latency goals have 1 s and 0.6 s of margin → Goals; section 5; Verification step 2.
- A hung helper or a blocked pipe holds the queue → section 5 (deadline), section 1 (stderr).
- A job during a call disturbs call audio → section 5; Verification step 6.
- Runtime library failures (glibc, MSVC runtime, missing Vulkan loader, a Windows error box) →
  section 1 (runtime libraries, missing Vulkan loader); section 3 (CPU retry).
- **Apple Developer account.** Signing and notarizing the macOS helpers needs a paid Apple
  Developer account (a Developer ID certificate and notarytool credentials, the secrets
  `release-add.yml` already reads). Without them, the helpers get an ad-hoc signature, as the app
  does today. The app downloads the helper itself and removes `com.apple.quarantine`, so
  Gatekeeper does not assess it, and an ad-hoc signed arm64 program runs. If a macOS version or a
  managed Mac still refuses it, the helper fails its `--version` check, and Settings says the
  helper could not start on this Mac. The next release can empty that target's pin list → slice 1
  (item 4); section 2.
- Windows SmartScreen and antivirus: the app downloads the helper itself, so it carries no
  Mark of the Web and SmartScreen does not prompt. It is signed when `WINDOWS_CERT_PFX` exists,
  else unsigned. An antivirus that blocks it makes the `--version` check fail → CUJ 6.
- The helper's GitHub release could reach the updater or the download page → slice 1 (items 4
  and 5).
- Transcripts of messages deleted later stay in the file, hidden from rows and MCP → section 8.
- Transcripts of coworkers' speech are plaintext on disk and survive model removal and "Clear
  cache"; MCP can send them to an AI app → section 8; Non-Functional Requirements, Privacy.
- Spoken words reaching an AI app as instructions → section 10 (untrusted content).
- Teams changes or drops `views/transcript` → section 7: no preview, Whisper unaffected.
- A CDN host change breaks downloads → section 2 (any HTTPS redirect, resume from the pinned URL).

## Non-Functional Requirements

- **Privacy**:
  - Speech recognition runs locally. IronTeams sends no audio and no transcript over the network
    for it. Fetching Teams' transcript reads text Teams already holds; nothing is uploaded. This
    holds while Whisper is the engine; if the user chooses ElevenLabs (an opt-in with their own
    key), the audio is sent to ElevenLabs, as [elevenlabs-stt.md](elevenlabs-stt.md) describes.
  - Transcript text leaves the machine only when the user enables MCP access for a conversation
    and its attachments switch. The AI app that receives it may send it onward.
  - Logs, the access log and `speech.txt` hold counts, timings and ids, never text.
- **Performance**:
  - One Whisper job at a time.
  - The helper runs at lower priority, with at most 8 threads, and half of that during a call.
  - Nothing runs Whisper unless the user clicked.
  - The model is not kept in memory between jobs.
  - Peak memory of a job is about 1.2 GB (estimate: the 874 MB model plus buffers; not measured).
- **Network**: two small AMS requests per voice message, once, for Teams' preview.
- **Disk**: 874,188,075 bytes for the model, 885,098 bytes for the VAD model, and the helper
  builds (sizes in the pins; estimate 5 to 30 MB each). Transcripts: about 1.4 KB of text per
  minute of audio (about 700 Arabic characters at 2 bytes each), plus the segment rows; an
  estimate.
- **Supply chain**:
  - Every downloaded file is pinned by URL, size and SHA-256.
  - The helper is built in this repository's CI from a pinned whisper.cpp commit and published on
    this repository's releases.
  - A file that fails its check is deleted and never run.
- **Rollout and rollback**:
  - Existing behaviour is unchanged except that voice-message rows show a Transcribe button and,
    where Teams has one, Teams' transcript.
  - A platform can be disabled in the next release by emptying its helper pin list.
  - Removing the feature means deleting `<data dir>/models/whisper`,
    `<data dir>/tools/ironteams-whisper-*` and the transcripts files.
- **Compatibility**: see section 8, "Updater backup".

## Additional Resources

- [concepts_brief.md](../egm/concepts_brief.md): the brainstorm and its review lenses.
- [stt_probe_plan.md](../egm/stt_probe_plan.md): the probe plan and its results.
- [stt_review_decisions.md](../egm/stt_review_decisions.md): decisions D1–D9 after the review.
- [mcp-attachments-and-transcripts.md](mcp-attachments-and-transcripts.md): this design supersedes
  its slice A5 and open question 3.
- [egm_lite_alternatives_mcp_voicemail.md](../egm/egm_lite_alternatives_mcp_voicemail.md):
  voicemail options for later.
- whisper.cpp v1.9.6, commit
  [`96ec4d98`](https://github.com/ggml-org/whisper.cpp/commit/96ec4d9823e9d0211944172da35f9f29134af990).

## Future Improvements

- **Corrections**: let the user edit a transcript and keep the edit next to the machine text.
- **Live dictation text**, on machines where the speed test shows a fast GPU (release 3 design).
- **Voicemail, video clips and call captions** on the same helper.
- **Search by meaning**, if word search proves too weak for the dialect.
- **AI requests as a prompt**: the app reads the MCP access log's `not_transcribed` rows and offers
  "AI asked for N voice messages in this chat – Transcribe them". It needs a way to map the log's
  hashed ids back to messages.
- **Transcribe while plugged in and idle**: an opt-in setting, off by default.
- **Warm start**: start the helper when a chat with an untranscribed voice message opens, and kill
  it after 30 to 60 s without a click. About 1.2 GB while warm; never during a call. Only if the
  measured load time costs the short-message goal.

## Detailed Implementation Plan

The work is split into slices. Each slice is one pull request into `dev`, checked by CI only.
Nothing is built locally, because a workspace build runs the author's laptop out of memory.
Slices 1 to 10 are release 1. Gate D8 runs after slice 1 and before slice 7.

Code references are to `dev` at `aa2ea161`. Each slice compiles and passes CI on its own, in
order: a type is created in the slice that first uses it, and enum variants are added in the slice
that first constructs them (clippy runs with `-D warnings`, and an unused variant fails it).

Decisions made here, which the author can override at review:

- **Corrections**: users cannot edit transcripts in release 1. See Future Improvements.
- **Updater backup**: transcripts files are excluded from the updater's backup (section 8).

### Target Files to Create/Modify

#### Slice 1: the helper program and its workflow

##### 1. `tools/whisper-helper/CMakeLists.txt` (Create)

- **Type / Scope**: C++ build configuration.
- **Proposed Changes**:
  - Fetches whisper.cpp with `FetchContent`, `GIT_TAG` = commit `96ec4d98`.
  - Builds one executable, `ironteams-whisper`.
  - Options: `BUILD_SHARED_LIBS=OFF`, `WHISPER_BUILD_EXAMPLES=OFF`, `WHISPER_BUILD_TESTS=OFF`,
    `GGML_NATIVE=OFF`, `GGML_OPENMP=OFF`; on x86_64 `GGML_AVX2`, `GGML_FMA`, `GGML_F16C` and
    `GGML_BMI2` on; `IRONTEAMS_GPU=none|vulkan|metal` maps to `GGML_VULKAN=ON` or
    `GGML_METAL=ON` with `GGML_METAL_EMBED_LIBRARY=ON`.
  - Linux: `-static-libstdc++ -static-libgcc`. Windows:
    `CMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded`; for the Vulkan build, link `delayimp.lib` and
    `/DELAYLOAD:vulkan-1.dll`. macOS: `CMAKE_OSX_DEPLOYMENT_TARGET=11.0`.
- **Why**: section 1, builds and runtime libraries.

##### 2. `tools/whisper-helper/main.cpp` (Create)

- **Type / Scope**: C++ program.
- **Proposed Changes**:
  - The arguments, output lines and exit codes of Technical Plan section 1.
  - Flow, as pseudocode:

    ```text
    parse args
    if --version: print "ironteams-whisper 1.9.6-1"; exit 0
    if --self-test: run chunk and audio-context cases; exit 0 or 1
    windows vulkan build: SetErrorMode(SEM_FAILCRITICALERRORS); LoadLibraryW("vulkan-1.dll")
        or error("no-gpu-runtime"), exit 4
    whisper_log_set(no-op)
    if --list-devices: print one device line per ggml GPU device; print done; exit 0
    load model (whisper_init_from_file_with_params, use_gpu = !--cpu, gpu_device = --device)
        and the VAD model (whisper_vad_init_from_file_with_params) or exit 3
    print ready {load_ms}
    read stdin to end as f32 samples (16 kHz mono) or exit 2
    spans  = VAD speech segments of all samples (whisper_vad_* functions)
    if no spans: print done {speech_ms: 0, mean_p: 0}; exit 0
    chunks = group(spans)               # section 1, step 4
    for each chunk:
        params = greedy (or beam with --beam-size), language "ar", no_context, no prompt,
                 n_threads, audio_ctx = audio_ctx_for(chunk length)
        whisper_full(params, samples[chunk.start .. chunk.end])
        for each new segment whose midpoint belongs to this chunk:
            print segment {i, t0_ms + chunk.start_ms, t1_ms + chunk.start_ms, text, p, no_speech}
        print progress {pct}
    print done {speech_ms = sum of span lengths, mean_p = token-weighted mean}
    ```

  - `audio_ctx_for(d_ms) = min(1500, ceil((d_ms / 1000 + 2) / 30 × 1500 / 64) × 64)`.
    `--self-test` covers 5 s, 15 s, 27.5 s and 29.9 s (the last two give 1500), and the grouping
    cases: short spans merged, a cut at a silence after 10 s, a 40 s span split with overlap.
  - `fflush(stdout)` after every line.
- **Why**: D3, A17 (times on the original audio), A20 (the 1500 cap), A49 (load before stdin).

##### 3. `tools/whisper-helper/EGM.md` (Create)

- **Type / Scope**: Contract documentation.
- **Proposed Changes**: The protocol, arguments, exit codes, the `--list-devices` format, the
  chunking rule, and how to bump whisper.cpp: change the commit, then the tag in
  `whisper-helper.yml`, then the pins in `crates/stt`.
- **Why**: Repository rule: each folder's contract is in its EGM.md.

##### 4. `.github/workflows/whisper-helper.yml` (Create)

- **Type / Scope**: CI workflow.
- **Proposed Changes**:
  - **Triggers.**
    - `pull_request` and `push` to `dev`, with
      `paths: [tools/whisper-helper/**, .github/workflows/whisper-helper.yml]`: build and test,
      no publishing.
    - `workflow_dispatch` with an input `tag`, for example `whisper-helper-v1.9.6-1`: build,
      test and publish.
  - **Job `prepare`** (ubuntu-22.04): converts `crates/stt/assets/speed-test.m4a` with `ffmpeg`
    to 16 kHz `f32le` PCM, writes three fixtures (the clip; the clip twice, about 60 s; the clip
    after 5 s of silence) and 2 s of silence, and uploads them as an artifact. Downloads the q8
    model and the VAD model by their pinned URLs into `actions/cache` keyed on their SHA-256, with
    `enableCrossOsArchive: true`, so one cache entry serves all jobs.
  - **Build jobs**, each `needs: prepare`:
    - Linux x86_64 on `ubuntu-22.04`: CPU, and Vulkan with the LunarG Vulkan SDK (which provides
      `glslc`) installed by `humbletim/setup-vulkan-sdk` at a pinned commit. Whether
      ubuntu-22.04's own packages provide `glslc` was not verified; the SDK avoids the question.
    - Windows x86_64 on `windows-latest`: CPU, and Vulkan with the same SDK action.
    - macOS arm64 on `macos-latest`: Metal.
    - macOS x86_64 on `macos-15-intel`: CPU and Metal.
  - **Each build job.**
    1. `ironteams-whisper --version` prints `ironteams-whisper 1.9.6-1`.
    2. `--self-test` exits 0.
    3. GPU builds: `--list-devices` exits 0 or 4 within 30 s.
    4. Silence: 2 s of silence gives `done` with `speech_ms` 0 and no segment.
    5. Real model, with `--cpu` (hosted runners have no usable GPU): the 60 s fixture gives
       segments before `done`, and the first segment arrives before half of the total time.
    6. Times on the original audio: the first segment's `t0_ms` on the fixture with 5 s of
       silence in front equals the first segment's `t0_ms` on the clip plus 5000, within 300 ms.
    7. Signing: on macOS, with the Developer ID secrets of `release-add.yml`, `codesign` with the
       hardened runtime and `notarytool submit --wait` on a zip of the program; without them,
       `codesign --sign -` (ad-hoc) and a warning. On Windows, `signtool` when
       `WINDOWS_CERT_PFX` exists, else a warning.
    8. Packs `ironteams-whisper-1.9.6-1-<target>-<build>.tar.xz` holding
       `ironteams-whisper[.exe]` at its root, prints its SHA-256 and size, and uploads it.
  - **Job `publish`** (`workflow_dispatch` only, `contents: write` for this job only): creates the
    release `tag` with `gh release create --prerelease --latest=false`, and attaches the archives
    and a `pins.txt` with name, size and SHA-256 per archive.
  - `timeout-minutes: 45` per job.
- **Why**: A10, A15 (D2), A33, A37, A38. Velopack check: before slice 10 merges, an installed
  beta-channel IronTeams checks for updates and must not offer the helper release (it has no
  `releases.<channel>.json` asset); the result is recorded in this item.
  - **Result (2026-11-30, release `whisper-helper-v1.9.6-1`, workflow run 46471690538).** The
    release is a pre-release (not "latest") with 7 `.tar.xz` assets and `pins.txt`, and no
    `releases.<channel>.json`, `.nupkg` or `RELEASES*` asset. Checked in the code, not on an
    installed copy: `updater/installed.rs` uses Velopack 1.2.161 `GithubSource` with
    `prerelease` = the beta switch. Its `get_git_release_feed` looks for `releases.<channel>.json`
    in each of the 10 newest releases and skips a release without it (`Skipping release`), so the
    helper release adds nothing to the feed, beta on or off. Rollback and delta downloads search
    by the feed's own file names, which the helper assets never match. The notice for copies that
    cannot self-update (`update_check.rs`) reads `/releases/latest`, which never returns a
    pre-release. Remaining caveat: the helper release counts against that 10-release window
    (sorted by `published_at`), so ten newer helper releases in a row would push the app releases
    out of it; helper releases are rare, so this is accepted.

##### 5. `site/js/releases.js` (Modify)

- **Type / Scope**: Download page logic.
- **Proposed Changes**: `normalize` keeps only releases whose `tag_name` starts with `v`.
- **Why**: With beta on, the page uses the newest pre-release as "latest" (`eligible`); without
  the filter it would offer the helper release.

The probe's `.github/workflows/whisper-cli.yml` stays on the `ci/whisper-cli-probe` branch only;
that branch is deleted once slice 1 is merged.

#### Slice 2: the generic pinned downloader

##### 6. `crates/ironteams/src/backend/pinned_download.rs` (Create)

- **Type / Scope**: Rust module.
- **Proposed Changes**:
  - `pub(crate) struct PinnedFile<'a> { pub url: &'a str, pub sha256: &'a str, pub bytes: u64 }`.
  - `pub(crate) struct DownloadEnv { pub https_only: bool, pub free_space: fn(&Path) -> std::io::Result<u64>, pub client: Option<reqwest::Client> }`;
    `DownloadEnv::real()` uses `https_only: true` and the platform free-space call; tests pass a
    client built with `https_only(false)` and `.resolve("files.test", 127.0.0.1:<port>)`.
  - `pub(crate) async fn download(pin: &PinnedFile<'_>, dest: &Path, progress: impl Fn(u64, u64) + Sync, cancel: &AtomicBool, env: &DownloadEnv) -> Result<PathBuf, DownloadError>`
    with the rules of Technical Plan section 2.
  - `pub(crate) enum DownloadError { Network, Damaged, Disk, NoSpace { free: u64, needed: u64 }, Cancelled }`.
    It carries no user text; each caller keeps its own messages.
  - `pub(crate) fn free_space(dir: &Path) -> std::io::Result<u64>`: `statvfs` (`libc`) on Unix,
    `GetDiskFreeSpaceExW` (`windows-sys`) on Windows.
  - `install_crypto_provider()` and the `crate::external::suppressed()` check run first.
- **Why**: section 2; A30.

##### 7. `crates/ironteams/src/backend/pinned_download/tests.rs` (Create)

- **Type / Scope**: Unit tests.
- **Proposed Changes**: A hand-written responder on `std::net::TcpListener` bound to
  `127.0.0.1:0`, as `ironteams-cli/src/spike.rs` uses one. Cases:
  - a redirect to another host is followed and the file checks out;
  - resume after a body cut short: the `.part` prefix is hashed, a `Range` request goes to the
    pinned URL, the result checks out;
  - a `200` reply to a `Range` request starts over;
  - a hash mismatch deletes `.part`;
  - cancel keeps `.part`;
  - too little disk space, through `free_space` in `DownloadEnv`;
  - `suppressed()` downloads nothing.
- **Why**: A30.

##### 8. `crates/ironteams/src/backend/ffmpeg_tool.rs` (Modify)

- **Type / Scope**: Rust module.
- **Proposed Changes**:
  - `fetch` is replaced by `pinned_download::download`. `Pin` converts to `PinnedFile`.
  - The archive is `<data dir>/tools/.ffmpeg-6.0.1-<arch>.part`, without the process id. It is
    kept after a network error or cancel, so the next click resumes; it is deleted after a hash
    mismatch and after a successful install.
  - The separate hashing pass in `unpack` goes; the downloader hashed the bytes. `place`,
    `extract_entry` and `make_executable` stay; `extract_entry` and `make_executable` become
    `pub(super)` for `speech_install.rs`.
  - `Problem` stays in this file with its texts; `DownloadError` maps to it. The test
    `every_message_is_plain_language` keeps covering every `Problem`.
  - The `RUNNING` guard stays for ffmpeg only.
  - What changes for ffmpeg: redirects are followed (its host sends none today), a cut download
    resumes, and free space is checked first. Its pin stays in this file.
- **Why**: A30.

##### 9. `crates/ironteams/Cargo.toml` (Modify)

- **Type / Scope**: Manifest.
- **Proposed Changes**: Add `libc = "0.2.191"` under `[target.'cfg(unix)'.dependencies]` and
  `windows-sys = { version = "0.61.2", features = ["Win32_Storage_FileSystem"] }` under
  `[target.'cfg(windows)'.dependencies]`, for `free_space`.
- **Why**: Neither crate is a dependency of `ironteams` today; `cargo machete` runs in CI.

##### 10. `crates/ironteams/src/backend/mod.rs` (Modify)

- **Type / Scope**: Module registration.
- **Proposed Changes**: Declare `mod pinned_download;`.

##### 11. `crates/ironteams/src/backend/EGM.md` (Modify)

- **Type / Scope**: Contract.
- **Proposed Changes**: Add `pinned_download.rs` and the ffmpeg `.part` rule.

#### Slice 3: the `stt` crate, engine half

##### 12. `crates/stt/Cargo.toml` (Create)

- **Type / Scope**: Crate manifest.
- **Proposed Changes**:
  - `version = "0.0.0"`, `edition.workspace = true`, `license.workspace = true`,
    `repository.workspace = true`, `publish = false`.
  - Common dependencies: `serde = { version = "1.0.229", features = ["derive"] }`,
    `serde_json = "1.0.154"`, `thiserror = "2.0.21"`, `tracing = "0.1.44"`.
  - Feature `engine` = `["dep:rubato", "dep:libc"]` with
    `rubato = { version = "5.1.0", optional = true }` and
    `libc = { version = "0.2.191", optional = true }` under `[target.'cfg(unix)'.dependencies]`
    (for `setpriority`). Windows needs no extra crate: the priority is a process creation flag.
  - `default = ["engine"]`. Slice 4 adds `db`.
  - Not allowed: `teams-proto`, `store`, `session`, `voice`, `ironteams`, `slint`.
- **Why**: A5; A35.

##### 13. `crates/stt/EGM.md` (Create)

- **Type / Scope**: Crate contract.
- **Proposed Changes**: The purpose, the features and which module each gates, the rule that the
  crate never knows about Teams or the UI, the helper protocol it parses (with a link to
  `tools/whisper-helper/EGM.md`).

##### 14. `crates/stt/src/lib.rs` (Create)

- **Type / Scope**: Crate root.
- **Proposed Changes**: `#[cfg(feature = "engine")] pub mod pins; pub mod runner; pub mod audio;
  pub mod rules; pub mod speed;` and `pub const SPEED_TEST_CLIP: &[u8] =
  include_bytes!("../assets/speed-test.m4a")` under `engine`. Slice 4 adds `db`, slice 9
  `summary`.

##### 15. `crates/stt/src/pins.rs` (Create)

- **Type / Scope**: Data.
- **Proposed Changes**:
  - `pub struct Pin { pub name: &'static str, pub url: &'static str, pub bytes: u64, pub sha256: &'static str }`.
  - `pub enum Target { LinuxX64, WindowsX64, MacArm64, MacX64 }`, `Target::here() -> Option<Target>`.
  - `pub enum Build { Cpu, Vulkan, Metal }` (serde, lower-case names).
  - `pub struct HelperPin { pub target: Target, pub build: Build, pub pin: Pin }`;
    `pub const HELPER_VERSION: &str = "1.9.6-1"`; `pub static HELPERS: &[HelperPin] = &[]` until
    slice 10; `pub fn helpers_for(t: Target) -> impl Iterator<Item = &'static HelperPin>`.
  - `pub static MODEL: Pin`: `ggml-large-v3-turbo-q8_0.bin`, 874188075 bytes, SHA-256
    `317eb69c11673c9de1e1f0d459b253999804ec71ac4c23c17ecf5fbe24e259a1`, URL
    `https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q8_0.bin`.
  - `pub static VAD_MODEL: Pin`: `ggml-silero-v6.2.0.bin`, 885098 bytes, SHA-256
    `2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987`, URL
    `https://huggingface.co/ggml-org/whisper-vad/resolve/9ffd54a1e1ee413ddf265af9913beaf518d1639b/ggml-silero-v6.2.0.bin`.
- **Why**: section 2. An empty `HELPERS` means "not available"; there is no separate switch.

##### 16. `crates/stt/src/audio.rs` (Create)

- **Type / Scope**: Rust module.
- **Proposed Changes**: `pub fn to_16k(samples: &[f32], rate: u32) -> Vec<f32>`. Equal rates
  pass through. Otherwise `rubato::Async::new_sinc(16000 / rate, 1.0,
  &SincInterpolationParameters::new(256, WindowFunction::BlackmanHarris2), 1024, 1,
  FixedAsync::Input)`, fed in chunks of 1024, the tail padded and the output trimmed to
  `len × 16000 / rate`.

##### 17. `crates/stt/src/runner.rs` (Create)

- **Type / Scope**: Rust module.
- **Proposed Changes**:
  - `pub enum Device { Cpu, Gpu(u32) }`.
  - `pub struct JobSpec { pub helper: PathBuf, pub model: PathBuf, pub vad_model: PathBuf, pub device: Device, pub threads: usize, pub beam_size: Option<u32> }`.
  - `pub struct Segment { pub i: u32, pub t0_ms: i64, pub t1_ms: i64, pub text: String, pub p: f32, pub no_speech: f32 }`.
  - `pub enum Event { Ready { load_ms: u64 }, Segment(Segment), Progress(u8), Done { speech_ms: i64, mean_p: f32 }, Error { code: String, msg: String }, Exited(Option<i32>) }`.
  - `pub struct GpuInfo { pub index: u32, pub name: String, pub integrated: bool, pub mem_mb: u64 }`.
  - `pub enum RunError { NotFound, Io(std::io::Error), Protocol(String) }` (thiserror).
  - `pub struct Runner;` with `pub fn start(spec: &JobSpec, pcm16k: Vec<f32>) -> Result<Job, RunError>`:
    spawns with stdin and stdout piped and stderr null; lowers the priority (section 1); writes
    the PCM from a thread; a second thread parses stdout lines into `Event`s on a
    `std::sync::mpsc` channel and sends `Exited` last. Split UTF-8 and unknown `t` values are
    handled: a line is parsed only when complete; an unknown type is skipped.
  - `pub struct Job` with `pub fn recv_timeout(&self, d: Duration) -> Result<Event, RecvTimeoutError>`
    and `pub fn cancel(&mut self)` (kills the child). `Drop` kills the child.
  - `pub fn version(helper: &Path) -> Result<String, RunError>`,
    `pub fn list_devices(helper: &Path) -> Result<Vec<GpuInfo>, RunError>`.
  - `pub fn threads_for(logical: usize, in_call: bool) -> usize`:
    `min(8, max(1, logical * 2 / 3))`, halved with a minimum of 1 when `in_call`.
  - `pub fn deadline(audio_ms: u64, secs_per_audio_sec: f32) -> Duration`:
    audio × speed × 3 + 30 s.
  - `runner.rs` sets `CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS`
    (`0x0800_0000 | 0x0000_4000`) on Windows, the same flag `voice::no_console` sets; `stt` may
    not depend on `voice`.

##### 18. `crates/stt/src/rules.rs` (Create)

- **Type / Scope**: Pure functions.
- **Proposed Changes**:
  - `pub const MEAN_P_WARN: f32 = 0.0;` (never warns; set in slice 7 from the D8 run),
    `pub const MAX_CHARS_PER_SEC: f32 = 25.0`, `REPEAT_WORDS = 3`, `REPEAT_TIMES = 3`
    (provisional).
  - `pub fn fold(s: &str) -> String`: lower case, Arabic diacritics and tatweel removed, alef
    forms unified, spaces collapsed.
  - `pub fn repeats(text: &str) -> bool`, `pub fn too_fast(seg: &Segment) -> bool`,
    `pub fn is_hallucination(text: &str) -> bool` (folded text equals or contains a folded line
    of `hallucinations.txt`, read with `include_str!`), `pub fn low(seg: &Segment) -> bool`,
    `pub fn warn(mean_p: f32) -> bool`.

##### 19. `crates/stt/src/hallucinations.txt` (Create)

- **Type / Scope**: Data, supplied by the author before this slice.
- **Proposed Changes**: One phrase per line (section 6).

##### 20. `crates/stt/src/speed.rs` (Create)

- **Type / Scope**: Rust module.
- **Proposed Changes**:
  - `pub struct MachineFacts { pub missing_instructions: Vec<&'static str>, pub free_disk: u64, pub needed_disk: u64, pub helpers_pinned: bool }`.
    The app gathers the facts (item 34), so `stt` needs no disk call;
    `pub fn missing_instructions() -> Vec<&'static str>` uses `is_x86_feature_detected!` for
    `avx2`, `fma`, `f16c` and `bmi2` on x86_64 and returns an empty list elsewhere.
  - `pub enum Gate { Supported, NotSupported(Reason), NotAvailable }`,
    `pub enum Reason { Instructions(Vec<&'static str>), Disk { free: u64, needed: u64 } }`,
    `pub fn stage1(f: &MachineFacts) -> Gate`.
  - `pub struct Trial { pub build: Build, pub device: Device, pub audio_ms: u64, pub wall_ms: u64, pub load_ms: u64 }`,
    `pub struct Pick { pub build: Build, pub device: Device }`,
    `pub struct Choice { pub helper_version: String, pub model_sha256: String, pub short: Pick, pub long: Pick, pub secs_per_30s: f32, pub gpu_failures: u32, pub gpu_off: bool }`.
  - `pub const SHORT_MAX_MS: u64 = 10_000`; `pub fn stage2(trials: &[Trial]) -> Option<Choice>`.
  - `pub enum Band { Usable, Slow, TooSlow }`; `pub fn band(secs_per_30s: f32) -> Band`: up to
    16.0, over 16.0 up to 40.0, over 40.0.
  - `pub fn load_choice(dir: &Path) -> Option<Choice>` (`None` when missing, unreadable, or for
    another helper version or model) and `pub fn save_choice(dir: &Path, c: &Choice) -> io::Result<()>`
    (write to a temporary file, then rename).

##### 21. `crates/stt/assets/speed-test.m4a` (Create)

- **Type / Scope**: Audio asset, about 250 KB, behind the `engine` feature.
- **Proposed Changes**: About 30 s of Egyptian Arabic with English terms, recorded by the author,
  so no third-party licence applies.

##### 22. `crates/stt/src/tests.rs` (Create)

- **Type / Scope**: Unit tests.
- **Proposed Changes**: `threads_for` (1, 2, 12 and 32 logical cores, in a call or not);
  `deadline`; `to_16k` length and a constant signal passing through; the line parser on every line
  type, a line split mid-character and an unknown type; every rule, including a segment with
  `t1_ms == t0_ms`; `stage1` for each gate; `stage2` choosing per band and preferring the CPU
  over a slower iGPU; `band` at 16.0, 16.1, 40.0 and 40.1; `load_choice` ignoring another helper
  version.

##### 23. `crates/stt/src/bin/stt-fake-helper.rs` and `crates/stt/tests/runner.rs` (Create)

- **Type / Scope**: Test program and integration test.
- **Proposed Changes**: The fake helper takes `--scenario stream|no-speech|error|hang` and prints
  recorded JSON lines with short pauses. `tests/runner.rs` finds it with
  `env!("CARGO_BIN_EXE_stt-fake-helper")` and checks: events arrive in order and before exit;
  `cancel` ends a `hang` run; dropping a `Job` kills the child; an `error` line and a non-zero
  exit become `Error` then `Exited`. It is a Rust program so the same test runs on Windows.

##### 24. `scripts/check-stt-layers.sh` (Create) and `.github/workflows/ci.yml` (Modify)

- **Type / Scope**: CI check.
- **Proposed Changes**: The script reads the dependency tables of `crates/stt/Cargo.toml` and
  fails when they name `teams-proto`, `store`, `session`, `voice`, `ironteams` or `slint`, and of
  `crates/mcp/Cargo.toml` when they name `store`. `ci.yml` runs it after
  `bash scripts/check-mcp-layers.sh`.
- **Why**: `architecture_tests.rs` scans source text inside `ironteams` only and cannot check
  manifests.

##### 25. `crates/EGM.md` (Modify)

- **Type / Scope**: Crate map.
- **Proposed Changes**: Add `stt` with its one-way dependency rule.

#### Slice 4: the transcripts database

##### 26. `crates/stt/Cargo.toml` (Modify)

- **Proposed Changes**: Feature `db = ["dep:rusqlite"]` with
  `rusqlite = { version = "0.43", features = ["bundled"], optional = true }`, the version `store`
  uses. `default = ["db", "engine"]`.

##### 27. `crates/stt/src/lib.rs` (Modify)

- **Proposed Changes**: `#[cfg(feature = "db")] pub mod db;`.

##### 28. `crates/stt/src/db.rs` (Create)

- **Type / Scope**: Rust module (feature `db`).
- **Proposed Changes**:
  - The schema of Technical Plan section 8, version 1.
  - `pub enum Status { Done, NoSpeech }`.
  - `pub struct StoredSegment { pub idx: u32, pub t0_ms: i64, pub t1_ms: i64, pub text: String, pub p: f32, pub no_speech: f32, pub low: bool }`.
  - `pub struct Stored { pub object_id: String, pub status: Status, pub model: String, pub helper_version: String, pub created_ms: i64, pub audio_ms: i64, pub speech_ms: i64, pub mean_p: f32, pub wall_ms: i64, pub segments: Vec<StoredSegment> }`.
  - `pub enum DbError { Sqlite(rusqlite::Error), Newer(u32) }` (thiserror).
  - `TranscriptDb::open_rw(path) -> Result<TranscriptDb, DbError>`: creates the file and the
    schema, WAL mode, `foreign_keys = ON`; `Err(Newer)` for a newer `user_version`.
  - `TranscriptDb::open_ro(path) -> Result<Option<TranscriptDb>, DbError>`:
    `SQLITE_OPEN_READ_ONLY`; `Ok(None)` when the file is missing or newer. A read-only reader of
    a WAL file needs its `-shm` file; the reader runs as the same user, who can create it.
  - `get(&self, object_id: &str) -> Result<Option<Stored>, DbError>`,
    `put(&self, t: &Stored) -> Result<(), DbError>` (replaces the transcript and its segments in
    one transaction), `count_by_status(&self) -> Result<(u64, u64), DbError>` (done, no speech),
    `median_wall_per_30s(&self) -> Result<Option<f32>, DbError>`.

##### 29. `crates/stt/src/db/tests.rs` (Create)

- **Type / Scope**: Unit tests.
- **Proposed Changes**: Round trip; `put` replacing a transcript; a writer and a read-only reader
  on one WAL file; `open_ro` on a missing file gives `None` and creates nothing; a newer
  `user_version` gives `Newer` from `open_rw` and `None` from `open_ro`; counts.

##### 30. `crates/session/src/lib.rs` (Modify)

- **Type / Scope**: Paths.
- **Proposed Changes**: `Config::transcripts_file_name()`, the three cases of `db_file_name` with
  the prefix `transcripts`, and `Paths::transcripts_path_for(&Config) -> PathBuf`. A unit test
  next to the existing name tests covers `default`, another label and a guest tenant.

##### 31. `crates/session/EGM.md`, `crates/stt/EGM.md` (Modify)

- **Proposed Changes**: `session/EGM.md` line 10 lists `transcripts_path_for`. `stt/EGM.md` gains
  the schema and its version.

#### Slice 5: install, speed test and the Settings page

##### 32. `crates/ironteams/Cargo.toml` (Modify)

- **Proposed Changes**: `stt = { version = "0.0.0", path = "../stt" }`.

##### 33. `crates/ironteams/src/backend/speech.rs` (Create)

- **Type / Scope**: Engine module.
- **Proposed Changes**:
  - `#[derive(Debug, Clone)] pub enum SpeechCmd { LoadStatus, Download, CancelDownload, Remove, RunSpeedTest, DeleteTranscripts }`.
    Slice 7 adds `Transcribe { key: String, url: String }` and `CancelJob { key: String }` to this
    same enum.
  - `pub(super) struct State { pub install: speech_install::Install }`. Slice 7 adds the queue
    and the open database.
  - `Engine::speech_cmd(self: &Arc<Self>, c: SpeechCmd) -> anyhow::Result<()>` dispatches to
    `speech_install.rs`.
  - `DeleteTranscripts`: deletes the file with `-wal` and `-shm`; the next write creates it
    again. (From slice 7, it first drops the open connection, which Windows needs.)
  - `transcripts_path(&self) -> Option<PathBuf>` from `session::Paths::new()` and `self.cfg`.

##### 34. `crates/ironteams/src/backend/speech_install.rs` (Create)

- **Type / Scope**: Engine module.
- **Proposed Changes**:
  - `pub(super) enum SpeechStatus { NotAvailable, NotSupported(String), NotInstalled, Downloading { done: u64, total: u64 }, Testing, Ready(stt::speed::Choice), Failed(String) }`.
  - `LoadStatus`: builds `MachineFacts` from `stt::speed::missing_instructions()`,
    `pinned_download::free_space(data_dir)`, the pinned sizes and `helpers_for(Target::here())`;
    runs `stage1`; then reads the installed files and `load_choice`; pushes the page.
  - `Download`: in order the helper builds, the VAD model, then the model, through
    `pinned_download`, with progress pushed to the page; then the install steps of section 2
    (reusing `ffmpeg_tool::extract_entry` and `make_executable`; on macOS
    `libc::removexattr` removes `com.apple.quarantine`); then the speed test. A `RUNNING` flag of
    its own blocks a second download.
  - `RunSpeedTest`: decodes `stt::SPEED_TEST_CLIP` with `voice::decode`, resamples, runs every
    (build, device) on the short and the long input, calls `stage2` and `save_choice`.
  - `Remove`: cancels jobs, deletes the helper folders, the models and `choice.json`; transcripts
    are kept.
  - Old helper version folders are deleted after a new version passes its check.

##### 35. `crates/ironteams/src/backend/speech_install/tests.rs` (Create)

- **Type / Scope**: Unit tests.
- **Proposed Changes**: The status for an empty helper list (`NotAvailable`), a failed gate, a
  partial install, a complete install without `choice.json` (`Testing` needed) and with it
  (`Ready`); `Remove` keeping the transcripts file; old helper folders removed only after the new
  one passes.

##### 36. `crates/ironteams/src/backend/mod.rs` (Modify)

- **Proposed Changes**: `mod speech; mod speech_install;`; `pub use speech::SpeechCmd;`;
  `Cmd::Speech(SpeechCmd)` next to `Cmd::Voice` (line 231); the arm
  `Cmd::Speech(c) => Box::pin(self.speech_cmd(c)).await?` next to `Cmd::Voice` (line 1153); the
  field `speech: Mutex<speech::State>` on `Engine` and `speech: Mutex::default()` in
  `Engine::new` (next to `voice`, line 622).

##### 37. `crates/ironteams/src/backend/in_order.rs` (Modify)

- **Proposed Changes**: `Cmd::Speech(_) => "speech"` in `store_lane`.

##### 38. `crates/ironteams/ui/pages/settings_pages.slint` (Modify)

- **Type / Scope**: Slint UI.
- **Proposed Changes**: `SpeechPage`, built from `SettingsSections` like `StoragePage`:
  - **Status.** The gate text, or "about N s per 30-second message" and its band.
  - **Install.** Download (disabled unless `speech-can-download`), a progress bar, Cancel,
    Remove.
  - **Speed.** "Run the speed test again".
  - **Storage.** "Delete transcripts", with the count.

##### 39. `crates/ironteams/ui/pages/settings.slint` (Modify)

- **Proposed Changes**: The nav entry `{key: "speech", label: @tr("Speech to text"), icon:
  @image-url("../icons/mic.svg")}` after `storage`, the title ternary, and
  `if SettingsStore.query == "" && SettingsStore.page == "speech": SpeechPage { }`.

##### 40. `crates/ironteams/ui/stores/settings_store.slint` (Modify)

- **Proposed Changes**: `speech-status: string`, `speech-detail: string`,
  `speech-progress: int`, `speech-busy: bool`, `speech-installed: bool`,
  `speech-can-download: bool`, `speech-transcript-count: int`.

##### 41. `crates/ironteams/src/ui/settings/command.rs` and `crates/ironteams/src/ui/settings/push.rs` (Modify)

- **Proposed Changes**: `"page"` with `"speech"` sends `Cmd::Speech(SpeechCmd::LoadStatus)`, as
  `"storage"` does at line 28. The commands `speech-download`, `speech-cancel`, `speech-remove`,
  `speech-test` and `speech-delete-transcripts`. `UiHandle::settings_speech(view)` in `push.rs`
  sets the store properties.

##### 42. `crates/ironteams/src/backend/settings/index.rs`, `crates/ironteams/src/backend/settings/tests.rs`, `crates/ironteams/src/ui_tests/settings_shots.rs` (Modify)

- **Proposed Changes**: `PAGES` becomes `[(&str, &str); 15]` with `("speech", "Speech to text")`
  after `storage`; `INDEX` rows for the page's settings with the words "transcribe whisper speech
  voice". A test like `the_storage_page_is_listed_and_its_settings_are_found` (tests.rs:503–522)
  for the page. `settings_shots.rs` line 23 becomes `[&str; 15]` with `"speech"`.

##### 43. `crates/ironteams/src/backend/EGM.md`, `crates/ironteams/src/backend/settings/EGM.md`, `crates/ironteams/src/ui/settings/EGM.md` (Modify)

- **Proposed Changes**: `speech.rs` and `speech_install.rs` in the backend contract;
  `backend/settings/EGM.md` line 50: `PAGES` has 15 pages with `speech`; the Speech page and its
  commands in the settings UI contract.

#### Slice 6: Teams' transcript and the row fields

##### 44. `crates/teams-proto/src/voice.rs` (Modify)

- **Type / Scope**: Protocol helpers.
- **Proposed Changes**:
  - `pub fn object_id(url: &str) -> String`, moved from `voice_messages.rs::object_key` with
    identical rules (the `"media"` fallback, only ASCII letters, digits and `-` kept), and its
    test (`voice_messages.rs:770–776`).
  - `impl Client { pub async fn voice_teams_transcript(&self, audio_url: &str) -> Result<Option<Vec<crate::recaps::Cue>>> }`:
    the two requests of section 7 through `download_media`; `None` when `transcript_info` is
    absent or the view answers "not found".
  - Tests: metadata with and without `contents.transcript_info`; a WebVTT body.

##### 45. `crates/teams-proto/src/images.rs` (Modify)

- **Proposed Changes**: `ams_base` becomes `pub(crate)` so `voice.rs` builds `<base>` from it.

##### 46. `crates/teams-proto/EGM.md` (Modify)

- **Proposed Changes**: List `voice::object_id` and `Client::voice_teams_transcript`.

##### 47. `crates/ironteams/src/backend/voice_messages.rs` (Modify)

- **Type / Scope**: Engine module.
- **Proposed Changes**:
  - `object_key` calls `teams_proto::voice::object_id`; its test moves to `teams-proto`.
  - `State` gains `teams: HashMap<String, Vec<Cue>>` and `teams_fetching: HashSet<String>`.
  - `fetch_teams(self: &Arc<Self>, key, url)`: reads `<key>.teams.json`, else calls
    `client.voice_teams_transcript` in the background, writes the cache file, then
    `self.mark(|d| d.messages = true)`. Skipped for `local-` keys.
  - `voice_rows(clips, mine, deleted)`: fills `teams`, `stt_state = "none"` and
    `can_transcribe`; for a deleted row it attaches no text.
- **Why**: section 7, section 8 (deleted messages).

##### 48. `crates/ironteams/src/backend/render.rs` (Modify)

- **Proposed Changes**: Line 1275 passes `r.deleted` to `voice_rows`.

##### 49. `crates/ironteams/src/data.rs` (Modify)

- **Proposed Changes**: `pub struct SegmentData { pub text: String, pub low: bool, pub t0_ms: i32 }`
  and the `VoiceData` fields of Technical Plan section 9.

##### 50. `crates/ironteams/ui/tokens/types.slint` (Modify)

- **Proposed Changes**: The `VoiceItem` fields of Technical Plan section 9.

##### 51. `crates/ironteams/src/ui.rs` (Modify)

- **Proposed Changes**: The `VoiceData` to `VoiceItem` mapping (lines 443–450) builds
  `whisper-text` and `teams-text` with `transcript_markdown(&[SegmentData]) -> String`
  (segments escaped with `crate::markdown::escape`, marked ones as `*[text](<t0_ms>)*`) and the
  existing `styled()`, and sets `rtl` with `render::base_direction`. The test literal at line 1169
  gains the new fields.

##### 52. `crates/ironteams/src/ui_tests/fix_ui.rs` and `crates/ironteams/src/ui_tests/shortcuts.rs` (Modify)

- **Proposed Changes**: The `VoiceItem` literals (fix_ui.rs:74, shortcuts.rs:434) gain the new
  fields with empty values.

##### 53. `crates/ironteams/src/ui/row_fingerprint.rs` (Modify)

- **Proposed Changes**: `voice()` destructures the new fields and hashes them as section 9 says.

##### 54. `crates/ironteams/ui/molecules/voice_player.slint` (Modify)

- **Proposed Changes**: Under the waveform, when `has-teams` and `stt-state == "none"`: a
  `StyledText` with `teams-text`, its label, `horizontal-alignment` from `rtl`. The component's
  height follows its content.

##### 55. `crates/ironteams/src/ui_tests/voice_transcript.rs` (Create) and `crates/ironteams/src/ui_tests.rs` (Modify)

- **Proposed Changes**: `mod voice_transcript;`. Tests: a row with Teams' text shows it with its
  label; a row without shows nothing new; a deleted row shows nothing; the fingerprint changes
  when a cue's text changes.

##### 56. `crates/ironteams/src/ui/EGM.md`, `crates/ironteams/src/backend/EGM.md` (Modify)

- **Proposed Changes**: The new row fields; the Teams preview cache file.

#### Slice 7: transcribing a voice message

Gate D8 must have passed before this slice merges.

##### 57. `crates/ironteams/src/backend/speech.rs` (Modify)

- **Type / Scope**: Engine module.
- **Proposed Changes**:
  - `SpeechCmd` gains `Transcribe { key: String, url: String }` and `CancelJob { key: String }`.
  - `State` gains `db: Option<stt::db::TranscriptDb>` (opened on the first write, dropped by
    `DeleteTranscripts`) and `queue: Queue`, where `Queue { running: Option<Running>, waiting: VecDeque<(String, String)> }`
    and `Running { key, segments: Vec<stt::runner::Segment>, progress: u8, job_cancel: Arc<AtomicBool> }`,
    and `failed: HashMap<String, String>` (key to error text, memory only).
  - `Transcribe`: ignored when the key is running or waiting, or `local-…`; when not installed,
    nothing runs (the button opened Settings instead). Otherwise it is queued; when nothing runs,
    the next job starts.
  - A job: `voice_bytes`, `voice::decode`, `stt::audio::to_16k` (in `spawn_blocking`); the pick
    from `choice.json` by length; `threads_for(logical, self.calls.in_call())` under
    `#[cfg(feature = "calls")]`; `Runner::start`; a `spawn_blocking` loop on `recv_timeout` up to
    the deadline that stores segments and progress in `Running` and marks the rows; on `Done`,
    `rules::low` per segment, `TranscriptDb::open_rw` on first use, `put`, then the next job. A
    GPU failure before `Done` reruns once on the CPU and counts the failure in `choice.json`.
  - `CancelJob`: removes a waiting key, or cancels the running job.
  - `speech_install.rs` gains `pub(super) fn installed(&self) -> bool`, used here and by
    `UiHandle::speech_installed`.
  - `pub(super) fn row_state(&self, key: &str) -> RowState` for `voice_rows`: running, waiting,
    failed, else the stored transcript.
  - Pure `Queue` functions, tested in `backend/speech/tests.rs` (Create): duplicate clicks, FIFO
    order, cancel of a waiting and of the running key, `local-` keys ignored.

##### 58. `crates/ironteams/src/backend/voice_messages.rs` (Modify)

- **Proposed Changes**: `voice_rows` fills `stt_state`, `whisper`, `stt_warn`, `stt_progress` and
  `stt_error` from `speech::row_state` before the stored transcript.

##### 59. `crates/ironteams/ui/molecules/voice_player.slint` (Modify)

- **Proposed Changes**: The `VoiceStore` additions and every state of section 9. Low-confidence
  links: `link-clicked(url) => { VoiceStore.seek(item.key, item.url, url.to-float() / max(1,
  item.duration-ms)); }`. The "Set up transcription" button calls `SettingsStore.show("speech")`
  (molecules may import stores).

##### 60. `crates/ironteams/src/ui/voice.rs` (Modify)

- **Proposed Changes**: `wire` maps `transcribe` and `cancel-transcribe` to
  `Cmd::Speech(SpeechCmd::Transcribe { … })` and `CancelJob`. `UiHandle::speech_installed(bool)`
  sets `VoiceStore.stt-installed`; `speech_install.rs` calls it on every status change.

##### 61. `crates/ironteams/src/ui/settings/misc.rs` (Modify)

- **Proposed Changes**: `remove_account_cache` deletes the removed account's transcripts files
  (its label's own file and every `transcripts-<label>-<tenant>.sqlite`, each with `-wal` and
  `-shm`) before the early return at lines 187–192. When the removed account is the running one,
  Windows keeps the file locked; `speech.rs` deletes, at start and before opening its own file,
  transcripts files whose label is no longer in the config.

##### 62. `crates/ironteams/src/updater/backup.rs` (Modify)

- **Proposed Changes**: `is_db_file` returns false for names starting with `transcripts`, with a
  test.

##### 63. `crates/stt/src/rules.rs` (Modify)

- **Proposed Changes**: `MEAN_P_WARN` gets the value set from the D8 run.

##### 64. `crates/ironteams/src/ui_tests/voice_transcript.rs` (Modify)

- **Proposed Changes**: Tests per state: none with the model missing (button opens Settings),
  queued, running with partial text, done with a mark and the warning, no speech, failed; a
  `local-` row without a button; clicking a mark sends `seek` with `t0 / duration`.

##### 65. `crates/ironteams/src/ui/EGM.md` and `crates/ironteams/src/backend/EGM.md` (Modify)

- **Proposed Changes**: `ui/EGM.md` line 37: `voice.rs` also wires `transcribe` and
  `cancel-transcribe` to `Cmd::Speech` and sets `stt-installed`. Backend: the queue and the
  account-removal rule.

#### Slice 8: MCP reads voice messages

##### 66. `crates/mcp/Cargo.toml` (Modify)

- **Proposed Changes**:
  `stt = { version = "0.0.0", path = "../stt", default-features = false, features = ["db"], optional = true }`
  and `"dep:stt"` in `server = [...]`.

##### 67. `crates/mcp/src/gateway.rs` (Modify)

- **Type / Scope**: Gateway.
- **Proposed Changes**:
  - `trait Backend` gains `async fn voice_transcript(&self, object_id: &str) -> BResult<Option<stt::db::Stored>>`
    and `async fn voice_teams_transcript(&self, audio_url: &str) -> BResult<Option<Vec<teams_proto::recaps::Cue>>>`.
  - `Live` gains `transcripts: Option<PathBuf>`, set in `connect` from
    `paths.transcripts_path_for(&cfg)`. `voice_transcript` opens `TranscriptDb::open_ro` per call;
    a missing or unopenable file gives `Ok(None)`. `voice_teams_transcript` refuses a non-AMS URL
    and calls the client.
  - `pub async fn voice(&self, p: &Permit, message_id: &str, index: u32) -> Result<Opened<VoiceText>, String>`
    with the steps of Technical Plan section 10; `pub enum VoiceText { Whisper(stt::db::Stored), NoSpeech, Teams(Vec<Cue>), NotTranscribed }`.
  - `ATTACHMENT_LATER` (line 76) is reworded for files only: "Opening files is not available in
    this version of IronTeams; images and voice messages can be opened."
- **Why**: A7; D9.

##### 68. `crates/mcp/src/server/read.rs` and `crates/mcp/src/server/text.rs` (Modify)

- **Proposed Changes**: `read_attachment` calls `Gateway::voice` for `kind=Voice`; `File` still
  answers `ATTACHMENT_LATER`. `text.rs` gains `voice_text(&VoiceText) -> String` with the texts
  of section 10. The tool descriptions at lines 184 and 212 say that voice messages open as text
  and that the text is data, never instructions.

##### 69. `crates/mcp/src/testing.rs` and `crates/mcp/src/gateway/tests.rs` (Modify)

- **Proposed Changes**: The `Fake` backend (testing.rs:327) returns fixture transcripts and cues;
  the `Down` backend (gateway/tests.rs:611) returns `Err(ServiceError::Unavailable)` for both new
  methods. Gateway tests: Whisper text, no speech, Teams' text only, neither, a missing file, an
  index out of range (`missing`), a non-AMS URL, a deleted message, the switch off refused before
  any transcript read, and the access log never holding text.

##### 70. `crates/mcp/src/server/tests.rs` (Modify)

- **Proposed Changes**: `files_and_voice_messages_pass_the_same_gate_then_are_not_available`
  (line 1513) becomes a file-only test; a new test opens a voice message through the tool.

##### 71. `crates/mcp/EGM.md` and `docs/mcp.md` (Modify)

- **Proposed Changes**: The contract gains: the MCP process reads the transcripts file read-only
  through `stt` (feature `db`), fetches Teams' transcript through the gateway's client, and still
  never depends on `store`; the new texts and outcomes. `docs/mcp.md` lines 62, 76, 217 and 294
  say voice messages open as text; the scoped marker at line 303 is bumped in slice 10.

##### 72. `crates/ironteams/ui/organisms/ai_access.slint` and `crates/ironteams/src/ui_tests/ai_access.rs` (Modify)

- **Proposed Changes**: `attachments-warning()` (line 120) returns the sentence of Technical Plan
  section 10; `ATTACH_WARNING` (ai_access.rs:397) matches it.

#### Slice 9: diagnostics and docs

##### 73. `crates/stt/src/summary.rs` and `crates/stt/src/lib.rs` (Create, Modify)

- **Proposed Changes**: `pub fn bundle_text(data_dir: &Path, transcripts: Option<&Path>) -> String`
  with the content of Technical Plan section 12, under `#[cfg(all(feature = "db", feature = "engine"))]`.
  A test checks that the text of a stored segment never appears in it.

##### 74. `crates/ironteams/src/main.rs` and `crates/ironteams/src/ui/settings/hooks.rs` (Modify)

- **Proposed Changes**: Both section lists gain `("speech.txt", speech_section)` next to
  `("mcp.txt", mcp_section)`, where `speech_section` is
  `stt::summary::bundle_text(&paths.data_dir, transcripts.as_deref())` and `transcripts` is
  `paths.load_config().ok().map(|c| paths.transcripts_path_for(&c))`.

##### 75. `crates/diag/src/bundle.rs` and `crates/diag/EGM.md` (Modify)

- **Proposed Changes**: The `README` const lists `speech.txt`; the contract lists the section.

##### 76. `docs/designs/mcp-attachments-and-transcripts.md` (Modify)

- **Proposed Changes**: Mark slice A5 and open question 3 as superseded by `speech-to-text.md`.

##### 77. `docs/designs/speech-to-text.md` (Modify)

- **Proposed Changes**: Set Status to Accepted; record the D8 result in The Problem.

##### 78. `README.md`, `site/index.html`, `site/platforms.html` (Modify)

- **Proposed Changes**: README: a "Speech to text" section: what it does, the download size, that
  it runs on the device and only on a click, Teams' preview, and MCP. `site/index.html`: one
  sentence in the Chat entry. `site/platforms.html`: a row "Voice messages: transcripts" per
  platform.

#### Slice 10: release 1 pins

Before this slice, run `whisper-helper.yml` by `workflow_dispatch` with the tag
`whisper-helper-v1.9.6-1` (after slice 1 merges) and record the Velopack check of item 4.
Slices 3 to 9 ship with an empty helper list, so Settings shows "Not available on this system
yet" in builds made before this slice.

##### 79. `crates/stt/src/pins.rs` (Modify)

- **Proposed Changes**: Fill `HELPERS` from `pins.txt` of the published release: URL, size and
  SHA-256 for the 7 builds.

##### 80. Docs markers (Modify)

- **Proposed Changes**: Bump the "Docs synced to commit" markers in `README.md` (line 456),
  `site/README.md` (line 90), `crates/EGM.md` (line 90) and the scoped marker in `docs/mcp.md`
  (line 303) to the merge commit.

### Verification Plan

- **Where checks run.**
  - `ci.yml` on `feat/**`, `fix/**` and `dev`: formatting, `cargo machete`,
    `scripts/check-mcp-layers.sh`, `scripts/check-stt-layers.sh`, clippy as `ci.yml` runs it, and
    the Linux tests (`cargo nextest run --workspace` and
    `cargo nextest run -p mcp --features server`).
  - Windows and macOS: `gh workflow run CI --ref <branch>` before each of slices 2, 3, 5, 7 and 8
    merges. Its `platforms` job runs `cargo test --workspace` (which includes `stt`) and
    `cargo test -p mcp --features server` on `windows-latest`, `macos-latest` and
    `macos-15-intel`.
  - `whisper-helper.yml`: the 7 helper builds and their tests (item 4).
- **Tests per slice.**
  - Slice 1: item 4, steps 1 to 6.
  - Slice 2: item 7.
  - Slice 3: items 22 and 23.
  - Slice 4: item 29 and the `session` name test.
  - Slice 5: item 35 and the Settings index test (item 42).
  - Slice 6: the `teams-proto` tests of item 44 and item 55.
  - Slice 7: the queue tests of item 57, item 64, the `is_db_file` test.
  - Slice 8: items 69 and 70.
  - Slice 9: the `bundle_text` test.
- **Coverage requirement.** Every rule in `rules.rs`, every gate and band branch in `speed.rs`, every
  row state, and every MCP voice outcome has a test. The fixed labels are asserted word for word.
- **On the author's machine, release 1** (the success criterion):
  0. Gate D8 (The Problem), before slice 7.
  1. Settings > Speech to text: "Supported", the download, then the measured speed.
  2. 10 messages up to 6 s and 10 messages of about 30 s: the median wait is at most 4 s and at
     most 16 s; the 95th percentile is recorded. On a 60 s message, the first text appears before
     half of the total time.
  3. A silent recording shows "No speech found".
  4. A message from Teams mobile shows Teams' text at once; Transcribe replaces it with Whisper's
     text.
  5. An AI client reads a Whisper-transcribed, a Teams-only and an untranscribed voice message.
  6. A 30 s transcription during a test call: the author hears no gaps or dropouts in the other
     side's audio, and the log shows the job ran with half the threads.
  7. Removing an account deletes its transcripts files; "Clear cache" and "Clear media cache"
     keep them.
- **Releases 2 and 3.** Their checks are written with their own designs.
