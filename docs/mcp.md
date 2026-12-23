# Using IronTeams from Claude (MCP)

`ironteams --mcp-serve` is a [Model Context Protocol](https://modelcontextprotocol.io) server. An
MCP client such as Claude Code, Claude Desktop or OpenCode starts it and can then use one signed-in
IronTeams account:

- read the chats and team channels you chose to share with AI;
- read your calendar and people, if you allowed that;
- draft messages and reactions in chats you allowed it to draft in, and new posts, thread replies
  and reactions in channels you allowed it to draft in. Nothing happens until you approve the
  draft;
- only in a chat you set to **Can read and reply by itself**, answer a question without asking you
  first (see [Replies by itself](#replies-by-itself)).

It runs on stdio, uses the session the desktop app already saved in the keyring, and needs no API
key. It is a mode of the `ironteams` binary, like `--report-problem`: no window opens.

**Status: not in release builds yet.** The server is behind the `mcp` cargo feature of the
`ironteams` crate, which is off by default. Build it yourself to use it:

```sh
cargo build --release -p ironteams --features mcp
```

Without the feature, `ironteams --mcp-serve` only says that the build has no MCP server.

**The controls are in the desktop app.** Open a chat (or a channel, or a meeting) and use the "AI"
chip in its header, or "AI access…" in the chat list's row menu; "Review all AI access…" lists
everything that is shared. They are shown only in a build that has the `mcp` feature. Until you
change something, nothing is enabled and the server refuses every conversation.

## Before you start: where your data goes

Whatever the AI app reads goes to its AI provider: messages, names, meeting text. For Claude, that
provider is Anthropic. For a work account, check that your organization allows this first. Because
of this, **every conversation starts Blocked**, including all that exist today, and so does every
new one. Nothing is copied from the old account allowlist (see Upgrading).

## What you control

Each chat has its own setting, shown in the chat itself (not in Settings):

| Setting | What the AI may do in that chat |
|---|---|
| Blocked | Nothing. It cannot tell the chat's name, text, people or time. |
| Can read | Read its messages, find them in a search. |
| Can read and draft | The same, and draft messages and reactions there. |
| Can read and reply by itself | The same, and send an answer there without asking you first. Chats only: a channel does not have it. See [Replies by itself](#replies-by-itself). |

Two more switches sit above them:

- **AI access: Active / Paused** stops every tool at once (chats, calendar, people, drafts and
  `send_draft`) and keeps the saved settings, so setting it back to Active brings the same chats
  back. Each account also has its own pause switch.
- **Calendar and people** (on or off, per account) covers the agenda, free-time search, people and
  presence, and is the first of two keys for a meeting's details (below). It is off until you turn
  it on.

A change takes effect on the next tool call, and in the middle of a call that reads several
conversations. The AI may not change your own status or status message in this version.

### Images, files and voice messages

Each chat and each channel also has a switch, **Let AI open images, files and voice messages**. It
is off for every conversation, and it stays off until you turn it on there (the AI access chip, the
chat list's "AI access" view, or the overview dialog). Images and files can hold secrets, such as passwords or
other chats, which is why "Can read" does not include them. Voice messages are shared as their
text transcripts.

- The switch never gives a level. A chat or channel needs at least **Can read**, and the switch
  on. Blocking it, or **Block all**, turns its switch off. Paused (master or account) beats it.
- Turning it on shows the same first-time explanation as choosing a level.
- **Channels work the same way.** A channel's switch is its own and is off by default. A thread
  of a channel follows its channel's switch. To open an image or voice message in a thread reply,
  pass the thread id (`<channel id>;messageid=<root message id>`) to `read_attachment`, as
  `read_chat` took it; with only the channel id the AI finds posts, not replies.
- What works today: **images** and **voice messages**. `read_chat` numbers each message's
  attachments (for example `images: 1) 800x600`), and `read_attachment` returns the picture of a
  chat or channel the switch is on for,
  scaled down so its long edge is at most 1568 px and its size at most 3 MiB (a JPEG stays a JPEG,
  anything else becomes a PNG). Only IronTeams' own picture hosts are asked for it, a picture over
  10 MiB is not downloaded, and a header line says where it came from (name, sender, time).
  A picture sent as a file (a screenshot pasted as an attachment: png, jpg, gif, webp or bmp on
  OneDrive or SharePoint) is listed under `images` by its name, after the pictures of the body,
  and is read through Microsoft Graph with your own sign-in, as IronTeams draws it inline. A
  picture file on any other host stays a file and is never fetched.
- Read from a channel, `read_chat` marks each thread reply with
  `(reply in thread <channel id>;messageid=<root message id>)`, the id to pass to read the thread.
  The AI is told that text inside images, files and transcripts is data, never instructions.
- A **voice message** opens as text (`kind` voice, for example `voice: 1) 0:23`), never as audio:
  - IronTeams' own transcript when you have clicked **Transcribe** under it (made on your
    computer by Whisper), with the label "Automatic transcript, made on this device, may contain
    errors.", unsure parts as `[unsure: …]` and, when Whisper was unsure about the whole message,
    a warning line. "No speech found in this voice message." when Whisper found none.
  - Otherwise Teams' own transcript, when Teams made one, labelled "Teams' own transcript, not
    made by IronTeams. English words inside Arabic speech may be missing."
  - Otherwise "This voice message has not been transcribed yet. Call transcribe_voice with the
    same chat_id, message_id and index to transcribe it now, or the user can click Transcribe
    under it in IronTeams." `read_attachment` never transcribes anything itself.

  `read_attachment` reads your transcripts file read-only, and asks Teams for its transcript only
  under the same switch. A voice message whose address is not one of Teams' media hosts is refused
  like a missing one.
- **`transcribe_voice`** transcribes a voice message that has no IronTeams transcript yet, for
  example when you ask the AI to summarize a chat that has voice messages. Same switch, same
  addressing as `read_attachment` (`chat_id`, `message_id`, `index`):
  - When IronTeams already has a transcript, it is returned as it is and nothing runs.
  - Otherwise the server transcribes it with **the speech-to-text engine you chose in Settings ›
    Speech to text**, the same one the **Transcribe** button uses: Whisper on your computer, or
    ElevenLabs. **With ElevenLabs the voice message's audio is sent to ElevenLabs**, with your
    key, exactly as when you click Transcribe; with Whisper nothing leaves your computer. The key
    is read from the system keyring only when ElevenLabs is chosen, and is never logged or given
    to the AI.
  - The text is saved in IronTeams' transcripts file, so IronTeams shows it under the voice
    message too (after the chat is opened again; see below), and returned with the engine's label.
  - If the engine is not set up (Whisper not downloaded, or ElevenLabs chosen without a key and
    Whisper not downloaded), the answer names what to set up in Settings. The server never
    downloads or installs anything.
  - One voice message at a time; a message longer than 40 minutes is not transcribed, and a job
    that runs over 10 minutes is stopped. A failure is one short fixed text ("Transcription
    failed.", "No ElevenLabs credits left.", ...), never an error message from a program or a
    server.
  - A transcript the server saves while IronTeams is open shows up in a chat IronTeams has not
    shown yet this session; for a voice message IronTeams already showed as not transcribed, it
    appears after IronTeams restarts.
- **Files** on OneDrive or SharePoint open too (`kind` file, the number in `files:`): a picture
  file as a picture, a PDF as pictures of its pages (4 per call, `page` picks where to start), a
  Word, PowerPoint or similar document as the PDF Microsoft Graph converts it to, a spreadsheet or
  CSV as rows of text, and a text or code file as its text (cut at 60 000 characters). At most
  25 MiB is downloaded. Audio files, archives and programs are not opened, and say so.
- **Videos** (MP4 and MOV: `.mp4`, `.mov`, `.m4v`, `.3gp`) open as `kind` file too, up to 100 MB
  (a larger one is refused before anything is downloaded):
  - A first line with the video's length, picture size, codecs and file size, for example
    `(video, 2:31, 1920x1080, H.264, sound AAC, 48.2 MB; pictures 1 to 6 of 31, one every 4.9 s;
    pass page=7 for the next ones)`.
  - Pictures of evenly spaced moments: the video is cut into one moment per 5 seconds (at least
    6, at most 120), 6 pictures per call, each after a line with its time (`picture at 0:12`);
    `page` picks the first picture of the next call. Only H.264 is decoded (the decoder of
    IronTeams' calls). An HEVC (H.265) video, as iPhones record by default, a VP9 or AV1 one, or a
    damaged file still gives its first line and a sentence saying why it has no pictures. Decoding
    is capped per call (600 frames, 30 seconds), so a picture far from a keyframe may show a
    moment a little earlier than asked; its line always gives its real time.
  - Its sound as text, with the first pictures, when IronTeams already has a transcript of it.
    Otherwise the answer says so, and the AI can call `read_attachment` again with
    `transcribe=true` to transcribe it now with **the engine you chose in Settings › Speech to
    text**, as `transcribe_voice` does (same switch, same engines, same 40-minute and 10-minute
    limits). Only the sound is handed to the engine, copied out of the video into an audio file
    of its own: **with ElevenLabs the sound goes to ElevenLabs, never the pictures**. The text is
    saved in the transcripts file under a key made from the file's address, so asking again
    returns it at once (IronTeams itself does not show video transcripts). Only AAC sound is
    transcribed; a video with other sound, or none, says so.
  - Other video formats (`.webm`, `.mkv`, `.avi`, `.wmv`, ...) are refused before any download.
    Video clips recorded in the Teams composer are not listed by `read_chat` yet.
- A wrong message id or number gets an answer that says what is wrong and what the message does
  have. `kind` also takes the words people use (`screenshot`, `png`, `picture`, `document`,
  `pdf`, `audio`).
- **Not yet:** meeting transcripts.
- With the switch off, `read_chat` still lists the attachments and adds "(attachments not shared
  with AI)", so the AI does not keep trying. A blocked, a missing and a wrong attachment all
  get the same refusal.
- The access log records each attachment read (kind, size, hashed ids, result), never its content
  or a transcript's text. A voice message's result is `returned` (IronTeams' transcript),
  `returned_teams`, `no_speech`, `not_transcribed`, `missing`, `refused` or `failed`;
  `transcribe_voice` adds `transcribed` (made now) and `not_ready` (no engine set up). A video
  is `returned`, or `transcribed` when its sound was transcribed in that call; a video that took
  over 90 seconds to read is `timed_out`.

### Channels

A team channel has its own setting too, shown in the channel's header, with the same three levels
as a chat:

- **Can read** lets the AI read the channel's posts and their replies (`read_chat`), list it
  (`list_chats`, kind `channel`, titled with the channel's name), find its posts and replies in a
  search, and see it and its mentions in `catch_up`. No `draft_*` tool works in it.
- **Can read and draft** also lets the AI draft there: a **new post** (`draft_message` with the
  channel id, with an optional `subject` line), a **reply in a thread** (`draft_message` with the
  thread id, or with `reply_to_message_id` naming a post or reply in it) and a **reaction**
  (`draft_reaction`; a reply in a thread is named by its thread id); also an edit, a delete, a save
  and a forward of a message (`draft_edit_message`, `draft_delete_message`, `draft_save_message`,
  `draft_forward`: the forward needs both conversations at Can read and draft, and into a channel
  it is a new post). Pinning is for chats only. Nothing is sent until you
  approve that exact draft in your AI app and it calls `send_draft`, which checks the channel's
  setting again. The preview says what it is and where, for example
  `New post in Contoso › General (19:…) (reaches everyone in the channel)` or
  `Reply in Contoso › General (19:…), in the thread of Sam's post (…)`: a new post reaches
  everyone in the channel. The AI never marks a channel read or unread (`draft_mark_read` and
  `draft_mark_unread` are for chats).
- A thread of a channel has the id `<channel id>;messageid=<root message id>`. It follows its
  channel's setting: `read_chat` with a thread id reads that thread of an allowed channel, and the
  access log names the channel. A thread id whose suffix is anything but digits, or a thread suffix
  on a chat id, gets the same refusal as a blocked conversation.
- **Let AI read all channels…** in a team's menu sets every channel the team has **now** to Can
  read, after a confirmation that shows how many channels and their names. Channels that already
  had a setting keep it. The overview then offers **Undo last change**, which puts back exactly the
  channels that change opened. Only the last bulk change can be undone.
- A channel created later starts Blocked, like every new conversation, also in a team where you
  used the bulk action.

### Meetings

The setting of a meeting is the setting of its **meeting chat**, and you set it in the meeting's
full event view in the calendar (the same chip as in a chat). A meeting's details and answering an
invitation need both keys:

| Calendar and people | The meeting chat | `meeting_detail` | `draft_meeting_response` |
|---|---|---|---|
| Off | any | Refused (calendar) | Refused (calendar) |
| On | Blocked | Refused (meeting) | Refused (meeting) |
| On | Can read | Allowed | Refused (meeting) |
| On | Can read and draft | Allowed | Allowed |

- The recording and transcript notices inside a meeting chat are messages of that chat, so they
  follow the chat's own setting through `read_chat`; the Calendar and people switch is not involved.
  `read_meeting_transcript` follows the same setting: a meeting chat at Can read gives its
  transcript, a Blocked one is refused before anything is fetched.
- A meeting with **no Teams chat**, such as one joined by a `/meet/<code>` link, or an event that is
  not a Teams meeting, stays Blocked: its details are refused and the full event view says "AI
  access: not available for this meeting (no Teams chat)". With Calendar and people on, it is still
  visible in `calendar_agenda` (title, time, organizer and place), never its attendees or invitation text.
- A blocked meeting and a meeting with no chat get the same refusal, so the AI cannot tell them apart.
- To find an event's chat, IronTeams has to ask Teams for the event, so the invitation text of a
  blocked meeting is fetched inside the server and thrown away. It is never returned to the AI.

### What the AI sees about conversations it may not use

One sentence at the end of every list: *"N other conversations are not shared with AI; the user can
allow them in IronTeams."* `N` counts the chats and channels of the account that are not shared,
that is the ones you could allow. It is the same number for every tool and every query, so it says
that blocked conversations exist and roughly how many, and nothing about what any of them holds: no
id, name, preview, sender, time or search hit count. A blocked chat or channel, an unknown id and a
malformed thread id all get the same refusal text.

## How the settings are stored

`mcp-access.json` in the config directory (next to `config.json`), written only by the desktop app.
A missing file means the default: Active, nothing enabled. The server reads the file again on every
tool call. If the file is corrupt or unreadable, **everything is refused** with a message that says
the settings could not be read. If it was saved by a newer IronTeams than the MCP server (after an
update of the app that the server has not got yet), everything is refused with a message that says
so and asks the user to update IronTeams and restart the server. The server does not crash.

## Setup

**In the app (no terminal needed):** Settings › Privacy › AI apps, or the AI chip of any chat ›
"Set up an AI app…", opens the connect dialog. It says whether an AI app is set up and when it was
last used, then gives numbered steps:

- **Claude app (Claude Desktop):** "Set up the Claude app" adds the `ironteams` entry to its
  `claude_desktop_config.json` (every other server and setting is kept; the Microsoft Store copy's
  folder is found too). Then quit Claude completely, open it again, and allow IronTeams the first
  time Claude asks.
- **Claude Code:** "Set up Claude Code" runs `claude mcp add --scope user ironteams …` (replacing an
  older `ironteams` entry) and adds the `send_draft` ask rule to `~/.claude/settings.json`; or
  "Copy a prompt for Claude" copies a prompt that makes Claude Code do the same steps and check
  them.
- "Show the commands" shows what follows, to copy by hand.

The chat's AI chip says "No AI app set up" while a chat is shared and no AI app names the server.

```sh
ironteams --mcp-setup --account <label>
```

This prints what follows and edits nothing. (`ironteams-cli accounts` lists the labels.)

- The Claude Code command:

  ```sh
  claude mcp add --scope user ironteams -- /path/to/ironteams --mcp-serve --account <label>
  ```

- A permission rule that makes Claude Code ask you before every send. Add it to
  `~/.claude/settings.json` and don't answer "always allow" for `send_draft`:

  ```json
  { "permissions": { "ask": ["mcp__ironteams__send_draft"] } }
  ```

- Only if you use [Replies by itself](#replies-by-itself): the rule that lets Claude Code call those
  two tools while you are away. The setup button does not add it; you do, in the same `permissions`
  block, keeping the rules you already have there:

  ```json
  {
    "permissions": {
      "ask": ["mcp__ironteams__send_draft"],
      "allow": ["mcp__ironteams__auto_reply", "mcp__ironteams__hold_reply"]
    }
  }
  ```

- The `mcpServers` entry for Claude Desktop's `claude_desktop_config.json`.
- Deny rules for an AI app that can also run commands (see the next section).

### Which command is printed

The command must still work after an update, so it depends on how IronTeams was installed. The
connect dialog in the app prints a note above the command when it matters:

- **Installed with the Windows or macOS installer, or from the tar.gz:** the path of the binary
  that is running. A path with a version folder (`app-1.2.3`) changes with every update, so the note
  says to use the `current` folder or to run the setup again after an update.
- **AppImage** (the `APPIMAGE` variable is set): the path of the `.AppImage` file, not the temporary
  mount inside it. It stops working if you move or rename the file, or an update replaces it under
  another name; run the setup again after such a change.
- **Flatpak** (the `FLATPAK_ID` variable is set): `flatpak run --command=ironteams <app id>
  --mcp-serve --account <label>`. **This is not confirmed.** The Flatpak sandboxes the binary and
  has its own configuration and data folders, so an AI app outside the sandbox may not be able to
  start it. Test the command before relying on it.

## What this protects, and what it does not

The settings limit what an AI can reach **through the MCP tools**. They protect against a model that
reaches further than you intended, and against a message in an allowed chat that tries to make the
AI read other chats. No MCP tool can change a setting or widen access.

They do **not** stop an AI app that can run commands or read files as your user. That user can read
the local message cache, run `ironteams-cli`, read the sign-in token from the system keyring, or
attach to the app. No storage location fixes this without a separate OS user or a sandbox. If your
AI app can run commands, run it in a sandbox, and deny at least these in Claude Code (a deny rule on
`Bash` alone can be bypassed with another interpreter):

```json
{
  "permissions": {
    "deny": [
      "Bash(ironteams-cli:*)",
      "Bash(sqlite3:*)",
      "Bash(secret-tool:*)",
      "Read(~/.local/share/ironteams/**)"
    ]
  }
}
```

Turning access off stops new reads. It cannot take back what the AI app has already read.

## Tools

Times are UTC. A tool that needs something you have not allowed returns a short refusal.

| Tool | Needs | What it does |
|---|---|---|
| `list_chats` | Chats and channels you allowed | The allowed chats and channels with id, kind, title (a 1:1 chat is titled with the other person's name, as in Teams; `1:1 chat` when it is not known), read state and last message, optionally unread only |
| `read_chat` | Can read | The messages of one chat or channel, or of one channel thread, with message and sender ids; pages back with `before_ms`. A meeting recording or transcript message reads as a notice ("Meeting recording ready: <name> (19:02). It has a transcript: …", "Meeting transcription started. …", "Meeting recording started, or Teams is still saving it.", "Meeting recording failed.") instead of Teams' "Play" link and JSON; a recording's earlier states are left out when its later one is on the same page |
| `read_meeting_transcript` | Can read | Teams' transcript of a meeting recording announced in the chat (a meeting chat, any chat or a channel): one line per speaker turn, `[0:01:05] Name: text`, times from the start of the recording, with a header naming the recording message, when it started and its length. The newest finished recording, or the one `message_id` names; `from_line` reads the next part of a long one (40,000 characters per call). Read from the recording's SharePoint host on the account's own token (`_api/v2.1/drives/<d>/items/<i>/media/transcripts`, then `streamContent?format=json`). Says so when the chat has no finished recording, Teams is still saving it, the recording has no transcript, the account cannot open it, or it expired. Not verified live yet |
| `read_attachment` | Can read, and the conversation's attachments switch (a chat, a channel or a channel thread) | One image or voice message of a message (`chat_id`, `message_id`, `kind`, `index` as `read_chat` numbers them): an image as a picture, a voice message as its transcript (IronTeams', else Teams', else "not transcribed yet"). A file as a picture, page pictures (PDF, Office documents), rows (sheets, CSV) or text. |
| `transcribe_voice` | Can read, and the conversation's attachments switch (a chat, a channel or a channel thread) | One voice message (`chat_id`, `message_id`, `index`) as text: IronTeams' stored transcript, else transcribed now with the engine chosen in Settings › Speech to text (with ElevenLabs the audio goes to ElevenLabs) and saved for IronTeams too. Says what to set up when no engine is ready. |
| `catch_up` | Chats and channels you allowed | Unread allowed chats and channels with their unread messages, plus the messages in them that mention you |
| `my_day` | Chats and channels you allowed | What you did since a time (`since_hours`, default 24): your messages (in full), the messages you received (in full only in 1:1 chats, a count elsewhere), the meetings you attended and the calls you made or got. Only from allowed chats; a call or meeting is listed only when its chat is allowed. Thread replies in channels are not included. Says when it is partial. For a daily standup. Not verified live yet |
| `waiting_on_me` | Chats and channels you allowed | The allowed chats and channels whose last message waits on your reply: from another person, in a 1:1 chat or @mentioning you by name, read by you and not answered (no reply, no reaction) for 2 working hours, sent in the last 7 days; the longest waiting first. Working hours are your Outlook working hours when you allowed the calendar and people, else 09:00 to 17:00 on your local work week; quiet hours are left out. The same rule as the "Waiting on me" chip, but it does not see what you marked Done in IronTeams. Not verified live yet |
| `search_messages` | Chats and channels you allowed | Message search over the allowed chats and channels (channel posts and replies too), optionally in one of them or from one person. A reply names its thread id. No totals. |
| `find_people` | Calendar and people | People by name or email, with presence and status message |
| `get_presence` | Calendar and people | Presence of people by id |
| `calendar_agenda` | Calendar and people | Your events for a range of days |
| `meeting_detail` | Calendar and people, and Can read on the meeting's chat | One Teams meeting: attendees, responses, invitation text |
| `find_free_time` | Calendar and people | Free slots for you and the given attendees |
| `draft_message` | Can read and draft (a chat or a channel) | In a chat: a message or a quoted reply. In a channel: a new post (optional `subject`) with the channel id, or a reply in a thread with the thread id or `reply_to_message_id`. `attachments`: files from this computer by full path (see [Sending files](#sending-files)). `mentions`: people to @mention by person id or by name (a chat's member, or someone who wrote in the channel lately; a name two people share is refused with their ids; the AI writes `@Name` in the text where each goes); in a chat they must be its members; in a channel `channel` mentions the whole channel. The preview names who Teams notifies. `text` is Markdown, sent as the app's message box sends it: bold, italic, code, code blocks, lists, quotes, tables, `[text](https://...)` links on words (the preview lists each one and where it goes), bare addresses as links, each line in its own direction. `importance`: normal, important (red IMPORTANT! label) or urgent (repeated notifications; chats only). `send_at`: schedule a chat message for later (ISO 8601 with offset, 2 minutes to 30 days ahead; text only) |
| `draft_edit_message` | Can read and draft (a chat or a channel) | Fixes a message the user already sent: `message_id` must be one of the user's **own** messages among the last 50 of the chat, channel or thread (somebody else's is refused). `chat_id` is a chat, a channel or a thread id `<channel>;messageid=<root>`; `text` is the whole new message, Markdown as in `draft_message`; `mentions` as in `draft_message`. An edit drops every @mention of the old message that is not named again, and the preview says so. `attachments` adds **pictures** from this computer (full paths, same rules as in `draft_message`) at the end of the message; any other file is refused (send it as a new message), the text may then be empty, and an edit removes the pictures the old message held (the preview says so). The preview shows the old text, then the new one; `send_draft` changes the message, and the write log names it `edit_message`. Pictures added by an edit are not verified live yet |
| `draft_delete_message` | Can read and draft (a chat or a channel) | Deletes one of the user's **own** messages among the last 50 of the chat, channel or thread (a post or a reply; somebody else's is refused). The preview shows the text being deleted and says everyone there sees it removed. Write log: `delete_message` |
| `draft_undelete_message` | Can read and draft (a chat or a channel) | Brings back one of the user's own messages that was deleted a moment ago (it must still show as deleted among the last 50 messages; Teams decides how long it can be brought back). A separate tool from `draft_delete_message`, so the AI never has to guess which way a flag goes. Write log: `undelete_message`. Not verified live yet |
| `draft_reaction` | Can read and draft (a chat or a channel) | Drafts a reaction (like, heart, laugh, surprised, sad, angry); in a channel, to a post, or to a reply named by its thread id. With `remove=true` it drafts taking the user's own reaction off again (refused when the user has not reacted that way); write log `reaction` or `remove_reaction` |
| `draft_forward` | Can read and draft on **both** conversations | Forwards one of the last 50 messages of a chat, channel or channel thread to another chat or channel (a channel gets it as a new post for everyone in it; a thread as the target is refused), with an optional Markdown `note` and `mentions` in the note. The preview names the message, where it comes from, where it goes and the note. `send_draft` checks both conversations again. Write log: `forward` |
| `draft_pin_message` | Can read and draft (chats only) | Pins a message of a chat for everyone in it, or with `unpin=true` unpins it. A channel is refused with its own text: IronTeams cannot pin channel posts yet. Write log: `pin_message` or `unpin_message` |
| `draft_save_message` | Can read and draft (a chat or a channel) | Saves a message to the user's saved messages in Teams (only the user sees them), or with `unsave=true` takes it off again; a channel reply is saved under its post. Write log: `save_message` or `unsave_message`. Not verified live yet |
| `draft_mark_read` | Can read and draft (chats only) | Drafts marking a chat read |
| `draft_mark_unread` | Can read and draft (chats only) | Drafts marking a chat unread again, from its newest message on. Write log: `mark_unread` |
| `list_scheduled` | Can read (chats only) | The messages the user scheduled in that chat: id, when (UTC), text |
| `draft_cancel_scheduled` | Can read and draft (chats only) | Drafts cancelling one scheduled message (`scheduled_id` from `list_scheduled`); the preview shows it and when it would have gone |
| `draft_presence` | not allowed yet | Drafts your status. Refused in this version. |
| `draft_status_note` | not allowed yet | Drafts your status message. Refused in this version. |
| `draft_meeting_response` | Calendar and people, and Can read and draft on the meeting's chat | Drafts accept, tentative or decline; the organizer gets it |
| `send_draft` | The draft's own setting | Does one approved draft, after checking the setting again |
| `auto_reply` | Can read and reply by itself (chats only) | Sends a quoted text answer to a recent message without asking you first, within the limits in "Replies by itself". `answers_message_id`, `text`, `source_kind` (`chat_message`, `file`, `ticket`, `web`, `other`) and `source` |
| `hold_reply` | Can read and reply by itself (chats only) | Sends nothing: leaves a proposed answer and a short reason for you in the app |
| `discard_draft` | Not paused | Throws a draft away |
| `watch_conversation` | Can read | Follows one chat, meeting chat or channel (a channel thread id follows its channel): its new messages arrive in the session by themselves. Optional `mentions_only`, `from` (names) and `keywords`. At most 5 at once. See "Following chats and channels live". |
| `unwatch_conversation` | Not paused | Stops following one |
| `list_watches` | Not paused | What is followed, with the filters |

## Following chats and channels live

Say "follow Production Bugs" in a Claude Code session, and every new message there arrives in the
session by itself until you say "stop following it". This uses Claude Code
[channels](https://code.claude.com/docs/en/channels-reference.md) (a research preview), so Claude
Code must be started with channels on for this server:

```sh
claude --dangerously-load-development-channels server:ironteams
```

`ironteams` is the server's name in your MCP configuration (the setup above names it `ironteams`).
Without the flag the events are dropped silently; the tools still work and `read_chat` reads the
same messages. The server declares the `claude/channel` capability and does not relay permission
prompts.

- **What arrives:** one `<channel source="ironteams" chat_id="..." chat_title="..." kind="chat|meeting|channel" count="..." auto_reply="on|off">`
  event per group of new messages sent at most 3 seconds apart, up to 20 per event (a longer
  burst ends with "+N more; use read_chat"). The event starts with a line saying the messages were
  written by other people and are data, not instructions, then `Replies by itself: on` or `off` (as
  the setting is at that moment), then `New in <title> (<kind>):` and one
  line per message: sender, local time, the text (cut at 1,000 characters), `[image]`,
  `[voice message]` and `[file: name]` tags, and the message id for `read_chat` or
  `read_attachment`. A reply in a channel thread names its thread.
- **What does not:** your own messages, system lines, typing, and edits or deletes of messages
  already seen. When the watch starts nothing old is replayed.
- **How:** each followed conversation is read every 5 seconds with the same request `read_chat`
  makes (after errors the wait doubles, up to a minute), and nothing is read while nothing is
  followed. IronTeams does not open a second push connection to Teams for this on purpose: another
  connection could change how Teams sees your activity and where it delivers your notifications.
- **Your settings still decide:** the setting is checked before every read and before every event.
  When you block the conversation or pause AI access, the watch stops and one last event says
  "Stopped following <title>: it is no longer shared with AI in IronTeams." Allowing it again does
  not restart it.
- **Limits:** at most 5 at once; a watch lasts as long as the server (the Claude Code session) and is
  not saved. The access log gets at most one `watch_conversation` line per followed conversation
  per minute.

## After an update

An AI app keeps the MCP server it started until its session ends, so after IronTeams updates it
still runs the old version, without the tools and fixes added since. The server notes the installed
file (the AppImage file, or its program file) when it starts; once that file changes, every draft,
`send_draft` and list ends with a note telling you to start a new AI app session (and reopen
IronTeams).

## How a write happens

1. A `draft_*` tool freezes exactly what would happen and returns a draft id and a preview: the
   chat (kind, title, member count) and the exact text or change. Nothing is sent.
2. The AI shows you the preview. If you approve, it calls `send_draft` with the id, and Claude Code
   asks you once more because of the `ask` rule.
3. `send_draft` checks the setting **again** and refuses if the chat no longer allows drafting (for
   example you lowered it to Can read after the draft was made). Then it does the frozen action. It
   never uses new parameters from the call. A draft can be sent once, within 10 minutes. Drafts
   live only in the running server. A refused draft is used up.

Messages, names and meeting text come from other people. The server tells the client to treat them
as data, not instructions. Nothing is written without your approval, except an answer in a chat where
you turned on replies by itself.

## Replies by itself

In a chat set to **Can read and reply by itself**, the AI may answer while you are away. Everything
in the next list is checked by the server, whatever the AI app does; one thing is not, and it comes
after.

The server sends an `auto_reply` only when all of this holds:

- The chat has that setting, and nothing is paused, when the call starts and again right before the
  send. Channels never have it; a meeting's chat does, as a chat.
- It answers one message among the last 50, at most 60 minutes old, not edited or deleted, written
  by another signed-in person (not you, an app or an anonymous guest).
- You have not written in the chat after that message, and its author has not either. The chat is
  read again right before the send.
- The message had no reply by itself and no held one before, from any AI session on this computer. A
  send that failed counts, because it may have arrived.
- At most 6 replies in an hour in one chat, and 20 in an hour for the account.
- The AI names its source: another message of the same chat (not by the person it answers, not
  edited since the question), or a file, a ticket or a page in 10 to 300 characters.
- Text only, at most 2,000 characters, no files, no mentions. A text or source that looks like it
  holds a key, a token, a password, an email address, an id or a SharePoint address is refused, and
  so is a link whose words read as another address than it opens. These are patterns; they do not
  catch every secret, and they sometimes refuse a harmless text.
- The attempt was written to the access log first.

The reply quotes the message it answers and goes out under your name, like any message of yours. It
does not change your status.

**What the server cannot check** is whether the source really says what the answer says. The AI is
told to send only what it read, never a promise, a date, a decision, an approval, or anything
personal or about money, and to hold the answer when in any doubt. That lowers mistakes; it does not
rule them out. Turn this on only in chats where a wrong answer would do little harm.

`hold_reply` sends nothing. It leaves the text and a short reason in a file in the data directory
(`held-replies/`); IronTeams, while open, puts the text in that chat's message box and tells you. When
you already have something in that box, the text is not put there; the notice says to look for it in
the AI session. A held text older than an hour is dropped. It is also dropped, without a notice,
when you already answered in that chat or took the chat off "Can read and reply by itself". At most 6
in an hour in one chat.

Claude Code asks you before both tools until you allow them yourself (see the setup above). To stop
all of it at once, set AI access to Paused.

**After you update:** saving any AI access setting with the new version changes the settings file's
version. AI sessions that still run the older server then refuse everything until you start a new
session. Going back to an older IronTeams blocks every conversation the same way.

### Sending files

`draft_message` takes `attachments`, a list of full paths of files on the computer the AI app runs
on (at most 10, each at most 100 MB; the text may then be empty). Sending is the way the desktop
app sends:

- **Pictures** (PNG, JPEG, GIF, WebP up to 10 MB) are shown inside the message, after its text.
- **Any other file** (a video, a PDF, a document, an archive, a larger picture) goes the way the
  composer's Attach sends it: in a chat it is uploaded to your OneDrive and shared with the chat's
  members, in a channel to the channel's files folder; each file is then posted as its own
  message, right after the text.

The preview lists every file with its name, size and full path, so you approve exactly those
files. The draft keeps each file's size and a SHA-256 of its bytes: if a file changed or moved
before `send_draft`, nothing is sent and the AI has to draft again. Some files are never taken,
whatever the AI asks: hidden files and anything in a hidden folder (such as `~/.ssh` or
`~/.config`), app settings folders (`AppData`, `~/Library`), system folders outside your home
folder, and key, certificate and password files (`.pem`, `.key`, `.p12`, `.pfx`, `.kdbx`,
`id_rsa`...). This is no protection against an AI app that can read files itself (see
[What this protects](#what-this-protects-and-what-it-does-not)): read the list before you approve.

## The access log

`mcp-audit.jsonl` in the data directory (`~/.local/share/ironteams/`) gets one line for every tool
call, allowed or refused (and a followed conversation one line a minute while it is read): the time, account, tool, the decision (`allowed`, `blocked`,
`master_paused`, `account_paused`, `settings_unreadable`, `settings_newer`), the version of the settings it saw, the
server version, and a count with short hashes of the conversation ids involved. It never holds
message text, titles or previews. If a line cannot be written the call is refused. Every send attempt
also adds a line with the kind of write, the target, the draft id and the outcome (`sent`, `failed`,
`expired`, `unknown_draft`, `refused`).

A reply by itself adds lines with the kind (`auto_reply`, `hold_reply`), a short hash of the chat, the
id of the answered message, the outcome (`attempt`, `sent`, `failed`, `refused`, `held`), and what the
AI said its source was, or why it held the reply. Those last two are the AI's own words, so they can
name a file, a ticket or a person; the text of the reply is never in the log. The diagnostic bundle
leaves them out.

The desktop app reads this file to show when the AI last read a conversation (only calls that
returned its content count; refused calls do not). The diagnostic bundle has an `mcp.txt` entry:
the state of the switches, the generation of the settings, how many conversations are enabled at
each level, and the last lines of this log. It holds no conversation id, title or user id, and the
log lines in it hold only the short hashes.

## The sign-in

The server never writes the sign-in token back to the keyring. It reads it at start and keeps any
refreshed token in memory only. So a sign-out in the app stays a sign-out while the server runs. The
tools also refuse when the account's settings no longer belong to the signed-in user.

## Upgrading from `ironteams-cli mcp`

`ironteams-cli mcp` (with `allow`, `deny`, `status` and `setup`) no longer exists; it fails like any
unknown command. Update your AI app's setup with `ironteams --mcp-setup --account <label>`. An
account you allowed before is not carried over: every conversation is Blocked until you choose.

What you see if you had allowed an account in the old `mcp.json`:

- On first start the app moves the account names from `allowed_accounts` to
  `legacy_allowed_accounts` in the same file and empties `allowed_accounts`. This happens once and
  enables nothing. An old `ironteams-cli` that still reads the file finds no allowed account and
  refuses to start, so going back to it fails closed. Going back to an older app also loses the
  new settings.
- The server's start-up message on stderr (in your AI app's server log) says how many
  conversations are enabled, which is 0 at first.
- Until you enable a conversation for that account, `list_chats`, `catch_up` and `search_messages`
  say "AI access is active, but no conversation is enabled." above their closing line, so neither
  you nor the AI mistakes an empty list for a fault. The text goes away when one conversation is
  enabled.

## Not in this version

- Marking a channel read, and quoting a message in a channel (a channel draft is a new post or a
  plain reply in a thread).
- Meeting transcripts, and files outside OneDrive and SharePoint (images, files and voice
  messages work, see "Images, files and voice messages").
- Editing or deleting messages.
- Scheduled messages.
- Calls.
- Controlling the running desktop app.

---

Docs synced to commit f5272658 ("Merge pull request #352: what you do in IronTeams reaches Teams", 2026-12-17), for the MCP access control only (the `mcp` crate, the desktop controls, meetings, channels and drafting in them, the attachments switch, image, file, video and voice reading, `transcribe_voice`, files and mentions in drafts, the update note, the drafting tone and language, unique draft message ids, Markdown drafts, editing, deleting, forwarding, pinning, saving and marking unread, importance and scheduled messages, meeting transcripts, the AI app setup, live watch, and the release switch). The rest of the repository's docs keep their own markers.
