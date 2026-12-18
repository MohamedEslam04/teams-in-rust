# hotkeys

## Overview
IronTeams global shortcuts: five actions (microphone, camera, answer audio only, decline, raise the window) on keys that work while another app is in front (docs/designs/global-shortcuts.md). The pure part (combinations, defaults, rules, what a press does) is compiled and tested on every system; two backends hand presses to a callback: `native` (the `global-hotkey` crate: Windows `RegisterHotKey`, macOS Carbon `RegisterEventHotKey`, X11 `XGrabKey`) and, on Linux, `portal` (the XDG GlobalShortcuts portal through `ashpd`). No UI, no files: the app (`ironteams/src/global_keys.rs`) stores the choices and runs the commands.

## Interface
- `Action {Microphone, Camera, Answer, Decline, Raise}`: `ALL`, `id` (`microphone`, `camera`, `answer`, `decline`, `raise`), `from_id`, `default_combo` (Ctrl+Alt+Shift with M, O, A, D, T), `describe` [lib.rs].
- `Bindings`: `default`, `from_saved(map, in_app, os)` (bad, refused or clashing saved keys ignored; swaps work), `get`, `owner`, `is_custom`, `customized`, `rebind(action, combo, in_app, os) -> Result<(), Reject>`, `reset`, `reset_all`, `overrides` (what is saved) [lib.rs].
- `Route {Native, Portal {x11_fallback}, None}`, `route(os, wayland, x11)`, `current_route()` (reads `WAYLAND_DISPLAY`, `DISPLAY`), `on_by_default(route)` (only `Native`), `Status {Active(keys), Taken, NotBound, Failed}` [lib.rs].
- `combo`: `Os {Linux, Windows, Mac}` (`current`), `Key {Letter, Digit, F}`, `Combo {ctrl, alt, shift, sup, key}` (`parse`, `Display` = saved form "Ctrl+Alt+Shift+Super+M", `display(os)` with Option/Cmd on macOS and Win on Windows, `portal_trigger` "CTRL+ALT+SHIFT+m", `hotkey`), `from_event(key, ctrl, alt, shift, meta, os)` (a Settings key press; undoes Slint's macOS Cmd/Control swap and the Option characters of the US layout, and shifted digits), `Reject {Wait, Unsupported, TooFew, System, InApp, Taken(Action)}` with `code`, `check(combo, in_app, os)` [combo.rs].
- `dispatch(action, CallView) -> Outcome {command, notice}`; `CallView {in_call, muted, camera_on, camera_usable, ring}`, `Ring {None, Ringing, WhileInCall}`, `Command {ToggleMute, ToggleCamera, AnswerAudio, Decline, Raise}`, `Notice` with `code` (`mic-on`, `mic-off`, `camera-on`, `camera-off`, `no-call`, `no-camera`, `no-ring`, `answering`, `declined`, `answer-in-window`) [dispatch.rs].
- `native::Native`: `new(sink)` (fails on Linux when no X server answers), `apply(&[(Action, Combo)], os) -> Vec<(Action, Status)>`, `clear` [native.rs].
- `portal` (Linux): `start(rt, app_id, Vec<Wanted {action, description, preferred}>, events) -> Control` (`configure`, `stop`; dropping it stops), `Event {Unavailable, Bound {statuses, configurable}, Denied, Failed, Pressed}`, `statuses(actions, bound)` [portal.rs].

## Invariants
- A global combination is a letter, digit or F1 to F12 with at least two modifiers, never one of the window's chords (`in_app`), never on the short per-system list, never another action's [combo.rs:check, lib.rs:rebind].
- Answer is audio only; with another call on (`Ring::WhileInCall`) it never answers, it raises the window with `answer-in-window`. Decline works on every ring. Raise has no notice [dispatch.rs].
- `Native` must be made and used on the UI thread (Windows delivers `WM_HOTKEY` to that thread's message loop; Carbon runs on the main run loop). Presses go to the callback of the first `Native::new` in the process; `apply` lets go of every key before registering; `clear` empties the routes, so no press arrives while nothing is registered [native.rs].
- The portal session registers the host app id first, listens for `Activated` and `ShortcutsChanged` before `BindShortcuts`, reports `Denied` for a cancelled dialog, and closes the session on stop, failure or drop. `configurable` is portal version 2 or newer [portal.rs].

## Side Effects
- Windows: a hidden message-only tool window and `RegisterHotKey` per key. macOS: a Carbon event handler and `RegisterEventHotKey` per key. X11: global-hotkey's thread with its own X connection (polls every 50 ms) and `XGrabKey` on the root window; `x11rb::connect` once to see that an X server answers [native.rs].
- Linux portal: D-Bus session bus through ashpd (zbus 6, tokio): `org.freedesktop.host.portal.Registry.Register`, `GlobalShortcuts.CreateSession`, `BindShortcuts`, `ConfigureShortcuts`, `Session.Close`; the desktop may show its confirmation dialog [portal.rs].
- Logging: `global shortcuts:` lines for a failed registration (warn), a press of no action (debug), refused host registration (info). Action ids and error kinds only.

## Verification
- Run: `cargo test -p hotkeys`
