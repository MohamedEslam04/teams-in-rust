//! Optional X11 window on a Wayland session (`IRONTEAMS_X11=1`).
//!
//! winit 0.30 reports no drag-and-drop events on Wayland, so dragging a file onto the window
//! shows a "not allowed" cursor and the drop never arrives (`main.rs`, "Files dropped on the
//! window"). The same window on XWayland gets them. X11 costs a sharper picture on a
//! fractional-scale display, so it is opt-in and the default stays Wayland.
//!
//! Only the window is forced (winit's `with_x11`): the clipboard, the portals and the
//! notifications keep using the session's own display.

/// The environment variable that asks for the X11 window.
pub(crate) const ENV: &str = "IRONTEAMS_X11";

/// What to do with the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Choice {
    /// Not asked for: winit picks (Wayland on a Wayland session).
    Default,
    /// Asked for, and an X server can be reached.
    X11,
    /// Asked for, but `DISPLAY` is not set (a Flatpak without the X11 socket, a pure Wayland
    /// session without XWayland): stay on the default instead of failing to start.
    NoX11Display,
}

/// `value` is `IRONTEAMS_X11`, `display` is `DISPLAY`. `1`, `true`, `yes` and `on` ask for X11
/// (any case); anything else, or nothing, does not.
pub(crate) fn choose(value: Option<&str>, display: Option<&str>) -> Choice {
    let asked = value.is_some_and(|v| {
        ["1", "true", "yes", "on"]
            .iter()
            .any(|t| v.trim().eq_ignore_ascii_case(t))
    });
    match (asked, display.is_some_and(|d| !d.is_empty())) {
        (false, _) => Choice::Default,
        (true, true) => Choice::X11,
        (true, false) => Choice::NoX11Display,
    }
}

/// The selector, with the X11 window when the user asked for it and it can work. It builds a
/// fresh event loop builder on every call, because a renderer fallback starts the backend again
/// (`renderer::start`) and a builder is used up by one start.
pub(crate) fn with_x11_if_wanted(selector: slint::BackendSelector) -> slint::BackendSelector {
    let value = std::env::var(ENV).ok();
    let display = std::env::var("DISPLAY").ok();
    match choose(value.as_deref(), display.as_deref()) {
        Choice::Default => selector,
        Choice::NoX11Display => {
            tracing::warn!("{ENV} is set but DISPLAY is not: staying on the session's own display");
            selector
        }
        Choice::X11 => {
            use slint::winit_030::winit::{
                event_loop::EventLoop, platform::x11::EventLoopBuilderExtX11,
            };
            tracing::info!("{ENV}: the window runs on X11 (file drag and drop works)");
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
    fn it_is_off_unless_asked_for() {
        assert_eq!(choose(None, Some(":0")), Choice::Default);
        assert_eq!(choose(Some(""), Some(":0")), Choice::Default);
        assert_eq!(choose(Some("0"), Some(":0")), Choice::Default);
        assert_eq!(choose(Some("no"), Some(":0")), Choice::Default);
        assert_eq!(choose(Some("x11"), Some(":0")), Choice::Default);
    }

    #[test]
    fn the_usual_yes_words_ask_for_x11_in_any_case() {
        for v in ["1", "true", "TRUE", "Yes", "on", " 1 "] {
            assert_eq!(choose(Some(v), Some(":0")), Choice::X11, "{v:?}");
        }
    }

    #[test]
    fn without_an_x_display_it_stays_on_the_default_instead_of_failing() {
        assert_eq!(choose(Some("1"), None), Choice::NoX11Display);
        assert_eq!(choose(Some("1"), Some("")), Choice::NoX11Display);
        // Not asked for: a missing display is no news.
        assert_eq!(choose(None, None), Choice::Default);
    }
}
