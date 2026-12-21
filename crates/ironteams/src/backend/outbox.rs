//! Sending through the outbox: every message is stored first, then sent in order. A network
//! error leaves it queued for the next reconnect; a rejection marks it failed (Retry or Delete).
//! Teams posts a repeated client message id twice, so an item whose send may have reached Teams
//! is sent again only after its chat was read for the echo (`flush_outbox`).

use super::Engine;
use super::attach::INLINE_WIDTH;
use crate::support::inline_images;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use store::{MessageRow, OutboxItem, OutboxKind, OutboxState, OutboxWait};
use teams_proto::time::now_ms;

/// Row ids of messages that are not on the server yet start with this.
pub(super) const PENDING_PREFIX: &str = "pending-";

/// How long to wait before trying again after a network error, when no reconnect event comes;
/// the backoff starts there, and the retry watcher looks this often whether an item is due.
const RETRY_AFTER: Duration = Duration::from_secs(30);
/// Longest wait between two tries of an item after network errors.
const MAX_BACKOFF: Duration = Duration::from_secs(10 * 60);
/// The longest `Retry-After` honoured.
const MAX_ASKED_WAIT: Duration = Duration::from_secs(60 * 60);
/// Network errors in a row after which an item is shown as failed (Retry or Delete): about 35
/// minutes of tries with the backoff of `retry_delay`.
pub(super) const MAX_OFFLINE_TRIES: u32 = 8;

/// How long an item waits after its `tries`th network error in a row: `RETRY_AFTER`, doubled
/// each time up to `MAX_BACKOFF`, or longer when the service asked for it (`Retry-After`, at
/// most `MAX_ASKED_WAIT`).
pub(super) fn retry_delay(tries: u32, asked: Option<Duration>) -> Duration {
    let backoff = RETRY_AFTER
        .saturating_mul(1u32 << tries.saturating_sub(1).min(10))
        .min(MAX_BACKOFF);
    asked.map_or(backoff, |a| backoff.max(a.min(MAX_ASKED_WAIT)))
}

/// The items of `due` (oldest first) to send now. A chat stops at its first item still waiting
/// out a backoff (`OutboxWait::next_try_ms` after `now`), so no later message overtakes it;
/// other chats go on. `ignore_backoff` (start or reconnect: the network changed) sends them all.
fn due_now(
    due: Vec<OutboxItem>,
    waits: &HashMap<String, OutboxWait>,
    now: i64,
    ignore_backoff: bool,
) -> Vec<OutboxItem> {
    let mut waiting: HashSet<String> = HashSet::new();
    due.into_iter()
        .filter(|it| {
            let chat = split_target(&it.conversation_id).0;
            if waiting.contains(chat) {
                return false;
            }
            let later = !ignore_backoff
                && waits
                    .get(&it.client_message_id)
                    .is_some_and(|w| w.next_try_ms > now);
            if later {
                waiting.insert(chat.to_owned());
            }
            !later
        })
        .collect()
}

/// What happened to one send attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Outcome {
    Sent,
    /// No connection (or a temporary server error): keep it queued, try again later.
    Offline,
    /// The server refused it: it is shown as failed until the user retries or deletes it.
    Rejected(String),
}

impl Outcome {
    pub(super) fn of(err: &teams_proto::Error) -> Outcome {
        if err.is_transient() {
            Outcome::Offline
        } else {
            Outcome::Rejected(err.to_string())
        }
    }
}

/// Whether a send that failed with the network error `err` may still have reached Teams. Only a
/// connection that was never made, a request that was never sent (`NotReady`) and a 429 (the
/// service throttled it: nothing taken) surely did not; a timeout, a dropped connection or a
/// gateway error may have come after Teams took the message.
pub(super) fn may_have_posted(err: &teams_proto::Error) -> bool {
    match err {
        teams_proto::Error::Http(e) => !e.is_connect(),
        teams_proto::Error::NotReady | teams_proto::Error::Status { status: 429, .. } => false,
        _ => true,
    }
}

/// The chats to read for echoes before `due` is sent (chat id without a thread root), each with
/// whether one of its items may be on the server already (`OutboxWait::unsure`). Without `all`
/// only those chats are read.
fn chats_to_read(
    due: &[OutboxItem],
    waits: &HashMap<String, OutboxWait>,
    all: bool,
) -> BTreeMap<String, bool> {
    let mut chats = BTreeMap::new();
    for it in due {
        let unsure = waits.get(&it.client_message_id).is_some_and(|w| w.unsure);
        if unsure || all {
            *chats
                .entry(split_target(&it.conversation_id).0.to_owned())
                .or_insert(false) |= unsure;
        }
    }
    chats
}

/// Sends `items` (oldest first) one at a time through `attempt`. A rejected item does not hold
/// back the ones after it. A network error holds back the rest of its chat (they keep their
/// order for the next try) but not other chats, so one message that never gets through does not
/// stop every chat. Returns the outcomes of the attempted items.
pub(super) async fn flush_in_order<F, Fut>(
    items: Vec<OutboxItem>,
    mut attempt: F,
) -> Vec<(String, Outcome)>
where
    F: FnMut(OutboxItem) -> Fut,
    Fut: Future<Output = Outcome>,
{
    let mut done = Vec::with_capacity(items.len());
    let mut offline: HashSet<String> = HashSet::new();
    for item in items {
        let chat = split_target(&item.conversation_id).0.to_owned();
        if offline.contains(&chat) {
            continue;
        }
        let id = item.client_message_id.clone();
        let outcome = attempt(item).await;
        if outcome == Outcome::Offline {
            offline.insert(chat);
        }
        done.push((id, outcome));
    }
    done
}

/// A client message id that is later than the last one handed out, even within one millisecond.
/// Teams uses these (numeric) to recognize our own echo; it does not ignore a repeated send.
pub(super) fn next_client_message_id(last: &AtomicI64, now: i64) -> String {
    let mut prev = last.load(Ordering::SeqCst);
    loop {
        let next = now.max(prev + 1);
        match last.compare_exchange(prev, next, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return next.to_string(),
            Err(actual) => prev = actual,
        }
    }
}

/// The delivery option of a queued item from its stored `properties.importance` value: "high"
/// is Important, "urgent" is Urgent, anything else Standard.
pub(super) fn delivery_of(importance: &str) -> teams_proto::delivery::Delivery {
    use teams_proto::delivery::{Delivery, Importance};
    match Importance::from_wire(Some(&Value::String(importance.into()))) {
        Importance::Important => Delivery::Important,
        Importance::Urgent => Delivery::Urgent,
        Importance::Standard => Delivery::Standard,
    }
}

/// `"<chat>;messageid=<root>"` into the chat and the thread root.
fn split_target(target: &str) -> (&str, Option<&str>) {
    match target.split_once(";messageid=") {
        Some((c, r)) => (c, Some(r)),
        None => (target, None),
    }
}

/// File name of an outbox payload.
fn payload_name(item: &OutboxItem) -> String {
    item.payload_path
        .as_deref()
        .and_then(|p| Path::new(p).file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The reply quote block `html` starts with (`render::reply_quote_html`), or "" when it starts
/// with anything else. A voice message keeps its quote there in front of its card.
pub(super) fn leading_quote(html: &str) -> &str {
    const END: &str = "</blockquote>";
    if !html.starts_with("<blockquote") {
        return "";
    }
    html.find(END).map_or("", |at| &html[..at + END.len()])
}

/// The optimistic row shown for an outbox item (id `pending-<client message id>`).
pub(super) fn row_from_outbox(item: &OutboxItem, me: &str, my_name: &str) -> MessageRow {
    let (conv, parent) = split_target(&item.conversation_id);
    let content_html = match item.kind {
        OutboxKind::Text => item.html.clone(),
        OutboxKind::Image => render::text_to_teams_html(&format!("🖼 {}", payload_name(item))),
        // The typed text with a line for each picture where the picture goes (the real pictures
        // come with the echo).
        OutboxKind::Images => {
            let names: Vec<String> = image_files(item)
                .iter()
                .map(|file| render::text_to_teams_html(&format!("🖼 {}", shown_name(file))))
                .collect();
            inline_images::fill_placeholders(&item.html, &names)
        }
        OutboxKind::File => render::text_to_teams_html(&format!("📎 {}", payload_name(item))),
        // The voice card, pointing at the local recording: the pending row already plays.
        OutboxKind::Voice => item.html.clone(),
        // The clip tag, pointing at the local recording: the pending row already plays it.
        OutboxKind::VideoClip => item.html.clone(),
        // The typed text, then a line for each card (the real card is drawn from the echo).
        OutboxKind::Card => {
            let mut html = item.html.clone();
            for card in teams_proto::card_send::cards_from_json(item.cards.as_deref().unwrap_or(""))
            {
                let name = if card.app_name.is_empty() {
                    "App"
                } else {
                    &card.app_name
                };
                html.push_str(&render::text_to_teams_html(&format!("🗂 {name} card")));
            }
            html
        }
    };
    MessageRow {
        id: format!("{PENDING_PREFIX}{}", item.client_message_id),
        conversation_id: conv.to_string(),
        parent_id: parent.map(str::to_string),
        sender_mri: me.to_string(),
        sender_name: my_name.to_string(),
        compose_ms: item.created_ms,
        edited_ms: None,
        deleted: false,
        message_type: "RichText/Html".into(),
        content_html,
        client_message_id: Some(item.client_message_id.clone()),
        reactions_json: json!({
            "s": item.subject.as_deref().map_or(Value::Null, Value::from),
            "i": item.importance,
        })
        .to_string(),
    }
}

/// The optimistic rows in `extra` (sent messages waiting for their echo, then outbox rows) less
/// those whose message is in `stored` already, matched by my client message id: the server's
/// copy is on screen, so its clock copy must not stay under it. Returns the rows to show and the
/// client message ids of the ones left out.
pub(super) fn without_sent_copies(
    stored: &[MessageRow],
    extra: Vec<MessageRow>,
    me: &str,
) -> (Vec<MessageRow>, Vec<String>) {
    let sent: std::collections::HashSet<&str> = stored
        .iter()
        .filter(|r| r.sender_mri == me)
        .filter_map(|r| r.client_message_id.as_deref())
        .collect();
    if sent.is_empty() {
        return (extra, Vec::new());
    }
    let mut dropped = Vec::new();
    let kept = extra
        .into_iter()
        .filter(|r| match r.client_message_id.as_deref() {
            Some(c) if sent.contains(c) => {
                dropped.push(c.to_owned());
                false
            }
            _ => true,
        })
        .collect();
    (kept, dropped)
}

/// The folder IronTeams made for an outbox payload (`<cache>/outbox/<id>/<name>`), so it can be
/// deleted with the item. `None` for any other path: IronTeams never deletes files it did not copy.
fn owned_payload_dir(path: &str) -> Option<&Path> {
    let dir = Path::new(path).parent()?;
    let outbox = dir.parent()?;
    (outbox.file_name()? == "outbox").then_some(dir)
}

pub(super) fn remove_payload(item: &OutboxItem) {
    if let Some(dir) = item.payload_path.as_deref().and_then(owned_payload_dir) {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Takes an item out of the outbox for good (its echo was found, or the user deleted it): its
/// row and the folder its file was copied to. Every removal goes through here, so no copy is
/// left behind.
pub(super) fn forget_outbox_item(st: &store::Store, client_message_id: &str) -> store::Result<()> {
    if let Some(item) = st.outbox_item(client_message_id)? {
        remove_payload(&item);
    }
    st.remove(client_message_id)
}

/// Folders in `outbox/` changed more recently than this are left alone by the sweep: a message
/// being queued writes its file before its row.
const SWEEP_MIN_AGE: Duration = Duration::from_secs(3600);

/// Deletes the folders in `outbox_dir` that hold no outbox row's file (`kept`: every row's
/// payload path) and were last changed at least `SWEEP_MIN_AGE` before `now`: copies left behind
/// when a message left the outbox without its file (a deleted chat, an echo that came live, an
/// older version). Folders are matched by name (the client message id), so a path written
/// differently cannot cost a waiting message its file. Returns how many were deleted.
pub(super) fn sweep_payloads(outbox_dir: &Path, kept: &[String], now: SystemTime) -> usize {
    let keep: HashSet<&std::ffi::OsStr> = kept
        .iter()
        .filter_map(|p| owned_payload_dir(p)?.file_name())
        .collect();
    let mut removed = 0;
    for entry in std::fs::read_dir(outbox_dir)
        .into_iter()
        .flatten()
        .flatten()
    {
        let path = entry.path();
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| now.duration_since(t).is_ok_and(|age| age >= SWEEP_MIN_AGE));
        if path.is_dir()
            && old
            && !keep.contains(entry.file_name().as_os_str())
            && std::fs::remove_dir_all(&path).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

/// The size an image is shown at inline: its own, or scaled down to `INLINE_WIDTH`. An image that
/// cannot be decoded gets a default.
fn inline_size(data: &[u8]) -> (u32, u32) {
    let (w, h) = image::load_from_memory(data)
        .map(|i| (i.width(), i.height()))
        .unwrap_or((INLINE_WIDTH, 300));
    if w > INLINE_WIDTH {
        (INLINE_WIDTH, h * INLINE_WIDTH / w.max(1))
    } else {
        (w, h)
    }
}

/// The file name of image number `index` of an `Images` item: the number keeps the order.
fn image_file_name(index: usize, name: &str) -> String {
    format!("{index:03}-{name}")
}

/// The name of a file written by `write_images`, without its order number.
fn shown_name(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match name.split_once('-') {
        Some((n, rest)) if n.len() == 3 && n.bytes().all(|b| b.is_ascii_digit()) => rest.into(),
        _ => name,
    }
}

/// Copies images (name, bytes) into `dir`, in order, for an `Images` item; returns the first
/// file, which is the item's `payload_path`. The folder is removed again when a write fails.
pub(super) fn write_images(dir: &Path, images: &[(&str, &[u8])]) -> std::io::Result<PathBuf> {
    if images.is_empty() {
        return Err(std::io::Error::other("no images"));
    }
    let written = std::fs::create_dir_all(dir).and_then(|()| {
        images
            .iter()
            .enumerate()
            .map(|(i, (name, data))| {
                // Keep only the file name: it is shown in the row and used as the upload name.
                let name = Path::new(name)
                    .file_name()
                    .map_or_else(|| "image".into(), |n| n.to_string_lossy().into_owned());
                let path = dir.join(image_file_name(i, &name));
                std::fs::write(&path, data).map(|()| path)
            })
            .collect::<std::io::Result<Vec<_>>>()
    });
    match written {
        Ok(files) => Ok(files[0].clone()),
        Err(err) => {
            let _ = std::fs::remove_dir_all(dir);
            Err(err)
        }
    }
}

/// The image files of an `Images` item, in the order they were attached.
fn image_files(item: &OutboxItem) -> Vec<PathBuf> {
    let Some(dir) = item
        .payload_path
        .as_deref()
        .and_then(|p| Path::new(p).parent())
    else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    files
}

/// The message of an `Images` item: the typed text's HTML with every image, in order, where its
/// placeholder is (docs/designs/composer-inline-images.md); images without one follow the text.
fn images_message_html(text_html: &str, uploaded: &[(String, u32, u32)]) -> String {
    let images: Vec<String> = uploaded
        .iter()
        .map(|(id, w, h)| teams_proto::ams::image_html(id, *w, *h))
        .collect();
    inline_images::fill_placeholders(text_html, &images)
}

impl Engine {
    /// Stores a message in the outbox and shows it as a pending row. `flush_outbox` sends it (now,
    /// or on the next reconnect).
    pub(super) fn enqueue(&self, item: OutboxItem) -> anyhow::Result<()> {
        self.store.lock().unwrap().enqueue(&item)?;
        // Sending is me being here: a hand-set Be right back or Appear away goes back to
        // automatic, alongside the send.
        super::status_back::note(teams_proto::status_back::Action::SendMessage);
        {
            // Our own message always scrolls into view; a window anchored on an older message of
            // its chat goes back to the newest rows for it.
            let mut v = self.view.lock().unwrap();
            if !v.window.is_anchored() {
                v.at_bottom = true;
            } else if v.current.as_deref() == Some(item.conversation_id.as_str()) {
                v.back_to_newest();
            }
        }
        self.mark(|d| {
            d.messages = true;
            d.scroll = true;
        });
        Ok(())
    }

    pub(super) fn new_outbox_item(
        &self,
        target: String,
        kind: OutboxKind,
        html: String,
        subject: Option<String>,
        reply_to: Option<String>,
        payload_path: Option<String>,
    ) -> OutboxItem {
        let now = now_ms();
        OutboxItem {
            client_message_id: next_client_message_id(&self.last_cmid, now),
            conversation_id: target,
            html,
            subject,
            reply_to,
            mentions: None,
            importance: String::new(),
            cards: None,
            kind,
            payload_path,
            created_ms: now,
            attempts: 0,
            state: OutboxState::Queued,
            last_error: None,
        }
    }

    /// Sends every queued item, oldest first. One run at a time; while disconnected nothing is
    /// attempted (the reconnect event calls this again). An item that had a network error waits
    /// out its backoff (`retry_delay`), and the later items of its chat with it, unless
    /// `reconcile` (start, reconnect).
    ///
    /// Teams posts a repeated client message id a second time (docs/protocol.md, Send), so an
    /// item a send of which may have reached Teams (`unsure`: the answer was lost, or the app
    /// died mid-send) is sent again only after its chat's newest history was read: an echo found
    /// there takes the item out of the outbox. When that read fails for a network reason the
    /// chat's items wait for the next run; when Teams refuses it, its unsure items are shown as
    /// failed (Retry or Delete) rather than risk a second copy. `reconcile` (start, reconnect)
    /// reads the chats of the other items too, and sends them whatever that read gives.
    pub(super) async fn flush_outbox(self: &Arc<Self>, reconcile: bool) {
        let _run = self.flush_lock.lock().await;
        self.sweep_payloads_once();
        if !self.connected.load(Ordering::Relaxed) {
            return;
        }
        let read = {
            let st = self.store.lock().unwrap();
            st.outbox_due()
                .and_then(|d| st.outbox_waits().map(|w| (d, w)))
        };
        let (due, waits) = match read {
            Ok(r) => r,
            Err(err) => {
                tracing::warn!(%err, "outbox read failed");
                return;
            }
        };
        let mut due = due_now(due, &waits, now_ms(), reconcile);
        if due.is_empty() {
            // Nothing, or only items waiting out a backoff.
            self.retry_later();
            return;
        }
        let reads = chats_to_read(&due, &waits, reconcile);
        let mut held = HashSet::new();
        for (chat, unsure) in &reads {
            match self.read_for_echoes(chat).await {
                Ok(()) => {
                    let _ = self.store.lock().unwrap().clear_unsure(chat);
                }
                Err(err) if !*unsure => tracing::warn!(%err, "history fetch failed"),
                Err(err) if err.is_transient() => {
                    tracing::info!(%err, "outbox: chat not read for echoes, its messages wait");
                    held.insert(chat.clone());
                }
                Err(err) => {
                    tracing::warn!(
                        %err,
                        "outbox: chat refused for an echo check, messages that may be sent are shown failed"
                    );
                    let why = format!("Couldn't check whether it was already sent: {err}");
                    let st = self.store.lock().unwrap();
                    for it in &due {
                        if split_target(&it.conversation_id).0 == chat
                            && waits.get(&it.client_message_id).is_some_and(|w| w.unsure)
                        {
                            let _ = st.mark_failed(&it.client_message_id, &why);
                        }
                    }
                }
            }
        }
        if !reads.is_empty() {
            // The echoes found took their items out of the outbox; a refused read failed some.
            let queued = self
                .store
                .lock()
                .unwrap()
                .outbox_waits()
                .unwrap_or_default();
            due.retain(|it| queued.contains_key(&it.client_message_id));
        }
        due.retain(|it| !held.contains(split_target(&it.conversation_id).0));
        let e = self.clone();
        flush_in_order(due, move |item| {
            let e = e.clone();
            let tries = waits
                .get(&item.client_message_id)
                .map_or(0, |w| w.offline_tries);
            async move { e.send_item(item, tries).await }
        })
        .await;
        // Whatever is still queued (a network error, a backoff, a chat not read) goes later.
        self.retry_later();
    }

    /// Reads the newest page of `chat` into the store; an echo of mine in it takes its item out of
    /// the outbox (`store_messages`).
    async fn read_for_echoes(self: &Arc<Self>, chat: &str) -> teams_proto::Result<()> {
        let page = self.client.messages(chat, None, super::PAGE as u32).await?;
        self.store_newest_page(chat, &page.messages);
        self.mark(|d| d.messages = true);
        Ok(())
    }

    /// The first flush of a run deletes the copied files no outbox row points at
    /// ([`sweep_payloads`]); once per account folder per process, never in tests (the folder is
    /// the real one there).
    fn sweep_payloads_once(&self) {
        static SWEPT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
        if cfg!(test) {
            return;
        }
        let Some(dir) = super::cache::current_account_dir().map(|d| d.join("outbox")) else {
            return;
        };
        {
            let mut swept = SWEPT.lock().unwrap_or_else(|e| e.into_inner());
            if swept.contains(&dir) {
                return;
            }
            swept.push(dir.clone());
        }
        let kept = match self.store.lock().unwrap().outbox_payload_paths() {
            Ok(k) => k,
            Err(err) => {
                tracing::warn!(%err, "outbox: reading the payload paths failed, nothing swept");
                return;
            }
        };
        let removed = sweep_payloads(&dir, &kept, SystemTime::now());
        if removed > 0 {
            tracing::info!(removed, "outbox: deleted copied files no message waits for");
        }
    }

    /// While items are queued, looks every `RETRY_AFTER` whether one is due (its backoff is
    /// over) and flushes then, even if no reconnect event comes (for example only the chat
    /// service was unreachable, not the live connection). One watcher at a time; it ends when the
    /// queue is empty or the connection is gone (the reconnect flushes).
    fn retry_later(self: &Arc<Self>) {
        let queued = self
            .store
            .lock()
            .unwrap()
            .outbox_waits()
            .is_ok_and(|w| !w.is_empty());
        if !queued || self.retry_pending.swap(true, Ordering::SeqCst) {
            return;
        }
        let e = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(RETRY_AFTER).await;
                let waits = e.store.lock().unwrap().outbox_waits().unwrap_or_default();
                if waits.is_empty() || !e.connected.load(Ordering::Relaxed) {
                    e.retry_pending.store(false, Ordering::SeqCst);
                    return;
                }
                if waits.values().any(|w| w.next_try_ms <= now_ms()) {
                    e.retry_pending.store(false, Ordering::SeqCst);
                    // An item that may be on the server already is marked: its chat is read first.
                    e.flush_outbox(false).await;
                    return;
                }
            }
        });
    }

    /// Sends one item; `tries` is how many network errors in a row it had before.
    async fn send_item(self: &Arc<Self>, item: OutboxItem, tries: u32) -> Outcome {
        let cmid = item.client_message_id.clone();
        let _ = self.store.lock().unwrap().mark_sending(&cmid);
        self.mark(|d| d.messages = true);
        let (outcome, unsure, asked) = match self.deliver(&item).await {
            Ok(()) => (Outcome::Sent, false, None),
            Err(err) => {
                tracing::warn!(%err, "send failed");
                (Outcome::of(&err), may_have_posted(&err), err.retry_after())
            }
        };
        match &outcome {
            Outcome::Sent => self.sent(&item),
            Outcome::Offline => self.requeue_offline(&cmid, unsure, tries + 1, asked),
            Outcome::Rejected(why) => {
                let _ = self.store.lock().unwrap().mark_failed(&cmid, why);
            }
        }
        self.mark(|d| d.messages = true);
        outcome
    }

    /// Puts an item back after its `tries`th network error in a row: due again after
    /// `retry_delay`. After `MAX_OFFLINE_TRIES` it is shown as failed instead (Retry or Delete),
    /// so a message that never gets through does not wait, or hold its chat, forever.
    fn requeue_offline(&self, cmid: &str, unsure: bool, tries: u32, asked: Option<Duration>) {
        let wait = retry_delay(tries, asked);
        let next = now_ms().saturating_add(i64::try_from(wait.as_millis()).unwrap_or(i64::MAX));
        let st = self.store.lock().unwrap();
        match st.requeue(cmid, unsure, next) {
            Ok(n) if n >= MAX_OFFLINE_TRIES => {
                tracing::warn!(
                    tries = n,
                    "outbox: Teams still not reached, message shown failed"
                );
                let _ = st.mark_failed(cmid, &format!("Couldn't reach Teams ({n} tries)"));
            }
            Ok(n) => tracing::info!(
                tries = n,
                unsure,
                wait_s = wait.as_secs(),
                "outbox: network error, trying again later"
            ),
            Err(err) => tracing::warn!(%err, "outbox: re-queue failed"),
        }
    }

    /// Sends `html` as the text message of `item`: with its importance, mentions, quote reply
    /// and subject, the same client message id on every retry.
    async fn deliver_text(&self, item: &OutboxItem, html: &str) -> teams_proto::Result<()> {
        let cmid = &item.client_message_id;
        let target = &item.conversation_id;
        let subject = item.subject.as_deref();
        let mentions = || super::mentions::from_property(item.mentions.as_deref().unwrap_or(""));
        if !item.importance.is_empty() {
            // "Mark as important" or "Set delivery options" (Important, Urgent): sent with the
            // delivery property; mentions and a quote reply travel along.
            return self
                .client
                .send_outgoing_delivery_as(
                    target,
                    html,
                    &self.my_name,
                    subject,
                    &mentions(),
                    item.reply_to.as_deref(),
                    &delivery_of(&item.importance),
                    cmid,
                )
                .await;
        }
        if item.mentions.is_some() {
            // The mentions property makes the people named in the text get notified; a
            // quote reply carries its `qtdMsgs` next to it.
            return self
                .client
                .send_message_with_mentions_as(
                    target,
                    html,
                    &self.my_name,
                    subject,
                    &mentions(),
                    item.reply_to.as_deref(),
                    cmid,
                )
                .await;
        }
        match item.reply_to.as_deref() {
            // "Reply with quote": the property links the quote block to its original.
            Some(qtd) => {
                self.client
                    .send_quote_reply_as(target, html, &self.my_name, qtd, cmid)
                    .await
            }
            None => {
                self.client
                    .send_message_as(target, html, &self.my_name, subject, cmid)
                    .await
            }
        }
    }

    /// Posts one item to the server.
    async fn deliver(&self, item: &OutboxItem) -> teams_proto::Result<()> {
        let cmid = &item.client_message_id;
        let target = &item.conversation_id;
        let (chat, _) = split_target(target);
        let subject = item.subject.as_deref();
        match item.kind {
            OutboxKind::Text => self.deliver_text(item, &item.html).await,
            // A message with app cards from the composer's apps picker: the typed text is the
            // body, `properties.cards` holds the cards. Mentions, a quote reply and the
            // importance travel along; the same client message id on every retry.
            OutboxKind::Card => {
                let cards =
                    teams_proto::card_send::cards_from_json(item.cards.as_deref().unwrap_or(""));
                if cards.is_empty() {
                    // Nothing to attach and nothing a retry could fix.
                    return Err(teams_proto::Error::Protocol(
                        "outbox card message has no cards".into(),
                    ));
                }
                let mentions =
                    super::mentions::from_property(item.mentions.as_deref().unwrap_or(""));
                let delivery = delivery_of(&item.importance);
                self.client
                    .send_card_message_as(
                        target,
                        &item.html,
                        &cards,
                        &self.my_name,
                        subject,
                        &mentions,
                        item.reply_to.as_deref(),
                        &delivery,
                        cmid,
                    )
                    .await
            }
            OutboxKind::Image => {
                let (name, data) = read_payload(item)?;
                let (w, h) = inline_size(&data);
                let id = self.client.upload_image(chat, &name, data).await?;
                let html = teams_proto::ams::image_html(&id, w, h);
                self.client
                    .send_message_as(target, &html, &self.my_name, None, cmid)
                    .await
            }
            // The typed text and every attached image in ONE message: each image is uploaded,
            // then the text's HTML is sent followed by the images, in the order they were
            // attached. A failed upload fails the item (Retry sends it all again under the
            // same client message id).
            OutboxKind::Images => {
                let files = image_files(item);
                if files.is_empty() {
                    return Err(teams_proto::Error::Protocol(
                        "outbox image message has no images".into(),
                    ));
                }
                let mut uploaded = Vec::with_capacity(files.len());
                for path in &files {
                    let data = std::fs::read(path).map_err(|e| {
                        teams_proto::Error::Protocol(format!("cannot read {}: {e}", path.display()))
                    })?;
                    let (w, h) = inline_size(&data);
                    let id = self
                        .client
                        .upload_image(chat, &shown_name(path), data)
                        .await?;
                    uploaded.push((id, w, h));
                }
                self.deliver_text(item, &images_message_html(&item.html, &uploaded))
                    .await
            }
            OutboxKind::File => {
                let (name, data) = read_payload(item)?;
                self.ui.banner(format!("Uploading {name}…"));
                let sent = self
                    .client
                    .send_file_as(target, &name, data, &self.my_name, cmid)
                    .await
                    .map(|_| ());
                self.ui.banner(String::new());
                sent
            }
            // A voice message: the recording goes to the media service, then a message whose
            // audio card points at it (what Teams mobile sends).
            OutboxKind::Voice => {
                let (name, data) = read_payload(item)?;
                let duration_ms = teams_proto::cards::split_voice(&item.html)
                    .and_then(|(_, clips)| clips.first().map(|c| c.duration_ms))
                    .unwrap_or(0);
                let id = self.client.upload_voice(chat, &name, data).await?;
                // A reply: the quote block the item's html starts with, linked by `reply_to`.
                let quote =
                    item.reply_to
                        .as_deref()
                        .map(|qtd_msgs| teams_proto::voice::VoiceQuote {
                            html: leading_quote(&item.html),
                            qtd_msgs,
                        });
                self.client
                    .send_voice_as(target, &id, duration_ms, &self.my_name, cmid, quote)
                    .await
            }
            // A video clip: the MP4 goes to the media service, then a message with its video
            // tag. UNVERIFIED (docs/protocol.md, Video clips): a refusal leaves the row failed,
            // with Retry and Delete, and says so.
            OutboxKind::VideoClip => {
                let (name, data) = read_payload(item)?;
                let clip = teams_proto::video_clip::split_video(&item.html)
                    .and_then(|(_, clips)| clips.into_iter().next());
                let (duration_ms, size) =
                    clip.map_or((0, (0, 0)), |c| (c.duration_ms, (c.width, c.height)));
                let sent = async {
                    let id = self.client.upload_video_clip(chat, &name, data).await?;
                    self.client
                        .send_video_clip_as(target, &id, size, duration_ms, &self.my_name, cmid)
                        .await
                }
                .await;
                if let Err(err) = &sent
                    && matches!(Outcome::of(err), Outcome::Rejected(_))
                {
                    self.ui.info(
                        "The video clip couldn't be sent: Teams didn't accept it. Sending clips isn't confirmed to work yet."
                            .into(),
                    );
                }
                sent
            }
        }
    }

    /// Bookkeeping after the server accepted an item: it leaves the outbox, and its optimistic
    /// row stays until our own echo replaces it (or a refetch, if the echo never comes).
    fn sent(self: &Arc<Self>, item: &OutboxItem) {
        let cmid = item.client_message_id.clone();
        let (chat, _) = split_target(&item.conversation_id);
        let chat = chat.to_string();
        let echoed_already = {
            let st = self.store.lock().unwrap();
            let waiting = st
                .outbox_for(&item.conversation_id)
                .map(|v| v.iter().any(|i| i.client_message_id == cmid))
                .unwrap_or(false);
            let _ = st.remove(&cmid);
            let plain = render::plain_text(&render::parse_teams_html(&item.html))
                .replace(inline_images::PLACEHOLDER, "");
            let preview = match item.kind {
                OutboxKind::Text => format!("You: {plain}"),
                OutboxKind::Card if plain.trim().is_empty() => "You: 🗂 Card".to_owned(),
                OutboxKind::Card => format!("You: {plain}"),
                OutboxKind::Images if plain.trim().is_empty() => "You: 🖼 Image".to_owned(),
                OutboxKind::Images => format!("You: {plain}"),
                OutboxKind::Voice => "You: 🎤 Voice message".to_owned(),
                OutboxKind::VideoClip => "You: 🎬 Video clip".to_owned(),
                _ => format!("You: 📎 {}", payload_name(item)),
            };
            let _ = st.touch_conversation(&chat, now_ms(), &preview, false);
            !waiting
        };
        remove_payload(item);
        self.mark(|d| d.chats = true);
        if !echoed_already {
            let row = row_from_outbox(item, &self.me, &self.my_name);
            self.view.lock().unwrap().pending.push((cmid.clone(), row));
        }
        // Fallback in case the live echo never arrives. The chat is drawn again either way: the
        // echo and the server's answer race, and a list drawn between them can show the clock
        // copy under the sent one until something else redraws the chat.
        let e = self.clone();
        let target = item.conversation_id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(8)).await;
            let stale = e
                .view
                .lock()
                .unwrap()
                .pending
                .iter()
                .any(|(c, _)| *c == cmid);
            if stale {
                tracing::info!("outbox: no echo 8 s after the send, reading the chat");
                e.fetch_latest(&target).await;
                e.view.lock().unwrap().pending.retain(|(c, _)| *c != cmid);
            }
            e.mark(|d| d.messages = true);
        });
    }

    /// The outbox items of a chat, oldest first (tests of other modules).
    #[cfg(test)]
    pub(crate) fn outbox_items(&self, conv: &str) -> Vec<OutboxItem> {
        self.store
            .lock()
            .unwrap()
            .outbox_for(conv)
            .unwrap_or_default()
    }

    /// Failed row "Retry".
    pub(super) async fn retry_send(self: &Arc<Self>, row_id: &str) -> anyhow::Result<()> {
        let cmid = row_id.strip_prefix(PENDING_PREFIX).unwrap_or(row_id);
        self.store.lock().unwrap().retry(cmid)?;
        self.mark(|d| d.messages = true);
        self.flush_outbox(false).await;
        Ok(())
    }

    /// Failed row "Delete": forget the message (and its copied file), whichever chat or box the
    /// row is in.
    pub(super) fn discard_send(&self, row_id: &str) -> anyhow::Result<()> {
        let cmid = row_id.strip_prefix(PENDING_PREFIX).unwrap_or(row_id);
        forget_outbox_item(&self.store.lock().unwrap(), cmid)?;
        self.mark(|d| d.messages = true);
        Ok(())
    }
}

fn read_payload(item: &OutboxItem) -> teams_proto::Result<(String, Vec<u8>)> {
    let path = item
        .payload_path
        .as_deref()
        .ok_or_else(|| teams_proto::Error::Protocol("outbox item has no file".into()))?;
    let data = std::fs::read(path)
        .map_err(|e| teams_proto::Error::Protocol(format!("cannot read {path}: {e}")))?;
    Ok((payload_name(item), data))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn a_queued_importance_is_sent_as_its_delivery_option() {
        use teams_proto::delivery::{Delivery, outgoing_delivery_body};
        assert_eq!(delivery_of(""), Delivery::Standard);
        assert_eq!(delivery_of("high"), Delivery::Important);
        assert_eq!(delivery_of("urgent"), Delivery::Urgent);
        let body = |d: &Delivery| outgoing_delivery_body("<p>x</p>", "Me", "1", None, &[], None, d);
        assert_eq!(
            body(&delivery_of("urgent"))["properties"]["importance"],
            "urgent"
        );
        assert_eq!(
            body(&delivery_of("high"))["properties"]["importance"],
            "high"
        );
        assert!(body(&delivery_of(""))["properties"]["importance"].is_null());
    }

    fn item(id: &str, kind: OutboxKind) -> OutboxItem {
        OutboxItem {
            client_message_id: id.into(),
            conversation_id: "19:c@thread.v2".into(),
            html: format!("<p>{id}</p>"),
            subject: None,
            reply_to: None,
            mentions: None,
            importance: String::new(),
            cards: None,
            kind,
            payload_path: None,
            created_ms: 100,
            attempts: 0,
            state: OutboxState::Queued,
            last_error: None,
        }
    }

    /// Runs `flush_in_order` with scripted outcomes; returns the order items were attempted in
    /// and the outcomes reported.
    async fn run(
        ids: &[&str],
        script: impl Fn(&str) -> Outcome,
    ) -> (Vec<String>, Vec<(String, Outcome)>) {
        let attempted = Mutex::new(Vec::new());
        let items = ids.iter().map(|i| item(i, OutboxKind::Text)).collect();
        let done = flush_in_order(items, |it| {
            attempted.lock().unwrap().push(it.client_message_id.clone());
            let o = script(&it.client_message_id);
            async move { o }
        })
        .await;
        (attempted.into_inner().unwrap(), done)
    }

    #[tokio::test]
    async fn flush_sends_everything_in_queue_order() {
        let (attempted, done) = run(&["1", "2", "3"], |_| Outcome::Sent).await;
        assert_eq!(attempted, ["1", "2", "3"]);
        assert!(done.iter().all(|(_, o)| *o == Outcome::Sent));
    }

    #[test]
    fn a_quote_reply_keeps_its_qtd_msgs_through_the_outbox() {
        let qtd = teams_proto::chatsvc::quoted_messages_property("1731", "8:orgid:abc", 1731);
        let mut quoted = item("1", OutboxKind::Text);
        quoted.reply_to = Some(qtd.clone());
        let st = store::Store::open_in_memory().unwrap();
        st.enqueue(&quoted).unwrap();
        st.enqueue(&item("2", OutboxKind::Text)).unwrap();
        let due = st.outbox_due().unwrap();
        assert_eq!(due[0].reply_to.as_deref(), Some(qtd.as_str()));
        assert_eq!(due[1].reply_to, None);
        // The optimistic row shows the quote block that is in the html.
        let row = row_from_outbox(&due[0], "8:me", "Me");
        assert_eq!(row.content_html, quoted.html);
    }

    #[tokio::test]
    async fn a_network_error_holds_back_the_rest_of_its_chat_only() {
        let mut items = Vec::new();
        for (id, target) in [
            ("1", "19:a@thread.v2"),
            ("2", "19:b@thread.v2"),
            ("3", "19:a@thread.v2;messageid=7"),
            ("4", "19:b@thread.v2"),
        ] {
            let mut it = item(id, OutboxKind::Text);
            it.conversation_id = target.into();
            items.push(it);
        }
        let attempted = Mutex::new(Vec::new());
        let done = flush_in_order(items, |it| {
            attempted.lock().unwrap().push(it.client_message_id.clone());
            let o = if it.client_message_id == "1" {
                Outcome::Offline
            } else {
                Outcome::Sent
            };
            async move { o }
        })
        .await;
        assert_eq!(
            attempted.into_inner().unwrap(),
            ["1", "2", "4"],
            "3 (a thread reply in chat a) waits behind 1, chat b goes on"
        );
        assert_eq!(done[0], ("1".to_string(), Outcome::Offline));
    }

    #[test]
    fn network_errors_back_off_and_honour_retry_after() {
        let secs = |t, a: Option<u64>| retry_delay(t, a.map(Duration::from_secs)).as_secs();
        let first: Vec<u64> = (1..=7).map(|t| secs(t, None)).collect();
        assert_eq!(first, [30, 60, 120, 240, 480, 600, 600]);
        assert_eq!(secs(100, None), 600, "capped, no overflow");
        assert_eq!(secs(1, Some(5)), 30, "a shorter wait asked: the backoff");
        assert_eq!(secs(1, Some(900)), 900, "a longer wait asked: that wait");
        assert_eq!(secs(1, Some(86_400)), 3600, "at most an hour");
        let total: u64 = (1..MAX_OFFLINE_TRIES).map(|t| secs(t, None)).sum();
        assert!(
            (30 * 60..=40 * 60).contains(&total),
            "about 35 minutes before it shows as failed: {total}"
        );
    }

    #[test]
    fn a_chat_waits_behind_its_item_in_backoff_and_other_chats_go_on() {
        let mut items = Vec::new();
        for (id, chat) in [("1", "a"), ("2", "b"), ("3", "a"), ("4", "b")] {
            let mut it = item(id, OutboxKind::Text);
            it.conversation_id = format!("19:{chat}@thread.v2");
            items.push(it);
        }
        let waits = HashMap::from([(
            "1".to_string(),
            OutboxWait {
                next_try_ms: 2000,
                ..OutboxWait::default()
            },
        )]);
        let ids = |v: Vec<OutboxItem>| {
            v.into_iter()
                .map(|i| i.client_message_id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(due_now(items.clone(), &waits, 1000, false)), ["2", "4"]);
        assert_eq!(
            ids(due_now(items.clone(), &waits, 2000, false)),
            ["1", "2", "3", "4"],
            "its time came"
        );
        assert_eq!(
            ids(due_now(items, &waits, 1000, true)),
            ["1", "2", "3", "4"],
            "a reconnect tries at once"
        );
    }

    /// The bug: one item that always hit a network error stopped every queued message of every
    /// chat, every 30 s, for ever. Now it is shown as failed after `MAX_OFFLINE_TRIES`.
    #[tokio::test]
    async fn an_item_that_never_gets_through_is_failed_after_its_tries() {
        let e = engine();
        let mut it = item("95", OutboxKind::Text);
        it.conversation_id = "48:notes".into();
        {
            let st = e.store.lock().unwrap();
            st.enqueue(&it).unwrap();
            for _ in 1..MAX_OFFLINE_TRIES {
                st.mark_sending("95").unwrap();
                st.requeue("95", false, 0).unwrap();
            }
        }
        // The offline client cannot connect: the last try.
        e.flush_outbox(false).await;
        let failed = e.store.lock().unwrap().outbox_item("95").unwrap().unwrap();
        assert_eq!(failed.state, OutboxState::Failed);
        assert!(
            failed
                .last_error
                .as_deref()
                .is_some_and(|w| w.contains("Couldn't reach Teams")),
            "{:?}",
            failed.last_error
        );
        // Retry by hand: due at once, with its tries counted from zero.
        e.store.lock().unwrap().retry("95").unwrap();
        assert_eq!(
            e.store.lock().unwrap().outbox_waits().unwrap()["95"].offline_tries,
            0
        );
    }

    #[tokio::test]
    async fn an_item_in_backoff_is_not_sent_before_its_time_except_on_a_reconnect() {
        let e = engine();
        // An Image item without a file: an attempt fails it at once, so a failed row means "tried".
        let mut it = item("96", OutboxKind::Image);
        it.conversation_id = "48:notes".into();
        {
            let st = e.store.lock().unwrap();
            st.enqueue(&it).unwrap();
            st.mark_sending("96").unwrap();
            st.requeue("96", false, now_ms() + 3_600_000).unwrap();
        }
        e.flush_outbox(false).await;
        let state = |e: &Arc<Engine>| {
            let st = e.store.lock().unwrap();
            st.outbox_item("96").unwrap().unwrap().state
        };
        assert_eq!(state(&e), OutboxState::Queued, "waits out its backoff");
        e.flush_outbox(true).await;
        assert_eq!(state(&e), OutboxState::Failed, "tried on the reconnect");
    }

    #[tokio::test]
    async fn a_network_error_holds_back_the_later_items_of_its_chat() {
        let (attempted, done) = run(&["1", "2", "3", "4"], |id| {
            if id == "2" {
                Outcome::Offline
            } else {
                Outcome::Sent
            }
        })
        .await;
        assert_eq!(
            attempted,
            ["1", "2"],
            "3 and 4 keep their place in the queue"
        );
        assert_eq!(done[1], ("2".to_string(), Outcome::Offline));
    }

    #[tokio::test]
    async fn a_rejected_message_does_not_hold_back_the_next_ones() {
        let (attempted, done) = run(&["1", "2", "3"], |id| {
            if id == "1" {
                Outcome::Rejected("403".into())
            } else {
                Outcome::Sent
            }
        })
        .await;
        assert_eq!(attempted, ["1", "2", "3"]);
        assert_eq!(done[0].1, Outcome::Rejected("403".into()));
    }

    #[tokio::test]
    async fn an_empty_queue_does_nothing() {
        let (attempted, done) = run(&[], |_| Outcome::Sent).await;
        assert!(attempted.is_empty() && done.is_empty());
    }

    #[test]
    fn outcome_follows_whether_the_error_is_transient() {
        let status = |s| teams_proto::Error::status("send", s, "");
        assert_eq!(Outcome::of(&status(503)), Outcome::Offline);
        assert!(matches!(Outcome::of(&status(403)), Outcome::Rejected(m) if m.contains("403")));
    }

    #[test]
    fn only_errors_before_teams_could_take_the_message_count_as_not_sent() {
        let status = |s| teams_proto::Error::status("send", s, "");
        assert!(!may_have_posted(&status(429)), "throttled: nothing taken");
        assert!(!may_have_posted(&teams_proto::Error::NotReady));
        for s in [408, 425, 502, 503, 504] {
            assert!(
                may_have_posted(&status(s)),
                "{s}: the answer may have come after"
            );
        }
    }

    #[test]
    fn chats_with_an_item_that_may_be_sent_are_read_first() {
        let mut a1 = item("1", OutboxKind::Text);
        a1.conversation_id = "19:a@thread.v2".into();
        let mut a2 = item("2", OutboxKind::Text);
        a2.conversation_id = "19:a@thread.v2;messageid=9".into();
        let mut b = item("3", OutboxKind::Text);
        b.conversation_id = "19:b@thread.v2".into();
        let due = vec![a1, a2, b];
        let mut waits: HashMap<String, OutboxWait> = due
            .iter()
            .map(|i| (i.client_message_id.clone(), OutboxWait::default()))
            .collect();
        assert!(
            chats_to_read(&due, &waits, false).is_empty(),
            "nothing to check"
        );
        waits.insert(
            "2".into(),
            OutboxWait {
                unsure: true,
                ..OutboxWait::default()
            },
        );
        assert_eq!(
            chats_to_read(&due, &waits, false),
            BTreeMap::from([("19:a@thread.v2".to_string(), true)]),
            "a thread reply is checked in its chat"
        );
        assert_eq!(
            chats_to_read(&due, &waits, true),
            BTreeMap::from([
                ("19:a@thread.v2".to_string(), true),
                ("19:b@thread.v2".to_string(), false)
            ])
        );
    }

    /// The bug: an item whose earlier send timed out was sent again without a look for its echo,
    /// and Teams posted it twice. Now it waits while its chat cannot be read; other chats go on.
    #[tokio::test]
    async fn an_item_that_may_be_sent_waits_until_its_chat_is_read() {
        let e = engine();
        // Image items without a file: an attempt fails them at once, so a failed row means "tried".
        let mut maybe = item("90", OutboxKind::Image);
        maybe.conversation_id = "48:notes".into();
        let mut other = item("91", OutboxKind::Image);
        other.conversation_id = "19:x@thread.v2".into();
        {
            let st = e.store.lock().unwrap();
            st.enqueue(&maybe).unwrap();
            st.enqueue(&other).unwrap();
            st.mark_sending("90").unwrap();
            st.requeue("90", true, 0).unwrap();
        }
        // The offline client cannot read 48:notes (a network error).
        e.flush_outbox(false).await;
        let st = e.store.lock().unwrap();
        let held = st.outbox_item("90").unwrap().unwrap();
        assert_eq!(held.state, OutboxState::Queued, "not sent again unchecked");
        assert!(st.outbox_waits().unwrap()["90"].unsure);
        assert_eq!(
            st.outbox_item("91").unwrap().unwrap().state,
            OutboxState::Failed,
            "the other chat's item was tried"
        );
    }

    #[test]
    fn client_message_ids_never_repeat_or_go_backwards() {
        let last = AtomicI64::new(0);
        let a: i64 = next_client_message_id(&last, 1000).parse().unwrap();
        let b: i64 = next_client_message_id(&last, 1000).parse().unwrap();
        let c: i64 = next_client_message_id(&last, 999).parse().unwrap();
        let d: i64 = next_client_message_id(&last, 5000).parse().unwrap();
        assert_eq!((a, b, c, d), (1000, 1001, 1002, 5000));
    }

    /// The server's copy of a message of mine, with the client message id the outbox sent.
    fn echo_of(it: &OutboxItem, id: &str) -> MessageRow {
        let mut row = row_from_outbox(it, "8:me", "Me");
        row.id = id.into();
        row
    }

    #[test]
    fn a_stored_echo_hides_the_clock_copy_of_its_message_only() {
        let sent = item("77", OutboxKind::Text);
        let waiting = item("78", OutboxKind::Text);
        let stored = vec![echo_of(&sent, "1001")];
        let extra = vec![
            row_from_outbox(&sent, "8:me", "Me"),
            row_from_outbox(&waiting, "8:me", "Me"),
        ];
        let (kept, dropped) = without_sent_copies(&stored, extra, "8:me");
        assert_eq!(
            kept.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["pending-78"]
        );
        assert_eq!(dropped, ["77"]);
    }

    #[test]
    fn someone_elses_message_with_the_same_client_id_hides_nothing() {
        let mine = item("77", OutboxKind::Text);
        let mut theirs = echo_of(&mine, "1001");
        theirs.sender_mri = "8:other".into();
        let extra = vec![row_from_outbox(&mine, "8:me", "Me")];
        let (kept, dropped) = without_sent_copies(&[theirs], extra, "8:me");
        assert_eq!(kept.len(), 1);
        assert!(dropped.is_empty());
    }

    #[test]
    fn the_quote_in_front_of_a_voice_card_is_found_and_nothing_else_is() {
        let quote = render::reply_quote_html("9", "8:a", "A", 5, "hi");
        let card = "<p><b>🎤 Voice message · 0:09</b></p>";
        assert_eq!(leading_quote(&format!("{quote}{card}")), quote);
        assert_eq!(leading_quote(card), "");
        assert_eq!(leading_quote("<blockquote>never closed"), "");
    }

    #[test]
    fn optimistic_row_carries_the_target_subject_and_pending_id() {
        let mut it = item("77", OutboxKind::Text);
        it.conversation_id = "19:c@thread.tacv2;messageid=55".into();
        it.subject = Some("Hello".into());
        let row = row_from_outbox(&it, "8:me", "Me");
        assert_eq!(row.id, "pending-77");
        assert_eq!(row.conversation_id, "19:c@thread.tacv2");
        assert_eq!(row.parent_id.as_deref(), Some("55"));
        assert_eq!(row.client_message_id.as_deref(), Some("77"));
        assert_eq!(row.sender_mri, "8:me");
        assert!(row.reactions_json.contains("Hello"));
        assert_eq!(row.compose_ms, 100);

        let plain = row_from_outbox(&item("78", OutboxKind::Text), "8:me", "Me");
        assert_eq!(plain.parent_id, None);
        assert!(plain.reactions_json.contains("null"));
    }

    #[test]
    fn file_rows_show_the_file_name() {
        let mut it = item("9", OutboxKind::File);
        it.payload_path = Some("/cache/outbox/9/report.pdf".into());
        let row = row_from_outbox(&it, "8:me", "Me");
        assert!(
            row.content_html.contains("report.pdf"),
            "{}",
            row.content_html
        );
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbaImage::from_pixel(w, h, image::Rgba([1, 2, 3, 255]))
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn inline_images_are_clamped_to_400_wide() {
        assert_eq!(inline_size(&png(800, 200)), (400, 100));
        assert_eq!(
            inline_size(&png(40, 20)),
            (40, 20),
            "small ones stay as they are"
        );
        assert_eq!(inline_size(&[1, 2, 3]), (400, 300), "unreadable: a default");
    }

    #[test]
    fn one_message_holds_the_text_then_every_image_in_order() {
        let uploaded = vec![
            ("0-weu-d1-first".to_string(), 400, 100),
            ("0-weu-d1-second".to_string(), 40, 20),
        ];
        let html = images_message_html("<p>look at these</p>", &uploaded);
        let at = |needle: &str| {
            html.find(needle)
                .unwrap_or_else(|| panic!("{needle} in {html}"))
        };
        assert!(html.starts_with("<p>look at these</p>"), "{html}");
        assert!(at("look at these") < at("0-weu-d1-first"));
        assert!(at("0-weu-d1-first") < at("0-weu-d1-second"));
        assert!(html.contains(r#"width="400" height="100""#), "{html}");
        assert_eq!(html.matches("AMSImage").count(), 2);
        // Without text it is just the images.
        let only = images_message_html("", &uploaded);
        assert!(only.starts_with("<p><img"), "{only}");
        assert_eq!(
            html,
            format!(
                "<p>look at these</p>{}{}",
                teams_proto::ams::image_html("0-weu-d1-first", 400, 100),
                teams_proto::ams::image_html("0-weu-d1-second", 40, 20)
            )
        );
    }

    #[test]
    fn images_are_written_and_read_back_in_the_order_they_were_attached() {
        let dir = tempfile::tempdir().unwrap();
        let item_dir = dir.path().join("outbox").join("77");
        // More than ten, so a plain "1, 10, 2" name sort would show.
        let names: Vec<String> = (0..12).map(|i| format!("p{}.png", 11 - i)).collect();
        let images: Vec<(&str, &[u8])> =
            names.iter().map(|n| (n.as_str(), &[1u8, 2][..])).collect();
        let first = write_images(&item_dir, &images).unwrap();
        assert_eq!(first, item_dir.join("000-p11.png"));
        let mut it = item("77", OutboxKind::Images);
        it.payload_path = Some(first.to_string_lossy().into_owned());
        let back: Vec<String> = image_files(&it).iter().map(|p| shown_name(p)).collect();
        assert_eq!(back, names, "same order, order numbers hidden");
        // The folder is one IronTeams owns, so it is deleted with the item.
        assert_eq!(
            owned_payload_dir(it.payload_path.as_deref().unwrap()),
            Some(item_dir.as_path())
        );
        remove_payload(&it);
        assert!(!item_dir.exists());
    }

    #[test]
    fn an_image_name_cannot_leave_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let item_dir = dir.path().join("outbox").join("5");
        let first = write_images(&item_dir, &[("../../evil.png", &[1][..])]).unwrap();
        assert_eq!(first, item_dir.join("000-evil.png"));
        assert!(!dir.path().join("evil.png").exists());
    }

    #[test]
    fn a_failed_image_write_leaves_no_folder_behind() {
        let dir = tempfile::tempdir().unwrap();
        // The folder cannot be made: its parent is a file.
        let blocker = dir.path().join("outbox");
        std::fs::write(&blocker, b"x").unwrap();
        assert!(write_images(&blocker.join("9"), &[("a.png", &[1][..])]).is_err());
        assert!(
            write_images(&dir.path().join("empty"), &[]).is_err(),
            "no images, no item"
        );
        assert!(!dir.path().join("empty").exists());
    }

    #[test]
    fn the_pending_row_of_an_images_message_shows_the_text_and_each_image() {
        let dir = tempfile::tempdir().unwrap();
        let item_dir = dir.path().join("outbox").join("31");
        let first = write_images(&item_dir, &[("a.png", &[1][..]), ("b.png", &[2][..])]).unwrap();
        let mut it = item("31", OutboxKind::Images);
        it.html = "<p>holiday</p>".into();
        it.payload_path = Some(first.to_string_lossy().into_owned());
        let row = row_from_outbox(&it, "8:me", "Me");
        let html = &row.content_html;
        assert!(html.starts_with("<p>holiday</p>"), "{html}");
        let (a, b) = (html.find("a.png").unwrap(), html.find("b.png").unwrap());
        assert!(a < b, "{html}");
        assert!(
            !html.contains("000-"),
            "the order number is not shown: {html}"
        );
    }

    /// Chips for the open chat, added the way a paste or a drop adds them.
    async fn chips(e: &Arc<Engine>, names: &[&str]) {
        for n in names {
            e.add_attachment((*n).into(), png(10, 10)).await.unwrap();
        }
    }

    fn chip_names(e: &Engine) -> Vec<String> {
        let v = e.view.lock().unwrap();
        v.attachments
            .get("48:notes")
            .map(|l| l.iter().map(|a| a.name.clone()).collect())
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn images_are_carried_into_the_text_message_instead_of_queued_one_by_one() {
        let e = engine();
        chips(&e, &["a.png", "b.png", "c.png"]).await;
        let carried = e.queue_attachments(None, true).unwrap();
        let names: Vec<_> = carried.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["a.png", "b.png", "c.png"]);
        assert!(outbox(&e).is_empty(), "no message of their own");
        assert!(chip_names(&e).is_empty(), "taken off the chips");
    }

    #[tokio::test]
    async fn carried_images_come_back_as_chips_in_front_when_the_message_fails() {
        let e = engine();
        chips(&e, &["a.png", "b.png"]).await;
        let carried = e.queue_attachments(None, true).unwrap();
        chips(&e, &["late.png"]).await;
        e.restore_attachments("48:notes", carried);
        assert_eq!(chip_names(&e), ["a.png", "b.png", "late.png"]);
    }

    #[test]
    fn images_placed_between_lines_are_sent_between_them() {
        let m = inline_images::marker;
        let draft = format!("first\n{}\nsecond\n{}", m(3), m(1));
        let (body, slots) = inline_images::to_placeholders(&draft);
        assert_eq!(slots, [3, 1]);
        let uploaded = vec![("0-a".to_string(), 10, 10), ("0-b".to_string(), 20, 20)];
        let html = images_message_html(&render::markdown_to_composer_html(&body), &uploaded);
        assert_eq!(
            html,
            format!(
                "<p>first</p>{}<p>second</p>{}",
                teams_proto::ams::image_html("0-a", 10, 10),
                teams_proto::ams::image_html("0-b", 20, 20)
            ),
            "text, image, text, image"
        );
    }

    /// The report: a link, two lines, the picture, more text. The sent HTML has the picture
    /// there (so Teams draws it there); and IronTeams, reading that HTML back, places it there.
    #[test]
    fn a_picture_after_a_link_and_two_lines_is_sent_and_read_back_in_its_place() {
        let m = inline_images::marker;
        let draft = format!("https://a.example/x\none\ntwo\n{}\nafter", m(0));
        let (body, _) = inline_images::to_placeholders(&draft);
        let uploaded = vec![("0-a".to_string(), 10, 10)];
        let html = images_message_html(&render::markdown_to_composer_html(&body), &uploaded);
        let at = |needle: &str| {
            html.find(needle)
                .unwrap_or_else(|| panic!("{needle} in {html}"))
        };
        assert!(at("two") < at("<img"), "{html}");
        assert!(at("<img") < at("after"), "{html}");
        let shown = crate::markdown::render_blocks(&render::parse_teams_html(&html));
        let kinds: Vec<&str> = shown
            .segments
            .iter()
            .map(|s| match s {
                crate::markdown::Segment::Text { .. } => "text",
                crate::markdown::Segment::Code(_) => "code",
                crate::markdown::Segment::Images(_) => "pictures",
                crate::markdown::Segment::Table(_) => "table",
            })
            .collect();
        assert_eq!(kinds, ["text", "pictures", "text"], "{html}");
    }

    #[tokio::test]
    async fn images_in_the_text_have_slots_and_images_without_a_line_are_forgotten() {
        let e = engine();
        chips(&e, &["a.png", "b.png"]).await;
        let slots = e.inline_slots("48:notes");
        assert_eq!(slots.len(), 2, "both images are in the text, not chips");
        assert_ne!(slots[0], slots[1]);
        let m = inline_images::marker;
        // The user removed b's line; a line of an image that is not there is dropped.
        let text = format!("hi\n{}\n{}\n", m(slots[0]), m(inline_images::SLOTS - 1));
        let sent = e.settle_inline_images("48:notes", &text, false);
        assert_eq!(sent, format!("hi\n{}", m(slots[0])));
        assert_eq!(chip_names(&e), ["a.png"]);
        // An edit of a sent message takes no images: their lines go, the images stay.
        let edit = e.settle_inline_images("48:notes", &format!("x\n{}", m(slots[0])), true);
        assert_eq!(edit, "x");
        assert_eq!(chip_names(&e), ["a.png"]);
    }

    #[tokio::test]
    async fn text_and_images_between_its_lines_are_one_message_in_that_order() {
        let e = engine();
        e.connected.store(false, Ordering::Relaxed);
        chips(&e, &["one.png", "two.png"]).await;
        let slots = e.inline_slots("48:notes");
        let m = inline_images::marker;
        let draft = format!("first\n{}\nsecond\n{}\n", m(slots[0]), m(slots[1]));
        e.clone()
            .handle(crate::backend::Cmd::Send(draft, String::new()))
            .await;
        let q = outbox(&e);
        assert_eq!(q.len(), 1, "one message: {q:?}");
        let it = &q[0];
        assert_eq!(it.kind, OutboxKind::Images);
        let names: Vec<String> = image_files(it).iter().map(|p| shown_name(p)).collect();
        assert_eq!(names, ["one.png", "two.png"]);
        let row = row_from_outbox(it, "8:me", "Me").content_html;
        let at = |needle: &str| {
            row.find(needle)
                .unwrap_or_else(|| panic!("{needle} in {row}"))
        };
        assert!(at("first") < at("one.png"), "{row}");
        assert!(at("one.png") < at("second"), "{row}");
        assert!(at("second") < at("two.png"), "{row}");
        assert!(chip_names(&e).is_empty(), "taken off the composer");
        for it in &q {
            remove_payload(it);
        }
    }

    /// A copied file in `<dir>/outbox/<id>/`, as `queue_attachment` writes it.
    fn payload(dir: &Path, id: &str, name: &str) -> PathBuf {
        let item_dir = dir.join("outbox").join(id);
        std::fs::create_dir_all(&item_dir).unwrap();
        let path = item_dir.join(name);
        std::fs::write(&path, b"data").unwrap();
        path
    }

    #[test]
    fn forgetting_an_item_deletes_its_row_and_its_copied_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = payload(dir.path(), "41", "report.pdf");
        let mut it = item("41", OutboxKind::File);
        it.payload_path = Some(path.to_string_lossy().into_owned());
        let st = store::Store::open_in_memory().unwrap();
        st.enqueue(&it).unwrap();
        st.mark_failed("41", "403").unwrap();
        forget_outbox_item(&st, "41").unwrap();
        assert!(st.outbox_item("41").unwrap().is_none());
        assert!(!dir.path().join("outbox").join("41").exists());
        // An id with no row is no error, and touches nothing.
        forget_outbox_item(&st, "41").unwrap();
    }

    #[test]
    fn the_sweep_deletes_old_copies_without_a_row_only() {
        let dir = tempfile::tempdir().unwrap();
        let outbox = dir.path().join("outbox");
        let waiting = payload(dir.path(), "1", "a.png");
        payload(dir.path(), "2", "b.png");
        std::fs::write(outbox.join("note.txt"), b"x").unwrap();
        let kept = vec![waiting.to_string_lossy().into_owned()];
        let now = SystemTime::now();
        assert_eq!(
            sweep_payloads(&outbox, &kept, now),
            0,
            "just written: it may be a message being queued"
        );
        let later = now + SWEEP_MIN_AGE + Duration::from_secs(60);
        assert_eq!(sweep_payloads(&outbox, &kept, later), 1);
        assert!(waiting.exists(), "a waiting message keeps its file");
        assert!(!outbox.join("2").exists());
        assert!(outbox.join("note.txt").exists(), "only folders are swept");
        assert_eq!(sweep_payloads(&dir.path().join("none"), &kept, later), 0);
    }

    #[tokio::test]
    async fn delete_forgets_a_failed_message_of_another_chat_with_its_file() {
        let e = engine();
        let dir = tempfile::tempdir().unwrap();
        let path = payload(dir.path(), "52", "clip.mp4");
        let mut it = item("52", OutboxKind::File);
        it.conversation_id = "19:other@thread.v2".into();
        it.payload_path = Some(path.to_string_lossy().into_owned());
        e.store.lock().unwrap().enqueue(&it).unwrap();
        e.store.lock().unwrap().mark_failed("52", "403").unwrap();
        // The open chat is 48:notes; the row is in a pop-out of the other chat.
        e.discard_send("pending-52").unwrap();
        assert!(e.store.lock().unwrap().outbox_item("52").unwrap().is_none());
        assert!(!dir.path().join("outbox").join("52").exists());
    }

    #[test]
    fn only_folders_ironteams_copied_are_deleted() {
        assert_eq!(
            owned_payload_dir("/home/u/.cache/ironteams/outbox/123/a.png"),
            Some(Path::new("/home/u/.cache/ironteams/outbox/123"))
        );
        assert_eq!(owned_payload_dir("/home/u/Documents/a.png"), None);
        assert_eq!(owned_payload_dir("a.png"), None);
    }

    /// An engine on an in-memory store with a client that cannot reach any server.
    fn engine() -> Arc<Engine> {
        i_slint_backend_testing::init_no_event_loop();
        let window = crate::AppWindow::new().unwrap();
        let ui = crate::ui_api::UiHandle::new(slint::ComponentHandle::as_weak(&window));
        let store = store::Store::open_in_memory().unwrap();
        store
            .upsert_conversation(&store::ConversationRow {
                id: "48:notes".into(),
                kind: store::ConvKind::Notes,
                title: "Notes".into(),
                team_id: None,
                team_name: None,
                last_activity_ms: 1,
                last_preview: String::new(),
                unread: false,
                favorite: false,
                read_horizon_ms: 0,
            })
            .unwrap();
        let client = teams_proto::Client::offline("test").unwrap();
        let e = Engine::new(
            client,
            store,
            session::Config::default(),
            ui,
            "8:me".into(),
            "Me".into(),
        );
        e.view.lock().unwrap().current = Some("48:notes".into());
        e
    }

    fn outbox(e: &Engine) -> Vec<OutboxItem> {
        e.store.lock().unwrap().outbox_for("48:notes").unwrap()
    }

    #[tokio::test]
    async fn sends_wait_in_the_outbox_while_disconnected_and_keep_their_order() {
        let e = engine();
        e.connected.store(false, Ordering::Relaxed);
        for text in ["one", "two", "three"] {
            e.clone()
                .handle(crate::backend::Cmd::Send(text.into(), String::new()))
                .await;
        }
        let q = outbox(&e);
        assert_eq!(q.len(), 3, "all three are stored, none sent");
        assert!(
            q.iter()
                .all(|i| i.state == OutboxState::Queued && i.attempts == 0)
        );
        let texts: Vec<_> = q.iter().map(|i| i.html.clone()).collect();
        assert!(texts[0].contains("one") && texts[1].contains("two") && texts[2].contains("three"));
        let ids: Vec<_> = q
            .iter()
            .map(|i| i.client_message_id.parse::<i64>().unwrap())
            .collect();
        assert!(
            ids.windows(2).all(|w| w[0] < w[1]),
            "unique, increasing ids: {ids:?}"
        );
        assert_eq!(e.store.lock().unwrap().outbox_due().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn a_quick_reply_goes_to_its_own_chat_and_not_to_the_open_one() {
        let e = engine();
        e.connected.store(false, Ordering::Relaxed);
        e.clone()
            .handle(crate::backend::Cmd::QuickReply(
                "19:other@thread.v2".into(),
                "  on my way  ".into(),
            ))
            .await;
        let q = e
            .store
            .lock()
            .unwrap()
            .outbox_for("19:other@thread.v2")
            .unwrap();
        assert_eq!(q.len(), 1, "queued for the chat the notification was about");
        assert!(q[0].html.contains("on my way"), "{}", q[0].html);
        assert_eq!(q[0].state, OutboxState::Queued);
        assert!(outbox(&e).is_empty(), "nothing for the chat that is open");
    }

    #[tokio::test]
    async fn a_quick_reply_in_a_channel_stays_in_the_thread() {
        let e = engine();
        e.connected.store(false, Ordering::Relaxed);
        let target = "19:chan@thread.tacv2;messageid=1700";
        e.clone()
            .handle(crate::backend::Cmd::QuickReply(
                target.into(),
                "مرحبا".into(),
            ))
            .await;
        let q = e.store.lock().unwrap().outbox_for(target).unwrap();
        assert_eq!(q.len(), 1);
        assert!(q[0].html.contains("مرحبا"), "{}", q[0].html);
    }

    #[tokio::test]
    async fn a_blank_quick_reply_sends_nothing() {
        let e = engine();
        e.connected.store(false, Ordering::Relaxed);
        for text in ["", "   \n"] {
            e.clone()
                .handle(crate::backend::Cmd::QuickReply(
                    "19:other@thread.v2".into(),
                    text.into(),
                ))
                .await;
        }
        assert!(
            e.store
                .lock()
                .unwrap()
                .outbox_for("19:other@thread.v2")
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn an_unreachable_server_keeps_messages_queued_for_the_next_flush() {
        let e = engine();
        e.clone()
            .handle(crate::backend::Cmd::Send("hello".into(), String::new()))
            .await;
        let q = outbox(&e);
        assert_eq!(q.len(), 1);
        assert_eq!(
            q[0].state,
            OutboxState::Queued,
            "a network error is not a failure"
        );
        assert_eq!(q[0].attempts, 0);
    }

    /// The live echo came while the server's answer was still on its way: the sent copy is
    /// stored, and a clock copy of the same message waits in the pending rows and the outbox.
    /// The chat shows the message once, and nothing keeps waiting for it.
    #[tokio::test]
    async fn a_message_whose_echo_is_stored_is_drawn_once_and_stops_waiting() {
        let e = engine();
        let mut it = item("77", OutboxKind::Text);
        it.conversation_id = "48:notes".into();
        e.store
            .lock()
            .unwrap()
            .upsert_message(&echo_of(&it, "1001"))
            .unwrap();
        e.store.lock().unwrap().enqueue(&it).unwrap();
        e.view
            .lock()
            .unwrap()
            .pending
            .push(("77".into(), row_from_outbox(&it, "8:me", "Me")));
        e.mark(|d| d.messages = true);
        e.render_dirty();
        assert!(e.view.lock().unwrap().pending.is_empty());
        assert!(outbox(&e).is_empty());
    }

    #[tokio::test]
    async fn delete_forgets_a_failed_message_and_retry_requeues_it() {
        let e = engine();
        e.connected.store(false, Ordering::Relaxed);
        e.clone()
            .handle(crate::backend::Cmd::Send("x".into(), String::new()))
            .await;
        let id = outbox(&e)[0].client_message_id.clone();
        e.store.lock().unwrap().mark_failed(&id, "403").unwrap();
        assert!(e.store.lock().unwrap().outbox_due().unwrap().is_empty());

        e.clone()
            .handle(crate::backend::Cmd::RetrySend(format!("pending-{id}")))
            .await;
        assert_eq!(
            outbox(&e)[0].state,
            OutboxState::Queued,
            "retry queues it again"
        );

        e.clone()
            .handle(crate::backend::Cmd::DiscardSend(format!("pending-{id}")))
            .await;
        assert!(outbox(&e).is_empty());
    }

    fn card_item(id: &str) -> OutboxItem {
        let mut it = item(id, OutboxKind::Card);
        it.conversation_id = "48:notes".into();
        it.html = "<p>look</p>".into();
        it.cards = Some(teams_proto::card_send::cards_to_json(&[
            teams_proto::card_send::OutCard {
                app_id: "app-1".into(),
                app_name: "Contoso Tickets".into(),
                content_type: "application/vnd.microsoft.card.adaptive".into(),
                content: json!({"type": "AdaptiveCard", "body": []}),
            },
        ]));
        it
    }

    #[test]
    fn a_card_row_shows_the_text_and_a_line_for_each_card() {
        let row = row_from_outbox(&card_item("5"), "8:me", "Me");
        assert!(
            row.content_html.starts_with("<p>look</p>"),
            "{}",
            row.content_html
        );
        assert!(
            row.content_html.contains("Contoso Tickets card"),
            "{}",
            row.content_html
        );
        assert_eq!(row.id, "pending-5");
    }

    #[tokio::test]
    async fn a_card_message_waits_offline_and_keeps_its_cards_and_id() {
        let e = engine();
        let queued = card_item("77");
        e.store.lock().unwrap().enqueue(&queued).unwrap();
        e.flush_outbox(false).await;
        let q = outbox(&e);
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].kind, OutboxKind::Card);
        assert_eq!(q[0].cards, queued.cards);
        assert_eq!(q[0].client_message_id, "77", "a retry sends the same id");
        assert_eq!(
            q[0].state,
            OutboxState::Queued,
            "a network error is not a failure"
        );
    }

    #[tokio::test]
    async fn a_card_item_without_cards_is_rejected_not_retried_forever() {
        let e = engine();
        let mut broken = card_item("78");
        broken.cards = None;
        let err = e.deliver(&broken).await.unwrap_err();
        assert!(!err.is_transient());
        assert!(matches!(Outcome::of(&err), Outcome::Rejected(_)));
        broken.cards = Some("not json".into());
        assert!(e.deliver(&broken).await.is_err());
    }

    /// Live check against the real account, only in 48:notes, and the messages are deleted again:
    /// `cargo test -p IronTeams live_outbox -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "live: posts to 48:notes and deletes the messages afterwards"]
    async fn live_outbox_send_lands_in_notes_once() {
        let paths = session::Paths::new().unwrap();
        let cfg = paths.load_config().unwrap();
        let sess = session::stored_session(&cfg).unwrap().expect("signed in");
        let client = teams_proto::Client::resume(sess).await.unwrap();
        session::persist(&cfg, &client).await.unwrap();
        let me = cfg.self_mri.clone().expect("self mri in config");

        i_slint_backend_testing::init_no_event_loop();
        let window = crate::AppWindow::new().unwrap();
        let ui = crate::ui_api::UiHandle::new(slint::ComponentHandle::as_weak(&window));
        let e = Engine::new(
            client.clone(),
            store::Store::open_in_memory().unwrap(),
            cfg,
            ui,
            me,
            "ironteams live test".into(),
        );
        e.view.lock().unwrap().current = Some("48:notes".into());

        let text = format!("ironteams outbox live test {}", now_ms());
        e.clone()
            .handle(crate::backend::Cmd::Send(text.clone(), String::new()))
            .await;
        let (cmid, row) = e
            .view
            .lock()
            .unwrap()
            .pending
            .first()
            .cloned()
            .expect("sent");
        let left = e.store.lock().unwrap().outbox_for("48:notes").unwrap();
        // The app dies after the server took the message but before the outbox entry is
        // removed: on restart the same item is queued again and must not be posted twice.
        let mut again = e.new_outbox_item(
            "48:notes".into(),
            OutboxKind::Text,
            row.content_html.clone(),
            None,
            None,
            None,
        );
        again.client_message_id = cmid.clone();
        e.store.lock().unwrap().enqueue(&again).unwrap();
        e.view.lock().unwrap().pending.clear();
        e.flush_outbox(true).await;
        let after_restart = e.store.lock().unwrap().outbox_for("48:notes").unwrap();
        tokio::time::sleep(Duration::from_secs(2)).await;

        let page = client.messages("48:notes", None, 20).await.unwrap();
        let mine: Vec<_> = page
            .messages
            .iter()
            .filter(|m| m.client_message_id.as_deref() == Some(cmid.as_str()))
            .collect();
        println!(
            "outbox left: {}, after restart: {}, copies on server: {}",
            left.len(),
            after_restart.len(),
            mine.len()
        );
        for m in &mine {
            let _ = client.delete_message("48:notes", &m.id).await;
        }
        assert!(left.is_empty(), "the sent item left the outbox");
        assert!(
            after_restart.is_empty(),
            "the echo cleared the re-queued item"
        );
        assert_eq!(mine.len(), 1, "the message is on the server exactly once");
    }
}
