# Waiting on me

* **Author:** Mohamed Eslam
* **Date:** 2026-12-18
* **Status:** implemented (first version), not tested live
* **Inputs:** `docs/egm/concepts_brief_waiting_on_me.md` (the review and the decisions made after
  it), the approved mockup (board Main).

## Overview

People read a message, mean to answer, and forget. Teams has no list of "messages I still owe a
reply". IronTeams keeps one: a **Waiting on me · N** chip next to **Catch up** opens a short list,
and the MCP tool `waiting_on_me` gives the same list for the chats shared with AI.

Catch up lists what is unread. Waiting on me lists what was **read and not answered**, so the two
never hold the same message.

## The rule

A conversation waits on me when its **last message**:

1. is from a person other than me: not an app or bot (`28:`), not a system id (`48:`), not a system
   event (only text and rich text count);
2. is in a **1:1 chat**, or **@mentions me by name** in a group chat, a meeting chat or a channel.
   @everyone, team, channel and tag mentions do not count;
3. was **read**: the read position is at or after it and the chat is not marked unread;
4. has **no answer**: nothing of mine came after it, I did not react to it, and I did not mark it
   **Done**;
5. has waited **2 working hours**, and was sent in the **last 7 days** (wall clock), so a first run
   does not bring back months of old chats.

It leaves the list when I reply (from any device, once a sync lists it; a reply sent from here at
once), react to the message, or press Done. A newer message from the other side brings the chat back
(Done belongs to one message).

### Working hours

* The user's **Outlook working hours** (mailbox settings: days, start, end and time zone), read by
  the calendar at start (`load_calendar_meta`) and saved, so a start without a network has them.
* **Fallback** when there are none (Teams free has no mailbox; a work account before the calendar
  loads): **09:00 to 17:00 local time**, **Sunday to Thursday** in the zones whose weekend is Friday
  and Saturday (Egypt, the Gulf, Jordan, Iraq, Algeria, Sudan, Libya, Syria, Yemen, Israel and
  Palestine, Bangladesh), **Monday to Friday** elsewhere.
* **Quiet hours** (Settings, when they are on) are taken out of the working hours.
* Windows that run past midnight belong to the day they start on; daylight saving moves the hours
  with the local clock.

Nothing stores a "waiting since": the list is worked out again from `now` (on every redraw of the
chat list and once a minute).

## The screen

* The chip row under the **Chat** title holds **Catch up · N** and **Waiting on me · N** (a clock
  icon; Arabic "مستنيين ردك · N"). A chip with nothing to count is not drawn, and with neither the row
  takes no room. Catch up moved from the title row into this row, as in the mockup, so the title row
  keeps its room in a narrow list and in Arabic.
* The chip opens a list over the chat list: "Waiting on me", "Read, not answered", then one row per
  chat, the longest waiting first: avatar, sender, "waiting 3h 10m", "1:1 chat" or "Mentioned you in
  <chat>", the start of the message, **Reply** (opens the chat or channel) and **Done**. Escape, a
  click elsewhere in the list, Reply and the chip close it. After the last Done it says "Nobody is
  waiting on you."
* The list stays inside the chat list's width (360 px when the list is that wide).

## The MCP tool

`waiting_on_me` (gate: chats, Can read) applies the same rule to the conversations the user shared
with AI:

* The account's conversation list is filtered by the policy first; only allowed conversations that
  could wait have their newest 10 messages read (mentions and reactions are not in the list), at most
  20; the activity feed's mentions of the user cover a channel reply. Each one is checked again right
  before it goes into the answer, which ends with the standard footer and says nothing about blocked
  conversations.
* It uses the Outlook working hours only when the user allowed AI the calendar (they are an input,
  never shown); else the fallback above. Quiet hours and the time zone come from Settings
  (`general.json`).
* It does **not** see Done marks or the reads the app keeps back while away: the app and the server
  are separate processes, and the description says the lists can differ.

## Where the code lives

| Part | Where |
| --- | --- |
| The rule and the working-hours clock (pure, shared) | `crates/waiting` (`rule.rs`, `clock.rs`) |
| App: last messages from each sync, cache facts, Done, the clock, the tick | `crates/ironteams/src/backend/waiting_on_me.rs` (hooks in `sync.rs`, `render.rs`, `activity.rs`, `cal/actions/dispatch.rs`) |
| App: the store global and the list | `crates/ironteams/ui/stores/waiting_store.slint`, `ui/organisms/waiting.slint`, the chip row in `ui/organisms/sidebar.slint`, `src/ui/waiting_on_me.rs` |
| MCP tool | `crates/mcp/src/server/waiting.rs`, `Gateway::waiting_clock`, `TOOL_GATES` row |
| Tests | `crates/waiting` (unit), `backend/waiting_on_me.rs` (unit), `ui_tests/waiting_on_me.rs`, `mcp/src/server/tests/waiting.rs` |

Saved state: the store's key/value table, key `waiting:<own MRI>` (last messages for 7 days, Done
marks, the Outlook hours). Nothing is written to Teams.

## Not in this version

* Learning how fast the user answers each person; a picker for the 2 hours.
* "Remind me later" on a row (Reminders and Snooze already exist on messages and chats).
* Dismissals shared with the MCP tool.
* Group-chat questions without a mention; team, channel and @everyone mentions.
* Lists across all signed-in accounts (the chip is the open account's).
