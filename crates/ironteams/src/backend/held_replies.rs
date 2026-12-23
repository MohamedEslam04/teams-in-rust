//! The replies the AI held back (docs/designs/mcp-auto-reply.md): in a chat at "Can read and reply
//! by itself", an answer the AI was not sure of is not sent. The MCP server leaves it as a file in
//! `<data dir>/held-replies/` (`mcp::HeldReply`), and this module looks there every ten seconds.
//!
//! The text goes into the chat's message box, answering the message it is about, only when that
//! box is free: no text on screen, no draft saved or about to be, and not the box being typed in.
//! Otherwise the user is only told that a reply waits in the AI session. Either way the file is
//! then removed; it stays for the next look only when the draft could not be saved. Nothing here
//! ever sends.
//!
//! A file of another account is that account's to take: it is left alone until it is too old. While
//! AI access is paused nothing is placed, and a file whose chat left the level, or that the user
//! answered in the meantime, is dropped without a word.

use super::banner::{self, Source};
use super::cards::cards_on;
use super::{Engine, drafts, settings};
use crate::desktop_cards::client::{self, Handler};
use crate::desktop_cards::protocol::{Action, Card, Kind};
use crate::mcp_access_data::HeldBox;
use crate::support::account_tag;
use crate::support::quiet::{self, Decision, Incoming};
use mcp::HeldReply;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use store::MessageRow;

const TICK: Duration = Duration::from_secs(10);

/// What became of a held reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Placed,
    /// The box is in use: nothing was changed.
    InUse,
    /// The chat has no box on screen and its draft could not be saved: the text is nowhere yet.
    NotSaved,
}

/// What the notice says: the title and the text.
fn notice(name: &str, placed: bool) -> (String, &'static str) {
    if placed {
        (
            format!("Check a reply to {name}"),
            "The AI was not sure and sent nothing. The reply is in your message box.",
        )
    } else {
        (
            format!("Reply waiting for {name}"),
            "The AI was not sure and sent nothing. Your message box is in use, so the reply is in your AI session.",
        )
    }
}

fn save_draft(st: &store::Store, conv: &str, text: &str, reply: Option<&str>) -> store::Result<()> {
    #[cfg(test)]
    if tests::SAVE_FAILS.get() {
        return Err(std::io::Error::other("the disk is full").into());
    }
    st.set_draft(conv, text, reply)
}

impl Engine {
    /// Starts looking for held replies (live accounts only).
    pub(super) fn start_held_replies(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut offered = HashSet::new();
            loop {
                tokio::time::sleep(TICK).await;
                let Some(e) = weak.upgrade() else { break };
                e.held_replies_tick(teams_proto::time::now_ms(), &mut offered)
                    .await;
            }
        });
    }

    /// One look. `offered` holds the files already dealt with: one that could not be removed is
    /// not offered a second time.
    async fn held_replies_tick(self: &Arc<Self>, now_ms: i64, offered: &mut HashSet<PathBuf>) {
        let Some((data_dir, scope)) = self.held_replies_place() else {
            return;
        };
        for (path, held) in mcp::list_held(&data_dir) {
            if offered.contains(&path) || now_ms - held.at_ms > mcp::HELD_MAX_AGE_MS {
                mcp::remove_held(&path);
                continue;
            }
            if held.scope != scope.key || held.user_oid != scope.user_oid {
                continue;
            }
            match self.may_reply_by_itself(&scope, &held.chat_id) {
                mcp::Decision::Allowed => {}
                mcp::Decision::Blocked => {
                    mcp::remove_held(&path);
                    continue;
                }
                // Paused, or settings that cannot be read now: it waits.
                _ => continue,
            }
            let answered = self
                .store
                .lock()
                .unwrap()
                .message(&held.answers_message_id)
                .ok()
                .flatten();
            if self.held_is_answered(&held, answered.as_ref()) {
                mcp::remove_held(&path);
                continue;
            }
            let outcome = self.place_held(&held, answered.as_ref()).await;
            // The file is the only copy: it stays, and the next look tries again.
            if outcome == Outcome::NotSaved {
                continue;
            }
            mcp::remove_held(&path);
            offered.insert(path);
            let placed = outcome == Outcome::Placed;
            tracing::info!(conv = %held.chat_id, placed, "a reply the AI held back");
            self.notify_held(&held.chat_id, answered.as_ref(), placed);
        }
    }

    /// Whether the user wrote in the chat after the message the reply answers (a message sent, or
    /// one still on its way).
    fn held_is_answered(&self, held: &HeldReply, answered: Option<&MessageRow>) -> bool {
        // A message's id is its time; the store has the exact one when it holds the message.
        let since = answered
            .map(|m| m.compose_ms)
            .or_else(|| held.answers_message_id.parse().ok())
            .unwrap_or(held.at_ms);
        let conv = held.chat_id.as_str();
        let on_its_way = self
            .view
            .lock()
            .unwrap()
            .pending
            .iter()
            .any(|(_, m)| m.conversation_id == conv && m.compose_ms > since);
        if on_its_way {
            return true;
        }
        let st = self.store.lock().unwrap();
        let sent = st
            .messages_around(conv, since, 0, usize::MAX)
            .unwrap_or_default()
            .iter()
            .any(|m| {
                m.sender_mri == self.me
                    && m.compose_ms > since
                    && !m.deleted
                    && (m.message_type.starts_with("RichText") || m.message_type == "Text")
            });
        sent || st
            .outbox_for(conv)
            .unwrap_or_default()
            .iter()
            .any(|i| i.created_ms > since)
    }

    /// Puts the reply in the chat's message box, or in its stored draft while no box shows the
    /// chat.
    async fn place_held(&self, held: &HeldReply, answered: Option<&MessageRow>) -> Outcome {
        // Text not saved yet counts as the draft it is about to be.
        self.flush_draft();
        let conv = held.chat_id.as_str();
        let gone = self.view.lock().unwrap().reply_gone;
        let first = self.held_in_boxes(held, answered).await;
        if first == HeldBox::InUse {
            return Outcome::InUse;
        }
        // The user took the reply bar away as soon as it showed: the text stays, no target.
        let cancelled = first == HeldBox::Placed && self.view.lock().unwrap().reply_gone != gone;
        let reply = (!cancelled).then_some(held.answers_message_id.as_str());
        {
            let st = self.store.lock().unwrap();
            // The box was free a moment ago: what is there now is the user's.
            if st
                .draft(conv)
                .ok()
                .flatten()
                .is_none_or(|d| d.text.is_empty())
                && let Err(err) = save_draft(&st, conv, &held.text, reply)
            {
                tracing::warn!(%err, "saving a held reply as a draft failed");
                if first == HeldBox::NotShown {
                    return Outcome::NotSaved;
                }
                // It is in the box: saved with the next flush, such as when another box is used.
                drop(st);
                let mut v = self.view.lock().unwrap();
                if !v.draft_dirty {
                    v.draft_conv = Some(conv.to_owned());
                    v.draft_text = held.text.clone();
                    v.draft_dirty = true;
                }
            }
        }
        self.mark(|d| d.chats = true);
        // The chat was opened while its draft was being written: its box may have missed it.
        if first == HeldBox::NotShown && self.shows_chat(conv) {
            self.held_in_boxes(held, answered).await;
        }
        Outcome::Placed
    }

    fn shows_chat(&self, conv: &str) -> bool {
        self.view.lock().unwrap().current.as_deref() == Some(conv)
            || self.split_conv().as_deref() == Some(conv)
            || self.popout_conv().as_deref() == Some(conv)
            || self.call_chat_conv().as_deref() == Some(conv)
    }

    /// Puts the reply in the boxes that show the chat, when they and the stored draft are empty.
    async fn held_in_boxes(&self, held: &HeldReply, answered: Option<&MessageRow>) -> HeldBox {
        let conv = held.chat_id.as_str();
        let saved = self.store.lock().unwrap().draft(conv).ok().flatten();
        // On the second look the saved draft is this very reply.
        if saved.is_some_and(|d| !d.text.is_empty() && d.text != held.text) {
            return HeldBox::InUse;
        }
        let bar = answered.map(|m| (self.sender_display_name(m), drafts::reply_preview(m)));
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (main, gone) = {
            let v = self.view.lock().unwrap();
            let main = v.current.as_deref() == Some(conv) && v.thread_root.is_none();
            // A message being edited or answered: the box is taken, even while it is empty.
            if main && (v.editing.is_some() || v.reply_to.is_some()) {
                return HeldBox::InUse;
            }
            // Queued under the lock: a chat opened next puts its own draft in the box after it.
            self.ui
                .held_reply(conv.to_owned(), main, held.text.clone(), bar, tx);
            (main, v.reply_gone)
        };
        let done = rx.await.unwrap_or(HeldBox::InUse);
        if done == HeldBox::Placed {
            self.held_shown(held, answered, main, gone);
        }
        done
    }

    /// The boxes hold the reply now: the engine's own record of the open box follows. `gone` is
    /// `View::reply_gone` from before: the user may have cancelled the reply bar since.
    fn held_shown(&self, held: &HeldReply, answered: Option<&MessageRow>, main: bool, gone: u64) {
        let conv = held.chat_id.as_str();
        let mut v = self.view.lock().unwrap();
        let cancelled = v.reply_gone != gone;
        // Unless the user typed on or emptied the box since: that is the newer text. Cancelling
        // the reply bar marks the draft as changed too, with the text from before.
        if v.draft_conv.as_deref() == Some(conv)
            && (!v.draft_dirty || (cancelled && v.draft_text.is_empty()))
        {
            v.draft_text = held.text.clone();
        }
        if main && v.current.as_deref() == Some(conv) && v.reply_to.is_none() && !cancelled {
            v.reply_to = answered.cloned();
        }
    }

    /// Tells the user, by the rules of any message of that chat: pause, quiet hours, Focus mode
    /// and the chat's own mute. A click opens the chat.
    fn notify_held(self: &Arc<Self>, conv: &str, answered: Option<&MessageRow>, placed: bool) {
        let prefs = quiet::load_prefs();
        let now = chrono::Utc::now();
        let inc = Incoming {
            paused: settings::notifications_paused(now),
            routed: !self.lists_silenced(conv),
            ..Incoming::default()
        };
        let focus = quiet::focus_active(quiet::focus_until(&prefs), now.timestamp_millis());
        let decision =
            quiet::should_banner(&inc, chrono::Local::now().naive_local(), &prefs, focus);
        self.play_available_sound(&inc, &decision);
        if let Decision::Hidden(why) = decision {
            tracing::debug!(?why, %conv, "held reply notice held back");
            return;
        }
        let name = self.held_name(conv, answered);
        let (title, text) = notice(&name, placed);
        let title = account_tag::tagged(&title, account_tag::get());
        if crate::external::suppressed() {
            return;
        }
        let (e, to, summary) = (self.clone(), conv.to_owned(), title.clone());
        let system = move || e.held_banner(to, summary, text);
        // `Presence`: like that notice it has no card inside the window.
        if !cards_on() {
            system();
            return;
        }
        let card = Card {
            id: client::next_id(),
            kind: Kind::Message,
            title,
            text: text.to_owned(),
            initials: crate::data::initials(&name),
            color: crate::data::color_for(conv),
            ..Card::default()
        };
        let rt = tokio::runtime::Handle::current();
        let (e, conv) = (self.clone(), conv.to_owned());
        let on_action: Handler = Box::new(move |a| match a {
            Action::Open => {
                let (e, conv) = (e.clone(), conv.clone());
                rt.spawn(async move { e.open_from_notification(conv).await });
            }
            Action::Settings => e.ui.show_settings("notifications"),
            _ => {}
        });
        self.card_or_system(Source::Presence, card, on_action, system);
    }

    /// Who the reply is for: the sender of the message it answers, or the chat's title. It comes
    /// from other people: no bidi control may turn the notice around.
    fn held_name(&self, conv: &str, answered: Option<&MessageRow>) -> String {
        let name = match answered {
            Some(m) => self.sender_display_name(m),
            None => {
                let row = self.store.lock().unwrap().conversation(conv);
                row.ok().flatten().map(|c| c.title).unwrap_or_default()
            }
        };
        let name = render::strip_bidi_controls(&name);
        if name.is_empty() {
            "a chat".into()
        } else {
            name
        }
    }

    /// The notice as a system notification; a click on it opens the chat.
    fn held_banner(self: &Arc<Self>, conv: String, title: String, text: &'static str) {
        let e = self.clone();
        let rt = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || {
            let mut n = notify_rust::Notification::new();
            n.appname("IronTeams")
                .summary(&title)
                .body(text)
                .icon(tray::APP_ID);
            #[cfg(target_os = "linux")]
            n.hint(notify_rust::Hint::DesktopEntry(tray::APP_ID.into()))
                .hint(notify_rust::Hint::Category("im".into()))
                // The sound is IronTeams's own (`sounds`), so the server stays silent.
                .hint(notify_rust::Hint::SuppressSound(true));
            n.action("default", "Open");
            let handle = match n.show() {
                Ok(h) => h,
                Err(err) => return banner::show_failed("held reply", &err),
            };
            handle.wait_for_action(|action| {
                if action == "default" {
                    let (e, conv) = (e.clone(), conv.clone());
                    rt.spawn(async move { e.open_from_notification(conv).await });
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::mcp_access::McpAccessCmd;
    use super::*;
    use mcp::{HELD_MAX_AGE_MS, HELD_VERSION, Level};
    use std::path::Path;

    const OID: &str = "00000000-0000-0000-0000-000000000001";
    const CHAT: &str = "19:karim_me@unq.gbl.spaces";
    const OTHER: &str = "19:other@thread.v2";
    /// The message of Karim's the reply answers: its id is its time.
    const ASKED: i64 = 1_700_000_000_000;
    const NOW: i64 = ASKED + 60_000;
    const TEXT: &str = "I will check and tell you.";

    thread_local! {
        /// Saving a held reply as a draft fails.
        pub(super) static SAVE_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    struct T {
        e: Arc<Engine>,
        w: crate::AppWindow,
        dir: tempfile::TempDir,
    }

    impl T {
        /// A work account whose chat with Karim is at "Can read and reply by itself".
        fn new() -> T {
            // The testing platform is set once per thread.
            thread_local! { static INIT: std::sync::Once = const { std::sync::Once::new() }; }
            INIT.with(|once| once.call_once(i_slint_backend_testing::init_no_event_loop));
            let w = crate::AppWindow::new().unwrap();
            let e = Engine::new(
                teams_proto::Client::offline("test").unwrap(),
                store::Store::open_in_memory().unwrap(),
                session::Config::default(),
                crate::ui_api::UiHandle::new(slint::ComponentHandle::as_weak(&w)),
                format!("8:orgid:{OID}"),
                "Me".into(),
            );
            let dir = tempfile::tempdir().unwrap();
            e.test_set_mcp_paths(session::Paths {
                config_dir: dir.path().join("config"),
                data_dir: dir.path().join("data"),
                cache_dir: dir.path().join("cache"),
            });
            let t = T { e, w, dir };
            {
                let st = t.e.store.lock().unwrap();
                st.set_kv("mcp_ai_explainer_seen", "1").unwrap();
                st.set_kv("mcp_ai_auto_reply_explainer_seen", "1").unwrap();
            }
            t.message("8:orgid:karim", "Karim Nabil", ASKED);
            t.level(Some(Level::ReadReply));
            t
        }

        fn level(&self, level: Option<Level>) {
            self.e
                .mcp_access_cmd(McpAccessCmd::SetLevel(CHAT.into(), level));
        }

        fn message(&self, mri: &str, name: &str, at: i64) {
            let row = MessageRow {
                id: at.to_string(),
                conversation_id: CHAT.into(),
                parent_id: None,
                sender_mri: mri.into(),
                sender_name: name.into(),
                compose_ms: at,
                edited_ms: None,
                deleted: false,
                message_type: "RichText/Html".into(),
                content_html: "<p>Is it ready?</p>".into(),
                client_message_id: None,
                reactions_json: String::new(),
            };
            self.e.store.lock().unwrap().upsert_message(&row).unwrap();
        }

        fn data(&self) -> std::path::PathBuf {
            self.dir.path().join("data")
        }

        /// A file this account's MCP server left, changed by `f`.
        fn held(&self, f: impl FnOnce(&mut HeldReply)) {
            let (_, scope) = self.e.held_replies_place().unwrap();
            let mut r = HeldReply {
                version: HELD_VERSION,
                scope: scope.key,
                user_oid: scope.user_oid,
                chat_id: CHAT.into(),
                answers_message_id: ASKED.to_string(),
                text: TEXT.into(),
                reason: "no source".into(),
                at_ms: NOW - 1_000,
            };
            f(&mut r);
            mcp::write_held(&self.data(), &r).unwrap();
        }

        fn files(&self) -> usize {
            mcp::list_held(Path::new(&self.data())).len()
        }

        fn show(&self, conv: &str) {
            let mut v = self.e.view.lock().unwrap();
            v.current = Some(conv.into());
            v.draft_conv = Some(conv.into());
        }

        fn draft(&self) -> Option<(String, Option<String>)> {
            self.e.stored_draft(CHAT).map(|d| (d.text, d.reply_to))
        }

        async fn tick(&self) {
            self.e.held_replies_tick(NOW, &mut HashSet::new()).await;
        }
    }

    #[tokio::test]
    async fn a_reply_whose_draft_could_not_be_saved_waits_for_the_next_look() {
        let t = T::new();
        t.show(OTHER);
        t.held(|_| {});
        SAVE_FAILS.set(true);
        t.tick().await;
        assert_eq!((t.files(), t.draft()), (1, None), "kept, not lost");
        SAVE_FAILS.set(false);
        t.tick().await;
        assert_eq!(t.draft().unwrap().0, TEXT);
        assert_eq!(t.files(), 0);
    }

    #[tokio::test]
    async fn a_reply_in_the_box_whose_draft_could_not_be_saved_is_saved_later() {
        let t = T::new();
        t.show(CHAT);
        t.held(|_| {});
        SAVE_FAILS.set(true);
        t.tick().await;
        SAVE_FAILS.set(false);
        assert_eq!(t.w.get_draft(), TEXT);
        assert_eq!((t.files(), t.draft()), (0, None));
        t.e.flush_draft();
        assert_eq!(t.draft(), Some((TEXT.into(), Some(ASKED.to_string()))));
    }

    #[tokio::test]
    async fn a_reply_in_the_split_pane_whose_draft_could_not_be_saved_is_saved_later() {
        let t = T::new();
        t.show(OTHER);
        let split = slint::ComponentHandle::global::<crate::SplitStore>(&t.w);
        split.set_conv_id(CHAT.into());
        split.set_open(true);
        t.held(|_| {});
        SAVE_FAILS.set(true);
        t.tick().await;
        SAVE_FAILS.set(false);
        assert_eq!(split.get_draft(), TEXT);
        t.e.flush_draft();
        assert_eq!(t.draft().unwrap().0, TEXT);
    }

    #[tokio::test]
    async fn a_box_the_user_emptied_while_it_was_placed_stays_empty() {
        let t = T::new();
        t.show(CHAT);
        t.held(|_| {});
        let held = mcp::list_held(&t.data()).remove(0).1;
        let gone = t.e.view.lock().unwrap().reply_gone;
        t.e.draft_edited(String::new());
        t.e.held_shown(&held, None, true, gone);
        t.e.flush_draft();
        assert_eq!(t.draft(), None);
    }

    #[tokio::test]
    async fn a_file_that_could_not_be_removed_is_not_offered_again() {
        let t = T::new();
        t.show(CHAT);
        let mut offered = HashSet::new();
        t.held(|_| {});
        t.e.held_replies_tick(NOW, &mut offered).await;
        assert_eq!(t.w.get_draft(), TEXT);
        // The user empties the box; the same file is still there.
        t.w.set_draft("".into());
        t.e.clone().handle(super::super::Cmd::CancelReply).await;
        t.e.clear_draft(CHAT);
        t.held(|_| {});
        t.e.held_replies_tick(NOW, &mut offered).await;
        assert_eq!((t.w.get_draft().as_str(), t.draft()), ("", None));
    }

    #[tokio::test]
    async fn a_reply_target_cancelled_while_it_was_placed_does_not_come_back() {
        let t = T::new();
        t.show(CHAT);
        t.held(|_| {});
        let held = mcp::list_held(&t.data()).remove(0).1;
        let asked = t.e.store.lock().unwrap().message(&ASKED.to_string());
        let asked = asked.unwrap().unwrap();
        let gone = t.e.view.lock().unwrap().reply_gone;
        // The bar shows and the user takes it away before the engine goes on.
        t.e.clone().handle(super::super::Cmd::CancelReply).await;
        t.e.held_shown(&held, Some(&asked), true, gone);
        assert_eq!(t.e.reply_target_id(), None);
        t.e.flush_draft();
        assert_eq!(t.draft(), Some((TEXT.into(), None)), "the text stays");
    }

    #[tokio::test]
    async fn a_held_reply_fills_the_empty_box_and_answers_the_message() {
        let t = T::new();
        t.show(CHAT);
        t.held(|_| {});
        t.tick().await;
        assert_eq!(t.w.get_draft(), TEXT);
        assert_eq!(t.w.get_reply_author(), "Karim Nabil");
        assert_eq!(t.e.reply_target_id(), Some(ASKED.to_string()));
        assert_eq!(t.draft(), Some((TEXT.into(), Some(ASKED.to_string()))));
        assert_eq!(t.files(), 0, "taken once");
    }

    #[tokio::test]
    async fn a_chat_that_is_not_open_gets_the_reply_as_its_draft() {
        let t = T::new();
        t.show(OTHER);
        t.held(|_| {});
        t.tick().await;
        assert_eq!(t.w.get_draft(), "", "the open chat's box is another's");
        assert_eq!(t.e.reply_target_id(), None);
        assert_eq!(t.draft(), Some((TEXT.into(), Some(ASKED.to_string()))));
        assert_eq!(t.files(), 0);
    }

    #[tokio::test]
    async fn a_held_reply_never_overwrites_what_the_user_wrote() {
        // On screen, not reported to the engine yet.
        let t = T::new();
        t.show(CHAT);
        t.w.set_draft("my own words".into());
        t.held(|_| {});
        t.tick().await;
        assert_eq!(t.w.get_draft(), "my own words");
        assert_eq!(t.draft(), None);
        assert_eq!(t.files(), 0, "only the notice came");

        // Typed, not written to the store yet.
        let t = T::new();
        t.show(CHAT);
        {
            let mut v = t.e.view.lock().unwrap();
            v.draft_text = "not saved yet".into();
            v.draft_dirty = true;
        }
        t.held(|_| {});
        t.tick().await;
        assert_eq!(t.w.get_draft(), "");
        assert_eq!(t.draft().unwrap().0, "not saved yet");

        // The saved draft of a chat that is not open.
        let t = T::new();
        t.show(OTHER);
        t.e.store
            .lock()
            .unwrap()
            .set_draft(CHAT, "for later", None)
            .unwrap();
        t.held(|_| {});
        t.tick().await;
        assert_eq!(t.draft(), Some(("for later".into(), None)));
        assert_eq!(t.files(), 0);
    }

    #[tokio::test]
    async fn a_box_with_the_keyboard_or_a_message_being_edited_is_left_alone() {
        let t = T::new();
        t.show(CHAT);
        t.w.set_composer_focused(true);
        t.held(|_| {});
        t.tick().await;
        assert_eq!((t.w.get_draft().as_str(), t.draft()), ("", None));
        assert_eq!(t.files(), 0);

        t.w.set_composer_focused(false);
        t.e.view.lock().unwrap().editing = Some("1".into());
        t.held(|_| {});
        t.tick().await;
        assert_eq!((t.w.get_draft().as_str(), t.draft()), ("", None));
    }

    #[tokio::test]
    async fn an_old_reply_is_dropped_whoever_it_is_for() {
        let t = T::new();
        t.show(CHAT);
        let old = NOW - HELD_MAX_AGE_MS - 1;
        t.held(|r| r.at_ms = old);
        t.held(|r| {
            r.at_ms = old;
            r.scope = "another@tenant".into();
        });
        assert_eq!(t.files(), 2);
        t.tick().await;
        assert_eq!(t.files(), 0);
        assert_eq!((t.w.get_draft().as_str(), t.draft()), ("", None));
    }

    #[tokio::test]
    async fn a_reply_of_another_account_is_left_for_it() {
        let t = T::new();
        t.show(CHAT);
        t.held(|r| r.scope = "another@tenant".into());
        t.tick().await;
        assert_eq!(t.files(), 1);
        let t = T::new();
        t.held(|r| r.user_oid = "00000000-0000-0000-0000-000000000002".into());
        t.tick().await;
        assert_eq!((t.files(), t.draft()), (1, None));
    }

    #[tokio::test]
    async fn nothing_is_placed_while_paused_and_it_comes_after() {
        let t = T::new();
        t.show(CHAT);
        t.held(|_| {});
        for pause in [
            McpAccessCmd::Master as fn(bool) -> _,
            McpAccessCmd::AccountPause,
        ] {
            t.e.mcp_access_cmd(pause(true));
            t.tick().await;
            assert_eq!((t.files(), t.draft()), (1, None));
            t.e.mcp_access_cmd(pause(false));
        }
        t.tick().await;
        assert_eq!(t.w.get_draft(), TEXT);
        assert_eq!(t.files(), 0);
    }

    #[tokio::test]
    async fn a_chat_no_longer_at_the_level_drops_it() {
        for level in [None, Some(Level::ReadDraft)] {
            let t = T::new();
            t.show(CHAT);
            t.level(level);
            t.held(|_| {});
            t.tick().await;
            assert_eq!((t.files(), t.draft()), (0, None), "{level:?}");
        }
    }

    #[tokio::test]
    async fn a_message_the_user_answered_since_drops_it() {
        let t = T::new();
        t.show(CHAT);
        // Written before the question: no answer to it.
        t.message(&t.e.me.clone(), "Me", ASKED - 1);
        t.message(&t.e.me.clone(), "Me", ASKED + 1);
        t.held(|_| {});
        t.tick().await;
        assert_eq!((t.w.get_draft().as_str(), t.draft()), ("", None));
        assert_eq!(t.files(), 0);
    }

    #[tokio::test]
    async fn an_answer_older_than_many_newer_messages_still_drops_it() {
        let t = T::new();
        t.show(CHAT);
        t.message(&t.e.me.clone(), "Me", ASKED + 1);
        for i in 0..60 {
            t.message("8:orgid:karim", "Karim Nabil", ASKED + 2 + i);
        }
        t.held(|_| {});
        t.tick().await;
        assert_eq!((t.files(), t.draft()), (0, None));
    }

    #[test]
    fn the_notice_names_the_person_and_says_where_the_reply_is() {
        let (title, text) = notice("Karim Nabil", true);
        assert_eq!(title, "Check a reply to Karim Nabil");
        assert!(text.ends_with("The reply is in your message box."));
        let (title, text) = notice("Karim Nabil", false);
        assert_eq!(title, "Reply waiting for Karim Nabil");
        assert!(text.ends_with("the reply is in your AI session."));
    }
}
