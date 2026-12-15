//! The window runs on X11 (XWayland) on a Wayland session, so file drag and drop works.
//!
//! winit 0.30 reports no drag-and-drop events on Wayland, so dragging a file onto the window
//! shows a "not allowed" cursor and the drop never arrives (`main.rs`, "Files dropped on the
//! window"). The same window on XWayland gets them. Nobody should have to start IronTeams from a
//! terminal or set a variable for a feature to work, so this is the default on a Wayland session
//! that can reach an X server; `IRONTEAMS_X11=0` is the way back (an X11 window costs a softer
//! picture on a fractional-scale display, which is why the way back exists).
//!
//! Only the window is forced (winit's `with_x11`): the clipboard, the portals and the
//! notifications keep using the session's own display. On an X11 session winit already picks X11.

/// The environment variable. `0`, `false`, `no` or `off` keep the window on Wayland; anything
/// else, or nothing, lets the default apply.
pub(crate) const ENV: &str = "IRONTEAMS_X11";

/// What to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Choice {
    /// Leave it to winit: an X11 session (it picks X11), or the user kept Wayland.
    Default,
    /// A Wayland session with an X server to reach: force the X11 window.
    X11,
    /// A Wayland session, but `DISPLAY` is not set (no XWayland, a sandbox without the X11
    /// socket): stay on Wayland instead of failing to start. File drops do not work there.
    NoX11Display,
}

/// `value` is `IRONTEAMS_X11`, `wayland` says the session is Wayland (`WAYLAND_DISPLAY` or
/// `WAYLAND_SOCKET` is set), `display` is `DISPLAY`.
pub(crate) fn choose(value: Option<&str>, wayland: bool, display: Option<&str>) -> Choice {
    let opted_out = value.is_some_and(|v| {
        ["0", "false", "no", "off"]
            .iter()
            .any(|t| v.trim().eq_ignore_ascii_case(t))
    });
    if opted_out || !wayland {
        return Choice::Default;
    }
    if display.is_some_and(|d| !d.is_empty()) {
        Choice::X11
    } else {
        Choice::NoX11Display
    }
}

/// Whether the main window runs on X11 (an X11 session, or XWayland) for `choice` on a session
/// that is Wayland or not: the desktop call window needs it to stay above other apps
/// (`ui/desktop_call.rs`).
pub(crate) fn on_x11(choice: Choice, wayland: bool) -> bool {
    match choice {
        Choice::X11 => true,
        Choice::NoX11Display => false,
        Choice::Default => !wayland,
    }
}

/// What [`with_x11_if_wanted`] chose, once it ran (a renderer fallback runs it again, with the
/// same answer).
static MAIN_ON_X11: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Whether the main window runs on X11; false before the window backend started.
pub(crate) fn main_on_x11() -> bool {
    MAIN_ON_X11.get().copied().unwrap_or(false)
}

fn set(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !v.is_empty())
}

/// The selector, with the X11 window when `choose` says so. It builds a fresh event loop builder
/// on every call, because a renderer fallback starts the backend again (`renderer::start`) and a
/// builder is used up by one start.
pub(crate) fn with_x11_if_wanted(selector: slint::BackendSelector) -> slint::BackendSelector {
    let value = std::env::var(ENV).ok();
    let display = std::env::var("DISPLAY").ok();
    let wayland = set("WAYLAND_DISPLAY") || set("WAYLAND_SOCKET");
    let choice = choose(value.as_deref(), wayland, display.as_deref());
    let _ = MAIN_ON_X11.set(on_x11(choice, wayland));
    match choice {
        Choice::Default => selector,
        Choice::NoX11Display => {
            tracing::info!(
                "no DISPLAY on a Wayland session: the window stays on Wayland, files cannot be dropped on it"
            );
            selector
        }
        Choice::X11 => {
            use slint::winit_030::winit::{
                event_loop::EventLoop, platform::x11::EventLoopBuilderExtX11,
            };
            tracing::info!(
                "the window runs on X11 so files can be dropped on it ({ENV}=0 keeps Wayland)"
            );
            let mut builder = EventLoop::<slint::winit_030::SlintEvent>::with_user_event();
            builder.with_x11();
            selector.with_winit_event_loop_builder(builder)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wayland_session_with_an_x_display_gets_the_x11_window_without_asking() {
        assert_eq!(choose(None, true, Some(":0")), Choice::X11);
        assert_eq!(choose(Some(""), true, Some(":0")), Choice::X11);
        assert_eq!(choose(Some("1"), true, Some(":0")), Choice::X11);
        assert_eq!(choose(Some("anything"), true, Some(":0")), Choice::X11);
    }

    #[test]
    fn the_variable_keeps_wayland_in_any_case_and_with_spaces() {
        for v in ["0", "false", "FALSE", "No", "off", " 0 "] {
            assert_eq!(choose(Some(v), true, Some(":0")), Choice::Default, "{v:?}");
        }
    }

    #[test]
    fn an_x11_session_is_left_to_winit() {
        assert_eq!(choose(None, false, Some(":0")), Choice::Default);
        assert_eq!(choose(None, false, None), Choice::Default);
    }

    #[test]
    fn the_main_window_is_on_x11_when_forced_or_on_an_x11_session() {
        assert!(on_x11(Choice::X11, true));
        assert!(!on_x11(Choice::NoX11Display, true));
        // An X11 session: winit picks X11.
        assert!(on_x11(Choice::Default, false));
        // The user kept Wayland on a Wayland session.
        assert!(!on_x11(Choice::Default, true));
    }

    #[test]
    fn without_an_x_display_it_stays_on_wayland_instead_of_failing() {
        assert_eq!(choose(None, true, None), Choice::NoX11Display);
        assert_eq!(choose(None, true, Some("")), Choice::NoX11Display);
        // The user kept Wayland: a missing display is no news.
        assert_eq!(choose(Some("0"), true, None), Choice::Default);
    }
}
