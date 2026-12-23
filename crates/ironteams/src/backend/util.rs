//! Pure helpers: time labels, previews, message-row mapping, image decoding.

use std::fs::OpenOptions;

use crate::data::Pixels;
use appearance::formats::{self, Tz};
use chrono::Datelike;
use serde_json::json;
use store::{ConvKind, MessageRow};
use teams_proto::model::{ConversationKind, Message};

/// Options for a file only the user can read (mode 0600 on unix; elsewhere the profile folder's
/// own access rules apply).
pub(crate) fn private_open_options() -> OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut options = OpenOptions::new();
        options.mode(0o600);
        options
    }
    #[cfg(not(unix))]
    {
        OpenOptions::new()
    }
}

pub(super) fn kind_from(k: ConversationKind) -> Option<ConvKind> {
    Some(match k {
        ConversationKind::OneOnOne => ConvKind::OneOnOne,
        ConversationKind::Group => ConvKind::Group,
        ConversationKind::Channel => ConvKind::Channel,
        ConversationKind::Meeting => ConvKind::Meeting,
        ConversationKind::Notes => ConvKind::Notes,
        ConversationKind::Other => return None,
    })
}

/// Serializes the per-message extras we keep (reactions, files, subject) into the store column.
fn props_json(m: &Message) -> String {
    json!({
        "r": m.reactions.iter().map(|r| json!({"key": r.key, "users": r.users})).collect::<Vec<_>>(),
        "k": m.acknowledged_by,
        "f": m.files.iter().map(|f| json!({"name": f.name, "url": f.url, "type": f.file_type})).collect::<Vec<_>>(),
        "s": m.subject,
        "m": super::mentions::store_value(&m.mentions),
        "c": m.card,
        "t": m.announcement.as_ref().map(|a| a.title.as_str()),
        "i": m.importance.wire(),
        "g": super::media::language_of(m.language_stamp.as_deref()),
        "l": super::media::links_json(&m.links),
    })
    .to_string()
}

pub(super) fn row_from_message(m: &Message, parent: Option<&str>) -> MessageRow {
    MessageRow {
        id: m.id.clone(),
        conversation_id: m.conversation_id.clone(),
        parent_id: parent.map(str::to_owned).or_else(|| m.parent_id.clone()),
        sender_mri: m.sender_mri.clone(),
        sender_name: m.sender_name.clone(),
        compose_ms: m.compose_ms,
        edited_ms: m.edited_ms,
        deleted: m.deleted,
        message_type: m.message_type.clone(),
        content_html: m.content.clone(),
        client_message_id: m.client_message_id.clone(),
        reactions_json: props_json(m),
    }
}

/// Preview text for the chat list.
pub(crate) fn preview_of(m: &Message, me: &str) -> String {
    // A deleted message arrives with `deletetime`, or (as a chat's last message) with its
    // content emptied: a chat message with nothing in it is a deleted one.
    let deleted = m.deleted
        || (m.is_chat_content()
            && m.content.trim().is_empty()
            && m.files.is_empty()
            && m.card.is_none());
    // A meeting event reads as what happened ("Meeting ended · 1h 3m"), not its "Play" link.
    if !deleted
        && let Some(text) =
            super::meeting_cards::summary(&m.message_type, &m.content, &m.conversation_id)
    {
        return text;
    }
    let text = if deleted {
        "This message has been deleted.".to_string()
    } else {
        let p = render::plain_text(&render::parse_teams_html(&m.content)).replace('\n', " ");
        if p.trim().is_empty() && !m.files.is_empty() {
            format!("📎 {}", m.files[0].name)
        } else {
            p
        }
    };
    if m.sender_mri == me {
        format!("You: {text}")
    } else {
        text
    }
}

/// Whether a chat-list preview line is right to left. The "You: " in front of my own last message
/// does not count: the line follows the direction of what I wrote.
pub(super) fn preview_is_rtl(preview: &str) -> bool {
    let text = preview.strip_prefix("You: ").unwrap_or(preview);
    render::base_direction(text) == render::Dir::Rtl
}

pub(super) fn chat_time(ms: i64) -> String {
    chat_time_at(
        formats::time_zone(),
        chrono::Utc::now().timestamp_millis(),
        ms,
    )
}

/// `chat_time` for the instant `ms` as seen at `now_ms`, with the days counted in `zone`.
fn chat_time_at(zone: Option<Tz>, now_ms: i64, ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    let (Some(t), Some(now)) = (formats::local_in(zone, ms), formats::local_in(zone, now_ms))
    else {
        return String::new();
    };
    let days = now.date().signed_duration_since(t.date()).num_days();
    match days {
        0 => formats::time_of(&t),
        1 => "Yesterday".into(),
        2..=6 => t.format("%a").to_string(),
        _ if t.year() == now.year() => t.format(formats::date_pattern(false)).to_string(),
        _ => t.format(formats::date_pattern(true)).to_string(),
    }
}

/// When a quoted message was sent, as a quote card shows it: the date with the year and the
/// time, in the chosen formats (Teams web: "11/23/2026 11:54 AM").
pub(super) fn quote_time(ms: i64) -> String {
    quote_time_at(formats::time_zone(), ms)
}

fn quote_time_at(zone: Option<Tz>, ms: i64) -> String {
    let Some(t) = formats::local_in(zone, ms).filter(|_| ms > 0) else {
        return String::new();
    };
    let pattern = formats::date_pattern(true).replace("%y", "%Y");
    format!("{} {}", t.format(&pattern), formats::time_of(&t))
}

/// The day a meeting chat's row names after a generic title ("Meet now · Nov 10"), with the
/// year when it is not this year.
pub(super) fn meeting_day(ms: i64) -> String {
    meeting_day_at(
        formats::time_zone(),
        chrono::Utc::now().timestamp_millis(),
        ms,
    )
}

fn meeting_day_at(zone: Option<Tz>, now_ms: i64, ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    let (Some(t), Some(now)) = (formats::local_in(zone, ms), formats::local_in(zone, now_ms))
    else {
        return String::new();
    };
    let pattern = if t.year() == now.year() {
        "%b %-d"
    } else {
        "%b %-d, %Y"
    };
    t.format(pattern).to_string()
}

/// The time of a channel post or reply like Teams: the clock time today, with the day before it
/// otherwise ("Yesterday 1:20 PM", "Thursday 1:20 PM", "11/12 9:18 AM").
pub(super) fn post_time(ms: i64) -> String {
    post_time_at(
        formats::time_zone(),
        chrono::Utc::now().timestamp_millis(),
        ms,
    )
}

fn post_time_at(zone: Option<Tz>, now_ms: i64, ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    let (Some(t), Some(now)) = (formats::local_in(zone, ms), formats::local_in(zone, now_ms))
    else {
        return String::new();
    };
    let clock = formats::time_of(&t);
    let days = now.date().signed_duration_since(t.date()).num_days();
    match days {
        0 => clock,
        1 => format!("Yesterday {clock}"),
        2..=6 => format!("{} {clock}", t.format("%A")),
        _ => format!(
            "{} {clock}",
            t.format(formats::date_pattern(t.year() != now.year()))
        ),
    }
}

pub(super) fn day_label(ms: i64) -> String {
    day_label_at(
        formats::time_zone(),
        chrono::Utc::now().timestamp_millis(),
        ms,
    )
}

fn day_label_at(zone: Option<Tz>, now_ms: i64, ms: i64) -> String {
    let (Some(t), Some(now)) = (formats::local_in(zone, ms), formats::local_in(zone, now_ms))
    else {
        return String::new();
    };
    let days = now.date().signed_duration_since(t.date()).num_days();
    match days {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => t.format("%A, %B %-d, %Y").to_string(),
    }
}

pub(super) fn same_day(a: i64, b: i64) -> bool {
    same_day_in(formats::time_zone(), a, b)
}

fn same_day_in(zone: Option<Tz>, a: i64, b: i64) -> bool {
    match (formats::local_in(zone, a), formats::local_in(zone, b)) {
        (Some(x), Some(y)) => x.date() == y.date(),
        _ => false,
    }
}

/// The two member GUIDs of a 1:1 chat id (`19:<a>_<b>@unq.gbl.spaces`).
pub(super) fn one_on_one_members(id: &str) -> Vec<String> {
    id.strip_prefix("19:")
        .and_then(|s| s.strip_suffix("@unq.gbl.spaces"))
        .map(|s| s.split('_').map(|g| format!("8:orgid:{g}")).collect())
        .unwrap_or_default()
}

/// The 1:1 chats whose id does not name the two people (a chat with a Teams free user or a guest
/// is a `19:uni01_…@thread.v2` thread), as chat id to the other person's MRI. Filled from the
/// stored conversations at each sync ([`note_direct_chat`]); the call buttons and a call's ring
/// read it ([`direct_peer`], [`is_known_direct`]). One map per process: an account is one window.
static DIRECT_PEERS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, String>>,
> = std::sync::LazyLock::new(Default::default);

/// Whether the conversation `chat` is a 1:1 chat with one other person, told from what is stored
/// of it (its kind, its members, whether it has a name) and not from the shape of its id: that
/// person's MRI. A group of two people with a name is a group chat; a channel, a meeting and the
/// notes chat are never one.
pub(super) fn direct_peer_of(
    kind: ConvKind,
    named: bool,
    one_on_one_flag: bool,
    members: &[String],
    me: &str,
) -> Option<String> {
    if !matches!(kind, ConvKind::OneOnOne | ConvKind::Group) || members.len() > 2 {
        return None;
    }
    if named && !one_on_one_flag && kind != ConvKind::OneOnOne {
        return None;
    }
    let mut others = members.iter().filter(|m| m.as_str() != me);
    let peer = others.next()?;
    (others.next().is_none() && !is_bot_mri(peer)).then(|| peer.clone())
}

/// Remembers, or forgets, that `chat` is a 1:1 chat with `peer`.
pub(super) fn note_direct_chat(chat: &str, peer: Option<String>) {
    let mut m = DIRECT_PEERS.lock().unwrap();
    match peer {
        Some(p) => {
            m.insert(chat.to_owned(), p);
        }
        None => {
            m.remove(chat);
        }
    }
}

/// The other person of the 1:1 chat `chat`: from its id when it names the two, else from what the
/// sync stored of it.
#[cfg(feature = "calls")]
pub(super) fn direct_peer(chat: &str, me: &str) -> Option<String> {
    one_on_one_members(chat)
        .into_iter()
        .find(|m| m != me)
        .or_else(|| DIRECT_PEERS.lock().unwrap().get(chat).cloned())
}

/// A 1:1 chat the sync stored that is no `@unq.gbl.spaces` one.
#[cfg(feature = "calls")]
pub(super) fn is_known_direct(chat: &str) -> bool {
    DIRECT_PEERS.lock().unwrap().contains_key(chat)
}

/// The 1:1 chat id of two people (`8:orgid:` MRIs): `19:<a>_<b>@unq.gbl.spaces`, the GUIDs in
/// sorted order. `None` for anyone else (guests, bots).
#[cfg(feature = "calls")]
pub(super) fn one_on_one_chat_id(a: &str, b: &str) -> Option<String> {
    let mut ids = [a.strip_prefix("8:orgid:")?, b.strip_prefix("8:orgid:")?];
    ids.sort_unstable();
    Some(format!("19:{}_{}@unq.gbl.spaces", ids[0], ids[1]))
}

/// The pixel size avatars are decoded to: the largest avatar is 96 logical pixels, which is 192
/// at a scale factor of 2 (what `teams_proto::mt::AVATAR_SIZE` asks the service for).
pub(super) const AVATAR_PX: u32 = 196;

/// The pixel size of the avatars in the chat list, the header and the message rows: they are
/// drawn at 32 logical pixels at most, 64 at a scale factor of 2.
pub(super) const AVATAR_LIST_PX: u32 = 72;

/// The avatar cache key of a person at `px` ([`AVATAR_PX`] or [`AVATAR_LIST_PX`]): the MRI for
/// the list size, `<MRI>@<px>` for the others. Teams' pictures (`team_photo::team_key`) are
/// list-size only.
pub(super) fn avatar_key(mri: &str, px: u32) -> std::borrow::Cow<'_, str> {
    if px == AVATAR_LIST_PX {
        std::borrow::Cow::Borrowed(mri)
    } else {
        std::borrow::Cow::Owned(format!("{mri}@{px}"))
    }
}

/// The largest a message's inline picture is drawn, in logical pixels (the grid; a channel
/// post's card draws it at 360 x 240 at most).
const INLINE_LOGICAL: (f32, f32) = (420.0, 320.0);

/// The window's scale factor in percent before the window has been read: 2, so a picture
/// decoded that early is sharp on any screen (and decoded again once the real factor is known).
pub const DEFAULT_SCALE_PCT: u16 = 200;

/// What a message's inline picture is decoded to at a scale factor of `scale_pct` percent: the
/// largest it is drawn, in physical pixels. At 1 a picture kept in memory takes about 0.5 MB, at
/// 2 about 2.2 MB. A factor below 1 counts as 1, one above 4 as 4.
pub(super) fn inline_box(scale_pct: u16) -> (u32, u32) {
    let scale = f32::from(scale_pct.clamp(100, 400)) / 100.0;
    (
        (INLINE_LOGICAL.0 * scale).ceil() as u32,
        (INLINE_LOGICAL.1 * scale).ceil() as u32,
    )
}

/// True for a stored avatar from before avatars were read at [`AVATAR_PX`] (they were 64 pixels
/// at most): it is shown while the sharper picture is read again. A picture whose longer side is
/// not readable counts as low resolution too.
pub(super) fn avatar_is_low_res(bytes: &[u8]) -> bool {
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok())
        .is_none_or(|(w, h)| w.max(h) <= 64)
}

/// Pictures decoded at the same time. Each decode holds a blocking thread and the full-size
/// picture in memory, so a burst (a chat full of pictures, a slow disk) waits here instead of
/// starting hundreds of threads.
pub(super) const DECODES_AT_ONCE: usize = 3;

static DECODES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(DECODES_AT_ONCE);

/// Runs `decode` on the blocking pool once one of the [`DECODES_AT_ONCE`] places is free. None
/// when the decode panicked.
pub(super) async fn decode_limited<T: Send + 'static>(
    decode: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    // The semaphore is never closed.
    let _permit = DECODES.acquire().await.ok()?;
    tokio::task::spawn_blocking(decode).await.ok()
}

pub(super) fn decode_image(bytes: &[u8], max_w: u32, max_h: u32) -> Option<Pixels> {
    let img = image::load_from_memory(bytes).ok()?;
    let img = if img.width() > max_w || img.height() > max_h {
        img.thumbnail(max_w, max_h)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    Some(Pixels::clone_from_slice(
        rgba.as_raw(),
        rgba.width(),
        rgba.height(),
    ))
}

/// Whether a message of type `message_type` says someone joined or left the chat: the members
/// the app keeps for it are then out of date.
pub(super) fn roster_changed(message_type: &str) -> bool {
    matches!(
        message_type.strip_prefix("ThreadActivity/"),
        Some("AddMember" | "MemberJoined" | "DeleteMember" | "MemberLeft")
    )
}

pub(super) fn system_text(m: &MessageRow) -> Option<String> {
    let t = m.message_type.as_str();
    if t.starts_with("ThreadActivity/") {
        let what = t.trim_start_matches("ThreadActivity/");
        if let Some(said) = activity_with_names(what, &m.content_html) {
            return Some(said);
        }
        Some(
            match what {
                "AddMember" | "MemberJoined" => "A member was added to the chat.",
                "DeleteMember" | "MemberLeft" => "A member left the chat.",
                "TopicUpdate" | "TopicTopicUpdated" | "SpaceTopicUpdated" => {
                    "The name was changed."
                }
                "TopicDescriptionUpdated" => "The description was changed.",
                "ThreadArchivalUpdate" => "The team was archived or restored.",
                "PictureUpdate" => "The picture was changed.",
                "RoleUpdate" => "A member's role was changed.",
                "SpaceThreadChannelAdded" => "A channel was added.",
                "SpaceThreadChannelRenamed" => "A channel was renamed.",
                "SpaceThreadChannelDeleted" => "A channel was deleted.",
                "PinnedItemsUpdate" => "The pinned messages were changed.",
                "AddCustomApp" => "An app was added.",
                // Settings changes ("UpdateFavDefault" and the like) read the same way.
                _ => "The settings were changed.",
            }
            .into(),
        )
    } else if t.starts_with("Event/Call") && missed_call(&m.content_html) {
        Some("Missed call".into())
    } else if t.starts_with("Event/Call") || t.starts_with("RichText/Media_Call") {
        // "Meeting ended · 1h 3m", "Recording: …"; what cannot be read keeps the old words.
        let old = if t.starts_with("Event/Call") {
            "Call"
        } else {
            "Call recording"
        };
        Some(
            super::meeting_cards::summary(t, &m.content_html, &m.conversation_id)
                .unwrap_or_else(|| old.into()),
        )
    } else {
        None
    }
}

/// Whether the content of an `Event/Call` message says the call was missed (nobody answered):
/// a Teams free account does not ring, so its chat's own call-event messages are where a call
/// shows. UNVERIFIED live: the three shapes are the ones Teams and Skype clients write.
fn missed_call(content: &str) -> bool {
    let c = content.to_ascii_lowercase();
    c.contains("<missed")
        || c.contains("type=\"missed\"")
        || c.contains("<calleventtype>callmissed</calleventtype>")
}

/// The sentence of an activity whose content says more than its type: the new name, the
/// channel added or renamed, a pin or an unpin. None when the content does not say it (older
/// shapes keep the plain sentence of [`system_text`]).
fn activity_with_names(what: &str, content: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(content).ok()?;
    let text = |k: &str| {
        v.get(k)
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    match what {
        "TopicUpdate" | "TopicTopicUpdated" | "SpaceTopicUpdated" => Some(format!(
            "The name was changed to \u{201c}{}\u{201d}.",
            text("newValue")?
        )),
        "SpaceThreadChannelAdded" | "SpaceThreadChannelRenamed" => {
            // Both carry the team's channels before and after, as JSON text.
            let list = |k: &str| -> Option<Vec<(String, String)>> {
                let all: serde_json::Value = serde_json::from_str(text(k)?).ok()?;
                Some(
                    all.as_array()?
                        .iter()
                        .filter_map(|c| {
                            Some((
                                c.get("id")?.as_str()?.to_string(),
                                c.get("name")?.as_str()?.trim().to_string(),
                            ))
                        })
                        .collect(),
                )
            };
            let (old, new) = (list("oldValue")?, list("newValue")?);
            if what == "SpaceThreadChannelAdded" {
                let (_, name) = new
                    .iter()
                    .find(|(id, name)| !name.is_empty() && !old.iter().any(|(o, _)| o == id))?;
                Some(format!("The channel \u{201c}{name}\u{201d} was added."))
            } else {
                let (was, now) = new.iter().find_map(|(id, name)| {
                    let (_, was) = old.iter().find(|(o, _)| o == id)?;
                    (was != name && !was.is_empty() && !name.is_empty()).then_some((was, name))
                })?;
                Some(format!(
                    "The channel \u{201c}{was}\u{201d} was renamed to \u{201c}{now}\u{201d}."
                ))
            }
        }
        "PinnedItemsUpdate" => match text("operation")? {
            "pinned" => Some("A message was pinned.".into()),
            "unpinned" => Some("A message was unpinned.".into()),
            _ => None,
        },
        _ => None,
    }
}

/// Whether an MRI is an app or bot (`28:`), not a person.
pub(crate) fn is_bot_mri(mri: &str) -> bool {
    mri.starts_with("28:")
}

/// The members of a chat other than `me`, apps and bots left out: Teams does not name a chat
/// after the Linear app someone added to it. A chat of only apps keeps their names.
pub(super) fn others_of<'a>(members: &'a [String], me: &str) -> Vec<&'a String> {
    let others: Vec<&String> = members.iter().filter(|m| *m != me).collect();
    if others.iter().all(|m| is_bot_mri(m)) {
        return others;
    }
    others.into_iter().filter(|m| !is_bot_mri(m)).collect()
}

/// A chat list title that is never empty. Teams sends no topic for most group chats and no name
/// for the General channel, and a stored title may be blank. A group falls back to its members'
/// names (the first four), a channel to its own name and then "General".
pub(super) fn row_title(kind: ConvKind, title: &str, names: &[String], channel: &str) -> String {
    if !title.trim().is_empty() {
        return title.to_string();
    }
    let members = || {
        names
            .iter()
            .filter(|n| !n.trim().is_empty())
            .take(4)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    };
    let fallback = |joined: String, none: &str| {
        if joined.is_empty() {
            none.into()
        } else {
            joined
        }
    };
    match kind {
        ConvKind::Channel if !channel.trim().is_empty() => channel.to_string(),
        ConvKind::Channel => "General".into(),
        ConvKind::Group => fallback(members(), "Group chat"),
        ConvKind::Meeting => fallback(members(), "Meeting"),
        ConvKind::Notes => "Notes".into(),
        ConvKind::OneOnOne => fallback(members(), "Chat"),
    }
}

/// The title a sync stores for a conversation. `candidates` are the possible names, best first
/// (blank ones are skipped). A channel nobody named yet gets a blank title, not a stand-in:
/// the store keeps the name it already knows for a blank one, and the real name arrives with the
/// team list. Teams sends no name for the General channel, which is why the stand-in "General"
/// must not be stored for any other channel. Other kinds fall back as [`row_title`] does.
pub(super) fn stored_title(
    kind: ConvKind,
    candidates: &[Option<&str>],
    names: &[String],
) -> String {
    let named = candidates
        .iter()
        .flatten()
        .find(|t| !t.trim().is_empty())
        .copied()
        .unwrap_or_default();
    match kind {
        ConvKind::Channel => named.to_string(),
        _ => row_title(kind, named, names, ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    #[test]
    fn inline_pictures_are_decoded_to_their_largest_size_on_screen() {
        assert_eq!(inline_box(100), (420, 320));
        assert_eq!(inline_box(125), (525, 400));
        assert_eq!(inline_box(200), (840, 640));
        // Out of range: never smaller than at 1, never larger than at 4.
        assert_eq!(inline_box(0), (420, 320));
        assert_eq!(inline_box(1000), (1680, 1280));
    }

    #[test]
    fn a_screenshot_decoded_for_a_scale_of_one_fits_the_logical_box() {
        let img = image::RgbaImage::from_pixel(1920, 1080, image::Rgba([10, 20, 30, 255]));
        let mut png = std::io::Cursor::new(Vec::new());
        img.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let (w, h) = inline_box(100);
        let px = decode_image(png.get_ref(), w, h).unwrap();
        assert!(px.width() <= 420 && px.height() <= 320);
        assert_eq!(
            px.width(),
            420,
            "the aspect ratio is kept, the width fills the box"
        );
    }

    #[test]
    fn a_burst_of_decodes_runs_a_few_at_a_time() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (now, peak) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let done = rt.block_on(async {
            let jobs: Vec<_> = (0..40)
                .map(|_| {
                    let (now, peak) = (now.clone(), peak.clone());
                    tokio::spawn(decode_limited(move || {
                        let n = now.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(n, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(5));
                        now.fetch_sub(1, Ordering::SeqCst);
                    }))
                })
                .collect();
            let mut done = 0;
            for j in jobs {
                done += usize::from(j.await.unwrap().is_some());
            }
            done
        });
        assert_eq!(done, 40);
        let peak = peak.load(Ordering::SeqCst);
        assert!((1..=DECODES_AT_ONCE).contains(&peak), "{peak} at once");
    }

    fn png_of(edge: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(edge, edge, image::Rgba([10, 20, 30, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn a_stored_avatar_of_the_old_size_is_read_again_and_a_sharp_one_is_kept() {
        assert!(avatar_is_low_res(&png_of(64)), "the old HR64x64 avatars");
        assert!(avatar_is_low_res(b"not a picture"));
        assert!(!avatar_is_low_res(&png_of(196)));
    }

    #[test]
    fn avatars_decode_to_the_sharp_size_not_the_old_64_pixels() {
        let px = decode_image(&png_of(400), AVATAR_PX, AVATAR_PX).unwrap();
        assert_eq!((px.width(), px.height()), (AVATAR_PX, AVATAR_PX));
        let small = decode_image(&png_of(100), AVATAR_PX, AVATAR_PX).unwrap();
        assert_eq!(small.width(), 100, "never scaled up in memory");
    }

    #[test]
    fn list_avatars_are_decoded_small_and_keyed_apart_from_the_big_ones() {
        let px = decode_image(&png_of(400), AVATAR_LIST_PX, AVATAR_LIST_PX).unwrap();
        assert_eq!((px.width(), px.height()), (AVATAR_LIST_PX, AVATAR_LIST_PX));
        const { assert!(AVATAR_LIST_PX < AVATAR_PX) };
        assert_eq!(avatar_key("8:orgid:a", AVATAR_LIST_PX), "8:orgid:a");
        assert_eq!(avatar_key("8:orgid:a", AVATAR_PX), "8:orgid:a@196");
        assert_ne!(
            avatar_key("8:orgid:a", AVATAR_LIST_PX),
            avatar_key("8:orgid:a", AVATAR_PX)
        );
    }

    #[test]
    fn apps_are_left_out_of_the_members_a_title_is_derived_from() {
        let members: Vec<String> = ["8:orgid:me", "8:orgid:m1", "28:linear", "8:orgid:m2"]
            .map(String::from)
            .into();
        let others = others_of(&members, "8:orgid:me");
        assert_eq!(others, ["8:orgid:m1", "8:orgid:m2"]);
        // A chat of only apps still has something to call it by.
        let only_apps: Vec<String> = ["8:orgid:me", "28:linear"].map(String::from).into();
        assert_eq!(others_of(&only_apps, "8:orgid:me"), ["28:linear"]);
        assert!(is_bot_mri("28:linear") && !is_bot_mri("8:orgid:m1"));
    }

    #[test]
    fn a_blank_group_title_falls_back_to_the_members_then_to_group_chat() {
        let names = ["Ann".to_string(), " ".into(), "Bo".into(), "Cy".into()];
        assert_eq!(row_title(ConvKind::Group, "", &names, ""), "Ann, Bo, Cy");
        assert_eq!(row_title(ConvKind::Group, "  ", &names, ""), "Ann, Bo, Cy");
        assert_eq!(row_title(ConvKind::Group, "", &[], ""), "Group chat");
        assert_eq!(
            row_title(ConvKind::Group, "Planning", &names, ""),
            "Planning"
        );
    }

    #[test]
    fn a_blank_channel_title_falls_back_to_its_name_then_to_general() {
        assert_eq!(row_title(ConvKind::Channel, "", &[], "Roadmap"), "Roadmap");
        assert_eq!(row_title(ConvKind::Channel, " ", &[], ""), "General");
        assert_eq!(row_title(ConvKind::Channel, "Ops", &[], "Roadmap"), "Ops");
    }

    #[test]
    fn a_private_channel_takes_its_name_from_the_next_source_never_general() {
        let none: Option<&str> = None;
        // The team list has no name for it, the thread's topic does.
        assert_eq!(
            stored_title(
                ConvKind::Channel,
                &[none, Some(" "), Some("frontend"), Some("other")],
                &[]
            ),
            "frontend"
        );
        // Nothing names it: blank, so the store keeps what it knows (never the "General" stand-in).
        assert_eq!(stored_title(ConvKind::Channel, &[none, Some("")], &[]), "");
        // The best source wins.
        assert_eq!(
            stored_title(ConvKind::Channel, &[Some("Ops"), Some("frontend")], &[]),
            "Ops"
        );
        // Other kinds keep their fallbacks.
        let names = vec!["Ann".to_string(), "Bo".to_string()];
        assert_eq!(
            stored_title(ConvKind::Group, &[none, Some("")], &names),
            "Ann, Bo"
        );
    }

    use serde_json::{Value, json};

    fn utc_ms(day: u32, h: u32, m: u32) -> i64 {
        Utc.with_ymd_and_hms(2026, 11, day, h, m, 0)
            .unwrap()
            .timestamp_millis()
    }

    #[cfg(feature = "calls")]
    #[test]
    fn a_one_on_one_chat_id_sorts_both_members() {
        let id = one_on_one_chat_id("8:orgid:f74e", "8:orgid:a1b2");
        assert_eq!(id.as_deref(), Some("19:a1b2_f74e@unq.gbl.spaces"));
        assert_eq!(
            one_on_one_members(id.as_deref().unwrap()),
            ["8:orgid:a1b2", "8:orgid:f74e"]
        );
        assert_eq!(one_on_one_chat_id("8:orgid:a1b2", "28:bot"), None);
    }

    #[test]
    fn thread_activity_reads_as_a_sentence() {
        let row = |t: &str| MessageRow {
            id: "m1".into(),
            conversation_id: "19:c@thread.tacv2".into(),
            parent_id: None,
            sender_mri: String::new(),
            sender_name: String::new(),
            compose_ms: 0,
            edited_ms: None,
            deleted: false,
            message_type: t.into(),
            content_html: String::new(),
            client_message_id: None,
            reactions_json: String::new(),
        };
        assert_eq!(
            system_text(&row("ThreadActivity/TopicTopicUpdated")).as_deref(),
            Some("The name was changed.")
        );
        assert_eq!(
            system_text(&row("ThreadActivity/UpdateFavDefault")).as_deref(),
            Some("The settings were changed.")
        );
        assert_eq!(system_text(&row("RichText/Html")), None);
    }

    const ME: &str = "8:orgid:00000000-0000-0000-0000-00000000000a";
    const GUEST: &str = "8:live:.cid.0000000000000001";

    fn people(m: &[&str]) -> Vec<String> {
        m.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_two_person_thread_chat_is_one_on_one_from_its_members_not_its_id() {
        // A chat with a Teams free user is a `19:uni01_…@thread.v2` thread (kind Group).
        let peer = direct_peer_of(ConvKind::Group, false, false, &people(&[ME, GUEST]), ME);
        assert_eq!(peer.as_deref(), Some(GUEST));
        // The aggregator's own flag counts even when the chat has a name.
        let flagged = direct_peer_of(ConvKind::Group, true, true, &people(&[ME, GUEST]), ME);
        assert_eq!(flagged.as_deref(), Some(GUEST));
        // A named group of two, three people, a bot, a channel, a meeting: not a 1:1 chat.
        assert_eq!(
            direct_peer_of(ConvKind::Group, true, false, &people(&[ME, GUEST]), ME),
            None
        );
        let three = people(&[ME, GUEST, "8:orgid:00000000-0000-0000-0000-00000000000b"]);
        assert_eq!(
            direct_peer_of(ConvKind::Group, false, false, &three, ME),
            None
        );
        assert_eq!(
            direct_peer_of(ConvKind::Group, false, false, &people(&[ME, "28:bot"]), ME),
            None
        );
        assert_eq!(
            direct_peer_of(ConvKind::Channel, false, true, &people(&[ME, GUEST]), ME),
            None
        );
        assert_eq!(
            direct_peer_of(ConvKind::Meeting, false, true, &people(&[ME, GUEST]), ME),
            None
        );
        assert_eq!(
            direct_peer_of(ConvKind::Group, false, false, &people(&[ME]), ME),
            None
        );
    }

    #[cfg(feature = "calls")]
    #[test]
    fn a_remembered_one_on_one_thread_gets_the_call_buttons_and_a_peer() {
        let chat = "19:uni01_testchatremembered@thread.v2";
        assert!(!is_known_direct(chat));
        assert_eq!(direct_peer(chat, ME), None);
        note_direct_chat(chat, Some(GUEST.into()));
        assert!(is_known_direct(chat));
        assert_eq!(direct_peer(chat, ME).as_deref(), Some(GUEST));
        // The chat grew into a group (or was renamed): it is forgotten.
        note_direct_chat(chat, None);
        assert!(!is_known_direct(chat));
        // An `@unq.gbl.spaces` id still names its two people.
        let unq = "19:aaa_bbb@unq.gbl.spaces";
        assert_eq!(
            direct_peer(unq, "8:orgid:aaa").as_deref(),
            Some("8:orgid:bbb")
        );
    }

    #[test]
    fn a_missed_call_event_reads_as_a_missed_call() {
        let row = |content: &str| MessageRow {
            id: "m1".into(),
            conversation_id: "19:uni01_x@thread.v2".into(),
            parent_id: None,
            sender_mri: GUEST.into(),
            sender_name: "Sam Example".into(),
            compose_ms: 1,
            edited_ms: None,
            deleted: false,
            message_type: "Event/Call".into(),
            content_html: content.into(),
            client_message_id: None,
            reactions_json: String::new(),
        };
        for content in [
            "<partlist type=\"missed\" alt=\"\"><part identity=\"8:live:x\"><name>Sam</name></part></partlist>",
            "<missed/><partlist alt=\"\"></partlist>",
            "<callEventType>callMissed</callEventType>\n<callId>c-1</callId>",
        ] {
            assert_eq!(
                system_text(&row(content)).as_deref(),
                Some("Missed call"),
                "{content}"
            );
        }
        // An ended call keeps its own line.
        let ended = "<ended/><partlist alt=\"\" count=\"1\"></partlist><callEventType>callEnded</callEventType>";
        assert_ne!(system_text(&row(ended)).as_deref(), Some("Missed call"));
    }

    #[test]
    fn a_member_added_or_gone_changes_the_roster() {
        for t in ["AddMember", "MemberJoined", "DeleteMember", "MemberLeft"] {
            assert!(roster_changed(&format!("ThreadActivity/{t}")), "{t}");
        }
        assert!(!roster_changed("ThreadActivity/TopicUpdate"));
        assert!(!roster_changed("RichText/Html"));
    }

    #[test]
    fn an_activity_names_what_changed_when_its_content_says_it() {
        let row = |t: &str, content: &str| MessageRow {
            id: "m1".into(),
            conversation_id: "19:c@thread.tacv2".into(),
            parent_id: None,
            sender_mri: String::new(),
            sender_name: String::new(),
            compose_ms: 0,
            edited_ms: None,
            deleted: false,
            message_type: format!("ThreadActivity/{t}"),
            content_html: content.into(),
            client_message_id: None,
            reactions_json: String::new(),
        };
        let said = |t: &str, content: &str| system_text(&row(t, content)).unwrap();
        assert_eq!(
            said(
                "TopicTopicUpdated",
                r#"{"oldValue":"Old","newValue":"Incidents","user":"8:orgid:a"}"#
            ),
            "The name was changed to \u{201c}Incidents\u{201d}."
        );
        assert_eq!(
            said(
                "SpaceTopicUpdated",
                r#"{"oldValue":"a","newValue":"alerts","user":"28:app:b"}"#
            ),
            "The name was changed to \u{201c}alerts\u{201d}."
        );
        let channels = |list: &[(&str, &str)]| {
            serde_json::to_string(
                &list
                    .iter()
                    .map(|(id, name)| serde_json::json!({"id": id, "name": name, "isdeleted": false}))
                    .collect::<Vec<_>>(),
            )
            .unwrap()
        };
        let change = |old: &[(&str, &str)], new: &[(&str, &str)]| {
            serde_json::json!({"oldValue": channels(old), "newValue": channels(new), "user": "8:orgid:a"})
                .to_string()
        };
        assert_eq!(
            said(
                "SpaceThreadChannelAdded",
                &change(
                    &[("19:a", "General")],
                    &[("19:a", "General"), ("19:b", "القهوة")]
                )
            ),
            "The channel \u{201c}القهوة\u{201d} was added."
        );
        assert_eq!(
            said(
                "SpaceThreadChannelRenamed",
                &change(
                    &[("19:a", "General"), ("19:b", "docs")],
                    &[("19:a", "General"), ("19:b", "documentation")]
                )
            ),
            "The channel \u{201c}docs\u{201d} was renamed to \u{201c}documentation\u{201d}."
        );
        assert_eq!(
            said(
                "PinnedItemsUpdate",
                r#"{"eventtime":1,"userId":"8:orgid:a","operation":"pinned"}"#
            ),
            "A message was pinned."
        );
        assert_eq!(
            said(
                "PinnedItemsUpdate",
                r#"{"eventtime":1,"userId":"8:orgid:a","operation":"unpinned"}"#
            ),
            "A message was unpinned."
        );
        // Shapes that say nothing more keep the sentence of their type.
        assert_eq!(
            said(
                "AddCustomApp",
                "<AddCustomApp><eventtime>1</eventtime></AddCustomApp>"
            ),
            "An app was added."
        );
        assert_eq!(
            said("SpaceThreadChannelAdded", "{}"),
            "A channel was added."
        );
        assert_eq!(
            said("TopicUpdate", "<topicupdate><value>x</value></topicupdate>"),
            "The name was changed to \u{201c}x\u{201d}."
        );
        assert_eq!(
            said(
                "TopicUpdate",
                "<topicupdate><eventtime>1</eventtime><initiator>8:orgid:a</initiator><value>R&amp;D &lt;core&gt;</value></topicupdate>"
            ),
            "The name was changed to \u{201c}R&D <core>\u{201d}."
        );
        assert_eq!(
            said(
                "TopicUpdate",
                "<topicupdate><eventtime>1</eventtime><initiator>8:orgid:a</initiator><value></value></topicupdate>"
            ),
            "The name was removed."
        );
    }

    #[test]
    fn my_own_preview_follows_the_direction_of_my_text_not_of_you() {
        assert!(preview_is_rtl("You: حاضر"));
        assert!(preview_is_rtl("حاضر"));
        assert!(!preview_is_rtl("You: ok حاضر"));
        assert!(!preview_is_rtl("You: 👍"));
    }

    #[test]
    fn a_deleted_last_message_reads_as_deleted_in_the_chat_list() {
        let me = "8:orgid:aaaa-1";
        let last = |from: &str, content: &str, props: serde_json::Value| {
            let c = teams_proto::model::conversation_from_json(&serde_json::json!({
                "id": "19:abc@thread.v2",
                "lastMessage": {"id": "1795001078052", "from": from, "messagetype": "RichText/Html",
                    "composetime": "2026-11-18T11:24:38Z", "content": content, "properties": props},
            }))
            .unwrap();
            c.last_message.unwrap()
        };
        let live = last(me, "<p>old text</p>", serde_json::json!({}));
        assert_eq!(preview_of(&live, me), "You: old text");

        // The server's last message already carries the delete time (fresh start / sync).
        let gone = last(me, "", serde_json::json!({"deletetime": "1795001099999"}));
        assert_eq!(preview_of(&gone, me), "You: This message has been deleted.");
        let theirs = last(
            "8:orgid:bbbb-2",
            "<p>old text</p>",
            serde_json::json!({"deletetime": "1795001099999"}),
        );
        assert_eq!(preview_of(&theirs, me), "This message has been deleted.");

        // Emptied content without a delete time is the same thing.
        let emptied = last(me, "", serde_json::json!({}));
        assert_eq!(
            preview_of(&emptied, me),
            "You: This message has been deleted."
        );
    }

    #[test]
    fn the_chat_list_time_is_in_the_chosen_zone() {
        let cairo = Some(Tz::Africa__Cairo);
        let now = utc_ms(19, 12, 0);
        // 08:00 UTC is 10:00 in Cairo; the clock pattern is the shared one (24 or 12 hour).
        let at = utc_ms(19, 8, 0);
        let utc = chat_time_at(Some(Tz::UTC), now, at);
        let eg = chat_time_at(cairo, now, at);
        assert!(utc.starts_with("08:00") || utc.starts_with("8:00"), "{utc}");
        assert!(eg.starts_with("10:00"), "{eg}");
        assert_eq!(chat_time_at(cairo, now, 0), "");
    }

    #[test]
    fn a_quote_time_has_the_full_date_and_the_clock_in_the_chosen_zone() {
        // 2023-11-14 22:13 UTC is 2023-11-15 00:13 in Cairo (UTC+2).
        let at = 1_700_000_000_000;
        let utc = quote_time_at(Some(Tz::UTC), at);
        let eg = quote_time_at(Some(Tz::Africa__Cairo), at);
        assert!(utc.contains("2023"), "{utc}");
        assert!(utc.contains("10:13") || utc.contains("22:13"), "{utc}");
        assert!(eg.contains("12:13") || eg.contains("00:13"), "{eg}");
        assert_eq!(quote_time_at(Some(Tz::UTC), 0), "");
    }

    #[test]
    fn a_meeting_day_names_the_month_and_the_year_only_when_it_differs() {
        let cairo = Some(Tz::Africa__Cairo);
        let now = utc_ms(19, 12, 0);
        assert_eq!(
            meeting_day_at(Some(Tz::UTC), now, utc_ms(10, 9, 0)),
            "Nov 10"
        );
        // 23:00 UTC on the 9th is already the 10th in Cairo.
        assert_eq!(meeting_day_at(cairo, now, utc_ms(9, 23, 0)), "Nov 10");
        let last_year = Utc
            .with_ymd_and_hms(2025, 3, 4, 9, 0, 0)
            .unwrap()
            .timestamp_millis();
        assert_eq!(meeting_day_at(Some(Tz::UTC), now, last_year), "Mar 4, 2025");
        assert_eq!(meeting_day_at(Some(Tz::UTC), now, 0), "");
    }

    #[test]
    fn a_post_time_names_the_day_unless_it_is_today() {
        let utc = Some(Tz::UTC);
        // Thursday, November 19th at noon.
        let now = utc_ms(19, 12, 0);
        let clock = |ms: i64| formats::time_of(&formats::local_in(utc, ms).unwrap());
        let today = utc_ms(19, 9, 18);
        assert_eq!(post_time_at(utc, now, today), clock(today));
        let yesterday = utc_ms(18, 13, 20);
        assert_eq!(
            post_time_at(utc, now, yesterday),
            format!("Yesterday {}", clock(yesterday))
        );
        // Monday of the same week: the weekday.
        let monday = utc_ms(16, 13, 20);
        assert_eq!(
            post_time_at(utc, now, monday),
            format!("Monday {}", clock(monday))
        );
        // Older: the short date ("11/12 9:18 AM"), with the year once it is another year.
        let older = utc_ms(12, 9, 18);
        let t = formats::local_in(utc, older).unwrap();
        assert_eq!(
            post_time_at(utc, now, older),
            format!(
                "{} {}",
                t.format(formats::date_pattern(false)),
                clock(older)
            )
        );
        let last_year = Utc
            .with_ymd_and_hms(2025, 11, 12, 9, 18, 0)
            .unwrap()
            .timestamp_millis();
        let t = formats::local_in(utc, last_year).unwrap();
        assert_eq!(
            post_time_at(utc, now, last_year),
            format!(
                "{} {}",
                t.format(formats::date_pattern(true)),
                clock(last_year)
            )
        );
        assert_eq!(post_time_at(utc, now, 0), "");
    }

    #[test]
    fn the_day_of_a_time_follows_the_zone() {
        let cairo = Some(Tz::Africa__Cairo);
        // 23:00 UTC on the 18th is 01:00 on the 19th in Cairo.
        let at = utc_ms(18, 23, 0);
        let now = utc_ms(19, 12, 0);
        assert_eq!(chat_time_at(Some(Tz::UTC), now, at), "Yesterday");
        assert!(chat_time_at(cairo, now, at).contains("1:00"));
        assert_eq!(day_label_at(Some(Tz::UTC), now, at), "Yesterday");
        assert_eq!(day_label_at(cairo, now, at), "Today");
        // Two messages 30 minutes apart either side of UTC midnight.
        let (a, b) = (utc_ms(18, 23, 45), utc_ms(19, 0, 15));
        assert!(!same_day_in(Some(Tz::UTC), a, b));
        assert!(same_day_in(cairo, a, b));
    }

    fn stored(importance: Option<&str>) -> Value {
        let mut v = json!({
            "id": "1795001078052",
            "conversationLink": "https://emea.ng.msg.teams.microsoft.com/v1/users/ME/conversations/19:abc@thread.v2",
            "from": "https://emea.ng.msg.teams.microsoft.com/v1/users/ME/contacts/8:orgid:11111111-2222-3333-4444-555555555555",
            "imdisplayname": "Sara",
            "composetime": "2026-11-18T11:24:38.0520781Z",
            "messagetype": "RichText/Html",
            "content": "<p>hi</p>",
            "properties": {}
        });
        if let Some(i) = importance {
            v["properties"]["importance"] = json!(i);
        }
        let m = teams_proto::model::message_from_json(&v, "").unwrap();
        serde_json::from_str(&row_from_message(&m, None).reactions_json).unwrap()
    }

    #[test]
    fn an_incoming_importance_is_kept_with_the_message() {
        assert_eq!(stored(Some("high"))["i"], "high");
        assert_eq!(stored(Some("urgent"))["i"], "urgent");
        assert_eq!(stored(None)["i"], "");
    }
}
