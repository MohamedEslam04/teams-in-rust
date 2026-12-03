//! The call's chat beside the stage (`CallChatStore`, `ChatColumn` in app.slint): a meeting's
//! chat, a group call's group chat or a 1:1 call's 1:1 chat. It takes the split view's path
//! (`split.rs`): the engine pushes the chat's newest messages and its header after each render,
//! and the panel's box, the main composer, sends through the engine's send path (`MediaStore`
//! "call-chat-send"). While the panel is closed the engine counts what came (`call_chat_badge`).

use super::popout::patch_rows;
use super::{UiHandle, img, model, model_sync, rgb, tiles};
use crate::data::{HeaderData, MsgData};
use crate::{CallChatStore, Msg};
use slint::{ComponentHandle, Model};
use std::cell::RefCell;

thread_local! {
    /// The panel's rows and the print of each (`model_sync`).
    static ROWS: RefCell<Option<model_sync::Synced<Msg>>> = const { RefCell::new(None) };
}

impl UiHandle {
    /// Shows `conv` in the call's chat panel.
    pub fn call_chat_open(&self, conv: String, title: String) {
        self.run(move |app| {
            let s = app.global::<CallChatStore>();
            if s.get_conv_id().as_str() != conv {
                forget_chat(&s);
                // A new chat's messages start at the newest one.
                s.set_messages(model(Vec::new()));
            }
            s.set_conv_id(conv.into());
            s.set_title(title.into());
            s.set_open(true);
            s.set_unread(0);
            s.set_scroll_tick(s.get_scroll_tick() + 1);
            s.set_focus_tick(s.get_focus_tick() + 1);
        });
    }

    /// The panel chat's header: its photo or initials, and a 1:1 chat's person and presence.
    pub fn call_chat_header(&self, h: HeaderData) {
        self.run(move |app| {
            let s = app.global::<CallChatStore>();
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

    /// The messages of the panel's chat.
    pub fn call_chat_messages(&self, msgs: Vec<MsgData>) {
        self.run(move |app| {
            let s = app.global::<CallChatStore>();
            if !s.get_open() {
                return;
            }
            let first = s.get_messages().row_count() == 0;
            ROWS.with(|cell| patch_rows(cell, &s.get_messages(), |m| s.set_messages(m), msgs));
            if first {
                s.set_scroll_tick(s.get_scroll_tick() + 1);
            }
        });
    }

    /// The panel closed, or the call it belonged to ended: its rows go. The draft stays while
    /// the chat is the same (the panel may open again in this call).
    pub fn call_chat_close(&self, call_ended: bool) {
        self.run(move |app| {
            let s = app.global::<CallChatStore>();
            s.set_open(false);
            s.set_messages(model(Vec::new()));
            ROWS.with(|cell| *cell.borrow_mut() = None);
            if call_ended {
                s.set_conv_id("".into());
                forget_chat(&s);
                s.set_unread(0);
                s.set_toast_name("".into());
                s.set_toast_text("".into());
            }
        });
    }

    /// While the panel is closed: how many messages came, and the newest one's toast (who, and
    /// the start of its text) when one just came.
    pub fn call_chat_badge(&self, unread: usize, toast: Option<(String, String)>) {
        self.run(move |app| {
            let s = app.global::<CallChatStore>();
            s.set_unread(i32::try_from(unread).unwrap_or(i32::MAX));
            if let Some((name, text)) = toast {
                s.set_toast_name(name.into());
                s.set_toast_text(text.into());
            }
        });
    }
}

/// Another chat (or none) goes in the panel: its box, its header and its choices go.
fn forget_chat(s: &CallChatStore<'_>) {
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
