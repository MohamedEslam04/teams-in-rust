# ui/desktop_call

## Overview
The desktop call window (docs/designs/desktop-call-window.md): a small window above other apps while a call runs and the main window is out of sight (minimized or closed to the tray). Slices 1 and 2 exist: the pure rules (`state.rs`), the module root that applies them (`../desktop_call.rs`) and the window itself (`window.rs`, `ui/organisms/desktop_call_window.slint`), which hosts the floating call (`CallMini`, `hosted`), so it looks and reads as the one inside the app. Drag and the saved position are slice 3 (not here: the window always opens top right).

Files:
- `../desktop_call.rs` (module root): thread-local state (`Local`: `dismissed`, `failed`, `ending` and its run counter, the `Dwell`, what the open window shows, its lines and its meeting view; `SETTING_ON`, `SWITCH_ON`, `NEXT_WINDOW`, `LOOK`), the entry points the rest of the app calls, `evaluate` (reads `window_watch::current_mode()`, `CallStore` and the latches, applies `state::float_state` and `state::choose`, opens, fills or closes the window) and the one-shot attributes hook.
- `state.rs`: Pure rules and their table tests. `float_state` (when it shows), `choose` (what it shows), `Dwell` (which person), `capable`, `desktop_call_switch`, `top_right`.
- `window.rs`: The `DesktopCallWindow` (thread-local, made on every open and dropped on close, so the attributes hook applies each time): `open` (made inside `as_call_window`, look applied, wired, filled, placed top right of the primary monitor's work area through the main window's winit handle, shown inside `as_call_window`), `close` (hidden at once, dropped by a zero-delay timer: the caller may be one of its own buttons), `fill` (copies what `CallMini` reads into the window's own `CallStore`; `mini-people` is a model of its own, updated in place; `slot-videos` is the main window's model itself), `set_pictures`, `apply_look`.

- `sticky.rs`: The window on every workspace: finds the native window after `show()` (a short timer: the event loop makes it later), then Windows styles (`WS_EX_TOOLWINDOW`, no `WS_EX_APPWINDOW`) or the macOS collection behaviour, on the UI thread. One WARN per run on a failure; the window stays.
- `sticky/linux.rs`: The Linux ways, on a thread of their own: `choose` (KWin, Sway, Hyprland or the X11 hints), the KWin script and its D-Bus calls, the Sway and Hyprland socket commands, the EWMH client messages.

## Interface
- `[desktop_call.rs:mode_changed]` pub(crate) fn(&AppWindow, Mode); called by `window_watch::apply` when the main window's mode changes
- `[desktop_call.rs:call_changed]` pub(crate) fn(&AppWindow); called at the end of `ui/call.rs` `set()` (every call update, at least once a second while a call runs)
- `[desktop_call.rs:setting_changed]` pub(crate) fn(&AppWindow, bool); the `desktop-call-window` settings command; `set_enabled(bool)` caches the setting when the local preferences are pushed
- `[desktop_call.rs:read_switch]` pub(crate) fn(Option<&OsStr>); `main.rs` passes `IRONTEAMS_DESKTOP_CALL` once at start (`state::desktop_call_switch`)
- `[desktop_call.rs:unavailable]` pub(crate) fn() -> &'static str; "" when the window can show, "wayland" (not `capable`: a native-Wayland main window) or "env" (`IRONTEAMS_DESKTOP_CALL=off`); pushed to `SettingsStore.desktop-call-unavailable`, which replaces the switch by a line
- `[desktop_call.rs:apply_look]` pub(crate) fn(&Look); called by `settings::push` beside `share_window::apply_look`; a window opened later gets the last look
- `[desktop_call.rs:back_to_call]` pub(crate) fn(&AppWindow); `tray_wiring::show_and_raise`, `CallStore.minimized = false`, clears `Dismissed`, closes the window (reason `restored`). The window's Back to call and the tray's Open during a call (`tray_wiring::open`) call it
- `[desktop_call.rs:call_running]` pub(crate) fn(&AppWindow) -> bool; phase lobby, connected or reconnecting
- `[desktop_call.rs:view_for_window]` pub(crate) fn() -> Vec<(String, TileRole)>; `(mri, Strip)` for each meeting person on the open window's tiles whose camera sends (`CallPerson.camera-on`): the shown one, or up to four in the `gallery` layout; `ui/call.rs` `view_now` sends it while the main window is out of sight
- `[desktop_call.rs:shown_lines]` pub(crate) fn() -> Lines; `Lines {remote, content, self_view}`, the lines the open window draws besides gallery slots: a 1:1 call's other side (whatever their camera) or the unasked stream a tile shows, someone else's share, our own camera (alone in the call). `ui/call.rs` `send_seen` marks them seen
- `[desktop_call.rs:frame]` pub(crate) fn(&AppWindow); called by `ui/call.rs` `call_video` after a SelfView, Remote or Content frame; copies the shown lines' pictures into the window's `CallStore` (no pixels copied). Gallery frames reach it through the shared `slot-videos` model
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
- `[sticky.rs:stick]` pub(super) fn(&DesktopCallWindow); called by `window::open` after `show()`, returns at once; does nothing under the testing backend
- `[sticky.rs:keep]` pub(super) fn(&DesktopCallWindow); called by `window::fill` (at least once a second in a call); Windows only: winit drops our styles whenever one of its own window flags changes
- Slint: `DesktopCallWindow.caption` (out): the translated window title, by which KWin, Sway and Hyprland find the window (winit cannot read a title back on X11)
- Slint: `DesktopCallStore` (global of the window: `shown` (person | share | bar | lobby | ended), `presenter`; callbacks `back()`, `hide()`, `layout-picked(string)` (written to the main window's `CallStore.mini-layout`)). Everything else is the window's own `CallStore`, whose `command` is forwarded to the main window's. `CallMini` has `hosted`, `shown`, `heading`, `status` and the callbacks `back`, `hide`, `layout-picked`; its children go in the tiles' place

## Invariants
- One floating call at a time: this window shows only while the main window is out of sight, `CallMini` only inside it (D1).
- The call never depends on the window: if `new()` or `show()` fails, one WARN and the `failed` latch keep it closed until the call ends; the window holds no call resource.
- `Dismissed` (Hide, or a window-manager close) is cleared only when the call stage is on screen (main window in sight and `CallStore.minimized` false), by Back to call, and when the call ends (with `failed`).
- "Call ended" shows for `ENDED_FOR` after the phase becomes `ended` while the window was open; restoring the main window closes it at once (a stale timer is ignored through the run counter).
- Linux, any own share: the bar. The window's `CallStore` then holds no picture, no person, no title (a 1:1 call's title is a name) and no held name, and the body starts as the bar before the first fill.
- Leave in a meeting always asks in the window (RD1), whatever "confirm leave" says (the window's own `SettingsStore.confirm-leave` is true); in a 1:1 call it hangs up at once. As in `CallMini`, a control that does not apply is greyed; in the lobby only Back, Hide and Leave show, and none once the call ended.
- `hosted` turns off `CallMini`'s own drag (`mini-dx`/`mini-dy`): moving the window is slice 3. The window is opaque, so its corners are square and it has no shadow.
- The attributes hook is process-wide but flag-gated: every other window (main, chat pop-out, share pop-out) keeps its attributes. Slint's winit backend runs the hook in `create_window_adapter`, i.e. inside `DesktopCallWindow::new()`; the native window is made later (at `show()`), from the attributes captured then.
- winit ignores `with_active(false)` on X11: whether the window takes the focus there is the window manager's call (P1).
- Every workspace, on Linux: KWin ignores the X11 hints (probed, KWin 6.8.4), so on KDE a script sets `onAllDesktops`. It matches our pid and the start of the caption, is written to `$XDG_RUNTIME_DIR/ironteams/`, stays loaded for 3 s (KWin may take the window in after the script ran), then is unloaded and deleted. Everything taken from the caption is escaped (`js_string`; `.` in Sway's expression). Hyprland's float and pin toggle, so its window list is read first.
- A way that fails falls back to the X11 hints. In a Flatpak only the hints are used: the sandbox reaches neither KWin nor the sockets, and its permissions are not widened, so on KDE, Sway and Hyprland the window stays on one workspace there. niri, river and COSMIC are not promised.
- macOS: ordinary Spaces only, not over another app's full screen.
- Live behaviour of the sticky window is UNVERIFIED everywhere but the KWin script itself (run by hand on KWin 6.8.4); Windows and macOS are compiled and unit-tested only.
- Live behaviour is UNVERIFIED: P1 (stays above native Wayland windows on KWin 6, takes no focus), P2 (on screen within 1 s), P4 (Back to call raises under focus-stealing prevention), P5 (`role=strip width=320` and `drawn_width=320` in a meeting), P6 (capture exclusion on Windows and macOS), P7b (RSS and CPU against the dev commit before slice 0). GNOME (OQ6) unchecked.

## Verification
- Run: `cargo test -p ironteams desktop_call` (CI only on this project: push to a `feat/**` branch); UI tests in `src/ui_tests/desktop_call.rs`. The X11 hints also run against openbox under Xvfb (an ignored test in `sticky/linux.rs`; the `check` job's "X11 window manager test" step, which does not fail the job)
