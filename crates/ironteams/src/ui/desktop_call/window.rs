//! The desktop call window itself: made on every open (so the attributes hook applies each time)
//! and dropped on close. Its globals are its own, so every value is copied in from the main
//! window's `CallStore` (`fill`), and its buttons go back to `CallStore.command`.

use super::state::{Shown, top_right};
use super::{LOOK, Line, picture};
use crate::backend::settings::Look;
use crate::desktop_cards::geometry::{self, MARGIN};
use crate::desktop_cards::select::Os;
use crate::ui::settings;
use crate::{AppWindow, CallPerson, CallStore, DesktopCallStore, DesktopCallWindow, Theme};
use slint::ComponentHandle;
use std::cell::RefCell;

thread_local! {
    static WINDOW: RefCell<Option<DesktopCallWindow>> = const { RefCell::new(None) };
}

/// The window's size, logical pixels (the normal layout; the bar is as wide).
const SIZE: (u32, u32) = (320, 224);

/// What the window shows, as the rules chose it.
pub(super) struct Fill<'a> {
    pub shown: &'a Shown,
    pub person: Option<&'a CallPerson>,
    pub line: Option<Line>,
    pub meeting: bool,
}

pub(super) fn is_open() -> bool {
    WINDOW.with(|w| w.try_borrow().is_ok_and(|w| w.is_some()))
}

/// Settings applied a new look: the open window follows it.
pub(super) fn apply_look(lk: &Look) {
    WINDOW.with(|w| {
        if let Ok(w) = w.try_borrow()
            && let Some(win) = w.as_ref()
        {
            settings::apply_look(&win.global::<Theme>(), lk);
        }
    });
}

/// Makes the window, fills it and shows it at the top right of the primary monitor. The body
/// starts as the bar and is filled before it shows, so nothing personal shows before the first
/// fill.
pub(super) fn open(app: &AppWindow, f: &Fill) -> Result<(), String> {
    let win = super::as_call_window(DesktopCallWindow::new).map_err(|e| e.to_string())?;
    LOOK.with(|l| {
        if let Some(lk) = l.borrow().as_ref() {
            settings::apply_look(&win.global::<Theme>(), lk);
        }
    });
    wire(&win, app);
    fill_window(&win, app, f);
    place(&win, app);
    super::as_call_window(|| win.show()).map_err(|e| e.to_string())?;
    WINDOW.with(|w| *w.borrow_mut() = Some(win));
    Ok(())
}

/// Hides and drops the window; false when it was not open. The drop waits for the event loop:
/// the caller may be one of the window's own buttons.
pub(super) fn close() -> bool {
    let Some(win) = WINDOW.with(|w| w.try_borrow_mut().ok().and_then(|mut w| w.take())) else {
        return false;
    };
    let _ = win.hide();
    slint::Timer::single_shot(std::time::Duration::ZERO, move || drop(win));
    true
}

/// Fills the open window again.
pub(super) fn fill(app: &AppWindow, f: &Fill) {
    WINDOW.with(|w| {
        if let Ok(w) = w.try_borrow()
            && let Some(win) = w.as_ref()
        {
            fill_window(win, app, f);
        }
    });
}

/// A new frame of the line the window draws.
pub(super) fn set_video(video: slint::Image, has_video: bool) {
    WINDOW.with(|w| {
        if let Ok(w) = w.try_borrow()
            && let Some(win) = w.as_ref()
        {
            let d = win.global::<DesktopCallStore>();
            d.set_video(video);
            d.set_has_video(has_video);
        }
    });
}

fn fill_window(win: &DesktopCallWindow, app: &AppWindow, f: &Fill) {
    let s = app.global::<CallStore>();
    let d = win.global::<DesktopCallStore>();
    let (shown, name) = match f.shown {
        Shown::Lobby => ("lobby", s.get_title()),
        Shown::Ended => ("ended", s.get_title()),
        Shown::Bar => ("bar", s.get_title()),
        Shown::Held => ("held", person_name(f.person, &s)),
        Shown::Share { presenter } => ("share", presenter.as_str().into()),
        Shown::Person { .. } => ("person", person_name(f.person, &s)),
    };
    // A face only where the state shows one: never in the bar, the lobby or a share.
    let face = if matches!(f.shown, Shown::Person { .. } | Shown::Held) {
        f.person
    } else {
        None
    };
    d.set_shown(shown.into());
    d.set_name(name);
    d.set_photo(face.map(|p| p.photo.clone()).unwrap_or_default());
    d.set_has_photo(face.is_some_and(|p| p.has_photo));
    d.set_initials(face.map(|p| p.initials.clone()).unwrap_or_default());
    d.set_speaking(face.is_some_and(|p| p.speaking));
    let (video, has_video) = f
        .line
        .map_or((slint::Image::default(), false), |l| picture(&s, l));
    d.set_video(video);
    d.set_has_video(has_video);
    d.set_timer(s.get_timer());
    d.set_muted(s.get_muted());
    d.set_camera(s.get_camera());
    d.set_can_camera(s.get_can_camera());
    d.set_sharing(s.get_sharing());
    d.set_meeting(f.meeting);
    d.set_reconnecting(s.get_phase() == "reconnecting");
}

/// The shown person's name; the call's title when nobody is known.
fn person_name(p: Option<&CallPerson>, s: &CallStore) -> slint::SharedString {
    p.map_or_else(|| s.get_title(), |p| p.name.clone())
}

/// The buttons: mute, camera, stop sharing and leave go to the main window's call; Back to call
/// and Hide are handled here. A window-manager close (Alt+F4) is Hide.
fn wire(win: &DesktopCallWindow, app: &AppWindow) {
    let d = win.global::<DesktopCallStore>();
    let weak = app.as_weak();
    d.on_command(move |name, arg| {
        if let Some(app) = weak.upgrade() {
            let s = app.global::<CallStore>();
            // Stop sharing sends what `CallMini`'s share button sends: `share` is a toggle.
            let arg = if name == "share" {
                s.invoke_share_arg()
            } else {
                arg
            };
            s.invoke_command(name, arg);
        }
    });
    let weak = app.as_weak();
    d.on_back(move || {
        if let Some(app) = weak.upgrade() {
            super::back_to_call(&app);
        }
    });
    d.on_hide(super::hide);
    win.window().on_close_requested(|| {
        super::hide();
        slint::CloseRequestResponse::HideWindow
    });
}

/// The top right of the primary monitor's work area, read through the main window (the call
/// window has no native window before it shows). Without one the window manager places it.
fn place(win: &DesktopCallWindow, app: &AppWindow) {
    use slint::winit_030::WinitWindowAccessor;
    let monitor = app
        .window()
        .with_winit_window(|ww| {
            let m = ww
                .primary_monitor()
                .or_else(|| ww.current_monitor())
                .or_else(|| ww.available_monitors().next())?;
            Some((m.position(), m.size(), m.scale_factor()))
        })
        .flatten();
    let Some((pos, size, scale)) = monitor else {
        return;
    };
    let screen = geometry::Rect {
        x: pos.x,
        y: pos.y,
        w: size.width,
        h: size.height,
    };
    let area = geometry::work_area(screen, scale, Os::current());
    let px = |l: u32| (f64::from(l) * scale).round() as u32;
    let (x, y) = top_right(area, (px(SIZE.0), px(SIZE.1)), px(MARGIN));
    win.window()
        .set_position(slint::PhysicalPosition::new(x, y));
}

/// Tests: the open window.
#[cfg(test)]
pub(super) fn test_window() -> Option<DesktopCallWindow> {
    WINDOW.with(|w| w.borrow().as_ref().map(ComponentHandle::clone_strong))
}
