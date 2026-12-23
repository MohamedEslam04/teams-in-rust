# IronTeams

IronTeams — an unofficial native Microsoft Teams client written in Rust.

**Website:** [mohamedeslam04.github.io/teams-in-rust](https://mohamedeslam04.github.io/teams-in-rust/) has the downloads for every system and the install guides.

**What is new:** [CHANGELOG.md](CHANGELOG.md) lists what each version added, with the standout features at the top. The notes of each GitHub release are its section of that file.

A lightweight native desktop client for Microsoft Teams on Linux, written in Rust with [Slint](https://slint.dev).
Formerly called kelma; the repository was `MohamedEslam04/kelma` before it became `teams-in-rust`.

The Teams web app takes around 1 GB of RAM. IronTeams gives you the same chat experience in a familiar
Teams-like layout and uses a fraction of that memory: see [Memory](#memory).

![Chat](docs/screenshots/chat.png)

> **Unofficial.** Microsoft does not affiliate with, endorse or support IronTeams. "Microsoft Teams"
> is a trademark of Microsoft Corporation. See the [disclaimer](#disclaimer).

## Features

- **Sign-in:** sign in with a device code (works with MFA); the code's address opens in the browser
  while sign-in waits. The refresh token lives in your system keyring (KWallet or GNOME Keyring),
  never in a file. Several accounts and guest organizations. When a Conditional Access or
  security policy blocks the sign-in (non-compliant device, approved apps only, security
  defaults), the error says so by name instead of showing a bare code.
- **Sign in with the browser:** for an organization that blocks the device code. When the device
  code is refused by policy, the error screen offers "Sign in with the browser"; the code screen
  offers it too ("Sign in with the browser instead"). IronTeams opens Microsoft's sign-in page in
  a Chrome, Edge or other Chromium window with a fresh profile, reads the code the page sends back
  (the page is never loaded), closes the window and deletes that profile. The refresh token goes to
  the keyring as before, so restarts and account switches work the same. It is never chosen
  silently; `IRONTEAMS_SIGN_IN=browser` makes it the first choice. It gets through only what Teams
  in a browser gets through: a policy that requires a managed or compliant device still refuses
  it.
- **Accounts and orgs:** the profile menu lists every account in every organization as one list,
  like Teams (an organization's briefcase and name, "(Guest)" where you are a guest, a personal
  account's picture and name, the email under each, unread counts, a check on the active one), and
  Settings › Accounts shows the same entries grouped by account; Add account opens the chooser.
  **Open in new window** runs another account next to this one, in its own window (one window per
  account; the title and notifications name the organization). A personal account's guest
  organizations are listed too (UNVERIFIED, see [docs/accounts/orgs.md](docs/accounts/orgs.md)).
  Picking another account switches by restarting IronTeams on it, which takes a moment
  because each account is a separate session. If the switch would cut something short (a call
  that is on or ringing, a voice message being recorded, messages still waiting in the outbox,
  uploads in progress), a dialog lists it and Cancel keeps everything as it was; your drafts are
  saved either way. Each account reopens on its own last chat, channel and collapsed sections and
  keeps its own media cache; window size, sidebar width and the call filmstrip position are shared.
  IronTeams starts from the saved chats at once and signs in in the background, and shows
  "Offline — showing saved messages" only when Teams cannot be reached. A photo or team picture
  asked for before the first sign-in finishes is asked for again instead of leaving initials until
  the next start (people without a photo are not asked again). Starting IronTeams a second
  time raises the running window instead of opening another one. `--account label[@tenant]` starts
  on a given account or organization (see [Command line](#command-line)).
- **Other accounts and organizations:** while you work in one, IronTeams keeps an eye on your other
  signed-in accounts and on your account's other organizations (guest organizations, or your home
  one while you work as a guest), up to four of them. The profile menu shows each one's unread chats
  live, and a red dot on your photo says there is something there. A new message in one of their
  chats, or a channel message that @mentions you, pops a desktop notification named after the
  account or organization; clicking it switches there (with the usual question when a call or an
  upload would be cut short) and opens the message. A muted chat, that account's own Do not disturb,
  the tray's Mute, quiet hours and Focus mode keep it quiet. Each one is a light poll of its chat
  list once a minute in the same IronTeams (no second window or session), so a notification can be
  up to a minute late; an account that needs to sign in again is left alone until you switch to it.
- **Personal accounts (Teams free):** Settings › Accounts › Personal account (Teams free) adds a
  personal Microsoft account (or pick it on the login screen). It signs in in the browser (the Microsoft page comes back to
  IronTeams on a local address) and has its own keyring entry and chats. Its chat list, chats,
  people's pictures, sending and receiving (new messages are polled every 20 seconds) work, and so do Activity and a read-only Calendar;
  Teams, Calls and OneDrive (which Teams free does not have) are hidden, as are
  Schedule message and priority access. See [docs/accounts/personal.md](docs/accounts/personal.md).
  A guest in an organization that gives it no mailbox gets an empty Calendar and no out of office
  setting instead of errors, and one without OneDrive there is told so once.
- **Chat:**
  - 1:1, group, meeting and self-notes chats, with custom sections (created, renamed, deleted, filled and opened or closed here, each saved in your Teams account so Teams shows the same; each sortable by recent activity, A to Z or unread first), a Muted section and a Meeting chats section (switches in Settings › Chats, saved in your Teams account so Teams shows the same), filters and list options
  - a group chat's avatar shows its members' photos as Teams does: the other members by name, A to Z, one, two halves or a half and two quarters, initials for a member without a photo (chat list, header, split pane and pop-out)
  - rich text both ways: a formatting toolbar (bold to tables, colors and code blocks) and Teams' shortcuts
  - @mentions, reply quotes, forward, pin, save, mark unread, mark as important, drafts and an offline outbox;
    deleting a message or hiding a chat shows a notice with Undo for 5 seconds (a deleted message is
    only soft-deleted, so Undo brings it back for everyone; showing a hidden chat again also clears
    the history time that hiding wrote);
    editing a message changes only your own text and keeps its forwarded or quoted part
  - the @mention picker (0.2.15): typing `@` shows at once the people IronTeams already knows, with no
    network wait; the directory's answers join them, and a "Searching for people…" row shows meanwhile.
    Answers are kept for 3 minutes and reused for a longer query. It offers only the current members of
    the chat, meeting or channel (a channel uses its roster, read again every 60 seconds), and the apps
    installed in the team or chat, marked "App". When two people share a name, the email shows under
    each. Not yet confirmed live.
  - selection in the message box and in the edit box (0.2.15): a mouse drag selects text (before, it
    scrolled the box); Shift+arrows, Shift+Home and Shift+End, and Ctrl+Shift+Home and Ctrl+Shift+End
    extend the selection across lines, in left-to-right and right-to-left lines alike; Ctrl+arrows and
    Ctrl+Backspace and Delete cross line breaks; Shift+click in another line selects up to the click.
    A selection over several lines can be copied, cut, pasted over, deleted or typed over. A mouse
    drag cannot select across lines yet (Shift+click covers that). Not yet confirmed live.
  - voice messages and dictation during a call (0.2.15): both used to be refused while you were in a
    call. Your call is now muted while you record or dictate and unmuted when it ends, only if
    IronTeams muted it and you did not change the mute yourself; a note says so. Not yet confirmed live.
  - Seen (0.2.15): the Seen mark under your message appears as soon as the other person reads the
    chat, from the live read notice Teams sends (before, it waited for the 20-second check, and for
    nothing while the window was hidden). Not yet confirmed live.
  - read marks while you are away (0.2.23): while your status is anything but Available (Busy, Do
    not disturb, Be right back, Away, Offline), reading a 1:1, group or meeting chat does not tell
    the others you read it, here or in Teams. The read is sent when you are Available again; the
    held reads survive a restart, and "Mark as read" still sends at once. Settings › Chats ›
    "Hide that I read messages when I'm not Available" (on). Not yet confirmed live.
  - noise suppression when recording (0.2.23): voice messages, dictation and video clips get the
    same noise suppression as calls (keyboard and mouse clicks included), following the call setting
    in Settings › Devices (Auto and High on; Low and Off record the microphone as it is). Not yet
    confirmed live.
  - reliability (0.2.23): a check of every service fixed what could stop one or break its normal
    use: settings, window and log writes off the UI thread; sends that are never posted twice and
    back off when Teams refuses them; reads that reach Teams after errors and on refocus; chat lists
    past 300 chats; a lost session asks to sign in instead of failing quietly; a damaged settings
    file or chat database is set aside and the app starts; the push connection and calls recover
    from errors and sleep; a microphone that stops mid-recording says so. Not yet confirmed live.
  - the other person's screen share in a 1:1 call (0.2.24): a share from the Teams desktop app
    showed nothing (Teams web shares did show). IronTeams now answers a share the way Teams web does
    (it says it is watching a share), and names the person presenting from the call itself. Not yet
    confirmed live.
  - live captions (0.2.24): a sentence no longer shows twice (its last partial, then the final):
    each speaker's line is replaced as the caption is refined. Not yet confirmed live.
  - screen share in a 1:1 call (0.2.25): a share from the Teams desktop app now arrives (IronTeams
    asks for the shared screen the way the Teams desktop app does), and your own share reaches the
    other person when they placed the call from the Teams desktop app. Not yet confirmed live.
  - calls that drop (0.2.25): IronTeams now also finds its public address through the Teams relay,
    so a call connects on networks where it failed at once, and a 1:1 call that loses its network
    tries to reconnect for up to a minute instead of ending after 25 seconds. Not yet confirmed live.
  - video you cannot see (0.2.25): while the window is minimized, in the tray or on another page,
    incoming video is no longer drawn, which saves CPU. Not yet confirmed live.
  - call window above other apps (0.2.25, rebuilt in 0.4.7): when you leave IronTeams during a
    call, a small window that looks like the call inside the app stays above your other apps and on
    every virtual desktop, with Mute, Camera, Share, Leave, Back to call and Hide, and closes when
    you come back (on Linux, your own share shows a "You are sharing" bar instead, so the window
    does not end up in what you share). Drag it to any monitor; it keeps its place. Settings ›
    Calls › Call window (on). Not on a native Wayland window; in the Flatpak on KDE, Sway or
    Hyprland it stays on one desktop. Tried live on KDE only.
  - updates (0.2.26): the check for a new version reads only the newest release, so it takes a
    second instead of up to half a minute; IronTeams checks by itself every hour, after the computer
    wakes from sleep and when the network comes back. The download shows a progress bar with the
    percent, the size and the speed (top bar and Settings › Updates), resumes after a dropped
    connection and is checked before it is installed. Not yet confirmed live.
  - a newer version takes over (0.2.26): opening a newly installed IronTeams while an older one is
    still running closes the older one and opens the new one, so an update installed by hand (as on
    Windows) takes effect; during a call the older one stays and says a newer version is waiting.
    Not yet confirmed live.
  - calls (0.2.27; on macOS from 0.3.0): an outgoing call keeps ringing until the other
    person has really joined, and a call that is declined or answered on another device says so; a
    dropped call is joined again by itself, and waiting in the lobby no longer ends it; 1:1 calls with Teams free accounts; calls also work on networks that allow only
    HTTPS or need a proxy. Not yet confirmed live. Known problem: a screen share does not show in a
    1:1 call that the other person placed from the Teams desktop app; it shows when you place the
    call.
  - call video and camera (0.2.27; on macOS from 0.3.0): your video and share recover
    faster after lost packets and follow the size and speed the other side asks for; the camera picture keeps its shape; a camera that is
    in use, not allowed or unplugged says so; no camera picture is sent while the call is on hold;
    closing a window you share stops the share with a notice. Not yet confirmed live.
  - lines Teams adds to a conversation (0.2.15) say what happened instead of "The settings were
    changed.": a channel added or renamed shows its name, a renamed chat or team its new name, and a
    message pinned or unpinned and an app added say so. Not yet confirmed live.
  - new chats and group management (rename, add people with Teams' history choice - none, the past N days or all -, remove people, leave, a group photo; each change shows at once and goes back with a banner if Teams refuses; the participants list shows presence dots), profile cards, read receipts (the composer's switch also sets your account's setting; in a group, every older message
    of yours that someone read shows an eye mark with the reader count, and a click lists the
    readers), pinned-message banner, and Notify when available for the person of a 1:1 chat; apps
    and bots do not count in a chat's derived title or member count
  - a chat with a "New messages" divider opens at the divider, and the "New messages" pill no
    longer covers the newest message; the in-app message card shows the whole message (up to 4000
    characters) in a box you can scroll with the wheel, also on the desktop card on Wayland, and
    the wheel over a short card scrolls the list behind it
  - image grid and viewer, link previews, translation (Settings › General › Translation changes the
    account's translation settings, so Teams follows: the language messages are translated into,
    ask / translate it for me / never offer, and the languages that are never translated), voice
    messages and videos; a forwarded
    picture or GIF shows as a picture, and so does an image attached as a OneDrive or SharePoint
    file (png, jpg, gif, webp or bmp, up to 10 MB): the picture shows above its file card, and
    if it cannot be fetched the file card stays alone
  - Loop components: a Loop card opens the live component in a small IronTeams window where it
    can be edited (signed in through the web host profile; "Open in browser" stays on the card).
    The composer's Loop paragraph (table, bulleted list, checklist, task list, voting table) is
    still sent as a formatted message: creating a live component needs Microsoft's Loop runtime
  - the text and every attached image go out as one message: paste (Ctrl+V), drop or attach an image
    while you type and it appears in the text at the cursor, on a line of its own with an X
    (Backspace or Delete on it removes it), and the message is sent in that order. A picture
    placed between lines shows between those lines when the message is read (a message with
    headings or lists still shows its pictures under the text, and placed pictures are hidden while
    you edit the message). "Drop to attach" hides when a drag ends outside the window. Files stay as
    chips above the text, and an edit takes no images. A pasted image stays with its chat while
    IronTeams runs, not across a restart
  - hover one of your own messages and press E (or choose Edit) to edit it in place: the message
    turns into an editor that is the full composer (formatting, @mentions, emoji, snippets, spell
    check), opened with the message's formatting. Enter saves (Ctrl+Enter when "Enter sends" is
    off), Esc cancels. E only edits when the focus is outside text boxes or in an empty composer;
    otherwise it types an "e". Voice messages and video clips can't be edited, as in Teams: they
    show no Edit, E skips them and the Up arrow edits your newest message that can be edited
  - navigation in a long conversation: a button bar under the message list, also in the Posts tab,
    has Jump to first and Jump to newest. A page that fails to load no longer ends a jump: it is
    retried after the service's Retry-After, Stop ends it, and an error line offers Retry. The list
    keeps a window of 240 rows around the message you jumped to and loads newer ones as you scroll
  - unread chats: Alt+Shift+Down and Alt+Shift+Up open the next and previous unread chat in list
    order and wrap around, never landing on the open chat (Alt+Down and Alt+Up stop at the ends); the
    Unreads view (first row of the list's Quick views, `/unreads` in the top bar, Alt+Shift+U) lists
    every unread message IronTeams has stored, grouped by chat with Mark as read, Mark all as read,
    Up and Down or K and J to move, Enter to open the message and R to mark its chat read
  - ticket links: a ticket id such as `AGH-123` in a message is a link that opens the Linear issue in
    your browser; the text stays `AGH-123` (any case, also inside an Arabic sentence). IronTeams
    learns the Linear workspace of each prefix from `linear.app/<workspace>/issue/<ID>` links that
    you or people in your own organization sent (guests, external people and bots never teach), per
    account, from new messages and once from the messages already stored. An id of a prefix it has
    not learned stays plain text, and so does a prefix seen with two workspaces. Settings > Chats >
    Ticket links lists what it learned and has Remove. No Linear key is needed. When you send a
    message, ids of a learned prefix go out as real links (the text stays as you typed it), so people
    on Teams desktop, phone or web get a link too; ids of an unknown prefix go out as text
  - Waiting on me: a "Waiting on me · N" chip next to Catch up lists the chats where the last
    message is from someone else, you read it and have not answered. Catch up is what you have not
    read; this is what you read and still owe a reply. A chat is listed when its last message is
    in a 1:1 chat, or @mentions you by name in a group chat, meeting chat or channel (not
    @everyone, a team, a channel or a tag), and nothing of yours came after it: no reply, no
    reaction, not marked Done. It shows after 2 working hours and for 7 days. Working hours are
    your Outlook working hours, else 09:00 to 17:00 on your local work week (Sunday to Thursday
    where the weekend is Friday and Saturday); quiet hours are left out. Each row has Reply, which
    opens the chat, and Done; a reply from any device, a reaction or Done takes the chat off the
    list, and a newer message from the other person brings it back. Nothing is written to Teams.
    Not yet confirmed live
  - mute a chat for 1 hour, 8 hours, until tomorrow 8:00, 1 week or until you turn it off. Teams has no
    end time for a mute, so IronTeams keeps it on this computer and unmutes when it passes (at start
    and while it runs); the menu shows "Unmute (muted until 14:30)"
  - Later: one page for your pending reminders and saved messages (from the Later pill in the Activity
    header or Open Later in the command palette), overdue or soon-due reminders first. Open jumps to the
    message, Mark done cancels the reminder or unsaves the message, and reminders can be snoozed for an
    hour or until tomorrow 9:00
  - a private note per chat, in the chat details pane under "Private note": plain text, each line in its
    own direction, kept on this computer and never sent to Teams (a note icon shows in the chat header
    while the chat has one)
  - split view: More chat options (…) and the chat list's right-click menu have Open in split view, which
    shows a second chat right of the open one with its own header, messages and message box. Drag the
    divider, click the pane to make it active (Esc closes it, Alt+Shift+R goes to its box). The pane
    and the pop-out window have the main chat's message box (formatting, attachments, emoji, GIFs,
    voice messages, video clips, Loop, scheduling, importance and dictation) and a header with the
    chat's photo and, in a 1:1 chat, the person's presence; what is typed in a second box goes only
    to its own chat. The pane has no message menu, takes chats only, hides when the window is narrow
    and is not kept across a restart
  - select across messages: press in a message and drag up or down past it, as in Teams on the web;
    Ctrl+C (or Copy text) copies them with a "Name, time" line before each. A click, Esc or typing
    clears it. Main chat, thread, split pane and pop-out
  - reply with a voice message: choose Reply, then record (the reply stays shown above the
    recorder); the quote goes with the voice message and shows above its player, here and in
    Teams mobile
  - Markdown tables and quotes typed in the composer show as tables and quote lines, also in
    received messages; whatever is typed is sent and shown as typed (spaces, indentation,
    backslashes, `>_<`, `2*3*4`, list numbers), a message over about 28 KB is refused with its
    size before it is queued, and a sent message no longer shows a second clock copy until the chat
    is opened again
  - emoji follow Teams' own catalog (about 1,650 emoticons with skin tones): reactions such as
    `muscle-tone1`, emoticons in messages, previews and notifications show as Teams shows them,
    and the reaction picker sends the same ids as the official client and finds emoji by name or
    shortcut (`flex`, `(flex)`)
  - right-click menus (0.3.0): each thing has its own. A message: grouped actions with their
    shortcuts and submenus, usable from the keyboard (Shift+F10 or the Menu key). One link: Open
    link, Copy link address and Copy link text of that link only. One picture: open, copy, download
    and open in the browser. A file keeps its actions on its card's "…", and Save voice message stays
    in the message's menu. Not yet confirmed live.
  - where a link goes (0.3.0): the site shows in grey after a link whose words are not its address,
    a warning shows when the words look like another address, and resting the pointer on a link shows
    its whole address at the bottom of the window, and it shows again after a list was scrolled
    (it used to stay hidden until a restart). A click on an @mention opens the person's profile
    card. Not yet confirmed live.
  - the chat list (0.3.0): the open chat is marked with the accent colour, filters sit on one row, and
    an empty filter says so with a Clear filter button. Settings › Chats has Compact rows (one line
    and a small photo, for about twice as many chats on screen) and "Only show it in the list": Catch up
    and a message notification then scroll the list to the chat without opening it, so the other
    person does not see Seen. Not yet confirmed live.
  - keyboard and reading (0.3.0): icon buttons show a tooltip and controls a focus ring, J and K move
    through the messages, every dialog closes with Esc, the light themes are readable throughout, a
    message you deleted has Undo in its place, and more screens are in Arabic. Not yet confirmed live.
  - in step with your other Teams apps (0.3.0): chats moved to a section before 0.2.3 reach your
    account by themselves, and a move you make on the phone counts; "Mark all as read" in Activity
    moves the read position in Teams too, and the Activity badge counts past the first 50. Not yet
    confirmed live.
  - calls (0.3.0): Ctrl+Shift+S answers with audio, Ctrl+Shift+A with video and Ctrl+Shift+D declines,
    as in Teams; Join works on a call still running in a 1:1 or group chat; Decline also stops the
    ringing when Teams refuses the usual way; calls connect faster on a computer with Docker or other
    virtual networks; the small call window opens when you minimize IronTeams. Not yet confirmed live.
    Known problem: a screen share still does not show in a 1:1 call that the other person placed from
    the Teams desktop app; it shows when you place the call.
  - in step with other clients (0.4.2): a message scheduled from an AI app (MCP) shows in the chat
    when you open it again, and your scheduled list is read again each time a chat opens instead of
    once per session; an edit or undelete of the newest message updates the chat list's preview;
    pins set or removed on your phone or by the AI helper show in the open chat within 20 seconds;
    showing the window after more than two minutes refreshes the chat list, so a chat you read on
    your phone loses its unread badge. Not yet confirmed live.
  - a long scheduled message (0.4.3) shows its first lines in the chat (Edit shows all of it), so the
    messages above it can be scrolled again. Not yet confirmed live.
  - screen share in a call you place (0.4.4): the other side's share shows in seconds instead of
    about a minute. For a 1:1 call a Teams desktop user places to you, IronTeams now answers the
    caller's data line instead of declining it, as an experiment to get their share to arrive;
    start IronTeams with `IRONTEAMS_P2P_DATA=0` to go back to declining it. Not yet confirmed live.
  - prayer times (0.4.6), in Settings > General: pick your city and, at each prayer, your status
    becomes Be right back (10 minutes after the adhan, for 20 minutes; both can be changed), then
    goes back to Available by itself. Only while you are Available; skipped in a call or meeting.
    Off until you switch it on. Not yet confirmed live.
  - your status follows what you do (0.4.6): with Be right back or Appear away set by hand, sending
    a message (also from an AI app through MCP), answering or placing a call or joining a meeting
    puts your status back to automatic, so people see Available, In a call or In a meeting. A line
    above the message box says so while you type, and the notice after it has Undo. Busy, Do not
    disturb and Appear offline stay as they are. Not yet confirmed live.
  - live presence and pictures (0.4.6): the dots on people's photos change within seconds of their
    status changing (IronTeams now asks Teams to push them), and a changed profile picture shows
    within about half an hour, or at once when you open that person's card. Not yet confirmed live.
  - links (0.2.18) are sent as real links, so they can be clicked in Teams and every other client,
    and the composer's preview shows the message the way Teams will show it; since 0.2.19 they go
    out exactly as Teams web sends them, so a click in Teams web opens a new tab
  - saving a file (0.2.17) asks where to save it, starting in the last folder used; audio can be
    saved as MP3 or WAV and pictures as PNG, JPG or WebP from a small menu before that; a green
    notice then offers Open and Show in folder
  - bot and workflow cards (Adaptive Cards) with their inputs (text, choice sets, switches) and
    buttons that go back to the bot (a poll's Vote, an approval's Approve and Reject), and the
    composer's apps: message extension search, action commands (their page, or their card form,
    opens in the web host or in the picker; a previewed message is sent through its app) and
    sending the resulting cards. Not tried against a live bot yet. Responsive cards such as Linear's
    issue cards (0.2.15) are drawn once, at the standard width, instead of in their wide and narrow
    versions together; a status, assignee and priority grid shows as one row of columns, a title
    that carries an action is a link, and icons keep their own size and switch to their dark
    version in the dark theme. Not yet confirmed live
  - Arabic, English and mixed-direction text, each line of a message in its own direction, kept in
    the sent message so Teams shows it the same way; in the composer, the arrow keys move visually
    in an Arabic line, Home and End go to the start and end of the line and Ctrl+Home and Ctrl+End
    to the start and end of the text, the cursor shows at the start of an Arabic line, and Ctrl+A
    selects every line. Reply quotes name the quoted author instead of "Display Name"
- **Find:** a search page (messages, files, people, meetings), find in chat, Mentions, Followed
  threads and Saved quick views, the Shared tab and a chat details pane. Choosing a person or chat
  in the top search opens it at once, and what you type cannot reach the previous chat's draft.
  In the find bar Previous match points up, and Find in channel scrolls the Posts tab to the post
  with the match and highlights it.
- **Activity:** the Teams activity feed with filters, a preview pane, mark all as read (kept across
  restarts, per account) and badges that follow what you read in other Teams clients. A burst of
  feed updates (a meeting sends one every few seconds) reloads the feed once, then at most every
  10 s.
- **Teams and channels:** posts as full-width cards (a title, headings, bullet and numbered lists,
  each line in its own direction) with replies, announcements, follow thread, channel files,
  plus a management page: discover and join, channels, members, tags, email address, notifications,
  and for team owners the people waiting to join (accept or decline; not yet tried live). A channel's
  Meet now starts a meeting and posts its link in the channel; Schedule a meeting there makes a channel
  meeting that invites the team (both not yet tried live).
- **Calendar:** day, week and month views, event peek and full view, the event form with
  recurrence, the scheduling assistant, rooms, proposals, filters, share and print. The peek's
  Meeting options (organizer) is a native dialog: who bypasses the lobby, who can present,
  attendee mic and camera, meeting chat, reactions and recording on start (ported from the
  rusty-teams protocol notes; not yet tried live in IronTeams, the browser page is the fallback).
- **OneDrive:** browse, For you, Shared, People, Media and Meetings views, create and upload,
  share dialog, recycle bin and the file viewer below.
- **File viewer (0.2.15):** one viewer for the whole app, opened on top of the current view so the
  chat stays where it was; a file chip in a chat opens in it too, for every type it can show. It has
  zoom, Save, Open in browser and Close (Esc); "Opening…" shows as soon as you click,
  and an error shows inside the viewer with a button that opens the file in the browser.
  - PDF, Word and PowerPoint (Word and PowerPoint through Graph's PDF conversion): all pages in one
    scrolling column, with a page indicator. Only the pages on screen and one on each side are drawn,
    and at most 8 drawn pages stay in memory. Zoom with the buttons, Ctrl+wheel, or Ctrl+=, Ctrl+-
    and Ctrl+0.
  - Spreadsheets (xlsx, xls, ods and others), CSV and TSV: a grid with a tab per sheet, column
    letters and row numbers; rows are built as they scroll into view. A note says when the file was
    cut at 5,000 rows or 200 columns.
  - JSON pretty-printed with its key order kept; text and code in a monospace font (UTF-16 files
    are decoded); Markdown rendered; pictures.
  - Settings › Files › Open files in (Browser, Desktop app or IronTeams viewer) covers all of these
    types. The OneDrive page's old preview dialog is gone.
  - Files are cached on disk, at most 300 MB, with the app's media cache. The file's version is part
    of the key, so a changed file is fetched again, and opening a file you already opened downloads
    nothing. Not yet confirmed live.
- **Apps:** the app bar, the Store, Planner and To Do, Workflows (laid out like Teams web's
  Workflows dialog: a channel's Workflows menu shows that channel's workflows, each with a ⋯ menu to
  run, turn off or on, copy a webhook link, open in Power Automate or delete it, and a Details page
  with inline rename, how to run it and its run history; create a workflow from a template, where
  Teams-only templates, such as a webhook that posts to the channel, open a form in the app and the rest open Power Automate; not yet confirmed live), OneNote and Lists (read-only),
  a Viva Engage community feed (post, reply and like; the writes are unverified live), and app tabs in a web host window that only gets
  the camera, microphone, location, notifications and links you allowed the app. Microsoft's
  own apps (Whiteboard, Forms, Approvals, Loop) get the sign-in tokens Teams gives them, and an
  app's own sign-in page opens in a window of its own (not yet tried live).
- **Calls and meetings:** a native call window with pre-join, meeting controls and the roster,
  1:1 incoming and outgoing call screens (`calls` feature, on by default; `crates/calling`).
  The microphone gets echo cancellation and noise suppression that also removes keyboard and
  mouse clicks, at Teams' levels (Settings › Devices: Auto, High, Low or Off; Low leaves out
  the click remover, High suppresses hardest); Settings › Devices also plays a test chime on the
  chosen speaker with a level bar, and tests the microphone with its own; the camera sends 720p and lowers its quality when the machine falls behind;
  background blur and pictures in the Video effects panel. The side panels (chat, People, More)
  can be dragged wider by their left edge. The People panel has a search box, a
  Share invite button (copies the join link), and sections for who is in the meeting, who was
  invited but has not joined (Declined or No response) and who is only in the meeting chat;
  clicking a person there or a participant's tile opens their profile card, and the speaker strip
  scrolls to show everyone. A meeting's presenters and organizers mute someone or everyone,
  spotlight someone for everyone (and stop it), lower someone's hand or all hands, remove
  someone, and deny a person in the lobby (tile "…" menu, People panel); an organizer also
  locks or unlocks the meeting, makes someone a presenter or an attendee, and ends the meeting
  for everyone (Leave menu, asks once more). Attendees see only Pin. Not yet confirmed live.
  Adding a person to a 1:1 call makes a group chat and moves the call
  there, as Teams does (not yet confirmed live); "Calling …" goes once the person joins, the add
  fails or a minute passes without an answer. Pre-join offers Computer audio or Don't use audio; when your account is
  also in the call on another device, a banner says so and the call's sound can be turned off or
  back on here.
  - The call's Chat button opens the chat beside the stage instead of leaving the call screen,
    as Teams does: a meeting's chat, a group call's group chat or a 1:1 call's 1:1 chat, with
    its messages and the same message box as the chat view. While the panel is closed the
    button counts the messages others sent and the newest shows for a few seconds as a toast
    (click it to open the chat). The panel's box brings back the chat's stored draft, takes an
    inline picture and dictated words at its cursor, and a drag across its messages selects them
    for Ctrl+C. A message sent from the panel stays while it waits for Teams to confirm it, and
    new messages show at once even while another chat is open (0.2.14; before, a sent message
    vanished until the panel was opened again). Not yet confirmed live.
  - Answering a group call (0.2.14): everyone already in the call shows at once, read from the
    list Teams sends with the answer, and your own tile shows straight away (before, people
    showed only when their state changed, minutes later). Not yet confirmed live.
  - Meeting apps: More › Meeting apps lists the meeting's apps (its tabs: Whiteboard, Polls and
    Forms, Q&A, Notes and Loop, other installed apps). Open shows one in a narrow web host window
    beside the call, Stage in a large one; TeamsJS tells the app it runs in the meeting's side
    panel or stage, with the meeting's id. Microsoft's own apps get their sign-in tokens
    (Whiteboard's, Graph, SharePoint, never the Teams, Outlook or sign-in services' own), and
    an app's sign-in page opens in a window of its own. An app that shares itself to the stage
    opens on your stage window only: the meeting's stage is not shared yet. A tab without a page
    opens in the browser. Not yet tried live.
  - Live captions: More › Language and speech › Spoken language sets the meeting's spoken
    language (one for everyone; while the meeting is transcribed only the organizer or whoever
    started the transcription may change it, as in Teams) and Translate captions to asks for
    your own captions in another language (Teams Premium; a refusal says so). The choice is kept
    for the next meeting and the captions strip names both. The request shapes come from the
    Teams web client's own code and are not yet confirmed live.
  - The call screen puts a shared screen on its own content stage and the people in a filmstrip
    beside it, below it, or hidden (View menu; your choice is kept). A camera never takes the
    share's place. Pin a person to keep them on the stage. Full screen is immersive: the control
    bar gives way to a floating bar (Mute, Camera, Share, Exit, Leave) and Esc leaves it, even
    while you control a shared screen. In a call, Ctrl+Shift+M mutes, Ctrl+Shift+O turns the
    camera on or off, Ctrl+Shift+K raises or lowers your hand, Ctrl+Shift+E starts or stops
    sharing and Ctrl+Shift+H or Ctrl+Shift+B leaves (listed under "During a call" in Shortcuts).
  - The Share button opens a picker, as Teams' share tray does: Screen or Window (the desktop's own
    dialog then lists them; a desktop that offers only one kind gets that one) and "Optimize for
    motion and video", which sends 540p at 30 frames a second instead of the sharp 720p at 15 (the
    choice is kept while the call window is open; the 30 frames are not yet confirmed against the
    media server). While you present, the call window has a red frame and the "You're sharing your
    screen" bar with Stop presenting; a frame around the desktop itself is not built.
  - A shared screen can be zoomed and panned: Ctrl+wheel or the + and - buttons zoom (up to 4x
    around the pointer or the middle), a drag or the wheel moves the picture while zoomed, and the
    percentage button fits it to the window again. "Pop out" opens the shared screen in a window of
    its own (with the same tools); it closes when the share ends. While you control the shared
    screen it stays fitted and the tools are hidden, as your pointer and wheel go to the presenter.
  - Remote video is drawn sharper (area-averaged downscale, up to 1280 pixels wide) and asks for a
    new keyframe after packet loss. In a meeting, the video IronTeams asks for follows each tile's
    role: 720p for the stage, 360p for the gallery, 180p for the filmstrip, and nothing for
    people who are off screen. If the service refuses a size, or a resized picture stays empty,
    the call falls back to 360p for everyone for the rest of the call.
    `IRONTEAMS_VIDEO_SUBSCRIBE=static` keeps the older latest-speaker selection.
  - Breakout rooms: when the organizer opens the rooms, IronTeams counts down five seconds ("Moving
    you to Room 1 in 5 s…"), leaves the main meeting and joins your room with the same mic and
    camera; a bar shows the room's name and time left and "Return to main meeting" when the
    organizer allows it. When the room closes (or its timer runs out) you are back in the main
    meeting by yourself; a room you left by choice, or one the organizer does not move you into,
    shows "Join room". Creating and running rooms as an organizer is not in the app yet (the
    service's requests are, in `teams_proto::breakout_rooms`). Not yet confirmed live.
  - When the service drops a call (a media, timeout or server failure), the end screen says you
    were disconnected and why instead of "You left"; a dropped meeting rejoins by itself, at most
    twice, showing "Reconnecting…" and keeping your mute, devices, camera and hold. The call keeps
    sending while a microphone or speaker fails to open or stops (silence, then the device is
    opened again every 3 s), in-call requests are sent again after an expired token or a network
    blip, the keep-alive survives a failure, and a silent connection to the service is replaced
    after 100 s. The end screen's duration is your own time in the call. Not yet confirmed live.
  - Keyboard shortcut to unmute (Settings > Calls, off by default): hold Ctrl+Space while muted
    in the call window to talk; letting go mutes again. Others see a normal unmute and mute.
  - Make a test call (Settings > Devices): calls Teams' echo bot, which plays a message, records
    you and plays it back; the call ends when the bot hangs up. Not yet confirmed live.
  - Outgoing 1:1 calls: the ring carries the 1:1 chat, so the callee's devices ring again. A call
    forwarded to voicemail shows "Forwarded to voicemail", and when the voicemail picks up the
    window is titled "<name> (voicemail)" with a banner "<name> didn't answer: you're leaving a
    voicemail." (the voicemail accepts under the callee's own address, so it is told apart by its
    endpoint type). In a meeting, a participant who is in another call or meeting shows "On hold";
    the roster field this reads is not confirmed against Teams.
  - 1:1 calls from native Teams desktop users and a VPN (0.2.15): with a VPN such as Cloudflare WARP
    on, the call opened and closed at once, because the answer carried seven relay candidates (one
    per network interface) with the same foundation and priority, which the standard forbids, and the
    caller refused it with "406/4122 FinalAnswerError". The answer now carries one relay candidate
    per transport, in offers, answers and re-offers; a log line counts the candidate kinds, with no
    addresses. Not yet confirmed live: it needs a call from the same caller with the VPN on.
  - 1:1 calls: Opus first, then G.711 (PCMU and PCMA) and telephone events, so voicemail and
    phone-style endpoints, which do not take Opus, are offered a codec they know; a call from a native Teams desktop client is answered
    correctly, its answer in the caller's own SDP version (such calls had dropped a second after
    answering with "406/4122 FinalAnswerError"; not yet confirmed live, and a refusal now logs the
    offer and the answer, keys hidden); a peer's shared screen shows in 1:1 calls that the media server hosts, in calls you
    placed (the first offer opens the sharing line receive-only), in calls you answered (a share
    line the caller adds later is taken even when its BUNDLE group leaves it out; not yet
    confirmed live) and when a
    share starts again on a new line, and stopping your own share no longer leaves the peer's
    share waiting. A meeting's 40 and 60 ms Opus packets decode whole (each was dropped and
    concealed, and meeting audio broke up). Incoming audio is put back in sequence order (a packet
    up to two places or 30 ms late takes its place) and a gap of up to three packets is concealed
    (Opus packet-loss concealment, the last packet rebuilt from the next one's in-band FEC); the
    speaker fades out over 2.5 ms when its buffer runs dry and back in when it resumes, so a late
    packet no longer clicks (not yet confirmed live). While sharing, Sharing options › Include
    computer sound mixes what the computer plays into what you send (Linux: the default speaker's
    monitor through `parec`; the call's own audio is taken out with an echo canceller of its own,
    so the others do not hear themselves; with loudspeakers instead of a headset the microphone
    may pick the sound up a second time; not yet confirmed live; Windows and macOS show it
    disabled). Audio packets carry their audio level
    (`ssrc-audio-level`, from what is actually sent) only when the other side took it: a
    meeting's media server does not, and in 0.2.0-beta.3 and beta.4 every packet was then
    dropped, so nobody heard you and the call ended after about three minutes. Only a talkspurt's first packet is
    marked, so the silence sent while muted no longer looks like speech; mute changes and how the
    service shows our mute are logged (not yet confirmed live). Meeting gallery slots survive a media restart (lobby admission) and a camera
    picture shows only in its sender's tile. Quitting IronTeams leaves the call on the service,
    and the call window's microphone meter can no longer freeze the window. In a 1:1 call the
    camera stays on from the click until you turn it off, a media update lost to a dropped
    connection is sent again, and a camera another app holds says so instead of failing quietly.
    Hold, resume, camera and screen-share changes in a 1:1 call go out one at a time and their answers
    are matched to the right change (an answer could land on the wrong one and turn the camera off),
    a hold during a media restart waits instead of failing, and sending one no longer stalls the call.
  - Phone numbers and keypad tones: a 1:1 call's Keypad sends each key as a keypad tone (RFC 4733,
    for phone menus and voicemail). On a work account with a Teams Phone licence, the Calls page
    calls a phone number typed in its search box or on its dial pad, in E.164 (a national number
    takes the country of `IRONTEAMS_DIAL_COUNTRY` or the system locale); a `tel:` link opens it
    there. Without the licence the call says "You need a Teams Phone licence", and a `tel:` link
    copies the number. Emergency numbers are never dialled. Not yet confirmed live.
  - Call health (More > Call health, as in Teams): the call's sent and received bitrate, round
    trip, packet loss both ways, jitter, whether the media goes through a relay or direct and over
    UDP or TCP, the audio codec, packet length and playout underruns, and the size, frame rate and
    bitrate of your camera, your screen and each incoming video, refreshed every 2 seconds. A
    banner says when the network has been unstable (over 5% loss or a round trip over 500 ms) for
    10 seconds. Every call's log says what happened without names, addresses or keys: each
    request with its latency, each callback, roster change (short ids), phase and SDP negotiation
    (a summary; the full SDP with addresses and keys hidden at debug level), the ICE route and
    timings, media stats every 10 seconds and a summary with the call's worst moment at the end.
    Not yet confirmed live.
- **Settings:** theme: a gallery of eighteen built-in themes (IronTeams Dark and Light, Dusk, Harbor,
  Moss, Sandstone, Ember, Glacier, Graphite, Orchard, Aubergine, Aubergine Night, and the palettes of
  Claude, Claude Night, Linear, GitHub Dark, Notion and Discord), shown as one theme, a light and a dark theme
  that follow the system, or a light and a dark theme on a schedule (switched within a minute of
  each time); your own themes (New custom theme: eight colours, each picked in OKLCH or typed as hex,
  with a live preview of the whole app (pointing at a colour, or focusing its hex box, shows what
  it changes) and a contrast report; Keep my colours; Edit, Copy theme, Rename, Delete; up
  to 50), shared as one line that Import previews before saving, and a chip with a Preview button
  under a message that is such a line; the accent colour (for IronTeams Dark and Light)
  and text size; the code font (code blocks and other fixed-width text) and the interface font,
  picked from the installed fonts and applied at once (colour emoji, bold and Arabic keep working);
  Reset theme in the command palette (Ctrl+Shift+P) or `--reset-theme`; a theme for
  each account (Accounts page) and one for calls and meetings (Appearance page); app language with
  Arabic for the main screens; date and time format and time zone; notifications; devices;
  privacy; files and links (open files in the browser, the desktop app or the IronTeams viewer);
  app permissions; accounts; storage (the active account's media and the total over all accounts,
  with Clear media for the active account only); accessibility; updates (always on).
- **Make it yours:**
  - Settings › Appearance › Look: pick Classic (today's look, unchanged) or Calm (more space, softer
    corners, thin lines instead of shadows, flat messages and a slim header), or open Customize to set
    shape, edges, spacing, motion and Tidy sizes, and the layout: the app bar at the side, on top or as
    icons only, the message box as a bar or a floating card, the chat list width, a tall or slim
    conversation header, chat list rows as lines or cards, and the message style. Every change is
    tried on the real window for 15 seconds with Keep and Revert; save your own looks (up to 50),
    Copy look to share one as a single line, Import it, or Preview a look someone sent in a chat.
    Themes stay separate, so any look works with any theme. Reset look in the command palette or
    `--reset-look` puts Classic back
  - Settings › Chats: a Chat list section with the list's view options (message previews, time
    stamps, chats and channels together, Show Muted section and Show Meeting chats section, which Teams
    keeps in your account, New section, and Send to Teams for sections made on this computer before sections were saved to Teams; with previews off, rows are one line) and Quick
    reactions, six slots for the message hover bar that you can replace or add to (Reset to default
    brings back like, heart, laugh and surprised)
  - Settings › General › Start: open Activity, Chat (the default), Teams, Calendar or where you left off
    when IronTeams starts
  - Customize › Text › Messages (from Settings › Appearance › Look): Bubbles, Flat with a line per
    message like a chat app, or Dense lines (the old Compact) with tighter spacing and a smaller photo;
    pop-out chats follow it. Settings › Appearance › Messages keeps the switches for Show avatars, Show
    time stamps (the time shows again while the pointer is on the message) and Show reactions (the
    reactions stay on the message and you can still react from the hover bar)
  - Settings › Keyboard shortcuts: 27 window shortcuts with their keys; click the keys of a row, press
    the new combination, Esc cancels, Reset puts one back and Reset all shortcuts all of them. A key is
    refused, with the reason, when another shortcut has it, when it is a plain letter or Shift+letter,
    or when it belongs to text editing, the call keys, Find in Settings or the app bar (Ctrl+Shift+1 to 9)
  - Settings › Keyboard shortcuts › Global shortcuts: five keys that work while another app is in
    front, without switching to IronTeams: microphone on or off (Ctrl+Alt+Shift+M), camera on or off
    (O), answer a ringing call with audio only (A), decline it (D) and bring IronTeams up (T); on
    macOS the same keys read Ctrl+Option+Shift. Each press shows a short notice ("Microphone off",
    "No call", "No incoming call"). Answer while you are already in a call does not put that call on
    hold: it brings the window up and says so. Change the keys in the same section: at least two of
    Ctrl, Alt, Shift and Win/Cmd with a letter, a digit or F1 to F12, refused with the reason when
    another global shortcut, a window shortcut of IronTeams or a system key has them, or when another
    app already holds them. Windows and macOS register them without any permission, Linux on X11 grabs
    them. On Wayland the desktop owns the keys (KDE, GNOME 48 and later, through the desktop's global
    shortcuts service): they are off until you turn them on, the desktop asks you to confirm, and the
    keys are changed in the desktop's own settings (the section has a button for that when the desktop
    allows it). With no such service the keys work only while an X11 app is in front, and with no X
    server either the section says so and has no controls. With several account windows open, the
    first one holds the keys and the others say so; a call in another account's window is not reached.
    Saved in `global-shortcuts.json`. Not yet confirmed live on any system
  - the app bar: Settings › Appearance › App bar order moves and hides the built-in entries (Activity,
    Chat, Teams, Calendar, Calls, OneDrive; Chat cannot be hidden), also from a right click on an icon;
    Auto collapse app bar now shows icons only while the window is narrower than 800 px
  - your status message has an Emoji button, a 30 minutes option next to 1 hour, 4 hours, Today and This
    week, and shows "Clears at 14:30" (a message that has expired is hidden)
- **Desktop:** your status follows your calls and goes Away after five idle minutes (also on
  Wayland, where IronTeams watches the compositor's idle notification), and your own status dot
  keeps up with changes made elsewhere while you are away; tray icon
  with unread badge, close to tray, autostart, window state, desktop
  notifications, a local redacted problem report (`ironteams-cli diag`).
- **Out of office:** the profile menu has Schedule out of office (also Settings › General): automatic
  replies on or off, an optional start and end, the reply for people in your organization and the one
  for people outside it, and who outside gets it (no one, your contacts, everyone). While replies run,
  the profile menu says "Out of office until ..." and shows the reply. It is the Outlook mailbox
  setting, so a sign-in without the mailbox settings permission is told to set it in Outlook or Teams
  (someone else's out of office shows as a strip above the message box of your 1:1 chat with them,
  "<Name> is out of office", with the message they left when the presence service sends it)
- **Call settings (beta, not yet tried on a tenant):** Settings › Calls reads and changes your Teams
  call answering rules: ring me or forward my calls (to voicemail, a person or number, your delegates
  or your call group), also ring someone after a delay, where unanswered calls go and after how
  long, your call group and its ring order, your delegates and what they may do, and voicemail (what
  callers hear, the greeting language, a typed greeting or the default one, the out-of-office
  greeting). Recording a greeting stays in Teams.
- **Teams links:** IronTeams registers as the handler of `msteams:` links on Linux (the "Open in app"
  buttons of Teams web pages, Outlook, mail), and `ironteams <link>` takes any Teams link. A meeting
  link opens the pre-join screen, chat, channel, team and message links open that chat, channel or
  message (a `users=` chat link opens the chat with those people, or New chat when there is none), a
  call link opens the chat with the person and offers Call (or Video call) in the chat's banner, never ringing by itself, and apps, tabs and files open in the browser. A running
  IronTeams receives the link and raises its window. https Teams links in a browser still open in
  the browser: a desktop file cannot claim only some hosts
  A Teams link clicked inside a message takes the same route (a chat, channel or message link
  opens in IronTeams, a meeting link the pre-join screen, apps and files the browser). A `mailto:`
  link opens the mail client, a `tel:` link says IronTeams cannot call phone numbers yet and copies
  the number, and a `sip:` link opens the chat with that person (Call is one press away). Nothing is
  registered with the system for `tel:`, `sip:` or `mailto:`
- **Live:** real-time updates over Teams' push channel, automatic reconnect and catch-up.


## Speech to text

IronTeams can turn a voice message into text with one of two engines: OpenAI's Whisper model run by
whisper.cpp on your computer (new in 0.2.0-beta.4, beta), or ElevenLabs' speech-to-text service with
your own ElevenLabs key. The designs are in
[`docs/designs/speech-to-text.md`](docs/designs/speech-to-text.md) and
[`docs/designs/elevenlabs-stt.md`](docs/designs/elevenlabs-stt.md).

- **Whisper: on your computer, on a click.** With Whisper, speech recognition sends no audio or
  transcript over the network, and it uses no CPU or battery until you click Transcribe under a
  voice message. The text appears under the message, labelled as automatic and possibly wrong, with
  a warning where Whisper was unsure.
- **ElevenLabs: with your key, when you choose it (0.2.0-beta.8, beta).** In Settings › Speech to text, save your
  ElevenLabs key (it is kept in the system keyring and checked without sending audio; the page names
  its region, for example "EU data residency") and choose ElevenLabs. Transcribe then sends the voice
  message's audio, other people's messages included, to ElevenLabs under your key, shows the upload
  and labels the text "ElevenLabs transcript". If ElevenLabs refuses or cannot be reached, the
  message says why and Whisper does the work instead when it is installed. A finished transcript
  can be made again with the other engine ("Transcribe again"), which replaces it.
- **One download, in Settings.** Settings › Speech to text checks that the computer can run it, then
  downloads the model once (about 874 MB) and times it, so the page can say how long a message takes
  on this machine. Nothing is downloaded without your click, and Remove deletes the files.
- **Long transcripts.** A transcript longer than five lines is folded under Show more, and a voice
  message with a transcript is drawn wider.
- **Teams' preview.** Where Teams already made a transcript of a voice message, it shows at once,
  labelled as Teams' text; Transcribe replaces it with Whisper's or ElevenLabs' text.
- **AI apps.** The MCP server can hand the same text to an AI app, only for conversations where you
  turned on "Let AI open images, files and voice messages". Since 0.2.14 that switch is on channels
  too (off by default), and the AI can ask for a voice message with no transcript to be transcribed
  (`transcribe_voice`) with the engine chosen in Settings: Whisper on this device, or ElevenLabs,
  which sends the audio to ElevenLabs. The transcript is saved and shows in IronTeams as well.
- **Platforms.** Linux, Windows and macOS (Apple silicon and Intel), on the CPU, or on the GPU where
  that is faster (Vulkan on Linux and Windows, Metal on macOS).
- **Dictation (0.2.0-beta.6, beta).** With Settings › Speech to text › Dictation on, the message box
  gets a dictation button and Ctrl+Shift+S: speak, press it again, and the text goes in at the
  cursor for you to read before you send it. Esc cancels. A panel shows the time, the microphone
  level and the text so far. Arabic, English and mixed speech; at most 5 minutes; no audio is saved.
  With ElevenLabs chosen, dictation only records while you speak; at the stop the recording is sent
  to ElevenLabs once (the panel shows the upload), and Whisper takes over with the reason shown if
  ElevenLabs fails. Dictation works during a call (0.2.15): the call is muted while you dictate
  and unmuted after, only if IronTeams muted it. Not yet confirmed live.
- **Problem report.** The report has a `speech.txt` with the installed files, the speed test and
  counts, and no transcript text.

## Install

You need Rust (via [rustup](https://rustup.rs)) and the development headers for fontconfig,
xkbcommon and D-Bus.

```sh
# Fedora: sudo dnf install fontconfig-devel libxkbcommon-devel dbus-devel
# Debian/Ubuntu: sudo apt install libfontconfig1-dev libxkbcommon-dev libdbus-1-dev pkg-config
git clone https://github.com/MohamedEslam04/teams-in-rust && cd teams-in-rust
./packaging/install.sh      # builds and installs to ~/.local (binary, .desktop file, icon)
```

### Packages

| Format | Where | Notes |
|---|---|---|
| Flatpak | `packaging/flatpak/` | sandboxed: network, Wayland/X11, PipeWire, notifications and the Secret Service only |
| Arch (AUR) | `packaging/aur/PKGBUILD` | the `-git` package, built from the latest commit: `makepkg -si` |
| RPM (Fedora) | `packaging/rpm/ironteams.spec` | builds offline from vendored crates |

Each folder says how to build the package. None of them is published to a repository yet, and
updates come from your package manager. For these Settings › About checks GitHub for the latest
release once per start, shows a banner when there is one, and never downloads anything. That check
cannot be turned off.

Start **IronTeams** from your launcher. On first start it shows a code: open the link, enter the code
and sign in with your work account. For a personal Microsoft account (Teams free), add it in
Settings › Accounts and sign in in the browser instead.

### Windows, macOS and the AppImage

Tagged releases (`v*`, `.github/workflows/release.yml`) build a Linux AppImage, next to the
tarball, RPM and Flatpak. A Windows `Setup.exe` (a per-user install, no administrator needed) and a
portable zip, and a macOS `.pkg` for Apple Silicon and for Intel, are added to the same release
afterwards (`.github/workflows/release-add.yml`), so a release may have them a little later than
the Linux files, or not at all. To build yourself:
`cargo build --release -p ironteams` with Rust and CMake (Windows: the MSVC build tools; macOS:
the Xcode command line tools). The installers are not signed yet: Windows SmartScreen asks once
("More info › Run anyway"), and on macOS the `.pkg` opens with right click › Open.

### Updates

Copies installed from `Setup.exe`, the `.pkg` or the AppImage update themselves
([Velopack](https://velopack.io)):

- About 45 seconds after the start, then every hour, IronTeams looks at the GitHub releases for a
  newer version (one releases list and one feed request); also when the computer wakes up or the
  connection comes back, at most once every 10 minutes. The feed is only read over HTTPS from
  github.com.
- A newer version is downloaded at once in the background, always the full package (a delta of
  0.2.25 was 88 of its 93 MB). IronTeams downloads it itself: the top bar shows it on every page
  ("Updating 45% · 40 MB of 88 MB · 1.2 MB/s") and Settings › About › Updates has the bar with the
  time left. With no bytes for 10 seconds it says "Waiting for the network…" and waits: a slow
  link is never given up on, and a stopped download goes on from where it stopped (HTTP Range),
  also after a restart. The size and SHA-256 are checked against the feed (a damaged download is
  deleted and fetched again) before Velopack takes the package.
- Nothing is installed while you work: once downloaded the top bar shows **Restart to update**; if
  you don't click it, the update is installed when you quit, or (since 0.2.23) at the next start,
  so a copy that lives in the tray or is shut down with the computer still updates. A newer release
  found meanwhile replaces the waiting one. The first start of the new version says "Updated to
  IronTeams X" with a **What's new** link.
- An automatic check or download that fails is only logged, and the next check tries again (15
  minutes after a download that had no connection for a long while, going on from the bytes
  kept). A **Check now** that fails says why, with **Try again**; after 3 failed automatic checks in
  a row Settings › About › Updates says so too.
- Before a new version first opens its data, the message caches and settings are copied to
  `backup-<old version>` in the data folder (the last two are kept).
- If a new version fails to start three times in a row, automatic updates pause and a banner
  offers to go back to the version before (downloaded only when you click). The version you went
  back from is not downloaded again; the next newer release is. A normal quit never counts as a
  failed start.
- Updates cannot be turned off: a self-updating copy always downloads new versions and installs
  them when you restart, quit or start the app. Settings › About › Updates has **Get beta updates** (off) and
  **Check now**.

Copies from the tarball, RPM, Flatpak, AUR or `cargo` never replace themselves. The first
Velopack release has to be installed by hand once (also by users of an older MSI or `.dmg`);
every release after it arrives on its own.

Before tagging, add the version's section to `CHANGELOG.md` (`## X.Y.Z - date`, one plain line on what the
release is about, then bullets of what a user notices): the release notes are taken from it
(`scripts/release-notes.sh`), and a tag without a section gets only the install note.

To ship a release: `git tag vX.Y.Z && git push --tags`. The release workflow runs fmt, clippy and
every test on Linux, builds the Linux packages, starts the packaged AppImage with
`--self-check --packaged`, and only then publishes the release: the Linux build (120 minutes
allowed) and the packages must both succeed, so a build that times out stops the release. To add Windows or macOS to it:
`gh workflow run release-add.yml -f tag=vX.Y.Z -f platform=windows` (or `platform=macos`). That
runs every test on that system, builds and smoke-tests its packages from the tag's commit, and
only then uploads that system's files to the existing release; it never creates a release or
replaces a file. Until then, installed Windows and macOS copies simply see no update (Velopack
skips releases without their feed). Setting the repository variable `RELEASE_ADD_PLATFORMS` to
`windows macos` makes every tag add both right after the Linux release. A tag like
`vX.Y.Z-beta.1` is published as a GitHub pre-release: only copies with **Get beta updates** on
take it, so try a beta on your own machine first, then tag the stable version.

Signing is optional in the workflow: it signs when the repository has the secrets listed at the
top of `release.yml` (used by `release-add.yml`), and warns otherwise. Free Windows signing for open-source projects:
[SignPath Foundation](https://signpath.org). macOS notarization needs an Apple Developer ID.

## Platforms

CI (`ci.yml`) runs clippy and the whole test suite on Linux on every push. Windows (x86_64) and
macOS (Apple Silicon and Intel) run the whole test suite on a manual CI run, and before
`release-add.yml` adds that system to a release. The runners have no screen, camera or
microphone, so what needs one is only checked to build there. Daily use is on Linux (KDE Plasma, Wayland); nothing
has been tried on real Windows or macOS hardware yet.

| | Linux | Windows | macOS |
|---|---|---|---|
| Chat, channels, calendar, files, search, settings | works | builds, tests pass | builds, tests pass |
| Sign-in token storage | Secret Service (KWallet, GNOME Keyring) | Credential Manager | login Keychain |
| Desktop notifications | works (actions, markup) | toasts with buttons | banners, no buttons |
| Tray icon with unread badge | StatusNotifierItem + launcher badge | Slint tray icon, compile-only | Slint menu-bar icon, compile-only |
| Start at login | XDG autostart | Run key | LaunchAgent |
| Spell check | system Hunspell | bundled en_US and ar | bundled en_US and ar, `~/Library/Spelling` |
| Voice messages: record, play | works | compile-only (cpal/WASAPI) | compile-only (cpal/CoreAudio) |
| Voice messages: encode | ffmpeg (a one-click download when it is missing) | Media Foundation (tested in CI), else ffmpeg | AudioToolbox (tested in CI) |
| Voice messages: transcripts | on a click, Whisper on the CPU or a Vulkan GPU, or ElevenLabs with your key (beta) | on a click, Whisper on the CPU or a Vulkan GPU, or ElevenLabs with your key (beta) | on a click, Whisper on the CPU or Metal, or ElevenLabs with your key (beta) |
| Call audio | works | compile-only | compile-only |
| Include computer sound (sharing) | sound server monitor through `parec` | not yet (the row is hidden) | not yet (the row is hidden) |
| Camera | Camera portal / V4L2 through GStreamer | compile-only: GStreamer `mfvideosrc`, needs the GStreamer runtime | compile-only: GStreamer `avfvideosrc`, needs the GStreamer runtime |
| Screen sharing | ScreenCast portal through GStreamer | any screen or window from Windows' own share picker (with previews), read in-process (Windows Graphics Capture), nothing to install; without that picker, the app's own list with pictures (frames tested in CI, not yet on real hardware) | compile-only: main screen via `avfvideosrc`, no picker, needs GStreamer |
| Remote control of a share | RemoteDesktop portal | not yet (the call window says so) | not yet (the call window says so) |
| Video clips | ffmpeg (a one-click download when it is missing) | needs ffmpeg installed | needs ffmpeg installed |
| Web apps (web host) | Chromium-family browser | Edge or Chrome, compile-only | Chrome, Edge, Brave… in `/Applications`, compile-only |
| Screen-locked presence (Away) | `org.freedesktop.ScreenSaver` | not detected | not detected |

The AAC encoder: IronTeams is GPL-3.0-or-later and must not link fdk-aac, so Linux runs
`ffmpeg`, while Windows and macOS use the encoder that comes with the system (Media Foundation is
loaded at run time, so Windows N editions without the Media Feature Pack still start, and fall
back to ffmpeg). On Linux, when no ffmpeg can be run (the AppImage, the tar.gz and the Flatpak
ship none), recording a voice message or a video clip shows a banner with a
"Download ffmpeg (about 41 MB)" button (19 MB on ARM): it fetches a pinned static build (ffmpeg
6.0.1 from [johnvansickle.com](https://johnvansickle.com/ffmpeg/), GPL-3.0) for x86_64 or
aarch64, checks its SHA-256, keeps only the `ffmpeg` program in `tools/ffmpeg-6.0.1/` of the data
folder and runs it once before using it. Nothing is downloaded without the click. ffmpeg is looked
up in this order: `IRONTEAMS_FFMPEG`, a copy beside the executable, the downloaded one, then
`ffmpeg` on `PATH`. GStreamer is not bundled: install the runtime from
[gstreamer.freedesktop.org](https://gstreamer.freedesktop.org/download/) for the camera on Windows
and macOS and for screen sharing on macOS (`IRONTEAMS_GST_LAUNCH` points at another
`gst-launch-1.0`). Screen sharing on Windows needs no GStreamer: Windows' own share picker (with a
preview of every screen and window) chooses, and IronTeams reads the choice itself (Windows Graphics
Capture). On Windows without that picker, IronTeams shows its own list with pictures; an installed
GStreamer is only tried when nothing else can read a screen.

### Environment variables

| Variable | Effect |
|---|---|
| `IRONTEAMS_REMOTE_CONTROL=0` | Turn off remote control of a shared screen ("Give control" / "Request control"). It is on by default and always asks the presenter (Allow / Deny) and the desktop's own input consent first |
| `IRONTEAMS_RENDERER=femtovg` | GPU renderer instead of the default software renderer (uses more memory); beats the choice in Settings > General > Performance, see `docs/perf.md` |
| `IRONTEAMS_X11=0` | Linux, Wayland session only: keep the window on Wayland. By default IronTeams runs its window on X11 (XWayland) there, because winit 0.30 gets no drag-and-drop events on Wayland, so a dragged file shows a "not allowed" cursor and never drops. The only cost of X11 is a softer picture on a fractional-scale display. Nothing needs to be set for files to drop. Without a `DISPLAY` (no XWayland) the window stays on Wayland and the log says so |
| `IRONTEAMS_LOG=ironteams=debug,teams_proto=info` | More detail in the log (`logs/` in the data folder; also printed to the terminal). The default is `ironteams=info,calling=info`, warnings from the rest, with WebRTC's duplicate-packet warnings left out. Tokens are never logged |
| `IRONTEAMS_DEMO=1` | Offline demo with sample data: no account, no network |
| `IRONTEAMS_HOME=<dir>` | Keep config, cache and data under `<dir>` |
| `IRONTEAMS_SIGN_IN=browser` | Sign in with the browser instead of a device code whenever IronTeams has to sign in from scratch (first sign-in, a new account, a session your organization ended). Without it the device code comes first and the browser is offered on the code screen and when a policy refuses the code |
| `IRONTEAMS_BROWSER=<path>` | An override only: the Chromium-family browser Teams apps open in. You never need it: IronTeams finds Chrome, Edge, Chromium, Brave or Vivaldi itself (also Flatpak, snap and `/opt` installs), and when none is found it asks you in the app to choose one (kept for next time) or get Chrome. Order: this variable, the browser you chose, then detection |
| `IRONTEAMS_VIDEO_SUBSCRIBE=static` | In meetings, ask for video the older way (the latest speakers at one size) instead of by tile role |
| `IRONTEAMS_P2P_DATA=0` | Decline the data line of a 1:1 call that a Teams desktop user places to you, as before 0.4.4. By default IronTeams answers it (an experiment to get that caller's screen share to arrive) |
| `IRONTEAMS_FFMPEG=<path>` | Run this ffmpeg for voice messages and video clips instead of looking for one. Only an override: on Linux the app offers to download ffmpeg when none is found |

The old `KELMA_*` names still work when the `IRONTEAMS_*` one is not set. On the first start after the
rename, the old `kelma` config, data and cache folders are moved to `ironteams`, and a saved sign-in
under the old keyring name is moved to the new one when it is first read, so you stay signed in.

### Command line

| Flag | Effect |
|---|---|
| `--account label[@tenant]` | Start on that account, or on an organization of it, and keep it as the active one. An unknown label falls back to the saved choice |
| `--hidden` | Start in the tray without showing the window |
| `--reset-theme` | Put the theme back to the default (IronTeams Light and Dark following the system), drop the active account's own theme, the call theme and the fonts, then start as usual. Custom themes stay |
| `--reset-look` | Put the look back to Classic with no changes, then start as usual. Your saved looks and the theme stay |
| `--report-problem` | Write the local problem report (see below) |
| `<link>` | A `msteams:` or `https://teams.microsoft.com/...` link (also `teams.cloud.microsoft`, `teams.live.com`) to open in IronTeams; `xdg-open` passes `msteams:` links this way |

Switching accounts and Settings › Restart use these flags to start IronTeams again. A second launch
of the same data folder (`IRONTEAMS_HOME` or the default) hands over to the running instance and
raises its window. The window's position is restored on every system except Wayland, where
a client cannot read or set it, so only the size and the maximized state come back there.

Media, notification pictures, opened OneDrive files and voicemail are cached per account in
`cache/accounts/<account>/` of the cache folder. The first start after upgrading moves the shared
folders into the active account's folder (nothing is deleted); the 500 MB budget is shared and
evicts the oldest files across all accounts; removing an account deletes only its own folders.

### Report a problem

IronTeams sends crash reports unless you turn them off in Settings > Privacy. They hold no message
text, no names and no account identifiers; problem reports go only after you turn them on (see
[docs/privacy.md](docs/privacy.md)). If something breaks, write a local bundle and attach it to an
issue yourself after reading it:

```sh
ironteams --report-problem              # also in the launcher's right-click menu
ironteams-cli diag                      # the same bundle from the terminal; --log FILE adds another log
```

The `.tar.gz` goes to your Downloads folder (`--out PATH` changes that). It holds the IronTeams
version, OS and desktop facts, the non-secret config and the logs (the app keeps its own in the data folder). Tokens, cookies,
e-mail addresses, MRIs, conversation ids, GUIDs (tenant ids included), tenant domains and
user names are replaced by placeholders. The keyring and the message cache are never read. A `speech.txt`
entry (from the desktop app) lists the speech-to-text files, the speed test and transcript counts, never
transcript text.

## Memory

Measured from `/proc/<pid>/smaps_rollup` (PSS, which counts shared memory only once, plus
swapped-out pages where noted), release build, KDE Plasma on Wayland, Fedora 44:

| Client | Memory |
|---|---|
| Teams PWA in a Chromium browser | ~1100 MB |
| Pidgin + purple-teams | ~147 MB |
| **IronTeams**, real work account, chat with images open | **~62 MB** (PSS 8 + swapped 54) |
| **IronTeams**, real work account, 10 min idle, chat list only | **~29 MB** PSS (swap not counted) |
| IronTeams demo mode | 39 MB |

IronTeams keeps the conversation list and messages in an SQLite cache. Only the visible part of the
message list exists in memory (virtualized list), and images are downscaled when they are decoded.

## Development

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
IRONTEAMS_DEMO=1 cargo run -p ironteams
cargo run -p ironteams-cli -- login | chats | teams | read <id> | send <id> <text> | tail
```

| Crate | Role |
|---|---|
| `crates/teams-proto` | Protocol: auth broker, chat service, channels and teams, search, activity, cards, real-time |
| `crates/render` | Teams HTML to a rich-text model and back, with per-paragraph text direction |
| `crates/store` | SQLite cache, drafts, outbox and saved messages |
| `crates/session` | Keyring, accounts and config persistence |
| `crates/ironteams` | The desktop app (Slint UI and engine) |
| `crates/ironteams-cli` | Command-line client for protocol work |
| `crates/calendar` | Outlook calendar over Microsoft Graph (and the Teams free calendar from the Teams middle tier) |
| `crates/onedrive` | OneDrive and SharePoint files |
| `crates/apps` | App bar, installed apps, the Store, bots and message extensions |
| `crates/calling` | Native calling: signalling, push, WebRTC media, audio |
| `crates/webhost` | Chromium `--app` window over CDP with a TeamsJS host shim |
| `crates/preview` | PDF pages to images, Office files to PDF, spreadsheets and CSV to grids, JSON and text |
| `crates/tray` | Tray icon, unread badge, autostart |
| `crates/appearance` | Theme, accent, font scale and accessibility preferences |
| `crates/devices` | Audio devices and cameras for settings |
| `crates/hotkeys` | Global shortcuts: Windows, macOS and X11 key grabs and the Wayland GlobalShortcuts portal |
| `crates/diag` | Redaction and the local problem report |
| `crates/emoji` | Emoji table, search, shortcodes and skin tones |
| `crates/mcp` | Per-conversation AI access control and the MCP server |

[`docs/protocol.md`](docs/protocol.md) documents every endpoint and what has been verified.
[`docs/mcp.md`](docs/mcp.md) explains `ironteams --mcp-serve`, an MCP server that lets Claude Code or Claude
Desktop read the chats you share with it and draft replies you approve. Every conversation starts blocked.
After 0.4.7 a chat (not a channel) can also be set to "Can read and reply by itself": the AI may then
answer a recent question there without asking you, from a source it names, at most 6 times an hour;
when in doubt it leaves the text for you instead. Off everywhere until you turn it on, and not yet
confirmed live.
Since 0.2.18 an AI app is set up from the app itself, with no terminal: Settings › Privacy › AI apps (or
a chat's AI chip) says whether one is connected and when it was last used, and gives numbered steps
with a button that sets up the Claude app (Claude Desktop) or Claude Code; a shared chat's chip says
"No AI app set up" while none is. The AI can open any file of a shared message (screenshots sent as
files, PDFs, documents, sheets, text) and MP4 or MOV videos, as pictures of evenly spaced moments
and, on request, a transcript of their sound; and a drafted message can carry files from the computer
(pictures shown in the message, any other file after it), listed in the preview you approve.
Since 0.2.19 a drafted message can @mention people (by the person ids `read_chat` and `find_people`
give; in a chat only its members) and, in a channel, the whole channel: they become real mentions
that Teams notifies, and the preview names who is notified. Since 0.2.20 a person can also be
named by name (a chat's member, or someone who wrote in the channel lately), and after IronTeams
updates, the MCP server still running in an AI app says so in every draft and list, so you know to
start a new AI app session. Since 0.2.21 the server asks the AI app to draft the way you write in
that conversation: English where you write English, Egyptian Arabic with English tech terms where
you write Arabic, ticket ids and links on a line of their own, short like a chat reply. Two drafts
made at the same moment no longer share a message id (official Teams showed only one of them).
Since 0.2.22 a draft's text is Markdown, sent like the message box sends it: `[AGH-12326](https://...)`
puts the link on the ticket id (the preview lists where each linked word goes), plus lists, code,
quotes and tables. The AI app can also draft fixes to your own messages (`draft_edit_message`, with
pictures), delete them and bring them back, take a reaction off, forward, pin, save and mark unread
a message, send as Important or Urgent, and schedule a chat message (`send_at`, `list_scheduled`,
`draft_cancel_scheduled`); every one waits for your approval like any draft. A mostly Arabic line
that starts with an English word or a mention is now sent right to left, so Teams keeps it in order.
After 0.3.0 two tools were added for the chats you shared: `my_day` lists what you did since a time
(24 hours by default): the messages you sent, the messages you received (in full only in 1:1 chats,
a count elsewhere), the meetings you attended and the calls you made or got, so an AI app can write
your standup; a call or meeting is listed only when its chat is shared. `waiting_on_me` gives the
same list as the "Waiting on me" chip for the shared chats, without what you marked Done in
IronTeams. Neither is confirmed live yet.
The same server can follow chats and channels live: `watch_conversation`, `unwatch_conversation` and
`list_watches` push new messages into a Claude Code session through channels, which needs Claude Code
started with `claude --dangerously-load-development-channels server:ironteams`. Not yet confirmed live
with a real Claude Code session.
The ADRs in [`docs/adr/`](docs/adr/) explain the toolkit, the web host and the composer choices.

Parallel builds on a small machine: run cargo through `flock /tmp/ironteams-build.lock cargo …` so only one
build compiles the large `ironteams` crate at a time. GitHub CI runs fmt, clippy and the whole test
suite on Linux on every push to `dev`, `feat/**` and `fix/**` and on pull requests.

UI colours: every colour on screen comes from region tokens (`Theme.content`, `Theme.nav`, `Theme.call`;
`ui/tokens/`), and `scripts/check-ui-layers.sh` refuses colour literals elsewhere. A pull request that touches
the UI is drawn with its base in CI (`ui-compare.yml`) and the pictures are compared pixel by pixel; a
deliberate change needs the `visual-change` label. The theme model (tokens, OKLCH derivation, `themes.json`)
is in `crates/appearance`.
The same script counts the `px` and font-weight literals in `ui/` (radius, text size, weight, padding,
spacing, shadow) and fails a pull request that has more of any kind in a file than the merge base with
`origin/dev`; use a size role of `Theme` (for now the four text roles) instead. CI also fails when the
generated UI code grows more than 5% over its recorded size. Both are explained in
[`crates/ironteams/ui/README.md`](crates/ironteams/ui/README.md); `scripts/test-check-ui-layers.sh` is the
check's own test. None of this changes how IronTeams looks.

Translations: interface strings are wrapped in `@tr()` and compiled in from
`crates/ironteams/translations/<lang>/LC_MESSAGES/ironteams.po`.

## Disclaimer

IronTeams talks to the same internal endpoints the Teams web client uses. They are undocumented and
Microsoft can change them at any time, which would break IronTeams. Your organization's policies may
not allow third-party clients, so check with your IT team before you use IronTeams with a work account.
A personal account signs in with the client id of Microsoft's own Teams free web app, which is not a
documented integration: Microsoft can block it, and a personal account it flags loses mail, OneDrive
and Xbox too, so sign in once by hand and never script it.
Use it at your own risk.

Organizations often block the device-code sign-in on purpose, because a device code can be phished.
"Sign in with the browser" signs in the way Teams in a browser does: on Microsoft's own sign-in page,
with the Teams web client's identity, in a real Chromium browser. It does not get around a policy that
also refuses Teams in a browser, but your administrator may still see it as going around their choice,
and it may go against Microsoft's terms. Ask your IT team before you use it.

On first run IronTeams downloads Microsoft Teams' notification and ringtone sounds from Microsoft's CDN
(the files Teams web plays). They are not part of IronTeams and not shipped with it; turn this off in
Settings › Notifications › "Download Teams' original sounds", and IronTeams plays its own sounds instead.

In the same way, the Video effects panel downloads Microsoft Teams' background pictures (the ones the Teams web
app offers) from Microsoft's CDN into IronTeams' data folder (`backgrounds/teams/`): the small previews after
sign-in, and a full picture when you choose it. They are not part of IronTeams and not shipped with it. The
panel's other backgrounds are drawn by IronTeams itself.

## Credits

- Protocol knowledge from [purple-teams](https://github.com/EionRobb/purple-teams) by Eion Robb (GPL-3.0).
- Protocol knowledge, and some adapted code, from [rusty-teams](https://github.com/danieldaeschle/rusty-teams) by Daniel Däschle (MIT). The MIT notice is in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Notifications from organizations that are not open follow its ADR 0017 (guest orgs, switch by restart).
- Color emoji: [Twemoji](https://github.com/mozilla/twemoji-colr) (CC-BY 4.0). See `crates/ironteams/ui/fonts/README.md`.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).

Docs synced to commit d617a676 ("Merge pull request #437: stop tracking internal plans, designs and notes", 2026-12-22)
