# ui/desktop_call

## Overview
The desktop call window (docs/designs/desktop-call-window.md): a small window above other apps while a call runs and the main window is out of sight (minimized or closed to the tray). Slices 1 and 2 exist: the pure rules (`state.rs`), the module root that applies them (`../desktop_call.rs`) and the window itself (`window.rs`, `ui/organisms/desktop_call_window.slint`). Drag and the saved position are slice 3 (not here: the window always opens top right).

Files:
- `../desktop_call.rs` (module root): thread-local state (`Local`: `dismissed`, `failed`, `ending` and its run counter, the `Dwell`, what the open window shows, its line and its meeting view; `SETTING_ON`, `SWITCH_ON`, `NEXT_WINDOW`, `LOOK`), the entry points the rest of the app calls, `evaluate` (reads `window_watch::current_mode()`, `CallStore` and the latches, applies `state::float_state` and `state::choose`, opens, fills or closes the window) and the one-shot attributes hook.
- `state.rs`: Pure rules and their table tests. `float_state` (when it shows), `choose` (what it shows), `Dwell` (which person), `capable`, `desktop_call_switch`, `top_right`.
- `window.rs`: The `DesktopCallWindow` (thread-local, made on every open and dropped on close, so the attributes hook applies each time): `open` (made inside `as_call_window`, look applied, wired, filled, placed top right of the primary monitor's work area through the main window's winit handle, shown inside `as_call_window`), `close` (hidden at once, dropped by a zero-delay timer: the caller may be one of its own buttons), `fill`, `set_video`, `apply_look`.

## Interface
- `[desktop_call.rs:mode_changed]` pub(crate) fn(&AppWindow, Mode); called by `window_watch::apply` when the main window's mode changes
- `[desktop_call.rs:call_changed]` pub(crate) fn(&AppWindow); called at the end of `ui/call.rs` `set()` (every call update, at least once a second while a call runs)
- `[desktop_call.rs:setting_changed]` pub(crate) fn(&AppWindow, bool); the `desktop-call-window` settings command; `set_enabled(bool)` caches the setting when the local preferences are pushed
- `[desktop_call.rs:read_switch]` pub(crate) fn(Option<&OsStr>); `main.rs` passes `IRONTEAMS_DESKTOP_CALL` once at start (`state::desktop_call_switch`)
- `[desktop_call.rs:unavailable]` pub(crate) fn() -> &'static str; "" when the window can show, "wayland" (not `capable`: a native-Wayland main window) or "env" (`IRONTEAMS_DESKTOP_CALL=off`); pushed to `SettingsStore.desktop-call-unavailable`, which replaces the switch by a line
- `[desktop_call.rs:apply_look]` pub(crate) fn(&Look); called by `settings::push` beside `share_window::apply_look`; a window opened later gets the last look
- `[desktop_call.rs:back_to_call]` pub(crate) fn(&AppWindow); `tray_wiring::show_and_raise`, `CallStore.minimized = false`, clears `Dismissed`, closes the window (reason `restored`). The window's Back to call and the tray's Open during a call (`tray_wiring::open`) call it
- `[desktop_call.rs:call_running]` pub(crate) fn(&AppWindow) -> bool; phase lobby, connected or reconnecting
- `[desktop_call.rs:view_for_window]` pub(crate) fn() -> Vec<(String, TileRole)>; `[(mri, Strip)]` while the open window shows a meeting person whose camera sends (`CallPerson.camera-on`), else empty; `ui/call.rs` `view_now` sends it while the main window is out of sight
- `[desktop_call.rs:shown_line]` pub(crate) fn() -> Option<Line>; `Line {Remote, Content, Gallery(usize)}`, the line the open window draws: a 1:1 call's other side (whatever their camera), a meeting person's gallery slot or the unasked stream their tile shows, someone else's share. `ui/call.rs` `send_seen` marks it seen
- `[desktop_call.rs:frame]` pub(crate) fn(&AppWindow); called by `ui/call.rs` `call_video` after a Remote, Content or Gallery frame; copies the shown line's picture into `DesktopCallStore.video` (no pixels copied)
- `[desktop_call.rs:window_attributes]` pub(crate) fn(WindowAttributes) -> WindowAttributes; installed process-wide on the backend selector in `main.rs`; returns the attributes untouched unless `NEXT_WINDOW` is set (only around the call window's `new()` and `show()`, `as_call_window`); then `with_active(false)`, no decorations, `AlwaysOnTop`, `with_content_protected(true)`, X11 `WindowType::Utility`, Windows `with_skip_taskbar(true)`
- `[state.rs:FloatInputs]` pub struct<'a> { mode: Option<Mode>, phase: &str, held, setting_on, dismissed, failed, capable, ending, linux, own_sharing, others_share, presenter: &str, share_popout_open }; everything the show rule and the content choice read. `mode` `None` counts as in sight
- `[state.rs:float_state]` pub fn(&FloatInputs) -> bool; true when the main window is `Minimized` or `Hidden`, the phase is `lobby`, `connected` or `reconnecting` (or `ending`), the setting is on, nothing dismissed or failed it, and the system is `capable`
- `[state.rs:Shown]` pub enum { Lobby, Ended, Held, Bar, Share { presenter }, Person { mri, video } }; an empty `mri` means nobody is known (an avatar with the call's title)
- `[state.rs:choose]` pub fn(&FloatInputs, person: Option<(&str, bool)>) -> Shown; first match wins: lobby, ending, Linux and own share (Bar), held, someone else's share with the pop-out closed, else the person
- `[state.rs:Dwell]` pub struct (Default); `pick(&mut self, people: &[&str], now: Instant) -> Option<String>`; a new leader replaces the shown person after `DWELL` (2.5 s), at once when nobody is shown or the shown person left
- `[state.rs:DWELL/ENDED_FOR]` pub const Duration = 2.5 s / 3 s
- `[state.rs:capable]` pub fn(Os, main_on_x11: bool) -> bool; Windows and macOS always, Linux only when the main window runs on X11 (`x11_window::main_on_x11`), anything else never
- `[state.rs:desktop_call_switch]` pub fn(Option<&OsStr>) -> bool; false for `off`, `0`, `false` or `no` in any case
- `[state.rs:top_right]` pub fn(Rect, (u32, u32), margin: u32) -> (i32, i32); physical pixels, no clamp (slice 3)
- Slint: `DesktopCallStore` (global of the window: `shown`, `name`, `photo`, `has-photo`, `initials`, `speaking`, `video`, `has-video`, `timer`, `muted`, `camera`, `can-camera`, `sharing`, `meeting`, `reconnecting`, in-out `confirming`; callbacks `command(name, arg)` (forwarded to the main window's `CallStore.command`; `share` gets `CallStore.share-arg()`), `back()`, `hide()`)

## Invariants
- One floating call at a time: this window shows only while the main window is out of sight, `CallMini` only inside it (D1).
- The call never depends on the window: if `new()` or `show()` fails, one WARN and the `failed` latch keep it closed until the call ends; the window holds no call resource.
- `Dismissed` (Hide, or a window-manager close) is cleared only when the call stage is on screen (main window in sight and `CallStore.minimized` false), by Back to call, and when the call ends (with `failed`).
- "Call ended" shows for `ENDED_FOR` after the phase becomes `ended` while the window was open; restoring the main window closes it at once (a stale timer is ignored through the run counter).
- Linux, any own share: the bar (no picture, no faces), and the body starts as the bar before the first fill.
- Leave in a meeting always asks in the window (RD1), whatever "confirm leave" says; in a 1:1 call it hangs up at once. A control that does not apply is not drawn.
- The attributes hook is process-wide but flag-gated: every other window (main, chat pop-out, share pop-out) keeps its attributes. Slint's winit backend runs the hook in `create_window_adapter`, i.e. inside `DesktopCallWindow::new()`; the native window is made later (at `show()`), from the attributes captured then.
- winit ignores `with_active(false)` on X11: whether the window takes the focus there is the window manager's call (P1).
- Live behaviour is UNVERIFIED: P1 (stays above native Wayland windows on KWin 6, takes no focus), P2 (on screen within 1 s), P4 (Back to call raises under focus-stealing prevention), P5 (`role=strip width=320` and `drawn_width=320` in a meeting), P6 (capture exclusion on Windows and macOS), P7b (RSS and CPU against the dev commit before slice 0). GNOME (OQ6) unchecked.

## Verification
- Run: `cargo test -p ironteams desktop_call` (CI only on this project: push to a `feat/**` branch); UI tests in `src/ui_tests/desktop_call.rs`
