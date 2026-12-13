//! Reading while not Available. While my status is anything but Available (Busy, Do not disturb,
//! Be right back, Away, Appear offline), opening a chat or reading a new message in it does not
//! move my read position on the service, so nobody sees "Seen" under their message, in Teams or in
//! IronTeams. The chat still turns read here: the position is kept back ([`Engine::send_read`])
//! and the chat list keeps it ([`Engine::held_read_ms`]). When my status is Available again, or
//! the Settings switch is turned off, the kept positions go to the service
//! ([`Engine::send_held_reads`]). "Mark as read" from a menu is a choice: it is sent whatever the
//! status. Only chats are held (1:1, group, meeting): a channel shows no receipts.
//!
//! An unknown status (none read yet, or an account with no presence) holds nothing.

use super::Engine;
use super::sync::read_may_work_again;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use store::ConvKind;
use teams_proto::model::Message;

/// The Settings switch ("on" or "off"; on when never set).
pub(super) const KEY: &str = "hide_reads_away";

/// Whether my `availability` (as the presence service names it) keeps my reads back.
pub(super) fn holds_reads(availability: &str) -> bool {
    !matches!(availability, "" | "Available" | "PresenceUnknown")
}

/// Waits between the attempts to send a read position that got no answer. The chat is already
/// read here, so a lost send would show it unread again at the next sync.
const READ_RETRY: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(5),
    Duration::from_secs(20),
];

/// Runs `op`, and again after each of `waits` while it fails in a way that may pass
/// ([`read_may_work_again`]). Gives the last answer.
async fn with_retries<T, F, Fut>(waits: &[Duration], mut op: F) -> teams_proto::Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = teams_proto::Result<T>>,
{
    let mut result = op().await;
    for wait in waits {
        if !matches!(&result, Err(e) if read_may_work_again(e)) {
            break;
        }
        tokio::time::sleep(*wait).await;
        result = op().await;
    }
    result
}

/// The message a read position is sent for. The service takes only its id, time and client id
/// (`Client::mark_read`), so a read from the store's rows or from the kept positions needs no
/// more than that.
pub(super) fn read_point(
    conv: &str,
    id: &str,
    compose_ms: i64,
    client_message_id: Option<String>,
) -> Message {
    Message {
        id: id.to_string(),
        conversation_id: conv.to_string(),
        parent_id: None,
        sender_mri: String::new(),
        sender_name: String::new(),
        compose_ms,
        edited_ms: None,
        deleted: false,
        message_type: "RichText/Html".into(),
        content: String::new(),
        client_message_id,
        reactions: vec![],
        files: vec![],
        subject: None,
        mentions: vec![],
        card: None,
        importance: Default::default(),
        announcement: None,
        language_stamp: None,
        acknowledged_by: Vec::new(),
        links: vec![],
    }
}

/// Whether reading in a conversation of `kind` can show as "Seen" to someone.
fn shows_reads(kind: Option<ConvKind>) -> bool {
    matches!(
        kind,
        Some(ConvKind::OneOnOne | ConvKind::Group | ConvKind::Meeting)
    )
}

impl Engine {
    /// The Settings switch "Hide that I read messages while I'm not Available".
    pub(super) fn hide_reads_away(&self) -> bool {
        let value = self.store.lock().unwrap().get_kv(KEY).ok().flatten();
        value.as_deref() != Some("off")
    }

    /// Turns the switch on or off. Off sends the read positions kept back so far.
    pub(super) fn set_hide_reads_away(self: &Arc<Self>, on: bool) {
        let _ = self
            .store
            .lock()
            .unwrap()
            .set_kv(KEY, if on { "on" } else { "off" });
        tracing::info!(on, "hide reads while not Available");
        self.ui.hide_reads_away(on);
        if !on {
            self.send_held_reads();
        }
    }

    /// Whether reading in `conv` is kept back now.
    fn holds_read(&self, conv: &str) -> bool {
        self.hide_reads_away()
            && shows_reads(self.conv_kind(conv))
            && holds_reads(&super::people_presence::known(&self.me))
    }

    /// Sends my read position in `conv` up to `msg`, or keeps it back while I am not Available
    /// (the newest message read is kept).
    pub(super) async fn send_read(&self, conv: &str, msg: &Message) -> teams_proto::Result<()> {
        if self.holds_read(conv) {
            let mut held = self.held_reads.lock().unwrap();
            if held
                .get(conv)
                .is_none_or(|kept| kept.compose_ms <= msg.compose_ms)
            {
                held.insert(conv.to_string(), msg.clone());
            }
            tracing::info!("read kept back: my status is not Available");
            return Ok(());
        }
        self.drop_held_read(conv);
        let sent = with_retries(&READ_RETRY, || self.client.mark_read(conv, msg)).await;
        if let Err(err) = &sent {
            tracing::warn!(%err, "my read position was not sent");
        }
        sent
    }

    /// A read position sent another way ("Mark as read"): the kept one is older, so it never goes.
    pub(super) fn drop_held_read(&self, conv: &str) {
        self.held_reads.lock().unwrap().remove(conv);
    }

    /// The time of the newest message I read in `conv` while its position was kept back. A sync
    /// that shows the service already at or past it (read on another device) forgets it.
    pub(super) fn held_read_ms(&self, conv: &str, server_ms: i64) -> Option<i64> {
        let mut held = self.held_reads.lock().unwrap();
        let ms = held.get(conv)?.compose_ms;
        if server_ms >= ms {
            held.remove(conv);
            return None;
        }
        Some(ms)
    }

    /// Sends every read position kept back (my status is Available again, or the switch is off).
    pub(super) fn send_held_reads(self: &Arc<Self>) {
        let held = std::mem::take(&mut *self.held_reads.lock().unwrap());
        if held.is_empty() {
            return;
        }
        tracing::info!(chats = held.len(), "sending the reads kept back");
        for (conv, msg) in held {
            let e = self.clone();
            tokio::spawn(async move {
                if let Err(err) = e.client.mark_read(&conv, &msg).await {
                    tracing::debug!(%err, "kept-back read not sent");
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::ConversationRow;

    const CHAT: &str = "19:a_b@unq.gbl.spaces";
    const CHANNEL: &str = "19:general@thread.tacv2";

    /// An engine on an in-memory store with a 1:1 chat and a channel, no network. Each test has
    /// its own MRI: the presence it records is shared by every engine of the process.
    fn engine(me: &str) -> Arc<Engine> {
        i_slint_backend_testing::init_no_event_loop();
        let window = crate::AppWindow::new().unwrap();
        let ui = crate::ui_api::UiHandle::new(slint::ComponentHandle::as_weak(&window));
        let store = store::Store::open_in_memory().unwrap();
        for (id, kind) in [(CHAT, ConvKind::OneOnOne), (CHANNEL, ConvKind::Channel)] {
            store
                .upsert_conversation(&ConversationRow {
                    id: id.into(),
                    kind,
                    title: "T".into(),
                    team_id: None,
                    team_name: None,
                    last_activity_ms: 1,
                    last_preview: String::new(),
                    unread: true,
                    favorite: false,
                    read_horizon_ms: 0,
                })
                .unwrap();
        }
        let client = teams_proto::Client::offline("test").unwrap();
        Engine::new(
            client,
            store,
            session::Config::default(),
            ui,
            me.into(),
            "Me".into(),
        )
    }

    fn msg(conv: &str, ms: i64) -> Message {
        Message {
            id: ms.to_string(),
            conversation_id: conv.into(),
            parent_id: None,
            sender_mri: "8:orgid:other".into(),
            sender_name: "Other".into(),
            compose_ms: ms,
            edited_ms: None,
            deleted: false,
            message_type: "RichText/Html".into(),
            content: String::new(),
            client_message_id: None,
            reactions: vec![],
            files: vec![],
            subject: None,
            mentions: vec![],
            card: None,
            importance: Default::default(),
            announcement: None,
            language_stamp: None,
            acknowledged_by: Vec::new(),
            links: vec![],
        }
    }

    #[tokio::test]
    async fn reading_while_busy_is_kept_back_and_the_newest_read_wins() {
        let e = engine("8:orgid:away-busy");
        e.test_set_presence("8:orgid:away-busy", "Busy");
        e.send_read(CHAT, &msg(CHAT, 200)).await.unwrap();
        e.send_read(CHAT, &msg(CHAT, 100)).await.unwrap();
        assert_eq!(e.held_read_ms(CHAT, 0), Some(200));
        // Read on another device past it: the service knows, nothing is kept.
        assert_eq!(e.held_read_ms(CHAT, 200), None);
        assert_eq!(e.held_read_ms(CHAT, 0), None);
    }

    #[tokio::test]
    async fn becoming_available_sends_what_was_kept() {
        let e = engine("8:orgid:away-back");
        e.test_set_presence("8:orgid:away-back", "Away");
        e.send_read(CHAT, &msg(CHAT, 300)).await.unwrap();
        assert_eq!(e.held_read_ms(CHAT, 0), Some(300));
        e.test_set_presence("8:orgid:away-back", "Available");
        assert_eq!(e.held_read_ms(CHAT, 0), None);
    }

    #[tokio::test]
    async fn channels_the_switch_off_and_mark_as_read_keep_nothing() {
        let e = engine("8:orgid:away-dnd");
        e.test_set_presence("8:orgid:away-dnd", "DoNotDisturb");
        // A channel shows no receipts: sent as before (the offline client may refuse it).
        let _ = e.send_read(CHANNEL, &msg(CHANNEL, 10)).await;
        assert_eq!(e.held_read_ms(CHANNEL, 0), None);
        // "Mark as read" forgets a kept read: it is older than what was sent.
        e.send_read(CHAT, &msg(CHAT, 20)).await.unwrap();
        e.drop_held_read(CHAT);
        assert_eq!(e.held_read_ms(CHAT, 0), None);
        // Switched off: kept reads go, and new ones are sent.
        e.send_read(CHAT, &msg(CHAT, 30)).await.unwrap();
        e.set_hide_reads_away(false);
        assert!(!e.hide_reads_away());
        assert_eq!(e.held_read_ms(CHAT, 0), None);
        let _ = e.send_read(CHAT, &msg(CHAT, 40)).await;
        assert_eq!(e.held_read_ms(CHAT, 0), None);
    }

    /// An op that fails `fails` times with `err` (counting its calls), then answers.
    async fn run_retries(
        waits: &[Duration],
        fails: usize,
        err: fn() -> teams_proto::Error,
    ) -> (teams_proto::Result<&'static str>, usize) {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let result = with_retries(waits, || {
            let n = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move { if n < fails { Err(err()) } else { Ok("sent") } }
        })
        .await;
        (result, calls.into_inner())
    }

    /// The waits of the tests: the same count as [`READ_RETRY`], a millisecond each.
    const QUICK: [Duration; 3] = [Duration::from_millis(1); 3];

    fn hiccup() -> teams_proto::Error {
        teams_proto::Error::status("consumptionhorizon", 503, "")
    }

    #[tokio::test]
    async fn a_read_that_fails_a_few_times_is_sent_again_until_it_goes() {
        let (result, calls) = run_retries(&QUICK, 2, hiccup).await;
        assert_eq!(result.unwrap(), "sent");
        assert_eq!(calls, 3);
    }

    #[tokio::test]
    async fn a_read_that_keeps_failing_gives_up_after_the_last_wait() {
        let (result, calls) = run_retries(&QUICK, usize::MAX, hiccup).await;
        assert!(result.is_err());
        assert_eq!(calls, 1 + QUICK.len());
    }

    #[tokio::test]
    async fn a_refused_read_is_not_sent_again() {
        let refused = || teams_proto::Error::status("consumptionhorizon", 403, "");
        let (result, calls) = run_retries(&QUICK, usize::MAX, refused).await;
        assert!(result.is_err());
        assert_eq!(calls, 1);
    }

    #[test]
    fn only_available_or_unknown_lets_reads_through() {
        for away in [
            "Busy",
            "BusyIdle",
            "DoNotDisturb",
            "BeRightBack",
            "Away",
            "AvailableIdle",
            "Offline",
        ] {
            assert!(holds_reads(away), "{away} keeps reads back");
        }
        for open in ["Available", "", "PresenceUnknown"] {
            assert!(!holds_reads(open), "{open:?} sends reads");
        }
    }

    #[test]
    fn only_chats_hold_reads() {
        assert!(shows_reads(Some(ConvKind::OneOnOne)));
        assert!(shows_reads(Some(ConvKind::Group)));
        assert!(shows_reads(Some(ConvKind::Meeting)));
        assert!(!shows_reads(Some(ConvKind::Channel)));
        assert!(!shows_reads(None));
    }
}
