//! UI-thread side of the per-conversation AI access: fills the `AiAccessStore` global from the
//! backend's [`AiAccessData`] and sends its commands to the engine.
//!
//! Without the `mcp` cargo feature the store's `available` stays false (its default), so every
//! control is hidden: a build without the MCP server has nothing to offer.

use super::{UiHandle, model};
use crate::backend::{Cmd, McpAccessCmd};
use crate::mcp_access_data::{AiAccessData, AiAccessRow, HeldBox};
use crate::{AiAccessRow as SlintAiAccessRow, AiAccessStore, AppWindow, CallChatStore, SplitStore};
use slint::{ComponentHandle, SharedString};
use tokio::sync::mpsc::UnboundedSender;

fn row(r: AiAccessRow) -> SlintAiAccessRow {
    SlintAiAccessRow {
        id: r.id.into(),
        title: r.title.into(),
        level: r.level.into(),
        last_read: r.last_read.into(),
        attachments: r.attachments,
        channel: r.channel,
    }
}

impl UiHandle {
    /// Shows the AI access state: the switches, the controls' target and the enabled
    /// conversations of the overview.
    pub fn ai_access(&self, d: AiAccessData) {
        self.run(move |w: AppWindow| {
            let s = w.global::<AiAccessStore>();
            s.set_master_paused(d.master_paused);
            s.set_account_paused(d.account_paused);
            s.set_calendar_people(d.calendar_people);
            s.set_target_id(d.target_id.into());
            s.set_target_level(d.target_level.into());
            s.set_target_attachments(d.target_attachments);
            s.set_meeting_id(d.meeting_id.into());
            s.set_meeting_level(d.meeting_level.into());
            s.set_meeting_attachments(d.meeting_attachments);
            s.set_rows(model(d.rows.into_iter().map(row).collect()));
            s.set_connect_text(d.connect_text.into());
            s.set_account_label(d.account_label.into());
            s.set_bulk_team(d.bulk_team.into());
            s.set_bulk_names(model(
                d.bulk_names.into_iter().map(SharedString::from).collect(),
            ));
            s.set_bulk_count(i32::try_from(d.bulk_count).unwrap_or(i32::MAX));
            s.set_can_undo_bulk(d.can_undo_bulk);
            s.set_app_state(d.app_state.into());
            s.set_app_names(d.app_names.into());
            s.set_app_used(d.app_used.into());
            s.set_can_setup(d.can_setup);
            s.set_can_setup_desktop(d.can_setup_desktop);
            s.set_setup_prompt(d.setup_prompt.into());
            s.set_setup_busy(d.setup_busy);
            s.set_setup_ok(d.setup_ok);
            s.set_setup_result(d.setup_result.into());
            super::popout::sync_ai_access(&w);
        });
    }

    /// Opens the first-time explainer (the first time something is set above Blocked).
    pub fn ai_access_explainer(&self) {
        self.run(|w: AppWindow| w.global::<AiAccessStore>().set_explainer_open(true));
    }

    /// Opens the explanation of "Can read and reply by itself" (the first time it is picked).
    pub fn ai_access_reply_explainer(&self) {
        self.run(|w: AppWindow| {
            w.global::<AiAccessStore>().set_reply_explainer_open(true);
        });
    }

    /// Puts a held reply `text` in every message box that shows `conv`, if all of them are empty
    /// and none has the keyboard, and answers `done` with what happened. `main` says the open chat
    /// is `conv`: the engine knows it before the window does. `reply` is the reply bar over the
    /// open chat's box (the author and the start of the answered message).
    pub fn held_reply(
        &self,
        conv: String,
        main: bool,
        text: String,
        reply: Option<(String, String)>,
        done: tokio::sync::oneshot::Sender<HeldBox>,
    ) {
        self.run(move |w: AppWindow| {
            let _ = done.send(place_held(&w, &conv, main, &text, reply));
        });
    }

    /// Opens the confirmation of the Team menu's "Let AI read all channels…".
    pub fn ai_access_bulk(&self) {
        self.run(|w: AppWindow| w.global::<AiAccessStore>().set_bulk_open(true));
    }
}

/// [`UiHandle::held_reply`], on the UI thread: looks at every box first, so nothing is written
/// when one of them is in use.
fn place_held(
    w: &AppWindow,
    conv: &str,
    main: bool,
    text: &str,
    reply: Option<(String, String)>,
) -> HeldBox {
    let (split, call) = (w.global::<SplitStore>(), w.global::<CallChatStore>());
    // The keyboard of the chat page's boxes counts only while that page shows.
    let chat_page = matches!(w.get_view().as_str(), "chat" | "teams");
    // Whether each box that shows the chat is in use.
    let boxes = [
        main.then(|| !w.get_draft().is_empty() || (chat_page && w.get_composer_focused())),
        (split.get_open() && split.get_conv_id().as_str() == conv)
            .then(|| !split.get_draft().is_empty() || (chat_page && split.get_box_focused())),
        (call.get_open() && call.get_conv_id().as_str() == conv)
            .then(|| !call.get_draft().is_empty() || call.get_box_focused()),
        super::popout::box_in_use(conv),
    ];
    if boxes.contains(&Some(true)) {
        return HeldBox::InUse;
    }
    if boxes.iter().all(Option::is_none) {
        return HeldBox::NotShown;
    }
    if main {
        w.set_draft(text.into());
        w.set_cursor_tick(w.get_cursor_tick() + 1);
        if let Some((author, preview)) = reply {
            w.set_reply_author(render::strip_bidi_controls(&author).into());
            w.set_reply_preview(render::strip_bidi_controls(&preview).into());
        }
    }
    super::fill_second_boxes(w, conv, text);
    HeldBox::Placed
}

/// Connects the store's `command` callback to the engine's command channel, and turns the
/// controls on when this build has the MCP server.
pub fn install(w: &AppWindow, tx: UnboundedSender<Cmd>) {
    let store = w.global::<AiAccessStore>();
    #[cfg(feature = "mcp")]
    store.set_available(true);
    store.on_command(move |name, arg| match McpAccessCmd::parse(&name, &arg) {
        Some(c) => {
            let _ = tx.send(Cmd::McpAccess(c));
        }
        None => tracing::warn!(%name, "unknown AI access command"),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;

    fn window() -> AppWindow {
        thread_local! { static INIT: std::sync::Once = const { std::sync::Once::new() }; }
        INIT.with(|once| once.call_once(i_slint_backend_testing::init_no_event_loop));
        AppWindow::new().unwrap()
    }

    fn handle(w: &AppWindow) -> UiHandle {
        UiHandle::new(w.as_weak())
    }

    #[test]
    fn a_row_keeps_every_field() {
        let r = row(AiAccessRow {
            id: "19:x".into(),
            title: "Zoe".into(),
            level: "read_draft".into(),
            last_read: "last read by AI: today 14:30".into(),
            attachments: true,
            channel: true,
        });
        assert_eq!(
            (
                r.id.as_str(),
                r.title.as_str(),
                r.level.as_str(),
                r.last_read.as_str()
            ),
            ("19:x", "Zoe", "read_draft", "last read by AI: today 14:30")
        );
        assert!(r.attachments && r.channel);
    }

    #[test]
    fn the_data_fills_the_store() {
        let w = window();
        handle(&w).ai_access(AiAccessData {
            master_paused: true,
            account_paused: true,
            calendar_people: true,
            target_id: "19:x".into(),
            target_level: "read".into(),
            target_attachments: true,
            meeting_id: "19:meeting_x@thread.v2".into(),
            meeting_level: "read_draft".into(),
            meeting_attachments: true,
            rows: vec![AiAccessRow {
                id: "19:x".into(),
                title: "Zoe".into(),
                level: "read".into(),
                last_read: String::new(),
                attachments: true,
                channel: false,
            }],
            connect_text: "claude mcp add".into(),
            account_label: "work".into(),
            bulk_team: "Zebra".into(),
            bulk_names: vec!["General".into(), "Roadmap".into()],
            bulk_count: 2,
            can_undo_bulk: true,
            ..AiAccessData::default()
        });
        let s = w.global::<AiAccessStore>();
        assert!(s.get_master_paused() && s.get_account_paused() && s.get_calendar_people());
        assert_eq!(s.get_bulk_team().as_str(), "Zebra");
        let names: Vec<String> = s.get_bulk_names().iter().map(|n| n.to_string()).collect();
        assert_eq!(names, ["General", "Roadmap"]);
        assert_eq!(s.get_bulk_count(), 2);
        assert!(s.get_can_undo_bulk());
        assert_eq!(s.get_target_id().as_str(), "19:x");
        assert_eq!(s.get_target_level().as_str(), "read");
        assert_eq!(s.get_meeting_id().as_str(), "19:meeting_x@thread.v2");
        assert_eq!(s.get_meeting_level().as_str(), "read_draft");
        assert!(s.get_target_attachments() && s.get_meeting_attachments());
        assert_eq!(s.get_rows().row_count(), 1);
        assert_eq!(s.get_rows().row_data(0).unwrap().title.as_str(), "Zoe");
        assert!(s.get_rows().row_data(0).unwrap().attachments);
        assert_eq!(s.get_connect_text().as_str(), "claude mcp add");
        assert_eq!(s.get_account_label().as_str(), "work");
        // Empty data clears what was there.
        handle(&w).ai_access(AiAccessData::default());
        assert_eq!(s.get_rows().row_count(), 0);
        assert!(!s.get_master_paused());
        assert!(!s.get_target_attachments() && !s.get_meeting_attachments());
        assert_eq!(s.get_bulk_names().row_count(), 0);
        assert_eq!(s.get_bulk_count(), 0);
        assert!(!s.get_can_undo_bulk());
    }

    #[test]
    fn the_explainer_opens_from_rust() {
        let w = window();
        assert!(!w.global::<AiAccessStore>().get_explainer_open());
        handle(&w).ai_access_explainer();
        assert!(w.global::<AiAccessStore>().get_explainer_open());
    }

    #[test]
    fn the_reply_explanation_opens_from_rust() {
        let w = window();
        assert!(!w.global::<AiAccessStore>().get_reply_explainer_open());
        handle(&w).ai_access_reply_explainer();
        assert!(w.global::<AiAccessStore>().get_reply_explainer_open());
        assert!(!w.global::<AiAccessStore>().get_explainer_open());
    }

    const CHAT: &str = "19:chat@thread.v2";

    /// What the boxes of `CHAT` do with a held reply; `main` as the engine says.
    fn held(w: &AppWindow, main: bool) -> HeldBox {
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let bar = Some(("Karim Nabil".to_string(), "Is it ready?".to_string()));
        handle(w).held_reply(CHAT.into(), main, "I will check".into(), bar, tx);
        rx.try_recv().expect("an answer at once")
    }

    #[test]
    fn a_held_reply_fills_the_open_chats_empty_box_and_never_one_with_text() {
        let w = window();
        assert_eq!(held(&w, false), HeldBox::NotShown);
        assert_eq!(w.get_draft(), "", "another chat's box stays as it is");
        w.set_draft("my own words".into());
        assert_eq!(held(&w, true), HeldBox::InUse);
        assert_eq!(w.get_draft(), "my own words");
        assert_eq!(w.get_reply_author(), "");
        w.set_draft("".into());
        assert_eq!(held(&w, true), HeldBox::Placed);
        assert_eq!(w.get_draft(), "I will check");
        assert_eq!(w.get_reply_author(), "Karim Nabil");
        assert_eq!(w.get_reply_preview(), "Is it ready?");
    }

    #[test]
    fn a_held_reply_leaves_a_box_with_the_keyboard_alone() {
        let w = window();
        w.set_composer_focused(true);
        assert_eq!(held(&w, true), HeldBox::InUse);
        assert_eq!(w.get_draft(), "");
        // Another page is open: nobody types in that box.
        w.set_view("calendar".into());
        assert_eq!(held(&w, true), HeldBox::Placed);
    }

    #[test]
    fn a_held_reply_goes_to_the_split_pane_and_waits_while_any_box_of_the_chat_is_in_use() {
        let w = window();
        let s = w.global::<SplitStore>();
        s.set_conv_id(CHAT.into());
        assert_eq!(held(&w, false), HeldBox::NotShown, "the pane is closed");
        s.set_open(true);
        s.set_box_focused(true);
        assert_eq!(held(&w, false), HeldBox::InUse);
        s.set_box_focused(false);
        // The open chat is the same one, and its box has text: neither box changes.
        w.set_draft("typing".into());
        assert_eq!(held(&w, true), HeldBox::InUse);
        assert_eq!(s.get_draft(), "");
        assert_eq!(held(&w, false), HeldBox::Placed);
        assert_eq!(s.get_draft(), "I will check");
        assert_eq!(w.get_draft(), "typing");
    }

    #[test]
    fn the_bulk_confirmation_opens_from_rust() {
        let w = window();
        assert!(!w.global::<AiAccessStore>().get_bulk_open());
        handle(&w).ai_access_bulk();
        assert!(w.global::<AiAccessStore>().get_bulk_open());
    }

    #[test]
    fn commands_reach_the_engine_and_unknown_ones_do_not() {
        let w = window();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        install(&w, tx);
        let s = w.global::<AiAccessStore>();
        s.invoke_command("block-all".into(), "".into());
        s.invoke_command("set-level".into(), "19:x\tread".into());
        s.invoke_command("team-channels".into(), "19:t@thread.tacv2".into());
        s.invoke_command("set-attachments".into(), "19:x\ton".into());
        s.invoke_command("nonsense".into(), "".into());
        assert!(matches!(
            rx.try_recv(),
            Ok(Cmd::McpAccess(McpAccessCmd::BlockAll))
        ));
        assert!(matches!(
            rx.try_recv(),
            Ok(Cmd::McpAccess(McpAccessCmd::SetLevel(_, Some(_))))
        ));
        assert!(matches!(
            rx.try_recv(),
            Ok(Cmd::McpAccess(McpAccessCmd::TeamChannels(_)))
        ));
        assert!(matches!(
            rx.try_recv(),
            Ok(Cmd::McpAccess(McpAccessCmd::SetAttachments(_, true)))
        ));
        assert!(rx.try_recv().is_err(), "the unknown command sent nothing");
    }

    #[test]
    fn the_controls_are_available_only_with_the_mcp_feature() {
        let w = window();
        assert!(!w.global::<AiAccessStore>().get_available());
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        install(&w, tx);
        assert_eq!(
            w.global::<AiAccessStore>().get_available(),
            cfg!(feature = "mcp")
        );
    }
}
