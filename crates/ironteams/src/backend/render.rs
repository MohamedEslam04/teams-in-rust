//! The render loop: rebuilds the visible view data from the store and pushes it to the UI.

use super::Engine;
use super::avatar_placeholder::{self, Verdict};
use super::avatar_refresh::Reason;
use super::msg_memo;
use super::outbox::{PENDING_PREFIX, row_from_outbox, without_sent_copies};
use super::outsider::{Outsider, classify, is_guest_upn, tagged};
use super::unread::{divider_index, open_at_divider, unread_after};
use super::util::*;
use crate::data::{
    ChatData, FileData, HeaderData, MsgData, Pixels, QuoteData, ReactData, Scroll, TeamChannel,
    TeamData, TileData, color_for, initials,
};
use crate::markdown::reaction_emoji;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use store::{ConvFilter, ConvKind, MessageRow, OutboxState, UserRow};
use teams_proto::mt::{AvatarAnswer, PictureValidators};

/// The biggest inline image that is downloaded.
const INLINE_MAX_BYTES: usize = 10 * 1024 * 1024;

/// What Teams writes as the author of a reply quote that was sent without one.
const QUOTE_NAME_PLACEHOLDER: &str = "Display Name";
/// How long the render loop waits after a mark, gathering the marks that follow it.
const RENDER_DEBOUNCE: Duration = Duration::from_millis(120);
/// Tries at one inline image, the first included, before the message keeps its fallback.
const INLINE_ATTEMPTS: u32 = 3;

/// The addresses of a message's attached files that are pictures drawn inline (the stored `f`
/// list of its properties), in order.
fn preview_files(props: &Value) -> Vec<String> {
    let text = |f: &Value, key: &str| {
        f.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    props
        .get("f")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let url = f.get("url")?.as_str()?;
            teams_proto::images::is_previewable_file(&text(f, "name"), &text(f, "type"), url)
                .then(|| url.to_string())
        })
        .fold(Vec::new(), |mut out, url| {
            if !out.contains(&url) {
                out.push(url);
            }
            out
        })
}

/// Whether a download failed because the answer is over the size cap.
fn is_too_large(err: &teams_proto::Error) -> bool {
    matches!(err, teams_proto::Error::Protocol(m) if m.starts_with(teams_proto::client::DOWNLOAD_TOO_LARGE))
}

/// Whether a failed download would fail the same way again: the URL is bad or gone, or the
/// answer is over the cap. Timeouts, server errors and sign-in problems may pass.
fn is_permanent(err: &teams_proto::Error) -> bool {
    match err {
        teams_proto::Error::Status { status, .. } => matches!(status, 400 | 404 | 410 | 413),
        teams_proto::Error::Protocol(m) => is_too_large(err) || m.starts_with("bad url"),
        _ => false,
    }
}

/// How long to wait before the next try, after the `failures`-th failure (30 s, then 60 s), or
/// `None` once the tries are used up.
fn retry_delay(failures: u32) -> Option<Duration> {
    (failures < INLINE_ATTEMPTS).then(|| Duration::from_secs(30 * 2u64.pow(failures - 1)))
}

/// A smaller rendition of a Giphy GIF, for one that is over the cap. Giphy serves the variants
/// beside the original (`giphy.gif`, `giphy-downsized.gif`, `200.gif`): `giphy-downsized.gif` is
/// held to a couple of MB, and `200.gif` (200 px high) is the step below it. `None` for any
/// other URL, and for a GIF that is already the smallest.
fn smaller_giphy_rendition(url: &str) -> Option<String> {
    let (path, query) = match url.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (url, None),
    };
    let (dir, file) = path.rsplit_once('/')?;
    let host = dir
        .split_once("://")?
        .1
        .split('/')
        .next()?
        .to_ascii_lowercase();
    if !(host.starts_with("media") && host.ends_with(".giphy.com")) {
        return None;
    }
    let smaller = match file.to_ascii_lowercase().as_str() {
        "giphy-downsized.gif" => "200.gif",
        "200.gif" | "giphy-preview.gif" => return None,
        f if f.ends_with(".gif") => "giphy-downsized.gif",
        _ => return None,
    };
    Some(match query {
        Some(q) => format!("{dir}/{smaller}?{q}"),
        None => format!("{dir}/{smaller}"),
    })
}

/// Per-row marks `build_msgs` needs from the chat view (the Activity preview passes none).
#[derive(Default)]
pub(super) struct MsgMarks<'a> {
    pub saved: Option<&'a HashSet<String>>,
    pub selected: &'a [String],
    pub failed: Option<&'a HashSet<String>>,
    /// Index (among the non-control rows) where the unread divider sits.
    pub divider: Option<usize>,
    /// The read receipts of my messages (see `receipt_marks`).
    pub receipt: &'a [super::people::ReceiptMark],
    /// A 1:1 chat: my messages carry their mark at the bubble's right edge.
    pub receipt_side: bool,
    /// Messages that arrived live a moment ago: the row fades in.
    pub fresh: Option<&'a HashMap<String, Instant>>,
    /// The rows (first and last index among the shown rows) whose pictures are decoded; the
    /// others keep their pictures' size without pixels (`picture_window`). `None`: every row.
    pub near: Option<(usize, usize)>,
}

impl Engine {
    /// Renders what was marked dirty, a short debounce after the mark, so a burst of marks
    /// makes one render. Between marks it sleeps: an idle app has no wakeups from here, except
    /// when a typing indicator runs out.
    pub(super) async fn render_loop(self: Arc<Self>) {
        let mut last_typing = (Vec::new(), Vec::new());
        loop {
            tokio::time::sleep(RENDER_DEBOUNCE).await;
            if super::visibility::render_paused(self.is_visible(), self.popout_is_open()) {
                self.hold_render();
                // `set_visible(true)` wakes the loop; marks wake it to count the badges again.
                self.render_wake.notified().await;
                continue;
            }
            self.release_held_render();
            self.render_dirty();
            // A cache-first start draws the saved chats while not yet connected.
            if !self.connected.load(std::sync::atomic::Ordering::Relaxed) {
                crate::start_timing::mark(crate::start_timing::Stage::CachedChatsPainted);
            }
            let (typing, lapse) = {
                let mut v = self.view.lock().unwrap();
                v.typing.expire(Instant::now());
                let names = v
                    .current
                    .as_ref()
                    .map(|c| v.typing.names(c))
                    .unwrap_or_default();
                ((names, v.typing.chats()), v.typing.next_lapse())
            };
            if typing != last_typing {
                self.ui.typing(typing.0.clone(), typing.1.clone());
                last_typing = typing;
            }
            // A mark made since the render left a permit: `notified` returns at once then.
            match lapse {
                Some(at) => {
                    tokio::select! {
                        _ = self.render_wake.notified() => {}
                        _ = tokio::time::sleep_until(at.into()) => {}
                    }
                }
                None => self.render_wake.notified().await,
            }
        }
    }

    /// The window is out of sight: draws nothing but the unread badges (the tray and the
    /// launcher show them) and keeps the other marks for when it is shown.
    fn hold_render(self: &Arc<Self>) {
        let d = std::mem::take(&mut *self.dirty.lock().unwrap());
        if d.chats || d.activity {
            self.render_badges();
        }
        self.held.lock().unwrap().merge(&d);
    }

    /// The window is in sight: the marks held back count again.
    fn release_held_render(&self) {
        let held = std::mem::take(&mut *self.held.lock().unwrap());
        if held.mask() != 0 {
            self.dirty.lock().unwrap().merge(&held);
        }
    }

    /// Rebuilds the parts of the UI that changed since the last call.
    pub(crate) fn render_dirty(self: &Arc<Self>) {
        let d = std::mem::take(&mut *self.dirty.lock().unwrap());
        if d.chats {
            self.render_chats();
            self.refresh_unreads();
        }
        if d.teams {
            self.render_teams();
        }
        if d.header {
            self.render_header();
        }
        if d.messages {
            self.render_messages(d.scroll);
        }
        if d.activity || d.chats || d.messages {
            self.render_activity(d.activity || d.chats, d.activity || d.messages);
        }
        // "Waiting on me": a sync, a read, a reaction, a reply or the activity feed can change it.
        if d.activity || d.chats || d.messages {
            self.render_waiting();
        }
        if d.messages {
            self.render_popout();
            self.render_split();
            self.render_call_chat();
        }
        // A second chat's header follows its photo and its person's presence too.
        if d.header || d.chats || d.messages {
            self.render_second_headers();
        }
    }

    /// A person's photo at the big size, for the profile card, the call window and the
    /// toasts. The lists draw theirs at [`AVATAR_LIST_PX`] (`avatar_deferred`).
    pub(super) fn avatar(self: &Arc<Self>, mri: &str) -> Option<Pixels> {
        self.avatar_lookup(mri, false, AVATAR_PX)
    }

    /// `avatar` for the chat list, the header and the messages, which are drawn again when a
    /// photo arrives: a stored photo is decoded on the blocking pool, not on an async worker in
    /// the middle of a render, and the views are marked once it is in the cache.
    fn avatar_deferred(self: &Arc<Self>, mri: &str) -> Option<Pixels> {
        self.avatar_lookup(mri, true, AVATAR_LIST_PX)
    }

    /// The photo decoded to `px`; the cache keeps one picture per person and size (`avatar_key`).
    fn avatar_lookup(self: &Arc<Self>, mri: &str, defer: bool, px: u32) -> Option<Pixels> {
        if mri.is_empty() || is_bot_mri(mri) {
            return None;
        }
        let key = avatar_key(mri, px);
        let mut cache = self.avatars.lock().unwrap();
        if let Some(p) = cache.get(&*key) {
            let hit = p.clone();
            drop(cache);
            // A picture that is drawn is asked about again now and then (`avatar_refresh`).
            self.revalidate_avatar(mri, Reason::Drawn, hit.is_some());
            return hit;
        }
        // Loading needs the runtime. A caller outside it (a test, or a UI callback) only reads
        // the cache, the photo at the other size included.
        if tokio::runtime::Handle::try_current().is_err() {
            let other = if px == AVATAR_PX {
                AVATAR_LIST_PX
            } else {
                AVATAR_PX
            };
            return cache.get(&*avatar_key(mri, other)).cloned().flatten();
        }
        // The empty entry also keeps the next lookups from starting the same work.
        cache.insert_pixels(key.into_owned(), None);
        drop(cache);
        // Stored avatar first, network second. A stored picture of the old 64-pixel size is
        // shown at once and read again at the sharp size.
        let stored = self
            .store
            .lock()
            .unwrap()
            .user(mri)
            .ok()
            .flatten()
            .and_then(|u| u.avatar);
        // Not in the statement above: `is_photo` takes the store's lock again.
        let stored = stored.filter(|bytes| self.is_photo(mri, bytes));
        if defer {
            let e = self.clone();
            let mri = mri.to_string();
            tokio::spawn(async move { e.load_avatar(mri, stored, px).await });
            return None;
        }
        let mut shown = None;
        if let Some(bytes) = stored {
            let decoded = decode_image(&bytes, px, px);
            self.avatars
                .lock()
                .unwrap()
                .insert_pixels(avatar_key(mri, px).into_owned(), decoded.clone());
            if !avatar_is_low_res(&bytes) {
                return decoded;
            }
            shown = decoded;
        }
        let e = self.clone();
        let mri = mri.to_string();
        tokio::spawn(async move { e.fetch_avatar(mri, px).await });
        shown
    }

    /// Decodes a stored photo on the blocking pool, then downloads the sharp one when none is
    /// stored or the stored one is of the old small size (in that order, so the sharp one wins).
    async fn load_avatar(self: Arc<Self>, mri: String, stored: Option<Vec<u8>>, size: u32) {
        if let Some(bytes) = stored {
            let low_res = avatar_is_low_res(&bytes);
            let px = decode_limited(move || decode_image(&bytes, size, size))
                .await
                .flatten();
            if px.is_some() {
                self.avatars
                    .lock()
                    .unwrap()
                    .insert_pixels(avatar_key(&mri, size).into_owned(), px);
                self.mark(|d| {
                    d.chats = true;
                    d.messages = true;
                    d.header = true;
                });
            }
            if !low_res {
                return;
            }
        }
        self.fetch_avatar(mri, size).await;
    }

    /// Downloads a person's photo into the cache and the store, and marks the views showing it.
    async fn fetch_avatar(self: Arc<Self>, mri: String, size: u32) {
        // The name is only sent by a personal account, as the Teams free web app does.
        let name = self
            .store
            .lock()
            .unwrap()
            .user(&mri)
            .ok()
            .flatten()
            .map(|u| u.display_name)
            .unwrap_or_default();
        let fetched = self
            .client
            .avatar_checked(&self.me, &mri, &name, &PictureValidators::default())
            .await
            .map(|a| match a {
                AvatarAnswer::Body { bytes, validators } => (bytes, validators),
                // Nothing was asked conditionally, so nothing is "not modified".
                AvatarAnswer::NotModified => (Vec::new(), PictureValidators::default()),
            });
        // A picture read just now counts as checked, and its validators go with the next check.
        match &fetched {
            Ok((_, validators)) => self.avatar_checks.lock().unwrap().read_now(
                &mri,
                validators.clone(),
                std::time::Instant::now(),
            ),
            Err(err) if !err.is_transient() => self.avatar_checks.lock().unwrap().read_now(
                &mri,
                PictureValidators::default(),
                std::time::Instant::now(),
            ),
            Err(_) => {}
        }
        let fetched = fetched.map(|(bytes, _)| bytes);
        // Not ready (before the first refresh of a cache-first start), a timeout, a dropped
        // connection: the empty entry of the lookup goes, so the next draw asks again instead of
        // the person showing initials for the whole run. A refusal (no photo: 404) keeps it.
        if let Err(err) = &fetched
            && err.is_transient()
        {
            let key = avatar_key(&mri, size);
            let mut cache = self.avatars.lock().unwrap();
            if matches!(cache.get(&*key), Some(None)) {
                cache.remove(&*key);
            }
        }
        if let Ok(bytes) = fetched
            && self.is_photo(&mri, &bytes)
            && let Some((px, bytes)) =
                decode_limited(move || decode_image(&bytes, size, size).map(|px| (px, bytes)))
                    .await
                    .flatten()
        {
            self.avatars
                .lock()
                .unwrap()
                .insert_pixels(avatar_key(&mri, size).into_owned(), Some(px));
            let st = self.store.lock().unwrap();
            let mut u = st.user(&mri).ok().flatten().unwrap_or(UserRow {
                mri: mri.clone(),
                display_name: String::new(),
                email: None,
                avatar: None,
                updated_ms: 0,
            });
            u.avatar = Some(bytes);
            let _ = st.upsert_user(&u);
            drop(st);
            self.mark(|d| {
                d.chats = true;
                d.messages = true;
                d.header = true;
            });
        }
    }

    /// False when `bytes` is the picture the service sends for people without a photo (see
    /// `avatar_placeholder`). Everyone found to have it shows initials: their cached picture and
    /// their stored one are dropped, and a placeholder learned now is saved for the next start.
    pub(crate) fn is_photo(self: &Arc<Self>, mri: &str, bytes: &[u8]) -> bool {
        let verdict = self.avatar_placeholders.lock().unwrap().observe(mri, bytes);
        let Verdict::Placeholder { clear, learned } = verdict else {
            return true;
        };
        let mut cache = self.avatars.lock().unwrap();
        for m in &clear {
            for size in [AVATAR_LIST_PX, AVATAR_PX] {
                cache.insert_pixels(avatar_key(m, size).into_owned(), None);
            }
        }
        drop(cache);
        let st = self.store.lock().unwrap();
        for m in &clear {
            let _ = st.clear_user_avatar(m);
        }
        if learned {
            let saved = self.avatar_placeholders.lock().unwrap().save();
            let _ = st.set_kv(avatar_placeholder::KV_KEY, &saved);
        }
        drop(st);
        self.mark(|d| {
            d.chats = true;
            d.messages = true;
            d.header = true;
        });
        false
    }

    /// Whether the avatar cache holds a decoded photo for `mri` (at the list size). A pending
    /// lookup's empty entry does not count.
    #[cfg(test)]
    pub(crate) fn test_avatar_cached(&self, mri: &str) -> bool {
        matches!(self.avatars.lock().unwrap().get(mri), Some(Some(_)))
    }

    /// Whether the avatar cache holds the empty entry of a lookup (in progress or failed) for
    /// `key` (`avatar_key` of the list size, or a team's `team_key`).
    #[cfg(test)]
    pub(crate) fn test_avatar_placeholder(&self, key: &str) -> bool {
        matches!(self.avatars.lock().unwrap().get(key), Some(None))
    }

    /// Tests: the chat list's lookup of a person's photo (`avatar_deferred`).
    #[cfg(test)]
    pub(crate) fn test_avatar_lookup(self: &Arc<Self>, mri: &str) {
        let _ = self.avatar_deferred(mri);
    }

    /// Puts a decoded photo in the avatar cache, as a finished lookup would.
    #[cfg(test)]
    pub(crate) fn test_set_avatar(&self, mri: &str, px: Pixels) {
        let mut cache = self.avatars.lock().unwrap();
        for size in [AVATAR_LIST_PX, AVATAR_PX] {
            cache.insert_pixels(avatar_key(mri, size).into_owned(), Some(px.clone()));
        }
    }

    /// Replaces the inline image cache with an empty one of `budget` bytes.
    #[cfg(test)]
    pub(crate) fn test_image_budget(&self, budget: usize) {
        *self.images.lock().unwrap() = super::byte_lru::ByteLru::new(budget);
    }

    /// How many decoded inline pictures were stored in the cache (one per decode).
    #[cfg(test)]
    pub(crate) fn test_images_decoded(&self) -> u64 {
        self.images.lock().unwrap().filled()
    }

    /// Marks the messages for the next render, as a reaction or an arrived picture does.
    #[cfg(test)]
    pub(crate) fn test_mark_messages(&self) {
        self.mark(|d| d.messages = true);
    }

    /// The window's scale factor, in percent, as `window_watch` reads it. Inline pictures are
    /// decoded for it: at 1 a picture takes a quarter of the memory it takes at 2. When it
    /// changes (the window moved to another screen) the decoded pictures are dropped, and the
    /// next render decodes them again from the copies on disk at the new size.
    pub fn set_display_scale(self: &Arc<Self>, scale_pct: u16) {
        use std::sync::atomic::Ordering;
        if self.display_scale.swap(scale_pct, Ordering::Relaxed) == scale_pct {
            return;
        }
        self.images.lock().unwrap().clear();
        self.mark(|d| d.messages = true);
    }

    /// Who wrote a quoted message, as a reply quote shows it. Teams writes "Display Name" in a
    /// quote it was sent without a name (IronTeams sent such quotes before 0.1.9, and every
    /// client shows them so): the name of the quoted message's sender is shown instead, from
    /// the stored message or else the quote's MRI.
    pub(super) fn quote_author(&self, q: &crate::markdown::QuoteCard) -> String {
        if !q.author.is_empty() && q.author != QUOTE_NAME_PLACEHOLDER {
            return q.author.clone();
        }
        let quoted = (!q.id.is_empty())
            .then(|| self.store.lock().unwrap().message(&q.id).ok().flatten())
            .flatten();
        let name = match quoted {
            Some(row) => self.sender_display_name(&row),
            None if !q.author_mri.is_empty() => self
                .store
                .lock()
                .unwrap()
                .user(&q.author_mri)
                .ok()
                .flatten()
                .map(|u| u.display_name)
                .unwrap_or_default(),
            None => String::new(),
        };
        if name.is_empty() {
            q.author.clone()
        } else {
            name
        }
    }

    /// The size of an inline picture decoded before (at any scale: its shape is what counts).
    pub(super) fn image_dims(&self, url: &str) -> Option<(u32, u32)> {
        self.image_dims.lock().unwrap().get(url).copied()
    }

    fn display_scale(&self) -> u16 {
        self.display_scale
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(super) fn inline_image(self: &Arc<Self>, url: &str) -> Option<Pixels> {
        let mut cache = self.images.lock().unwrap();
        if let Some(p) = cache.get(url) {
            return p.clone();
        }
        cache.insert_pixels(url.to_string(), None);
        drop(cache);
        let e = self.clone();
        let url = url.to_string();
        tokio::spawn(async move {
            // The picture kept on disk (from an earlier run, or from before it left the memory
            // cache) comes before the network.
            if let Some(bytes) = e.kept_img(&url, INLINE_MAX_BYTES).await {
                if e.show_inline_image(&url, bytes, false).await {
                    return;
                }
                // It does not decode: the file is deleted and the picture fetched again.
                e.forget_img(&url).await;
            }
            let mut failures = 0;
            let bytes = loop {
                let err = match e.fetch_inline_image(&url).await {
                    Ok(bytes) => break Some(bytes),
                    Err(err) => err,
                };
                if is_too_large(&err) {
                    // Over the cap: asking again gets the same answer. A Giphy GIF has smaller
                    // renditions beside it, one of which may fit.
                    tracing::warn!(url = %teams_proto::logsafe::url(&url), err = %teams_proto::logsafe::text(&err.to_string()), "image too large, not retried");
                    let Some(small) = smaller_giphy_rendition(&url) else {
                        break None;
                    };
                    break match e.fetch_inline_image(&small).await {
                        Ok(bytes) => Some(bytes),
                        Err(err) => {
                            tracing::warn!(url = %teams_proto::logsafe::url(&small), err = %teams_proto::logsafe::text(&err.to_string()), "smaller image failed too");
                            None
                        }
                    };
                }
                if is_permanent(&err) {
                    tracing::warn!(url = %teams_proto::logsafe::url(&url), err = %teams_proto::logsafe::text(&err.to_string()), "image download failed, not retried");
                    break None;
                }
                failures += 1;
                let Some(wait) = retry_delay(failures) else {
                    tracing::warn!(url = %teams_proto::logsafe::url(&url), err = %teams_proto::logsafe::text(&err.to_string()), "image download failed, giving up");
                    break None;
                };
                tracing::warn!(url = %teams_proto::logsafe::url(&url), err = %teams_proto::logsafe::text(&err.to_string()), ?wait, "image download failed, retrying");
                tokio::time::sleep(wait).await;
            };
            // After a give-up the cache entry stays `None`: the message keeps its fallback.
            let Some(bytes) = bytes else { return };
            e.show_inline_image(&url, bytes, true).await;
        });
        None
    }

    /// Decodes a picture's bytes into the image cache and draws the messages again. A fetched
    /// picture (`keep`) that decodes is also kept on disk for the next run. False when the bytes
    /// do not decode.
    async fn show_inline_image(self: &Arc<Self>, url: &str, bytes: Vec<u8>, keep: bool) -> bool {
        let scale = self.display_scale();
        let (w, h) = inline_box(scale);
        let decoded = decode_limited(move || decode_image(&bytes, w, h).map(|px| (px, bytes)))
            .await
            .flatten();
        let Some((px, bytes)) = decoded else {
            tracing::warn!(url = %teams_proto::logsafe::url(url), "image could not be decoded");
            return false;
        };
        self.image_dims
            .lock()
            .unwrap()
            .insert(url.to_string(), (px.width(), px.height()));
        {
            let mut images = self.images.lock().unwrap();
            if self.display_scale() == scale {
                images.insert_pixels(url.to_string(), Some(px));
            } else {
                // The scale changed during the decode: the next render asks again at the new size.
                images.remove(url);
            }
        }
        self.mark(|d| d.messages = true);
        if keep {
            self.keep_img(url, bytes).await;
        }
        true
    }

    async fn fetch_inline_image(&self, url: &str) -> teams_proto::Result<Vec<u8>> {
        if teams_proto::ams::is_ams_url(url) {
            self.client.download_image(url).await
        } else if let Some(file) = teams_proto::images::shared_file_ref(url) {
            // An image file attached from OneDrive or SharePoint: the plain download below sends no
            // credential to that host. The viewer's fetch (Graph `shares`, then the SharePoint
            // bearer) opens the same file with the token the Files view already uses.
            let bytes = teams_proto::images::fetch(&self.client, &file).await?.bytes;
            if bytes.len() > INLINE_MAX_BYTES {
                return Err(teams_proto::Error::Protocol(format!(
                    "{} {INLINE_MAX_BYTES} bytes",
                    teams_proto::client::DOWNLOAD_TOO_LARGE
                )));
            }
            Ok(bytes)
        } else {
            self.client.bytes(url, &[], INLINE_MAX_BYTES).await
        }
    }

    /// The names of a chat's other members, as far as they are known.
    fn member_names(&self, conv_id: &str) -> Vec<String> {
        let members = self.members_known(conv_id).unwrap_or_default();
        let st = self.store.lock().unwrap();
        others_of(&members, &self.me)
            .into_iter()
            .filter_map(|m| st.user(m).ok().flatten().map(|u| u.display_name))
            .collect()
    }

    /// The avatar of group chat `conv_id`, which has no picture of its own: its members' photos
    /// (or initials) as Teams picks and places them (`group_avatar`). Empty, so the glyph shows,
    /// while its members or their names are not known (a cache-first start before the first
    /// refresh). The photos come from the avatar cache at the list size, looked up as a 1:1 row's
    /// are: one that is not there yet is loaded once, and its arrival draws the views again.
    fn group_tiles(self: &Arc<Self>, conv_id: &str) -> Vec<TileData> {
        // A picture of its own fills the circle (`people::group_edit`).
        if let Some(tiles) = self.group_photo_tiles(conv_id) {
            return tiles;
        }
        let Some(members) = self.members_known(conv_id) else {
            return Vec::new();
        };
        let named = self
            .store
            .lock()
            .unwrap()
            .display_names(&members)
            .unwrap_or_default();
        let picked = super::group_avatar::pick(&named, &self.me);
        super::group_avatar::tiles(&picked, |m| self.avatar_deferred(m))
    }

    /// Whether a person of a chat is outside our organization, as far as their MRI, stored
    /// sign-in name and the profile lookup (`resolve_standing`) say. Our own tenant id is not
    /// known here: an organization user of another tenant shows no label.
    pub(super) fn outsider_of(&self, mri: &str) -> Option<Outsider> {
        let stored = self
            .store
            .lock()
            .unwrap()
            .user(mri)
            .ok()
            .flatten()
            .and_then(|u| u.email)
            .is_some_and(|e| is_guest_upn(&e));
        let guest = stored || self.standing_of(mri).is_some_and(|s| s.guest);
        classify(mri, None, None, guest)
    }

    pub(super) fn other_member(&self, conv_id: &str) -> Option<String> {
        one_on_one_members(conv_id)
            .into_iter()
            .find(|m| m != &self.me)
    }

    fn render_chats(self: &Arc<Self>) {
        let started = Instant::now();
        let (filter, search, current, keep_unread) = {
            let v = self.view.lock().unwrap();
            (
                v.filter.clone(),
                v.search.clone(),
                v.current.clone(),
                v.keep_unread.clone(),
            )
        };
        let drafts: HashMap<String, String> = self
            .store
            .lock()
            .unwrap()
            .drafts()
            .unwrap_or_default()
            .into_iter()
            .map(|d| {
                (
                    d.conversation_id,
                    crate::support::inline_images::readable(&d.text),
                )
            })
            .collect();
        self.ui.quick_drafts(drafts.len());
        let ov = self.lists_overlay();
        let snoozed = self.remind_snoozed();
        let now = teams_proto::time::now_ms();
        let mut rows = {
            let st = self.store.lock().unwrap();
            if search.trim().is_empty() {
                let f = match filter.as_str() {
                    "unread" => ConvFilter::Unread,
                    "channels" => ConvFilter::Channels,
                    "chats" => ConvFilter::Chats,
                    _ => ConvFilter::All,
                };
                chats_for_list(&st, f, |r| {
                    ov.placement(&r.id, r.favorite) != super::lists::Placement::Default
                })
            } else {
                st.search_conversations(search.trim(), 100)
                    .unwrap_or_default()
            }
        };
        if filter == "drafts" {
            rows.retain(|r| drafts.contains_key(&r.id));
        }
        // Communities show in their own section, so the Communities filter lists no chats.
        if filter == "communities" {
            rows.clear();
        }
        if filter == "meetings" {
            rows.retain(|r| r.kind == ConvKind::Meeting);
        }
        let rows = super::remind::filter_snoozed(rows, |r| r.id.as_str(), &snoozed, now);
        // The whole list gathers muted chats and meeting chats in sections of their own (when the
        // account has those on), and leaves out the meeting chats nobody wrote in. The filters
        // and search list every one of them among the chats.
        let listing = search.trim().is_empty();
        let sections_apart = listing && matches!(filter.as_str(), "all" | "chats");
        let hide_empty_meetings = listing && filter != "meetings";
        let mut fav = vec![];
        let mut main = vec![];
        let mut meetings = vec![];
        let mut muted = vec![];
        let mut chans = vec![];
        let mut by_section: HashMap<String, Vec<ChatData>> = HashMap::new();
        // The last message time of each chat, for the sections' sort order.
        let mut activity: HashMap<String, i64> = HashMap::new();
        let mut partners: Vec<String> = vec![];
        for r in rows {
            if r.kind == ConvKind::Channel && r.last_activity_ms == 0 {
                continue;
            }
            if ov.is_hidden(&r.id, r.last_activity_ms, r.favorite) {
                continue;
            }
            let placement = ov.placement(&r.id, r.favorite);
            activity.insert(r.id.clone(), r.last_activity_ms);
            let draft = drafts.get(&r.id);
            // Kept: a favorite or sectioned one, one with a draft, and the open one.
            if hide_empty_meetings
                && r.kind == ConvKind::Meeting
                && r.last_preview.trim().is_empty()
                && placement == super::lists::Placement::Default
                && draft.is_none()
                && current.as_deref() != Some(r.id.as_str())
            {
                continue;
            }
            let avatar_mri = match r.kind {
                ConvKind::OneOnOne => self.other_member(&r.id),
                ConvKind::Notes => Some(self.me.clone()),
                _ => None,
            };
            if r.kind == ConvKind::OneOnOne
                && let Some(m) = &avatar_mri
            {
                partners.push(m.clone());
            }
            // A channel shows its team's picture and, when private, a lock.
            let chan = match r.kind {
                ConvKind::Channel => self.channel_info(&r.id),
                _ => None,
            };
            let team_photo = chan.as_ref().and_then(|c| {
                self.team_avatar(&c.group_id, r.team_name.as_deref().unwrap_or_default())
            });
            // A channel shows its own name; its team goes on the second line, as in Teams.
            // A meeting chat with a generic title ("Meet now") says which day it was.
            let generic_meeting = r.kind == ConvKind::Meeting && is_generic_meeting(&r.title);
            // Never empty: a group falls back to its members, a channel to its name or "General".
            let names = match r.kind {
                ConvKind::Group if r.title.trim().is_empty() => self.member_names(&r.id),
                _ => Vec::new(),
            };
            let title = row_title(
                r.kind,
                &r.title,
                &names,
                chan.as_ref().map_or("", |c| c.name.as_str()),
            );
            // A 1:1 chat with someone outside the organization reads "Name (External)".
            let title = match (r.kind, &avatar_mri) {
                (ConvKind::OneOnOne, Some(m)) => tagged(&title, self.outsider_of(m)),
                _ => title,
            };
            let line = match (&r.kind, &r.team_name, draft) {
                (ConvKind::Channel, Some(t), None) => Some(second_line(t, &r.last_preview)),
                (ConvKind::Meeting, _, None) if generic_meeting => {
                    let day = meeting_day(r.last_activity_ms);
                    (!day.is_empty()).then(|| second_line(&day, &r.last_preview))
                }
                _ => None,
            };
            let preview_text = line.as_ref().or(draft).unwrap_or(&r.last_preview);
            let unread = r.unread
                && (current.as_deref() != Some(r.id.as_str())
                    || keep_unread.as_deref() == Some(r.id.as_str()));
            let mention = unread && self.has_unread_mention(&r.id, r.read_horizon_ms);
            let presence = match r.kind {
                ConvKind::OneOnOne => avatar_mri
                    .as_deref()
                    .map(super::people_presence::want)
                    .unwrap_or_default(),
                _ => String::new(),
            };
            // The own notes chat shows our photo, which opens our card like any 1:1 row's.
            let person = match r.kind {
                ConvKind::OneOnOne | ConvKind::Notes => avatar_mri.clone().unwrap_or_default(),
                _ => String::new(),
            };
            let notify = match (&r.kind, &avatar_mri) {
                (ConvKind::OneOnOne, Some(m))
                    if super::notify_available::can_watch(m, &self.me) =>
                {
                    if ov.is_watching(m) {
                        "on"
                    } else {
                        "off"
                    }
                }
                _ => "",
            };
            let data = ChatData {
                notify,
                person,
                presence,
                mention,
                group: r.kind == ConvKind::Group,
                draft: draft.is_some(),
                // A channel without its team's picture shows the team's initials.
                initials: match (&r.kind, &r.team_name) {
                    (ConvKind::Channel, Some(t)) if !t.trim().is_empty() => initials(t),
                    _ => initials(&r.title),
                },
                color: color_for(&r.id),
                avatar: avatar_mri
                    .and_then(|m| self.avatar_deferred(&m))
                    .or(team_photo),
                private: chan
                    .as_ref()
                    .is_some_and(|c| c.kind == teams_proto::teams::ChannelKind::Private),
                rtl_title: render::base_direction(&title) == render::Dir::Rtl,
                rtl_preview: super::util::preview_is_rtl(preview_text),
                preview: preview_text.replace('\n', " ").chars().take(120).collect(),
                time: chat_time(r.last_activity_ms),
                unread,
                favorite: placement == super::lists::Placement::Favorites,
                muted: ov.is_muted(&r.id),
                muted_until: ov
                    .mute_ends(&r.id)
                    .filter(|_| ov.is_muted(&r.id))
                    .map(|t| {
                        super::lists::until_label(t, teams_proto::time::now_ms(), &chrono::Local)
                    })
                    .unwrap_or_default(),
                channel: r.kind == ConvKind::Channel,
                section: super::lists::fixed_section(
                    r.kind,
                    placement == super::lists::Placement::Favorites,
                    ov.is_muted(&r.id),
                    ov.combined(),
                    sections_apart,
                    |s| ov.section_on(s),
                ),
                kind: match r.kind {
                    ConvKind::OneOnOne => "chat",
                    ConvKind::Notes => "notes",
                    ConvKind::Group => "group",
                    ConvKind::Meeting => "meeting",
                    ConvKind::Channel => "channel",
                },
                tiles: match r.kind {
                    ConvKind::Group => self.group_tiles(&r.id),
                    _ => Vec::new(),
                },
                id: r.id,
                title,
            };
            if let super::lists::Placement::Section(id) = placement {
                let mut data = data;
                data.section = "section";
                by_section.entry(id).or_default().push(data);
                continue;
            }
            match data.section {
                "favorites" => fav.push(data),
                "channels" => chans.push(data),
                "meetings" => meetings.push(data),
                "muted" => muted.push(data),
                _ => main.push(data),
            }
        }
        // Each section's own "Sort by"; Meetings keeps the recent-activity order.
        super::lists::sort_chats(&mut fav, ov.sort_of("favorites"), &activity);
        super::lists::sort_chats(&mut main, ov.sort_of("chats"), &activity);
        super::lists::sort_chats(&mut chans, ov.sort_of("channels"), &activity);
        // The Meetings section's rows end the main list, then the Muted section's (see
        // `UiHandle::chats`).
        main.extend(meetings);
        main.extend(muted);
        let shown = fav.len() + main.len() + chans.len();
        self.ui.chats(fav, main, chans);
        self.want_standing(partners);
        self.ui.fixed_sorts(
            ov.sort_of("favorites").name(),
            ov.sort_of("chats").name(),
            ov.sort_of("channels").name(),
        );
        self.push_sections(by_section, &activity);
        // The chat list draws first after sign-in: our own photo opens our card from then on.
        self.ui.me_id(self.me.clone());
        tracing::debug!(
            rows = shown,
            us = started.elapsed().as_micros() as u64,
            "render_chats"
        );
    }

    fn render_teams(self: &Arc<Self>) {
        let (order, collapsed, channels_open, hidden_teams_open) = {
            let v = self.view.lock().unwrap();
            (
                v.teams_order.clone(),
                v.collapsed_teams.clone(),
                v.hidden_channels_open.clone(),
                v.hidden_teams_open,
            )
        };
        // As in Teams: a hidden channel sits under its team's "N hidden channels" row and a
        // hidden team in the "Hidden teams" group at the end. Pinned channels come first.
        let (hidden, pinned) = (self.hidden_ids(), self.pinned_ids());
        let st = self.store.lock().unwrap();
        let mut teams = st.teams().unwrap_or_default();
        teams.sort_by_key(|t| order.iter().position(|o| o == &t.id).unwrap_or(usize::MAX));
        // Shown teams first, then the hidden ones (the sort is stable).
        teams.sort_by_key(|t| hidden.contains(&t.id));
        let hidden_teams = teams.iter().filter(|t| hidden.contains(&t.id)).count();
        // ToggleTeam(index) refers to this order.
        self.view.lock().unwrap().teams_order = teams.iter().map(|t| t.id.clone()).collect();
        let data: Vec<TeamData> = teams
            .into_iter()
            .map(|t| {
                let mut channels = st.channels(&t.id).unwrap_or_default();
                channels.sort_by_key(|c| {
                    (
                        c.title != "General",
                        !pinned.contains(&c.id),
                        c.title.to_lowercase(),
                    )
                });
                // The team's picture comes from its group, which the channels know.
                let group = channels
                    .iter()
                    .find_map(|c| self.lists_channel_group(&c.id))
                    .unwrap_or_default();
                let (hidden_channels, channels): (Vec<_>, Vec<_>) = channels
                    .into_iter()
                    .map(|c| TeamChannel {
                        hidden: hidden.contains(&c.id) || self.lists_channel_hidden(&c.id),
                        private: self.lists_channel_private(&c.id),
                        id: c.id,
                        name: c.title,
                        unread: c.unread,
                    })
                    .partition(|c| c.hidden);
                let is_hidden = hidden.contains(&t.id);
                TeamData {
                    initials: initials(&t.name),
                    color: color_for(&t.id),
                    avatar: self.team_avatar(&group, &t.name),
                    expanded: !collapsed.contains(&t.id),
                    channels,
                    hidden_channels,
                    hidden_channels_open: channels_open.contains(&t.id),
                    hidden: is_hidden,
                    hidden_teams: if is_hidden { hidden_teams } else { 0 },
                    hidden_teams_open,
                    id: t.id,
                    name: t.name,
                }
            })
            .collect();
        drop(st);
        self.ui.teams(data);
    }

    pub(super) fn render_header(self: &Arc<Self>) {
        // My own photo is not drawn through the avatar cache, so it is checked from here.
        self.revalidate_avatar(&self.me.clone(), Reason::Drawn, true);
        let (cur, thread, title_override) = {
            let v = self.view.lock().unwrap();
            (
                v.current.clone(),
                v.thread_root.clone(),
                v.current_title.clone(),
            )
        };
        // The AI access chip follows the open chat.
        self.mcp_header_changed(cur.as_deref());
        let Some(id) = cur else {
            self.ui.header(HeaderData::default());
            return;
        };
        self.push_group_header(&id);
        let mut h = self.header_data(&id, &title_override);
        h.thread_root = thread.unwrap_or_default();
        self.ui.header(h);
    }

    /// The header of conversation `id` (the open chat's, or a second chat's in the split pane or
    /// the pop-out window): its title (`title_override`, what it was opened with, only for a
    /// conversation the store has no name for), its photo or initials, and for a 1:1 chat the
    /// other person and their presence.
    pub(super) fn header_data(self: &Arc<Self>, id: &str, title_override: &str) -> HeaderData {
        let row = self.store.lock().unwrap().conversation(id).ok().flatten();
        // A channel always reads "Team › Channel" once its team is known, whatever title it was
        // opened with (the restored last channel and the chat list pass none or the plain name).
        let (title, kind) = match &row {
            Some(r) => (
                match (&r.kind, &r.team_name) {
                    (ConvKind::Channel, Some(t)) if !t.is_empty() => {
                        format!("{t} › {}", r.title)
                    }
                    // A chat may have been renamed since it was opened.
                    (k, _) if *k != ConvKind::Channel && !r.title.trim().is_empty() => {
                        r.title.clone()
                    }
                    _ if title_override.is_empty() => r.title.clone(),
                    _ => title_override.to_owned(),
                },
                r.kind,
            ),
            None => (title_override.to_owned(), ConvKind::Group),
        };
        let avatar_mri = match kind {
            ConvKind::OneOnOne => self.other_member(id),
            ConvKind::Notes => Some(self.me.clone()),
            _ => None,
        };
        let person = match kind {
            ConvKind::OneOnOne => avatar_mri.clone().unwrap_or_default(),
            _ => String::new(),
        };
        // The header of a 1:1 chat with someone outside the organization reads "Name (External)".
        let (ini, title) = (
            initials(&title),
            match kind {
                ConvKind::OneOnOne if !person.is_empty() => {
                    tagged(&title, self.outsider_of(&person))
                }
                _ => title,
            },
        );
        let oof = if person.is_empty() {
            None
        } else {
            super::people_presence::oof_of(&person)
        };
        HeaderData {
            presence: if person.is_empty() {
                String::new()
            } else {
                super::people_presence::want(&person)
            },
            oof: oof.is_some(),
            oof_note: oof.unwrap_or_default(),
            person,
            initials: ini,
            color: color_for(id),
            avatar: avatar_mri.and_then(|m| self.avatar_deferred(&m)),
            is_channel: kind == ConvKind::Channel,
            // Not known before the chat is stored: the header keeps the initials.
            kind: match (&row, kind) {
                (None, _) => "",
                (_, ConvKind::OneOnOne) => "chat",
                (_, ConvKind::Notes) => "notes",
                (_, ConvKind::Group) => "group",
                (_, ConvKind::Meeting) => "meeting",
                (_, ConvKind::Channel) => "channel",
            }
            .into(),
            thread_root: String::new(),
            muted: self.is_muted(id),
            // A group chat's members, as its row in the chat list shows them.
            tiles: match (&row, kind) {
                (Some(_), ConvKind::Group) => self.group_tiles(id),
                _ => Vec::new(),
            },
            id: id.to_owned(),
            title,
        }
    }

    fn render_messages(self: &Arc<Self>, scroll: bool) {
        let started = Instant::now();
        // The pictures this render reads stay in the caches even over their budgets: the view
        // holds them anyway, and evicting one on screen made the next render decode it again,
        // whose arrival evicted another one on screen, forever.
        self.images.lock().unwrap().begin_pass();
        self.media.lock().unwrap().begin_thumb_pass();
        let (cur, thread, limit, window, pending, selected) = {
            let v = self.view.lock().unwrap();
            (
                v.current.clone(),
                v.thread_root.clone(),
                v.limit,
                v.window,
                v.pending.iter().map(|(_, r)| r.clone()).collect::<Vec<_>>(),
                v.selected.clone(),
            )
        };
        // A window anchored on an older message (a jump's target) does not reach the newest rows.
        let anchored = thread.is_none() && window.is_anchored();
        self.ui.window_anchored(anchored);
        let Some(conv) = cur else {
            self.ui.messages(vec![], Scroll::Keep);
            self.ui.unread_mark(None, 0);
            return;
        };
        let (rows, is_channel, reply_counts, marker, failed, saved, holds_first) = {
            let st = self.store.lock().unwrap();
            let saved: HashSet<String> = st
                .saved_ids(&conv)
                .unwrap_or_default()
                .into_iter()
                .collect();
            let conv_row = st.conversation(&conv).ok().flatten();
            let is_channel = conv_row
                .as_ref()
                .is_some_and(|c| c.kind == ConvKind::Channel);
            // The divider stays where the chat was opened; a chat that turned unread while it
            // was open (window not focused) starts its divider at the stored horizon.
            let marker = self.view.lock().unwrap().unread_marker.or_else(|| {
                conv_row
                    .as_ref()
                    .filter(|c| c.unread)
                    .map(|c| c.read_horizon_ms)
            });
            let mut rows = match &thread {
                Some(root) => {
                    let mut r: Vec<MessageRow> =
                        st.message(root).ok().flatten().into_iter().collect();
                    r.extend(st.thread_replies(root, 500).unwrap_or_default());
                    r
                }
                None => super::sync::window_rows(&st, &conv, limit, window),
            };
            // The list (a chat's, or the Posts tab's) starts with its oldest stored row ("Jump to
            // first" may have nowhere to go, `push_at_first`).
            let holds_first = thread.is_none()
                && rows.first().is_some_and(|r| {
                    st.oldest_compose_ms(&conv).ok().flatten() == Some(r.compose_ms)
                });
            let mut failed: HashSet<String> = HashSet::new();
            // Sent messages still waiting for their echo, then the outbox (queued, sending,
            // failed), oldest first: they follow the newest message, which an anchored window
            // does not hold. One whose server copy is stored already is not shown twice, and
            // nothing keeps waiting for it.
            if !anchored {
                let mut extra: Vec<MessageRow> = pending
                    .into_iter()
                    .filter(|p| p.conversation_id == conv && p.parent_id == thread)
                    .collect();
                let target = match &thread {
                    Some(root) => format!("{conv};messageid={root}"),
                    None => conv.clone(),
                };
                for item in st.outbox_for(&target).unwrap_or_default() {
                    let row = row_from_outbox(&item, &self.me, &self.my_name);
                    if item.state == OutboxState::Failed {
                        failed.insert(row.id.clone());
                    }
                    extra.push(row);
                }
                let (extra, sent) = without_sent_copies(&rows, extra, &self.me);
                if !sent.is_empty() {
                    tracing::info!(
                        count = sent.len(),
                        "chat: pending copies of sent messages left out"
                    );
                    for cmid in &sent {
                        let _ = super::outbox::forget_outbox_item(&st, cmid);
                    }
                    self.view
                        .lock()
                        .unwrap()
                        .pending
                        .retain(|(c, _)| !sent.contains(c));
                }
                rows.extend(extra);
            }
            let counts: HashMap<String, usize> = if is_channel && thread.is_none() {
                rows.iter()
                    .map(|r| (r.id.clone(), st.reply_count(&r.id).unwrap_or(0)))
                    .collect()
            } else {
                HashMap::new()
            };
            (rows, is_channel, counts, marker, failed, saved, holds_first)
        };
        // The Posts tab's order: with the newest posts on top its first post is at the bottom.
        let posts_newest_top = (is_channel && thread.is_none()).then(|| self.newest_top());
        {
            let mut v = self.view.lock().unwrap();
            v.holds_first = holds_first;
            v.posts_newest_top = posts_newest_top;
        }
        // Meeting events another row says again are left out (backend/meeting_cards.rs).
        let (visible, plan) = super::meeting_cards::visible_rows(&rows);
        // A window anchored on an older message holds old call events: whether a call is going on
        // stays as the newest rows last said.
        if thread.is_none() && !anchored {
            self.ui
                .meeting_live(super::meeting_cards::is_live(&visible, &plan));
            // Every row: `visible` leaves out a call's end (its card sits at the start).
            self.ongoing_rows(&conv, &rows.iter().collect::<Vec<_>>());
        }
        let info: Vec<(i64, bool)> = visible
            .iter()
            .map(|r| {
                (
                    r.compose_ms,
                    r.sender_mri != self.me && system_text(r).is_none(),
                )
            })
            .collect();
        let divider = if thread.is_none() {
            divider_index(&info, marker)
        } else {
            None
        };
        let receipt = if thread.is_none() {
            self.receipt_marks(&conv, &visible)
        } else {
            Vec::new()
        };
        let receipt_side = thread.is_none() && self.conv_kind(&conv) == Some(ConvKind::OneOnOne);
        let fresh = self.view.lock().unwrap().fresh.clone();
        // The open chat's or channel's own list reports what it shows; a thread panel shows all.
        let near = thread
            .is_none()
            .then(|| self.near_window(&conv, visible.iter().map(|r| r.id.clone()).collect()));
        let mut out = self.build_msgs(
            &rows,
            is_channel,
            &thread,
            &reply_counts,
            &MsgMarks {
                saved: Some(&saved),
                selected: &selected,
                failed: Some(&failed),
                divider,
                receipt: &receipt,
                receipt_side,
                fresh: Some(&fresh),
                near,
            },
        );
        // A jump from the pinned banner scrolls to its row like the unread divider does; in the
        // Posts tab the list scrolls to the post's card.
        let jump = self.take_jump(&mut out);
        if is_channel && thread.is_none() {
            let land = jump.map(|i| out[i].id.clone());
            self.render_posts(&conv, &rows, &out, land.as_deref());
        } else {
            if !is_channel {
                self.clear_author_filter();
            }
            self.ui.posts_inactive();
        }
        let mode = {
            let mut v = self.view.lock().unwrap();
            let anchor = v
                .older_anchor
                .take()
                .and_then(|id| out.iter().position(|m| m.id == id));
            let mode = if let Some(i) = jump {
                Scroll::Divider(i)
            } else if let Some(i) = anchor {
                Scroll::Anchor(i)
            } else if !scroll {
                Scroll::Keep
            } else if let Some(i) =
                divider.filter(|_| v.opening && open_at_divider(v.open_at, divider))
            {
                Scroll::Divider(i)
            } else if (v.at_bottom || v.opening) && !anchored {
                Scroll::Bottom
            } else {
                Scroll::Keep
            };
            if scroll && v.loaded {
                v.opening = false;
            }
            if let Scroll::Divider(i) = mode
                && jump.is_none()
            {
                v.new_count = unread_after(&info, i);
                self.ui.new_count(v.new_count);
            }
            mode
        };
        let rows = out.len();
        self.ui.messages(out, mode);
        self.push_at_first();
        // The "↑ New messages" button: where the divider is and how many follow it.
        self.ui
            .unread_mark(divider, divider.map_or(0, |i| unread_after(&info, i)));
        tracing::debug!(
            rows,
            us = started.elapsed().as_micros() as u64,
            "render_messages"
        );
    }

    /// Turns stored messages into view data (shared by the chat view and the Activity preview).
    pub(super) fn build_msgs(
        self: &Arc<Self>,
        rows: &[MessageRow],
        is_channel: bool,
        thread: &Option<String>,
        reply_counts: &HashMap<String, usize>,
        marks: &MsgMarks,
    ) -> Vec<MsgData> {
        let started = Instant::now();
        let none = HashSet::new();
        let saved = marks.saved.unwrap_or(&none);
        let selected = marks.selected;
        let failed = marks.failed.unwrap_or(&none);
        let divider = marks.divider;
        // One lookup for the whole build: a group can mark many of my messages.
        let receipt: HashMap<&str, &super::people::ReceiptMark> = marks
            .receipt
            .iter()
            .map(|x| (x.msg_id.as_str(), x))
            .collect();
        let receipt_side = marks.receipt_side;
        let fresh = marks.fresh;
        let near = marks.near;
        let (visible, meetings) = super::meeting_cards::visible_rows(rows);
        let mut out: Vec<MsgData> = Vec::with_capacity(rows.len());
        let mut prev: Option<&MessageRow> = None;
        // Where a file card opens (Settings > Files and links), read once and only when needed.
        let open_in = std::cell::OnceCell::new();
        let mut built = 0usize;
        // The learned ticket ids (`tickets.rs`): one snapshot for the whole build.
        let tickets = self.tickets_snapshot();
        for (i, r) in visible.iter().copied().enumerate() {
            let system = system_text(r).map(|plain| self.member_line(r).unwrap_or(plain));
            // Off screen: the row's pictures keep their size but hold no pixels.
            let close = near.is_none_or(|(lo, hi)| (lo..=hi).contains(&i));
            let this_receipt = receipt.get(r.id.as_str());
            let mine = r.sender_mri == self.me;
            let shown = self.translated_html(&r.id);
            let html = shown.as_deref().unwrap_or(&r.content_html);
            // The text's parse is kept per row and version (`msg_memo`): only new or changed
            // rows are parsed. Pictures, names and marks below are read on every build.
            // Mentions and the notes after links are drawn in the theme's colours: a new look is a
            // new version.
            // The ticket ids that are links come from what was learned: a new answer for a prefix is
            // a new version.
            let version = msg_memo::version(r, html)
                ^ crate::markdown::look_version()
                ^ msg_memo::tickets_version(&tickets);
            let memo = self.msg_memo.lock().unwrap().get(&r.id, version);
            let text = memo.unwrap_or_else(|| {
                built += 1;
                let p = Arc::new(msg_memo::parse(html, &r.reactions_json, &tickets));
                self.msg_memo
                    .lock()
                    .unwrap()
                    .insert(&r.id, version, p.clone());
                p
            });
            let props = &text.props;
            let voices = self.voice_rows(&text.voices, mine, r.deleted);
            let videos = self.clip_rows(&text.videos, close);
            let (urls, joins, loops) = (text.urls.clone(), text.joins.clone(), text.loops.clone());
            let parsed = text.body.clone();
            let headline = props
                .get("t")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let card = self.card_rows(&r.id, props, &headline, close);
            let new_day = prev.is_none_or(|p| !same_day(p.compose_ms, r.compose_ms));
            let show_header = new_day
                || divider == Some(i)
                || prev.is_none_or(|p| {
                    p.sender_mri != r.sender_mri
                        || r.compose_ms - p.compose_ms > 5 * 60_000
                        || system_text(p).is_some()
                });
            let reactions = props
                .get("r")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|x| {
                            let key = x.get("key")?.as_str()?.to_string();
                            let users = x.get("users")?.as_array()?;
                            let people = self.reactor_people(users);
                            Some(ReactData {
                                emoji: reaction_emoji(&key),
                                name: crate::reactions::reaction_name(&key),
                                count: users.len() as i32,
                                mine: users.iter().any(|u| u == self.me.as_str()),
                                names: people
                                    .iter()
                                    .map(|p| p.name.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", "),
                                people,
                                key,
                            })
                        })
                        // `follow`, `star` and `acks` are stored as emotions but are not reactions
                        // (messages stored before the parser dropped them still carry them).
                        .filter(|r| r.count > 0 && !teams_proto::model::is_mark_key(&r.key))
                        .collect()
                })
                .unwrap_or_default();
            // Messages stored before 0.2.16 may still list one file many times: show each once.
            let mut seen_files = std::collections::HashSet::new();
            let files = props
                .get("f")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter(|f| {
                            seen_files
                                .insert(f.get("url").and_then(Value::as_str).unwrap_or_default())
                        })
                        .filter_map(|f| {
                            let name = f.get("name")?.as_str()?.to_string();
                            let ext = f
                                .get("type")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_uppercase();
                            let url = f.get("url")?.as_str()?.to_string();
                            let ext = if ext.is_empty() { "FILE".into() } else { ext };
                            let pref = *open_in
                                .get_or_init(|| super::settings::files_prefs().open_office_in);
                            let (place, detail) = super::drive::file_card_labels(&url, &ext, pref);
                            Some(FileData {
                                url,
                                ext,
                                name,
                                place,
                                detail,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            // Pictures placed between the text get a grid each where they stand; the grid under
            // the text has the rest (all of them when none is placed). Each grid is decoded only
            // for a row near the screen, at the window's scale, as the one grid was.
            let mut under: Vec<bool> = vec![true; parsed.images.len()];
            let image_runs: Vec<_> = parsed
                .segments
                .iter()
                .filter_map(|s| match s {
                    crate::markdown::Segment::Images(run) => Some(run),
                    _ => None,
                })
                .map(|run| {
                    let pics: Vec<_> = run
                        .iter()
                        .filter_map(|&i| {
                            *under.get_mut(i)? = false;
                            parsed.images.get(i).cloned()
                        })
                        .collect();
                    self.grid_images(&pics, close)
                })
                .collect();
            let mut shown: Vec<_> = parsed
                .images
                .iter()
                .zip(&under)
                .filter(|(_, left)| **left)
                .map(|(pic, _)| pic.clone())
                .collect();
            // An image file (a PNG sent as a file, not pasted) is drawn like a pasted picture,
            // after them in the grid under the text, in the order the viewer lists them. It joins
            // the grid only once it has decoded: a file that cannot be read (no access, too large)
            // keeps just its file card instead of a placeholder that never fills. The card stays
            // for the file actions.
            for url in preview_files(props) {
                if close {
                    self.inline_image(&url);
                }
                if self.image_dims(&url).is_some() {
                    shown.push((url, None, None));
                }
            }
            let (images, grid_w, grid_h) = self.grid_images(&shown, close);
            let has_text = !r.deleted && system.is_none() && !parsed.plain.trim().is_empty();
            let tr = self.translate_view(
                &r.id,
                props.get("g").and_then(Value::as_str),
                mine,
                has_text,
            );
            let mut links = self.link_cards(props);
            // A Loop component gets its own card instead of a link preview.
            links.retain(|l| !loops.iter().any(|x| x.url == l.url) && !joins.contains(&l.url));
            let sender = if r.sender_name.is_empty() {
                self.store
                    .lock()
                    .unwrap()
                    .user(&r.sender_mri)
                    .ok()
                    .flatten()
                    .map(|u| u.display_name)
                    .unwrap_or_default()
            } else {
                r.sender_name.clone()
            };
            out.push(MsgData {
                id: r.id.clone(),
                initials: initials(&sender),
                color: color_for(&r.sender_mri),
                // Every row of someone else carries the photo: the chat draws it on the first row
                // of a group only (`show-header`), a card draws it on every row.
                avatar: if !mine {
                    self.avatar_deferred(&r.sender_mri)
                } else {
                    None
                },
                sender,
                mine,
                time: appearance::formats::local(r.compose_ms)
                    .map(|t| appearance::formats::time_of(&t))
                    .unwrap_or_default(),
                day: if new_day {
                    day_label(r.compose_ms)
                } else {
                    String::new()
                },
                show_header,
                edited: r.edited_ms.is_some(),
                deleted: r.deleted,
                undoable: r.deleted && mine && self.can_undelete(&r.id),
                plain: system.clone().unwrap_or(parsed.plain),
                system: system.is_some(),
                subject: props
                    .get("s")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                quotes: parsed
                    .quotes
                    .into_iter()
                    .map(|q| QuoteData {
                        author: self.quote_author(&q),
                        text: q.text,
                        id: q.id,
                        time: q.time_ms.map(quote_time).unwrap_or_default(),
                        rtl: q.rtl,
                    })
                    .collect(),
                markdown: parsed.markdown,
                segments: parsed.segments,
                image_runs,
                post_blocks: parsed.post,
                rtl: parsed.rtl,
                images,
                files,
                reactions,
                reply_count: if is_channel && thread.is_none() {
                    reply_counts.get(&r.id).copied().unwrap_or(0) as i32
                } else {
                    -1
                },
                pending: r.id.starts_with(PENDING_PREFIX) && !failed.contains(&r.id),
                saved: saved.contains(&r.id),
                selected: selected.contains(&r.id),
                failed: failed.contains(&r.id),
                new_above: divider == Some(i),
                presence: if show_header && !mine && system.is_none() {
                    super::people_presence::want(&r.sender_mri)
                } else {
                    String::new()
                },
                sender_id: r.sender_mri.clone(),
                mentions_me: super::mentions::mentions_me(props, &self.me),
                receipt: this_receipt.map(|x| x.state.clone()).unwrap_or_default(),
                receipt_names: this_receipt.map(|x| x.names.clone()).unwrap_or_default(),
                receipt_readers: this_receipt.map(|x| x.readers.clone()).unwrap_or_default(),
                receipt_compact: this_receipt.is_some_and(|x| x.compact),
                receipt_side: receipt_side && mine,
                flash: false,
                fresh: fresh.is_some_and(|f| {
                    f.get(&r.id)
                        .is_some_and(|t| t.elapsed() < Duration::from_secs(3))
                }),
                card,
                headline,
                importance: props
                    .get("i")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                acked_by: if mine {
                    self.acked_names(props)
                } else {
                    String::new()
                },
                grid_w,
                grid_h,
                translate: tr.state,
                translate_from: tr.from,
                links,
                pinned: self.is_pinned(&r.conversation_id, &r.id),
                urls,
                loops,
                joins,
                voices,
                videos,
                meeting: meetings.get(&r.id).cloned().flatten().into_iter().collect(),
            });
            prev = Some(r);
        }
        tracing::debug!(
            rows = out.len(),
            built,
            us = started.elapsed().as_micros() as u64,
            "build_msgs"
        );
        out
    }
}

/// The second line of a channel or a generic meeting chat in the chat list: the team or the
/// meeting's day, then the last message.
fn second_line(head: &str, last: &str) -> String {
    if last.trim().is_empty() {
        head.to_string()
    } else {
        format!("{head} · {last}")
    }
}

/// A meeting chat title that does not tell meetings apart: empty or Teams' "Meet now".
fn is_generic_meeting(title: &str) -> bool {
    let t = title.trim();
    t.is_empty() || t.eq_ignore_ascii_case("meet now")
}

/// How many of the newest chats the list draws, whatever the user put where.
const LIST_ROWS: usize = 300;

/// The chats the list draws for `filter`, newest first: the newest [`LIST_ROWS`], and past them
/// the ones `placed` says the user put in Favorites or in a section of their own. Those never
/// drop out of the list with the age of their last message: a favorite from last year is still
/// in Favorites.
fn chats_for_list(
    st: &store::Store,
    filter: ConvFilter,
    placed: impl Fn(&store::ConversationRow) -> bool,
) -> Vec<store::ConversationRow> {
    let mut rows = st.conversations(filter, LIST_ROWS).unwrap_or_default();
    if rows.len() >= LIST_ROWS {
        // Only a store with more chats than the list shows reads the rest.
        let all = st.conversations(filter, 100_000).unwrap_or_default();
        rows.extend(all.into_iter().skip(LIST_ROWS).filter(|r| placed(r)));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use teams_proto::Error;
    use teams_proto::client::DOWNLOAD_TOO_LARGE;

    fn row(n: i64, favorite: bool) -> store::ConversationRow {
        store::ConversationRow {
            id: format!("19:chat{n}@thread.v2"),
            kind: ConvKind::Group,
            title: format!("Chat {n}"),
            team_id: None,
            team_name: None,
            last_activity_ms: n,
            last_preview: String::new(),
            unread: false,
            favorite,
            read_horizon_ms: 0,
        }
    }

    #[test]
    fn a_favorite_past_the_newest_chats_still_reaches_the_list() {
        let mut st = store::Store::open_in_memory().unwrap();
        // 350 chats; the two oldest (1 and 2) are a favorite and one the user put in a section.
        let rows: Vec<_> = (1..=350).map(|n| row(n, n == 1)).collect();
        st.upsert_conversations(&rows).unwrap();
        let sectioned = "19:chat2@thread.v2";

        let placed = |r: &store::ConversationRow| r.favorite || r.id == sectioned;
        let listed = chats_for_list(&st, ConvFilter::All, placed);
        let ids: HashSet<&str> = listed.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            listed.len(),
            LIST_ROWS + 2,
            "the newest 300 and the two placed"
        );
        assert!(ids.contains("19:chat1@thread.v2"), "the favorite is kept");
        assert!(ids.contains(sectioned), "so is the sectioned one");
        assert!(
            !ids.contains("19:chat3@thread.v2"),
            "an unplaced old chat is not"
        );
        // The newest come first, then the placed ones, each once.
        assert_eq!(listed[0].id, "19:chat350@thread.v2");
        assert_eq!(ids.len(), listed.len());
    }

    #[test]
    fn a_store_with_few_chats_lists_them_all_as_before() {
        let mut st = store::Store::open_in_memory().unwrap();
        let rows: Vec<_> = (1..=10).map(|n| row(n, false)).collect();
        st.upsert_conversations(&rows).unwrap();
        assert_eq!(chats_for_list(&st, ConvFilter::All, |_| true).len(), 10);
    }

    fn too_large() -> Error {
        Error::Protocol(format!("{DOWNLOAD_TOO_LARGE} 10485760 bytes"))
    }

    #[test]
    fn an_answer_over_the_cap_is_permanent() {
        assert!(is_too_large(&too_large()));
        assert!(is_permanent(&too_large()));
        assert!(!is_too_large(&Error::Protocol("bad url: nope".into())));
    }

    #[test]
    fn gone_or_malformed_urls_are_permanent_but_server_trouble_is_not() {
        for status in [400, 404, 410, 413] {
            assert!(
                is_permanent(&Error::status("download", status, "")),
                "{status}"
            );
        }
        for status in [401, 403, 408, 429, 500, 503] {
            assert!(
                !is_permanent(&Error::status("download", status, "")),
                "{status}"
            );
        }
        assert!(is_permanent(&Error::Protocol(
            "bad url: relative URL".into()
        )));
        assert!(!is_permanent(&Error::NotSignedIn));
        assert!(!is_permanent(&Error::Protocol("something else".into())));
    }

    #[test]
    fn only_image_files_on_sharepoint_are_previewed_inline() {
        let sp = "https://contoso-my.sharepoint.com/personal/ann/Documents/";
        let props = serde_json::json!({"f": [
            {"name": "Screenshot_20261130_103346.png", "url": format!("{sp}shot.png"), "type": "png"},
            {"name": "plan.docx", "url": format!("{sp}plan.docx"), "type": "docx"},
            {"name": "photo.JPG", "url": format!("{sp}photo.jpg"), "type": ""},
            {"name": "web.png", "url": "https://example.com/web.png", "type": "png"},
            {"name": "no url", "type": "png"},
        ]});
        assert_eq!(
            preview_files(&props),
            vec![format!("{sp}shot.png"), format!("{sp}photo.jpg")]
        );
        assert!(preview_files(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn a_picture_listed_many_times_is_previewed_once() {
        let url = "https://contoso-my.sharepoint.com/personal/ann/Documents/shot.png";
        let one = serde_json::json!({"name": "shot.png", "url": url, "type": "png"});
        let props = serde_json::json!({ "f": [one, one, one] });
        assert_eq!(preview_files(&props), vec![url.to_string()]);
    }

    #[test]
    fn retries_back_off_and_stop_after_a_few_tries() {
        assert_eq!(retry_delay(1), Some(Duration::from_secs(30)));
        assert_eq!(retry_delay(2), Some(Duration::from_secs(60)));
        assert_eq!(retry_delay(3), None);
        assert_eq!(retry_delay(10), None);
    }

    #[test]
    fn a_giphy_gif_has_a_smaller_rendition() {
        assert_eq!(
            smaller_giphy_rendition("https://media2.giphy.com/media/abc123/giphy.gif").as_deref(),
            Some("https://media2.giphy.com/media/abc123/giphy-downsized.gif")
        );
        assert_eq!(
            smaller_giphy_rendition(
                "https://media.giphy.com/media/v1.Y2lk/abc/giphy.gif?cid=x&rid=giphy.gif"
            )
            .as_deref(),
            Some(
                "https://media.giphy.com/media/v1.Y2lk/abc/giphy-downsized.gif?cid=x&rid=giphy.gif"
            ),
            "the query stays"
        );
    }

    #[test]
    fn the_smaller_rendition_steps_down_once_and_ends() {
        assert_eq!(
            smaller_giphy_rendition("https://media0.giphy.com/media/abc/giphy-downsized.gif")
                .as_deref(),
            Some("https://media0.giphy.com/media/abc/200.gif")
        );
        assert_eq!(
            smaller_giphy_rendition("https://media0.giphy.com/media/abc/200.gif"),
            None
        );
        assert_eq!(
            smaller_giphy_rendition("https://media0.giphy.com/media/abc/giphy-preview.gif"),
            None
        );
    }

    #[test]
    fn other_urls_have_no_rendition() {
        assert_eq!(
            smaller_giphy_rendition("https://example.com/media/abc/giphy.gif"),
            None
        );
        assert_eq!(
            smaller_giphy_rendition("https://evilgiphy.com/media/abc/giphy.gif"),
            None
        );
        assert_eq!(
            smaller_giphy_rendition("https://i.giphy.com/abc123.gif"),
            None
        );
        assert_eq!(
            smaller_giphy_rendition("https://media.giphy.com/media/abc/giphy.mp4"),
            None
        );
        assert_eq!(smaller_giphy_rendition("not a url"), None);
    }
}
