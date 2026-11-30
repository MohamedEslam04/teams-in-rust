# MCP voicemail transcripts: alternatives

> **BLUF:** Gate voicemails with their own off-by-default "AI may read voicemails" switch per
> account (Option C). It is the only option that covers callers with no Teams chat (phone
> numbers, external people) and does not quietly widen an existing switch. The cost is a state
> file format bump to 3 and one new toggle in the AI access dialog.

Context: [mcp-attachments-and-transcripts.md](../designs/mcp-attachments-and-transcripts.md)
slice A5 planned "voicemail transcript tool path". Voicemails are Exchange mails read through
Graph ([voicemail.rs](../../crates/calling/src/voicemail.rs)), not Teams conversations, so none
of the existing per-conversation keys in [policy.rs](../../crates/mcp/src/policy.rs) names them.

## Alternatives Considered

### A. Reuse the `calendar_people` switch

A `Resource::Voicemail` that hangs off the existing "Calendar and people" switch, like
`Calendar`, `Directory` and `SelfStatus`.

- Pros: no new state field, no `format_version` bump, no new UI. Smallest diff.
- Cons: it silently widens a switch the user already turned on. "Calendar and people" reads as
  meetings and presence; a voicemail transcript is words other people spoke, which is more
  sensitive than either. A user who allowed the calendar would share every voicemail without
  being asked. That breaks the design's rule that more sensitive content gets its own consent
  (the same reason attachments got their own switch).

### B. Per caller: the caller's 1:1 chat decides

A voicemail is readable only when the caller's 1:1 chat has a level **and** its attachments
switch is on, because a transcript is spoken content, like a voice message.

- Pros: keeps the per-conversation model. No new state field, no bump, no new UI.
- Cons:
  - Mapping the caller to a chat is unverified. Graph `from` gives an email or `+number@…`, not a
    directory id. It needs a people lookup or the call log's caller MRI
    (`CallRecord::voicemail_message_id`). Both are extra fetches done before deciding, and both
    can fail.
  - Phone-number and external callers have no 1:1 chat, so their voicemails can never be shared.
    These are often the voicemails that matter.
  - A list tool has to hide blocked callers and count them in a footer. Without care, that count
    leaks who called.

### C. A new per-account switch, "AI may read voicemails" (recommended)

`Scope` gains `voicemail: bool`, off by default, with absence meaning off. It gets its own row in
the AI access dialog, and `Resource::Voicemail` decides on it alone. The pauses and an unreadable
file still come first.

- Pros: explicit consent and a simple, testable decision. It covers every caller and needs no
  mapping fetch.
- Cons:
  - `format_version` goes to 3. A stale MCP process (an older binary) reads the new file as
    "written by a newer IronTeams" and blocks everything until it restarts. This fails closed by
    design, and it is what happened on 2026-11-29 with version 2.
  - It touches the desktop UI: the Slint toggle, `backend/mcp_access.rs` and the diagnostics
    `mcp.txt`.
  - It is all or nothing per account: no per-caller choice.
