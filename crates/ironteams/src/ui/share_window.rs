//! "Pop out" on a received screen share: the shared screen in a `ShareWindow` of its own, with
//! the zoom tools. Like the chat pop-out its globals are its own, so the call's picture and the
//! presenter's name are copied in here on every update (`update`), and the window closes when the
//! share ends. One window at a time; popping out again brings it back.

use super::{call, settings};
use crate::backend::settings::Look;
use crate::{AppWindow, CallStore, ShareWindow, Theme};
use slint::ComponentHandle;
use std::cell::RefCell;

thread_local! {
    static WINDOW: RefCell<Option<ShareWindow>> = const { RefCell::new(None) };
    /// The look Settings applied last, for a window opened later (each window has its own `Theme`).
    static LOOK: RefCell<Option<Look>> = const { RefCell::new(None) };
}

/// Settings applied a new look: the window, open or opened later, follows it.
pub(crate) fn apply_look(lk: &Look) {
    LOOK.with(|l| *l.borrow_mut() = Some(lk.clone()));
    WINDOW.with(|w| {
        if let Ok(w) = w.try_borrow()
            && let Some(win) = w.as_ref()
        {
            settings::apply_look(&win.global::<Theme>(), lk);
        }
    });
}

/// Who presents, as the content stage says it.
pub(super) fn who(s: &CallStore) -> String {
    let presenter = s.get_presenter();
    if !presenter.is_empty() {
        presenter.to_string()
    } else if s.get_kind() == "direct" {
        s.get_title().to_string()
    } else {
        "Someone".into()
    }
}

fn fill(win: &ShareWindow, s: &CallStore) {
    win.set_video(s.get_content_video());
    win.set_has_video(s.get_has_content());
    win.set_who(who(s).into());
}

/// Opens the window on the call's shared screen (the content stage's "Pop out").
pub(crate) fn open(app: &AppWindow) {
    let s = app.global::<CallStore>();
    if !call::shared(&s) {
        return;
    }
    WINDOW.with(|w| {
        let Ok(mut w) = w.try_borrow_mut() else {
            return;
        };
        if w.is_none() {
            let Ok(win) = ShareWindow::new() else {
                tracing::warn!("the shared screen's window could not be created");
                return;
            };
            super::share_view::wire(&win);
            LOOK.with(|l| {
                if let Some(lk) = l.borrow().as_ref() {
                    settings::apply_look(&win.global::<Theme>(), lk);
                }
            });
            *w = Some(win);
        }
        if let Some(win) = w.as_ref() {
            fill(win, &s);
            if win.show().is_ok() {
                tracing::info!("shared screen popped out");
            }
        }
    });
}

/// The call's shared screen changed (a new picture, a new presenter, the share ended): the open
/// window follows, and closes when nobody presents any more.
pub(super) fn update(s: &CallStore) {
    WINDOW.with(|w| {
        let Ok(w) = w.try_borrow() else {
            return;
        };
        let Some(win) = w.as_ref() else {
            return;
        };
        if call::shared(s) {
            fill(win, s);
        } else if win.window().is_visible() {
            win.set_video(Default::default());
            win.set_has_video(false);
            let _ = win.hide();
        }
    });
}

/// Whether the window is open: the shared screen is seen there even while the main window is
/// out of sight (`call::send_seen`).
pub(crate) fn is_open() -> bool {
    WINDOW.with(|w| {
        w.try_borrow()
            .is_ok_and(|w| w.as_ref().is_some_and(|win| win.window().is_visible()))
    })
}
