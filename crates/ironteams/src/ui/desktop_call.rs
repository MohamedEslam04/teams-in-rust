//! The desktop call window (docs/designs/desktop-call-window.md): a small window above other
//! apps while a call runs and the main window is out of sight (minimized, or closed to the tray).
//! `CallMini` keeps the in-app case; this window only shows while the main window is out of
//! sight, so one floating call shows at a time.
//!
//! The pure rules are in `state.rs` (when it shows, what it shows, the speaker dwell); the window
//! itself in `window.rs`. Three events re-evaluate the rules: the main window's mode
//! ([`mode_changed`], from `window_watch`), every call update ([`call_changed`], from
//! `ui/call.rs`) and the setting ([`setting_changed`]). The call never depends on the window:
//! a window that cannot be made leaves the call as it is and stays closed until the call ends.

mod state;
mod window;

use crate::backend::call::view_plan::TileRole;
use crate::backend::settings::Look;
use crate::desktop_cards::select::Os;
use crate::window_watch::{Mode, current_mode};
use crate::{AppWindow, CallPerson, CallStore};
use slint::winit_030::winit::window::WindowAttributes;
use slint::{ComponentHandle, Model};
use state::{FloatInputs, Shown};
use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::time::Instant;

/// The received line the window draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Line {
    /// The other side of a 1:1 call, or a meeting's unasked stream.
    Remote,
    /// Someone else's shared screen.
    Content,
    /// A meeting gallery slot (0-based).
    Gallery(usize),
}

/// The window's own state on the UI thread.
#[derive(Default)]
struct Local {
    /// Hide (or a window-manager close) was used and the call stage has not been on screen since.
    dismissed: bool,
    /// The window could not be made during this call.
    failed: bool,
    /// The call ended while the window showed: "Call ended" stays for `state::ENDED_FOR`.
    ending: bool,
    /// Counts the "Call ended" timers, so one started before the window closed does nothing.
    ending_run: u64,
    dwell: state::Dwell,
    /// What the open window shows (`None`: closed).
    shown: Option<Shown>,
    /// The line it draws, if any.
    line: Option<Line>,
    /// The meeting camera it asks for while the main window is out of sight.
    view: Vec<(String, TileRole)>,
    /// The call's phase at the last look (to see it end).
    phase: String,
    /// "not available" was logged for this call.
    told_unavailable: bool,
    /// The main window, for the window's buttons and the "Call ended" timer.
    app: Option<slint::Weak<AppWindow>>,
}

thread_local! {
    static LOCAL: RefCell<Local> = RefCell::default();
    /// The setting (Settings > Calls > Call window), as the local preferences were pushed.
    static SETTING_ON: Cell<bool> = const { Cell::new(true) };
    /// `IRONTEAMS_DESKTOP_CALL` does not turn it off.
    static SWITCH_ON: Cell<bool> = const { Cell::new(true) };
    /// The window being made now is the call window ([`window_attributes`]).
    static NEXT_WINDOW: Cell<bool> = const { Cell::new(false) };
    /// The look Settings applied last, for a window opened later (each window has its own `Theme`).
    static LOOK: RefCell<Option<Look>> = const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// Tests: whether the system can have the window (any CI system can, when a test says so).
    static TEST_CAPABLE: Cell<bool> = const { Cell::new(false) };
}

/// Reads `IRONTEAMS_DESKTOP_CALL` once at start: `off`, `0`, `false` or `no` turn the window off
/// for the run.
pub(crate) fn read_switch(v: Option<&OsStr>) {
    let on = state::desktop_call_switch(v);
    if !on {
        tracing::info!("desktop call window off for this run (IRONTEAMS_DESKTOP_CALL)");
    }
    SWITCH_ON.with(|s| s.set(on));
}

/// The setting as the local preferences say (pushed with them).
pub(crate) fn set_enabled(on: bool) {
    SETTING_ON.with(|s| s.set(on));
}

/// The setting was switched in Settings: the window follows at once.
pub(crate) fn setting_changed(app: &AppWindow, on: bool) {
    set_enabled(on);
    evaluate(app);
}

/// Whether the main window can have a desktop window: Windows and macOS, and Linux while the
/// main window runs on X11 (an X11 session, or XWayland).
fn capable() -> bool {
    if cfg!(test) {
        return test_capable();
    }
    #[cfg(target_os = "linux")]
    let x11 = crate::x11_window::main_on_x11();
    #[cfg(not(target_os = "linux"))]
    let x11 = false;
    state::capable(Os::current(), x11)
}

#[cfg(test)]
fn test_capable() -> bool {
    TEST_CAPABLE.with(Cell::get)
}

#[cfg(not(test))]
fn test_capable() -> bool {
    false
}

/// Why the window cannot show in this run, for Settings: "" (it can), "wayland" or "env".
pub(crate) fn unavailable() -> &'static str {
    if !capable() {
        "wayland"
    } else if !SWITCH_ON.with(Cell::get) {
        "env"
    } else {
        ""
    }
}

/// Settings applied a new look: the window, open or opened later, follows it.
pub(crate) fn apply_look(lk: &Look) {
    LOOK.with(|l| *l.borrow_mut() = Some(lk.clone()));
    window::apply_look(lk);
}

/// The main window's mode changed (`window_watch`).
pub(crate) fn mode_changed(app: &AppWindow, _mode: Mode) {
    evaluate(app);
}

/// The call changed (`ui/call.rs`, at the end of every call update: at least once a second while
/// a call runs, since the timer pushes it).
pub(crate) fn call_changed(app: &AppWindow) {
    evaluate(app);
}

/// A call is in the lobby, connected or reconnecting.
pub(crate) fn call_running(app: &AppWindow) -> bool {
    let phase = app.global::<CallStore>().get_phase();
    matches!(phase.as_str(), "lobby" | "connected" | "reconnecting")
}

/// Back to call (the window's button, and the tray's Open during a call): the main window on
/// the call stage, raised; the desktop window closes.
pub(crate) fn back_to_call(app: &AppWindow) {
    crate::tray_wiring::show_and_raise(app);
    app.global::<CallStore>().set_minimized(false);
    LOCAL.with(|l| l.borrow_mut().dismissed = false);
    close("restored");
}

/// Hide (the button, or a window-manager close): the window closes and stays closed until the
/// call stage is on screen again. The call goes on.
fn hide() {
    LOCAL.with(|l| l.borrow_mut().dismissed = true);
    close("dismissed");
}

/// Who the window asks to see in a meeting while the main window is out of sight: the shown
/// person at the `Strip` size when their camera sends, else nobody (`ui/call.rs` `view_now`).
pub(crate) fn view_for_window() -> Vec<(String, TileRole)> {
    LOCAL.with(|l| l.borrow().view.clone())
}

/// The line the open window draws, if any (`ui/call.rs` `send_seen`).
pub(crate) fn shown_line() -> Option<Line> {
    LOCAL.with(|l| l.borrow().line)
}

/// A new frame arrived on some line: the window follows when it draws that line.
pub(crate) fn frame(app: &AppWindow) {
    let Some(line) = shown_line() else {
        return;
    };
    let (video, has_video) = picture(&app.global::<CallStore>(), line);
    window::set_video(video, has_video);
}

/// The picture of `line` in the main window's `CallStore`.
fn picture(s: &CallStore, line: Line) -> (slint::Image, bool) {
    match line {
        Line::Remote => (s.get_remote_video(), s.get_has_remote_video()),
        Line::Content => (s.get_content_video(), s.get_has_content()),
        Line::Gallery(i) => s
            .get_slot_videos()
            .row_data(i)
            .map_or((slint::Image::default(), false), |v| (v.frame, v.shown)),
    }
}

/// The line that draws `p`, the shown person: a 1:1 call's other side is the remote line; a
/// meeting person their gallery slot, else the unasked stream when their tile shows it. Never
/// our own camera.
fn person_line(p: &CallPerson, meeting: bool) -> Option<Line> {
    if p.me {
        None
    } else if !meeting {
        Some(Line::Remote)
    } else if let Ok(i) = usize::try_from(p.gallery_slot - 1) {
        Some(Line::Gallery(i))
    } else {
        p.video.then_some(Line::Remote)
    }
}

/// The name of what the window shows, for the log.
fn kind(shown: &Shown) -> &'static str {
    match shown {
        Shown::Lobby => "lobby",
        Shown::Ended => "ended",
        Shown::Held => "held",
        Shown::Bar => "bar",
        Shown::Share { .. } => "share",
        Shown::Person { .. } => "person",
    }
}

/// Reads everything the rules need and opens, fills or closes the window.
fn evaluate(app: &AppWindow) {
    let s = app.global::<CallStore>();
    let mode = current_mode();
    let phase = s.get_phase();
    let in_sight = !matches!(mode, Some(Mode::Minimized | Mode::Hidden));
    let stage_on_screen = in_sight && !s.get_minimized();
    let call_over = matches!(phase.as_str(), "ended" | "");
    let open = window::is_open();
    let capable = capable();
    let start_ending = LOCAL.with(|l| {
        let mut l = l.borrow_mut();
        l.app = Some(app.as_weak());
        let was_on = matches!(l.phase.as_str(), "lobby" | "connected" | "reconnecting");
        l.phase = phase.to_string();
        if stage_on_screen {
            l.dismissed = false;
        }
        let start = call_over && was_on && open && !l.ending;
        if call_over {
            // The call ended: the next call starts with neither latch.
            l.dismissed = false;
            l.failed = false;
            l.told_unavailable = false;
            l.dwell = state::Dwell::default();
        }
        if start {
            l.ending = true;
        }
        let call_on = matches!(phase.as_str(), "lobby" | "connected" | "reconnecting");
        if !capable && call_on && !l.told_unavailable && !in_sight {
            l.told_unavailable = true;
            tracing::info!("desktop call window unavailable: main window on native Wayland");
        }
        start
    });
    if start_ending {
        start_ending_timer();
    }
    let meeting = s.get_kind() == "meeting";
    let others_share = super::call::shared(&s);
    let presenter = super::share_window::who(&s);
    let (setting_on, dismissed, failed, ending) = LOCAL.with(|l| {
        let l = l.borrow();
        (
            SETTING_ON.with(Cell::get) && SWITCH_ON.with(Cell::get),
            l.dismissed,
            l.failed,
            l.ending,
        )
    });
    let inputs = FloatInputs {
        mode,
        phase: &phase,
        held: s.get_held(),
        setting_on,
        dismissed,
        failed,
        capable,
        ending,
        linux: cfg!(target_os = "linux"),
        own_sharing: s.get_sharing(),
        others_share,
        presenter: &presenter,
        share_popout_open: super::share_window::is_open(),
    };
    if !state::float_state(&inputs) {
        if open {
            let reason = if in_sight {
                "restored"
            } else if !setting_on {
                "setting"
            } else if dismissed {
                "dismissed"
            } else if failed {
                "failed"
            } else {
                "ended"
            };
            close(reason);
        }
        return;
    }
    // The shown person: the first of the floating call's people after the dwell.
    let people: Vec<CallPerson> = s.get_mini_people().iter().collect();
    let ids: Vec<&str> = people.iter().map(|p| p.id.as_str()).collect();
    let picked = LOCAL.with(|l| l.borrow_mut().dwell.pick(&ids, Instant::now()));
    let person = picked.and_then(|id| people.into_iter().find(|p| p.id == id));
    let has_remote = s.get_has_remote_video();
    let wanted = person.as_ref().map(|p| {
        let video = if meeting {
            p.camera_on
        } else {
            p.video && has_remote
        };
        (p.id.as_str(), video)
    });
    let shown = state::choose(&inputs, wanted);
    let line = match &shown {
        Shown::Share { .. } => Some(Line::Content),
        Shown::Person { .. } => person.as_ref().and_then(|p| person_line(p, meeting)),
        _ => None,
    };
    let view = match &shown {
        Shown::Person { mri, video: true } if meeting && !mri.is_empty() => {
            vec![(mri.clone(), TileRole::Strip)]
        }
        _ => Vec::new(),
    };
    let fill = window::Fill {
        shown: &shown,
        person: person.as_ref(),
        line,
        meeting,
    };
    if !open {
        let reason = if mode == Some(Mode::Hidden) {
            "tray"
        } else {
            "minimized"
        };
        if let Err(e) = window::open(app, &fill) {
            tracing::warn!(error = %e, "desktop call window could not be opened; it stays closed for this call");
            LOCAL.with(|l| l.borrow_mut().failed = true);
            return;
        }
        tracing::info!(
            reason,
            content = kind(&shown),
            protected = if cfg!(any(windows, target_os = "macos")) {
                "requested"
            } else {
                "unsupported"
            },
            "desktop call window shown"
        );
    } else {
        window::fill(app, &fill);
    }
    LOCAL.with(|l| {
        let mut l = l.borrow_mut();
        let before = l.shown.replace(shown.clone());
        if open && before.as_ref().map(kind) != Some(kind(&shown)) {
            tracing::info!(content = kind(&shown), "desktop call window content");
        }
        l.line = line;
        l.view = view;
    });
}

/// "Call ended" stays `state::ENDED_FOR`, then the window closes.
fn start_ending_timer() {
    let run = LOCAL.with(|l| l.borrow().ending_run);
    slint::Timer::single_shot(state::ENDED_FOR, move || {
        let app = LOCAL.with(|l| {
            let mut l = l.borrow_mut();
            if l.ending_run != run {
                return None;
            }
            l.ending = false;
            l.app.clone()
        });
        if let Some(app) = app.and_then(|a| a.upgrade()) {
            evaluate(&app);
        }
    });
}

/// Closes the window, if open, and forgets what it showed.
fn close(reason: &str) {
    LOCAL.with(|l| {
        let mut l = l.borrow_mut();
        l.shown = None;
        l.line = None;
        l.view.clear();
        l.ending = false;
        l.ending_run += 1;
    });
    if window::close() {
        tracing::info!(reason, "desktop call window hidden");
    }
}

/// The attributes of a window being made: the call window's when [`NEXT_WINDOW`] is set (only
/// around its `new()` and first `show()`), every other window's untouched. Installed on the
/// process's backend selector in `main.rs`, so it runs for every window the process makes.
///
/// The call window takes no keyboard focus when it appears (winit honours it on Windows and
/// macOS; on X11 the window manager decides, P1), has no frame, stays above other apps, is left
/// out of screen captures (Windows, and macOS where the system honours it; ignored on X11), is a
/// utility window on X11 and stays out of the Windows taskbar.
pub(crate) fn window_attributes(a: WindowAttributes) -> WindowAttributes {
    if !NEXT_WINDOW.with(Cell::get) {
        return a;
    }
    use slint::winit_030::winit::window::WindowLevel;
    let a = a
        .with_active(false)
        .with_decorations(false)
        .with_window_level(WindowLevel::AlwaysOnTop)
        .with_content_protected(true);
    #[cfg(target_os = "linux")]
    let a = {
        use slint::winit_030::winit::platform::x11::{WindowAttributesExtX11, WindowType};
        a.with_x11_window_type(vec![WindowType::Utility])
    };
    #[cfg(windows)]
    let a = {
        use slint::winit_030::winit::platform::windows::WindowAttributesExtWindows;
        a.with_skip_taskbar(true)
    };
    a
}

/// Runs `make` with [`window_attributes`] acting on the window it makes.
fn as_call_window<T>(make: impl FnOnce() -> T) -> T {
    NEXT_WINDOW.with(|n| n.set(true));
    let made = make();
    NEXT_WINDOW.with(|n| n.set(false));
    made
}

/// Tests: the system can have the window (`true`) or not.
#[cfg(test)]
pub(crate) fn set_test_capable(on: bool) {
    TEST_CAPABLE.with(|c| c.set(on));
}

/// Tests: the window, while it is open.
#[cfg(test)]
pub(crate) fn test_window() -> Option<crate::DesktopCallWindow> {
    window::test_window()
}

/// Tests: [`window_attributes`] as it acts while the call window is being made.
#[cfg(test)]
pub(crate) fn call_window_attributes(a: WindowAttributes) -> WindowAttributes {
    as_call_window(|| window_attributes(a))
}

/// Tests: everything back as at start (the thread may run another test next).
#[cfg(test)]
pub(crate) fn reset_for_test() {
    close("test");
    LOCAL.with(|l| *l.borrow_mut() = Local::default());
    SETTING_ON.with(|s| s.set(true));
    SWITCH_ON.with(|s| s.set(true));
    set_test_capable(false);
}
