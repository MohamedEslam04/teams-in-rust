# Desktop call window

*   **Author:** Mohamed Eslam
*   **Status:** Revised (rev 2, after EGM review)
*   **Date:** 2026-12-15
*   **Revision history:** Rev 1 (2026-12-15) drafted from the concepts brief. Rev 2 (2026-12-15)
    applies the consolidated EGM review (5 Blockers, 27 Major, 13 Nits) and the author decisions
    RD1-RD6: conversion gated in the decoder, `TileRole::Strip` instead of a new role, safety
    features in the slice that turns the feature on, tray way back through the existing Open
    action, no card-placement or corner model, slice plan rewritten.
    Later change (2026-12-22): the window hosts `CallMini` itself (360x280, the bar 360x100)
    instead of a layout of its own, so the look, controls and layouts described here under
    "Normal" and "Bar" are `CallMini`'s; see `crates/ironteams/src/ui/desktop_call/EGM.md`.
    Later change (2026-12-22): the window also shows while the main window is in sight without
    the keyboard focus (after 700 ms) and closes when it gets the focus, so D1 and "out of sight"
    below are only part of the rule.
    Later change (2026-12-22): slice 3 (drag, saved place) is built. A drag starts once the
    pointer moved 4 px, not on the press, and without a saved place the window opens on the main
    window's monitor, the primary one only while the main window is in the tray.
*   **Predecessor:** [concepts brief](../egm/concepts_brief_mini_call_window.md) (brainstorm with
    seven reviewers, 2026-12-15).
*   **Review:** the Stage 5 to 9 reports `docs/egm/*_desktop_call_window.md` and the author
    decisions in
    [`consolidated_review_report_desktop_call_window.md`](../egm/consolidated_review_report_desktop_call_window.md).
*   **Code base:** paths, symbols and line numbers were checked against `origin/dev` at
    2ed54989 (release 0.2.24, tag `v0.2.24` = 4eb3dbca).

--------------------------------------------------------------------------------

## Overview

While a call runs and the IronTeams main window is out of sight (minimized, or closed to the
tray), a small window floats above other apps on Linux (X11, and Wayland sessions where the main
window runs on XWayland, the default), Windows and macOS. It shows the shared screen or the
latest speaker, their name and the call time, and buttons to mute, turn the camera on or off,
stop sharing, leave, hide the window, and go back to the call. Hiding it never ends the call. It
is the desktop counterpart of `CallMini`, the floating call that appears inside the app when the
user opens another page during a call; `CallMini` stays unchanged.

The window is a second Slint window in the IronTeams process. While it shows, the app converts
only the video it shows and, in a meeting, subscribes only to the person it shows, at the small
`Strip` size the speaker view already uses.

## The Problem

Once the user minimizes IronTeams or closes it to the tray during a call, nothing on screen shows
that a call is running. To mute, see who is talking, notice that someone started sharing, or
leave, the user has to find the app in the taskbar or tray, restore it, and wait for the call
stage. Microsoft Teams shows a compact call window in this situation.

Closing the window keeps IronTeams running in the tray by default ("keep running on close"), so
a user who closes the window during a call keeps a live microphone with no visible call.

A second problem sits under the first. A minimized call costs as much video work as a visible
one. Each video line has a decoder thread (`spawn_decoder_sized` in
`crates/calling/src/video/receive.rs`) that decodes every frame and converts it to RGB at the
line's width: up to 1280 pixels wide for the other person in a 1:1 call, up to 1920 for a shared
screen. A meeting also keeps its camera subscriptions (a 720p stage plus gallery tiles), because
the view the app sends to the server ignores whether the window is on screen. A desktop window
that added its own video on top of this would make a minimized call more expensive.

## Goals

*   **MC-G1 Call visible when the app is not.** Within one second of the main window being
    minimized or closed to the tray during a call in the lobby, connected or reconnecting, the
    desktop call window appears above other apps on Linux (X11 and XWayland), Windows and macOS.
    On macOS it does not appear over fullscreen Spaces. Staying on top on KWin 6 and Mutter via
    XWayland is unverified until probe P1 passes (OQ3).
*   **MC-G2 One floating call at a time.** The desktop window shows only while the main window is
    out of sight; `CallMini` shows only inside the main window. Restoring the main window closes
    the desktop window within one second.
*   **MC-G3 Control the call from it.** Mute, camera, stop sharing (while the user shares), leave,
    back to call (restores and raises the main window on the call stage), and hide. Leave in a
    meeting always asks first; in a 1:1 call it hangs up at once (RD1). A control that does not
    apply is not drawn.
*   **MC-G4 Show the active content.** In order: a screen someone else shares; else the latest
    speaker other than the user (the user when alone), switching only after a new speaker has led
    for 2.5 seconds; their video when their camera sends, else their photo or initials with a
    speaking ring. It names who is shown.
*   **MC-G5 Not in the user's own share.** Windows: excluded from screen capture. macOS: excluded
    where `NSWindowSharingNone` is honoured (partial, UNVERIFIED, P6); in the worst case the
    window shows in the share, as Teams' own call window does (RD6). Linux: while the user shares
    anything (a screen or a window), the window is a "You are sharing" bar with no faces and no
    video (RD2).
*   **MC-G6 Hide without losing the call.** Hide closes the window and the call goes on. The window
    stays closed until the user returns to the call stage. While a call runs, the tray's existing
    Open action (left click or the Open entry, on all three systems) returns to the call.
*   **MC-G7 Stays where the user puts it.** It opens in the top-right corner of the primary
    monitor's work area the first time (away from the notification cards, which sit
    bottom-right). It can be dragged; its position is saved with the name of its monitor and kept
    on screen when restored (RD5).
*   **MC-G8 Not more expensive than a minimized call today.** Out of sight, the app converts no
    video that nobody sees, and a meeting subscribes only to the person the desktop window shows,
    at `TileRole::Strip` (320x180, 15 fps). Target: peak RSS and mean CPU of a minimized call with
    the window open at or below the same call minimized on the dev commit before slice 0, measured
    in P7. A 1:1 call still decodes the other person's video while minimized (the reference chain
    must stay intact); only the conversion stops.
*   **MC-G9 Off switch.** A setting (on by default) and `IRONTEAMS_DESKTOP_CALL=off` turn the
    window off. If the window cannot be created, the call continues and the window stays closed
    for the rest of that call.

## Non-Goals

*   **Showing it on an in-app page change.** That is `CallMini`'s job.
*   **Changing `CallMini`** (its look, its controls, its speaker order). Only `MiniButton` is
    exported for reuse.
*   **A main window running on native Wayland** (`IRONTEAMS_X11=0`, or no `DISPLAY`). There the
    app cannot see a minimize and an ordinary window cannot stay on top. No desktop window in this
    version; the setting says so. A separate layer-shell process is the later option
    (Alternative B).
*   **Any change to the notification-card process** (`ironteams --toast-host`) or its placement.
*   **Reading a shared screen in it.** It is a presence view; reading needs the call stage or the
    share pop-out.
*   **Asking the server for a smaller or slower share.** Only local conversion changes.
*   **Resizing by dragging the edges, and a size toggle.** One size in this version.
*   **Several windows per call, or one window for two accounts.** Each account process has its own
    call and, at most, its own desktop window.
*   **"End for everyone" or any organizer control** in this window.

## Open Questions

*   **OQ3 Does a second XWayland window stay above native Wayland windows on KWin 6, without taking
    the focus** (probe P1)? Slice 2 does not merge before P1 passes. If it fails, the design moves
    to Alternative B for Wayland sessions (RD4); see Risks.
*   **OQ4 Does "Back to call" raise the main window** under KWin focus-stealing prevention (P4)?
*   **OQ6 Does the window stay on top on GNOME (Mutter via XWayland)?** No GNOME machine is
    available; the GNOME row of the platform matrix stays unverified unless someone checks it by
    hand.

Resolved in the concepts brief: OQ1 (process model) and OQ2 (video in v1). Resolved by the author
in rev 1: capture exclusion on Windows and macOS is always on while the window exists (it also
keeps the window out of the user's own screenshots); the window is 320x224 logical pixels;
global shortcuts are a separate feature. Rev 1's OQ5 (would the server accept a new `Mini` size)
is gone: the window uses `Strip`, which meetings already request.

Resolved by the author after review (RD1-RD6, recorded in the consolidated report):

*   **RD1** Leave in a meeting always asks for confirmation in this window, whatever the "Ask me to
    confirm when I leave a meeting" setting says; in a 1:1 call it hangs up at once.
*   **RD2** On Linux any own share (a window or a whole screen) turns the window into the bar.
*   **RD3** The 2.5 s speaker dwell lives only in the desktop window; `CallMini` and `mini_people`
    stay unchanged.
*   **RD4** If P1 fails, the design moves to Alternative B (a separate layer-shell process) rather
    than shipping without KDE Wayland.
*   **RD5** Default position top-right; drag is in v1; the position is saved as monitor name plus
    x, y and clamped on restore. No corner model, no card reservation.
*   **RD6** macOS ships on, with capture exclusion marked UNVERIFIED (P6) in the docs.

## Glossary

*   **Main window:** IronTeams' `AppWindow`. **Out of sight:** minimized or closed to the tray
    (`window_watch::Mode::Minimized` or `Mode::Hidden`). "Minimized" in this document always
    means the main window's OS state.
*   **Call stage:** the full call view inside the main window (`CallWindow` in `ui/app.slint`),
    shown while a call runs and `CallStore.minimized` is false.
*   **`CallMini`:** the floating call card inside the main window, shown while `CallStore.minimized`
    is true. `CallStore.minimized` means "the call shows as `CallMini`", not the main window's
    state.
*   **Desktop call window:** this feature (`DesktopCallWindow`).
*   **Video line:** one received video stream with its own decoder thread: `Remote` (the other
    person in a 1:1 call, or a meeting's unasked stream), `Content` (a shared screen), or a
    meeting gallery slot `Gallery(i)` (a subscribed camera). Enum `VideoSlot`.
*   **Seen line:** a line some visible surface shows (the main window, the share pop-out, or the
    desktop call window).
*   **Tile role:** the size a meeting asks the server for, per person (`TileRole` in
    `backend/call/view_plan.rs`): `Stage` 1280x720 at 30 fps, `Gallery` 640x360 at 30 fps,
    `Strip` 320x180 at 15 fps.
*   **MRI:** a Teams participant id (for example `8:orgid:…`).
*   **VSR:** video source request, an RTCP message that asks a peer for a picture size;
    [PR #306](https://github.com/MohamedEslam04/teams-in-rust/pull/306) (merged) uses it for a
    native peer's 1:1 share.
*   **Dwell:** how long a new speaker must lead before the window switches to them (2.5 s).
*   **`Dismissed`:** the latch Hide sets; while it is set the window does not reopen.
*   **XWayland / native Wayland:** on a Wayland session IronTeams runs its main window as an X11
    window through XWayland by default (`x11_window.rs`); `IRONTEAMS_X11=0` keeps it native.
    **KWin** is KDE Plasma's window manager, **Mutter** GNOME's.
*   **Capture exclusion:** the OS leaves a window out of screen captures (Windows
    `WDA_EXCLUDEFROMCAPTURE`, macOS `NSWindowSharingNone`), set through winit's
    `with_content_protected`.
*   **RSS:** resident memory. **RGB conversion:** turning a decoded I420 picture into pixels Slint
    can draw (`i420_to_rgb`).
*   **Probes P1-P7:** live checks listed under "Probes" in the Technical Plan.
*   **Slint inlining rule:** a Slint component whose root has `opacity`, `visible`, a shadow or an
    `animate` is generated at every use; CI's "Generated UI code size" step
    (`.github/workflows/ci.yml`) watches for it.

## Critical User Journeys (CUJs)

### CUJ 1: Minimize during a meeting

*   **Given**: the user is in a connected meeting on KDE Plasma 6 (main window on XWayland), the
    setting is on, nobody shares, the latest speaker's camera is on.
*   **When**: the user minimizes IronTeams.
*   **Then**: within one second the desktop window appears top-right (or where the user last put
    it) without taking the keyboard focus, showing the latest speaker's video labelled with their
    name, the call time, and mute, camera, leave, back and hide. The app subscribes to that person
    at the `Strip` size and drops the other subscriptions.
*   **Covers:** MC-G1, MC-G3, MC-G4, MC-G7, MC-G8.

### CUJ 2: Close to the tray during a 1:1 call, then come back

*   **Given**: a connected 1:1 call; "keep running on close" is on.
*   **When**: the user closes the main window, later clicks Back to call.
*   **Then**: closing shows the desktop window; Back to call restores the main window on the call
    stage, raised and focused, and the desktop window closes.
*   **Covers:** MC-G1, MC-G2, MC-G3.

### CUJ 3: Someone starts sharing while minimized

*   **Given**: CUJ 1 state.
*   **When**: another participant starts sharing their screen.
*   **Then**: the window switches to the share, labelled `<name> is presenting`. If the user has
    the share popped out in its own window, the desktop window keeps showing the speaker.
*   **Covers:** MC-G4.

### CUJ 4: The user shares

*   **Given**: the user shares a screen or a window and minimizes IronTeams.
*   **When**: the desktop window appears.
*   **Then**: on Windows it shows normally and is absent from the shared picture; on macOS the
    same where the system honours it (UNVERIFIED); on Linux it is the "You are sharing" bar with
    Stop sharing, mute and leave, and nobody's video, from its first frame.
*   **Covers:** MC-G5.

### CUJ 5: Hide it

*   **Given**: the desktop window shows.
*   **When**: the user clicks Hide.
*   **Then**: the window closes and the call continues. Clicking the tray icon (or its Open entry)
    returns to the call stage. The window does not reappear until the user has been on the call
    stage and leaves it again.
*   **Covers:** MC-G6.

### CUJ 6: Leave from it

*   **Given**: the desktop window shows during a meeting.
*   **When**: the user clicks Leave.
*   **Then**: the window asks "Leave the meeting?" whatever the confirm-leave setting says; on
    confirm the call ends, the window shows "Call ended" for 3 seconds and closes. In a 1:1 call
    Leave hangs up at once.
*   **Covers:** MC-G3.

### CUJ 7: Native Wayland main window

*   **Given**: the user runs with `IRONTEAMS_X11=0` on Wayland.
*   **When**: the user minimizes during a call.
*   **Then**: no desktop window appears; the log says why once per call; Settings shows a line
    saying the window is not available, instead of a switch that does nothing.
*   **Covers:** MC-G9.

## Technical Plan (Architecture)

### Summary of decisions

| Id | Decision |
|---|---|
| D1 | The window shows only while the main window is out of sight, the call is in the lobby, connected or reconnecting (also while on hold), the setting is on, `Dismissed` is clear, the window has not failed this call, and the main window runs on X11, Windows or macOS. `CallMini` keeps the in-app case, unchanged. |
| D2 | A second Slint window in the IronTeams process (`DesktopCallWindow`), like the share pop-out (`ui/share_window.rs`); no new process, no frame transport. |
| D3 | Out of sight, only seen lines are converted: the decoder skips RGB conversion for a line whose width is 0. A meeting subscribes only to the person the window shows, at `TileRole::Strip`. |
| D4 | Content order: lobby, ended, own share on Linux (bar), held, someone else's share (unless popped out), latest speaker after a 2.5 s dwell (RD3). |
| D5 | Mute, camera, stop sharing and leave go through `CallStore.command`. Back and Hide are handled in `desktop_call`. Leave in a meeting always confirms in the window (RD1). |
| D6 | Capture exclusion is set when the window is created, on Windows and macOS (macOS UNVERIFIED, RD6). On Linux any own share turns the window into the bar (RD2). |
| D7 | Opens top-right of the primary monitor's work area (RD5); dragged with winit `drag_window`; saved as monitor name plus physical x, y; clamped on restore. |
| D8 | Hide sets `Dismissed` until the call stage is on screen again. During a call the tray's existing `TrayEvent::Open` goes back to the call. |
| D9 | The window takes no focus when it appears (attributes set at creation through a one-shot hook). A window failure leaves the call untouched. |
| D10 | Setting `CallsPrefs::desktop_window` in `calls.json`, on by default through a manual `impl Default`; `IRONTEAMS_DESKTOP_CALL=off` turns it off for a run. |

### Data flow

```text
 window_watch (winit events, 400 ms poll)        call engine (backend/call)
   Mode: Visible | Minimized | Hidden              CallStore: phase, held, kind, timer,
         |                                         mini-people, muted, camera, sharing,
         | mode_changed(mode)                      presenter, remote-video, slot-videos,
         v                                         content-video (filled by ui/call.rs)
 +---------------------------------------------+        |  call_changed() each update (>= 1/s)
 | ui/desktop_call.rs (UI thread)              |<-------+  frame(slot) on Remote/Gallery/Content
 |  state::float_state(inputs) -> show?        |
 |  state::choose(inputs, person) -> Shown     |
 |  window.rs: open / close / fill             |
 +-----+------------------------+--------------+
       | intents                | shown line, shown person
       v                        v
 mute, camera, share, leave   ui/call.rs (150 ms watch)
 -> CallStore.command           video-view: [] or [(mri, Strip)] while out of sight
 back, hide: local              video-seen: remote / content seen?
 tray Open -> back_to_call         |
                                   v
                    backend/call: RemoteVideo::set_view (subscriptions),
                    RemoteVideo::set_seen -> per-line width (0 = decode, do not convert)
                    -> receive.rs decoder thread
```

### Components

#### 1. When the window shows

The window shows when all of these hold:

*   the main window is out of sight (`window_watch::current_mode()` is `Minimized` or `Hidden`);
*   the call phase is `lobby`, `connected` or `reconnecting` (`CallStore.held` does not matter);
*   the setting is on and `IRONTEAMS_DESKTOP_CALL` does not turn it off;
*   `Dismissed` is clear, and the window has not failed during this call;
*   the main window can have a desktop window: always on Windows and macOS; on Linux only when the
    main window runs on X11 (an X11 session, or XWayland as `x11_window.rs` chooses by default).
    On a native-Wayland main window the log says once per call:
    `desktop call window unavailable: main window on native Wayland`.

It also stays shown for 3 seconds after the phase becomes `ended` while it was showing (the
"Call ended" state, held by an `ending_until` time and a `slint::Timer` owned by
`ui/desktop_call.rs`). Restoring the main window during those 3 seconds closes it at once.
Pre-join, connecting and ringing never open it: the pre-join screen and the incoming-call card
cover them.

`Dismissed` is set by Hide and by a window-manager close of the desktop window (Alt+F4). It is
cleared when the call stage is on screen (main window visible and `CallStore.minimized` false),
checked when the main window becomes visible and on every call update (at least once a second,
since the call timer pushes the call state every second, `backend/call/sink.rs` `tick`); by
Back to call; and when the call ends (phase `ended` or empty), together with the failure latch.
So a user who hides the window, restores IronTeams onto a chat page and minimizes again does not
see the window; one who restores onto the call stage, or opens it from `CallMini`, does.

Three events re-evaluate the rule: `window_watch::apply` calls `desktop_call::mode_changed` when
the mode changes (hiding to the tray and showing are reported when they happen; a minimize is
seen by the 400 ms poll); `ui/call.rs` calls `desktop_call::call_changed` at the end of every
call update; the setting calls `desktop_call::setting_changed`.

#### 2. What it shows

The first rule that matches decides:

1. Phase `lobby`: "Waiting to be let in".
2. The call ended less than 3 seconds ago: "Call ended".
3. Linux, and the user shares anything (`CallStore.sharing`): the "You are sharing" bar (RD2).
   It comes before every rule that can show a face.
4. The user's call is on hold (`CallStore.held`): "On hold" over the shown person's avatar.
5. Someone else shares (`call::shared`: a presenter is named or a shared picture arrives) and the
   share pop-out is closed: the share, labelled `<name> is presenting`.
6. Otherwise a person: the first entry of `CallStore.mini-people`, the list `CallMini` already
   shows (the others in the call, latest speaker first; the user when alone). A new first entry
   replaces the shown person only after it has led for 2.5 seconds, or at once when nobody is
   shown yet or the shown person left the call. The dwell is the desktop window's own (RD3). The
   person's video shows when their camera sends (meeting: the new `CallPerson.camera-on` flag;
   1:1: the person's `video` flag and `CallStore.has-remote-video`); otherwise their photo or
   initials, with a ring while they speak. After a speaker change the avatar shows until the
   first frame of the new subscription arrives.

While reconnecting, the content stays and the top strip says "Reconnecting…".

#### 3. The window: layout and states

`crates/ironteams/ui/organisms/desktop_call_window.slint` holds `export component
DesktopCallWindow inherits Window` with `no-frame: true` and `always-on-top: true` (as `CardHost`
in `message_toast.slint` does). The window holds one child, `DesktopCallBody`, which carries the
visuals; neither root has `opacity`, `visible`, a shadow or an `animate`, and the speaking ring's
animation sits in a child (Slint inlining rule). Buttons are `MiniButton` from `call_mini.slint`,
so look and icons match `CallMini`; a control that does not apply is not drawn (`if …:
MiniButton`). The window has its own `Theme` global, filled with `settings::apply_look` when it
opens and on every look change, as the share pop-out does.

Layout, in logical pixels:

*   **Normal (320x224):** a 320x180 picture. Over its top 24 px runs the strip: the shown name (or
    `<name> is presenting`) and the call time, then Back to call and Hide at the strip's end. The
    strip outside its buttons is the drag area. Below the picture a 44 px control row: Mute,
    Camera, Stop sharing (only while sharing), then Leave, red, at the far end. Hide (top strip)
    and Leave (bottom row) are 180 px apart.
*   **Bar (320x68):** the strip ("You are sharing", call time, Back to call, Hide) and the control
    row (Mute, Stop sharing, Leave). No picture. It is also the body the window starts with, so
    nothing personal can show before the first fill.
*   RTL mirrors the strip and the row, never the picture.

States:

| State | Picture area | Controls |
|---|---|---|
| Lobby | "Waiting to be let in" | Back, Hide, Leave |
| Person / Share | video or avatar, name | all that apply |
| Held | "On hold" over the avatar | Back, Hide, Leave |
| Reconnecting | content as before, "Reconnecting…" in the strip | all that apply |
| Bar (Linux own share) | none | Back, Hide, Mute, Stop sharing, Leave |
| Leave confirm (meeting) | "Leave the meeting?" with Leave and Cancel | only those two |
| Call ended | "Call ended" | none; closes after 3 s |

`DesktopCallStore` (a global of the new window; Rust copies every value in, because the second
window's globals are separate instances):

| Field | Source |
|---|---|
| `shown` (`lobby`, `ended`, `held`, `bar`, `share`, `person`) | content choice (Component 2) |
| `name`, `photo`, `has-photo`, `initials`, `speaking` | the shown `CallPerson` from `CallStore.mini-people`; for a share, `CallStore.presenter` |
| `video`, `has-video` | 1:1: `CallStore.remote-video`; meeting: `CallStore.slot-videos[gallery-slot - 1].frame`; share: `CallStore.content-video` |
| `timer` | `CallStore.timer` (already formatted, pushed every second) |
| `phase`, `held`, `muted`, `camera`, `can-camera`, `sharing` | `CallStore` |
| `meeting` | `CallStore.kind == "meeting"` |
| `reconnecting` | `CallStore.phase == "reconnecting"` |
| callbacks `command(string, string)`, `back()`, `hide()`, `drag-start()` | handled in `ui/desktop_call/window.rs` |

New elsewhere: `CallPerson.camera-on` (`ui/stores/call_store.slint`), filled from a new
`Person.camera_on` (Component 8).

#### 4. Window attributes, focus and placement

winit sets "do not take the focus" and the X11 window type only when a window is created, and a
winit window is active by default. Today the process has no per-window attributes hook:
`x11_window.rs` only picks the X11 event loop (`with_x11_if_wanted`), and `main.rs` builds one
global `BackendSelector` for every window. The only such hook is the card host's
`window_attributes` in `desktop_cards/host.rs`, in its own process.

So `main.rs` adds `with_winit_window_attributes_hook(ui::desktop_call::window_attributes)` to the
global selector. The hook runs for every window the process creates, which makes it process-wide
machinery; it changes nothing unless a thread-local "next window is the call window" flag is set.
`desktop_call/window.rs` sets the flag only around `DesktopCallWindow::new()` and its first
`show()` (where Slint's winit backend creates the native window) and clears it right after, so
the main window, the chat pop-out and the share pop-out keep their attributes. For the call
window the hook sets, with the card host's list as the checklist:

*   `with_active(false)`: the window does not take the keyboard focus when it appears, so Space or
    Enter typed in another app cannot reach Leave or Mute;
*   `with_decorations(false)` and `with_window_level(AlwaysOnTop)` (also set by the `.slint`
    properties);
*   `with_content_protected(true)`: capture exclusion on Windows and macOS from the first frame;
    ignored on X11;
*   Linux: `with_x11_window_type([Utility])`, so the window manager treats it as a tool window it
    still lets the user move (the card host uses `Notification`, which suits cards that do not
    move); P1 checks that KWin keeps it above;
*   Windows: `with_skip_taskbar(true)`.

On Linux the window may still show in the taskbar; that is accepted.

The window is created on every open and dropped on close (the share pop-out instead keeps its
window; the call window is rebuilt so the attributes hook applies each time). The time from the
minimize to the first frame is measured in P2.

Placement: in slice 2 the window opens top-right of the primary monitor's work area
(`desktop_cards::geometry::work_area` for the panel insets, `geometry::MARGIN` = 16 logical px
from the top and right edges), away from the bottom-right notification cards, so the card
process needs no change (RD5). Slice 3 adds drag and a saved position: a pointer-down on the drag
area calls winit `drag_window()`; 500 ms after the last `WindowEvent::Moved` (read with
`on_winit_window_event`; `window_state::SAVE_INTERVAL` is the same 500 ms) the window's physical
`outer_position` and its monitor's name are saved through the `desktop-call-place` settings
command. On open, if a monitor of that name is connected, the saved x, y is clamped so the whole
window lies on that monitor; otherwise the default top-right applies.

#### 5. Controls

| Button | Shown when | Sends |
|---|---|---|
| Mute / Unmute | not in the lobby or on hold | `CallStore.command("mute", "")` |
| Camera | `can-camera`, not in the lobby or on hold | `CallStore.command("camera", "")` |
| Stop sharing | `sharing` | `CallStore.command("share", CallStore.share-arg())`, as `CallMini` does |
| Leave | always | 1:1 (`kind` is `direct`): `CallStore.command("leave", "")` at once. Meeting: the window's own confirm first (RD1); its Leave sends `("leave", "")`. The existing `LeaveConfirm` (`call_top_bar.slint`) is not reused: it writes the main window's `CallStore`. |
| Back to call | always | local: `desktop_call::back_to_call(app)` |
| Hide | always | local: set `Dismissed`, close |

There is no `stop-share` command; `cmd.rs` knows `share` (a toggle), `mute`, `camera`, `leave`
and `close`.

#### 6. Back to call and the tray

One function, `desktop_call::back_to_call(app)`:

1. `tray_wiring::show_and_raise(app)`: show, un-minimize, `window_watch::shown` (so the mode is
   `Visible` even after a hide to the tray, when the 400 ms poll is stopped), and `focus_window`.
2. `CallStore.set_minimized(false)`, so the main window opens on the call stage, not `CallMini`.
3. Clear `Dismissed`; close the desktop window (reason `restored`).

The window's Back button and the tray both call it. In `tray_wiring.rs` the `TrayEvent::Open` arm
calls `back_to_call` while a call is in the lobby, connected or reconnecting, and
`show_and_raise` otherwise. All three trays already emit `TrayEvent::Open`: the Linux
StatusNotifierItem on left click and on its Open entry (`crates/tray/src/lib.rs`), Windows and
macOS through `native_tray.rs`. The tray crate and its menu do not change.

#### 7. Video cost

Seen lines. The UI tells the backend which of the two unsubscribed lines are seen, with a new
`video-seen` command whose argument lists the seen lines (`remote`, `content`, both, or empty):

*   `remote` is seen while the main window is in sight, or while the desktop window shows the
    other person of a 1:1 call;
*   `content` is seen while the main window is in sight, while the share pop-out is open, or while
    the desktop window shows the share.

`ui/call.rs` computes it on its existing 150 ms watch (where `send_view` runs) and sends it when
it changes. A new call starts with every line seen.

Decoder gate. `RemoteVideo` (`backend/call/remote_video.rs`) keeps one width atomic for the
`Remote` line and one for the `Content` line, created with the call (today `show()` makes a fresh
`Arc` per line, outside the `widths` map that gallery lines use; the `Remote` line can arrive
without a mid, so a mid-keyed map cannot hold it). `set_seen` stores the line's normal width
(1280 or 1920) when seen, 0 when not. In the decoder thread (`spawn_decoder_sized`), a width of 0
means: decode the access unit, then skip `box_downscale`, `i420_to_rgb` and the send. Decoding
continues, so the reference chain stays intact and no key frame is needed when the line is seen
again. With `IRONTEAMS_VIDEO_SUBSCRIBE=static`, `set_seen` does nothing, so every line converts
as today.

Meeting subscriptions. `view_now()` in `ui/call.rs` sends, while the main window is out of sight:

*   `[(mri, TileRole::Strip)]` when the desktop window shows a meeting person whose camera is on;
*   `[]` otherwise (window closed or dismissed, avatar, share, bar, on hold).

In the lobby no view is sent, as today (`view_now` returns `None` outside `connected` and
`reconnecting`).

`[]` makes `RemoteVideo::wanted` return nobody, so `plan` drops every camera subscription and the
server stops sending them. A person without a camera is dropped by `wanted` anyway (it keeps only
`video_candidates`); the camera flag decides the avatar and avoids a useless request. `Strip` is
the size the speaker view's strip and the filmstrip already request, so no new size reaches the
server. The share line keeps its subscription at `SCREEN_LIMITS`.

Restoring the main window sends today's roles and marks every line seen within about 300 ms (two
150 ms looks); the stage is expected back at full size after its next key frame (not measured).

A 1:1 call has no subscriptions: the other side sends what it sends, and the app decodes it while
minimized. The desktop window converts it at the line's normal width; drawing it at the window's
width is tunable after P7 (Future Improvements). No frame-rate caps in v1.

Renderer: the app uses the software renderer by default (`renderer::wanted` in `main.rs`); the
call window is created through the same backend selector, so it adds no second GPU context by
default.

#### 8. Frames into the window

Every frame is a new `slint::Image`, so the window must follow frames, not only state. In
`ui/call.rs` `call_video`, the `Remote`, `Content` and `Gallery(i)` arms call
`desktop_call::frame(slot)` after they store the image; it copies the image into
`DesktopCallStore.video` when the slot is the one shown (1:1 person: `Remote`; meeting person:
`Gallery(gallery-slot - 1)`; share: `Content`). Images are shared by reference count; no pixels
are copied.

In a meeting a person gets a gallery slot only after a subscription, and a subscription is asked
only for a person on screen, so the "has video" input cannot come from frames. It comes from the
roster: `Person.camera_on` (`backend/call/roster.rs`) is filled in `live/talk.rs` from the
roster participant's `video_source().is_some()` (`crates/calling/src/signaling/roster.rs`, the
same test `video_candidates` uses), copied to `CallPerson.camera-on` in `ui/call.rs`
`call_person`.

#### 9. Setting and off switch

`CallsPrefs::desktop_window: bool` in `calls.json`. `CallsPrefs` derives `Default` today, which
would make the field false on a fresh install; it gets a manual `impl Default` with
`desktop_window: true`. The struct already has `#[serde(default)]`, so a file without the field
also reads as on.

Settings > Calls (`CallsSettingsPage`, the page with push-to-talk and the ringtone) gets a first
section, "Call window", with one switch:

*   label "Show the call above other apps when IronTeams is minimized or closed to the tray";
*   description "A small window with the speaker or the shared screen, and mute, camera and
    leave."

When the window cannot exist, the switch is replaced by one line (no dead control), from a new
`SettingsStore.desktop-call-unavailable` text ("" when available): "Not available while
IronTeams runs as a Wayland window." or "Turned off for this run by IRONTEAMS_DESKTOP_CALL=off."

`IRONTEAMS_DESKTOP_CALL` is read once at start with `compat::var_os` and parsed by a pure
`desktop_call_switch(Option<&OsStr>) -> bool` (as `remote_video.rs` `view_switch` does): `off`,
`0`, `false` or `no` turn the window off for the run. The value the show rule reads is cached on
the UI thread (`desktop_call::set_enabled`, as `tray_wiring::KEEP_RUNNING` caches "keep running"),
set when the local preferences are pushed and by the settings command.

#### 10. Failure handling

If `DesktopCallWindow::new()` or `show()` fails, one WARN says why and the window stays closed
for the rest of the call (the failure latch, cleared at call end), as `share_window.rs` handles a
failed pop-out. The window holds no call resource; closing it releases only images. A panic in
the window code is a bug like any other and goes through the existing panic hook and crash
report; there is no `catch_unwind`.

#### 11. Logging

One INFO line per change, no participant names (the short ids the call log already uses):
window shown or hidden with its reason (`minimized`, `tray`, `restored`, `dismissed`, `ended`,
`setting`, `failed`), content kind (`share`, `person`, `bar`, `lobby`, `held`, `ended`),
`protected=requested|unsupported` (Windows and macOS request it at creation; winit reports no
result), position saved, and `video lines seen
remote=true|false content=true|false`. The existing `video subscription changed` and `remote
video decoding` lines show the `Strip` request and the drawn size.

### Platform matrix

| Platform | On top | Out of own share | Drag | Minimize seen |
|---|---|---|---|---|
| Linux X11 session | `AlwaysOnTop` (`_NET_WM_STATE_ABOVE`) | no: bar | WM move | 400 ms poll |
| KDE Wayland, main window on XWayland (default) | same, via XWayland (P1) | no: bar | WM move (P3) | 400 ms poll |
| GNOME Wayland, main window on XWayland | same (unverified, OQ6) | no: bar | WM move | 400 ms poll |
| Native-Wayland main window | not offered | - | - | not seen |
| Windows | `HWND_TOPMOST` | `WDA_EXCLUDEFROMCAPTURE` (P6) | system move | 400 ms poll |
| macOS | floating level | `NSWindowSharingNone`, partial (P6, UNVERIFIED) | system move | 400 ms poll |

Known limits, one line each:

*   macOS: the window does not appear over fullscreen Spaces; Cmd+H hides the whole app,
    including this window.
*   macOS: `NSWindowSharingNone` does not stop every capture app (winit documents QuickTime).
*   After a speaker change in a meeting the avatar shows until the new subscription's first frame.
*   A window-manager close (Alt+F4) of the call window counts as Hide.
*   The after-call survey is unchanged; it shows in the main window.

### Probes

Live checks on the author's KDE Plasma 6 machine with a CI test build (Verification Plan):

*   **P1** On KWin 6, the window (XWayland, type Utility) stays above native Wayland windows
    (Konsole, Firefox) when they are clicked, and typing in Konsole while it appears stays in
    Konsole (no focus taken). Gates slice 2.
*   **P2** From the minimize to the window on screen within 1 second, window creation included.
*   **P3** Drag moves the window on KWin via XWayland; the position survives a restart.
*   **P4** Back to call raises the main window under KWin focus-stealing prevention.
*   **P5** In a meeting the window's person is asked at `Strip` and drawn 320 wide (log lines).
*   **P6** Windows and macOS: the window is absent from a whole-screen capture (by hand).
*   **P7** RSS and CPU of a minimized call against the dev commit before slice 0.

## Alternatives Considered

The author's choices are recorded in the concepts brief's
[Key Decisions](../egm/concepts_brief_mini_call_window.md#key-decisions--staging-for-next-steps).

### Alternative A: Draw the window in the notification-card process (`ironteams --toast-host`)

*   **Pros**: The process already draws above other apps on all three systems, including native
    Wayland through wlr-layer-shell.
*   **Cons**: The host draws exactly one window (one surface, one buffer, one thread-local
    window), so it needs a multi-window rewrite. Its JSON-lines pipe cannot carry video: a 230 KB
    frame overflows the 64 KB pipe while the writer holds the lock the card actions use, so card
    show and dismiss, and the incoming-call Accept and Decline, would wait behind video. The
    restart budget (3 starts, then `Failed`) is shared, so a crash loop in the call window would
    switch off notification cards for the rest of the run. It runs only when "Notification style"
    is Cards. Layer-shell surfaces cannot be dragged by the compositor.
*   **Reason for Rejection**: Coupling the call window to notifications puts the incoming-call
    card at risk, and video would need a second channel anyway (D2).

### Alternative B: A separate `ironteams --call-host` process with its own layer-shell surface

*   **Pros**: Works for a native-Wayland main window, and does not depend on P1. A crash stays in
    that process; its memory is freed after the call. `calling/src/video/control_overlay.rs`
    already draws an in-process wlr-layer-shell surface with smithay-client-toolkit, so the
    layer-shell part has a precedent in the code base.
*   **Cons**: Needs a binary frame channel (shared memory, or a pipe with a newest-frame-only
    writer thread), a state protocol, its own restart handling, theme and language forwarding,
    and hand-written drag by changing layer margins. A second process adds resident memory against
    MC-G8. GNOME implements no wlr-layer-shell, so GNOME Wayland stays uncovered. The overlay in
    `control_overlay.rs` is hand-drawn and does not shape Arabic; the call host would have to link
    the Slint UI crate to get Arabic text and the `MiniButton` look.
*   **Reason for Rejection**: For the default setup (KDE, main window on XWayland) the in-process
    window needs no frame channel, no protocol and no second process. Alternative B is the path
    for native-Wayland main windows later, and the fallback if P1 fails (RD4).

### Alternative C: A controls-only "in call" card in the existing card stack

*   **Pros**: The cheapest first slice: no video, reuses the cards' three platform paths, the host
    ticks the timer itself.
*   **Cons**: No picture, so the user cannot see who speaks or that a share started (MC-G4); it
    keeps Alternative A's coupling to the card process (smaller, since no video).
*   **Reason for Rejection**: It fails MC-G4, which the author chose over the cheaper slice.

### Alternative D: An ordinary window the user pins ("Keep above others")

*   **Pros**: Almost no code: open the window and let the window manager do the rest.
*   **Cons**: Not on top by default; on KDE it needs a manual step for every call; Windows and
    macOS have no equivalent menu.
*   **Reason for Rejection**: It fails MC-G1 without a manual step on every call.

### Alternative E: Replace `CallMini` with the desktop window everywhere

*   **Pros**: One floating call design instead of two.
*   **Cons**: A window above all apps would appear while the user is inside IronTeams on another
    page, and would stay over other apps the user had not moved away from.
*   **Reason for Rejection**: `CallMini` already covers in-app pages without covering other apps;
    the desktop window only covers the app being out of sight (D1).

### Alternative F: KWin window rules or the Plasma shell protocol; a hand-drawn overlay; a PipeWire stream

*   **Pros**: KWin rules and `org_kde_plasma_shell` can keep a Wayland window on top on KDE.
*   **Cons**: KDE-only and invasive (writes the user's KWin configuration, or needs a privileged
    protocol); a hand-drawn overlay like `control_overlay.rs` does not shape Arabic; a PipeWire
    stream to another process carries Alternative B's costs plus encoding.
*   **Reason for Rejection**: Each is platform-specific and needs more work than the in-process
    window on the default setup.

--------------------------------------------------------------------------------

## Risks & Mitigations

| Risk | Impact | Mitigation | Probe or test |
|---|---|---|---|
| KWin or Mutter does not keep an XWayland window above native Wayland windows | The window hides behind other apps on the default KDE setup | Slice 2 does not merge before P1 passes. If P1 fails, slice 2 is not merged as written: the design is revised to Alternative B for Wayland sessions (RD4) before any window ships; slices 0 and 1 stand on their own. GNOME has no layer-shell, so Alternative B would not cover GNOME Wayland either. | P1 |
| The window takes the keyboard focus | Space or Enter typed in another app hits Leave or Mute | `with_active(false)` at creation through the one-shot hook; no `set_active` call | P1, unit test of the hook flag |
| Faces in the user's own Linux share | Privacy leak | Any own share shows the bar (RD2); the bar is the starting body; content is filled before `show()` | UI test (Linux) |
| macOS capture exclusion partial | Faces in a share on some macOS versions or capture apps | Ships on, marked UNVERIFIED (RD6); the worst case equals Teams' own call window | P6 by hand |
| Windows capture exclusion fails on an old Windows build | The window shows in the share | winit reports no result at creation, so this is only found by hand; documented as a known limit if P6 shows it | P6 by hand |
| The server refuses `Strip` for a person | `check_fallback` turns role sizes off for the rest of the call; the restored stage stays at gallery size | `Strip` is already requested by the speaker view and the filmstrip, so the exposure exists today; P5 checks a meeting | P5 |
| A line stays unseen after restore | Frozen picture on the call stage | `video-seen` is sent from the 150 ms watch on every change; a call starts with every line seen; `IRONTEAMS_VIDEO_SUBSCRIBE=static` makes the backend ignore it | UI test (restore marks lines seen) |
| Accidental Leave from a window under the pointer | The meeting drops | A meeting always confirms (RD1); no focus taken; Leave sits in the bottom row, 180 px from Hide | UI test |
| Back to call does not raise under focus-stealing prevention | The main window shows but stays behind | The main window is shown and un-minimized anyway; the tray Open does the same | P4 |
| The window fails to open | No desktop window for that call | One WARN; the call never depends on the window; the failure latch avoids retry loops | UI test |
| The window costs more than it saves | MC-G8 missed | P7 against the dev commit before slice 0; setting off or `IRONTEAMS_DESKTOP_CALL=off` | P7 |

## Non-Functional Requirements

*   **Performance.** MC-G8 is the target. The window redraws only on a new frame, the
    one-second timer or a state change.
*   **Privacy.** MC-G5: the Linux bar for any own share, capture exclusion on Windows, partial and
    UNVERIFIED on macOS. Logs carry no participant names.
*   **Rollout and rollback.** Default on (D10). Off in Settings or with `IRONTEAMS_DESKTOP_CALL=off`;
    the video changes are bypassed with the existing `IRONTEAMS_VIDEO_SUBSCRIBE=static`.
    `calls.json` gains two optional fields: `desktop_window` (slice 2) and `desktop_window_place`
    (slice 3).
*   **Accessibility.** Every button has an accessible name ("Mute", "Unmute", "Turn camera off",
    "Turn camera on", "Stop sharing", "Leave call", "Back to call", "Hide (call continues)"); the
    window follows the app theme and language; RTL mirrors the controls, never the picture.

## Future Improvements

*   Alternative B for native-Wayland main windows.
*   Global shortcuts for mute and back to call (a separate feature, xdg-desktop-portal
    GlobalShortcuts on Wayland).
*   A size toggle and edge resizing.
*   After P7: draw the line the desktop window alone shows at the window's width (320) instead of
    the line's normal width; frame-rate caps only if P7 calls for them.
*   Stop converting the camera self-view while out of sight (`camera.rs`), only if P7 misses the
    target.
*   Ask a native 1:1 peer for a smaller picture with a VSR (as PR #306 does for its share).
*   Remove the app's own window from its own Linux share by blanking its rectangle before encoding,
    behind a live probe; the bar stays the fail-closed default.
*   A card reservation, only if users report the window and the notification cards clashing.
*   The no-greyed-controls rule for `CallMini` (a separate change).

## Detailed Implementation Plan

No local builds: every slice is verified by CI on its `feat/**` branch, and live checks use a CI
test build (Verification Plan). Each slice is one PR to `dev`, and each PR updates the docs it
touches (this design, the EGM.md files listed per slice). v1 ships slices 0 to 3; slice 2 is safe
to release on its own (all safety features are in it), only drag and the saved position would be
missing.

| Slice | Branch | Content | Needs | Live check before merge |
|---|---|---|---|---|
| 0 | `feat/video-follows-visibility` | decoder gate (width 0), `Remote`/`Content` width atomics, `video-seen` command, `window_watch::current_mode()`, `view_now` sends `[]` while out of sight, the share pop-out counts as seen | - | P7a (minimized call vs the parent commit) |
| 1 | `feat/desktop-call-state` | pure `state.rs`: show rule, content choice, dwell, capability, default top-right position; table tests | - | none (pure) |
| 2 | `feat/desktop-call-window` | the window, states, controls, meeting leave confirm, Linux bar, camera flag, frame hooks, `Strip` request and seen lines, one-shot attributes hook (focus, type, taskbar, capture exclusion), tray Open goes back to the call, setting and switch, theme follow, layer script | 0, 1 | P1 (gate), P2, P4, P5, P7b; `platforms` CI run green; P6 by hand when possible (not a gate, RD6) |
| 3 | `feat/desktop-call-drag` | drag, saved monitor name and x, y, clamped restore | 2 | P3; `platforms` CI run green |

Slices 0 and 1 are independent. Slice 2 needs both. Slice 3 needs slice 2. P1 runs first, on a
`ci/build-desktop-call` test build of the slice 2 branch; slice 2 does not merge until P1 passes.

### Target Files to Create/Modify

#### Slice 0: video follows what is seen

##### 1. `crates/calling/src/video/receive.rs` (Modify)

*   **Type / Scope**: Rust, decoder thread.
*   **Proposed Changes**: In `spawn_decoder_sized`, after a picture decodes, a `max_width` of 0
    skips `box_downscale`, `i420_to_rgb`, the stats frame and the send. Decoding continues. Doc
    comment on the function says so.

##### 2. `crates/calling/tests/video_receive.rs` (Modify)

*   **Type / Scope**: integration test (existing OpenH264 fixtures).
*   **Proposed Changes**: A line at width 0 sends no frames while packets arrive; set back to a
    width, the next decoded picture is sent with no new key frame.

##### 3. `crates/ironteams/src/backend/call/view_plan.rs` (Modify)

*   **Type / Scope**: Rust, pure.
*   **Proposed Changes**: `pub struct Seen { pub remote: bool, pub content: bool }` with
    `Seen::ALL`, `encode_seen` and `decode_seen` for the `video-seen` argument (the words `remote`
    and `content`, space-separated; empty for neither; an unknown word is an error). Tests: round
    trip, empty, unknown word.

##### 4. `crates/ironteams/src/backend/call/remote_video.rs` (Modify)

*   **Type / Scope**: Rust, receive side.
*   **Proposed Changes**: `RemoteVideo` holds `remote_width` and `content_width`
    (`Arc<AtomicUsize>`, starting at `REMOTE_WIDTH` and `CONTENT_WIDTH`); `show()` hands them to
    the `Remote` and `Content` lines instead of a fresh `Arc`. `set_seen(Seen)` stores the normal
    width or 0, and does nothing unless `follows_view()`. Tests: `set_seen` sets both atomics; a
    line started after `set_seen` uses the stored width; `static` leaves them at full width.

##### 5. `crates/ironteams/src/backend/call/cmd.rs`, `events.rs`, `manager.rs`, `live/run.rs`, `live/lifecycle.rs`, `fake.rs` (Modify)

*   **Type / Scope**: Rust, the command path.
*   **Proposed Changes**: `"video-seen"` parses to `CallCmd::VideoSeen(Seen)`; `manager.rs`
    forwards it as `Control::VideoSeen` only while the phase is active, as it does `VideoView`;
    `live/run.rs` calls `self.video.set_seen`; `live/lifecycle.rs` keeps it before the call runs,
    as it keeps `VideoView`; `fake.rs` ignores it, as it ignores `VideoView`. Test: `cmd.rs` parses
    the argument.

##### 6. `crates/ironteams/src/window_watch.rs` (Modify)

*   **Type / Scope**: Rust, main window state.
*   **Proposed Changes**: `pub fn current_mode() -> Option<Mode>`: the last mode read, `None`
    before the first read and when the watch is not installed (the UI tests). A `#[cfg(test)]`
    override lets tests set the mode.

##### 7. `crates/ironteams/src/ui/share_window.rs` (Modify)

*   **Type / Scope**: Rust.
*   **Proposed Changes**: `is_open()` is available in every build, not only `#[cfg(test)]`.

##### 8. `crates/ironteams/src/ui/call.rs` (Modify)

*   **Type / Scope**: Rust, UI glue for the call.
*   **Proposed Changes**: `view_now()` returns `Some(vec![])` in a live call while
    `current_mode()` is `Minimized` or `Hidden` (`None` counts as in sight). Beside `send_view`, a
    `send_seen` computes `Seen { remote: in_sight, content: in_sight || share_window::is_open() }`
    on the same 150 ms watch, sends `video-seen` when it changes, forgets the last value when no
    call is live, and logs `video lines seen remote=… content=…`.

##### 9. `crates/ironteams/src/ui_tests/call.rs` (Modify)

*   **Type / Scope**: UI tests; commands captured with the existing `on_command` pattern.
*   **Proposed Changes**:
    *   Minimized in a meeting: `video-view` with an empty argument and `video-seen` with none.
    *   Restored: the normal roles again, and `video-seen remote content`.
    *   Share pop-out open while minimized: `video-seen content`.

##### 10. EGM.md (Modify)

*   `crates/calling/src/video/EGM.md` (width 0), `crates/ironteams/src/backend/call/EGM.md` and
    `live/EGM.md` (`video-seen`), `crates/ironteams/src/EGM.md` (`window_watch::current_mode`),
    `crates/ironteams/src/ui/EGM.md` (seen lines).

#### Slice 1: show rule and content choice (pure)

##### 11. `crates/ironteams/src/ui/desktop_call.rs` (Create) and `crates/ironteams/src/ui.rs` (Modify)

*   **Type / Scope**: module root (repo convention: `foo.rs` plus a `foo/` folder, no `mod.rs`).
*   **Proposed Changes**: `mod state;` marked `#[cfg_attr(not(test), expect(dead_code))]`, because
    nothing calls it until slice 2 and CI runs `cargo clippy -p ironteams --bins -- -D warnings`.
    Slice 2 removes the attribute (an unfulfilled `expect` would fail clippy, so it cannot be
    forgotten). `ui.rs` gets `pub(crate) mod desktop_call;` in alphabetical order, between
    `crash_notice` and `dictation`.

##### 12. `crates/ironteams/src/ui/desktop_call/state.rs` (Create)

*   **Type / Scope**: Rust, pure logic, no Slint.
*   **Proposed Changes**:
    *   `struct FloatInputs<'a> { mode: Option<Mode>, phase: &'a str, held: bool, setting_on:
        bool, dismissed: bool, failed: bool, capable: bool, ending: bool, linux: bool,
        own_sharing: bool, others_share: bool, presenter: &'a str, share_popout_open: bool }`.
    *   `fn float_state(i: &FloatInputs) -> bool` (Component 1).
    *   `enum Shown { Lobby, Ended, Held, Bar, Share { presenter: String }, Person { mri: String,
        video: bool } }` and `fn choose(i: &FloatInputs, person: Option<(&str, bool)>) -> Shown`,
        rules in the order of Component 2.
    *   `struct Dwell` (the shown MRI, and the leader with the `Instant` it started leading) with
        `fn pick(&mut self, people: &[&str], now: Instant) -> Option<String>`; `const DWELL:
        Duration` = 2.5 s, `const ENDED_FOR: Duration` = 3 s.
    *   `fn capable(os: desktop_cards::select::Os, main_on_x11: bool) -> bool`.
    *   `fn desktop_call_switch(v: Option<&OsStr>) -> bool`.
    *   `fn top_right(area: geometry::Rect, size: (u32, u32), margin: u32) -> (i32, i32)`.
*   **Tests** (same file, one table per function): every row of the show rule (mode x phase x
    setting x dismissed x failed x capable, and `ending`); content order, including own share on
    Linux and on Windows, own share on Linux while on hold (bar), someone else's share with the
    pop-out open and closed, lobby, held, ended; dwell before and after 2.5 s, the shown person leaving, nobody shown yet; the switch
    values; top-right with panel insets and HiDPI scale.

#### Slice 2: the window

##### 13. `crates/ironteams/ui/organisms/desktop_call_window.slint` (Create)

*   **Type / Scope**: Slint UI.
*   **Proposed Changes**: `export global DesktopCallStore` (the fields of the Component 3 table),
    `component DesktopCallBody` (normal and bar layouts, the states table, the meeting leave
    confirm, `if …: MiniButton` for each control), and `export component DesktopCallWindow
    inherits Window` with `no-frame: true`, `always-on-top: true`, `title: "IronTeams call"`, its
    size following `DesktopCallStore.shown` (320x224, or 320x68 for the bar), holding only
    `DesktopCallBody`. No root `opacity`, `visible`, shadow or `animate`; the speaking ring's
    animation in a child. Every button has its accessible name.

##### 14. `crates/ironteams/ui/organisms/call_mini.slint` (Modify)

*   **Type / Scope**: Slint UI.
*   **Proposed Changes**: `export component MiniButton`. Nothing else changes (its disabled opacity
    on the child `Icon` stays).

##### 15. `crates/ironteams/ui/app.slint` and `crates/ironteams/ui/stores/call_store.slint` (Modify)

*   **Proposed Changes**: `export { DesktopCallWindow, DesktopCallStore } from
    "organisms/desktop_call_window.slint";` beside the `ShareWindow` export. `CallPerson` gains
    `camera-on: bool` ("their camera sends").

##### 16. `crates/ironteams/src/backend/call/roster.rs` and `crates/ironteams/src/backend/call/live/talk.rs` (Modify)

*   **Type / Scope**: Rust, roster.
*   **Proposed Changes**: `Person.camera_on: bool`, filled in `talk.rs` from
    `p.video_source().is_some()`. Test: a participant with a video source is `camera_on`, one
    without is not.

##### 17. `crates/ironteams/src/ui/desktop_call.rs` (Modify)

*   **Type / Scope**: Rust, UI thread.
*   **Proposed Changes**: Remove the dead-code `expect`; add `mod window;`. Thread-local state:
    `Dismissed`, the failure latch, the enabled cache, the `Dwell`, `ending_until` with its
    `slint::Timer`. Functions: `mode_changed(app, mode)`, `call_changed(app)` (clears `Dismissed`
    when the call stage is on screen; clears both latches when the call ends), `frame(slot)`,
    `setting_changed(on)`, `set_enabled(on)`, `apply_look(lk)` (with a `LOOK` thread-local, as
    `share_window.rs`), `back_to_call(app)`, `view_for_window() -> Vec<(String, TileRole)>` and
    `shown_line()` (for `ui/call.rs`), the attributes hook `window_attributes` with its
    "next window" flag, and the log lines of Component 11.

##### 18. `crates/ironteams/src/ui/desktop_call/window.rs` (Create)

*   **Type / Scope**: Rust, UI thread.
*   **Proposed Changes**: Thread-local `Option<DesktopCallWindow>`. `open(app)`: set the flag,
    `new()`, apply the look, fill from `CallStore` (body starts as the bar), place at
    `state::top_right` on the primary monitor, `show()`, clear the flag; on failure one WARN and
    the failure latch. `close(reason)`: hide and drop. `fill(app)`: copies the Component 3 fields.
    `wire(win)`: `command` forwards mute, camera, share and leave to `CallStore.command`; `back`
    calls `back_to_call`; `hide` sets `Dismissed` and closes; `on_close_requested` is Hide.

##### 19. `crates/ironteams/src/ui/call.rs` (Modify)

*   **Proposed Changes**: `desktop_call::call_changed` at the end of `set()`;
    `desktop_call::frame(slot)` in the `Remote`, `Content` and `Gallery(i)` arms of `call_video`;
    `view_now()` out of sight returns `desktop_call::view_for_window()`; `send_seen` adds the
    window's line (`shown_line()`); `call_person` fills `camera_on`.

##### 20. `crates/ironteams/src/window_watch.rs` (Modify)

*   **Proposed Changes**: inside `apply`, after the mode changed, call
    `crate::ui::desktop_call::mode_changed(w, m)`.

##### 21. `crates/ironteams/src/x11_window.rs` (Modify)

*   **Type / Scope**: Rust, Linux only.
*   **Proposed Changes**: `pub(crate) fn main_on_x11() -> bool`, from a `OnceLock<bool>` set in
    `with_x11_if_wanted` (called again on a renderer fallback, with the same answer): `Choice::X11`
    is true, `Choice::NoX11Display` false, `Choice::Default` true only on an X11 session (no
    Wayland variables). Test of the pure mapping.

##### 22. `crates/ironteams/src/main.rs` (Modify)

*   **Type / Scope**: start-up.
*   **Proposed Changes**: `.with_winit_window_attributes_hook(ui::desktop_call::window_attributes)`
    on the selector built in the `renderer::start` closure; read `IRONTEAMS_DESKTOP_CALL` once
    with `compat::var_os` and pass it to `desktop_call`.

##### 23. `crates/ironteams/src/tray_wiring.rs` (Modify)

*   **Proposed Changes**: the `TrayEvent::Open` arm calls `desktop_call::back_to_call` while a
    call is in the lobby, connected or reconnecting, `show_and_raise` otherwise.

##### 24. `crates/ironteams/src/backend/settings/prefs.rs` and `crates/ironteams/src/backend/settings/tests.rs` (Modify)

*   **Proposed Changes**: `CallsPrefs::desktop_window: bool`; replace `derive(Default)` with a
    manual `impl Default` setting it true (the other fields keep their defaults). Tests beside the
    existing `CallsPrefs` tests: `CallsPrefs::default()` is on (no settings file); `{}` reads as
    on (file without the field); `{"desktop_window":false}` reads as off.

##### 25. `crates/ironteams/src/ui/settings/command.rs`, `push.rs` and `crates/ironteams/src/ui/settings.rs` (Modify)

*   **Proposed Changes**: `"desktop-call-window"` command (saved to `calls.json`, logs `desktop
    call window setting on=true|false`, calls `desktop_call::setting_changed`); the push sets
    `SettingsStore.desktop-call-window`, `desktop-call-unavailable` and
    `desktop_call::set_enabled`; `push.rs` calls `desktop_call::apply_look` beside
    `share_window::apply_look`; the command list in `ui/settings.rs`'s header gains the command.

##### 26. `crates/ironteams/ui/stores/settings_store.slint` and `crates/ironteams/ui/pages/settings_pages.slint` (Modify)

*   **Proposed Changes**: `in-out property <bool> desktop-call-window: true;` and `in property
    <string> desktop-call-unavailable;`. In `CallsSettingsPage`, a first section "Call window"
    with the switch of Component 9, or the line when `desktop-call-unavailable` is not empty.

##### 27. `scripts/check-ui-layers.sh` (Modify)

*   **Proposed Changes**: add `organisms/desktop_call_window.slint` to `call_set`, so rule 3
    covers it.

##### 28. `crates/ironteams/src/ui_tests/desktop_call.rs` (Create) and `crates/ironteams/src/ui_tests.rs` (Modify)

*   **Type / Scope**: UI tests (Slint testing backend). `ui_tests.rs` gets `mod desktop_call;`
    before `mod desktop_cards;`.
*   **Seams**: tests call `desktop_call::mode_changed(Mode::Minimized)` directly (the watch is not
    installed under the testing backend); a `#[cfg(test)]` override makes the window capable on
    any CI system; `share_window::is_open()`; `video-view` and `video-seen` captured with
    `on_command`; the 3 s state uses the mock clock as the existing timer tests do.
*   **Tests**, one each:
    *   Minimized during a connected call opens the window; restoring closes it.
    *   With `CallStore.minimized` true and the main window visible, only `CallMini` shows.
    *   Hide keeps the call; restoring onto a chat page and minimizing keeps it closed; restoring
        onto the call stage and minimizing opens it.
    *   Leave in a meeting asks first with confirm-leave off; its Leave sends `leave`; Cancel sends
        nothing. In a direct call Leave sends `leave` at once.
    *   No camera button without `can-camera`; no Stop sharing while not sharing.
    *   Lobby shows "Waiting to be let in" with Back, Hide and Leave only; admission switches to the
        person.
    *   `cfg(target_os = "linux")`: any own share shows the bar and no picture.
    *   Setting off never opens it.
    *   A call that ends shows "Call ended", then closes after 3 s.
    *   Back to call opens the call stage and closes the window; tray Open during a call does the
        same.
    *   Out of sight in a meeting, a person with `camera-on` gives `video-view strip <mri>`; one
        without gives an empty view.
    *   The attributes hook leaves the attributes unchanged when the flag is clear.

##### 29. EGM.md and UI notes (Create/Modify)

*   Create `crates/ironteams/src/ui/desktop_call/EGM.md` (module, invariants: one floating call
    at a time, the call never depends on the window, the one-shot hook is process-wide but
    flag-gated; UNVERIFIED-live marks for P1-P7 until checked). Modify
    `crates/ironteams/src/ui/EGM.md`, `crates/ironteams/src/ui/settings/EGM.md`,
    `crates/ironteams/src/EGM.md` (`window_watch`, `x11_window`, `main.rs` hook, `tray_wiring`),
    `crates/ironteams/src/backend/settings/EGM.md`, `crates/ironteams/src/backend/call/EGM.md` and
    `live/EGM.md` (`camera_on`), `crates/ironteams/ui/README.md` (new organism, exported
    `MiniButton`).

#### Slice 3: drag and saved position

##### 30. `crates/ironteams/ui/organisms/desktop_call_window.slint` (Modify)

*   **Proposed Changes**: the strip's drag area (outside its buttons) calls
    `DesktopCallStore.drag-start()` on pointer-down.

##### 31. `crates/ironteams/src/ui/desktop_call/window.rs` (Modify)

*   **Proposed Changes**: `drag-start` calls `drag_window()` through `with_winit_window`.
    `on_winit_window_event`: each `WindowEvent::Moved` restarts a 500 ms single-shot timer
    (`window_state::SAVE_INTERVAL`); when it fires, read `outer_position` and the current
    monitor's name and invoke `SettingsStore.command("desktop-call-place", "<x> <y> <monitor>")`
    on the main window. `open` places the window with `state::place`.

##### 32. `crates/ironteams/src/ui/desktop_call/state.rs` (Modify)

*   **Proposed Changes**: `fn place(saved: Option<&CallWindowPlace>, monitors: &[(String,
    geometry::Rect)], size: (u32, u32), default: (i32, i32)) -> (i32, i32)`: the saved x, y
    clamped so the window lies on the saved monitor, or `default` when that monitor is gone. Tests:
    saved on a present monitor; partly off screen clamped; monitor gone; HiDPI sizes.

##### 33. `crates/ironteams/src/backend/settings/prefs.rs`, `tests.rs`, `crates/ironteams/src/ui/settings/command.rs`, `crates/ironteams/src/ui/settings.rs` (Modify)

*   **Proposed Changes**: `CallsPrefs::desktop_window_place: Option<CallWindowPlace>` with
    `CallWindowPlace { monitor: String, x: i32, y: i32 }` (physical pixels); the
    `"desktop-call-place"` command parses and saves it (the monitor name is last, so it may hold
    spaces); header list updated. Tests: round trip; a file without the field reads as `None`.

##### 34. EGM.md (Modify)

*   `crates/ironteams/src/ui/desktop_call/EGM.md`, `crates/ironteams/src/backend/settings/EGM.md`.

#### Docs at release

##### 35. `docs/designs/desktop-call-window.md`, `docs/designs/README.md`, `README.md`, `site/` (Modify)

*   **Proposed Changes**: this design marks each slice as merged; the design index row follows
    it. At release, one line for the feature in `README.md` and the `site/` feature list, and the
    "Docs synced to commit" markers bumped (the docs-sync rule).

## Verification Plan

*   **Compilation/Build**: CI runs on every push to `feat/**`: the `lock-order` job, the `clippy`
    job (`cargo fmt --all --check`, `cargo machete`, `scripts/check-ui-layers.sh`, the MCP and
    STT layer scripts, `cargo clippy -p ironteams --bins -- -D warnings`), `clippy-tests`, and
    `check` (builds and runs the tests, and its "Generated UI code size" step, which must not jump
    when `desktop_call_window.slint` lands). Windows and macOS: the manual `platforms` run
    (`gh workflow run CI --ref <branch>`) must be green before slices 2 and 3 merge. No local
    builds.
*   **Unit Tests**: `receive.rs` width 0 (`crates/calling/tests/video_receive.rs`);
    `view_plan` `Seen`; `remote_video` `set_seen`; `cmd.rs` `video-seen`; `state.rs` tables;
    `x11_window` mapping; `CallsPrefs` defaults and place; `talk.rs` `camera_on`.
*   **UI Tests**: the additions to `ui_tests/call.rs` (slice 0) and `ui_tests/desktop_call.rs`
    (slice 2).
*   **Live checks**: push the branch under test as `ci/build-desktop-call`; `test-build.yml`
    builds it and uploads the `ironteams-bin` artifact (`gh run download <run> -n ironteams-bin`).
    On the author's KDE Plasma 6 machine; screenshots with xdotool or spectacle where possible,
    by hand for native Wayland windows, which xdotool cannot see.
    *   **P1** (gates slice 2): the window stays above Konsole and Firefox (native Wayland) when
        they are clicked; typing in Konsole while the window appears stays in Konsole. If it
        fails: RD4.
    *   **P2**: minimize to window on screen within 1 s, measured from a screen recording.
    *   **P3** (slice 3): drag moves the window; its place survives a restart; with the saved
        monitor unplugged it opens top-right.
    *   **P4**: Back to call raises the main window with KWin's default focus-stealing prevention.
    *   **P5**: in a meeting, with the window showing a person whose camera is on, the log shows
        `video subscription changed … role=strip width=320` and `remote video decoding …
        drawn_width=320`.
    *   **P6** (by hand, not a merge gate, RD6): Windows and macOS, the window is absent from a
        whole-screen capture in Teams or OBS. Stays UNVERIFIED in the docs until done.
    *   **P7**: the same meeting, minimized for 5 minutes on the baseline, then 5 minutes on the
        build under test; RSS and CPU sampled every 10 s (`pidstat -r -u -p <pid> 10`, or `ps`).
        Pass: peak RSS and mean CPU at or below the baseline's. **P7a** (slice 0): baseline the
        parent commit, no window. **P7b** (slice 2): baseline the dev commit before slice 0, the
        window open on the build under test. Repeat P7b with a 1:1 call.

*Drafted with EGM*
