//! Whether the main window is in sight, and whether it has the keyboard focus.
//!
//! The engine uses it to go quiet while the window is closed to the tray or minimized
//! (`Engine::set_visible`), and to route notifications (`focused`). Hiding to the tray and
//! showing are known at the moment they happen (`hidden`, `shown`), and the winit focus events
//! prompt a re-read. A minimize has no event on every platform, so a Slint timer reads the
//! window every 400 ms while it is on screen, and not at all while hidden to the tray.
//! The last mode read is [`current_mode`]: the call's video follows it, and a change of mode or of
//! the focus ([`main_focused`]) re-evaluates the desktop call window (`ui::desktop_call`).
//! The decisions are pure helpers with unit tests.

use crate::AppWindow;
use crate::backend::util::DEFAULT_SCALE_PCT;
use slint::ComponentHandle;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// Where the main window is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// On screen.
    Visible,
    /// On screen but minimized.
    Minimized,
    /// Not shown: closed to the tray, or not opened yet (`--hidden`).
    Hidden,
}

/// What the engine is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowStatus {
    /// In sight: shown and not minimized.
    pub visible: bool,
    /// Has the keyboard focus (never while out of sight).
    pub focused: bool,
    /// The window's scale factor in percent (`Engine::set_display_scale`).
    pub scale_pct: u16,
}

pub fn mode(shown: bool, minimized: bool) -> Mode {
    match (shown, minimized) {
        (false, _) => Mode::Hidden,
        (true, true) => Mode::Minimized,
        (true, false) => Mode::Visible,
    }
}

pub fn status(mode: Mode, has_focus: bool) -> WindowStatus {
    let visible = mode == Mode::Visible;
    WindowStatus {
        visible,
        focused: visible && has_focus,
        scale_pct: DEFAULT_SCALE_PCT,
    }
}

/// A scale factor in whole percent; one that is not a number counts as the default.
pub fn scale_pct(factor: f32) -> u16 {
    if factor.is_finite() && factor > 0.0 {
        (factor * 100.0).round().min(f32::from(u16::MAX)) as u16
    } else {
        DEFAULT_SCALE_PCT
    }
}

/// How often the window is read: a hidden window cannot change on its own, a minimized one
/// has to be watched for the restore.
pub fn poll_every(mode: Mode) -> Option<Duration> {
    match mode {
        Mode::Visible | Mode::Minimized => Some(Duration::from_millis(400)),
        Mode::Hidden => None,
    }
}

struct Watch {
    tx: tokio::sync::watch::Sender<WindowStatus>,
    timer: slint::Timer,
    /// What the last read said (`None` before the first).
    mode: Cell<Option<Mode>>,
}

thread_local! {
    static WATCH: RefCell<Option<Rc<Watch>>> = const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// The mode [`current_mode`] reports in the tests, which have no watch.
    static TEST_MODE: Cell<Option<Mode>> = const { Cell::new(None) };
    /// The main window has the focus in the tests, unless one takes it ([`set_test_focus`]).
    static TEST_FOCUS: Cell<bool> = const { Cell::new(true) };
}

/// Where the main window was at the last read: `None` before the first read, and without
/// [`install`] (the UI tests, unless they [`set_test_mode`]). The call's video follows it: a
/// window out of sight shows no video.
pub fn current_mode() -> Option<Mode> {
    #[cfg(test)]
    let set = TEST_MODE.with(Cell::get);
    #[cfg(not(test))]
    let set = None;
    set.or_else(|| WATCH.with(|w| w.borrow().as_ref().and_then(|w| w.mode.get())))
}

/// Tests: [`current_mode`] says `mode`.
#[cfg(test)]
pub fn set_test_mode(mode: Option<Mode>) {
    TEST_MODE.with(|m| m.set(mode));
}

/// Whether the main window had the keyboard focus at the last read; never while it is out of
/// sight. True before the first read and without [`install`]. Only the main window counts: with
/// the focus in another window of ours (a pop-out, the desktop call window) this is false.
pub fn main_focused() -> bool {
    #[cfg(test)]
    let set = TEST_FOCUS.with(Cell::get);
    #[cfg(not(test))]
    let set = true;
    let in_sight = !matches!(current_mode(), Some(Mode::Minimized | Mode::Hidden));
    set && in_sight && WATCH.with(|w| w.borrow().as_ref().is_none_or(|w| w.tx.borrow().focused))
}

/// Tests: the main window has the keyboard focus, or not.
#[cfg(test)]
pub fn set_test_focus(on: bool) {
    TEST_FOCUS.with(|f| f.set(on));
}

/// Starts watching (read the window with [`update`] once it is shown). The receiver is the
/// engine's side.
pub fn install() -> tokio::sync::watch::Receiver<WindowStatus> {
    let (tx, rx) = tokio::sync::watch::channel(WindowStatus {
        visible: true,
        focused: true,
        scale_pct: DEFAULT_SCALE_PCT,
    });
    WATCH.with(|w| {
        *w.borrow_mut() = Some(Rc::new(Watch {
            tx,
            timer: slint::Timer::default(),
            mode: Cell::new(None),
        }));
    });
    rx
}

/// The window reported a focus change: read it at once, not at the next tick. The read waits
/// for the event loop, since the caller is inside the window's own event handling.
pub fn focus_changed(weak: slint::Weak<AppWindow>) {
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(w) = weak.upgrade() {
            update(&w);
        }
    });
}

fn has_focus(w: &AppWindow) -> bool {
    use slint::winit_030::WinitWindowAccessor;
    w.window()
        .with_winit_window(|ww| ww.has_focus())
        .unwrap_or(true)
}

/// Whether the window is minimized: the window system's answer (`asked`) when it has one, else
/// what Slint remembers (`cached`). Slint's flag only changes on a resize, and on X11 a window
/// manager's minimize comes with no event at all, so on KDE the flag stayed false and the
/// desktop call window never opened. Wayland has no answer: a client cannot know.
pub fn minimized(asked: Option<bool>, cached: bool) -> bool {
    asked.unwrap_or(cached)
}

fn is_minimized(w: &AppWindow) -> bool {
    use slint::winit_030::WinitWindowAccessor;
    let asked = w
        .window()
        .with_winit_window(|ww| ww.is_minimized())
        .flatten();
    minimized(asked, w.window().is_minimized())
}

/// Reads the window and tells the engine.
pub fn update(w: &AppWindow) {
    let m = mode(w.window().is_visible(), is_minimized(w));
    apply(w, m, has_focus(w));
}

/// The window is shown and raised (the tray, a clicked notification): in sight now, whatever
/// the platform still says about a minimize being undone. The timer corrects a wrong guess.
pub fn shown(w: &AppWindow) {
    apply(w, Mode::Visible, has_focus(w));
}

/// The window is being hidden to the tray.
pub fn hidden(w: &AppWindow) {
    apply(w, Mode::Hidden, false);
}

fn apply(w: &AppWindow, m: Mode, focused: bool) {
    let Some(watch) = WATCH.with(|c| c.borrow().clone()) else {
        return;
    };
    let now = WindowStatus {
        scale_pct: scale_pct(w.window().scale_factor()),
        ..status(m, focused)
    };
    let focus_moved = watch.tx.borrow().focused != now.focused;
    watch.tx.send_if_modified(|s| {
        let changed = *s != now;
        *s = now;
        changed
    });
    let before = watch.mode.replace(Some(m));
    if before == Some(m) {
        if focus_moved {
            crate::ui::desktop_call::focus_changed(w);
        }
        return;
    }
    tracing::info!(from = ?before, to = ?m, "main window mode");
    // The timer is only (re)started or stopped when it has to be: never from inside its own tick.
    let (old, want) = (before.and_then(poll_every), poll_every(m));
    if old != want {
        match want {
            Some(every) => {
                let weak = w.as_weak();
                watch
                    .timer
                    .start(slint::TimerMode::Repeated, every, move || {
                        if let Some(w) = weak.upgrade() {
                            update(&w);
                        }
                    });
            }
            None => watch.timer.stop(),
        }
    }
    crate::window_state::set_autosave(w, m == Mode::Visible);
    // The desktop call window shows once the user leaves the main window during a call.
    crate::ui::desktop_call::mode_changed(w, m);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shown_window_is_visible_unless_minimized() {
        assert_eq!(mode(true, false), Mode::Visible);
        assert_eq!(mode(true, true), Mode::Minimized);
    }

    #[test]
    fn the_window_system_answer_wins_over_the_remembered_flag() {
        // X11: the window manager minimized the window and nobody told Slint.
        assert!(minimized(Some(true), false));
        assert!(!minimized(Some(false), true));
    }

    #[test]
    fn without_an_answer_the_remembered_flag_counts() {
        // Wayland: a client cannot know.
        assert!(minimized(None, true));
        assert!(!minimized(None, false));
    }

    #[test]
    fn a_window_that_is_not_shown_is_hidden_whatever_the_minimize_flag_says() {
        assert_eq!(mode(false, false), Mode::Hidden);
        assert_eq!(mode(false, true), Mode::Hidden);
    }

    #[test]
    fn only_a_visible_window_can_have_the_focus() {
        assert_eq!(
            status(Mode::Visible, true),
            WindowStatus {
                visible: true,
                focused: true,
                scale_pct: DEFAULT_SCALE_PCT
            }
        );
        assert_eq!(
            status(Mode::Visible, false),
            WindowStatus {
                visible: true,
                focused: false,
                scale_pct: DEFAULT_SCALE_PCT
            }
        );
        // A minimized window that still reports the focus does not count: notifications show.
        assert_eq!(
            status(Mode::Minimized, true),
            WindowStatus {
                visible: false,
                focused: false,
                scale_pct: DEFAULT_SCALE_PCT
            }
        );
        assert_eq!(
            status(Mode::Hidden, true),
            WindowStatus {
                visible: false,
                focused: false,
                scale_pct: DEFAULT_SCALE_PCT
            }
        );
    }

    #[test]
    fn the_scale_factor_is_sent_in_whole_percent() {
        assert_eq!(scale_pct(1.0), 100);
        assert_eq!(scale_pct(1.25), 125);
        assert_eq!(scale_pct(2.0), 200);
        assert_eq!(scale_pct(f32::NAN), DEFAULT_SCALE_PCT);
        assert_eq!(scale_pct(0.0), DEFAULT_SCALE_PCT);
    }

    #[test]
    fn the_window_is_read_while_on_screen_and_never_while_hidden() {
        assert_eq!(poll_every(Mode::Visible), Some(Duration::from_millis(400)));
        assert_eq!(
            poll_every(Mode::Minimized),
            Some(Duration::from_millis(400))
        );
        assert_eq!(poll_every(Mode::Hidden), None);
    }
}
