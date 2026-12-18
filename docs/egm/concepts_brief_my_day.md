# "My day" (an MCP tool for the daily standup)

* **Author:** Mohamed Eslam
* **Date:** 2026-12-17
* **Inputs:** one Goldfish brainstorm over five concepts (see also
  [ticket links](concepts_brief_ticket_links.md), [waiting on me](concepts_brief_waiting_on_me.md),
  [global shortcuts](concepts_brief_global_shortcuts.md),
  [meeting summaries](concepts_brief_meeting_summaries.md));
  `docs/designs/mcp-access-control.md`; code under `crates/mcp`, `crates/calling`, `crates/teams-proto`.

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

## Overview

Writing a daily standup means remembering what you did since yesterday. A new MCP tool would give
Claude, since a given time: what the user sent (grouped by chat or channel), what they received,
meetings attended, and calls made or received. Only chats shared with AI are included; unshared
chats do not appear, not even their names. Claude writes the standup from it. There is no UI in the
app.

The reviewers agree messages are the easy part and most of it already exists in the MCP tools.
Calls and meetings are the hard part: they are not chats, the server cannot reach the call log, and
naming the other side of a call can leak an unshared chat. The output is also large, and the result
is incomplete by design whenever real work happened in unshared chats.

## Analysis

File references are to `/data/personal_projects/teams-in-rust`.

### Blockers

**1. Calls and meetings have no defined gate, and a call can leak a name.** (inventive-catalyst,
structural, design, implementation-readiness, codebase-details, comprehension)
- The call log (`48:calllogs`, `crates/calling/src/history.rs`) carries the other person's MRI and
  display name. "You called X" from a Blocked 1:1 reveals who the user talks to, the leak rejected
  as Alternative G in `mcp-access-control.md:269-271`.
- Required: check each call record by the chat derived from it (`threadId`, or the
  `19:<a>_<b>@unq.gbl.spaces` id as `other_party` does at `crates/mcp/src/gateway.rs:2453`), through
  `Resource::from_conversation_id`; check group calls and meetings through the meeting chat
  (`Resource::Meeting`, which also needs the calendar switch, `policy.rs:90-92`, `:524-526`); drop
  records with no chat (phone calls, voicemail, outgoing group calls with no thread). Filter before
  formatting, never after.
- `TOOL_GATES` gives one resource kind per tool (`crates/mcp/src/policy.rs:570-612`). This tool
  touches chats, meetings and call records, so it needs a gate kind that issues per-item permits, as
  `catch_up` does (`call_permit`, `allows_now`). Structural: name that kind once so the next
  aggregate tool does not invent a third pattern.

**2. "Meetings attended" is not in the calendar.** (all code-reading lenses, comprehension)
- `calendar_agenda` and `meeting_detail` show invitations and the user's response, not attendance
  (`server/read.rs:566-607`). M1.5 attendance is deferred (`plans/meetings.md`).
- Two attendance sources exist: the call log (accepted, `is_group`, `thread_id`) and the meeting
  chat's `Event/Call` ended message with participants and seconds
  (`crates/teams-proto/src/meeting_events.rs:1-56`), which the chat's existing share setting already
  gates. `read_chat` hides those today (`is_chat_content`).
- If neither is used, call them "meetings on the calendar", not "attended".

### Major

**3. The server cannot reach the call log.** (design, implementation-readiness, codebase-details,
zoom-out)
- `mcp` does not depend on `calling`, and `calling` pulls cpal (alsa-lib), openh264 and ashpd.
  Required: move call-log parsing into `teams-proto` (as `recaps.rs` is), or depend on `calling`
  with default features off; CI must build `-p mcp --features server` on Windows and macOS.
- Personal (Teams free) accounts have no Calls subsystem (`account_gate.rs:36-43`); the tool should
  say so, not return an empty section.

**4. Request volume.** (design, codebase-details, structural)
- One `gateway.chats(call, since)` (`LIST_PAGE` = 100, `gateway.rs:67`), then pages from every
  active shared chat, then calendar and call log: 50 or more requests per call with 40-60 active
  chats. HTTP 429 maps to a fixed message (`gateway.rs:207-213`).
- Limits proposed: at most 4 requests in parallel, about 60 in total, a 20 s budget, a page cap per
  chat, a "partial" line when any cap or 429 cut the result, and an in-memory cache per `since` for
  a few minutes (never on disk).

**5. Output size.** (design, codebase-details, zoom-out, comprehension, structural)
- "Everything I received" is `catch_up` without the unread filter; a busy day is hundreds of
  messages, 30-60k tokens, more for Arabic. `MAX_BODY` is 4,000 per message (`server/text.rs:10`).
- Design's shape: sent messages in full (clipped); received messages in full only for 1:1 chats, the
  user's mentions and threads the user replied in; everything else as a count per chat; a total cap
  near `MAX_TRANSCRIPT` (20,000 characters, `text.rs:248`) with paging.
- The author chose "everything + what I received"; this shape keeps it but compresses the noisy part.

**6. Channel thread replies are missed by reading a channel.** (codebase-details,
implementation-readiness)
- A channel read returns root posts; replies need a thread read (`<channel>;messageid=<root>`).
  Search includes replies but is day-granular (`teams-proto/src/search.rs:28-29`), capped at 3 pages
  of 50 (`gateway.rs:71-73`) and needs a non-empty query (`read.rs:447-450`).
- Probe: can Substrate search filter by sender (`from_person` = me) and time, and how late is its
  index?

**7. The standup will have gaps, and Claude may not notice.** (comprehension, design,
inventive-catalyst, zoom-out, codebase-details)
- Real work may be in Blocked chats. The tool must keep the standard account-wide footer ("N other
  conversations are not shared", `mcp-access-control.md:44`) and say "only shared chats" in its
  output. A per-query count ("you were active in 3 unshared chats") is an oracle the design forbids.
- Inventive-catalyst: in the app, a short list of Blocked chats the user posted in today, each with
  the existing access chip (`ui/organisms/ai_access.slint`), so the user can share exactly what the
  standup needs. Design: a later access level "AI may see only my own messages here". Both are
  policy changes, not v1. Rejected by inventive-catalyst: "my own messages in any chat" as a switch
  (the user's own messages carry pasted secrets).
- When nothing is shared, the tool should say so instead of returning an empty list.

**8. "Since a given time".** (comprehension, design, structural, implementation-readiness)
- MCP prints UTC; a standup is a local-time idea. Accept a local day ("today", "yesterday", "last
  working day") or an ISO time with offset, and print the boundaries used.
- Default when no argument: "since the start of the previous working day". With Egypt's Friday and
  Saturday weekend, Sunday's standup covers Thursday. `catch_up`'s 24-hour default would miss it.
- One working-days rule shared with "Waiting on me" (Outlook working hours from
  `crates/calendar/src/settings.rs`, then a fallback).

**9. Shared "activity since T" layer.** (design, inventive-catalyst, codebase-details, structural)
- `catch_up` already has a private loop over allowed conversations (`server/read.rs:355-436`). "My
  day", the "Waiting on me" tool and `catch_up` should share one gateway helper (per conversation:
  messages since T, my last message time, my reactions, person mentions, each permit-checked), with
  one cap and throttle policy. A gate fix then applies to all three.
- New tool code in its own file (`crates/mcp/src/server/day.rs`), not in `read.rs`.

### Minor

- Sent: say whether replies, edits, deleted messages, voice messages, files and messages Claude sent
  through `send_draft` count. Messages sent by Claude are the user's sends and should count, stated.
- Multiple accounts: one server per account (`--mcp-serve --account <label>`); a guest organization
  needs a second server. Say so in the tool text.
- Other people's words are data; use the same `DATA_LINE` marking as watch events.
- Observability: log counts per call (conversations considered, read, skipped by gate, by cap,
  throttled, truncated), no names.
- The MCP feature is off in releases unless `IRONTEAMS_MCP` is set.

### Contradictions and transforms

| Contradiction | Transform | Trade-off |
| --- | --- | --- |
| Complete day vs. privacy of calls | Gate each call by its chat; meetings by their chat; drop what has no chat; attendance from the call log or the chat's `Event/Call` message | Attended meetings in Blocked chats vanish silently |
| Complete standup vs. most work in Blocked chats | In-app list of Blocked chats posted in today, with the access chip | Access granted this way lasts; "today only" would need a new state field |
| Everything received vs. token budget | Full text where the user is involved, counts elsewhere, paging | Claude may miss context in busy channels |
| New tool vs. more gate surface | One shared "activity since T" fetch, thin tools on top | Tools change together |

**Ideal Final Result:** Claude asks once and gets a compact, paged account of what the user sent,
the conversations they took part in, and the calls and meetings they joined, with nothing from a
chat the user did not choose to share, and a clear note when the picture is partial.

### Where the reviewers disagree

- **New tool or parameters.** Zoom-out: add `since_hours` to `list_chats` and `after_ms` to
  `read_chat`, use `calendar_agenda` with a negative `from_day`, and let Claude assemble it. Design:
  that costs less code but more calls, more tokens and more variance; a dedicated tool is justified
  only with the compressed output shape.
- **Calls in v1.** Structural and zoom-out: messages and meetings first, calls deferred until each
  call maps to a chat. Inventive-catalyst and design: the call log is the single source for both
  calls and attended meetings.
- **Meeting attendance source.** Call log (inventive-catalyst, design) vs. the meeting chat's
  `Event/Call` message (codebase-details).

## Goals vs. Non-Goals

* **In-Scope Goals:**
  * One MCP tool returning sent messages, received messages in shared chats, and (once gated)
    attended meetings and calls, since a local day or time.
  * Default window: the previous working day.
  * Per-item permits, standard footer, `TOOL_GATES` row and gate-matrix tests.
  * Caps on requests, time and output; paging; an honest "partial" line.
  * Channel thread replies by the user included.
  * Plain statement when the account type has no calls, or nothing is shared.
* **Out-of-Scope Non-Goals:**
  * Any UI in the app (beyond the possible later Blocked-chats prompt).
  * Unshared chats, their names or a per-query count of them.
  * Cross-account merging.
  * Calendar invitations reported as attendance.
  * Phone (PSTN) calls and voicemail.
  * Storing the result on disk.

## Alternatives Weighed

* **Parameters on existing tools, no new tool.** Open (zoom-out); cheaper code, more tokens.
* **Make `mcp` depend on `calling`.** Rejected in review unless features are off: pulls the media
  stack into the server.
* **Filter call records after formatting.** Rejected: leaks names on a bug.
* **Calendar as the attendance source.** Rejected: invites, not attendance.
* **Count of unshared chats active today.** Rejected: query-dependent count is an oracle.
* **Switch for "my own messages in any chat".** Rejected by inventive-catalyst: pasted secrets.
* **Access level "only my own messages here".** Open, policy change, later.
* **Search-only implementation.** Rejected as the only source: day-granular, needs a query, capped.

## Key Decisions & Staging for Next Steps

### Carried forward from the author (with review flags)

1. Sent, received, meetings and calls since a time. *Flag: received needs a compressed shape; calls
   need a gate and a data path.*
2. Shared chats only, no names of unshared chats. *Kept; keep the standard footer.*
3. For writing the standup. *Flag: say in the output that the picture may be partial.*

### Must be decided before `/egm:egm-draft`

- New tool vs. parameters on existing tools.
- Default window and time-zone rule; "previous working day" definition.
- Received: everything, or full text only where the user is involved and counts elsewhere.
- Attendance source: call log, `Event/Call` message, or both; or "on the calendar" wording.
- Calls in v1 or deferred; where call-log parsing moves.
- What counts as "sent" (edits, deletions, files, Claude-sent).

### Staging

- **Probes:** search by sender and time; whether call-log entries carry the meeting chat's thread id
  and include calls from the phone; whether a missed meeting appears.
- **PR 1:** shared "activity since T" helper in the gateway, refactoring `catch_up` onto it with no
  behaviour change.
- **PR 2:** the tool with messages only: caps, paging, footer, gate row, tests.
- **PR 3:** meetings through the meeting gate.
- **PR 4:** call-log parser moved to `teams-proto`, calls gated per chat.
- **PR 5:** docs (`docs/mcp.md`, `crates/mcp/EGM.md`, server instructions).
- Order: after the "Waiting on me" rule exists (they share the helper) and, softly, after the
  meeting transcript work (same meeting gate path).

### Decided after the review (2026-12-17, author)

- A call is listed only when its chat is shared with AI; calls with no chat are left out.
- Meetings attended come from the call log or the meeting chat's call-ended message, not from calendar invites.
