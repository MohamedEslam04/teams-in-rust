//! The desktop call window itself: made on every open (so the attributes hook applies each time)
//! and dropped on close. It shows the floating call (`CallMini`); its globals are its own, so what
//! `CallMini` reads is copied from the main window's `CallStore` into the window's (`fill`), and
//! its buttons go back to the main window's `CallStore.command`. It is dragged by any free spot
//! (`drag`) and opens again where the user left it (`place`).

use super::state::{self, Screen, Shown};
use super::{LOCAL, LOOK, Lines, PLACE, sticky};
use crate::backend::settings::Look;
use crate::desktop_cards::geometry::Rect;
use crate::desktop_cards::select::Os;
use crate::ui::{model_sync, settings};
use crate::window_state::SAVE_INTERVAL;
use crate::window_watch::{Mode, current_mode};
use crate::{
    AppWindow, CallPerson, CallStore, DesktopCallStore, DesktopCallWindow, SettingsStore, Theme,
};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::cell::{Cell, RefCell};

thread_local! {
    static WINDOW: RefCell<Option<DesktopCallWindow>> = const { RefCell::new(None) };
    /// The user dragged the open window: from then on its place is saved. Until then its moves
    /// are the system putting it on screen.
    static DRAGGED: Cell<bool> = const { Cell::new(false) };
    /// Counts [`SAVE_INTERVAL`] from the last move, then the place is saved.
    static SETTLE: slint::Timer = slint::Timer::default();
}

#[cfg(test)]
thread_local! {
    static TEST_DRAGS: Cell<u32> = const { Cell::new(0) };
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

/// Makes the window, fills it and shows it where it was left (`place`). The body
/// starts as the bar and is filled before it shows, so nothing personal shows before the first
/// fill.
pub(super) fn open(app: &AppWindow, f: Fill) -> Result<(), String> {
    let win = super::as_call_window(DesktopCallWindow::new).map_err(|e| e.to_string())?;
    LOOK.with(|l| {
        if let Some(lk) = l.borrow().as_ref() {
            settings::apply_look(&win.global::<Theme>(), lk);
        }
    });
    DRAGGED.with(|d| d.set(false));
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
    // Moved a moment ago: its place is not saved yet.
    if SETTLE.with(|t| {
        let waiting = t.running();
        t.stop();
        waiting
    }) {
        save_place(&win);
    }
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
    let weak = win.as_weak();
    d.on_drag_start(move || {
        if let Some(win) = weak.upgrade() {
            drag(&win);
        }
    });
    win.window().on_winit_window_event(|_, event| {
        if matches!(event, winit::event::WindowEvent::Moved(_)) && DRAGGED.with(Cell::get) {
            SETTLE.with(|t| t.start(slint::TimerMode::SingleShot, SAVE_INTERVAL, settled));
        }
        EventResult::Propagate
    });
    win.window().on_close_requested(|| {
        super::hide();
        slint::CloseRequestResponse::HideWindow
    });
}

/// The window follows the pointer until the button is let go: the system moves it, so it goes to
/// any monitor. It may take the focus with that; only the main window's focus closes it.
fn drag(win: &DesktopCallWindow) {
    #[cfg(test)]
    TEST_DRAGS.with(|d| d.set(d.get() + 1));
    DRAGGED.with(|d| d.set(true));
    if let Some(Err(e)) = win.window().with_winit_window(|w| w.drag_window()) {
        tracing::warn!(error = %e, "desktop call window could not be dragged");
    }
    // The system takes the pointer over, and on X11 the button's release never comes here. The
    // window would hold on to the press and the next click on a button would do nothing, so it is
    // let go now (after this event: the caller is inside its handling).
    let weak = win.as_weak();
    slint::Timer::single_shot(std::time::Duration::ZERO, move || {
        if let Some(win) = weak.upgrade() {
            win.window().dispatch_event(WindowEvent::PointerReleased {
                position: slint::LogicalPosition::default(),
                button: PointerEventButton::Left,
            });
        }
    });
}

/// The window has not moved for [`SAVE_INTERVAL`] after a drag.
fn settled() {
    WINDOW.with(|w| {
        if let Ok(w) = w.try_borrow()
            && let Some(win) = w.as_ref()
        {
            save_place(win);
            // Another monitor may have another scale, and winit then writes the window's flags.
            sticky::keep(win);
        }
    });
}

/// Saves where the window is, with the name of its monitor.
fn save_place(win: &DesktopCallWindow) {
    let found = win
        .window()
        .with_winit_window(|w| {
            let at = w.outer_position().ok()?;
            let size = w.outer_size();
            let window = Rect {
                x: at.x,
                y: at.y,
                w: size.width,
                h: size.height,
            };
            state::place_of(window, &screens(w))
        })
        .flatten();
    let app = LOCAL.with(|l| l.borrow().app.clone());
    if let Some(place) = found
        && let Some(app) = app.and_then(|a| a.upgrade())
    {
        tracing::info!(monitor = %place.monitor, x = place.x, y = place.y, "desktop call window moved");
        app.global::<SettingsStore>()
            .invoke_command("desktop-call-place".into(), place.to_arg().into());
    }
}

fn screen(m: &winit::monitor::MonitorHandle) -> Screen {
    let (at, size) = (m.position(), m.size());
    Screen {
        name: m.name().unwrap_or_default(),
        area: Rect {
            x: at.x,
            y: at.y,
            w: size.width,
            h: size.height,
        },
        scale: m.scale_factor(),
    }
}

fn screens(w: &winit::window::Window) -> Vec<Screen> {
    w.available_monitors().map(|m| screen(&m)).collect()
}

/// Puts the window where the user left it, else top right of the main window's monitor (the
/// primary one while the main window is in the tray). Read through the main window: the call
/// window has no native window before it shows. Without one the window manager places it.
fn place(win: &DesktopCallWindow, app: &AppWindow) {
    let at = app
        .window()
        .with_winit_window(|w| {
            let in_tray = current_mode() == Some(Mode::Hidden);
            let home = (!in_tray)
                .then(|| w.current_monitor())
                .flatten()
                .or_else(|| w.primary_monitor())
                .or_else(|| w.available_monitors().next())
                .map(|m| screen(&m));
            PLACE.with(|p| {
                state::place(
                    p.borrow().as_ref(),
                    &screens(w),
                    home.as_ref(),
                    SIZE,
                    Os::current(),
                )
            })
        })
        .flatten();
    if let Some((x, y)) = at {
        win.window()
            .set_position(slint::PhysicalPosition::new(x, y));
    }
}

/// Tests: how many drags were asked of the system.
#[cfg(test)]
pub(super) fn test_drags() -> u32 {
    TEST_DRAGS.with(Cell::get)
}

/// Tests: the open window.
#[cfg(test)]
pub(super) fn test_window() -> Option<DesktopCallWindow> {
    WINDOW.with(|w| w.borrow().as_ref().map(ComponentHandle::clone_strong))
}
