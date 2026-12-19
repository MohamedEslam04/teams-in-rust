# Global shortcuts

* **Author:** Mohamed Eslam
* **Date:** 2026-12-18
* **Brief:** `docs/egm/concepts_brief_global_shortcuts.md` (local), "Decided after the review"
* **Code:** `crates/hotkeys` (new), `crates/ironteams/src/global_keys.rs`,
  `ui/stores/global_key_store.slint`, `ui/pages/settings_shortcuts.slint`,
  `crates/appearance/src/shortcuts.rs`

## What it does

Five keys that work while another app is in front:

| Action | Default | In a call / ringing | Otherwise |
| --- | --- | --- | --- |
| Microphone on or off | Ctrl+Alt+Shift+M | `CallStore` "mute", notice "Microphone off/on" | notice "No call" |
| Camera on or off | Ctrl+Alt+Shift+O | `CallStore` "camera", notice "Camera on/off"; "No camera in this call" without a video line | "No call" |
| Answer (audio only) | Ctrl+Alt+Shift+A | `DirectCallStore` "accept-audio", never the camera | "No incoming call" |
| Decline | Ctrl+Alt+Shift+D | `DirectCallStore` "decline" | "No incoming call" |
| Bring IronTeams up | Ctrl+Alt+Shift+T | the tray's Open (back to the call stage during a call) | same |

Ctrl+Alt+Shift is none of the window's keys (Ctrl+Shift+M/O/S/A/D stay as they are) and not a
common app key. On macOS the same keys read Ctrl+Option+Shift. Answer while another call is on
(call waiting, or a call in another account window) does not put that call on hold: it brings the
window up with "You're in a call. Answer the new one in IronTeams." Decline works on any ring.

Every press shows a short notice: a desktop notification (on Linux the next one replaces it) and
the window's banner for 3 s.

## Backends (`hotkeys::route`)

| Desktop | Backend | Keys changed |
| --- | --- | --- |
| Windows | `RegisterHotKey` (hidden window on the UI thread, winit's message loop) | in Settings |
| macOS | Carbon `RegisterEventHotKey` on the main run loop; no Accessibility or Input Monitoring permission | in Settings |
| Linux X11 | `XGrabKey` on its own thread | in Settings |
| Linux Wayland | XDG GlobalShortcuts portal (KDE; GNOME 48+). The desktop owns the keys; IronTeams suggests the defaults (`preferred_trigger`) and shows what the desktop gave | in the desktop's settings (button when the portal is version 2, a plain line otherwise) |
| Wayland, no portal, XWayland | `XGrabKey` through XWayland, with the line "these keys only work while an X11 app is in front" | in Settings |
| Wayland without XWayland, or no display | none: the section says so in one line, no controls | n/a |

The first three use the `global-hotkey` crate (tauri-apps, MIT or Apache-2.0, 0.11.0 released in
2026, maintained with tauri; its dependencies are versions the tree already builds). The portal
uses `ashpd` 0.14.1 with the same features as `calling` plus `global_shortcuts`. Before global-
hotkey starts on Linux the app checks that an X server answers, since the crate's X11 thread ends
silently without one.

Defaults: on where IronTeams grabs the keys (nothing is asked); off on Wayland until the user
turns them on, so KDE's confirmation dialog appears when asked for, never at start.

## Rules (`hotkeys::combo::check`, `Bindings::rebind`)

* A letter, a digit or F1 to F12, with at least two of Ctrl, Alt, Shift, Win/Super/Cmd.
* Not another global shortcut's keys ("Already used by Camera on or off.").
* Not a chord IronTeams' window uses (its rebindable shortcuts as bound now, the reserved ones,
  Ctrl+Shift+1 to 9), since a global grab would take it from the window.
* Not on a short per-system list (Ctrl+Alt+T/L/D and the text consoles on Linux, Win+Ctrl+D and
  others on Windows, the screenshot and lock keys on macOS).
* After registering, the system's own answer per key: "Another app already uses these keys".

While a Settings row waits for new keys the native keys are let go (at most 30 s), so pressing
the current keys reaches the row.

## Storage and processes

`global-shortcuts.json` in the config folder: `enabled` (`None` until the user chooses) and the
changed keys. A file of its own, not a field of `shortcuts.json`, because an older IronTeams
rewrites that file with only the fields it knows.

Each account window is its own process. The first to lock `global-shortcuts.lock` in the config
folder holds the keys; the others show "Another IronTeams window has these shortcuts. They act on
that window's calls." and try again every minute. Known limit: a call in another account's window
is not reached by the keys.

## Tests

`cargo test -p hotkeys`: parsing and formatting, macOS Cmd/Control and Option characters, clash
rules, saved changes (including swaps), routes, dispatch for every call state, the portal's
statuses. `appearance`: the file loads leniently. `ironteams`: the defaults against the window's
chords, Slint's F-key names, status words.

## Not tested live

CI cannot press a global key. Not tried on a real desktop yet:

* Linux: X11 grab and press; the KDE portal dialog, `ShortcutsChanged`, Configure; GNOME 48;
  raise on Wayland (no activation token is passed, KWin may only flash the taskbar).
* Windows: `RegisterHotKey` presses with another app in front; whether a toast per press is too
  much.
* macOS: Carbon presses, Secure Input (password fields) blocking them, the Option characters in
  the capture row on non-US layouts.

Friend's checklist (Windows, macOS): turn on, press each key with another app in front during a
call and while ringing, change a key, pick a taken one, restart.

## Left out

Global push-to-talk (needs key release on every backend), "take back control" during remote
control, in-app rebinding refusing a global shortcut's keys (the window's rows do not know them
yet), passing the portal's activation token to raise on Wayland.
