//! The desktop call window itself: made on every open (so the attributes hook applies each time)
//! and dropped on close. It shows the floating call (`CallMini`); its globals are its own, so what
//! `CallMini` reads is copied from the main window's `CallStore` into the window's (`fill`), and
//! its buttons go back to the main window's `CallStore.command`.

use super::state::{Shown, top_right};
use super::{LOOK, Lines, sticky};
use crate::backend::settings::Look;
use crate::desktop_cards::geometry::{self, MARGIN};
use crate::desktop_cards::select::Os;
use crate::ui::{model_sync, settings};
use crate::{
    AppWindow, CallPerson, CallStore, DesktopCallStore, DesktopCallWindow, SettingsStore, Theme,
};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::cell::RefCell;

thread_local! {
    static WINDOW: RefCell<Option<DesktopCallWindow>> = const { RefCell::new(None) };
}

/// The window's size, logical pixels: `CallMini`'s (the bar is as wide).
const SIZE: (u32, u32) = (360, 280);

/// What the window shows, as the rules chose it.
pub(super) struct Fill<'a> {
    pub shown: &'a Shown,
    /// The floating call's people, the one the dwell picked first.
    pub people: Vec<CallPerson>,
    pub lines: Lines,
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
pub(super) fn open(app: &AppWindow, f: Fill) -> Result<(), String> {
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
    sticky::stick(&win);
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
pub(super) fn fill(app: &AppWindow, f: Fill) {
    WINDOW.with(|w| {
        if let Ok(w) = w.try_borrow()
            && let Some(win) = w.as_ref()
        {
            fill_window(win, app, f);
            sticky::keep(win);
        }
    });
}

/// A new frame arrived on one of the lines the window draws.
pub(super) fn set_pictures(app: &AppWindow, lines: Lines) {
    WINDOW.with(|w| {
        if let Ok(w) = w.try_borrow()
            && let Some(win) = w.as_ref()
        {
            pictures(win, app, lines);
        }
    });
}

/// The pictures of the lines the window draws, no pixels copied; the others are left out, so the
/// window never keeps a picture it does not show.
fn pictures(win: &DesktopCallWindow, app: &AppWindow, lines: Lines) {
    let s = app.global::<CallStore>();
    let c = win.global::<CallStore>();
    let only = |on: bool, video: slint::Image, has: bool| {
        if on { (video, has) } else { Default::default() }
    };
    let (video, has) = only(lines.remote, s.get_remote_video(), s.get_has_remote_video());
    c.set_remote_video(video);
    c.set_has_remote_video(has);
    let (video, has) = only(lines.content, s.get_content_video(), s.get_has_content());
    c.set_content_video(video);
    c.set_has_content(has);
    let (video, has) = only(lines.self_view, s.get_self_view(), s.get_has_self_view());
    c.set_self_view(video);
    c.set_has_self_view(has);
}

/// Copies what `CallMini` reads into the window's `CallStore`. People, names and pictures only
/// where the state shows them: the bar (our own share on Linux) has none of them.
fn fill_window(win: &DesktopCallWindow, app: &AppWindow, f: Fill) {
    let s = app.global::<CallStore>();
    let c = win.global::<CallStore>();
    let d = win.global::<DesktopCallStore>();
    let (shown, tiles) = match f.shown {
        Shown::Lobby => ("lobby", false),
        Shown::Ended => ("ended", false),
        Shown::Bar => ("bar", false),
        Shown::Share { .. } => ("share", false),
        // On hold, the tiles stay and the bar over them says who is on hold.
        Shown::Held | Shown::Person { .. } => ("person", true),
    };
    let named = !matches!(f.shown, Shown::Bar);
    d.set_presenter(match f.shown {
        Shown::Share { presenter } => presenter.as_str().into(),
        _ => Default::default(),
    });
    c.set_title(if named {
        s.get_title()
    } else {
        Default::default()
    });
    c.set_held_name(if named {
        s.get_held_name()
    } else {
        Default::default()
    });
    c.set_phase(match f.shown {
        // The main window's ended screen may be closed already (no phase).
        Shown::Ended => "ended".into(),
        _ => s.get_phase(),
    });
    c.set_kind(s.get_kind());
    c.set_timer(s.get_timer());
    c.set_ended(s.get_ended());
    c.set_muted(s.get_muted());
    c.set_camera(s.get_camera());
    c.set_can_camera(s.get_can_camera());
    c.set_can_share(s.get_can_share());
    c.set_sharing(s.get_sharing());
    c.set_share_motion(s.get_share_motion());
    c.set_held(s.get_held());
    c.set_pinned(s.get_pinned());
    c.set_mini_layout(s.get_mini_layout());
    c.set_mini_more(if tiles { s.get_mini_more() } else { 0 });
    // The gallery's pictures are the main window's own model: its frames need no copying.
    c.set_slot_videos(if tiles {
        s.get_slot_videos()
    } else {
        ModelRc::default()
    });
    // The rows are updated in place: a new model would build every tile again (`keep_tiles`).
    if let Some(m) = c
        .get_mini_people()
        .as_any()
        .downcast_ref::<VecModel<CallPerson>>()
    {
        model_sync::sync_rows(m, if tiles { f.people } else { Vec::new() });
    }
    pictures(win, app, f.lines);
    d.set_shown(shown.into());
}

/// The buttons: the call's own go to the main window's call; Back to call, Hide and the layout
/// are handled here. Leave in a meeting always asks, whatever the main window's setting says. A
/// window-manager close (Alt+F4) is Hide.
fn wire(win: &DesktopCallWindow, app: &AppWindow) {
    let c = win.global::<CallStore>();
    let d = win.global::<DesktopCallStore>();
    win.global::<SettingsStore>().set_confirm_leave(true);
    c.set_mini_people(ModelRc::new(VecModel::default()));
    let weak = app.as_weak();
    c.on_command(move |name, arg| {
        if let Some(app) = weak.upgrade() {
            app.global::<CallStore>().invoke_command(name, arg);
        }
    });
    let weak = app.as_weak();
    d.on_layout_picked(move |layout| {
        if let Some(app) = weak.upgrade() {
            app.global::<CallStore>().set_mini_layout(layout);
            super::call_changed(&app);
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
