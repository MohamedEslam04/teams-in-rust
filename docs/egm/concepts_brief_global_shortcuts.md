# Global shortcuts (call keys that work while another app is in front)

* **Author:** Mohamed Eslam
* **Date:** 2026-12-17
* **Inputs:** one Goldfish brainstorm over five concepts (see also
  [ticket links](concepts_brief_ticket_links.md), [waiting on me](concepts_brief_waiting_on_me.md),
  [my day](concepts_brief_my_day.md), [meeting summaries](concepts_brief_meeting_summaries.md));
  `plans/beyond-teams.md` B7; `docs/protocol-calls.md:1031-1036`; code under
  `crates/ironteams/src/shortcut_keys.rs`, `crates/tray`, `crates/calling/src/video/portal.rs`.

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

During a call the user is often in another app. To mute, they have to find the IronTeams window.
Keyboard shortcuts that work system-wide would toggle the microphone and camera, answer or decline
a ringing call, and bring the IronTeams window to the front.

The hypothesis under review: on Linux, Windows and macOS together; Teams-like defaults
(Ctrl+Shift+M mute, Ctrl+Shift+O camera, Ctrl+Shift+S answer, Ctrl+Shift+D decline, Ctrl+Shift+T
raise), changeable by the user. Linux through the xdg-desktop-portal GlobalShortcuts interface (KDE
shows a confirm dialog; older GNOME lacks it), Windows through `RegisterHotKey`, macOS through its
equivalent. Windows and macOS can only be tested in CI and by a friend.

All seven lenses put this as the riskiest of the five. Microphone mute from anywhere is clearly
useful. The proposed defaults, the "changeable" promise on Linux, and shipping three platforms at
once are the weak points.

## Analysis

File references are to `/data/personal_projects/teams-in-rust`.

### Blockers

**1. The default keys break the user's other apps and IronTeams itself.** (all seven lenses)
- Inside IronTeams: Ctrl+Shift+S is composer dictation (`ui/organisms/app_keys.slint:76`,
  `backend/dictation.rs`, `ui/organisms/composer.slint:315`); Ctrl+Shift+M and Ctrl+Shift+O are the
  in-call mute and camera keys (`ui/organisms/shortcuts.slint:137-141`). All three are in `RESERVED`
  (`crates/ironteams/src/shortcut_keys.rs:60-88`), so the existing Settings page would refuse them.
  On Windows, `RegisterHotKey` takes the key before IronTeams' own window sees it, so dictation stops.
- Elsewhere: Ctrl+Shift+T reopens a closed browser tab and opens a terminal tab; Ctrl+Shift+S is
  Save As; Ctrl+Shift+O is Chrome's bookmarks and VS Code's go to symbol; Ctrl+Shift+D bookmarks all
  tabs and opens VS Code's debug view; Ctrl+Shift+M is DevTools device mode and VS Code's problems
  panel. A system-wide grab takes these from every app all the time.
- Worst case: Ctrl+Shift+S pressed for Save As while a call rings answers the call.
- Teams' Ctrl+Shift chords work only inside the Teams window, so "Teams-like" does not mean
  "global". No reviewer found a Teams reference in the repo; the claimed Teams defaults are an
  assumption to check.
- Required: global defaults that differ from in-window keys (for example Ctrl+Alt+Shift+letter, Cmd
  on macOS), or no default for answer, decline, camera and raise; on Windows, macOS and X11 register
  answer and decline only while a call rings and mute and camera only during a call.

**2. Calls on Windows and macOS are listed as compile-only.** (zoom-out, implementation-readiness)
- README Platforms table: "Call audio: compile-only" and "Camera: compile-only" on both
  (`README.md:611`, `:613`). If that table is current, global mute and camera there control a call
  that has never run, and the friend cannot test them end to end. The table may be out of date; the
  author should confirm.
- Under the "build it or hide it" rule, call actions must be hidden on a platform where calls do not
  work. "Bring IronTeams up" is real on all three.

### Major

**3. On Linux, IronTeams cannot choose or change the key.** (design, implementation-readiness,
structural, inventive-catalyst, codebase-details, comprehension)
- The portal's trigger is a suggestion (`preferred_trigger`); the desktop owns the binding and the
  user changes it in system settings. An in-app "press a new key" control on Linux would not do what
  it says.
- Required: on Linux show the key the portal reports and a button that opens the desktop's own
  shortcut settings (`ConfigureShortcuts`, only where the portal version has it); on Windows and
  macOS reuse the existing key-capture page (`settings_shortcuts.slint`, `ShortcutPrefs` in
  `shortcuts.json`) with a new section "Works when another app is in front".
- Unproven: whether the portal can release or replace a binding inside a session. If not, "register
  only during a call" is impossible on Linux, KDE may ask again, and Linux must register once and
  ignore presses outside a call, which still holds the grab. Defaults then matter more on Linux.
- Desktops: KDE has the portal; GNOME from 48; Sway and wlroots none; Hyprland its own config. X11
  sessions could use `XGrabKey`. Where nothing works, hide the section with one plain line; no
  disabled controls.
- When to ask: when the user turns the feature on, not at startup, with one sentence in the app
  before the system dialog (which appears in the system language).

**4. The portal registration lives behind the `calls` feature.** (structural, codebase-details)
- `crates/calling/src/video/portal.rs:44-51` (`set_host_app_id`, `register_host_app`) is called from
  `main.rs` only with the `calls` feature. GlobalShortcuts needs the same host-app id outside
  Flatpak. Move it where both can use it, call it once per process. AppImage installs without a
  matching desktop file need a test.
- `ashpd` 0.14.1 is already in `Cargo.lock` (via `crates/calling/Cargo.toml`); check in CI that its
  global-shortcuts feature exists at that version and pin the same version.

**5. Several IronTeams processes.** (design, structural, codebase-details, zoom-out)
- Each account window is its own process (`crates/session/EGM.md`, `instance.rs:1-21`). Two
  processes cannot both own a chord: the second `RegisterHotKey` fails; on the portal both share one
  app id. An account switch restarts the process, so registration must be redone.
- Required: one owner per machine (lock file or first process), or tie call chords to the process
  that has the call; raise belongs to the main window. Registration failure is non-fatal and shown
  in Settings.

**6. No feedback while IronTeams is in the background.** (design, comprehension)
- A blind toggle drifts: the user thinks they are muted and is not. After each action show a short
  notification or on-screen message ("Microphone off", "Camera on"). Pressing a key with no call, or
  with nothing ringing, should say "No call" rather than do nothing.
- Name the action "Microphone", not "Mute": the tray's "Mute" means notifications
  (`crates/tray/src/menu.rs:5-10, 34-39`).

**7. "Answer" is several actions.** (codebase-details, comprehension, design, zoom-out)
- `DirectCallCmd` has accept with video, accept audio, accept and hold, accept and end
  (`backend/call_direct.rs:297-316`). A global answer must be audio only and never turn the camera
  on; the brief must say what happens with a second call during a call.
- Zoom-out ranks the actions: microphone (clear value), decline (cheap), camera (marginal), answer
  (lowest value, highest risk: an accidental key opens the microphone). The ringing desktop card
  already floats above all windows on all three systems with Accept and Decline
  (`crates/ironteams/src/desktop_cards/mod.rs`).

**8. Platform details that cannot be tested live here.** (design, structural, codebase-details,
implementation-readiness, inventive-catalyst)
- Windows: `WM_HOTKEY` arrives on the registering thread's message loop; winit owns the main loop, so
  a dedicated thread (as `tray` does with `windows_sys`) is needed. Receiving a hotkey normally lets
  the app take focus; check it.
- macOS: Carbon `RegisterEventHotKey` needs no Accessibility permission (event taps and global
  monitors do). Hotkeys may not fire under Secure Input. The app's chord model is Ctrl, Alt, Shift
  only (`shortcut_keys.rs`, `Chord`); macOS needs a Cmd decision. It must run on the main thread
  under winit, which is untested.
- Wayland raise: a background app needs an activation token. `UiHandle::raise` already notes Wayland
  may refuse (`ui.rs:1446`, `tray_wiring.rs:226-233`). Check on KDE whether the portal's `Activated`
  signal carries one; without it KWin only flashes the taskbar.
- CI runners cannot press a global key. Only registration, failure and dispatch can be tested there;
  Windows and macOS CI runs only on manual dispatch (`.github/workflows/ci.yml:11`).

**9. Where the code lives.** (structural, design, implementation-readiness)
- A pure core compiled on every OS (action list, chord parse and format, defaults, conflict rules,
  per-OS key names, a `Registrar` trait, state-to-action mapping) that Linux CI tests; thin per-OS
  backends behind `cfg(target_os)`; actions sent on a channel like `TrayEvent`, wired in
  `crates/ironteams/src` next to `tray_wiring.rs` using existing commands
  (`Cmd::DirectCall(Accept{video}|Decline)` already driven off the UI thread from
  `backend/cards.rs:351-362`; `CallCmd::ToggleMute`, `ToggleCamera` in `call/cmd.rs`).
- Call actions are `cfg(feature = "calls")`; raise works without it.
- Settings stored per machine in `shortcuts.json` with defaults for missing fields, so an older app
  ignores new keys.

### Minor

- Reuse: launching `ironteams` again already raises the running window on all three systems
  (`instance.rs`, `main.rs` near 710). Any user can bind a desktop shortcut to `ironteams` today.
- Extra actions worth considering: "take back control" during remote control
  (`docs/protocol-calls.md:1031-1036`), a safety action. Global push-to-talk needs key-release
  events, which `RegisterHotKey` lacks; leave it out of v1.
- Observability: log per action whether registration succeeded and the reason kind (taken, no
  portal, denied in the KDE dialog, session lost), and each activation with the call state found;
  include the state in the diagnostic bundle. Add a "Press the shortcut to check it" test in
  Settings so the friend and any user can confirm it works.
- The friend needs a written checklist: register, fire with another app in front, change key,
  conflict, restart.
- RTL: only the Settings row text; every new label needs Egyptian Arabic.

### Contradictions and transforms

| Contradiction | Transform | Trade-off |
| --- | --- | --- |
| Teams-like keys vs. not stealing keys system-wide | Separate by time: grab call keys only during a call or ring; raise always on with a rare default | Not possible on the Linux portal if it cannot release; Linux defaults differ |
| "Changeable in IronTeams" vs. the portal owns the binding | Inversion: show the desktop's key and open the desktop's settings on Linux; own picker on Windows and macOS | Two settings UIs |
| Three platforms now vs. two untestable | Pure core tested on Linux; thin backends; Windows and macOS off by default until the friend's check, or a maintained cross-platform crate | A new dependency, or more hand-written FFI |
| Global key vs. no global key needed | Routes with no grab: the ringing card (exists), tray items during a call, binding `ironteams` from the desktop, the hardware mic-mute key with a "your microphone is muted on this computer" notice | GNOME has no tray without an extension; cpal on ALSA cannot read PipeWire mute |

**Ideal Final Result:** during a call, the microphone toggles from anywhere with a key the user
already has or one that exists only for the call, with visible feedback; outside calls IronTeams
holds no keys.

### Where the reviewers disagree

- **Platforms in v1.** Zoom-out and implementation-readiness: Linux first, Windows and macOS after
  the Linux slice proves the shape (and after calls work there). Structural: all three may ship in one
  release but as separate PRs, each revertable. Design: Windows and macOS off by default until the
  friend's check.
- **Dependency.** Structural: hand-written FFI (`windows_sys` already used by `tray`, Carbon through
  `extern "C"`), no large crate. Inventive-catalyst: a maintained crate such as `global-hotkey`
  (RegisterHotKey and Carbon), so untested code is someone else's tested code. Implementation-
  readiness: the brief must name the dependency; the implementer must not choose it.
- **Crate.** Structural: a new crate (for example `crates/hotkeys`), because `tray` has its own
  lifecycle and is used by `ironteams-cli`. Design: inside `tray`.
- **Command route.** Zoom-out: add `--mute`, `--camera`, `--decline` verbs to the single-instance
  socket so the user binds desktop keys to commands, no portal needed. Codebase-details: the socket's
  stated rule is that nothing crossing it reads or changes data (`instance.rs:18-21`); adding call
  actions changes that, and "answer" would let any local process open the microphone.

## Goals vs. Non-Goals

* **In-Scope Goals:**
  * Global microphone toggle and decline; camera and audio-only answer if kept after review; raise
    window.
  * Defaults that do not clash with IronTeams' own keys or common app keys, or no defaults.
  * Linux portal backend with the real key shown and the desktop's settings opened; hidden section
    where no backend works.
  * Windows and macOS backends with in-app key capture, shown only where calls work.
  * Visible feedback after every global action; "No call" when nothing applies.
  * One owner per machine across account processes.
  * Per-action registration state in Settings, logs and the diagnostic bundle.
* **Out-of-Scope Non-Goals:**
  * Global push-to-talk.
  * Event taps or any route needing macOS Accessibility or Input Monitoring.
  * Typed key names.
  * Rebinding in-window keys as part of this work.
  * Global keys outside calls other than raise.

## Alternatives Weighed

* **Teams-like Ctrl+Shift defaults, global.** Rejected in review: clashes with dictation, in-call
  keys and browser keys.
* **Register once for the whole session.** Open on Linux (may be forced by the portal); rejected on
  Windows and macOS in favour of registering only during calls.
* **In-app rebind on Linux.** Rejected: the desktop owns the binding.
* **Command verbs on the single-instance socket.** Open (zoom-out); conflicts with the socket's
  stated safety rule; never for answer.
* **Tray menu call items, ringing card, hardware mic-mute notice.** Open as fallbacks that need no
  grab; the ringing card already exists.
* **Event taps on macOS.** Rejected: need a privacy permission.
* **Cross-platform hotkey crate vs. hand-written FFI.** Open.
* **All three platforms in one PR.** Rejected in review: a bad backend must be revertable alone.

## Key Decisions & Staging for Next Steps

### Carried forward from the author (with review flags)

1. All three systems together. *Flag: calls may be compile-only on Windows and macOS; separate PRs;
   consider off by default there until checked.*
2. Mute, camera, answer, decline, raise. *Flag: answer is audio only or dropped; camera marginal.*
3. Teams-like defaults, changeable. *Flag: the defaults clash; not changeable in-app on Linux.*

### Must be decided before `/egm:egm-draft`

- The default chords (or none) per platform.
- Whether answer is in v1, and as audio only.
- Whether call keys register only during calls where the platform allows.
- Linux behaviour if the portal cannot release a binding.
- Dependency: hand-written FFI or a named crate; new crate or `tray`.
- Whether Windows and macOS call actions ship now, given the README platform table.
- Ownership across account processes.

### Staging

- **Spike on KDE (author, live):** portal version and availability, `BindShortcuts`,
  `ListShortcuts` across restart, release or rebind within a session, whether `Activated` arrives
  with another app focused and whether it carries an activation token (raise or taskbar flash),
  confirm dialog wording, AppImage host-app id.
- **PR 0:** move host-app registration out of the `calls` feature.
- **PR 1:** pure core, settings section, feedback messages, wiring to existing commands (Linux CI
  tests).
- **PR 2:** Linux portal backend.
- **PR 3:** Windows backend (dedicated message-loop thread).
- **PR 4:** macOS backend (Carbon, main thread).
- **PR 5:** docs (README, `plans/beyond-teams.md` B7, the new crate's `EGM.md`, `crates/EGM.md`).
- Friend's checklist for PRs 3 and 4 before the switch is on by default.

### Decided after the review (2026-12-17, author)

- Defaults are Ctrl+Alt+Shift + letter: M mute, O camera, A answer (audio only), D decline, T bring the window up. All changeable; in-app keys stay as they are.
- All three systems are built together, as first decided (one PR per system); Windows and macOS are verified in CI and by a tester on those systems.
- Every global action shows feedback (for example "Microphone off").
