//! Reading while not Available. While my status is anything but Available (Busy, Do not disturb,
//! Be right back, Away, Appear offline), opening a chat or reading a new message in it does not
//! move my read position on the service, so nobody sees "Seen" under their message, in Teams or in
//! IronTeams. The chat still turns read here: the position is kept back ([`Engine::send_read`])
//! and the chat list keeps it ([`Engine::held_read_ms`]). When my status is Available again, or
//! the Settings switch is turned off, the kept positions go to the service
//! ([`Engine::send_held_reads`]). "Mark as read" from a menu is a choice: it is sent whatever the
//! status. Only chats are held (1:1, group, meeting): a channel shows no receipts.
//!
//! The kept positions are saved in the store (kv `held_reads`: message id, time and client id per
//! chat), so a restart while not Available still sends them later, and one whose send failed is
//! kept for the next try (the sync while Available, `Engine::retry_held_reads`).
//!
//! An unknown status (none read yet, or an account with no presence) holds nothing.

use super::Engine;
use super::sync::read_may_work_again;
use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use store::ConvKind;
use teams_proto::model::Message;

/// The Settings switch ("on" or "off"; on when never set).
pub(super) const KEY: &str = "hide_reads_away";

/// The kv key of the kept positions, one JSON object by conversation id.
const HELD_KEY: &str = "held_reads";

/// A read position kept back: what `Client::mark_read` takes of a message.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct HeldRead {
    id: String,
    compose_ms: i64,
    client_message_id: Option<String>,
}

impl HeldRead {
    fn of(msg: &Message) -> Self {
        HeldRead {
            id: msg.id.clone(),
            compose_ms: msg.compose_ms,
            client_message_id: msg.client_message_id.clone(),
        }
    }

    fn message(&self, conv: &str) -> Message {
        read_point(
            conv,
            &self.id,
            self.compose_ms,
            self.client_message_id.clone(),
        )
    }
}

/// The kept positions by conversation. `loaded`: the saved ones were read from the store (first
/// use, never while the store is locked); `dirty`: they changed since they were saved; `sent`: the
/// newest position the service took per chat, so a send that failed earlier is never kept again
/// over it (an older position sent later would make the newer messages unread there).
#[derive(Default)]
pub(super) struct Held {
    loaded: bool,
    dirty: bool,
    reads: HashMap<String, HeldRead>,
    sent: HashMap<String, i64>,
}

fn encode(reads: &HashMap<String, HeldRead>) -> String {
    let object: serde_json::Map<String, serde_json::Value> = reads
        .iter()
        .map(|(conv, r)| {
            let read = serde_json::json!({
                "id": r.id,
                "ms": r.compose_ms,
                "cmid": r.client_message_id,
            });
            (conv.clone(), read)
        })
        .collect();
    serde_json::Value::Object(object).to_string()
}

/// The saved positions; what cannot be read is left out.
fn decode(text: &str) -> HashMap<String, HeldRead> {
    let Ok(serde_json::Value::Object(object)) = serde_json::from_str(text) else {
        return HashMap::new();
    };
    object
        .into_iter()
        .filter_map(|(conv, v)| {
            let read = HeldRead {
                id: v.get("id")?.as_str()?.to_string(),
                compose_ms: v.get("ms")?.as_i64()?,
                client_message_id: v.get("cmid").and_then(|c| c.as_str()).map(str::to_string),
            };
            Some((conv, read))
        })
        .collect()
}

/// Whether my `availability` (as the presence service names it) keeps my reads back.
pub(super) fn holds_reads(availability: &str) -> bool {
    !matches!(availability, "" | "Available" | "PresenceUnknown")
}

/// Waits between the attempts to send a read position that got no answer. The chat is already
/// read here, so a lost send would show it unread again at the next sync.
#[cfg(not(test))]
const READ_RETRY: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(5),
    Duration::from_secs(20),
];
/// Tests have no service: every send fails, so the waits are a millisecond.
#[cfg(test)]
const READ_RETRY: [Duration; 3] = [Duration::from_millis(1); 3];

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

    /// Reads the positions saved by an earlier run, once. Never with the store locked.
    pub(super) fn load_held_reads(&self) {
        if self.held_reads.lock().unwrap().loaded {
            return;
        }
        let saved = self.store.lock().unwrap().get_kv(HELD_KEY).ok().flatten();
        let mut held = self.held_reads.lock().unwrap();
        if held.loaded {
            return;
        }
        held.loaded = true;
        for (conv, read) in decode(&saved.unwrap_or_default()) {
            held.reads.entry(conv).or_insert(read);
        }
    }

    /// Saves the kept positions when they changed since. Never with the store locked.
    pub(super) fn flush_held_reads(&self) {
        let json = {
            let mut held = self.held_reads.lock().unwrap();
            if !held.loaded || !held.dirty {
                return;
            }
            held.dirty = false;
            encode(&held.reads)
        };
        if let Err(err) = self.store.lock().unwrap().set_kv(HELD_KEY, &json) {
            tracing::warn!(%err, "the reads kept back were not saved");
        }
    }

    /// Keeps `read` for `conv` unless a newer one is kept already.
    fn keep_read(&self, conv: &str, read: HeldRead) {
        let mut held = self.held_reads.lock().unwrap();
        if held.sent.get(conv).is_some_and(|ms| *ms >= read.compose_ms) {
            return;
        }
        if held
            .reads
            .get(conv)
            .is_none_or(|kept| kept.compose_ms <= read.compose_ms)
        {
            held.reads.insert(conv.to_string(), read);
            held.dirty = true;
        }
    }

    /// Notes that the service took my read position `ms` in `conv`.
    fn note_sent(&self, conv: &str, ms: i64) {
        let mut held = self.held_reads.lock().unwrap();
        let newest = held.sent.entry(conv.to_string()).or_insert(ms);
        *newest = (*newest).max(ms);
    }

    /// Sends my read position in `conv` up to `msg`, or keeps it back while I am not Available
    /// (the newest message read is kept).
    pub(super) async fn send_read(&self, conv: &str, msg: &Message) -> teams_proto::Result<()> {
        self.load_held_reads();
        if self.holds_read(conv) {
            self.keep_read(conv, HeldRead::of(msg));
            self.flush_held_reads();
            tracing::info!("read kept back: my status is not Available");
            return Ok(());
        }
        self.drop_held_read(conv);
        let sent = with_retries(&READ_RETRY, || self.client.mark_read(conv, msg)).await;
        match &sent {
            Ok(()) => self.note_sent(conv, msg.compose_ms),
            Err(err) => tracing::warn!(%err, "my read position was not sent"),
        }
        sent
    }

    /// A read position sent another way ("Mark as read"): the kept one is older, so it never goes.
    pub(super) fn drop_held_read(&self, conv: &str) {
        self.load_held_reads();
        {
            let mut held = self.held_reads.lock().unwrap();
            if held.reads.remove(conv).is_some() {
                held.dirty = true;
            }
        }
        self.flush_held_reads();
    }

    /// The time of the newest message I read in `conv` while its position was kept back. A sync
    /// that shows the service already at or past it (read on another device) forgets it.
    ///
    /// Called with the store locked: it never touches the store (the forgetting is saved by the
    /// next [`Engine::flush_held_reads`]).
    pub(super) fn held_read_ms(&self, conv: &str, server_ms: i64) -> Option<i64> {
        let mut held = self.held_reads.lock().unwrap();
        let ms = held.reads.get(conv)?.compose_ms;
        if server_ms >= ms {
            held.reads.remove(conv);
            held.dirty = true;
            return None;
        }
        Some(ms)
    }

    /// Sends every read position kept back (my status is Available again, or the switch is off).
    pub(super) fn send_held_reads(self: &Arc<Self>) {
        self.load_held_reads();
        let held = {
            let mut held = self.held_reads.lock().unwrap();
            if held.reads.is_empty() {
                return;
            }
            held.dirty = true;
            std::mem::take(&mut held.reads)
        };
        tracing::info!(chats = held.len(), "sending the reads kept back");
        for (conv, read) in held {
            let e = self.clone();
            tokio::spawn(async move { e.send_held_read(&conv, read, &READ_RETRY).await });
        }
    }

    /// Sends one kept position, trying again after each of `waits`. One that still fails is kept
    /// again (unless a newer one was kept meanwhile), here and in the store.
    async fn send_held_read(&self, conv: &str, read: HeldRead, waits: &[Duration]) {
        let msg = read.message(conv);
        match with_retries(waits, || self.client.mark_read(conv, &msg)).await {
            Ok(()) => self.note_sent(conv, read.compose_ms),
            Err(err) => {
                tracing::warn!(%err, "a read kept back was not sent, kept for the next try");
                self.keep_read(conv, read);
            }
        }
        self.flush_held_reads();
    }

    /// Sends the kept positions again when my status is Available and some are still kept: the
    /// send that took them failed. Called after each sync.
    pub(super) fn retry_held_reads(self: &Arc<Self>) {
        let kept = !self.held_reads.lock().unwrap().reads.is_empty();
        if kept && super::people_presence::known(&self.me) == "Available" {
            self.send_held_reads();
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
        thread_local! { static INIT: std::sync::Once = const { std::sync::Once::new() }; }
        INIT.with(|once| once.call_once(i_slint_backend_testing::init_no_event_loop));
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
        // (The send of the kept 30 that fails here, with no service, puts it back: kept again.)
        let _ = e.send_read(CHAT, &msg(CHAT, 40)).await;
        assert_ne!(e.held_read_ms(CHAT, 0), Some(40));
    }

    fn saved(e: &Engine) -> String {
        e.store
            .lock()
            .unwrap()
            .get_kv(HELD_KEY)
            .unwrap()
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn a_kept_read_is_saved_and_a_restart_loads_it() {
        let e = engine("8:orgid:away-save");
        e.test_set_presence("8:orgid:away-save", "Busy");
        let mut with_client_id = msg(CHAT, 300);
        with_client_id.client_message_id = Some("cmid-1".into());
        e.send_read(CHAT, &with_client_id).await.unwrap();
        assert_eq!(
            decode(&saved(&e)).get(CHAT),
            Some(&HeldRead {
                id: "300".into(),
                compose_ms: 300,
                client_message_id: Some("cmid-1".into()),
            })
        );

        // A new run: another engine with what the store held, and nothing in memory yet.
        let restarted = engine("8:orgid:away-save-2");
        restarted
            .store
            .lock()
            .unwrap()
            .set_kv(HELD_KEY, &saved(&e))
            .unwrap();
        restarted.load_held_reads();
        assert_eq!(restarted.held_read_ms(CHAT, 0), Some(300));
        // The service caught up (read on another device): forgotten, and saved so.
        assert_eq!(restarted.held_read_ms(CHAT, 300), None);
        restarted.flush_held_reads();
        assert!(decode(&saved(&restarted)).is_empty());
    }

    #[tokio::test]
    async fn marking_as_read_forgets_the_saved_position_too() {
        let e = engine("8:orgid:away-forget");
        e.test_set_presence("8:orgid:away-forget", "Busy");
        e.send_read(CHAT, &msg(CHAT, 300)).await.unwrap();
        assert!(decode(&saved(&e)).contains_key(CHAT));
        e.drop_held_read(CHAT);
        assert!(decode(&saved(&e)).is_empty());
    }

    #[tokio::test]
    async fn a_kept_read_whose_send_fails_is_kept_again_not_lost() {
        let e = engine("8:orgid:away-fail");
        e.test_set_presence("8:orgid:away-fail", "Busy");
        e.send_read(CHAT, &msg(CHAT, 300)).await.unwrap();
        // What `send_held_reads` does: it takes the position, then sends it. No service here.
        e.drop_held_read(CHAT);
        e.send_held_read(CHAT, HeldRead::of(&msg(CHAT, 300)), &[])
            .await;
        assert_eq!(e.held_read_ms(CHAT, 0), Some(300), "kept for the next try");
        assert!(decode(&saved(&e)).contains_key(CHAT), "and saved");

        // A newer position kept meanwhile is not replaced by the older one that failed.
        e.drop_held_read(CHAT);
        e.test_set_presence("8:orgid:away-fail", "Away");
        e.send_read(CHAT, &msg(CHAT, 500)).await.unwrap();
        e.send_held_read(CHAT, HeldRead::of(&msg(CHAT, 300)), &[])
            .await;
        assert_eq!(e.held_read_ms(CHAT, 0), Some(500));
    }

    #[tokio::test]
    async fn a_position_older_than_one_the_service_took_is_not_kept_again() {
        let e = engine("8:orgid:away-older");
        e.load_held_reads();
        e.note_sent(CHAT, 300);
        // A failed send of an older position (no service here) is dropped, not kept.
        e.send_held_read(CHAT, HeldRead::of(&msg(CHAT, 200)), &[])
            .await;
        assert_eq!(e.held_read_ms(CHAT, 0), None);
        // A newer one is kept.
        e.send_held_read(CHAT, HeldRead::of(&msg(CHAT, 400)), &[])
            .await;
        assert_eq!(e.held_read_ms(CHAT, 0), Some(400));
    }

    #[test]
    fn the_saved_positions_survive_a_round_trip_and_a_damaged_value_loads_nothing() {
        let mut reads = HashMap::new();
        reads.insert(
            "19:x@thread.v2".to_string(),
            HeldRead {
                id: "7".into(),
                compose_ms: 70,
                client_message_id: None,
            },
        );
        assert_eq!(decode(&encode(&reads)), reads);
        assert!(decode("").is_empty());
        assert!(decode("not json").is_empty());
        assert!(decode(r#"{"c":{"id":"1"}}"#).is_empty(), "no time: skipped");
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
