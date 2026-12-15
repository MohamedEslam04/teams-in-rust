# ui/desktop_call

## Overview
The desktop call window (docs/designs/desktop-call-window.md): a small window above other apps while a call runs and the main window is out of sight (minimized or closed to the tray). Only slice 1 exists so far: the pure rules in `state.rs`, with no Slint, no window and no caller (the `mod state;` line carries `#[cfg_attr(not(test), expect(dead_code))]`, which slice 2 removes when it wires the rules in; an unfulfilled `expect` fails clippy, so it cannot be forgotten). The window itself (`window.rs`, `desktop_call_window.slint`), the latches, the tray way back and the video cost changes come with slices 0, 2 and 3.

Files:
- `state.rs`: Pure rules and their table tests. `float_state` (when it shows), `choose` (what it shows), `Dwell` (which person), `capable`, `desktop_call_switch`, `top_right`.

## Interface
- `[state.rs:FloatInputs]` pub struct<'a> { mode: Option<Mode>, phase: &str, held, setting_on, dismissed, failed, capable, ending, linux, own_sharing, others_share, presenter: &str, share_popout_open }; everything the show rule and the content choice read, filled by the UI thread from `window_watch::Mode`, `CallStore` and the window's own latches. `mode` `None` counts as in sight
- `[state.rs:float_state]` pub fn(&FloatInputs) -> bool; true when the main window is `Minimized` or `Hidden`, the phase is `lobby`, `connected` or `reconnecting` (or `ending`: the call ended less than `ENDED_FOR` ago while the window showed), the setting is on, nothing dismissed or failed it, and the system is `capable`. `held` and the share inputs do not matter; prejoin, connecting and ended (not ending) never show
- `[state.rs:Shown]` pub enum { Lobby, Ended, Held, Bar, Share { presenter }, Person { mri, video } }; an empty `mri` means nobody is known
- `[state.rs:choose]` pub fn(&FloatInputs, person: Option<(&str, bool)>) -> Shown; first match wins: phase `lobby`, `ending` (Ended), Linux and own share (Bar, before every rule that can show a face, also while held), held, someone else's share with the pop-out closed (Share), else the person (their MRI and whether their camera sends)
- `[state.rs:Dwell]` pub struct (Default); `pick(&mut self, people: &[&str], now: Instant) -> Option<String>` takes the MRIs of `CallStore.mini-people` (latest speaker first) and returns the person to show: a new first entry replaces the shown one only after leading for `DWELL` (2.5 s, a lead lost in between restarts the count), at once when nobody is shown or the shown person left; `None` for an empty list. The dwell belongs to this window only (`CallMini` and `mini_people` stay unchanged)
- `[state.rs:DWELL/ENDED_FOR]` pub const Duration = 2.5 s / 3 s
- `[state.rs:capable]` pub fn(Os, main_on_x11: bool) -> bool; Windows and macOS always, Linux only when the main window runs on X11 (an X11 session or XWayland), anything else never
- `[state.rs:desktop_call_switch]` pub fn(Option<&OsStr>) -> bool; false for `off`, `0`, `false` or `no` in any case (`IRONTEAMS_DESKTOP_CALL`), true for unset, anything else and non-text values
- `[state.rs:top_right]` pub fn(Rect, (u32, u32), margin: u32) -> (i32, i32); the top-left corner of a window of that size in the top-right corner of the work area, physical pixels (callers pass `geometry::work_area`, the scaled size and the scaled `geometry::MARGIN`)

## Invariants
- Pure: nothing here reads the environment, the clock (callers pass `Instant`) or Slint.
- One floating call at a time: this window shows only while the main window is out of sight, `CallMini` only inside it (D1).
- The call never depends on the window: a window failure sets the `failed` input and closes it, nothing else (slice 2).
- Live behaviour (P1 above-other-apps on KWin 6, P2 under 1 s, P4 raise on Back to call, P6 capture exclusion, P7 RSS and CPU) is UNVERIFIED until the slice that adds the window is checked live.

## Verification
- Run: `cargo test -p ironteams desktop_call` (CI only on this project: push to a `feat/**` branch)
