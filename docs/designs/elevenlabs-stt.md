# ElevenLabs as a second speech-to-text engine

*   **Author:** Mohamed Eslam
*   **Status:** Proposed (review pending)
*   **Date:** 2026-12-02

--------------------------------------------------------------------------------

## Overview

IronTeams turns speech into text in two places: the Transcribe button under a voice message, and
dictation into the message box (Ctrl+Shift+S). Both run OpenAI's Whisper on the user's computer
(`crates/stt`, `docs/designs/speech-to-text.md`). This design adds ElevenLabs' speech-to-text API
(Scribe) as a second engine. A user who has an ElevenLabs key picks the engine once in
Settings › Speech to text, and that choice covers both places. When an ElevenLabs request fails,
the app says why and uses Whisper instead, if Whisper is installed.

## The Problem

Whisper's text is often wrong for the way IronTeams users speak: Egyptian Arabic mixed with
English technical words. On the author's own 8 voice messages (Gate E1, 2026-12-02, recorded in
`docs/egm/concepts_brief_elevenlabs_stt.md`):

*   Whisper turned Egyptian Arabic into broken Modern Standard Arabic ("أنت فهلا معصدي؟" for
    "إنت فاهم قصدي؟"), wrote English words in Arabic letters ("نيديفكيشن" for "notification",
    "OTB" for "OTP"), and invented words that were never said ("زهرة سامة", "Pemos di?").
*   ElevenLabs (`scribe_v3`, Arabic with English as a second language) kept the Egyptian wording,
    wrote the English terms in Latin letters, punctuated the sentences, and invented nothing, on
    all 8 messages.

The author and his company already pay for ElevenLabs. Any IronTeams user with their own
ElevenLabs subscription should be able to use it the same way.

What stands against it, and what this design must handle:

*   **The privacy promise changes.** The current design and the app's own text say no audio
    leaves the computer (`docs/designs/speech-to-text.md` lists cloud speech-to-text as a
    non-goal; README, Settings, the voice message's "made on this device" label and the MCP
    server's transcript label all say so). With ElevenLabs on, the audio of every voice message
    the user transcribes, other people's included, and every dictation goes to ElevenLabs. Every
    one of those texts has to change, and each transcript has to say which engine made it.
*   **Keys differ.** The author's key belongs to ElevenLabs' EU data-residency stack (the global
    host refuses it) and was first made without the speech-to-text permission. The app has to
    find the key's host and name these failures plainly.
*   **The network is slow or absent at times.** On the author's link a 32 s voice message took
    up to 164 s, almost all of it upload, and some uploads to the EU host never connected. The
    user must see progress, and Whisper stays the engine that always works offline.
*   **The stored transcript does not say who made it.** `transcripts.sqlite` keeps one text per
    voice message with no engine column, and Whisper-only checks (the "unsure" warning, the
    invented-phrase filter, the too-fast check) run on every text.

## Goals

*   A user with an ElevenLabs key can choose ElevenLabs in Settings › Speech to text; the one
    choice covers the Transcribe button and dictation.
*   The key is kept in the system keyring (as the Teams refresh token is), never in a file, a log
    or a problem report, and is sent only to ElevenLabs' host for that key, never through a
    redirect.
*   The app finds the key's host (global, US, or an EU, India or Singapore data-residency stack)
    without sending audio, when the key is saved.
*   Transcribe with ElevenLabs sends the voice message's audio as it is (M4A/AAC is accepted) and
    shows the text with the label "ElevenLabs transcript" and progress while it uploads.
*   Dictation with ElevenLabs puts the text into the message box at the cursor, as dictation with
    Whisper does today.
*   When ElevenLabs fails, the user sees the reason in words (wrong key, the key lacks the
    speech-to-text permission, no credits, rate limited, no connection, the server failed), and
    the app uses Whisper instead when it is installed; when it is not, the reason is all there
    is.
*   Turning ElevenLabs on shows a one-time notice that the audio of transcribed voice messages
    (other people's too) and of dictation goes to ElevenLabs under the user's key.
*   Every stored transcript records its engine. Whisper's checks run only on Whisper's text.
*   Every text that says audio stays on the computer is true again: it applies to Whisper only,
    and the ElevenLabs label says where the audio went.
*   AI access (the MCP server) to an ElevenLabs transcript follows the same per-conversation rule
    as a Whisper transcript, and its label names the engine.
*   ElevenLabs works without Whisper installed.

## Non-Goals

*   Text to speech (rejected by the author for now: out of scope).
*   Any other cloud engine (OpenAI, Google, Azure, Deepgram). The engine choice is ElevenLabs or
    Whisper.
*   A shared or built-in IronTeams key, or billing through IronTeams. Each user brings a key.
*   Choosing the engine per chat or per feature (one setting, decided by the author).
*   Keeping both engines' texts for one message. One transcript per message; "Transcribe again"
    with the other engine replaces it, after saying so.
*   Diarization, audio-event tags, keyterms, entity redaction and other paid ElevenLabs options.
*   Zero-retention mode (`enable_logging=false`): ElevenLabs offers it to enterprise plans only;
    the notice says ElevenLabs keeps the audio and text under the user's account settings.
*   Transcribing a backlog of voice messages in bulk.

## Open Questions

*   ~~Dictation transport~~: decided by the author, one upload at stop (Technical Plan, 5).
*   ~~Where the transcript's engine is stored~~: an `engine` column, schema v2 (Technical Plan,
    4).
*   **Guest tenants**: the brief's default is that the setting applies in every chat, guest
    tenants included, covered by the notice. Unchanged unless the author says otherwise.

## Critical User Journeys (CUJs)

### CUJ 1: Turn ElevenLabs on

*   **Given**: Settings › Speech to text, no ElevenLabs key saved; Whisper may or may not be
    installed.
*   **When**: The user pastes a key, saves it, and picks ElevenLabs as the engine.
*   **Then**: The app checks the key against ElevenLabs' hosts without sending audio and shows
    the region it belongs to, or why it was refused (for example "This key has no speech-to-text
    permission: turn it on in ElevenLabs › Developers › API Keys"). On the first switch to
    ElevenLabs a notice explains that audio goes to ElevenLabs; the engine changes only after the
    user accepts it. The key is in the keyring, not in any file.

### CUJ 2: Transcribe a voice message with ElevenLabs

*   **Given**: ElevenLabs is the engine; a voice message from a colleague in a chat.
*   **When**: The user clicks Transcribe.
*   **Then**: The button becomes a progress line ("Sending to ElevenLabs…", then "Transcribing…")
    with Cancel. The text appears under the message, labelled "ElevenLabs transcript", folded
    under Show more when long. The stored transcript records the engine.

### CUJ 3: ElevenLabs fails, Whisper takes over

*   **Given**: ElevenLabs is the engine; Whisper is installed; the key has run out of credits.
*   **When**: The user clicks Transcribe.
*   **Then**: The message shows "ElevenLabs refused the request: no credits left. Used Whisper on
    this computer instead." and Whisper's text with its own label. Without Whisper installed, it
    shows the same reason and a Try again button, and no text.

### CUJ 4: Dictate with ElevenLabs

*   **Given**: ElevenLabs is the engine; the message box has the focus.
*   **When**: The user presses Ctrl+Shift+S, speaks Egyptian Arabic with English terms, and
    presses it again.
*   **Then**: The dictation panel shows the time and level while listening; after the stop the
    text goes in at the cursor, with English terms in Latin letters and no fillers ("آآآ").
    Nothing is sent.

### CUJ 5: Offline

*   **Given**: ElevenLabs is the engine; no network.
*   **When**: The user clicks Transcribe or dictates.
*   **Then**: The app does not wait for long connection timeouts: it says it cannot reach
    ElevenLabs and uses Whisper if installed.

## Technical Plan

### Where the code goes

```
 Settings › Speech to text ──► GeneralPrefs.stt_engine, notice version, key host (general.json)
        │  key (Save / Remove)                     │
        ▼                                          ▼
 session::stt_key  ── keyring "ironteams" / "stt:elevenlabs"
        │
        ▼
 backend/cloud_stt.rs  (new: HTTP client, host detection, request, failure classes)
        ▲                                   ▲
        │ voice message (.m4a as is)        │ dictation audio (16 kHz PCM, in memory)
 backend/speech.rs (queue, job, row) ─┐     │
        │ ElevenLabs failed + Whisper ├─────┘ backend/dictation.rs
        ▼ installed                   │
 stt (Whisper runner, rules, db v2: engine column)  ◄── crates/mcp reads db, labels by engine
```

*   **`crates/stt` stays without network.** Only its database changes (an `engine` column). The
    no-network and no-workspace-dependency rules (`scripts/check-stt-layers.sh`) and the db-only
    MCP build stay as they are.
*   **New module `crates/ironteams/src/backend/cloud_stt.rs`** holds everything ElevenLabs: the
    HTTP client, finding the key's host, the request, and the failure classes. Two engines only,
    so there is no engine trait: `speech.rs` and `dictation.rs` call this module directly where
    they call the Whisper runner today.
*   **The key accessor lives in `crates/session`**, next to the refresh tokens, behind the
    existing `TokenStore` trait (`MemoryStore` in tests).
*   **Preferences live in `appearance::general::GeneralPrefs`** (`general.json`), as the existing
    `dictation` switch does.

### 1. The key

*   Keyring service `ironteams`, entry name `stt:elevenlabs`. An account label cannot contain `:`
    (`session::valid_label`), so sign-out and account removal (`forget_account_tokens`) never
    touch it. The key belongs to the computer user, not to a Teams account.
*   Read once per run and kept in memory; Save and Remove update both. A keyring error means "no
    key", and Settings says "Couldn't save the key in the system keyring". The key is never
    written to a file, never logged, and never shown again after Save (the field shows
    "Key saved" and a Remove button).
*   The MCP process never reads it.
*   `crates/diag/src/redact.rs` gains a rule for an `xi-api-key` header line and for the key
    shape (`sk_` followed by a long run of letters and digits), with a test, so a log line that
    carries it by mistake is scrubbed from a problem report.

### 2. The client (`cloud_stt.rs`)

*   Its own `reqwest::Client` (never `teams_proto::Client`, which follows redirects):
    redirects off (`redirect::Policy::none()`), so the key header never reaches another host;
    HTTPS only; `teams_proto::client::install_crypto_provider()` first; the system proxy; a
    connect timeout of 10 s; an answer cut off at 2 MB. The base URL can be set by tests (a
    loopback server, as `backend/pinned_download/tests.rs` does).
*   No request goes out under `crate::external::suppressed()` (tests and demo mode).
*   The multipart body is built by hand (one file part and a few text fields), so reqwest's
    `multipart` feature is not needed. reqwest's `stream` feature is turned on for the
    `ironteams` crate so the upload can count bytes for the progress line.
*   **Finding the host.** On Save, `GET /v1/models` with the key on each known host in order:
    `api.elevenlabs.io`, `api.us.elevenlabs.io`, `api.eu.residency.elevenlabs.io`,
    `api.in.residency.elevenlabs.io`, `api.sg.residency.elevenlabs.io`. The first 200 wins and its
    host is stored in `GeneralPrefs` (a host name is not a secret). Then a check that the key has
    the `speech_to_text` permission: a request with no file must answer with a missing-file error,
    not `missing_permissions` (Gate E1 showed both answers). No audio is sent.
*   **The request.** `POST <host>/v1/speech-to-text`, header `xi-api-key`, fields
    `model_id=scribe_v3`, `language_code=ara`, `secondary_language_codes=eng`,
    `tag_audio_events=false`, `diarize=false`, `no_verbatim=true`, and the audio. A voice
    message goes as the cached `.m4a`, unchanged. Dictation's audio goes as
    `file_format=pcm_s16le_16` (16-bit little-endian PCM, 16 kHz mono), converted in memory.
*   **The answer.** `text` and `words[]` (`start`, `end`, `type`). Words are grouped into
    segments at sentence ends (`.` `?` `؟` `!`) or at a gap of more than 1 s, each with the
    first word's start and the last word's end, so the voice player's "play from here" link works
    as it does for Whisper. `speech_ms` is the time covered by words; an answer with no words is
    "No speech found".
*   **Failure classes**, each with the text the user sees:


| Answer | Class | Text shown | Retry? |
| :--- | :--- | :--- | :--- |
| 401 `invalid_api_key` | `BadKey` | "ElevenLabs refused the key. Check it in Settings › Speech to text." | no |
| 401 `missing_permissions` / 403 | `NoPermission` | "This ElevenLabs key has no speech-to-text permission. Turn it on in ElevenLabs › Developers › API Keys." | no |
| 401 data residency | `WrongHost` | (none: find the host again once, then repeat) | once |
| 402 `insufficient_credits` | `NoCredit` | "No ElevenLabs credits left." | no |
| 429 | `Busy` | "ElevenLabs is busy (rate limit). Try again in a minute." | no |
| 400 audio errors | `BadAudio` | "ElevenLabs couldn't read this audio." | no |
| 5xx | `Server` | "ElevenLabs had a server error." | no |
| no connection, connect timeout | `Offline` | "Can't reach ElevenLabs." | 2 more tries, connect only |
| no answer within the deadline | `TooLong` | "ElevenLabs took too long." | no |

*   **Retries and deadline.** Only a failed connection is tried again (nothing was uploaded, so
    nothing was billed). Once the server took the upload, a failure is not repeated, so one
    request is never billed twice. The deadline is 30 s plus 4 s per second of audio (Gate E1
    saw a 46 s message take 164 s, so twice the audio was too short).
*   **Cool-off.** After `BadKey`, `NoPermission` or `NoCredit` the engine does not call
    ElevenLabs again until the key is saved again or 10 minutes pass; after `Offline`, for
    1 minute. During a cool-off a job goes straight to Whisper (or fails) with the same reason, so
    a dead key does not cost one upload per click.

### 3. The Transcribe button (`speech.rs`)

*   **The engine is fixed when the job is queued.** `Queue.waiting` entries carry the engine, so
    switching the setting does not relabel a job that already waits or runs.
*   **One job at a time, as now.** An ElevenLabs job does not hold the Whisper slot: dictation
    does not pre-empt it (`Queue::preempt` only stops a Whisper job).
*   **ElevenLabs job:** `voice_bytes` (the cached `.m4a`, downloaded if needed), then
    `cloud_stt::transcribe` on a task of its own. The row shows "Sending to ElevenLabs… N%" while
    the body uploads, then "Transcribing…", with Cancel. Cancel drops the request; a late answer
    after Cancel or an account switch is thrown away and not stored.
*   **Fallback.** When the job ends with a failure class and Whisper is installed, the same queue
    entry runs as a Whisper job at once (decode, `to_16k`, `run_plan`), and the row keeps the
    reason in memory: "ElevenLabs: <reason> Used Whisper on this computer instead." Without
    Whisper, the row shows the reason and "Try again", as a failed Whisper job does today.
*   **Who may click Transcribe.** Today the button needs Whisper installed. Now it needs either
    Whisper installed, or ElevenLabs chosen with a saved key. "Set up transcription" shows only
    when neither holds.
*   **Transcribe again.** A finished row gets "Transcribe again with ElevenLabs" (or "with
    Whisper"), which says first that the current text will be replaced. This is how messages
    Whisper did before the switch get a better text.

### 4. Storage (`crates/stt/src/db.rs`, schema v2)

*   `ALTER TABLE transcript ADD COLUMN engine TEXT NOT NULL DEFAULT 'whisper'`, done by
    `open_rw` on a version 1 file, then `PRAGMA user_version = 2`. `Stored` gains `engine`
    (`"whisper"` or `"elevenlabs"`, free text). `open_ro` reads both versions.
*   An ElevenLabs transcript stores `model = "scribe_v3"`, `helper_version = ""`, `mean_p = 1`,
    every segment `p = 1`, `no_speech = 0` and `low = 0`. The engine column, not these numbers,
    says that no Whisper confidence exists: `stt::warn`, `rules::low`, `is_hallucination` and
    `too_fast` run only for `engine = "whisper"`, in the app and in the MCP server.
*   Release 2's search index, which the speech-to-text design gives `user_version = 2`, moves to
    version 3; that line of `docs/designs/speech-to-text.md` changes with this work.
*   **Downgrade:** an older IronTeams sees a version 2 file as newer and shows no transcripts
    (it never writes to it, as today). A newer build shows them again. Stated in the release
    notes.

### 5. Dictation (`dictation.rs`)

*   ElevenLabs dictation does not need Whisper installed. `refuse()` allows the start when
    ElevenLabs is chosen with a key, or Whisper is installed.
*   The microphone, the panel (time, level), the 5-minute limit, the stops (a call, the box no
    longer showing the chat) and the delivery (`dictation_deliver`: at the cursor, or into the
    stored draft) stay as they are.
*   **One upload at stop (decided by the author).** With ElevenLabs chosen, listening only
    records: no Whisper helper starts and no model loads. The recorder's samples are kept in
    memory for the whole dictation (5 minutes at most, about 9.6 MB at 16 kHz), never on disk,
    so the existing test that dictation writes nothing to disk keeps passing.
*   At stop the whole recording is resampled once (`stt::audio::to_16k`), turned into 16-bit
    PCM, and sent as one `scribe_v3` request with `file_format=pcm_s16le_16`: the same model and
    the same whole-recording context that Gate E1 measured. The panel shows "Sending to
    ElevenLabs… N%", then "Transcribing…"; Esc cancels and drops the request.
*   **Fallback.** On a failure class with Whisper installed, the kept audio goes through the
    existing path at once: `Cutter` over the whole recording, then an `stt::dictation::Session`
    on `Spare::start` with the Whisper slot taken (`speech_hold_for_dictation`). The notice says
    "ElevenLabs: <reason> Used Whisper on this computer instead." Without Whisper, the notice
    gives the reason and no text is inserted; the audio is dropped.
*   **The cost of this choice:** the user waits for the whole upload after the stop. About 32 KB
    per second of speech: 60 s is about 1.9 MB, which can take tens of seconds on a slow link.
    The panel's progress line makes the wait visible; a faster transport is a later change (see
    Alternatives).

### 6. Settings › Speech to text

*   An "Engine" choice: "Whisper, on this computer" and "ElevenLabs, with your key". ElevenLabs
    can be picked only with a saved key that passed the check.
*   A key field that hides what is typed (`input-type: password`), Save, Remove, and a status
    line: "Key works (EU data residency)", or the failure text from the table above.
*   The first switch to ElevenLabs opens the notice; Cancel keeps Whisper. The accepted notice
    version is stored in `GeneralPrefs`, so a wording change can ask again.
*   The Whisper part of the page (download, speed test, Remove, delete transcripts) is unchanged,
    with its wording limited to Whisper: "Whisper runs on this computer; no audio leaves it."

### 7. Labels and other readers

*   Voice player: the label follows the stored engine ("ElevenLabs transcript. May contain
    errors." or today's Whisper label). The "Whisper / Teams" switch names the engine of the
    stored text ("ElevenLabs / Teams").
*   MCP server (`crates/mcp/src/server/text.rs`): the transcript label follows `engine`; the
    access rule per conversation is unchanged; the MCP server never starts a job.
*   Diagnostics (`stt::summary`): transcripts counted per engine, the minutes of audio sent to
    ElevenLabs, and the key's host. Never the key.
*   README, `site/index.html` and `docs/designs/speech-to-text.md`: the "on your computer" lines
    say "with Whisper", and a sentence says that ElevenLabs, when chosen, sends the audio to
    ElevenLabs.

## Alternatives Considered

*   **Text to speech.** Rejected by author: out of scope for now; the subscription is wanted for
    accuracy of speech to text.
*   **Improve local Whisper instead** (beam search, a larger or unquantised model, an Egyptian
    Arabic fine-tune). Not chosen: Gate E1 showed errors no decoding flag fixes (Egyptian words
    turned into Modern Standard Arabic, English written in Arabic letters, invented phrases), and
    no Egyptian Arabic fine-tune of the pinned model exists to download. Whisper stays the
    offline engine and the fallback; trying these flags is a separate, local change.
*   **Lean on Teams' own transcript.** Not enough: it exists for 4 of the 8 Gate E1 messages and
    drops English terms. It stays shown as it is today.
*   **A user-configured OpenAI-compatible endpoint** (OpenAI, Groq, a self-hosted Whisper
    server). Not chosen for v1: ElevenLabs' API is not of that shape, and only ElevenLabs has a
    user and a subscription. `cloud_stt.rs` is kept small so a second endpoint can be a module
    next to it.
*   **Run Whisper on every job and let ElevenLabs replace its text.** Rejected: about 1.2 GB of
    memory and full CPU on every click, against the speech-to-text design's rule that no CPU is
    used unless the user starts a job.
*   **Silent fallback.** Rejected by author: it hides a wrong key or spent credit and mixes
    engines without saying so. Fallback is visible, with its reason.
*   **A separate setting for dictation and for voice messages.** Rejected by author: one setting
    covers both. The notice covers the difference (dictation sends the user's own voice;
    Transcribe sends other people's too).
*   **No fallback at all.** Rejected: the author's link showed connections that never opened;
    without fallback a click would end in an error when Whisper could have answered.
*   **One transcript per engine, with a three-way Teams / Whisper / ElevenLabs switch.** Not
    chosen: a new primary key, a wider switch and a choice of which text the MCP server reads.
    "Transcribe again with the other engine" covers the real need (redoing old Whisper texts).
*   **The engine written into the `model` field** (`elevenlabs:scribe_v3`). Rejected: every
    reader would parse a string to know which rules apply, and the MCP server and the app could
    parse it differently. A column says it once.
*   **The ElevenLabs client inside `crates/stt`.** Rejected: it breaks the crate's no-network and
    no-workspace-dependency rules and adds an HTTP stack to the db-only MCP build.
*   **A new crate, or an engine trait.** Not chosen: there are two engines, and both call sites
    (`speech.rs`, `dictation.rs`) are in the app. A module needs no new crate boundary, CI job or
    trait to keep in step.
*   **Reuse `teams_proto::Client`.** Rejected: it follows up to 3 redirects, and a custom key
    header can follow a redirect to another host.
*   **reqwest's `multipart` feature.** Not chosen: the body is one file part and a few text
    fields, about 30 lines by hand, against a new feature in the lockfile.
*   **A key per Teams account.** Not chosen: the subscription belongs to the person, not to the
    Teams account; one key per computer user is one keyring entry, and sign-out cannot remove it
    by mistake.
*   **Dictation: each part uploaded as it is cut.** Rejected by author: less context per request
    (Gate E1 measured whole recordings), more requests, and one dictation can mix engines when
    one part falls back.
*   **Dictation: realtime WebSocket (`scribe_v3_live`).** Rejected by author for now: a model
    Gate E1 did not measure, a protocol with its own reconnects, a connection open for up to 5
    minutes, and a harder fallback after a mid-stream drop. It is the first thing to try if the
    wait after the stop is too long in use.
*   **A word-error-rate run with hand-written references before building** (the brief's success
    measure). Rejected by author: the side-by-side reading of Gate E1 (ElevenLabs better on all 8
    of the author's messages) is enough to build; a WER run can follow if the live use disagrees.
*   **A separate dictation measurement before PR 4** (the brief's staging). Rejected by author:
    live check 5 (20 s of dictation, time from stop to text) measures it on the real feature.
*   **Use ElevenLabs' per-word `logprob` as a confidence signal.** Deferred: it is not calibrated
    against anything yet, and Whisper's 0.5 threshold does not carry over. ElevenLabs text shows
    no "unsure" warning in v1.

## Detailed Implementation Plan

Four pull requests, each to `dev`, each green in CI (`check`, `clippy`, `clippy-tests`) before
the next starts. No local builds (repository rule). Every crate whose code changes also gets its
`EGM.md` updated in the same pull request.

### PR 1: Storage records the engine (no network, no UI)

*   `crates/stt/src/db.rs`: `SCHEMA_VERSION` 2. `open_rw` on a version 1 file runs
    `ALTER TABLE transcript ADD COLUMN engine TEXT NOT NULL DEFAULT 'whisper'` and sets
    `user_version = 2` in one transaction; a new file is created at version 2. `Stored` gains
    `engine: String`; `get` reads it (a version 1 file read by `open_ro` gives `"whisper"`);
    `put` writes it. New `pub const ENGINE_WHISPER: &str = "whisper"` and
    `ENGINE_ELEVENLABS: &str = "elevenlabs"`, plus `pub fn whisper_rules(engine: &str) -> bool`.
    *Why:* risk 5 of the brief; every reader needs one place that says which rules apply.
*   `crates/stt/src/db/tests.rs`: a version 1 file upgraded in place keeps its rows with engine
    `whisper`; a version 2 round trip with `elevenlabs`; `open_ro` on version 1 and 2; a version 3
    file is still `Newer` / `None`; a failed upgrade leaves the file at version 1.
*   `crates/stt/src/lib.rs`: `warn` unchanged; doc comment says it applies to Whisper text only.
*   `crates/stt/src/summary.rs` and `summary/tests.rs`: counts per engine.
*   `crates/ironteams/src/backend/speech.rs`: `stored()` sets `engine = ENGINE_WHISPER`;
    `stored_row` applies `warn` and the marks only when `whisper_rules(engine)`.
    `speech/tests.rs`: a stored ElevenLabs transcript shows no warning and no marks.
*   `crates/mcp/src/server/text.rs` (+ its tests): the label follows the engine (`TRANSCRIPT_LABEL`
    for Whisper; "Automatic transcript by ElevenLabs (cloud), may contain errors." otherwise);
    the warning only under `whisper_rules`.
*   `docs/designs/speech-to-text.md`: release 2's search index becomes `user_version = 3`; a
    pointer at the top, in Non-Goals ("cloud speech-to-text") and in Privacy to this design.
*   `docs/designs/elevenlabs-stt.md` (this design) and `docs/designs/README.md` (its row).
*   `crates/stt/EGM.md`, `crates/mcp/EGM.md`: the schema, the engine column and the rule.

### PR 2: Key, preferences and Settings (no ElevenLabs request yet)

*   `crates/session/src/lib.rs`: `pub const STT_KEY_ENTRY: &str = "stt:elevenlabs"`;
    `pub fn stt_key(store: &dyn TokenStore) -> Option<String>` (an error logs a warning without the
    value and gives `None`), `set_stt_key`, `delete_stt_key`. Tests with `MemoryStore`: the
    entry name fails `valid_label`; `forget_account_tokens` for every label leaves it in place.
*   `crates/appearance/src/general.rs`: `pub enum SttEngine { Whisper, ElevenLabs }` (serde
    lower case, `Whisper` default); `GeneralPrefs` fields `stt_engine`, `elevenlabs_host:
    Option<String>` and `elevenlabs_notice: u32`, all `lenient`. Tests: an old `general.json`
    loads with Whisper; an unknown engine string loads as Whisper.
*   `crates/diag/src/redact.rs` (+ tests at the end of the file): `xi-api-key` added to the header
    rule; a rule for `sk_` followed by 20 or more letters and digits. Tests: a header line, a JSON
    field and a bare key are all replaced; a normal word starting with `sk_` shorter than that is
    kept.
*   `crates/ironteams/src/ui_api.rs`: `SpeechView` gains `engine` ("whisper" / "elevenlabs"),
    `key_saved: bool`, `key_status: String`, `key_busy: bool`, `notice_needed: bool`.
*   `crates/ironteams/src/backend/speech_install.rs`: `view()` fills the new fields;
    `SpeechCmd` gains `SaveKey(String)`, `RemoveKey`, `SetEngine(engine)`, `AcceptNotice`.
    `SetEngine(ElevenLabs)` without an accepted notice sets `notice_needed` instead of switching.
    Until PR 3, `SaveKey` stores the key and shows "Saved"; the host check comes in PR 3.
*   `crates/ironteams/src/backend/speech.rs`: the `SpeechCmd` variants above (enum and dispatch).
*   `crates/ironteams/ui/pages/settings_pages.slint`: the Engine choice, the key field
    (`input-type: password`), Save, Remove, the status line, the notice dialog, the Whisper
    wording ("Whisper runs on this computer; no audio leaves it").
*   `crates/ironteams/ui/pages/settings.slint`, `crates/ironteams/src/ui/settings/hooks.rs`,
    `crates/ironteams/src/ui/settings/push.rs`: the new callbacks and properties.
*   `crates/ironteams/src/backend/settings/tests.rs` and a UI test in
    `crates/ironteams/src/ui_tests/` (the settings page tests): the notice shows on the first switch
    and Cancel keeps Whisper; the field never shows the saved key.
*   `crates/session/EGM.md`, `crates/appearance/EGM.md`, `crates/diag/EGM.md`,
    `crates/ironteams/src/backend/EGM.md`, `crates/ironteams/src/ui/EGM.md`.

### PR 3: The ElevenLabs client and the Transcribe button

*   `crates/ironteams/Cargo.toml`: reqwest feature `stream`, for the upload progress. The answer
    is read as bytes (at most 2 MB) and parsed with `serde_json`, already a dependency, so no
    `json` feature. The lockfile changes only by features.
*   `crates/ironteams/src/backend/cloud_stt.rs` (new):
    *   `HOSTS` (the five hosts, in order), `MODEL = "scribe_v3"`, `CONNECT_TIMEOUT = 10 s`,
        `MAX_ANSWER = 2 MB`, `COOL_OFF_KEY = 10 min`, `COOL_OFF_OFFLINE = 1 min`,
        `CONNECT_TRIES = 3`, `fn deadline(audio_ms) = 30 s + 4 × audio`.
    *   `pub(super) struct Cloud { client, base: Option<String> /* tests */, cool_off: Mutex<…> }`.
    *   `pub(super) enum Audio<'a> { M4a(&'a [u8]), Pcm16(&'a [i16]) }`.
    *   `pub(super) enum Failure { BadKey, NoPermission, WrongHost, NoCredit, Busy, BadAudio,
        Server(u16), Offline, TooLong, Cancelled }` with `text()` (the table in the Technical
        Plan) and `cools_off() -> Option<Duration>`.
    *   `pub(super) async fn find_host(&self, key) -> Result<String, Failure>`.
    *   `pub(super) async fn check_permission(&self, key, host) -> Result<(), Failure>`.
    *   `pub(super) async fn transcribe(&self, key, host, audio, cancel, progress: impl Fn(u8))
        -> Result<CloudText, Failure>`; `CloudText { segments: Vec<stt::runner::Segment>,
        speech_ms: i64, text: String }`.
    *   `fn classify(status, body) -> Failure` and `fn segments(words) -> Vec<Segment>`, pure.
    *   `fn multipart(boundary, fields, file_name, content_type, bytes) -> Vec<u8>`, pure.
    *   Never logs headers, bodies, the key or the text: one `info!` line per request with
        host, status, audio seconds, bytes and time.
*   `crates/ironteams/src/backend/cloud_stt/tests.rs` (new): a loopback HTTP server (the one in
    `pinned_download/tests.rs`, moved to a shared test helper if needed) answers with captured,
    dated fixtures. Covered: every failure row; a redirect answer is not followed and the
    loopback "other host" never sees the key; host detection picking the third host; connect
    retries (refused twice, then up) and no retry after a 500; cancel during upload; an answer
    over 2 MB; `segments` on Arabic and English words with a long gap; `multipart` byte layout;
    `suppressed()` sends nothing; the key absent from the URL and from captured log output.
*   `crates/ironteams/src/backend/mod.rs`: `mod cloud_stt;` and the `Cloud` in `Engine`.
*   `crates/ironteams/src/backend/speech.rs`: `Queue.waiting` and `Running` carry the engine;
    `Queue::preempt` stops only a Whisper job; `speech_job` dispatches to `whisper_job` (today's
    body) or `cloud_job` (`voice_bytes`, `Cloud::transcribe`, `stored` with the ElevenLabs
    fields); on a `Failure` with Whisper installed it continues as `whisper_job` with the reason
    kept in `State.notes` (memory only); a late answer after cancel or account switch is dropped.
    `RowState` gains `engine`, `phase` ("uploading" / "transcribing") and `note`.
    `SpeechCmd::TranscribeAgain { key, url }` replaces after the UI confirmed.
*   `crates/ironteams/src/backend/speech/tests.rs`: engine fixed at queue time; a cloud job does
    not stop for dictation; fallback with and without Whisper; cool-off sends the next job
    straight to Whisper; Transcribe again replaces the stored row with the other engine.
*   `crates/ironteams/src/backend/speech_install.rs`: `SaveKey` runs `find_host` then
    `check_permission`, stores the host in `GeneralPrefs`, and shows the status line.
*   `crates/ironteams/src/backend/voice_messages.rs`: `can_transcribe` and the
    "Set up transcription" case use "Whisper installed, or ElevenLabs chosen with a key".
*   `crates/ironteams/ui/tokens/types.slint` (`VoiceData`), `crates/ironteams/src/ui/voice.rs`,
    `crates/ironteams/src/ui/row_fingerprint.rs`: `stt-engine`, `stt-phase`, `stt-note`.
*   `crates/ironteams/ui/molecules/voice_player.slint`: upload progress line, the engine label,
    the note line (fallback reason), "ElevenLabs / Teams" in the switch, and the "Transcribe again
    with …" action with its confirmation.
*   `crates/ironteams/src/ui_tests/voice_transcript.rs`: the label per engine, the note shown,
    the switch's name, the confirmation before Transcribe again.
*   `README.md`, `site/index.html`: the speech-to-text text (Whisper on the computer; ElevenLabs
    with your key sends the audio to ElevenLabs), and the "Docs synced to commit" markers.

### PR 4: Dictation with ElevenLabs

*   `crates/ironteams/src/backend/dictation.rs`: `Facts` gains `cloud_ready` (ElevenLabs chosen,
    key saved, not cooling off); `refuse` passes when `installed || cloud_ready`. With
    ElevenLabs the blocking task records only (samples kept in memory, 5-minute limit), at stop
    resamples once, converts to `i16`, calls `Cloud::transcribe` with `Audio::Pcm16` and sends
    progress to the panel. On `Failure` with Whisper installed it takes the Whisper slot and runs
    the existing `Cutter` and `Session` on the kept audio; the notice carries the reason. Esc
    drops the request and the audio.
*   `crates/ironteams/src/backend/dictation/tests.rs`: refusals with and without Whisper;
    fallback runs the cut parts on scripted processes and the notice names the reason;
    cancel during upload inserts nothing.
*   `crates/ironteams/src/ui_api.rs` (`DictationView`: `phase`, `progress`),
    `crates/ironteams/src/ui/dictation.rs`, `crates/ironteams/ui/organisms/dictation.slint`:
    "Sending to ElevenLabs… N%" and "Transcribing…" after the stop.
*   `crates/ironteams/src/ui_tests/dictation.rs`: the panel's upload line.
*   `crates/stt/tests/dictation.rs`: unchanged; it must keep passing (no audio on disk).
*   `crates/ironteams/src/backend/EGM.md`, `crates/ironteams/src/ui/EGM.md`.

### Verification Plan

*   **CI, every PR:** `check`, `clippy`, `clippy-tests`, the tests named above,
    `scripts/check-stt-layers.sh` (stt still has no network and no workspace dependency). UI
    screenshot diffs from PR 2 and PR 3 get the `visual-change` label.
*   **No real key in CI.** Fixtures are captured once from a real request on one of the author's
    own recordings, with the key removed, and dated in the test file.
*   **Live checklist for the author** (after PR 3, again after PR 4), on the Linux build:
    1.  Save the EU-residency key: status says it works and names the EU host.
    2.  Save a key without the speech-to-text permission: the exact permission text shows.
    3.  Transcribe one of the Gate E1 messages: progress, then the text with the ElevenLabs
        label; the same text as the Gate E1 script (no fillers).
    4.  Network off, Transcribe: "Can't reach ElevenLabs." within about 10 s, then Whisper's text
        with the note; with Whisper removed, the reason and "Try again".
    5.  Dictate 20 s of Egyptian Arabic with English terms: the text at the cursor, nothing sent;
        the time from stop to text noted.
    6.  Make a problem report: no key, no `xi-api-key` value in it.
    7.  Switch back to Whisper: the next Transcribe makes no ElevenLabs request (log line).

--------------------------------------------------------------------------------

*Drafted with EGM*
