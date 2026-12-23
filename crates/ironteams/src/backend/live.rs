//! Live (Trouter) events: incoming messages, typing, desktop notifications.

use super::Engine;
use super::unread::follow_new_message;
use super::util::*;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;
use teams_proto::model::{Event, Message};
use teams_proto::trouter::TrouterEvent;

/// Whether an incoming message pops a desktop notification: new chat content from someone else
/// that the user is not already looking at.
fn should_notify(
    existed: bool,
    mine: bool,
    chat_content: bool,
    is_current: bool,
    focused: bool,
) -> bool {
    !existed && !mine && chat_content && !(is_current && focused)
}

/// How long a live connection task that panicked waits before it starts again (a push that
/// panics is redelivered after the reconnect: no tight loop).
const RESTART_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

/// Runs the task `start` makes and starts it again, after `restart_after`, when it ends by a
/// panic (logged, then `on_panic`); a task that returns ends this too. Without it a panic in the
/// trouter task left the app without live updates until a restart.
async fn supervise<F, Fut>(
    name: &'static str,
    restart_after: std::time::Duration,
    mut start: F,
    mut on_panic: impl FnMut(),
) where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    loop {
        match tokio::spawn(start()).await {
            Err(e) if e.is_panic() => {
                tracing::error!(task = name, "live task panicked; starting it again");
                on_panic();
                tokio::time::sleep(restart_after).await;
            }
            _ => return,
        }
    }
}

impl Engine {
    pub(super) async fn live_loop(self: Arc<Self>) {
        self.sync_periodically();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let client = self.client.clone();
        let down = tx.clone();
        tokio::spawn(supervise(
            "trouter",
            RESTART_AFTER,
            move || teams_proto::trouter::run(client.clone(), tx.clone()),
            // The dead task said nothing: show the app offline, so the restarted connection
            // catches up on what it missed.
            move || {
                let _ = down.send(TrouterEvent::Disconnected("live task panicked".into()));
            },
        ));
        let mut was_disconnected = false;
        while let Some(ev) = rx.recv().await {
            match ev {
                TrouterEvent::Connected => {
                    self.connected.store(true, Ordering::Relaxed);
                    super::people_presence::trouter_up();
                    self.ui.connected(true);
                    // Anything sent while offline goes out now, in order.
                    let e = self.clone();
                    tokio::spawn(async move { e.flush_outbox(true).await });
                    if was_disconnected {
                        // A chat opened while offline reads what it waited for.
                        self.chat_online_reads();
                        // Catch up on anything missed while offline.
                        self.on_activity_event();
                        let e = self.clone();
                        tokio::spawn(async move { e.sync_pushed(None).await });
                    }
                    was_disconnected = false;
                }
                TrouterEvent::Resync => {
                    // A personal account resyncs every poll: one sync at a time (pushes and
                    // resyncs meanwhile share one more run), its failure logged.
                    let e = self.clone();
                    tokio::spawn(async move {
                        e.flush_outbox(true).await;
                        e.sync_pushed(None).await;
                    });
                }
                TrouterEvent::Disconnected(_) => {
                    super::people_presence::trouter_down();
                    was_disconnected = true;
                    self.connected.store(false, Ordering::Relaxed);
                    self.ui.connected(false);
                }
                TrouterEvent::Event(ev) => self.on_event(*ev),
            }
        }
    }

    /// Tests: the chat-list preview the store holds for `conv`.
    #[cfg(test)]
    pub(crate) fn test_preview(&self, conv: &str) -> Option<String> {
        let st = self.store.lock().unwrap();
        st.conversation(conv).ok().flatten().map(|c| c.last_preview)
    }

    /// Tests: a message pushed live, as the live connection delivers it.
    #[cfg(test)]
    pub(crate) fn test_live_message(self: &Arc<Self>, m: Message) {
        self.on_message(m);
    }

    fn on_event(self: &Arc<Self>, ev: Event) {
        match ev {
            Event::NewMessage(m) | Event::MessageUpdate(m) => self.on_message(m),
            Event::Typing {
                conversation_id,
                from,
            } => {
                if from != self.me {
                    let name = self
                        .store
                        .lock()
                        .unwrap()
                        .user(&from)
                        .ok()
                        .flatten()
                        .map(|u| u.display_name)
                        .unwrap_or_else(|| "Someone".into());
                    self.view.lock().unwrap().typing.note(
                        &conversation_id,
                        &from,
                        &name,
                        Instant::now(),
                    );
                    // The render loop shows the indicator; it sleeps until woken.
                    self.wake_render();
                }
            }
            Event::ConversationUpdate { conversation_id }
            | Event::ThreadUpdate { conversation_id } => {
                if conversation_id == "48:notifications" {
                    // Another client moved the Activity feed's read position.
                    self.on_activity_event();
                    return;
                }
                let known = self
                    .store
                    .lock()
                    .unwrap()
                    .conversation(&conversation_id)
                    .ok()
                    .flatten()
                    .is_some();
                if !known {
                    let e = self.clone();
                    tokio::spawn(async move { e.sync_pushed(Some(&conversation_id)).await });
                } else {
                    // The open chat's read marks move when the other person reads (the push
                    // names no horizon, so ask for them).
                    self.refresh_open_horizons(&conversation_id);
                }
            }
            Event::Presence {
                mri,
                availability,
                activity,
            } => self.on_presence(&mri, &availability, &activity),
        }
    }

    fn on_message(self: &Arc<Self>, m: Message) {
        if m.conversation_id == "48:notifications" {
            // The Activity feed: reload it instead of storing the notification as a chat message.
            self.on_activity_event();
            return;
        }
        if m.message_type.starts_with("Control/") {
            return;
        }
        let mine = m.sender_mri == self.me;
        let mut outbox_echo = None;
        let (is_current, focused, follow) = {
            let mut v = self.view.lock().unwrap();
            // Our own echo replaces the optimistic copy.
            if let Some(cmid) = &m.client_message_id {
                v.pending.retain(|(c, _)| c != cmid);
                if mine {
                    outbox_echo = Some(cmid.clone());
                }
            }
            v.typing.stop(&m.conversation_id, &m.sender_mri);
            let follow = follow_new_message(v.at_bottom, mine);
            if !v.window.is_anchored() {
                if follow {
                    v.at_bottom = true;
                }
            } else if follow && v.current.as_deref() == Some(m.conversation_id.as_str()) {
                // My own message, in a chat whose window is anchored on an older one: back to the
                // newest rows (others' messages are counted on the jump button instead).
                v.back_to_newest();
            }
            (
                v.current.as_deref() == Some(m.conversation_id.as_str()),
                self.focused.load(Ordering::Relaxed),
                follow,
            )
        };
        if let Some(cmid) = outbox_echo {
            let _ = self.store.lock().unwrap().remove(&cmid);
        }
        let (known, existed, counted, arrived, notify) = {
            let st = self.store.lock().unwrap();
            let existed = st.message(&m.id).ok().flatten().is_some();
            let _ = st.upsert_message(&row_from_message(&m, None));
            let is_new_top = !existed && m.parent_id.is_none() && m.is_chat_content();
            if is_new_top || (!existed && m.parent_id.is_some()) {
                let unread = !mine && !(is_current && focused);
                let _ = st.touch_conversation(
                    &m.conversation_id,
                    m.compose_ms,
                    &preview_of(&m, &self.me),
                    unread,
                );
            } else if existed && m.is_chat_content() {
                // A delete, an edit or an undelete arrives as an update of a message we already
                // have. When it was the newest one the chat list must read it too (older ones
                // change nothing: the store only rewrites the row stamped with this time).
                let _ =
                    st.refresh_preview(&m.conversation_id, m.compose_ms, &preview_of(&m, &self.me));
            }
            let counted =
                is_current && !follow && !existed && m.parent_id.is_none() && m.is_chat_content();
            (
                st.conversation(&m.conversation_id).ok().flatten().is_some(),
                existed,
                counted,
                is_current && !mine && !existed && m.parent_id.is_none() && m.is_chat_content(),
                should_notify(existed, mine, m.is_chat_content(), is_current, focused),
            )
        };
        // Someone renamed the chat, the channel or the team.
        self.apply_rename(&m, existed);
        // A Linear link in it tells which workspace its ticket prefix belongs to (`tickets`).
        if !m.deleted {
            self.tickets_observe(&m.sender_mri, &m.content);
        }
        // Only once the store's lock is released: the notification takes it again (the chat, the
        // sender's photo), and a std mutex locked twice on one thread deadlocks it, then every
        // task and the window waiting on the store.
        if notify {
            self.notify(&m);
        }
        if arrived {
            self.view
                .lock()
                .unwrap()
                .fresh
                .insert(m.id.clone(), Instant::now());
        }
        if is_current && focused && !mine {
            let e = self.clone();
            let msg = m.clone();
            tokio::spawn(async move {
                let _ = e.send_read(&msg.conversation_id, &msg).await;
            });
        }
        if !known {
            let e = self.clone();
            let conv = m.conversation_id.clone();
            tokio::spawn(async move { e.sync_pushed(Some(&conv)).await });
        } else if roster_changed(&m.message_type) {
            // Someone joined or left: the members the app keeps for the chat (its header's count,
            // the participants list, the names on read receipts) are read again.
            let e = self.clone();
            let conv = m.conversation_id.clone();
            tokio::spawn(async move { e.read_back_roster(&conv, None, None).await });
        }
        if !mine {
            // Someone who answers has read what came before: their read marks moved.
            self.refresh_open_horizons(&m.conversation_id);
        }
        if counted {
            // Scrolled up: leave the list alone and count the message on the jump button.
            let n = {
                let mut v = self.view.lock().unwrap();
                v.new_count += 1;
                v.new_count
            };
            self.ui.new_count(n);
        }
        // A chat shown beside the open one (pop-out, split pane, the call's panel) or the call's
        // own chat (the Chat button's badge) is drawn from the same mark.
        let second = !is_current && self.second_shows(&m.conversation_id);
        self.mark(|d| {
            d.chats = true;
            d.messages |= second;
            if is_current {
                d.messages = true;
                d.scroll |= follow;
            }
        });
    }

    /// Reads the read horizons of `conv` again when it is the open chat (the poll in
    /// `start_people` does the same every 20 s).
    fn refresh_open_horizons(self: &Arc<Self>, conv: &str) {
        if self.view.lock().unwrap().current.as_deref() != Some(conv) {
            return;
        }
        let e = self.clone();
        let conv = conv.to_string();
        tokio::spawn(async move { e.refresh_horizons(&conv).await });
    }

    /// Called without the store's lock held: it takes the lock itself, and what it calls (the
    /// card's photo lookup) may take it too.
    fn notify(self: &Arc<Self>, m: &Message) {
        use crate::support::quiet::{self, Decision, Incoming};
        use teams_proto::user_settings::Kind;
        // Muted chats and channels set to "Off" are not routed to a banner, like in Teams; the
        // notification settings from Teams (type switches, previews) route the rest.
        let routed = if self.lists_silenced(&m.conversation_id) {
            None
        } else {
            super::settings::banner_for(m, &self.me)
        };
        let full = render::plain_text(&render::parse_teams_html(&m.content));
        let prefs = quiet::load_prefs();
        let keyword_text = format!("{} {full}", m.subject.as_deref().unwrap_or_default());
        let kind = super::settings::incoming_kind(
            &m.conversation_id,
            m.parent_id.is_some(),
            &m.mentions,
            &self.me,
        );
        let now = chrono::Utc::now();
        let inc = Incoming {
            paused: super::settings::notifications_paused(now),
            routed: routed.is_some(),
            mentions_me: matches!(kind, Kind::ChatMention | Kind::PersonMention),
            urgent: m.importance != teams_proto::delivery::Importance::Standard,
            priority_sender: super::settings::is_priority_person(&m.sender_mri),
            call: false,
            keyword: quiet::keyword_hit(&keyword_text, &prefs.keyword_alerts),
        };
        let focus = quiet::focus_active(quiet::focus_until(&prefs), now.timestamp_millis());
        let decision =
            quiet::should_banner(&inc, chrono::Local::now().naive_local(), &prefs, focus);
        self.play_message_sound(m, &inc, &decision);
        // The one decision is made; where it shows depends on the window being the active one
        // and on the notification style.
        let route = super::banner::route(
            &decision,
            super::banner::Source::Message,
            &super::cards::here(self.focused.load(Ordering::Relaxed)),
        );
        let keyword = match decision {
            Decision::Show { keyword } => keyword,
            Decision::Hidden(why) => {
                tracing::debug!(?why, conversation = %m.conversation_id, "banner held back");
                return;
            }
        };
        let preview = routed.unwrap_or_else(super::settings::previews_enabled);
        let (conv, photo) = {
            let st = self.store.lock().unwrap();
            (
                st.conversation(&m.conversation_id).ok().flatten(),
                st.user(&m.sender_mri).ok().flatten().and_then(|u| u.avatar),
            )
        };
        let kind = conv.as_ref().map(|c| c.kind);
        let channel = kind == Some(store::ConvKind::Channel);
        let chat = conv.map(|c| c.title).unwrap_or_default();
        // A keyword alert is titled by the word and the chat; the sender and text follow.
        let title = match keyword {
            Some(k) => format!(
                "\u{201c}{k}\u{201d} in {}",
                if chat.is_empty() {
                    &m.sender_name
                } else {
                    &chat
                }
            ),
            None => chat,
        };
        let line = super::banner::message_line(&full, preview);
        tracing::info!(conversation = %m.conversation_id, ?route, "message notification");
        let thread_root = m.parent_id.as_deref().unwrap_or(&m.id);
        let pending = super::banner::Pending {
            conversation: m.conversation_id.clone(),
            target: super::banner::reply_target(&m.conversation_id, channel, thread_root),
            message: m.id.clone(),
            meeting: super::banner::is_meeting(
                &m.conversation_id,
                kind == Some(store::ConvKind::Meeting),
            ),
            can_mute: matches!(
                kind,
                Some(store::ConvKind::OneOnOne | store::ConvKind::Group | store::ConvKind::Meeting)
            ),
            sender: m.sender_name.clone(),
            sender_mri: m.sender_mri.clone(),
            title,
            line,
            photo,
        };
        match route {
            super::banner::Route::InApp => self.show_toast(pending),
            super::banner::Route::Card => self.message_card(pending),
            _ => self.show_banner(pending),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{should_notify, supervise};
    use crate::backend::Engine;
    use slint::Model;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::time::Duration;
    use store::{ConvKind, ConversationRow};
    use teams_proto::model::Message;

    const GROUP: &str = "19:group@thread.v2";

    // A panic in the trouter task ended live updates until the app was restarted.
    #[tokio::test]
    async fn a_live_task_that_panics_is_started_again_and_one_that_returns_is_not() {
        let starts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = starts.clone();
        let mut panics = 0;
        supervise(
            "test",
            Duration::ZERO,
            move || {
                let n = counted.fetch_add(1, Ordering::SeqCst);
                async move {
                    if n == 0 {
                        panic!("first run panics");
                    }
                }
            },
            || panics += 1,
        )
        .await;
        assert_eq!(starts.load(Ordering::SeqCst), 2);
        assert_eq!(panics, 1);
    }

    fn group_message(text: &str) -> Message {
        Message {
            id: "1764000000000".into(),
            conversation_id: GROUP.into(),
            parent_id: None,
            sender_mri: "8:orgid:sara".into(),
            sender_name: "Sara Example".into(),
            compose_ms: 1_764_000_000_000,
            edited_ms: None,
            deleted: false,
            message_type: "RichText/Html".into(),
            content: format!("<p>{text}</p>"),
            client_message_id: None,
            reactions: Vec::new(),
            files: Vec::new(),
            subject: None,
            mentions: Vec::new(),
            card: None,
            importance: Default::default(),
            announcement: None,
            language_stamp: None,
            acknowledged_by: Vec::new(),
            links: Vec::new(),
        }
    }

    /// A message in another chat while the window has the focus becomes a card in the window
    /// (route InApp). The card looks the sender's photo up, and on a cache miss that lookup locks
    /// the store. `on_message` used to call the notification while it still held the store's
    /// lock: the std mutex deadlocked the live loop's worker on itself, and with it every task
    /// and the window waiting on the store (the freeze of 2026-11-25, in a call, at a group
    /// chat's message). Runs on a thread of its own so a deadlock fails the test instead of
    /// hanging it.
    #[test]
    fn an_in_window_card_for_a_new_message_does_not_deadlock_on_the_store() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // The window as `main` builds it, the message cards' stack included.
            let window = crate::ui_tests::new_window();
            let ui = crate::ui_api::UiHandle::new(slint::ComponentHandle::as_weak(&window));
            let store = store::Store::open_in_memory().unwrap();
            store
                .upsert_conversation(&ConversationRow {
                    id: GROUP.into(),
                    kind: ConvKind::Group,
                    title: "Tech Team".into(),
                    team_id: None,
                    team_name: None,
                    last_activity_ms: 1,
                    last_preview: String::new(),
                    unread: false,
                    favorite: false,
                    read_horizon_ms: 0,
                })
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
            // The window is the active one and shows no chat: the message is a card in it.
            e.focused.store(true, Ordering::Relaxed);
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let m = group_message(&"a long message in the group chat ".repeat(9));
            rt.block_on(async { e.on_message(m) });
            let cards = slint::ComponentHandle::global::<crate::MessageToastStore>(&window)
                .get_toasts()
                .row_count();
            let _ = tx.send(cards);
        });
        let cards = rx
            .recv_timeout(Duration::from_secs(20))
            .expect("on_message never returned: deadlocked on the store's lock");
        assert_eq!(cards, 1, "the message is a card in the window");
    }

    /// An engine on an in-memory store holding the group chat, with no chat open.
    fn engine_with_group() -> (Arc<Engine>, crate::AppWindow) {
        let window = crate::ui_tests::new_window();
        let ui = crate::ui_api::UiHandle::new(slint::ComponentHandle::as_weak(&window));
        let store = store::Store::open_in_memory().unwrap();
        store
            .upsert_conversation(&ConversationRow {
                id: GROUP.into(),
                kind: ConvKind::Group,
                title: "Tech Team".into(),
                team_id: None,
                team_name: None,
                last_activity_ms: 1,
                last_preview: String::new(),
                unread: false,
                favorite: false,
                read_horizon_ms: 0,
            })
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
        e.focused.store(true, Ordering::Relaxed);
        (e, window)
    }

    fn arrive(e: &Arc<Engine>, m: Message) -> bool {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        e.dirty.lock().unwrap().messages = false;
        rt.block_on(async { e.on_message(m) });
        e.dirty.lock().unwrap().messages
    }

    /// A second chat (the call's panel, the split pane) shows a chat that is not the open one: a message from someone else
    /// and our own echo must redraw it (they used to mark only the open chat's messages, so the
    /// panel kept its old rows until it was closed and opened again).
    #[test]
    fn a_message_for_a_second_chat_redraws_it_though_another_chat_is_open() {
        let (e, _w) = engine_with_group();
        e.view.lock().unwrap().current = Some("48:notes".into());
        assert!(
            !arrive(&e, group_message("nobody shows this chat")),
            "no panel shows the chat: only the list changes"
        );
        // The split pane takes the same path as the call's panel (`second_shows`).
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(
            e.clone()
                .handle(crate::backend::Cmd::Media(crate::backend::MediaCmd::Split(
                    GROUP.into(),
                ))),
        );
        assert!(
            arrive(&e, group_message("from someone else")),
            "the pane shows the chat"
        );
        let mut echo = group_message("mine");
        echo.id = "1764000000001".into();
        echo.sender_mri = "8:me".into();
        echo.client_message_id = Some("cm-1".into());
        assert!(arrive(&e, echo), "our own echo too");
    }

    const TEAM: &str = "19:team@thread.tacv2";
    const CHANNEL: &str = "19:channel@thread.tacv2";

    /// An activity line of `conv` ("someone renamed the chat"), as the live link delivers it.
    fn activity(conv: &str, at: i64, what: &str, content: &str) -> Message {
        let mut m = group_message("");
        m.id = at.to_string();
        m.conversation_id = conv.into();
        m.compose_ms = at;
        m.message_type = format!("ThreadActivity/{what}");
        m.content = content.into();
        m
    }

    fn renamed_to(at: i64, name: &str) -> Message {
        activity(
            GROUP,
            at,
            "TopicUpdate",
            &format!(
                "<topicupdate><eventtime>{at}</eventtime><initiator>8:orgid:sara</initiator><value>{name}</value></topicupdate>"
            ),
        )
    }

    fn stored_title(e: &Engine, conv: &str) -> String {
        let row = e.store.lock().unwrap().conversation(conv).unwrap();
        row.unwrap().title
    }

    /// What the header of `conv` says, opened with the title `opened_as`.
    fn header_title(e: &Arc<Engine>, conv: &str, opened_as: &str) -> String {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async { e.header_data(conv, opened_as).title })
    }

    fn chat_of_the_service(topic: Option<&str>) -> teams_proto::model::Conversation {
        teams_proto::model::Conversation {
            id: GROUP.into(),
            kind: teams_proto::model::ConversationKind::Group,
            topic: topic.map(Into::into),
            last_message: None,
            read_horizon_ms: 0,
            last_activity_ms: 1,
            unread_bookmark: None,
        }
    }

    /// The aggregator's answer as it was before a rename.
    fn snapshot_with_title(title: &str) -> teams_proto::csa::Snapshot {
        teams_proto::csa::Snapshot {
            teams: Vec::new(),
            chats: vec![teams_proto::csa::ChatMeta {
                id: GROUP.into(),
                title: Some(title.into()),
                is_one_on_one: false,
                members: Vec::new(),
                muted_by: Vec::new(),
                hidden: false,
            }],
        }
    }

    fn snapshot_with_team(team: &str, channel: &str) -> teams_proto::csa::Snapshot {
        teams_proto::csa::Snapshot {
            teams: vec![teams_proto::csa::Team {
                id: TEAM.into(),
                name: team.into(),
                channels: vec![teams_proto::csa::Channel {
                    id: CHANNEL.into(),
                    name: channel.into(),
                    is_general: false,
                }],
            }],
            chats: Vec::new(),
        }
    }

    /// A rename waited for the 20 minute sync or a restart.
    #[test]
    fn a_live_rename_changes_the_stored_title_and_the_open_header_at_once() {
        let (e, _w) = engine_with_group();
        e.view.lock().unwrap().current = Some(GROUP.into());
        e.dirty.lock().unwrap().header = false;
        arrive(&e, renamed_to(1_764_000_000_000, "Release crew"));
        assert_eq!(stored_title(&e, GROUP), "Release crew");
        assert!(e.dirty.lock().unwrap().header, "the header is drawn again");
        assert_eq!(header_title(&e, GROUP, ""), "Release crew");
        // Opened from a search result, the chat was opened with the name it had then.
        assert_eq!(header_title(&e, GROUP, "Tech Team"), "Release crew");
    }

    /// A push's sync may reuse a team list read up to two minutes earlier.
    #[test]
    fn a_sync_with_an_older_team_list_does_not_bring_the_old_chat_name_back() {
        let (e, _w) = engine_with_group();
        arrive(&e, renamed_to(1_764_000_000_000, "Release crew"));
        e.test_store_sync_rows(
            &[chat_of_the_service(Some("Release crew"))],
            &snapshot_with_title("Tech Team"),
        )
        .unwrap();
        assert_eq!(stored_title(&e, GROUP), "Release crew");
    }

    #[test]
    fn a_rename_made_while_offline_arrives_with_the_sync_and_redraws_the_header() {
        let (e, _w) = engine_with_group();
        e.view.lock().unwrap().current = Some(GROUP.into());
        e.dirty.lock().unwrap().header = false;
        e.test_store_sync_rows(
            &[chat_of_the_service(Some("Release crew"))],
            &snapshot_with_title("Tech Team"),
        )
        .unwrap();
        assert_eq!(stored_title(&e, GROUP), "Release crew");
        assert!(e.dirty.lock().unwrap().header, "the open header follows");
    }

    #[test]
    fn a_channel_and_a_team_renamed_live_keep_their_new_names_through_an_older_team_list() {
        let (e, _w) = engine_with_group();
        let before = snapshot_with_team("Ops", "docs");
        e.test_store_sync_rows(&[], &before).unwrap();
        e.dirty.lock().unwrap().teams = false;
        let list = |name: &str| {
            serde_json::json!([{"id": TEAM, "name": "General"}, {"id": CHANNEL, "name": name}])
                .to_string()
        };
        arrive(
            &e,
            activity(
                TEAM,
                1_764_000_000_000,
                "SpaceThreadChannelRenamed",
                &serde_json::json!({"oldValue": list("docs"), "newValue": list("handbook")})
                    .to_string(),
            ),
        );
        // Names the team, though the line sits in one of its channels.
        arrive(
            &e,
            activity(
                CHANNEL,
                1_764_000_000_001,
                "SpaceTopicUpdated",
                r#"{"oldValue":"Ops","newValue":"Platform","user":"8:orgid:sara"}"#,
            ),
        );
        let names = |e: &Arc<Engine>| {
            let team = e.store.lock().unwrap().teams().unwrap().remove(0).name;
            (team, header_title(e, CHANNEL, ""))
        };
        let renamed = (
            "Platform".to_string(),
            "Platform \u{203a} handbook".to_string(),
        );
        assert_eq!(names(&e), renamed);
        assert!(
            e.dirty.lock().unwrap().teams,
            "the Teams list is drawn again"
        );
        e.test_store_sync_rows(&[], &before).unwrap();
        assert_eq!(names(&e), renamed, "an older team list changes nothing");
    }

    /// The line `m` as the chat draws it.
    fn line(e: &Arc<Engine>, m: &Message) -> String {
        let row = crate::backend::util::row_from_message(m, None);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            e.build_msgs(
                &[row],
                false,
                &None,
                &Default::default(),
                &crate::backend::render::MsgMarks::default(),
            )[0]
            .plain
            .clone()
        })
    }

    fn know(e: &Engine, mri: &str, name: &str) {
        let user = store::UserRow {
            mri: mri.into(),
            display_name: name.into(),
            email: None,
            avatar: None,
            updated_ms: 1,
        };
        e.store.lock().unwrap().upsert_user(&user).unwrap();
    }

    fn members_xml(tag: &str, by: &str, who: &[&str]) -> String {
        let who: String = who
            .iter()
            .map(|m| {
                format!("<target>{m}</target><detailedtargetinfo><id>{m}</id></detailedtargetinfo>")
            })
            .collect();
        format!(
            "<{tag}><eventtime>1</eventtime><initiator>{by}</initiator><rosterVersion>1</rosterVersion>{who}</{tag}>"
        )
    }

    #[test]
    fn an_added_line_names_who_added_whom() {
        let (e, _w) = engine_with_group();
        know(&e, "8:orgid:a", "Ahmed");
        know(&e, "8:orgid:s", "Sara");
        know(&e, "8:orgid:o", "Omar");
        know(&e, "28:linear", "Linear");
        let added = |by: &str, who: &[&str]| {
            let xml = members_xml("addmember", by, who);
            line(&e, &activity(GROUP, 1, "AddMember", &xml))
        };
        assert_eq!(
            added("8:orgid:a", &["8:orgid:s", "8:orgid:o"]),
            "Ahmed added Sara and Omar"
        );
        assert_eq!(added("8:me", &["8:orgid:s"]), "You added Sara");
        assert_eq!(added("8:orgid:a", &["8:me"]), "Ahmed added you");
        assert_eq!(added("8:orgid:a", &["28:linear"]), "Ahmed added Linear");
        // Twelve people in one line, most of them not looked up yet.
        let many: Vec<String> = (0..10).map(|n| format!("8:orgid:x{n}")).collect();
        let mut who = vec!["8:orgid:s", "8:orgid:o"];
        who.extend(many.iter().map(String::as_str));
        assert_eq!(
            added("8:orgid:a", &who),
            "Ahmed added Sara, Omar and 10 others"
        );
    }

    #[test]
    fn a_joined_removed_or_left_line_names_the_person() {
        let (e, _w) = engine_with_group();
        know(&e, "8:orgid:a", "Ahmed");
        know(&e, "8:orgid:s", "Sara");
        let removed = |by: &str| {
            let xml = members_xml("deletemember", by, &["8:orgid:s"]);
            line(&e, &activity(GROUP, 1, "DeleteMember", &xml))
        };
        assert_eq!(removed("8:orgid:a"), "Ahmed removed Sara");
        assert_eq!(removed("8:orgid:s"), "Sara left the chat");
        let meeting = |what: &str, id: &str, name: &str| {
            let json = serde_json::json!({
                "eventtime": 1,
                "initiator": "8:orgid:a",
                "members": [{"id": id, "friendlyname": name}]
            });
            line(&e, &activity(GROUP, 1, what, &json.to_string()))
        };
        assert_eq!(meeting("MemberJoined", "8:orgid:s", ""), "Sara joined");
        assert_eq!(meeting("MemberJoined", "8:me", ""), "You joined");
        assert_eq!(meeting("MemberLeft", "8:orgid:s", ""), "Sara left the chat");
        assert_eq!(
            meeting("MemberJoined", "8:teamsvisitor:1", "Mona (Guest)"),
            "Mona (Guest) joined"
        );
    }

    #[test]
    fn a_member_line_about_unknown_people_is_readable_and_asks_for_their_names_once() {
        let (e, _w) = engine_with_group();
        let m = activity(
            GROUP,
            1,
            "AddMember",
            &members_xml("addmember", "8:orgid:a", &["8:orgid:s"]),
        );
        assert_eq!(line(&e, &m), "A member was added to the chat.");
        assert_eq!(e.test_asked_names(), 2, "both people are looked up");
        assert_eq!(line(&e, &m), "A member was added to the chat.");
        assert_eq!(e.test_asked_names(), 2, "and not again on the next render");
        know(&e, "8:orgid:a", "Ahmed");
        assert_eq!(line(&e, &m), "Ahmed added a member");
        know(&e, "8:orgid:s", "Sara");
        assert_eq!(line(&e, &m), "Ahmed added Sara");
    }

    #[test]
    fn notifies_only_for_new_messages_from_others_out_of_view() {
        // New message from someone else in another chat, or with the window unfocused.
        assert!(should_notify(false, false, true, false, true));
        assert!(should_notify(false, false, true, true, false));
        // Already looking at it.
        assert!(!should_notify(false, false, true, true, true));
        // Own messages, repeats (edits, resync) and system lines never notify.
        assert!(!should_notify(false, true, true, false, false));
        assert!(!should_notify(true, false, true, false, false));
        assert!(!should_notify(false, false, false, false, false));
    }
}
