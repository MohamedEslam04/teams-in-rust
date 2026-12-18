# "Waiting on me" (messages that still need my reply)

* **Author:** Mohamed Eslam
* **Date:** 2026-12-17
* **Inputs:** one Goldfish brainstorm over five concepts (see also
  [ticket links](concepts_brief_ticket_links.md), [my day](concepts_brief_my_day.md),
  [global shortcuts](concepts_brief_global_shortcuts.md),
  [meeting summaries](concepts_brief_meeting_summaries.md));
  `plans/beyond-teams.md` (B1 Catch up, B2 Remind and Snooze, B4 quiet hours);
  `docs/designs/mcp-access-control.md`; code under `crates/ironteams`, `crates/store`, `crates/mcp`.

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

The user reads a message, means to answer, and forgets. Teams has nothing that lists "things I
still owe a reply". IronTeams would keep that list.

The hypothesis under review: an item is a message that @mentions the user, or a 1:1 chat whose last
message is from the other person, with no reply from the user for 2 working hours (quiet hours
excluded). It leaves the list when the user replies in that chat, reacts to the message, or
dismisses it. It shows as a "Waiting on me · N" chip next to the existing "Catch up" chip, opening a
short list, and an MCP tool returns the same list for chats shared with AI.

The reviewers agree the gap is real and the "read but not answered" case is the part Teams does not
cover. They also agree the hypothesis, as written, produces two different lists in two processes,
counts the wrong mentions, measures the wrong hours, and will be noisy on day one.

## Analysis

File references are to `/data/personal_projects/teams-in-rust`.

### Blockers

**1. The chip and the MCP tool are computed in two processes from two sources.** (all seven lenses)
- The MCP server is a separate process (`ironteams --mcp-serve --account <label>`) and may never
  depend on `store` (`crates/mcp/Cargo.toml:41-47`, `crates/mcp/EGM.md:58`,
  `scripts/check-stt-layers.sh`). The access design rejected a proxy through the app
  (`mcp-access-control.md`, Alternative C) and opening the store from the server (Alternative D).
- So the chip reads the local cache, the tool reads Teams live, and "Dismiss" stored in the app is
  invisible to the tool. Claude would list items the user dismissed, and the counts would differ
  for reasons the user cannot see.
- Agreed fix: one pure rule with no I/O, fed by each side with its own data. Structural proposes a
  new small crate (for example `crates/waiting`) with a neutral `Candidate` input and one function,
  because `ironteams` is the binary crate and `mcp` cannot depend on it. `catch_up.rs`
  (`crates/ironteams/src/catch_up.rs`) is the pattern but lives in the wrong crate for sharing.
- Even with one rule the lists still differ: the tool sees shared chats only, and live data can be
  newer than the cache. The tool description and the app must say so.

**2. "Working hours" is not defined, and quiet hours are the wrong clock.** (all lenses)
- Quiet hours are a banner window, off by default (`crates/ironteams/src/support/quiet.rs:95-109`,
  `appearance/src/general.rs:258-266`). With them off, "2 working hours" is wall-clock time, so a
  Thursday-evening 1:1 is "waiting" on Friday morning and weekends pile up. Egypt's weekend is
  Friday and Saturday.
- `in_quiet_hours` answers "is this instant inside a window"; no function measures time between two
  instants minus excluded windows. One is needed, with tests across midnight, weekends and DST.
- Outlook working hours are already parsed with days and time zone
  (`crates/calendar/src/settings.rs:23-37`, `:74`), but need a mailbox, so not for personal accounts.
- The quiet-hours function lives in the binary crate; the shared rule cannot call it. Structural:
  move the pure function next to its type in `appearance` first, and have the shared rule take a
  "counted time" argument.
- Note: `plans/beyond-teams.md` names `backend/quiet.rs`; the file is `support/quiet.rs`.

### Major

**3. The local store cannot say "last message is from the other person" after a restart.**
(codebase-details, implementation-readiness)
- `ConversationRow` has no last-sender column (`crates/store/src/model.rs:46-57`); sync stores a
  preview and `unread` only (`backend/sync.rs:330-355`). Messages are stored only for chats opened,
  live pushes and activity fetches (`live.rs:173`, `sync.rs:526`, `activity.rs:577`).
- The server's `Conversation.last_message` has the sender (`teams-proto/src/model.rs:337-348`). So
  either keep this state from the in-memory sync result, or add a store column (a migration, which
  makes rollback fail: `migrations.rs:176-184`).
- Probe: after a cold start, how many chats have a cached newest message?

**4. "Waiting" is not "unread", and existing mention plumbing is read-bound.** (codebase-details,
zoom-out, inventive-catalyst)
- Stored `unread` means "last message from others after the read point" (`sync.rs:339-341`). A chat
  read but not answered is the target and is not unread.
- `has_unread_mention` and `Store::mention_candidates` (`store/src/lib.rs:577-602`) see only
  top-level messages, the newest 30, after the read point. Read mentions drop out. The activity feed
  (`teams-proto/src/activity.rs:80-96`, used by MCP `catch_up` at `read.rs:405-428`) is the complete
  server-side source.

**5. "A message that mentions me" has three definitions in the code.** (design, codebase-details,
implementation-readiness, zoom-out)
- `teams_proto::mentions::mentions_me` and `backend/mentions.rs:140-150`: person-me or @everyone.
- `other_accounts.rs:254-257`: person-me only.
- `ActivityKind::is_mention` (`activity.rs:68-77`): also team, channel and tag mentions.
- Recommended by design, codebase-details and implementation-readiness: person mentions only; never
  team, channel or everyone mentions; tag mentions maybe later.

**6. Noise and the first-run flood.** (design, zoom-out, comprehension, implementation-readiness,
inventive-catalyst)
- Many 1:1 chats end with the other person ("ok", "شكرا", a 👍, a missed-call notice). On first run
  every such chat, months old, becomes an item.
- Exclude: non-chat content (`is_chat_content`, `teams-proto/src/model.rs:63-66`), bots and apps
  (`is_bot_mri`, `backend/util.rs`; the Linear and Workflows 1:1s), system ids (`28:`, `48:`), the
  user's Notes chat, muted, hidden and snoozed chats.
- Look back at most a few days (design: 7; zoom-out: 3).
- Probe on the author's cache: how many 1:1 chats match the rule today.

**7. When an item leaves the list.** (design, codebase-details, zoom-out, comprehension)
- Channels: only a reply in that post's thread clears it, not a post elsewhere in the channel.
- Group chats: a later message from the user clears it; a reply older than the mention must not.
  Whether someone else answering clears it is undecided.
- Reactions: only to that exact message. The user's own reaction is known (`Reaction.users`,
  `model.rs:126-150`) but only after the message is fetched again; a reaction from the phone arrives
  late.
- Replies from another device count only after that chat syncs.
- Reading does not clear an item. Users will expect it to, and will not guess that a reaction does.
  The list needs a visible "Done" and a line saying what clears an item.
- A deleted mention, or a chat the user left, drops out.
- Inventive-catalyst: a call with that person (call log has `threadId` and the other id,
  `crates/calling/src/history.rs`) could also clear it.

**8. Dismissal is local state.** (structural, implementation-readiness, design, codebase-details,
zoom-out)
- Options: (a) the MCP list ignores dismissals and says so; (b) the app writes a small per-account
  file next to `mcp-access.json` with its own `format_version`, read by the server (fail-open is
  acceptable because dismissals are hints); (c) no dismissal in v1.
- Dismiss overlaps B2 Remind and Snooze (`backend/remind.rs`). Design and inventive-catalyst:
  replace "Dismiss" with "Done" plus "Remind me later", reusing B2.
- Stored like reminders: kv key per own MRI, survives Clear cache unless listed.

**9. Overlap with Catch up and placement.** (comprehension, codebase-details, zoom-out, design,
inventive-catalyst)
- The Catch up chip sits in the sidebar header row with the title, New chat and options buttons in
  320 px (`crates/ironteams/ui/organisms/sidebar.slint:466-583`), not above the list. A second chip
  there does not fit in Arabic at large font scale.
- An unread mention would count in both chips.
- Transform raised by zoom-out and inventive-catalyst: separate by state. Catch up = unread.
  Waiting = read but not answered (read point already known, `read_horizon_ms`,
  `crates/mcp/src/server/read.rs:392`). The two never count the same item.
- Placement options: a fifth quick view next to unreads, mentions, saved and followed
  (`sidebar.slint:484-485`, `backend/find/quick_lists.rs`), a chat-list filter next to Unread, a
  section inside Catch up, or a second chip row.
- The existing Arabic "اللحاق · {}" (`ironteams.po:4422`) is formal, not Egyptian; the new label
  needs Egyptian wording, and the number and "·" must not flip in RTL.

**10. The MCP tool must filter before it computes.** (structural, implementation-readiness,
codebase-details)
- Same per-conversation permit and re-check as `catch_up` (`server/read.rs:355-436`), a
  `TOOL_GATES` row (`crates/mcp/src/policy.rs:570-612`; a test fails without one), the standard
  account-wide footer "N other conversations are not shared" and nothing else about blocked chats.
  A per-query count of hidden waiting items would be an oracle the access design forbids.
- The `mcp` feature is off in releases unless `IRONTEAMS_MCP` is set; the shared rule must not be
  behind that feature or the chip disappears.

### Minor

- Multiple accounts: the chip covers the open account only; other accounts are polled once a minute
  for the chat list with no stored messages (`backend/other_accounts.rs:4-32`). Say "this account".
- Teams free: chats and the activity feed work; no channels. Guest tenants use a different self MRI;
  candidate builders take `self_mri` as an argument.
- Offline: show the cached list with "as of HH:MM"; add nothing new while offline.
- Re-evaluation is time-based: compute from `now` on a tick (B2 has a 15-second tick); store no
  "waiting since" value.
- Name: "Waiting on me" can read as "waiting for me to come online". Suggested: "Waiting for your
  reply", and show "waiting since 14:20", not the 2-hour rule.
- Observability: debug counters (added, cleared by reply, reaction, done, expired), no names.

### Contradictions and transforms

| Contradiction | Transform | Trade-off |
| --- | --- | --- |
| Accurate list vs. no noise | Separate by state (read but unanswered only); person mentions only; content and person filters; short lookback | Unread mentions past 2 h show only under Catch up |
| Fixed 2 h vs. how this user answers | Learn a per-person threshold from past reply delays, 30 min to one working day, 2 h until enough history (inventive-catalyst) | Less predictable; needs one plain line ("you usually answer Sara within an hour") |
| One list vs. two processes | One pure rule, two candidate builders; or the app writes a derived file the server reads | First repeats fetch cost; second goes stale while the app is closed |
| Narrow leave rules vs. how people answer | Any later activity toward that thread or person clears it, including a call | A call about something else clears it wrongly |

**Ideal Final Result:** a short list of messages the user would call "I owe them an answer",
measured in real working hours, cleared by any reply from any device, with Claude seeing the same
list limited to shared chats.

### Where the reviewers disagree

- **Scope.** Zoom-out: no new chip, no dismissal, no quiet-hour arithmetic, no new MCP tool; add a
  "no reply since" flag to `catch_up` and a section to the Catch up list. Others design the full
  feature in slices.
- **Clock.** Design and inventive-catalyst: Outlook working hours, then quiet hours, then wall
  clock. Zoom-out: plain wall clock with the count restarting when quiet hours end.
- **Dismissal and MCP.** Structural and implementation-readiness: the tool ignores dismissals.
  Codebase-details: a shared file is the honest path if the lists must match.

## Goals vs. Non-Goals

* **In-Scope Goals:**
  * A list of person mentions and 1:1 messages the user read and did not answer after a set time,
    for the open account.
  * One pure rule shared by the app and the MCP tool, with one fixture table.
  * Leave rules for 1:1, group chats and channel threads, and a visible "Done".
  * Filters for bots, system messages, Notes, muted, hidden and snoozed chats, and a lookback limit.
  * Correct after restarts and offline (cached, with a time stamp).
  * MCP tool over shared chats only, with the standard footer and a `TOOL_GATES` row.
  * Egyptian Arabic label and RTL screenshot test.
* **Out-of-Scope Non-Goals:**
  * Detecting questions in group chats where the user was not mentioned.
  * Team, channel and @everyone mentions.
  * Lists across all signed-in accounts.
  * Anything written to Teams (no read receipts, no flags).
  * A per-query count of hidden items in the MCP output.

## Alternatives Weighed

* **Two separate implementations (app and tool).** Rejected in review: the lists drift apart.
* **Reuse unread and `mention_candidates`.** Rejected: read-bound; misses the target case.
* **Quiet hours as "non-working time".** Rejected by most lenses: a banner setting, off by default.
* **A second chip in the header row.** Open; space and RTL cost. Alternatives: quick view, filter,
  section in Catch up.
* **Store a "waiting since" timestamp and schedule.** Rejected: compute from `now` each tick.
* **New store column for last sender.** Open against keeping it from the in-memory sync result.
* **Dismissals shared with MCP through a file.** Open against "the tool ignores them".
* **Fold into `catch_up` with a flag, no new tool.** Open (zoom-out).
* **Per-person learned threshold.** Open, later slice.

## Key Decisions & Staging for Next Steps

### Carried forward from the author (with review flags)

1. Mention or 1:1 with no reply. *Flag: define "mention" (person only recommended), exclude bots and
   system messages, add a lookback limit.*
2. 2 working hours, quiet hours excluded. *Flag: define the clock; quiet hours are usually off.*
3. Leaves on reply, reaction or dismiss. *Flag: thread rules; dismissal invisible to MCP.*
4. Chip next to Catch up plus MCP tool. *Flag: overlap with Catch up; 320 px RTL header.*

### Must be decided before `/egm:egm-draft`

- Which mentions count.
- The clock: Outlook working hours, quiet hours, or wall clock; and whether 2 h is fixed or a picker
  (1 h, 2 h, 4 h, end of day).
- Whether Waiting and Catch up are exclusive (Waiting = read but unanswered).
- Placement: chip, quick view, filter or section in Catch up.
- Dismissal: Done only, Done plus Remind me later, and whether MCP sees it.
- Lookback limit (3 or 7 days).
- Whether someone else's answer clears a group-chat mention.
- Where the shared rule lives (new crate or `appearance`).

### Staging

- **Probes:** count matching 1:1 chats and mentions on the author's cache; how many chats have a
  cached last message after a cold start; whether the gateway's message type exposes the user's own
  reactions.
- **PR 0:** move the pure quiet-hours function to `appearance`; add an interval function.
- **PR 1:** the pure rule (new crate or module) with its layer check and shared fixtures.
- **PR 2:** app side: candidates from the store and sync, the UI entry point, Done and Remind, UI
  tests in the style of `ui_tests/catch_up.rs`, Arabic strings.
- **PR 3:** MCP tool: candidates from the gateway (shared "activity since T" helper with My day),
  gate row, footer, docs.
- **PR 4:** docs (README, `plans/beyond-teams.md`, `docs/mcp.md`, `crates/mcp/EGM.md`).

### Decided after the review (2026-12-17, author)

- Waiting on me holds only messages the user has READ and not answered, so it never repeats Catch up (unread).
- The 2 hours count inside the user's Outlook working hours (already parsed in calendar/src/settings.rs), so weekends do not pile up.
- Placement stays the chip next to Catch up plus an MCP tool for shared chats; the chip and the tool may differ (separate processes), and that is accepted.
