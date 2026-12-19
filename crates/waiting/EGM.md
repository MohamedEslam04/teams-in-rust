# waiting

## Overview
"Waiting on me": which conversations wait for the user's reply. A conversation waits when its last message is from another person, is in a 1:1 chat or @mentions the user by name, was read and has no answer (no later message of the user's, no reaction of the user's, not marked Done), and has waited two working hours. Pure: no I/O, no `store`, no UI. The desktop app (`ironteams/src/backend/waiting.rs`, the chip next to Catch up) and the MCP server (`mcp/src/server/waiting.rs`, the `waiting_on_me` tool) each build the candidates from their own data and call the same rule. Design: `docs/designs/waiting-on-me.md`.

Files:
- `lib.rs`: re-exports only.
- `clock.rs`: `Clock` (working time between two instants), `Quiet`, `Source`, `default_hours`, `local_zone`.
- `rule.rs`: `Candidate`, `Kind`, `Why`, `Item`, `check`, `waiting`, `may_wait`, `mentions_me`, `is_person`, `WAIT_MS`, `LOOKBACK_MS`.

Dependencies: `calendar` (`WorkingHours`, `work_intervals`, `iana_name`), `teams-proto` (`Conversation`, `Message`, `MentionKind`), `iana-time-zone`.

## Interface
- `Clock::new(outlook: Option<WorkingHours>, quiet: Option<Quiet>, zone) -> Clock` [clock.rs:Clock::new]: the Outlook working hours when they have a day and a length, else `default_hours(zone)`; `quiet` (Settings' quiet hours when on, Monday-first days, minutes after local midnight) is read in `zone`. `source()` says `Outlook` or `Default`. `counted_ms(from_ms, to_ms)`: the working time between them, quiet hours taken out [clock.rs:Clock::counted_ms].
- `default_hours(zone)`: 09:00 to 17:00 in `zone`, Sunday to Thursday where the weekend is Friday and Saturday (Egypt, the Gulf, Jordan, Iraq, Algeria, Sudan, Libya, Syria, Yemen, Israel and Palestine, Bangladesh), else Monday to Friday [clock.rs:default_hours]. `local_zone(chosen)`: the zone chosen in Settings, else the system's (`iana-time-zone`), else `UTC`.
- `Candidate` [rule.rs:Candidate]: conversation id, `Kind {OneOnOne, Group, Meeting, Channel}`, the last message's id, sender, time, `content`, `deleted`, `mentions_me`, `i_reacted`, `read`, `answered`. `Candidate::from_conversation(&Conversation, me)` (None for notes and other kinds, or no last message; read = horizon at or after the message and no unread bookmark) and `learn(&Message, me)` (mentions, reactions and deletion of the full message with the same id).
- `check(candidate, me, now_ms, clock, done) -> Option<Item>` [rule.rs:check]; `waiting(candidates, me, now_ms, clock, done_fn) -> Vec<Item>` (longest waiting first, then the oldest, then by id) [rule.rs:waiting]; `may_wait(candidate, me, now_ms, clock)`: `check` as if it mentioned me, to choose which full messages to fetch [rule.rs:may_wait].
- `Item { candidate, why: Why {OneOnOne, Mention}, waited_ms }`.

## Invariants
- Only a person counts as a sender (`8:` ids); apps and bots (`28:`), system ids (`48:`) and the user never wait [rule.rs:is_person].
- Only a mention of the user by name counts (`MentionKind::Person` with the user's id); @everyone, team, channel and tag mentions do not [rule.rs:mentions_me]. A 1:1 chat needs no mention and is listed as `Why::OneOnOne`.
- An unread message is never listed: unread belongs to Catch up, so the two lists never hold the same message.
- `WAIT_MS` is two hours of working time; `LOOKBACK_MS` is seven days of wall-clock time, checked first [rule.rs:check].
- Over-midnight windows (working hours and quiet hours) belong to the day they start on; days and hours are placed on each local date, so daylight saving moves them [clock.rs].
- Nothing is stored: the list is worked out again from `now`.

## Side Effects
- None. `local_zone(None)` reads the system time zone.

## Logging
- None.

## Verification
- CI only: `cargo test -p waiting` (the clock across nights, weekends, zones, daylight saving and quiet hours; the default work week by zone; read but unanswered; 1:1 against mention; mention kinds; leaving on a reply, a reaction or Done; apps, system events, deleted and old messages; the order of the list; candidates from the conversation list and the full message).

Parent crate contract: [crates](../EGM.md)
