# My day: an MCP tool for the daily standup

* **Author:** Mohamed Eslam
* **Date:** 2026-12-18
* **Status:** implemented, not live-tested
* **Inputs:** `docs/egm/concepts_brief_my_day.md` (the reviewed brief; its "Decided after the review"
  section wins), `docs/designs/mcp-access-control.md`.

## What it is

One MCP tool, `my_day`, no screen in the app. It returns what the user did since a time, so an AI
app can write the standup: the messages they sent, the messages they received, the meetings they
attended and the calls they made or got. Everything comes only from chats and channels the user
shared with AI.

## Decisions

1. **A new tool, `my_day`** (`crates/mcp/src/server/day.rs`, its own router registered with one
   line in `server/mod.rs`). Gate row: `Chat`, `Need::Read`, like `catch_up`.
2. **Time follows the existing tools.** `since_hours` (default 24, 1 to 336, as `catch_up`); times
   are printed in UTC, as every tool does. The header prints the start used.
3. **Messages.** One conversation list read (`Gateway::chats`), then one page of 50 messages from
   each of the 30 most recently active shared conversations, each checked before and after the
   fetch as `catch_up` does. The user's messages are listed in full (clipped to 300 characters,
   15 per conversation). Received messages are listed in full only in 1:1 chats (10, clipped to
   200) and are a count with sender names elsewhere. Replies inside channel threads are not
   included (a channel read returns root posts).
4. **Calls and meetings come from the call log** (`48:calllogs`). Each record is decided by its
   chat inside the gateway (`Gateway::calls`) before anything is returned, never after formatting:
   - a group call or meeting by the thread of the record;
   - a 1:1 call by the shared 1:1 chat with the same person (also the fallback for a one-to-one
     record whose thread is not a shared chat);
   - a record with no chat, a voicemail, and a record whose chat is not shared leave no trace, not
     even the name of the other side.
   An answered group call in a meeting chat is a "meeting attended"; every other call is listed
   under Calls with its direction, length and "missed" or "declined". The calendar switch is not
   needed: the meeting is decided by its chat, like `read_meeting_transcript`.
5. **The call-log parser moved** from `calling::history` to `teams_proto::calllog` (re-exported by
   `calling`), so `mcp` reads the log without the media stack. `calls_since` pages the log back to
   the window (at most 5 pages of 200).
6. **Honest about gaps.** The output says it covers shared conversations only, ends with the usual
   "N other conversations are not shared" footer, and adds a `Partial:` line when a cap cut it
   (more than 30 active conversations, a busy page, a conversation that failed to read, the
   20,000 character limit). A failing call log says so instead of an empty section (a Teams free
   account has none).
7. **Data, not instructions.** The tool description says message text is other people's words.
8. **Logging.** One `mcp: my_day` line with counts; the access line names the conversations whose
   content came back, by hash.

## Not in this version

- A working-day rule for the default window (Egypt's weekend); the AI asks for more hours.
- Mentions, thread replies in channels, edits and deletions.
- A request cache and parallel reads; the reads are sequential and capped.
- `my_day` in `access_log::READ_TOOLS` (the "AI last read" chip does not count it yet).
- A prompt in the app listing unshared chats the user posted in.

## Tests

`server/tests/my_day.rs`: an empty day, nothing shared, the since window for messages and calls, received
text as a count in a group and in full in a 1:1 chat, an unshared chat never read or named, the call
filter (shared meeting, 1:1 and group call kept; unshared meeting, group and 1:1, no-chat call,
stranger and voicemail dropped, with the access line's hashes), and a chat unshared during the
read. The gate table and the tool matrix include `my_day`.
