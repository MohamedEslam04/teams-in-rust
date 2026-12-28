# Changelog

What each IronTeams version added, newest first. The Highlights below are the capabilities that
set the app apart or matter most; the version list after them has everything else.

"(standout)" marks a distinctive or important capability. "(not yet confirmed live)" means the
feature shipped but nobody has checked it on a real account yet.

Notes on the numbering: the 0.2.0 betas are rolled into 0.2.0. Version 0.4.5 was never published;
its work is in 0.4.6. There was never a 0.2.28; that work is in 0.3.0. The notes of each GitHub
release are this file's section for that version.

## Highlights

**A native Teams client**
- A lightweight Teams client written in Rust, using a fraction of the memory of the web app (0.1.0).
- Voice, video, screen share and meetings run inside the app, with no browser (0.1.0).
- Opens from saved chats when Teams cannot be reached, then reconnects (0.1.2).
- Sign in with a work account or a Teams free account (0.2.4), and switch between accounts from the profile menu (0.1.10).

**Calls and meetings**
- A small call window floats above your other apps and follows you across virtual desktops and monitors (0.2.25, rebuilt in 0.4.7).
- A dropped call or meeting is joined again by itself, and calls work on networks that only allow HTTPS or need a proxy (0.2.27).
- A meeting stage with a filmstrip and full screen (0.1.10), and Teams-style camera effects and backgrounds (0.1.7).
- Global shortcuts for mute, camera, answer, decline and raise hand, from any app (0.3.1).

**Look and language**
- The Look section: change the app's look and layout, with a 15-second Keep or Revert trial so a bad choice undoes itself (0.4.0).
- Share a look as one short line and import someone else's (0.4.0). Theme gallery and custom themes (0.1.12), 18 built-in themes (0.4.2).
- Arabic: each line of a message keeps its own direction (0.1.9), and the whole window mirrors for right-to-left (0.4.0).

**Catching up and your status**
- Waiting on me: one list of the chats that wait for your reply, following your working hours (0.3.1).
- A compact chat list, and Catch up that jumps to a chat without telling the sender you read it (0.3.0).
- While you are not Available, reading a chat does not send Seen (0.2.23).
- Prayer times: your status goes to Be right back at each prayer and returns by itself (0.4.6).
- A hand-set Be right back or Appear away goes back to automatic when you send a message or take a call (0.4.6).
- Presence dots and profile pictures that stay fresh by themselves (0.4.6).
- Ticket ids in messages become links to the issue (0.3.1), and a link shows where it really goes (0.3.0).
- Split view and an Unreads view (0.1.12).

**Work inside the app**
- Create and manage channel workflows, with the same steps as Teams web (0.2.9, creation in 0.2.15).
- Open PDF, Office files, sheets, CSV, JSON, pictures and text without leaving the chat (0.2.15).
- Voice messages transcribed on your computer, and dictation into the message box (0.2.0).

**AI assistants**
- You choose, per chat, meeting and channel, what an AI assistant may read (0.2.0).
- AI assistants can open images, transcribe voice messages (0.2.14), follow a chat live (0.2.15), and read the transcript of a recorded meeting (0.3.0).
- AI assistants draft messages in your tone and language, and you approve each one before it is sent (0.2.21).
- Connect an AI assistant from the app with one click (0.2.18).

**The app itself**
- Updates download inside the app with a progress bar and resume after a lost connection (0.2.26).
- Crashes and freezes are reported with a notice and a Settings page, so they get fixed (0.2.17).

## 0.4.9 - 2026-12-28
A message with a picture is readable again.
- A message with a small picture or a video clip is no longer squeezed to the picture's width: the words use the usual bubble width. (not yet confirmed live)
- The version IronTeams reports to Teams is raised to the current one of teams.live.com.
- A crash report names the public library and file the crash happened in, so it can be found and fixed.

## 0.4.8 - 2026-12-23
Names in chats are right at once: a renamed chat, and who was added or left.
- A chat, meeting chat, channel or team that someone renames changes its name within seconds, in the list and in the open header, without a restart. (not yet confirmed live)
- The line in the chat says who did what: "Ahmed added Sara and Omar", "Sara left the chat", "Sara joined", instead of "A member was added to the chat". Older messages show it too. (not yet confirmed live)
- The line of a renamed group chat shows the new name. (not yet confirmed live)

## 0.4.7 - 2026-12-22
The call window that floats above other apps was rebuilt: it follows you wherever you work.
- It looks like the small call inside IronTeams: the same header, pictures and buttons, plus Hide. (standout)
- It shows as soon as you leave IronTeams for another app, not only when you minimize it, and closes when you come back.
- Drag it to any monitor; it opens there the next time.
- It stays above other apps and on every virtual desktop. Tried on KDE; on Sway, Hyprland, GNOME and other Linux desktops, and on Windows and macOS, it is not yet confirmed live. In the Flatpak on KDE, Sway or Hyprland it stays on one desktop.

## 0.4.6 - 2026-12-21
Your status now follows your day: prayer times, automatic return from "Be right back", and presence and pictures that stay fresh. This release also carries the 0.4.5 work, which was never published.
- Prayer times: pick your city in Settings and, at each prayer, your status goes to "Be right back" for a short while, then returns by itself. It is off by default and skips a prayer while you are in a call or meeting. (standout) (not yet confirmed live)
- Your status goes back to automatic when you act: if you set "Be right back" or "Appear away" by hand and then send a message, reply, take a call or join a meeting, the status no longer lies. A hint shows while you type, and an Undo shows after. (not yet confirmed live)
- The green, red and yellow presence dots on people's pictures now update within seconds instead of up to a minute. (not yet confirmed live)
- A colleague's profile picture is checked again every so often, so a new picture shows within minutes. (not yet confirmed live)
- Fixes: some tests that failed now and then on Windows and macOS are steadier, so those builds are more reliable.

## 0.4.4 - 2026-12-21
This release works on screen sharing in calls.
- Screen share in a call you place: the other person's share now shows within seconds, not after a long delay. (not yet confirmed live)
- Calls started by someone on the Teams desktop app: IronTeams now answers the extra video data line that app sends, as an experiment to make their screen share arrive. It can be switched off with a setting. (not yet confirmed live)

## 0.4.3 - 2026-12-21
A small fix for scheduled messages.
- Fixes: a long scheduled message now shows only its first lines in the chat, so you can still scroll the chat above it. Edit still shows all of it.

## 0.4.2 - 2026-12-21
New built-in themes, plus better sync with your other apps.
- Six new built-in themes: Claude, Claude Night, Linear, GitHub Dark, Notion and Discord, so there are 18 theme tiles to pick from.
- Changes made elsewhere show up in the app: edits and pins done on another device appear without a restart, and so do messages you schedule from an AI app.
- Opening a chat reads your scheduled messages again, so the list stays current during a long session.
- Showing the window after it has been hidden for a while refreshes the chat list.
- Fixes: the Appearance page fits its 18 tiles; release builds are much faster to produce.

## 0.4.1 - 2026-12-20
A repair release. 0.4.0 went out incomplete, and this one is the complete build of the same work.
- Same features as 0.4.0, now with every download file attached.
- Fixes: the release process no longer publishes a version when its main build did not finish.

## 0.4.0 - 2026-12-19
The Look release: change how IronTeams looks and is laid out, and share it with others.
- A new Look section in Settings with a 15-second Keep or Revert trial, so a bad choice undoes itself. (standout)
- Customize sheet: choose the app bar side or top, list width and header, rows as lines or cards, a floating message box, and the message style (bubbles, flat or dense lines). (standout)
- A new Calm look, with more space and softer corners, next to the classic one.
- Share a look: copy it as a short line, import someone else's, and see a look chip in chat.
- Arabic now mirrors the whole window: rail, top bar, dividers, Settings and quick views.
- Reset look from the command palette, or start the app with the reset option if a look goes wrong.
- Settings search finds the Look, and text sizes, corners, spacing and lines across almost every screen now follow the chosen look.
- Fixes: arrows point the right way, pages no longer run past their edges, calendar toolbar spacing, header tabs under roomier looks, high contrast always keeps the classic look, updated Teams version string.

## 0.3.1 - 2026-12-18
Help with catching up: a list of chats waiting for your reply, ticket links, and global shortcuts.
- Waiting on me: a chip next to Catch up lists the chats that wait for your reply, with Reply and Done. It follows your working hours. (standout) (not yet confirmed live)
- Ticket links: ticket ids in messages (like ABC-123) become links to the issue, learned from links in your own organization, and your sent ids go out as links. (not yet confirmed live)
- Global shortcuts for the microphone, camera, answering, declining and raising your hand, working even when IronTeams is in the background. Off by default on Wayland. (not yet confirmed live)
- AI apps get a "my day" summary for a daily standup, and can list the chats waiting for you.
- Fixes: a link's address shows again after you scroll; a chat chosen from top search leaves Settings; shorter AI tool output.

## 0.3.0 - 2026-12-17
A big release: a UI overhaul, keyboard and screen reader support, better sync with your phone, and call fixes.
- Right-click menus that fit what you click: a message, one link or one picture each has its own menu, usable from the keyboard. (not yet confirmed live)
- See where a link goes: the site shows after a link whose words are not its address, look-alike links warn you, and hovering shows the full address.
- Compact chat list rows (about twice as many chats on screen), and Catch up can scroll the list to a chat without opening it, so the other person does not see Seen. (standout)
- In step with your other Teams apps: chat sections you change on the phone count, and Mark all as read in Activity moves the read position in Teams too.
- Keyboard and reading: tooltips and focus rings, J and K to move through messages, every dialog closes with Esc, a deleted message offers Undo, and the light themes are readable everywhere. More screens are in Arabic.
- Calls from the keyboard: Ctrl+Shift+S answers with audio, Ctrl+Shift+A with video, Ctrl+Shift+D declines.
- AI apps can read the transcript of a recorded meeting in a shared chat, and are told when a recording exists. (standout)
- Call fixes: Join works on a call still running in a 1:1 or group chat, Decline stops the ringing when Teams refuses the usual way, calls connect faster on computers with Docker or virtual networks, and the small call window opens when you minimize the app.
- Calendar: Esc and plain keys, an empty state and clickable cells.
- Known problem: a screen share still does not show in a 1:1 call that the other person placed from the Teams desktop app.
- Fixes: the unused Message density setting is gone, and a Find result above the scrolled Settings page scrolls into view.

## 0.2.27 - 2026-12-16
A large call-reliability release: shares, rings, camera and video, and calls on difficult networks.
- Screen shares from a person who placed a 1:1 call now show up. Your own share and video recover faster after lost packets and follow the size and speed the other side asks for.
- Outgoing calls keep ringing until the other person has really joined. A declined call, or one answered on another device, says so.
- A dropped call or meeting is joined again by itself, and waiting in a lobby no longer ends it. The call also says when nobody else is left. (standout)
- Calls work with Teams free accounts and across several signed-in account windows.
- Calls also connect on networks that only allow HTTPS or need a proxy, including IPv6 networks.
- Camera: the picture keeps its shape, and a camera that is busy, not allowed or unplugged says so. No camera picture is sent while a call is on hold.
- Closing a window you are sharing stops the share and tells you.
- Fixes: calls moved to another device are named as such, a bare "forbidden" answer on a phone-number call no longer blocks later calls.

## 0.2.26 - 2026-12-16
Faster, clearer app updates.
- The update check takes about a second instead of up to half a minute, and repeats every hour, after sleep, and when the network comes back.
- Updates download inside the app with a progress bar showing percent, size and speed. They resume after a dropped connection and are checked before install.
- Opening a newly installed version while an older one is running replaces the older one. During a call, the older one stays and says a newer version is waiting.

## 0.2.25 - 2026-12-15
Calls get a floating window, and 1:1 calls with Teams desktop users get sturdier.
- A small call window stays above other apps while IronTeams is minimized or in the tray. It shows the speaker or the shared screen, the call time, and Mute, Camera, Leave and Back to call. It can be turned off in Settings. (standout)
- A share from a Teams desktop user in a 1:1 call now arrives. Your own share reaches them when they placed the call.
- Calls connect on networks where they failed at once before, and a 1:1 call that loses its network tries to reconnect for up to a minute.
- Incoming video is no longer drawn while the window is hidden, which saves CPU.

## 0.2.24 - 2026-12-14
Small call fixes.
- A screen share from the Teams desktop app in a 1:1 call is now answered the way Teams web does, and the presenter is named.
- Live captions no longer show a sentence twice; each line is replaced as it is refined.
- Fixes: test fixes for macOS.

## 0.2.23 - 2026-12-13
A reliability release, plus two privacy and quality additions.
- While your status is not Available, reading a chat no longer tells others you read it. The read is sent when you are Available again. A setting turns this off. (standout)
- Voice messages, dictation and video clips get the same noise suppression as calls.
- Sends are never posted twice and back off when Teams refuses them. One stuck message no longer blocks other chats.
- A lost session asks you to sign in instead of failing quietly. A damaged settings file or chat database is set aside and the app starts.
- Calls and the live connection recover from errors and sleep. Leaving a call is no longer held up while it connects.
- A downloaded update is applied at the next start, and update checks continue while one is ready.
- Fixes: saves and window writes no longer freeze the interface, chat lists past 300 chats, reads reach Teams after errors, a microphone that stops while recording says so, "Accept with video" no longer carries into a later call.

## 0.2.22 - 2026-12-10
More ways for an AI assistant to help with your messages, and better Arabic sending.
- AI assistants can draft important and urgent messages and scheduled messages, and drafts take the same formatting as the message box.
- AI assistants can draft edits to your recent messages, deletes, restores, forwards, pins, saves, "mark unread", and removing a reaction.
- A line that is mostly Arabic but starts with an English word is now sent right to left.
- Fixes: Windows release packaging.

## 0.2.21 - 2026-12-10
AI-drafted messages sound more like you.
- Drafts written by an AI assistant follow the tone and language you use in each conversation, including Egyptian Arabic with English tech terms.
- Fixes: drafts made at the same moment no longer clash, the Windows program file now carries the app icon and name.

## 0.2.20 - 2026-12-09
Mentions by name for AI drafts.
- An AI assistant can mention people by name in a drafted message, and it tells you when IronTeams was updated while the connection was running.

## 0.2.19 - 2026-12-09
Mentions and web addresses.
- An AI assistant can @mention people in a drafted message, and the preview shows who will be notified.
- Typed web addresses are sent exactly as Teams web sends them.

## 0.2.18 - 2026-12-09
Links, files and videos work better with AI assistants, and setup is easier.
- Set up an AI app from inside IronTeams with no terminal, with status shown in Settings. (standout)
- AI assistants can read MP4 and MOV videos, open screenshots and any file, and draft a message with files from your computer.
- Links you type are sent as real links, and the message preview looks like what Teams shows.
- Clearer errors when an AI assistant request cannot be done, and thread replies are marked.

## 0.2.17 - 2026-12-09
Crash reports, better downloads and many call and share fixes.
- Crashes and freezes can be captured and reported to the developers, with a notice, a Settings page and privacy texts. A "Report a problem" button opens a prefilled issue. (standout)
- Saving a file asks where to save it and offers Open and Show in folder. You can pick the format: MP3 or WAV, PNG, JPG or WebP.
- AI assistants can draft new posts, thread replies and reactions in channels you set to "Can read and draft".
- Screen share on Windows works without extra software, and says why when a share cannot start on Windows or macOS.
- A meeting is rejoined once when its media never connects.
- Reactions: follow, star and acknowledge marks are hidden, and "Acknowledged by" shows under your urgent message.
- A person added to a group chat shows in the count and by name on read receipts.
- Fixes: blank lines between paragraphs show, voice messages that just arrived are retried, quieter logs, and some tests that failed late at night.

## 0.2.16 - 2026-12-08
A single fix.
- A file that Teams lists several times in one message now shows one card.

## 0.2.15 - 2026-12-07
Workflows, an in-app file viewer, live follow for AI sessions, and many chat fixes.
- Create Workflows from the app, with the same steps as Teams web. (standout)
- View PDF, Office files, spreadsheets, CSV, JSON, pictures and text inside the app. (standout)
- An AI session can follow chats and channels live as new messages arrive. (standout)
- Record voice messages and dictate during a call; your call is muted meanwhile and unmuted after.
- The @mention list opens at once, shows it is searching, and remembers answers.
- "Seen" appears as soon as the other person reads your message.
- Selecting text over several lines works with the keyboard and Shift+click, and dragging selects instead of scrolling.
- Activity lines now say what happened: a channel added or renamed, pins, and new names.
- Fixes: cards such as issue cards draw once with their layout and links, native Teams callers answered with fewer network paths.

## 0.2.14 - 2026-12-06
Group calls, call chat and AI voice and image access.
- An answered group call shows everyone already in it at once.
- Messages you send in the call chat panel stay, and live messages show there.
- AI assistants can open images and voice messages in channels and threads, and transcribe voice messages with the speech engine chosen in Settings. (standout)

## 0.2.13 - 2026-12-06
A small call release: incoming screen shares from some callers now show up.
- Fixes: a screen share from a caller whose call setup left out the share line is now picked up and shown.
- Fixes: the app now reports the current Teams web version number, so it keeps being accepted by Teams services.

## 0.2.12 - 2026-12-06
A call-screen polish release.
- Call video tiles no longer flicker when people join, leave or change.
- The call side panel can be dragged wider, and the chat stays below the banners.
- The panel drag handle now uses the call's accent colour.

## 0.2.11 - 2026-12-05
Workflows in channels become clearer and more reliable.
- Channel workflows are matched to your list more reliably, so the right ones show in each channel.
- Copy link, rename and delete now tell you what happened; a delete shows it is working, and a failed rename says so in plain words.

## 0.2.10 - 2026-12-05
A hotfix for a freeze at the first sync.
- Fixes: the app could freeze while doing its first sync after start; that is fixed.

## 0.2.9 - 2026-12-05
Workflows for channels, plus fixes for Teams free accounts and update checks.
- Workflows in a channel: see them, copy their web link, rename and delete them. (standout)
- Teams free accounts no longer show controls they cannot use, and untitled group chats get a name.
- An update check that gets no answer now gives up after 30 seconds instead of hanging.
- For you cards show the file type and the full reason; search preview lines stay on one line.
- Fixes: fewer repeated team-list requests at start, quieter logs for expected answers.

## 0.2.8 - 2026-12-05
More of Teams free works, and old leftover processes and windows are cleaned up.
- Teams free accounts get a read-only calendar and an Activity feed; rail items they cannot use are hidden.
- Each account opens in its own window, keyed by account and organization, and a guest window says so in its title.
- Closed account windows are cleaned up, and the app quits cleanly when asked to stop.
- Fixes: leftover runtime folders from the Linux AppImage are removed, a test build no longer replaces the launcher of an installed release, and relaunching no longer passes on stray open files.
- Fixes: guests without a mailbox get a plain empty state for calendar, voicemail and OneDrive instead of errors.

## 0.2.7 - 2026-12-04
Teams free pictures and quieter behaviour for guests, plus the groundwork for spotting Teams changes and sending problem reports.
- Profile pictures now load for Teams free accounts.
- Problem reports can be sent from the app, with the technical details kept free of personal data. (standout)
- A generated reference of the Teams web services the app uses, with saved sample responses, to notice when Teams changes something. (standout)
- Fixes: Teams free no longer shows scheduled messages or priority access, and a missing status is not shown as an error.
- Fixes: a guest with no mailbox or OneDrive in an organization stops being asked, and the Favorites section opens and closes correctly.
- Fixes: the sign-in browser window closes at once, chats that refuse read markers are not polled again, and activity rows without a conversation are skipped.

## 0.2.6 - 2026-12-04
A redesigned sign-in screen, a working Teams free sign-in, and the first tools to detect Teams web changes.
- New sign-in screen with a brand side and a card; the code fits small windows and reads well in light and high-contrast themes.
- Sign in to a Teams free account in a window of its own, with a way back to a work account.
- Teams web changes are now watched nightly and recorded in the diagnostics bundle, so API changes are caught early. (standout)
- "Include computer sound" is hidden where it cannot be captured.

## 0.2.5 - 2026-12-04
A full interface polish pass, animations, and working settings.
- Pickers replace typing everywhere it made sense: people and dates are picked from the directory and calendars, and mistakes show next to the box.
- Animations in the Fluent style, with a setting to turn them On, Off or follow the system.
- Settings rows that were greyed out now work; the dead Record voicemail greeting button is gone.
- Arabic translation covers far more screens, and dialogs and panels mirror correctly in right-to-left.
- Accounts and organizations list: add accounts by signing in, switch between them, one window per account.
- The pre-join screen starts the mic and camera as you left them last time.
- Fixes: call screens, ringing screens, video effects panel, calendar event form, forward dialog and profile card layouts.
- The interface loads more efficiently thanks to shared components.

## 0.2.4 - 2026-12-03
Teams free accounts, phone calls, breakout rooms and meeting apps.
- Sign in to and use a Teams free (personal) account, with its own sign-in and storage. (standout)
- Dial pad: in-call keypad, a dial pad on the Calls page, phone-number calls and tel: links. (standout)
- Breakout rooms: join as a participant and follow organizer invites.
- Meeting apps panel in calls (More > Meeting apps), with Teams apps running inside the call.
- Loop components open live in their own window; post, reply and like in Communities.
- Add an account by signing in, with a chooser and an account switcher.
- Fixes: hidden channels that you favorited still show, a refused post gives its text back, and the telephone keypad tones work correctly.

## 0.2.3 - 2026-12-03
A large feature batch for calls, chats, teams and account settings.
- Sign in with the browser when the device code is blocked. (standout)
- Teams call settings: call forwarding, also ring, unanswered calls, call groups, delegates and voicemail.
- Test call with Teams' echo bot, a speaker test with a level bar, and push to talk (hold Ctrl+Space).
- Better audio: noise suppression levels (Auto, High, Low, Off), lost packets are concealed, late ones are reordered, and audio fades instead of cutting off.
- Share picker (Screen, Window, optimize for motion or video), computer sound while sharing on Linux, and zoom, pan, fit and pop out for a received share.
- Chat sections synced with Teams: create, rename, delete, move, star, open and close; Muted section; Undo after deleting a message or hiding a chat.
- Add and remove people in a chat with a history choice, set a group photo, see participant presence and out-of-office status.
- Channel meetings (meet now or schedule), organizer follow-ups, unread counts and notifications from other accounts, polls and approvals through message extensions, and Teams links opening in the app.

## 0.2.2 - 2026-12-03
Better calls and meetings, a stronger diagnostic log, and chat in the call window.
- Chat in a call side panel with an unread badge and a toast.
- Captions: pick the spoken language and translation, remembered for the next meeting.
- Organizer controls in the call window, and a native Meeting options dialog (lobby, presenters, attendee mic and camera, chat, reactions, auto record). (standout)
- Call health panel and an unstable-network banner.
- Open Teams links (msteams:) in the app; edit your own out of office from the profile menu; Muted section and Teams-synced section switches.
- A much more detailed log of calls, requests and user actions, rotated and compressed, with personal data hidden.
- Fixes: meetings get more room for late audio packets, receive-only video lines answer correctly.

## 0.2.1 - 2026-12-03
A fix release for screen sharing and audio in meetings.
- Fixes: a shared screen in a meeting could be invisible, and the audio could cut out; both are fixed.
- Fixes: release publishing now compares version numbers correctly.

## 0.2.0 - 2026-12-02

The first stable 0.2 release: it rolls up the 0.1.14 and 0.2 betas, adding voice-message transcripts and dictation, AI access control, many call fixes, a theme editor and a better channel view.

- Voice messages can be transcribed on your computer with a local speech model, or with an optional cloud speech service. A Teams transcript preview shows on voice messages, and you can switch between the two texts. (standout)
- Dictation: speak into the message box with Ctrl+Shift+S or a button, in the main chat box and in the pop-out window. It is off by default and has its own Settings switch. (standout)
- AI access control: you choose, per chat, meeting, channel and team, what an AI assistant may read. Channels are read-only, meetings follow their meeting chat, and AI can open images, files and voice messages only where you allow it. There is a chip, an overview, a connect dialog and a log of what was read, and removing an account clears its access. (standout)
- Theme editor with a live preview of the whole app that rings what a colour changes, and twelve built-in themes including two Aubergine themes. The top bar shows update downloads.
- Calls: much stronger audio, signalling and device handling. Calls keep sending when a microphone or speaker stops, a dropped call says so and a meeting rejoins, long Opus packets decode, and a meeting's microphone no longer goes silent. You can add a person to a 1:1 call, which turns it into a group chat call. A 1:1 call forwarded to voicemail says so. Remote control of a shared screen is on by default.
- Chat: select across several messages by dragging and copy them with Ctrl+C, reply to a message with a voice message, Markdown tables draw as tables, long transcripts fold under "Show more", and pictures stay where you placed them. Jump to first and Jump to newest work through an anchored message window, with Stop and Retry on a failed jump.
- Channels: the thread opens in a panel beside the posts with the full message box, your own posts stand out, you can filter posts by author, and Jump to first post works in the Posts tab. Group chats show their members' photos as the avatar.
- Fixes: @mention suggestions in more message boxes (Activity reply, quick reply, forward note, new chat), a guest's real name instead of "Someone", the split pane and pop-out window get the main message box, Activity "Mark all as read" survives a restart, and the window runs on X11 by default on a Wayland session so file drag and drop works.

## 0.1.13 - 2026-11-26

A theming release: you can build, share and apply your own themes.

- Custom theme editor, with import and export of a theme as a share line and a theme chip in chats. (standout)
- Each account can have its own theme, and calls have a call theme picker.
- Separate pickers for the code font and the interface font.
- Fixes: the settings screenshots gallery and some theme layout details.

## 0.1.12 - 2026-11-26

A large "everyday chat" release: more control over lists, messages, shortcuts and look.

- Theme gallery with light, dark and scheduled modes and a Reset theme button, on top of a new theme system with colour contrast checks. (standout)
- Press E over one of your messages to edit it in place with the full message box; choose your own quick reactions on the hover bar.
- Split view: open a second chat beside the current one. An Unreads view lists every unread message by conversation, and Alt+Shift+Down/Up jump to the next or previous unread chat.
- Chat lists: sort each section by recent activity, A to Z or unread first, mute a chat for 1 hour, 8 hours, until tomorrow, 1 week or until you turn it off, choose the page the app opens on, and a Later page lists reminders and saved messages with Open, Mark done and Snooze.
- Messages: choose bubbles, flat or compact style, show or hide avatars, time stamps and reactions, keep a private note per chat, and place pictures between lines of text, sent in that order.
- Customise the app bar (reorder and hide entries), and rebind the window shortcuts in Settings.
- Status: an emoji button, a 30 minute option and a "Clears at" line for the status message.
- Fixes: hold, camera and share changes in a call no longer collide, typed text and pictures send as one message, and profile photos are asked for again if the first try was not ready.

## 0.1.11 - 2026-11-26

A small follow-up with emoji and call fixes.

- Teams' own emoji catalog is used for the picker.
- Fixes: the camera toggle in a call, and the chat list opens faster from the saved copy.

## 0.1.10 - 2026-11-26

Switch between accounts, better call video, and a long list of right-to-left, notification and call fixes.

- Account switching from the profile menu: each account has its own window state, media cache and unread counts, a second launch raises the running window, and a check warns you before you lose an unsent message. (standout)
- Meeting calls: a main stage with a filmstrip, an immersive full-screen mode and in-call shortcuts. Video quality is better, and video subscriptions follow what each tile shows on screen.
- Calls: 1:1 calls now work with the native Teams desktop client, you can see the other side's share in a 1:1 call, a re-shared screen shows up again, and the wider set of phone-style audio codecs is offered.
- Sign-in explains policy blocks and offers a copyable report.
- Arabic and right-to-left: Home, End and arrow keys work in right-to-left lines, the cursor shows at the start of such a line, and Teams mobile shows Arabic messages the right way.
- Chats open at the first new message, "Seen" marks show for older messages in groups, and a long toast notification scrolls and shows the whole message.
- Idle detection works on Wayland so your status turns Away, and quitting hangs up a call in progress.
- Fixes: lock-order freezes, forwarded pictures, folder chevrons, wheel scrolling over overlays, and search opening a chat at once.

## 0.1.9 - 2026-11-24

A polish release for calls, right-to-left text, pictures and updates.

- Updates can no longer be turned off, so everyone stays on a supported version.
- Channel posts show as full-width cards with a title, headings and lists like Teams.
- Right-to-left: every line of a message keeps its own direction, in the message box, sent messages, bubbles and the chat list preview.
- Calls: a participants panel with search, sections, an invite link and profile cards, a banner when the call is on another device, sound off and pre-join audio options, and clicking a call tile opens the person's card. The speaker strip scrolls to show everyone.
- Pictures: only pictures near the visible rows are decoded, so memory stays low, and inline pictures use the window's scale. Media downloads retry on a second host when the first fails.
- A notice when a person you watch becomes Available, your status updates when a call ends, and you turn Away after five idle minutes.
- Fixes: editing keeps forwarded and quoted parts, reply quotes always name the author, long words wrap inside bubbles, and the Activity badge follows what other devices read.

## 0.1.8 - 2026-11-24

An overnight batch of call, camera and memory fixes, plus the first download and docs website.

- A download and documentation website on GitHub Pages.
- Calls: remote video decodes better, microphone noise is cut, the camera runs at 720p30 and adapts, and forwarded cards look right.
- An always-on log file helps with problem reports.
- Fixes: pictures no longer flicker or use gigabytes of memory, because only a few are decoded at a time.

## 0.1.7 - 2026-11-23

Settings, camera effects and a lot of call and scrolling work. This release also covers the internal 0.1.3 to 0.1.6 steps, which were never published.

- Camera and microphone menus like Teams, with a video effects panel, speaker volume, 70 Teams backgrounds downloaded when needed and 20 more drawn ones. (standout)
- Video call button in a 1:1 chat starts the call with the camera on, and an incoming call rings on one banner.
- Settings pages as cards with whole-row switches, and a CPU or GPU rendering choice.
- Live-call strip with avatars and a Join button in chat and channel headers, and the meeting timer counts from the meeting's start.
- Seen and Sent marks on your messages in 1:1 chats, and each reply quote is its own card with author and time.
- Smoother scrolling and page switches, and keyboard shortcuts that work on Arabic and other non-Latin layouts.
- Fixes: hearing meeting audio while video is on, 1:1 hold and resume keep the call, channel rows keep their real names, and a deleted last message reads as deleted in the chat list.

## 0.1.2 - 2026-11-23

Chat quality: code blocks, navigation inside long chats, Teams sounds and notification cards.

- Code blocks with a Copy button, coloured mentions, a Copy text action and a drop zone for files.
- Jump to the first message or to a date, quotes jump to the original message, a New messages button and Ctrl+F find in chat.
- Teams' own ringtones and notification sounds, Teams-style purple notification cards on the desktop, and inline reply in the system notification.
- Channel posts page in with day dividers, a replies summary and a thread side panel.
- Teams-style profile card and full profile window with the organization chart, reaction chips with a who-reacted card, and the Fluent 3D emoji font.
- Account card and status flyout, and meeting gallery tiles like Teams with pages of 16 and Pin for me.
- Settings > Storage with disk sizes, a media cache limit and clear actions, and the app opens from saved chats when Teams cannot be reached.
- Faster start and scrolling, and rendering pauses while the window is hidden in the tray.

## 0.1.0 - 2026-11-22

The first release: IronTeams, an unofficial native Microsoft Teams client for the desktop, written in Rust.

- Sign in with a device code (works with MFA), with the sign-in token kept in your system keyring, plus several accounts and guest organizations. (standout)
- Chat: 1:1, group, meeting and self-notes chats, rich text, mentions, reply quotes, forward, pin, save, drafts and an offline outbox, image viewer, link previews, translation, voice messages and Adaptive Cards from bots and workflows. (standout)
- Arabic, English and mixed text, each paragraph in its own direction.
- Find and Activity: search messages, files, people and meetings, find in chat, Mentions, Followed threads, and the Activity feed with filters and badges.
- Teams and channels: posts as cards with replies, announcements, channel files, and a management page for joining, members and tags.
- Calendar with day, week and month views, event form with recurrence and a scheduling assistant, and a OneDrive browser with sharing and a native PDF and Office preview.
- Apps: the Store, Planner and To Do, Workflows and other apps inside a window that gets only the permissions you allowed.
- Native calls and meetings: a call window with pre-join, meeting controls, a roster, and incoming and outgoing 1:1 call screens. (standout)
- Settings for theme, accent, language, notifications, devices, privacy and accessibility.
- Desktop: tray icon with unread badge, close to tray, autostart, desktop notifications, and live updates with automatic reconnect and catch-up.
- Memory use is a fraction of the Teams web app's, and the app updates itself in the background on Windows, macOS and the AppImage.
