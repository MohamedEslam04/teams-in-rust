//! Split view: a second chat in a pane right of the open one, inside the main window
//! (`SplitStore`, `ChatColumn`). It takes the pop-out window's path: the engine renders the chat's
//! newest messages and its header after each render (`render_split`, `render_second_headers`) and
//! the pane's box, the main composer, sends through the engine's send path (`MediaStore`
//! "split-send"). One chat at a time; opening another replaces it.

use super::popout::patch_rows;
use super::{UiHandle, img, model, model_sync, rgb, tiles};
use crate::data::{HeaderData, MsgData};
use crate::{Msg, SplitStore};
use slint::{ComponentHandle, Model};
use std::cell::RefCell;

thread_local! {
    /// The split chat's rows and the print of each (`model_sync`).
    static ROWS: RefCell<Option<model_sync::Synced<Msg>>> = const { RefCell::new(None) };
}

impl UiHandle {
    /// Shows `conv` in the split pane and makes the pane the active one.
    pub fn split_open(&self, conv: String, title: String) {
        let me = self.clone();
        self.run(move |app| {
            let s = app.global::<SplitStore>();
            if s.get_conv_id().as_str() != conv {
                forget_chat(&s);
                // The next messages are a new chat's: they start at the newest one.
                s.set_messages(model(Vec::new()));
            }
            s.set_conv_id(conv.into());
            s.set_title(title.into());
            s.set_active(true);
            s.set_open(true);
            s.set_scroll_tick(s.get_scroll_tick() + 1);
            s.set_focus_tick(s.get_focus_tick() + 1);
            super::popout::sync_ai_access(&app);
            if !app.get_split_fits() {
                me.banner("Make the window wider to see the split view".into());
            }
        });
    }

    /// The split chat's header: its photo or initials, and a 1:1 chat's person and presence.
    pub fn split_header(&self, h: HeaderData) {
        self.run(move |app| {
            let s = app.global::<SplitStore>();
            if !s.get_open() || s.get_conv_id().as_str() != h.id {
                return;
            }
            let (avatar, has) = img(&h.avatar);
            if !h.title.is_empty() {
                s.set_title(h.title.into());
            }
            s.set_avatar(avatar);
            s.set_has_avatar(has);
            s.set_tiles(tiles(&h.tiles));
            s.set_initials(h.initials.into());
            s.set_color(rgb(h.color));
            s.set_kind(h.kind.into());
            s.set_person(h.person.into());
            s.set_presence(h.presence.into());
        });
    }

    /// The messages of the split chat.
    pub fn split_messages(&self, msgs: Vec<MsgData>) {
        self.run(move |app| {
            let s = app.global::<SplitStore>();
            if !s.get_open() {
                return;
            }
            let first = s.get_messages().row_count() == 0;
            ROWS.with(|cell| patch_rows(cell, &s.get_messages(), |m| s.set_messages(m), msgs));
            if first {
                // A chat just opened: at its newest message, like the main view.
                s.set_scroll_tick(s.get_scroll_tick() + 1);
            }
        });
    }

    /// The pane was closed: its rows go.
    pub fn split_close(&self) {
        self.run(move |app| {
            let s = app.global::<SplitStore>();
            s.set_open(false);
            s.set_active(false);
            s.set_conv_id("".into());
            forget_chat(&s);
            s.set_messages(model(Vec::new()));
            ROWS.with(|cell| *cell.borrow_mut() = None);
        });
    }
}

/// Another chat (or none) goes in the pane: its box, its header and its choices go.
fn forget_chat(s: &SplitStore<'_>) {
    s.set_draft("".into());
    s.set_important(false);
    s.set_urgent(false);
    s.set_avatar(Default::default());
    s.set_has_avatar(false);
    s.set_tiles(Default::default());
    s.set_initials("".into());
    s.set_kind("".into());
    s.set_person("".into());
    s.set_presence("".into());
}
