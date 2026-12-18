# Meeting summaries (Claude summarizes a meeting from its transcript)

* **Author:** Mohamed Eslam
* **Date:** 2026-12-17
* **Inputs:** one Goldfish brainstorm over five concepts (see also
  [ticket links](concepts_brief_ticket_links.md), [waiting on me](concepts_brief_waiting_on_me.md),
  [my day](concepts_brief_my_day.md), [global shortcuts](concepts_brief_global_shortcuts.md));
  `docs/designs/mcp-attachments-and-transcripts.md` (probe A0, slice A4);
  `docs/designs/mcp-access-control.md`; `plans/meetings.md` M1.4; `plans/meeting-recaps.md` R1.3;
  [concepts_brief_call_transcripts.md](concepts_brief_call_transcripts.md); code under
  `crates/teams-proto/src/recaps.rs`, `crates/ironteams/src/backend/appstore`, `crates/mcp`.

## Reviewer status

| Reviewer | Lens | Status |
| --- | --- | --- |
| `egm-design` | Architecture and design | completed |
| `egm-codebase-details` | Code accuracy and reuse | completed |
| `egm-zoom-out` | Scope and simplicity | completed |
| `egm-comprehension` | Naive reader and end user | completed |
| `egm-implementation-readiness` | Buildability, rollout | completed |
| `egm-structural` | Crate structure and maintenance | completed |
| `egm-inventive-catalyst` | Contradictions and transforms | completed |

The reviewers did not read the branch `feat/mcp-meeting-transcripts` (only its ref exists in
`.git/refs/heads`); statements about it are based on `dev` code and docs.

## Overview

After a meeting the user wants a short summary, the decisions and the action items, and sometimes
to post them in the meeting chat. The hypothesis under review: IronTeams returns the meeting's
transcript through a new MCP tool (`read_meeting_transcript`, being built on
`feat/mcp-meeting-transcripts`); Claude writes the summary in the conversation; posting goes through
the existing `draft_message` with explicit approval. No AI or API key inside IronTeams, nothing
stored. Which Microsoft endpoint serves transcripts is not proven: Graph is refused with
AADSTS65002; candidates are MCPS `meetings/contents` or the `.vtt` or `.docx` file on the
organizer's OneDrive.

The reviewers agree the summary and posting parts need no new code: the summary is a prompt and
the draft path exists. The feature is the transcript tool, which is already planned as slice A4 of
`mcp-attachments-and-transcripts.md`, and it is blocked on a live probe that cannot run on the work
account.

## Analysis

File references are to `/data/personal_projects/teams-in-rust`.

### Blockers

**1. No endpoint is proven, and there is nowhere to test.** (all seven lenses)
- Every candidate is already coded in `crates/teams-proto/src/recaps.rs` and marked UNVERIFIED in
  its header (lines 1-23):
  - MCPS `user/meetings/contents` (`recap_meetings`, `recaps.rs:620-634`); a live tenant answered
    401 (`backend/appstore/source.rs:485-487`, `docs/protocol.md:575,590`).
  - SharePoint `media/transcripts/<id>/streamContent?format=vtt` (`sharepoint_transcript`,
    `recaps.rs:637-666`), unverified.
  - Graph `/drives/<d>/items/<i>/content` for a `.vtt` (`drive_file_text`, `recaps.rs:669-678`),
    proven only for the user's own Recordings folder; the organizer's file needs the user to have
    access.
- Graph transcript scopes fail with AADSTS65002 (`docs/research/token-probe-and-ui-survey.md:3`).
- Transcripts of meetings that were transcribed but not recorded may live in Exchange, not OneDrive
  (`docs/research/calendar-meetings.md:291`); the file route cannot reach them. `.docx`-only
  transcripts have no reader.
- Meetings are not allowed on the work account (`plans/meetings.md:84`,
  `plans/meeting-recaps.md:19-23`). The probe needs a test tenant, personal accounts, or the
  employer's explicit OK.
- The desktop app already reads transcripts through `src_transcript`
  (`backend/appstore/source.rs:502-529`); the MCP tool should call the same fetch, not a second one.
- `mcp-attachments-and-transcripts.md` probe A0(a) is the existing plan for this; record results
  there rather than in a new document.

### Major

**2. The access rule already exists and needs three switches.** (design, codebase-details,
implementation-readiness, structural; verified)
- `crates/mcp/src/policy.rs:517-518` and the test
  `a_meeting_transcript_needs_the_calendar_switch_the_chats_level_and_its_switch`
  (`crates/mcp/src/policy/tests.rs:533`): the calendar switch, the meeting chat at Read or higher,
  and that chat's attachments switch. The hypothesis does not state it.
- Posting the summary separately needs the meeting chat at "Can read and draft".
- Refusal texts are fixed and do not say which switch is missing. Inside the app (not to the AI),
  the meeting's AI-access chip should say which of the three is off.
- New `TOOL_GATES` row (`Resource::Meeting`, `Need::Attachments`), access-log outcome, gate-matrix
  tests.
- Note: the call-transcripts brief decided its own MCP gate as "the call's chat level only, no
  attachments switch". If the two tools merge (item 4), the two rules must be reconciled.

**3. Size and paging.** (all code-reading lenses)
- One hour is about 10k words, 15-25k tokens, more in Arabic. Tool output is capped at 20,000
  characters (`MAX_TRANSCRIPT`, `server/text.rs:248`). A clipped transcript summarized as if whole is
  the main quality risk.
- Required: page by time window with "part 1 of N"; compress (merge consecutive lines from one
  speaker, drop per-line timing, keep minute stamps); a summary from partial text must say so.
- A meeting can have several transcripts (stopped and restarted); a recurring meeting shares one
  chat across occurrences. Take the occurrence and match transcripts by time window.
- In-memory cache for the paging session only, which keeps "nothing stored on disk" true.

**4. One source-neutral tool.** (design, zoom-out, codebase-details, inventive-catalyst)
- The call-transcripts work (`concepts_brief_call_transcripts.md`, slice 6) plans an MCP tool for
  IronTeams' own call transcripts. Two tools for "what was said in this meeting" would confuse
  Claude and double the gate work. `read_meeting_transcript` should return whichever source exists,
  labeled with the source.
- Teams' Arabic transcription is weak for this user: the call-transcripts probe measured 9 of 30
  English terms kept by Teams against 27 of 30 by ElevenLabs (`docs/egm/call_transcripts_probe_plan.md`,
  Results). For Egyptian Arabic meetings, IronTeams' own transcript may be the better source.

**5. "No transcript" will be the common answer.** (comprehension, zoom-out, codebase-details,
design)
- Most meetings are never transcribed. Failure kinds need fixed, plain answers that tell Claude not
  to invent a summary: no transcription in this meeting (the organizer has to start it), not ready
  yet (`RecordingAccess::Processing`, `recaps.rs:560-567`), expired or deleted, no access (403 maps
  to the generic "Teams did not allow this request", `gateway.rs:206-209`), unreadable format.
- The meeting chat already announces transcripts and recordings (`parse_transcript_message`,
  `recaps.rs:538-549`; `parse_recording_message`, `recaps.rs:493-532`), so the tool can tell from
  the chat alone whether a transcript exists before fetching a file.
- Design: the answer must not reveal whether a transcript exists when access is refused.

**6. How the user asks and how Claude finds the meeting.** (comprehension, design)
- No button in the app; the user types "summarize my 10:00 meeting". The tool should accept a
  calendar event (occurrence) or the meeting chat id, and say how Claude finds it (`calendar_agenda`,
  `meeting_detail`).
- Inventive-catalyst: name the transcript by meeting chat id plus the transcript notice's message
  id, so the chat gate covers it.

### Minor

- Account types: Teams free has no Apps subsystem, so no recaps (`account_gate.rs:36-43`); guest
  meetings need that organization's token; `/meet/` joins with no chat stay Blocked
  (`mcp-access-control.md:66`). Say "not available" plainly.
- Posting: a summary in the meeting chat reaches every attendee, and action items assigned by name
  can be wrong. The draft preview and explicit approval already cover it; the preview must show the
  whole text. `draft_message` limit is 20,000 characters (`write.rs:24`); split long summaries.
- Transcript text is other people's words: already in the server instructions
  (`server/mod.rs:52`); keep it in the tool description.
- Language of the summary follows the conversation, per the draft rules; ask when the meeting mixed
  languages.
- Do not ship the tool, or change `docs/mcp.md` ("Not yet: meeting transcripts", lines 154 and 472),
  before one source passes its probe. Update `mcp-access-control.md` "Future Improvements" (line 322)
  when it ships.
- Observability: one access-log line per call with a coarse outcome code (transcript_ok,
  none_announced, processing, gone, no_access, unreadable_format, endpoint_refused, too_large) and
  which source answered; HTTP status only, never body text.
- Structure: one `Backend` method in `crates/mcp/src/gateway.rs` returning a neutral type (reuse
  `recaps::Cue`); wire parsing stays in `teams-proto` or `onedrive`; tool code in its own file under
  `crates/mcp/src/server/`. The endpoint proof is a separate first PR through `ironteams-cli`, with
  results in `docs/protocol-meetings.md` or the A0 section.

### Contradictions and transforms

| Contradiction | Transform | Trade-off |
| --- | --- | --- |
| A summary needs a transcript vs. no proven endpoint | Chain of sources tried in order, each labeled: chat's transcript notice to SharePoint, `.vtt` via Graph, MCPS; later IronTeams' own call transcript | More code paths; each needs its own probe |
| No transcript at all vs. a summary anyway | Recording audio through the `read_attachment` video path plus local Whisper (inventive-catalyst) | About 30 minutes CPU per meeting hour, no speaker names, large downloads; never ElevenLabs for others' meeting audio |
| Live captions as a source vs. "nothing stored" and others' consent | Keep caption lines in memory for the call only; offer "summarize so far" during the call (inventive-catalyst) | Nothing after the call; lost on crash; captions are unverified live |
| Whole meeting vs. 20k cap | Compress, page by time, label partial | Claude must read several pages |

**Ideal Final Result:** "Summarize my 11:00 meeting." Claude gets one compressed, paged transcript
from whichever source exists, through the meeting chat the user already shared, writes the summary
in the conversation, and posts only an approved draft. Nothing stored, no AI inside IronTeams, no
new permission.

### Where the reviewers disagree

- **Is this a feature?** Zoom-out: no; it is "finish the transcript tool" plus a documented prompt
  or Claude skill. Others treat the summary flow as the feature but agree no summary code belongs in
  IronTeams.
- **Recording audio plus Whisper as a fallback source.** Inventive-catalyst proposes it; the
  call-transcripts brief's consent concerns apply, and no other lens raised it. Open.
- **Captions during the call.** Inventive-catalyst only; depends on the call-transcripts probe.

## Goals vs. Non-Goals

* **In-Scope Goals:**
  * `read_meeting_transcript` returning a paged, compressed transcript with speaker names and minute
    stamps, labeled with its source.
  * The existing three-switch gate, a `TOOL_GATES` row, pinned refusal texts and access-log outcomes.
  * Fixed plain answers for every "no transcript" case.
  * Finding the transcript from the meeting chat's notices and the calendar occurrence.
  * Reusing `recaps.rs` fetch and parse code shared with the app's Recaps page.
  * Summary and posting through Claude and `draft_message`, with explicit approval.
* **Out-of-Scope Non-Goals:**
  * AI, API keys or summary storage inside IronTeams.
  * Starting Teams transcription or recording.
  * A summary button in the app.
  * Reading `.docx` transcripts in v1 (unless the probe shows it is the only form).
  * Shipping before a source passes its live probe.

## Alternatives Weighed

* **Graph transcript API.** Rejected: AADSTS65002.
* **A second fetch path inside the MCP server.** Rejected in review: reuse `src_transcript` and
  `recaps.rs`.
* **A separate tool per source (Teams transcript vs. IronTeams call transcript).** Rejected in
  review: one source-neutral tool.
* **Summary generated inside IronTeams.** Rejected by author: no AI in the app.
* **Recording audio plus local Whisper when no transcript exists.** Open (inventive-catalyst).
* **In-memory captions and "summarize so far".** Open, depends on the call-transcripts probe.
* **Documented prompt or Claude skill instead of a feature entry.** Open (zoom-out).

## Key Decisions & Staging for Next Steps

### Carried forward from the author (with review flags)

1. IronTeams returns the transcript through MCP; Claude summarizes. *Kept.*
2. Posting through `draft_message` with approval. *Kept; needs "Can read and draft".*
3. Nothing stored. *Kept; in-memory paging cache allowed.*
4. Endpoint not yet proven. *Blocker: test tenant or employer OK needed.*

### Must be decided before `/egm:egm-draft`

- Where the probe runs (test tenant, personal accounts, or employer OK on the work account).
- Which sources count as supported, and the wording for the rest.
- One tool for Teams transcripts and IronTeams call transcripts, and one gate rule for both (three
  switches here vs. chat level only in the call-transcripts decision).
- How the meeting is named in the tool (event occurrence, meeting chat id, transcript notice id).
- Whether recording audio plus Whisper is a fallback at all.

### Staging

- **Probe A0(a), live:** organizer's own recorded and transcribed meeting; same meeting as an
  attendee; as a guest; transcription on and recording off; a personal account; `.vtt` read on the
  organizer's drive by an attendee; a `.docx`-only transcript; an Arabic meeting for text quality.
  Record status codes and shapes in `mcp-attachments-and-transcripts.md`.
- **PR 1:** CLI probe command and protocol notes, if the probe needs code.
- **PR 2:** `Backend::meeting_transcript` with a neutral type, compression and paging, gate row,
  outcome codes, fixture VTT tests.
- **PR 3:** docs (`docs/mcp.md`, `crates/mcp/EGM.md`, server instructions, access-control Future
  Improvements) and a documented summary prompt.
- **Later:** IronTeams' own call transcripts as a second source when that work lands.
- Order: independent of the other four briefs; must wait for the probe. "My day" reuses its meeting
  gate path.

### Decided after the review (2026-12-17, author)

- The transcript tool is built in PR #338 (read_meeting_transcript): SharePoint media/transcripts next to the recording; access follows the meeting chat's level only (author's choice, overriding the older three-switch rule).
- Summaries wait for the live transcript check on the KB Search Planning meeting when the next release ships.
