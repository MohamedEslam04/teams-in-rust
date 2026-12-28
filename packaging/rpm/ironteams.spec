# Rust binaries are stripped by the release profile (strip = true), so there is no debuginfo to split.
%global debug_package %{nil}

Name:           ironteams
Version:        0.4.9
Release:        1%{?dist}
Summary:        An unofficial native Microsoft Teams client written in Rust

License:        GPL-3.0-or-later
URL:            https://github.com/MohamedEslam04/teams-in-rust
Source0:        %{url}/archive/v%{version}/%{name}-%{version}.tar.gz
# Crates vendored from Cargo.lock, so the build needs no network (see packaging/rpm/README.md):
#   cargo vendor --versioned-dirs && tar caf ironteams-%%{version}-vendor.tar.xz vendor
Source1:        %{name}-%{version}-vendor.tar.xz

# slint 1.19 needs Rust 1.95 or newer.
BuildRequires:  cargo >= 1.95
BuildRequires:  rust >= 1.95
BuildRequires:  gcc
BuildRequires:  gcc-c++
# cmake builds the bundled C libraries (aws-lc, and libopus for the meeting host).
BuildRequires:  cmake
BuildRequires:  pkgconfig
# alsa-lib is for the meeting host's audio (cpal); harmless until that crate lands.
BuildRequires:  pkgconfig(alsa)
BuildRequires:  pkgconfig(fontconfig)
BuildRequires:  pkgconfig(xkbcommon)
BuildRequires:  pkgconfig(dbus-1)
BuildRequires:  desktop-file-utils
BuildRequires:  libappstream-glib
Requires:       hicolor-icon-theme
# Loaded with dlopen (winit, glutin, xkbcommon-dl), so rpm does not detect them:
Requires:       libxkbcommon
Requires:       libxkbcommon-x11
Requires:       libwayland-client
Requires:       libwayland-egl
Requires:       libX11
Requires:       libXcursor
Requires:       libXi
Requires:       libXrender
Requires:       libglvnd-egl
Requires:       libglvnd-glx
Recommends:     google-noto-emoji-fonts
Recommends:     xdg-desktop-portal
# Voice messages are encoded to AAC by running ffmpeg (any build with its native `aac` encoder).
# Without it the app offers a one-click download of a pinned static build into its data folder.
Recommends:     /usr/bin/ffmpeg
# Screen sharing in calls runs `gst-launch-1.0 pipewiresrc` on the ScreenCast portal's stream.
Recommends:     gstreamer1
Recommends:     gstreamer1-plugins-base
Recommends:     pipewire-gstreamer
# Camera video in calls: `pipewiresrc` (Camera portal) or `v4l2src`, and `jpegdec` for MJPEG
# cameras, from plugins-good.
Recommends:     gstreamer1-plugins-good

%description
IronTeams is a small, fast Linux client for Microsoft Teams chat, channels, activity, calendar and
files, built with Rust and Slint. It does not embed a browser. IronTeams sends crash reports unless
you turn them off in Settings > Privacy. They hold no message text, no names and no account
identifiers. The "Report a problem" action writes a local, redacted file
and never uploads it. It is not
affiliated with or endorsed by Microsoft.

%prep
%autosetup -n %{name}-%{version} -a 1
mkdir -p .cargo
cat > .cargo/config.toml <<'EOF'
[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "%{?ironteams_vendor_dir}%{!?ironteams_vendor_dir:vendor}"
EOF
# CI defines ironteams_vendor_dir: the same vendored crates at a path that does not change with the
# version. Cargo keys a dependency's cached build on its absolute source path, so in the versioned
# build dir every new version recompiled all of them.

%build
export CARGO_HOME=%{_builddir}/cargo-home
# CI points CARGO_TARGET_DIR at a cached directory. The sources carry the commit's time as their
# mtime, which can be older than that cache, so cargo could skip a changed crate: give the
# workspace sources the current time (the vendored crates are checked by version, not mtime).
# rpm sets SOURCE_DATE_EPOCH from the newest %changelog entry, a new value every version, and the
# cc crate reruns every C build script when it changes (ring, sqlite... and all that depends on
# them): CI builds without it.
if [ -n "${CARGO_TARGET_DIR:-}" ]; then
  find . -path ./vendor -prune -o -path ./.cargo -prune -o -type f -exec touch {} +
  unset SOURCE_DATE_EPOCH
fi
# No -debuginfo package is built (see debug_package above), and the default -Cdebuginfo=2 makes the
# ironteams crate (a lot of Slint-generated code) need more memory than a 7 GB CI runner has.
export RUSTFLAGS="${RUSTFLAGS:-}"
RUSTFLAGS="${RUSTFLAGS//-Cdebuginfo=2/-Cdebuginfo=0}"
# CI sets CARGO_PROFILE_RELEASE_CODEGEN_UNITS so the large ironteams crate compiles in parallel; the
# -Ccodegen-units=1 of the distribution's RUSTFLAGS would win over it, so it is dropped then.
if [ -n "${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-}" ]; then
  RUSTFLAGS=$(echo "$RUSTFLAGS" | sed 's/-Ccodegen-units=[0-9]*//')
fi
cargo build --release --frozen -p ironteams

%check
export CARGO_HOME=%{_builddir}/cargo-home
desktop-file-validate packaging/io.github.mohamedeslam04.ironteams.desktop
appstream-util validate-relax --nonet packaging/io.github.mohamedeslam04.ironteams.metainfo.xml
# As in %build.
if [ -n "${CARGO_TARGET_DIR:-}" ]; then unset SOURCE_DATE_EPOCH; fi
cargo test --frozen -p diag

%install
install -Dm755 ${CARGO_TARGET_DIR:-target}/release/ironteams %{buildroot}%{_bindir}/ironteams
# The desktop file, icon and AppStream id are the reverse-DNS app id ironteams registers with the
# desktop portal and uses as its window class.
install -Dm644 packaging/io.github.mohamedeslam04.ironteams.desktop %{buildroot}%{_datadir}/applications/io.github.mohamedeslam04.ironteams.desktop
install -Dm644 packaging/io.github.mohamedeslam04.ironteams.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/io.github.mohamedeslam04.ironteams.svg
install -Dm644 packaging/io.github.mohamedeslam04.ironteams.metainfo.xml %{buildroot}%{_metainfodir}/io.github.mohamedeslam04.ironteams.metainfo.xml

%files
%license LICENSE
%doc README.md
%{_bindir}/ironteams
%{_datadir}/applications/io.github.mohamedeslam04.ironteams.desktop
%{_datadir}/icons/hicolor/scalable/apps/io.github.mohamedeslam04.ironteams.svg
%{_metainfodir}/io.github.mohamedeslam04.ironteams.metainfo.xml

%changelog
* Mon Dec 28 2026 IronTeams contributors - 0.4.9-1
- 0.4.9: A message with a picture or a video clip is no longer squeezed to the picture's width. The client version reported to Teams is raised, and crash reports name the library and file.

* Wed Dec 23 2026 IronTeams contributors - 0.4.8-1
- 0.4.8: A renamed chat, meeting chat, channel or team shows its new name within seconds, without a restart. The lines in a chat say who added whom, who joined, left or was removed, and the new name of a renamed group chat.

* Tue Dec 22 2026 IronTeams contributors - 0.4.7-1
- 0.4.7: The call window that floats above other apps now looks like the call inside IronTeams, shows whenever you leave IronTeams and closes when you come back, can be dragged to any monitor and keeps its place, and stays on every virtual desktop.

* Mon Dec 21 2026 IronTeams contributors - 0.4.6-1
- 0.4.6: Prayer times in Settings > General (Be right back at each prayer while you are Available, off until switched on). A hand-set Be right back or Appear away goes back to automatic when you send a message, take a call or join a meeting, with a hint while typing and Undo. People's status dots update within seconds through Teams presence pushes, and changed profile pictures show within about half an hour or at once on their card.

* Mon Dec 21 2026 IronTeams contributors - 0.4.5-1
- 0.4.5: Prayer times in Settings > General: pick your city, and at each prayer your status becomes Be right back (10 minutes after the adhan, for 20 minutes, both adjustable), then Available again. Only while you are Available; skipped in a call or meeting. Off until you switch it on.

* Mon Dec 21 2026 IronTeams contributors - 0.4.4-1
- 0.4.4: in a call you place, the other side's screen share shows in seconds instead of about a minute. Experiment for 1:1 calls a Teams desktop user places to you: we now accept their data line, so their screen share may finally arrive (start with IRONTEAMS_P2P_DATA=0 to turn it off).

* Mon Dec 21 2026 IronTeams contributors - 0.4.3-1
- 0.4.3: a long scheduled message no longer fills the whole chat: it shows its first lines (Edit shows all of it), so the messages above it can be scrolled again.

* Mon Dec 21 2026 IronTeams contributors - 0.4.2-1
- 0.4.2: six new built-in themes in Settings > Appearance (Claude, Claude Night, Linear, GitHub Dark, Notion, Discord). A message scheduled from Claude (MCP) now shows in the chat when you open it again, and edits, undeletes and pins done from another client show up too. Showing the window after a while refreshes the chat list, so read marks from your phone arrive. Faster release builds.

* Sun Dec 20 2026 IronTeams contributors - 0.4.1-1
- 0.4.1: the 0.4.0 release, complete for Linux (0.4.0 went out without its Linux build). No change to the app.

* Sat Dec 19 2026 IronTeams contributors - 0.4.0-1
- 0.4.0: Look, a new section in Settings > Appearance: Classic (today's look) or Calm (more space, softer corners, thin lines, flat messages, a slim header), or your own look from Customize: shape, edges, spacing, motion, and the layout (app bar at the side, on top or as icons; message box as a bar or a floating card; chat list width; tall or slim header; chat list rows as lines or cards; message style). Every change is tried on the window for 15 seconds with Keep and Revert; save looks, share one as a single line or Import it, and Reset look or --reset-look brings Classic back. In Arabic the whole window is mirrored: the app bar on the right, the list next to it, menus and Settings in their mirrored places. Every page now takes its sizes from the look. IronTeams reports the current Teams web build to the servers. Known problem: a screen share still does not show in a 1:1 call that the other person placed from the Teams desktop app; it shows when you place the call

* Fri Dec 18 2026 IronTeams contributors - 0.3.1-1
- 0.3.1: Waiting on me, a chip next to Catch up that lists the chats you read and still owe a reply, with Reply and Done; ticket ids such as AGH-123 in a message open the Linear issue, learned from Linear links sent in your organization (Settings > Chats > Ticket links); global shortcuts that work while another app is in front (microphone, camera, answer, decline, bring IronTeams up; off on Wayland until you turn them on); the address of a link shows again after a list was scrolled; AI apps get my_day and waiting_on_me. Known problem: a screen share still does not show in a 1:1 call that the other person placed from the Teams desktop app; it shows when you place the call

* Thu Dec 17 2026 IronTeams contributors - 0.3.0-1
- 0.3.0: the whole interface polished: a new message menu, a menu of its own for one link and one picture, the address of a link before you click it, tooltips and focus rings, readable light themes, Esc in every dialog, a clearer chat list with compact rows, and Catch up that can show a chat in the list without opening it; calls: the answer keys of Teams, Join on a call running in a chat, Decline that stops the ringing, faster connection with virtual networks, the small call window; chats moved to a section long ago reach your Teams account, and Mark all as read in Activity moves the read position there too; AI apps can read a meeting's transcript. Known problem: a screen share still does not show in a 1:1 call that the other person placed from the Teams desktop app; it shows when you place the call

* Wed Dec 16 2026 IronTeams contributors - 0.2.27-1
- 0.2.27: calls: a screen share shows in a 1:1 call the other person placed; an outgoing call rings until the other person really joins, and a call answered elsewhere or declined ends with the right reason; a dropped call is joined again by itself, and waiting in the lobby does not end it; 1:1 calls with Teams free accounts; calls work on networks that allow only HTTPS or need a proxy; your video and share recover faster after packet loss and follow the limits the other side asks for; the camera picture keeps its shape, a camera that stops or is in use says so, no camera picture is sent while on hold, and closing a shared window stops the share with a notice

* Wed Dec 16 2026 IronTeams contributors - 0.2.26-1
- 0.2.26: updates: the check for a new version is quick (it reads only the newest release); the app checks by itself every hour and after waking from sleep or when the network comes back; an update downloads with a progress bar showing percent, size and speed, and resumes after a dropped connection; opening a newly installed version replaces the older one still running, so an update installed on Windows takes effect (during a call the older one stays and says so)
* Tue Dec 15 2026 IronTeams contributors - 0.2.25-1
- 0.2.25: calls: a screen share from the Teams desktop app shows in a 1:1 call, and yours reaches them in a call they placed; calls connect on more networks and come back after a short network drop instead of ending; video you cannot see is not drawn (less CPU while the window is minimized or another page is open); a small call window floats above other apps while IronTeams is minimized or in the tray (Settings > Calls > Call window)
* Mon Dec 14 2026 IronTeams contributors - 0.2.24-1
- 0.2.24: the other person's screen share in a 1:1 call shows when they share from the Teams desktop app; a live caption no longer shows its sentence twice; the 0.2.23 changes for macOS (its build was held back by tests that failed only on macOS)

* Sun Dec 13 2026 IronTeams contributors - 0.2.23-1
- 0.2.23: while your status is not Available, reading a chat does not tell others you read it (sent once you are Available again; a switch in Settings > Chats); voice messages, dictation and video clips get noise suppression; reliability fixes across every service (no UI freezes from file writes, sends never posted twice, reads that reach Teams, chat lists past 300 chats, a lost session asks to sign in, damaged settings or chat database set aside, push and calls recover, a stopped microphone is reported); a downloaded update is installed at the next start too, a stalled download times out, and a version you went back from is not downloaded again

* Thu Dec 10 2026 IronTeams contributors - 0.2.22-1
- 0.2.22: an AI app's drafts take Markdown (links on words such as a ticket id, lists, code, quotes, tables) and can edit, delete and bring back the user's own messages, remove a reaction, forward, pin, save and mark unread, send as Important or Urgent, and schedule chat messages (list and cancel them); a mostly Arabic line that starts with an English word or a mention is sent right to left, so Teams keeps it in order

* Thu Dec 10 2026 IronTeams contributors - 0.2.21-1
- 0.2.21: an AI app drafts messages the way the user writes in that conversation (English where they write English; Egyptian Arabic with English tech terms where they write Arabic; ticket ids and links on their own line); two drafts made at the same moment no longer share a message id, which made official Teams show only one of them; the Windows .exe carries the app icon, so shortcuts and the pinned taskbar button show it

* Wed Dec 09 2026 IronTeams contributors - 0.2.20-1
- 0.2.20: an AI app can @mention people by name as well as by id; after IronTeams updates, the MCP server an AI app still runs says so in every draft and list, so a new session picks up the new version

* Wed Dec 09 2026 IronTeams contributors - 0.2.19-1
- 0.2.19: an AI app's drafted message can @mention people and, in a channel, the whole channel, and Teams notifies them; typed web addresses are sent exactly as Teams web sends them, so a click in Teams web opens a new tab

* Wed Dec 09 2026 IronTeams contributors - 0.2.18-1
- 0.2.18: links are sent as real links that every Teams client can click, and the composer's preview shows the message as Teams will; an AI app is set up from the app with no terminal (Settings > Privacy > AI apps, or a chat's AI chip), with its status shown; the MCP server opens screenshots sent as files and any other file of a shared message, reads MP4 and MOV videos as pictures and, on request, a transcript of their sound, and a drafted message can carry files from the computer

* Wed Dec 09 2026 IronTeams contributors - 0.2.17-1
- 0.2.17: short crash reports go to the project automatically (off in Settings > Privacy) and Report a problem can open a GitHub issue; Save asks where to save and in which format (MP3 or WAV for audio, PNG, JPG or WebP for pictures), then offers Open and Show in folder; voice messages can be saved; Windows screen sharing uses the system picker and says why when it cannot start; live group call roster, reaction names, blank lines in messages kept, voice messages retry after a 403, meeting joins no longer wait forever for an answer, fewer repeated log warnings

* Tue Dec 08 2026 IronTeams contributors - 0.2.16-1
- 0.2.16: a file Teams lists many times in one message shows one card, as in Teams

* Mon Dec 07 2026 IronTeams contributors - 0.2.15-1
- 0.2.15: open PDFs, Word, Excel, CSV, JSON and text files inside the app; create a workflow from a template and a Teams-web style Workflows screen; the Seen mark shows as soon as the other person reads; calls answered from Teams no longer drop when a VPN adds many relay addresses; record or dictate during a call; a faster @mention picker; named activity lines; Linear-style cards; Shift+click and drag select across lines; AI (MCP) can follow a chat or channel live

* Sun Dec 06 2026 IronTeams contributors - 0.2.14-1
- 0.2.14: an answered group call shows everyone already in it at once; the call chat panel keeps a sent message; AI (MCP) opens channel images and voice messages and can transcribe voice messages with the engine chosen in Settings

* Sun Dec 06 2026 IronTeams contributors - 0.2.13-1
- 0.2.13: a caller's screen share now shows on an incoming 1:1 call; IronTeams reports the current Teams web client version

* Sun Dec 06 2026 IronTeams contributors - 0.2.12-1
- 0.2.12: the meeting stage no longer blinks empty while people talk; the call's side panels (chat, People, More) can be dragged wider, and the call's chat no longer covers the stage when a banner shows

* Sat Dec 05 2026 IronTeams contributors - 0.2.11-1
- 0.2.11: a channel's Workflows menu lists that channel's workflows again; copying a webhook link, renaming and deleting a workflow now say on the Workflows screen what happened, a delete shows it is working, and failures read in plain words

* Sat Dec 05 2026 IronTeams contributors - 0.2.10-1
- 0.2.10: fixes 0.2.9 freezing at the first sync of a work account (and of a Teams free account): channels show their team picture again, group chats their members' photos, and new messages and the chat list update again

* Sat Dec 05 2026 IronTeams contributors - 0.2.9-1
- 0.2.9: a channel's Workflows menu shows that channel's workflows, webhook workflows can copy their webhook link, and workflows can be renamed or deleted; Check for updates no longer hangs on a stalled connection and says when it could not check; a work account fetches its teams list once at start instead of three times; OneDrive suggestions show file type icons and their full text; search suggestions no longer overlap; Teams free hides what it does not have and names untitled group chats after their members

* Sat Dec 05 2026 IronTeams contributors - 0.2.8-1
- 0.2.8: Activity and a read-only Calendar on Teams free, and no Calls or OneDrive entries there (Teams free has neither), Teams free reads its settings less often and stops hitting a request limit, "Open in new window" on a guest organization opens that guest window and its title says Guest, closed account windows no longer stay behind as dead processes, IronTeams quits cleanly on SIGTERM, a switch of accounts no longer leaves the old AppImage runtime running, a test build no longer takes over the launcher of an installed release, and for a guest without a mailbox: no calendar warnings, the Calls page says voicemail is unavailable at once, OneDrive and Delve are asked only once, and more of their messages are in Arabic

* Fri Dec 04 2026 IronTeams contributors - 0.2.7-1
- 0.2.7: signing in with a personal Microsoft account (Teams free) works again after Microsoft asked for the web client type, people's pictures on Teams free, Schedule message and priority access hidden where Teams free has none, a guest without a mailbox or OneDrive in an organization gets an empty Calendar and no error banners, opening or closing the Favorites section works again, fewer repeated lookups for a person's manager and Delve, the browser sign-in window closes faster

* Fri Dec 04 2026 IronTeams contributors - 0.2.6-1
- 0.2.6: signing in with a personal Microsoft account (Teams free) works again, a personal account's sign-in leads back to a work account, a redesigned sign-in screen, Include computer sound is hidden where it cannot work, IronTeams notices when Microsoft changes the Teams answers it reads and adds what changed to the diagnostics bundle

* Fri Dec 04 2026 IronTeams contributors - 0.2.5-1
- 0.2.5: the whole UI reviewed and fixed (call screens, chat, settings and dialogs: no overflow, centred buttons, Arabic everywhere, pickers and inline checks instead of free text), an Accounts and orgs list with every account in every organization and a window per account, animations everywhere with an Animations setting to turn them off, the pre-join mic and camera start as you last left them, confirm before leaving a meeting, Enter or Space to open lists with arrow-key navigation, up to three spell check languages, a work guest's own id in each organization, a much faster and lighter build

* Thu Dec 03 2026 IronTeams contributors - 0.2.4-1
- 0.2.4: Teams (free) personal accounts (sign in from the login screen or add from Settings), Add account runs a real sign-in, breakout rooms, a dial pad with keypad tones, Loop components and Viva Engage posting, meeting apps (Whiteboard, Polls, Q&A, Notes), favorited hidden channels show in Favorites, hidden channels and teams reachable from the Teams list

* Thu Dec 03 2026 IronTeams contributors - 0.2.3-1
- 0.2.3: echo test call, push-to-talk, smoother audio with noise-suppression levels and a speaker/mic test, computer sound in Linux screen share, a screen/window picker and zoom/pan/pop-out of a shared screen, undo delete and hide, chat sections synced with Teams, call forwarding and voicemail settings, polls/approvals/praise, team join requests and archive, channel meetings, notifications from your other accounts, browser sign-in fallback, more request logging

* Thu Dec 03 2026 IronTeams contributors - 0.2.2-1
- 0.2.2: answering a ring from a running meeting works, no more clicks in meeting audio, a full diagnostic log (every request, call, share and media stats) and a Call health panel, organizer controls, caption spoken language and translation, the meeting chat beside the call, Teams links open in IronTeams, your own Out of office, native Meeting options, a Muted chats section

* Thu Dec 03 2026 IronTeams contributors - 0.2.1-1
- 0.2.1: a meeting share shows on the stage, and starting one no longer cuts everyone's audio (each media line gets its own remote track; video packets are kept out of the audio decoder)

* Wed Dec 02 2026 IronTeams contributors - 0.2.0-1
- 0.2.0: the stable release of the 0.2.0 betas (same code as 0.2.0-beta.8), for Linux, Windows and macOS

* Wed Dec 02 2026 IronTeams contributors - 0.2.0~beta.8-1
- 0.2.0-beta.8: ElevenLabs speech to text with your own key for Transcribe and dictation (visible fallback to Whisper), pop-out message box takes clicks and keys, quieter voice transcript under a full-width player, no People button in 1:1 chats, guests named from their messages, a group-chat call is answered as a group call, channel mentions per box, thread panel with a full message box (attachments, GIF, voice, schedule in thread replies), mentions per forward target and in the desktop card reply, own-posts filter, group chats show their members' photos like Teams

* Tue Dec 01 2026 IronTeams contributors - 0.2.0~beta.7-1
- 0.2.0-beta.7: a voice reply keeps its quote once sent and while recording, no stray cursors after Ctrl+A and Esc, long transcripts fold under Show more, a held Ctrl+Shift+S toggles dictation once

* Tue Dec 01 2026 IronTeams contributors - 0.2.0~beta.6-1
- 0.2.0-beta.6: full message box in the split pane and pop-out, dictation (beta), select and copy across messages, Markdown tables, voice replies, message edge cases, no second clock copy, 1:1 calls escalate to a group chat

* Tue Dec 01 2026 IronTeams contributors - 0.2.0~beta.5-1
- 0.2.0-beta.5: meeting microphone heard again (beta.3 and beta.4 dropped every audio packet), dropped calls say so and meetings rejoin, calls survive device failures, token expiry and network blips

* Mon Nov 30 2026 IronTeams contributors - 0.2.0~beta.4-1
- 0.2.0-beta.4: voice messages to text on your computer (Whisper, beta), Teams' own transcript as a preview, AI access to voice transcripts

* Thu Nov 26 2026 IronTeams contributors - 0.1.13-1
- 0.1.13: custom themes with editor, import and share, a theme for each account and for calls, code and interface font choice, fixes

* Thu Nov 26 2026 IronTeams contributors - 0.1.12-1
- 0.1.12: next unread chat shortcut, Later inbox, split view, message styles, shortcut and app bar customisation, theme gallery with light and dark schedule, fixes

* Thu Nov 26 2026 IronTeams contributors - 0.1.11-1
- 0.1.11

* Tue Nov 24 2026 IronTeams contributors - 0.1.10-1
- 0.1.10

* Tue Nov 24 2026 IronTeams contributors - 0.1.9-1
- 0.1.9

* Tue Nov 24 2026 IronTeams contributors - 0.1.8-1
- 0.1.8

* Mon Nov 23 2026 IronTeams contributors - 0.1.7-1
- 0.1.7

* Mon Nov 23 2026 IronTeams contributors - 0.1.6-1
- 0.1.6

* Mon Nov 23 2026 IronTeams contributors - 0.1.5-1
- 0.1.5

* Mon Nov 23 2026 IronTeams contributors - 0.1.4-1
- 0.1.4

* Mon Nov 23 2026 IronTeams contributors - 0.1.3-1
- 0.1.3

* Mon Nov 23 2026 IronTeams contributors - 0.1.2-1
- 0.1.2

* Mon Nov 23 2026 IronTeams contributors - 0.1.1-1
- 0.1.1

* Thu Nov 19 2026 IronTeams contributors - 0.1.0-1
- First package
