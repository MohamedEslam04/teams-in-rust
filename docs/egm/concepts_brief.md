# On-device speech-to-text with Whisper

* **Author:** Mohamed Eslam
* **Date:** 2026-11-30

## Overview

IronTeams turns speech into text on the user's own computer, using OpenAI's Whisper model. The
user downloads the model with one button. Before that download, a speed test on their machine
says whether the feature will be usable there. No audio leaves the machine.

The user's goals, in order:

1. **Voice messages.** Read a voice message instead of listening to it. Most are about 30
   seconds long, many are 3 to 5 seconds, and some run 1.5 to 2 minutes. The transcript appears
   under the message, with a warning when parts may be wrong. AI tools can read the same
   transcript through IronTeams' MCP server.
2. **Search.** Find something said in an older voice message when the user does not remember
   the exact words.
3. **Dictation.** Talk into the message composer and see the text appear.

The audio is mostly Egyptian Arabic with English software words mixed in ("ابعتلي الـ PR على
الـ branch"). The feature succeeds when the user updates to the new release on their own machine
(i5-12450HX, 15 GB RAM, RTX 2050) and it works.

Later: voicemail, video clips and call captions. Translation is not a priority.

## Analysis

Seven review lenses looked at the idea: design, codebase details, scope, comprehension,
implementation readiness, structure, and inventive. Their combined view follows.

### Nobody has measured the main risk

- **The open question.** No one has checked whether Whisper produces usable text for Egyptian
  Arabic mixed with English. If it does not, all three goals fail together.
- **The old answer no longer applies.**
  - The earlier design ([mcp-attachments-and-transcripts.md](../designs/mcp-attachments-and-transcripts.md))
    assumed a 150 MB model. That is Whisper `base`, which is weak on dialect.
  - The candidate now is `large-v3-turbo`, quantized: about 550 MB, and larger at higher
    precision.
- **First step: a private probe before any product code.**
  - CI builds a small standalone whisper.cpp program, kept outside the workspace.
  - The user runs it on 25 to 30 of their own voice messages:
    - short, medium and long ones;
    - plus three clips of silence or noise.
  - The user writes down what each message actually says. Arabic is written in Arabic script,
    English terms in Latin script.
  - **It measures:**
    - character error rate, after the same Arabic folding the store's search uses;
    - whether the English terms come out right;
    - hallucinations on the silent clips;
    - speed on CPU and GPU.
  - **It compares:**
    - several model sizes;
    - a forced `ar` language against auto-detect;
    - a starting prompt of software terms against none.
  - **Suggested pass mark:** median character error rate at or below 25%, and at least 80% of
    messages rated usable by the user.
  - **Privacy:** the audio stays on the user's machine and is never uploaded to CI.
- **A cheap check before the probe.** `teams-proto/src/ams.rs` mentions a `transcript_info`
  slot that Teams adds to voice messages. If Teams already puts text there, it is free and gives
  a baseline to compare Whisper against.

### The three goals should not ship together

All seven lenses agree. The goals share one engine, but each has a different design:

- **Voice-message transcripts** are a batch job.
- **Search** needs a new table and background CPU work.
- **Dictation** needs low delay, the microphone (which a call may be using), and edits to a text
  field the user is also typing in.

Shipping all three at once means the first update tests everything together. Dictation is the
riskiest of the three and reuses the least. Search is cheap once transcripts are stored.

### Whisper should run as a separate program

- **Linking whisper.cpp into the app (`whisper-rs`)** adds a C++ build to every CI run on three
  platforms. The runners already run out of memory on this workspace. It also brings new risks:
  - crashes with an illegal instruction on CPUs that differ from the build machine;
  - extra runtime libraries that the AppImage and the macOS bundle may not carry;
  - Windows and macOS failures that show up only at release time.
- **A separate whisper.cpp program is safer.**
  - It is built once per whisper.cpp version in its own workflow, published on the project's own
    release, and pinned with SHA-256 like ffmpeg.
  - It adds nothing to the workspace build.
  - A crash, or running out of memory on a long clip, cannot take down the app or a call.
  - Cancelling a job means killing the process.
  - Lowering its CPU priority is simple.
- **Costs of the separate program:**
  - a small process protocol (JSON output, timeouts);
  - one build per OS and processor type;
  - macOS signing.
- **`candle` (pure Rust)** has the heaviest compile and no quality advantage.
- **GPU:** release 1 runs on CPU only. A Vulkan build, which covers both NVIDIA and Intel, can
  come later.

### The ffmpeg download code needs work before it can fetch a model

`ffmpeg_tool.rs` already has the right safety pattern:

- no download without a click;
- a pinned SHA-256 and exact size;
- a temporary file, then a rename.

It cannot download a 0.5 to 1.6 GB model as written:

- **Redirects.** It refuses all redirects, and both Hugging Face and GitHub release downloads
  redirect to a CDN, so the first request fails.
- **No resume.** It deletes the partial file and names it after the process id.
- **Double hashing.** It reads the file twice to hash it.
- **Missing pieces:**
  - a Cancel option;
  - a free-space check;
  - a progress bar.

The fix is to extract one generic pinned download that ffmpeg also uses, and to put Download,
Cancel and Remove in Settings. The model lives in `<data dir>/models/whisper/`, shared by all
accounts.

### Audio preparation

- **Resampling.** Whisper needs 16 kHz mono audio. `voice::decode` already gives mono, but at
  44.1 or 48 kHz.
- **The repository's resamplers do not filter**, which folds noise into the speech band. Add a
  filtering resampler such as `rubato`, which is pure Rust.
- **Voice detection.** Run voice-activity detection before Whisper, which whisper.cpp has built
  in. It removes silence, which is where most hallucinations start.

### Being honest about errors

- **Whisper's confidence numbers are unreliable for this audio.** It can be confident about
  wrong words, and hallucinations often come with high confidence.
- **Labels:**
  - Every transcript carries a fixed label: "Automatic transcript, made on this device, may
    contain errors".
  - There is never a "verified" state.
- **A stronger warning marks specific parts of the text** when a clear rule fires:
  - Whisper's own signals: low log-probability, likely silence, or text that repeats;
  - too many characters for the amount of speech;
  - text inside a stretch the voice detector marked silent;
  - a known hallucination phrase, such as "شكراً للمشاهدة" or "اشتركوا في القناة".
- **Rule hygiene:**
  - Each rule is a small function tested in CI.
  - The probe data sets the thresholds.
  - The user can play the marked part, because the audio is the ground truth.

### The MCP server cannot reach the app's data

- **Separate processes.** The MCP server runs as a separate process, and its contract forbids
  depending on the app's message store.
- **What crosses today.** Only the access policy file and the access log pass between the two.
- **The simplest option.** The app keeps transcripts in a separate per-account file
  (`transcripts-<label>.sqlite`), and the MCP server opens it read-only. The MCP server never
  runs Whisper itself.
  - When no transcript exists yet, MCP answers with a fixed "not transcribed yet" text.
  - A separate file also means an older app version is not broken by a schema it does not know,
    and removing the feature means deleting one file.
- **Release builds do not include MCP by default.** It needs the repository variable
  `IRONTEAMS_MCP=1`.

### Rules that keep a transcript inside its conversation

1. A transcript is given to an AI only when that conversation's "AI may open attachments" switch
   is on. It is never inlined into `read_chat`.
2. The MCP gateway finds a transcript from the message it fetched itself, never from an id the
   AI supplies.
3. If MCP search ever uses the local index, it drops transcript results from conversations whose
   switch is off.
4. **Prompt echo.** Whisper sometimes repeats its starting prompt on silence. If that prompt held
   words from a blocked chat, those words could appear in an allowed transcript. So the prompt
   may hold only text from the same conversation, plus a word list the user wrote by hand.
5. Short clips can be joined into one Whisper pass only when they come from the same
   conversation.
6. Deleting a message, a conversation or an account deletes its transcripts and search entries.
7. Logs and the diagnostics bundle record counts, timings and hashes, never transcript text.

The toggle's warning text changes to say that spoken content will reach the AI app.

### Search

- **What exists.** The store already has a local full-text index (FTS5) with Arabic folding.
- **Why it is not enough:**
  - "PR", "بي آر" and "pull request" do not match each other.
  - Whisper spells the dialect inconsistently.
  - The stored HTML of every voice message contains "Voice message", so searching for "voice"
    matches all of them.
- **The plan:**
  - A separate transcript index.
  - Extra matching:
    - "ال" stripped;
    - a key that is the same for both scripts ("البرانش" and "branch");
    - three-letter fragments for partial words;
    - a small two-script term list.
  - A result opens the audio at the right second.
  - A coverage line, such as "312 of 340 voice messages searchable", so an empty result is not
    misleading.
- **Search by meaning is out of scope.** It would need a second model and a vector index. An AI
  tool reading the transcripts through MCP can cover fuzzy recall instead.

### Background work

- **What exists.** Voice audio is already downloaded when a chat's rows are built, not only when
  the user presses play.
- **The job queue.** Transcription jobs go in one queue stored on disk, in this order:
  1. a message the user opened;
  2. a new arrival;
  3. older messages, after the user presses "transcribe older voice messages".
- **One worker:**
  - uses at most half the cores, up to 4 threads, at lower priority;
  - pauses during calls, while recording and while dictating;
  - stops on account switch;
  - resumes after a crash;
  - gives up on a message after two failures.
- **Backfill** shows an estimate such as "about 340 messages, about 25 minutes". The user can
  pause and resume it.
- **The model** is unloaded after about five idle minutes.

### Speed test

- **Stage 1, before the download, takes about a second.**
  - It checks cores, AVX2, free RAM, free disk and the GPU.
  - It gives a likely verdict and a suggested model.
- **Stage 2, after the download, takes up to a minute.**
  - It measures real speed on a bundled licence-clean Arabic clip, the delay dictation would
    have, and peak memory.
  - It corrects the verdict and offers a smaller model or Remove.
- **How the result is shown.** Per use, in plain units:
  - "about 6 s per 30 s message";
  - "dictation: live / after you stop / not recommended".
- **Limits.** It measures speed only, not accuracy. The thresholds live in a data table.

### Dictation (release 3)

- **The recorder.** Today it keeps one growing buffer that the audio callback locks. Reading a
  live window from it would stall the callback, so it needs a "samples since" reader.
- **One CPU model cannot both stay accurate and show text live.**
  - Release 3 starts with record, stop, then insert the text at the cursor.
  - Live text comes later, on hardware that passes the speed test.
- **How live text should work later:**
  - It shows words only after two passes agree on them, so committed words never change.
  - Provisional text sits in an overlay and never rewrites the draft.

### Ideal Final Result

The first time the user sees a voice message, its text is already there and good enough not to
play it. The unsure parts are marked.

- Old voice messages can be searched like typed ones.
- An AI tool reads them only where the user allowed it.
- All of this was made on the user's machine after one click, without slowing calls.

The closest step to that is the private probe, then release 1.

## Goals vs. Non-Goals

* **In-Scope Goals:**
  * A private accuracy and speed probe on the user's own voice messages, before product code
  * A Whisper engine, run as a separate pinned program, on CPU
  * One-click model download with resume, Cancel and Remove in Settings
  * A two-stage device speed test with a per-use verdict
  * Voice-message transcripts in the chat, with a fixed label and rule-based warnings on specific
    parts
  * MCP `read_attachment(kind=voice)` reading the stored transcript, under the attachments switch
  * Search over transcripts: folded, cross-script, with coverage shown (release 2)
  * Background transcription of new arrivals and an explicit backfill button (release 2)
  * Dictation as record, stop, insert (release 3)
  * A `speech.txt` section in the diagnostics bundle, with counts and timings only
* **Out-of-Scope Non-Goals:**
  * Cloud speech-to-text of any kind
  * Translation
  * Search by meaning (embeddings)
  * Live interim dictation text in the first dictation release
  * Voicemail, video clips and call captions (later)
  * GPU builds in release 1
  * The MCP server running Whisper itself
  * Syncing transcripts between devices, or showing them to the sender

## Alternatives Weighed

* **Teams' Cloud Voicemail `bodyPreview` only.** Rejected by author: it covers voicemail only, is
  cut at 255 characters, and probably has no Egyptian Arabic. It stays as a later voicemail
  source.
* **Cloud speech-to-text (Azure, OpenAI).** Rejected by author: audio would leave the machine.
* **`whisper-rs` linked into the app.** Not chosen: it adds a C++ build to every CI run on three
  platforms, brings new crash and packaging risks, and means a Whisper crash takes the app down.
* **`candle`.** Rejected: the heaviest compile, with the same weights and no quality gain.
* **A 150 MB `base` model.** Rejected: too weak on Egyptian dialect. The probe decides the final
  size.
* **A small model for live text plus a large model for accuracy.** Deferred: on CPU, the small
  model's Egyptian text is close to unusable.
* **Storing transcripts in the main message store (migration v10).** Not chosen: the MCP process
  cannot read the main store, and an older app version would refuse to open it.
* **Writing transcripts into `messages.content_html`.** Rejected: server updates overwrite it.
* **The MCP process transcribing on demand.** Rejected: a second copy of the model in a second
  process, competing for CPU.
* **Translation in the first releases.** Rejected by author: not needed often. Whisper also
  translates only into English.
* **OS dictation (Win+H, macOS).** Not enough on its own: Linux has none, and it is unknown
  whether it works in a Slint text field. Worth a 10-minute check for Windows and macOS.

## Key Decisions & Staging for Next Steps

* **Staging:**
  1. The `transcript_info` check, then the private probe.
  2. A CI build of the pinned whisper.cpp program for each platform.
  3. Release 1: the engine, the download, the speed test, transcripts under voice messages, and
     MCP.
  4. Release 2: background work, backfill and search.
  5. Release 3: dictation.
* **Decided:**
  * Whisper runs locally.
  * The user downloads the model.
  * No translation for now.
  * Success is tested by the user after an update on their own machine.
* **Open, for `/egm:egm-draft`:**
  1. Go or no-go, the model, and the pass mark, from the probe.
  2. Separate program versus linking `whisper-rs`; who builds the Linux and macOS programs;
     when Vulkan comes.
  3. Release 1 warnings: the fixed label only, or the label plus rule-based marks; whether
     suspected hallucinations are hidden or struck through.
  4. MCP when no transcript exists: a fixed text only, or also queueing the message.
  5. Storage: the separate `transcripts-<label>.sqlite`; whether Clear cache keeps transcripts;
     what happens to old transcripts when the model changes.
  6. Transcription scope: every conversation (search needs it) or only AI-enabled ones.
  7. Whisper's starting prompt: same conversation plus a hand-written word list only.
  8. Pausing on battery, which needs new battery detection.
  9. Speed-test thresholds, and what "download anyway" does after a "no".
  10. Whether users can correct a transcript, and where corrections go.
  11. Whether the user's own release build turns MCP on.
* **Spec layout:**
  * One design doc, `docs/designs/speech-to-text.md`, organized as a foundation plus its users:
    1. the engine;
    2. the model and the speed test;
    3. the audio pipeline;
    4. the transcript store and the queue;
    5. voice messages, MCP, search and dictation.
  * A new `stt` crate with its own `EGM.md`, free of `teams-proto`, `store` and the UI.
  * `mcp-attachments-and-transcripts.md` slice A5 and open question 3 are marked superseded.
