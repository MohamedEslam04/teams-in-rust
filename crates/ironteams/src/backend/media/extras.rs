//! More of the message menu: Share to Outlook and Report this message, and a second chat next to
//! the open one: popped out into its own window ("Pop out chat") or in the main window's split pane
//! ("Open in split view").

use crate::backend::Engine;
use crate::backend::outbox::{row_from_outbox, without_sent_copies};
use crate::backend::render::MsgMarks;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use store::ConvKind;
use teams_proto::delivery::Importance;

/// Messages the pop-out window and the split pane show (the newest ones).
const POPOUT_ROWS: usize = 200;

/// Where a second chat shows next to the main view. Both take the same path: the engine keeps the
/// chat's id, pushes its newest messages (and queued sends) after each render, and its message box
/// sends like the open chat's (`popout_send`, `Engine::send_from`): while that box is in use the
/// composer paths write to its chat (`Cmd::ComposeTo`).
#[derive(Clone, Copy)]
pub(super) enum Second {
    /// Its own window ("Pop out chat").
    PopOut,
    /// The main window's pane right of the open chat ("Open in split view").
    Split,
    /// The call window's panel beside the stage: the chat of the call that runs (`call_chat.rs`).
    Call,
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Subject and HTML body of the Outlook draft made from a message: who wrote it, where and
/// when, then the message itself.
pub(super) fn outlook_draft(
    sender: &str,
    place: &str,
    when: &str,
    subject: &str,
    html: &str,
) -> (String, String) {
    let subject = if subject.trim().is_empty() {
        format!("Message from {sender}")
    } else {
        subject.trim().to_string()
    };
    let mut about = vec![format!("<b>{}</b>", escape(sender))];
    about.extend(
        [place, when]
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| escape(s)),
    );
    let body = format!("<p>{}</p>{html}", about.join(" · "));
    (subject, body)
}

impl Engine {
    /// "Pop out chat" and "Open in split view": shows the chat in its own window or in the split
    /// pane. Channels stay in the main view.
    pub(super) async fn second_open(
        self: &Arc<Self>,
        conv: &str,
        to: Second,
    ) -> anyhow::Result<()> {
        let row = self.store.lock().unwrap().conversation(conv)?;
        let Some(row) = row else {
            return Ok(());
        };
        if row.kind == ConvKind::Channel {
            self.ui.banner(
                match to {
                    Second::PopOut => "Pop out is available for chats; channels stay here",
                    Second::Split => "Split view is available for chats; channels stay here",
                    Second::Call => "This meeting's chat is in its channel",
                }
                .into(),
            );
            return Ok(());
        }
        let title = if row.title.trim().is_empty() {
            "Chat".to_string()
        } else {
            row.title.clone()
        };
        let before = {
            let mut media = self.media.lock().unwrap();
            let slot = match to {
                Second::PopOut => &mut media.popout,
                Second::Split => &mut media.split,
                Second::Call => &mut media.call_chat,
            };
            slot.replace(conv.to_string())
        };
        match to {
            Second::PopOut => self.ui.popout_open(conv.to_string(), title),
            Second::Split => self.ui.split_open(conv.to_string(), title),
            Second::Call => self.ui.call_chat_open(conv.to_string(), title),
        }
        if before.as_deref() != Some(conv) {
            // Its box was in use for the chat it showed: it now writes to this one.
            if let Some(old) = before {
                self.second_box_gone(&old, Some(conv.to_string()));
            }
            // The box starts with the chat's stored draft, as the open chat's does.
            let draft = self.stored_draft_text(conv);
            if !draft.is_empty() {
                self.ui.second_draft(conv.to_string(), draft);
            }
        }
        self.render_second(to);
        self.render_second_headers();
        let empty = self
            .store
            .lock()
            .unwrap()
            .messages_before(conv, None, 1)?
            .is_empty();
        if empty && !self.offline.load(Ordering::Relaxed) {
            let page = self
                .client
                .messages(conv, None, crate::backend::PAGE as u32)
                .await?;
            self.store_newest_page(conv, &page.messages);
            self.mark(|d| d.messages = true);
        }
        Ok(())
    }

    /// The chat the split pane shows.
    pub(in crate::backend) fn split_conv(&self) -> Option<String> {
        self.media.lock().unwrap().split.clone()
    }

    /// The chat the pop-out window shows.
    pub(in crate::backend) fn popout_conv(&self) -> Option<String> {
        self.media.lock().unwrap().popout.clone()
    }

    /// The chat the call window's chat panel shows.
    pub(in crate::backend) fn call_chat_conv(&self) -> Option<String> {
        self.media.lock().unwrap().call_chat.clone()
    }

    /// A chat is popped out into its own window.
    pub(in crate::backend) fn popout_is_open(&self) -> bool {
        self.media.lock().unwrap().popout.is_some()
    }

    /// Pushes the popped-out chat's messages (and its queued sends) to its window.
    pub(in crate::backend) fn render_popout(self: &Arc<Self>) {
        self.render_second(Second::PopOut);
    }

    /// Pushes the split chat's messages (and its queued sends) to the split pane.
    pub(in crate::backend) fn render_split(self: &Arc<Self>) {
        self.render_second(Second::Split);
    }

    /// Pushes the header of each second chat (its photo or initials, and a 1:1 chat's person and
    /// presence) to the split pane and the pop-out window.
    pub(in crate::backend) fn render_second_headers(self: &Arc<Self>) {
        let (split, popout, call) = {
            let media = self.media.lock().unwrap();
            (
                media.split.clone(),
                media.popout.clone(),
                media.call_chat.clone(),
            )
        };
        if let Some(conv) = call {
            self.ui.call_chat_header(self.header_data(&conv, ""));
        }
        if let Some(conv) = split {
            self.ui.split_header(self.header_data(&conv, ""));
        }
        if let Some(conv) = popout {
            self.ui.popout_header(self.header_data(&conv, ""));
        }
    }

    /// Whether `conv` shows in a second chat (the pop-out window, the split pane, the call's
    /// panel) or is the chat of the call that runs, whose Chat button counts what comes. A live
    /// message for such a chat that is not the open one still needs `render_second`.
    pub(in crate::backend) fn second_shows(&self, conv: &str) -> bool {
        let shown = {
            let media = self.media.lock().unwrap();
            [&media.popout, &media.split, &media.call_chat]
                .iter()
                .any(|slot| slot.as_deref() == Some(conv))
        };
        shown
            || self
                .calls
                .running_chat()
                .is_some_and(|(chat, _)| chat == conv)
    }

    /// The rows of a second chat: its newest stored messages, then what is still on its way:
    /// messages sent and waiting for their echo (`view.pending`), then the outbox. One whose
    /// server copy is stored is not shown twice.
    pub(super) fn second_rows(&self, conv: &str) -> Vec<store::MessageRow> {
        let waiting: Vec<store::MessageRow> = self
            .view
            .lock()
            .unwrap()
            .pending
            .iter()
            .map(|(_, row)| row.clone())
            .filter(|row| row.conversation_id == conv && row.parent_id.is_none())
            .collect();
        let st = self.store.lock().unwrap();
        let mut rows = st
            .messages_before(conv, None, POPOUT_ROWS)
            .unwrap_or_default();
        let mut queued = waiting;
        queued.extend(
            st.outbox_for(conv)
                .unwrap_or_default()
                .iter()
                .map(|item| row_from_outbox(item, &self.me, &self.my_name)),
        );
        let (queued, _) = without_sent_copies(&rows, queued, &self.me);
        rows.extend(queued);
        rows
    }

    pub(super) fn render_second(self: &Arc<Self>, to: Second) {
        let conv = {
            let media = self.media.lock().unwrap();
            match to {
                Second::PopOut => media.popout.clone(),
                Second::Split => media.split.clone(),
                Second::Call => media.call_chat.clone(),
            }
        };
        let Some(conv) = conv else {
            return;
        };
        let rows = self.second_rows(&conv);
        let msgs = self.build_msgs(&rows, false, &None, &HashMap::new(), &MsgMarks::default());
        match to {
            Second::PopOut => self.ui.popout_messages(msgs),
            Second::Split => self.ui.split_messages(msgs),
            Second::Call => self.ui.call_chat_messages(msgs),
        }
    }

    /// Send in the pop-out window's (or the split pane's) message box: the text, the box's chips
    /// and cards go to `conv` the way the open chat's box sends (`send_from`), with the
    /// importance chosen in that box ("high", "urgent" or "" for standard).
    pub(super) async fn popout_send(
        self: &Arc<Self>,
        conv: &str,
        importance: &str,
        text: &str,
    ) -> anyhow::Result<()> {
        if conv.is_empty() {
            return Ok(());
        }
        self.view.lock().unwrap().importance = match importance {
            "high" => Importance::Important,
            "urgent" => Importance::Urgent,
            _ => Importance::Standard,
        };
        self.send_from(Some(conv.to_string()), text.to_string(), String::new())
            .await
    }

    /// The pop-out window or the split pane closed: its box is no longer the one in use.
    pub(super) fn second_close(self: &Arc<Self>, to: Second) {
        let gone = {
            let mut media = self.media.lock().unwrap();
            match to {
                Second::PopOut => media.popout.take(),
                Second::Split => media.split.take(),
                Second::Call => media.call_chat.take(),
            }
        };
        if let Some(conv) = gone {
            self.second_box_gone(&conv, None);
        }
        match to {
            Second::Split => self.ui.split_close(),
            Second::Call => self.ui.call_chat_close(false),
            Second::PopOut => {}
        }
    }

    /// "Share to Outlook": makes an Outlook draft of the message and opens it in Outlook on the
    /// web. Nothing is sent: the user adds recipients there.
    pub(super) async fn share_to_outlook(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        let row = self.store.lock().unwrap().message(id)?;
        let Some(row) = row else { return Ok(()) };
        if self.offline.load(Ordering::Relaxed) {
            self.ui.banner("Share to Outlook needs a connection".into());
            return Ok(());
        }
        let place = self
            .store
            .lock()
            .unwrap()
            .conversation(&row.conversation_id)
            .ok()
            .flatten()
            .map(|c| c.title)
            .unwrap_or_default();
        let when = appearance::formats::local(row.compose_ms)
            .map(|t| {
                format!(
                    "{} {}",
                    t.format("%Y-%m-%d"),
                    appearance::formats::time_of(&t)
                )
            })
            .unwrap_or_default();
        let subject = serde_json::from_str::<serde_json::Value>(&row.reactions_json)
            .ok()
            .and_then(|p| p.get("s").and_then(|s| s.as_str()).map(str::to_string))
            .unwrap_or_default();
        let (subject, body) =
            outlook_draft(&row.sender_name, &place, &when, &subject, &row.content_html);
        let link = self.client.create_mail_draft(&subject, &body).await?;
        if link.starts_with("https://") {
            let _ = crate::external::open(&link);
            self.ui
                .info("Draft created in Outlook. Add recipients there to send it.".into());
        } else {
            self.ui
                .info("Draft saved in your Outlook Drafts folder".into());
        }
        Ok(())
    }

    /// "Report this message". UNVERIFIED: the call Teams makes to report a message was never
    /// captured (docs/protocol.md, "Message actions"), so nothing is sent and the user is told.
    pub(super) async fn report_message(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        report_message_unverified(id)
    }
}

/// The report request would go here once the Teams call is known. It always refuses today.
fn report_message_unverified(_id: &str) -> anyhow::Result<()> {
    anyhow::bail!(
        "Reporting a message is not available in IronTeams yet. Use Report this message in Teams on the web"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outlook_draft_names_the_sender_place_and_time() {
        let (subject, body) =
            outlook_draft("Ann <A&B>", "Design", "2026-11-20 10:00", "", "<p>hi</p>");
        assert_eq!(subject, "Message from Ann <A&B>");
        assert_eq!(
            body,
            "<p><b>Ann &lt;A&amp;B&gt;</b> · Design · 2026-11-20 10:00</p><p>hi</p>"
        );
    }

    #[test]
    fn outlook_draft_keeps_a_post_subject_and_skips_empty_parts() {
        let (subject, body) = outlook_draft("Ann", "", "", " Weekly update ", "<p>x</p>");
        assert_eq!(subject, "Weekly update");
        assert_eq!(body, "<p><b>Ann</b></p><p>x</p>");
    }

    #[test]
    fn report_says_it_is_not_available() {
        let err = report_message_unverified("1").unwrap_err().to_string();
        assert!(err.contains("not available"), "{err}");
    }

    // ---- the second chat's message box (`Cmd::ComposeTo`, `popout_send`) ----

    use crate::backend::{Cmd, MediaCmd, ScheduledCmd};

    const OPEN: &str = "48:notes";
    const SECOND: &str = "19:second@thread.v2";

    fn conversation(id: &str, kind: ConvKind, title: &str) -> store::ConversationRow {
        store::ConversationRow {
            id: id.into(),
            kind,
            title: title.into(),
            team_id: None,
            team_name: None,
            last_activity_ms: 1,
            last_preview: String::new(),
            unread: false,
            favorite: false,
            read_horizon_ms: 0,
        }
    }

    /// An offline engine on an in-memory store, with Notes open and a second chat to show next to it.
    fn engine() -> Arc<Engine> {
        i_slint_backend_testing::init_no_event_loop();
        let window = crate::AppWindow::new().unwrap();
        let ui = crate::ui_api::UiHandle::new(slint::ComponentHandle::as_weak(&window));
        let store = store::Store::open_in_memory().unwrap();
        store
            .upsert_conversation(&conversation(OPEN, ConvKind::Notes, "Notes"))
            .unwrap();
        store
            .upsert_conversation(&conversation(SECOND, ConvKind::OneOnOne, "Second"))
            .unwrap();
        let e = Engine::new(
            teams_proto::Client::offline("test").unwrap(),
            store,
            session::Config::default(),
            ui,
            "8:me".into(),
            "Me".into(),
        );
        e.offline.store(true, Ordering::Relaxed);
        e.connected.store(false, Ordering::Relaxed);
        e.view.lock().unwrap().current = Some(OPEN.into());
        e
    }

    async fn run(e: &Arc<Engine>, cmd: Cmd) {
        e.clone().handle(cmd).await;
    }

    fn second_send(importance: &str, text: &str) -> Cmd {
        Cmd::Media(MediaCmd::PopOutSend {
            conv: SECOND.into(),
            importance: importance.into(),
            text: text.into(),
        })
    }

    fn outbox(e: &Engine, conv: &str) -> Vec<store::OutboxItem> {
        e.store.lock().unwrap().outbox_for(conv).unwrap()
    }

    fn chips(e: &Engine, conv: &str) -> Vec<String> {
        let v = e.view.lock().unwrap();
        v.attachments
            .get(conv)
            .map(|l| l.iter().map(|a| a.name.clone()).collect())
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn the_second_box_sends_to_its_chat_and_the_main_box_to_the_open_chat() {
        let e = engine();
        run(&e, second_send("", "from the split")).await;
        let q = outbox(&e, SECOND);
        assert_eq!(q.len(), 1);
        assert!(q[0].html.contains("from the split"), "{}", q[0].html);
        assert!(outbox(&e, OPEN).is_empty(), "nothing for the open chat");

        // Even while the second box is in use, the main box's Send is the open chat's.
        run(&e, Cmd::ComposeTo(Some(SECOND.into()))).await;
        run(&e, Cmd::Send("from the main box".into(), String::new())).await;
        let q = outbox(&e, OPEN);
        assert_eq!(q.len(), 1);
        assert!(q[0].html.contains("from the main box"), "{}", q[0].html);
        assert_eq!(
            outbox(&e, SECOND).len(),
            1,
            "the second chat got nothing more"
        );
    }

    /// A message sent from a second chat's box leaves the outbox when the server takes it and
    /// waits in `view.pending` for its echo. The panel must keep showing it there, then show
    /// the stored copy once, never nothing in between.
    #[tokio::test]
    async fn a_sent_message_stays_in_the_second_chat_until_its_echo_replaces_it() {
        let e = engine();
        run(&e, second_send("", "hello call")).await;
        let item = outbox(&e, SECOND).remove(0);
        // What `sent` does: the item leaves the outbox, its row waits for the echo.
        let cmid = item.client_message_id.clone();
        e.store.lock().unwrap().remove(&cmid).unwrap();
        let row = row_from_outbox(&item, "8:me", "Me");
        e.view.lock().unwrap().pending.push((cmid.clone(), row));
        let shown = e.second_rows(SECOND);
        assert_eq!(shown.len(), 1, "the sent message is still in the panel");
        assert!(shown[0].content_html.contains("hello call"));

        // The echo is stored: the server's copy replaces the clock copy.
        let mut echo = row_from_outbox(&item, "8:me", "Me");
        echo.id = "1764000000001".into();
        e.store.lock().unwrap().upsert_message(&echo).unwrap();
        let shown = e.second_rows(SECOND);
        assert_eq!(shown.len(), 1, "no copy under the sent one");
        assert_eq!(shown[0].id, "1764000000001");
        assert!(
            e.second_rows(OPEN).is_empty(),
            "another chat's pending rows stay out"
        );
    }

    #[test]
    fn the_calls_panel_chat_counts_as_shown_in_a_second_chat() {
        let e = engine();
        assert!(!e.second_shows(SECOND));
        e.media.lock().unwrap().call_chat = Some(SECOND.into());
        assert!(e.second_shows(SECOND));
        assert!(!e.second_shows(OPEN));
    }

    #[tokio::test]
    async fn the_second_box_sends_with_the_importance_chosen_in_it() {
        let e = engine();
        run(&e, second_send("urgent", "now")).await;
        run(&e, second_send("high", "soon")).await;
        let q = outbox(&e, SECOND);
        let levels: Vec<&str> = q.iter().map(|i| i.importance.as_str()).collect();
        assert_eq!(levels, ["urgent", "high"]);
    }

    #[tokio::test]
    async fn focus_moves_the_compose_target_and_the_chips_follow_the_box() {
        let e = engine();
        assert_eq!(e.compose_to_for_test(), None);
        run(&e, Cmd::ComposeTo(Some(SECOND.into()))).await;
        assert_eq!(e.compose_to_for_test().as_deref(), Some(SECOND));
        e.add_attachment("second.txt".into(), b"two".to_vec())
            .await
            .unwrap();
        run(&e, Cmd::ComposeTo(None)).await;
        assert_eq!(e.compose_to_for_test(), None);
        e.add_attachment("open.txt".into(), b"one".to_vec())
            .await
            .unwrap();
        assert_eq!(chips(&e, SECOND), ["second.txt"]);
        assert_eq!(chips(&e, OPEN), ["open.txt"]);

        // The X of a chip removes it from the box in use only.
        run(&e, Cmd::ComposeTo(Some(SECOND.into()))).await;
        run(&e, Cmd::RemoveAttachment(0)).await;
        assert!(chips(&e, SECOND).is_empty());
        assert_eq!(chips(&e, OPEN), ["open.txt"]);
    }

    #[tokio::test]
    async fn a_loop_paragraph_and_a_schedule_from_the_second_box_go_to_its_chat() {
        let e = engine();
        run(&e, Cmd::ComposeTo(Some(SECOND.into()))).await;
        run(&e, Cmd::SendLoop("<p>loop</p>".into())).await;
        assert_eq!(outbox(&e, SECOND).len(), 1);
        assert!(outbox(&e, OPEN).is_empty());

        let at = teams_proto::time::now_ms() + 3_600_000;
        let cmd = ScheduledCmd::parse("schedule", &format!("{at}\tlater")).unwrap();
        run(&e, Cmd::Scheduled(cmd)).await;
        let scheduled = e.test_scheduled();
        assert_eq!(scheduled.len(), 1);
        assert_eq!(scheduled[0].conversation_id, SECOND);
    }

    #[tokio::test]
    async fn each_box_keeps_the_draft_of_its_own_chat() {
        let e = engine();
        run(&e, Cmd::ComposeTo(Some(SECOND.into()))).await;
        e.dispatch(Cmd::DraftEdited("half a thought".into()));
        run(&e, Cmd::ComposeTo(None)).await;
        // The second box's text is written before the open chat's box takes its place.
        e.dispatch(Cmd::DraftEdited("main text".into()));
        e.flush_draft();
        assert_eq!(
            e.stored_draft(SECOND).map(|d| d.text).as_deref(),
            Some("half a thought")
        );
        assert_eq!(
            e.stored_draft(OPEN).map(|d| d.text).as_deref(),
            Some("main text")
        );

        // Sent from the second box: its draft goes, the open chat's stays.
        run(&e, second_send("", "half a thought")).await;
        assert_eq!(
            e.stored_draft(SECOND).map(|d| d.text).unwrap_or_default(),
            ""
        );
        assert_eq!(
            e.stored_draft(OPEN).map(|d| d.text).as_deref(),
            Some("main text")
        );
    }

    #[tokio::test]
    async fn closing_the_split_pane_gives_the_keys_back_to_the_open_chats_box() {
        let e = engine();
        run(&e, Cmd::Media(MediaCmd::Split(SECOND.into()))).await;
        run(&e, Cmd::ComposeTo(Some(SECOND.into()))).await;
        run(&e, Cmd::Media(MediaCmd::SplitClose)).await;
        assert_eq!(e.compose_to_for_test(), None);

        // Another chat in the pop-out while its box is in use: the box writes to the new chat.
        let third = "19:third@thread.v2";
        e.store
            .lock()
            .unwrap()
            .upsert_conversation(&conversation(third, ConvKind::Group, "Third"))
            .unwrap();
        run(&e, Cmd::Media(MediaCmd::PopOut(SECOND.into()))).await;
        run(&e, Cmd::ComposeTo(Some(SECOND.into()))).await;
        run(&e, Cmd::Media(MediaCmd::PopOut(third.into()))).await;
        assert_eq!(e.compose_to_for_test().as_deref(), Some(third));
        run(&e, Cmd::Media(MediaCmd::PopOutClose)).await;
        assert_eq!(e.compose_to_for_test(), None);
    }
}
