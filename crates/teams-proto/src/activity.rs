//! Activity feed: the system conversation `48:notifications` (mentions, replies, reactions, …).

use crate::chatsvc::{encode_conversation, horizon_value};
use crate::client::Client;
use crate::endpoints::Endpoint;
use crate::error::{Error, Result};
use crate::reqlog::Expected;
use crate::time::{now_ms, parse_iso_ms};
use reqwest::Method;
use serde_json::{Value, json};

const FEED: &str = "48:notifications";
const MENTIONS: &str = "48:mentions";
/// [`Client::activity_newer_than`]: the size of a page, and the most items and pages it reads.
const COUNT_PAGE: u32 = 200;
const COUNT_MAX_ITEMS: usize = 600;
const COUNT_MAX_PAGES: usize = 6;

/// What kind of activity a feed row announces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivityKind {
    Mention,
    Reply,
    /// A reaction to one of our messages; `emoji_key` is e.g. `like` or `heart`.
    Reaction {
        emoji_key: String,
    },
    EveryoneMention,
    TeamMention,
    ChannelMention,
    TagMention,
    MissedCall,
    ChannelNewMessage,
    Meeting,
    App,
    /// An activity type this client does not know, kept verbatim.
    Other(String),
}

impl ActivityKind {
    /// Builds the kind from the `activityType` / `activitySubtype` strings (case-insensitive).
    pub fn parse(activity_type: &str, subtype: &str) -> Self {
        let t = activity_type.to_ascii_lowercase();
        let s = subtype.to_ascii_lowercase();
        match t.as_str() {
            // Live rows use `mentionInChat` / `reactionInChat` / `follow`; the subtype says which flavour.
            t if t.starts_with("mention") => match s.as_str() {
                "everyone" => Self::EveryoneMention,
                "team" => Self::TeamMention,
                "channel" => Self::ChannelMention,
                "tag" => Self::TagMention,
                _ => Self::Mention,
            },
            t if t.starts_with("reply") => Self::Reply,
            t if t.starts_with("reaction") => Self::Reaction {
                emoji_key: if s.is_empty() { "like".into() } else { s },
            },
            "follow" if s == "channelnewmessage" => Self::ChannelNewMessage,
            "everyonemention" => Self::EveryoneMention,
            "teammention" => Self::TeamMention,
            "channelmention" => Self::ChannelMention,
            "tagmention" => Self::TagMention,
            "missedcall" => Self::MissedCall,
            "channelnewmessage" => Self::ChannelNewMessage,
            t if t.starts_with("meeting") => Self::Meeting,
            t if t.starts_with("app") => Self::App,
            _ => Self::Other(activity_type.to_string()),
        }
    }

    /// True for every flavour of "someone mentioned you".
    pub fn is_mention(&self) -> bool {
        matches!(
            self,
            Self::Mention
                | Self::EveryoneMention
                | Self::TeamMention
                | Self::ChannelMention
                | Self::TagMention
        )
    }
}

/// One row of the Activity feed.
#[derive(Debug, Clone, PartialEq)]
pub struct ActivityItem {
    /// Id of the notification message (used to mark it read).
    pub id: String,
    pub kind: ActivityKind,
    pub source_thread_id: String,
    pub source_message_id: String,
    pub source_reply_chain_id: String,
    pub actor_mri: String,
    pub actor_name: String,
    /// Chat topic or `Team > channel` path of the source thread.
    pub thread_topic: String,
    pub preview: String,
    pub timestamp_ms: i64,
    pub is_read: bool,
}

/// Which items the Activity list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityFilter {
    All,
    Unread,
    Mentions,
    TagMentions,
}

/// Applies a filter, keeping the order.
pub fn filter(items: &[ActivityItem], f: ActivityFilter) -> Vec<ActivityItem> {
    items
        .iter()
        .filter(|i| match f {
            ActivityFilter::All => true,
            ActivityFilter::Unread => !i.is_read,
            ActivityFilter::Mentions => i.kind.is_mention(),
            ActivityFilter::TagMentions => i.kind == ActivityKind::TagMention,
        })
        .cloned()
        .collect()
}

/// A string field; numeric ids (the live feed sends `sourceMessageId` as a number) are stringified.
fn str_of(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// `properties.activity` is an object or a JSON-encoded string.
fn activity_object(row: &Value) -> Option<Value> {
    match row.pointer("/properties/activity")? {
        Value::String(s) => serde_json::from_str(s).ok().filter(Value::is_object),
        v if v.is_object() => Some(v.clone()),
        _ => None,
    }
}

fn is_read(row: &Value) -> bool {
    match row.pointer("/properties/isread") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

/// Parses a `messages` response (or a bare array of rows) into items, newest first.
/// Rows without an activity payload are skipped.
pub fn parse_activity(v: &Value) -> Vec<ActivityItem> {
    let rows = v.get("messages").unwrap_or(v);
    let mut items: Vec<ActivityItem> = rows
        .as_array()
        .map(|a| a.iter().filter_map(item_from_row).collect())
        .unwrap_or_default();
    items.sort_by_key(|i| std::cmp::Reverse(i.timestamp_ms));
    items
}

/// One page of the feed.
#[derive(Debug, Default)]
pub struct ActivityPage {
    /// The page's items, newest first.
    pub items: Vec<ActivityItem>,
    /// The link to the next older page (`_metadata.backwardLink`), when there is one.
    pub older: Option<String>,
}

fn parse_activity_page(v: &Value) -> ActivityPage {
    ActivityPage {
        items: parse_activity(v),
        older: v
            .pointer("/_metadata/backwardLink")
            .and_then(Value::as_str)
            .filter(|l| !l.is_empty())
            .map(str::to_owned),
    }
}

/// Collects the feed from `first_url` (`fetch` gives a URL's JSON) back to the read position
/// `read_ms`, following `_metadata.backwardLink`. Stops at the first page that reaches the
/// position, when there is no older page, after `COUNT_MAX_ITEMS` items or `COUNT_MAX_PAGES`
/// requests, or when a page adds nothing new (a link that points back).
async fn collect_activity<F, Fut>(
    first_url: String,
    read_ms: i64,
    mut fetch: F,
) -> Result<Vec<ActivityItem>>
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = Result<Value>>,
{
    let mut out: Vec<ActivityItem> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut url = first_url;
    for _ in 0..COUNT_MAX_PAGES {
        let page = parse_activity_page(&fetch(url).await?);
        let before = out.len();
        let reached = page.items.iter().any(|i| i.timestamp_ms <= read_ms);
        out.extend(page.items.into_iter().filter(|i| seen.insert(i.id.clone())));
        if reached || out.len() >= COUNT_MAX_ITEMS || out.len() == before {
            break;
        }
        match page.older {
            Some(next) => url = next,
            None => break,
        }
    }
    out.retain(|i| i.timestamp_ms > read_ms);
    out.truncate(COUNT_MAX_ITEMS);
    Ok(out)
}

fn item_from_row(row: &Value) -> Option<ActivityItem> {
    let a = activity_object(row)?;
    let activity_type = str_of(&a, "activityType");
    if activity_type.is_empty() {
        return None;
    }
    let id = str_of(row, "id");
    let timestamp_ms = parse_iso_ms(&str_of(&a, "activityTimestamp"))
        .or_else(|| parse_iso_ms(&str_of(row, "composetime")))
        .or_else(|| parse_iso_ms(&str_of(row, "originalarrivaltime")))
        .or_else(|| id.parse().ok())
        .unwrap_or(0);
    Some(ActivityItem {
        id,
        kind: ActivityKind::parse(&activity_type, &str_of(&a, "activitySubtype")),
        source_thread_id: str_of(&a, "sourceThreadId"),
        source_message_id: str_of(&a, "sourceMessageId"),
        source_reply_chain_id: str_of(&a, "sourceReplyChainId"),
        actor_mri: str_of(&a, "sourceUserId"),
        actor_name: str_of(&a, "sourceUserImDisplayName"),
        thread_topic: str_of(&a, "sourceThreadTopic"),
        preview: str_of(&a, "messagePreview"),
        timestamp_ms,
        is_read: is_read(row),
    })
}

/// True for the answer Teams free gives while the feed's thread does not exist yet: `404` with
/// subCode `LocationLookupFailed` (the thread behind `48:notifications` is created on the first
/// activity). That is an empty feed, not a failure.
pub fn is_missing_feed(err: &Error) -> bool {
    matches!(err, Error::Status { status, body, .. } if missing_feed_answer(*status, body))
}

/// [`is_missing_feed`] for an answer that is not an error yet: the request log writes it at
/// `debug` (the caller expects it, [`crate::reqlog::Req::expect`]).
fn missing_feed_answer(status: u16, body: &str) -> bool {
    status == 404 && body.contains("LocationLookupFailed")
}

/// Teams free answers 404 for the feed's conversation until its thread exists, whatever the
/// body says: the caller reads that as "nothing was read".
fn any_404(status: u16, _body: &str) -> bool {
    status == 404
}

/// Body of the per-item `isread` property update.
pub fn mark_read_body(read: bool) -> Value {
    json!({ "isread": if read { "true" } else { "false" } })
}

/// The "Mark all as read" bookmark (`consumptionHorizonBookmark`) that covers the whole feed at
/// `now_ms`. Not a read position: see [`feed_read_body`].
pub fn all_read_horizon(now_ms: i64) -> String {
    format!("0;{now_ms};0")
}

/// The newest item of the feed: the one that arrived last (ids are arrival times).
pub fn newest(items: &[ActivityItem]) -> Option<&ActivityItem> {
    items
        .iter()
        .max_by_key(|i| (i.id.parse::<i64>().unwrap_or(0), i.timestamp_ms))
}

/// Body that moves the feed's read position (`consumptionhorizon`) to `item`, in the form a
/// chat's read uses. Its first field is the arrival id of the last read item: with 0 there (what
/// was sent before) the service never moved the position.
pub fn feed_read_body(item: &ActivityItem) -> Value {
    json!({ "consumptionhorizon": horizon_value(&item.id, item.timestamp_ms, &item.id) })
}

/// The outcome of a write for the log: no text of the answer.
fn outcome(r: &Result<Value>) -> String {
    match r {
        Ok(_) => "accepted".into(),
        Err(Error::Status { status, .. }) => format!("HTTP {status}"),
        Err(_) => "no answer".into(),
    }
}

/// Where the feed has been read up to, from the `48:notifications` conversation. The other Teams
/// clients move this read position instead of flagging each item, so items at or before it count
/// as read. The property is `<last read id>;<read time ms>;<client message id>`; the read time is
/// used, and the id (an arrival time) when the read time is missing. 0 when nothing was read.
pub fn feed_read_horizon_ms(conversation: &Value) -> i64 {
    conversation
        .pointer("/properties/consumptionhorizon")
        .and_then(Value::as_str)
        .map(|h| {
            let mut parts = h.split(';').map(|p| p.parse::<i64>().unwrap_or(0));
            let last_read_id = parts.next().unwrap_or(0);
            parts.next().filter(|t| *t > 0).unwrap_or(last_read_id)
        })
        .unwrap_or(0)
}

impl Client {
    async fn system_conv_url(&self, conversation: &str) -> String {
        format!(
            "{}/v1/users/ME/conversations/{}",
            self.chat_service().await,
            encode_conversation(conversation)
        )
    }

    async fn system_feed_url(&self, conv: &str, page_size: u32) -> String {
        format!(
            "{}/messages?view=msnp24Equivalent|supportsMessageProperties&pageSize={page_size}&startTime=1",
            self.system_conv_url(conv).await
        )
    }

    async fn system_feed(&self, conv: &str, page_size: u32) -> Result<Value> {
        let url = self.system_feed_url(conv, page_size).await;
        // The Activity feed reads a missing thread as an empty feed ([`Client::activity`]), so
        // that answer is no warning in the log. The other system conversations keep theirs.
        let expected: Option<Expected> = if conv == FEED {
            Some(missing_feed_answer)
        } else {
            None
        };
        self.json_expecting(Endpoint::MessageList, Method::GET, &url, None, expected)
            .await
    }

    /// Reads the newest `page_size` Activity items, newest first.
    pub async fn activity(&self, page_size: u32) -> Result<Vec<ActivityItem>> {
        Ok(self.activity_page(page_size).await?.items)
    }

    /// [`Client::activity`] with the link to the older items.
    pub async fn activity_page(&self, page_size: u32) -> Result<ActivityPage> {
        match self.system_feed(FEED, page_size).await {
            Ok(v) => Ok(parse_activity_page(&v)),
            // Teams free: the feed's thread exists after the first activity.
            Err(e) if is_missing_feed(&e) => Ok(ActivityPage::default()),
            Err(e) => Err(e),
        }
    }

    /// The items newer than the read position `read_ms`, newest first, at most 600: what the
    /// unread count needs when one page of the feed does not reach the position.
    pub async fn activity_newer_than(&self, read_ms: i64) -> Result<Vec<ActivityItem>> {
        let first = self.system_feed_url(FEED, COUNT_PAGE).await;
        collect_activity(first, read_ms, |url| async move {
            self.json(Endpoint::MessageList, Method::GET, &url, None)
                .await
        })
        .await
    }

    /// Reads how far the feed has been read, on any Teams client (see [`feed_read_horizon_ms`]).
    pub async fn activity_read_horizon(&self) -> Result<i64> {
        let url = format!("{}?view=msnp24Equivalent", self.system_conv_url(FEED).await);
        // The answers the `Err` arm below turns into 0 are no warning in the request log.
        let expected: Expected = if self.is_personal() {
            any_404
        } else {
            missing_feed_answer
        };
        match self
            .json_expecting(
                Endpoint::ConversationGet,
                Method::GET,
                &url,
                None,
                Some(expected),
            )
            .await
        {
            Ok(v) => Ok(feed_read_horizon_ms(&v)),
            // Teams free answers 404 until the feed's thread exists: nothing was read.
            Err(e)
                if is_missing_feed(&e)
                    || (self.is_personal() && matches!(e, Error::Status { status: 404, .. })) =>
            {
                Ok(0)
            }
            Err(e) => Err(e),
        }
    }

    /// Reads the `48:mentions` system conversation, parsed as activity rows where it has them.
    /// Teams free answers 501 "feature not flighted" for it, so a personal account's mentions are
    /// the mention rows of the main feed.
    pub async fn mentions(&self, page_size: u32) -> Result<Vec<ActivityItem>> {
        if self.is_personal() {
            return Ok(filter(
                &self.activity(page_size).await?,
                ActivityFilter::Mentions,
            ));
        }
        let v = self.system_feed(MENTIONS, page_size).await?;
        Ok(parse_activity(&v))
    }

    /// Marks one Activity item read or unread.
    pub async fn mark_activity_read(&self, item_id: &str, read: bool) -> Result<()> {
        let url = format!(
            "{}/messages/{item_id}/properties?name=isread",
            self.system_conv_url(FEED).await
        );
        self.json(
            Endpoint::MessageSetProperty,
            Method::PUT,
            &url,
            Some(&mark_read_body(read)),
        )
        .await
        .map(|_| ())
    }

    /// Marks the whole feed read: the bookmark (documented by rusty-teams) goes to now and the
    /// read position to `newest`, the feed's newest item ([`newest`]). An empty feed has no
    /// position to move to. That this moves the position in the other Teams clients is UNVERIFIED
    /// (docs/protocol.md, "Activity feed read position").
    pub async fn mark_all_activity_read(&self, newest: Option<&ActivityItem>) -> Result<()> {
        let base = self.system_conv_url(FEED).await;
        let now = now_ms();
        let url = format!("{base}/properties?name=consumptionHorizonBookmark");
        let body = json!({ "consumptionHorizonBookmark": all_read_horizon(now) });
        self.json(
            Endpoint::ConversationSetProperty,
            Method::PUT,
            &url,
            Some(&body),
        )
        .await?;
        let Some(item) = newest else {
            return Ok(());
        };
        let url = format!("{base}/properties?name=consumptionhorizon");
        let r = self
            .json(
                Endpoint::ConversationSetProperty,
                Method::PUT,
                &url,
                Some(&feed_read_body(item)),
            )
            .await;
        tracing::info!(
            item = %item.id,
            read_ms = item.timestamp_ms,
            outcome = %outcome(&r),
            "activity read position write"
        );
        r.map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, ts: &str, isread: Value, activity: Value) -> Value {
        json!({
            "id": id,
            "type": "Message",
            "messagetype": "Text",
            "composetime": ts,
            "properties": { "isread": isread, "activity": activity }
        })
    }

    fn act(kind: &str, sub: &str) -> Value {
        json!({
            "activityType": kind,
            "activitySubtype": sub,
            "sourceThreadId": "19:abc123@thread.v2",
            "sourceMessageId": "1795000000001",
            "sourceReplyChainId": "1795000000000",
            "sourceUserId": "8:orgid:11111111-2222-3333-4444-555555555555",
            "sourceUserImDisplayName": "Alex Example",
            "sourceThreadTopic": "Project Orchid",
            "messagePreview": "hello there",
            "activityTimestamp": "2026-11-18T10:00:00.5Z"
        })
    }

    fn kind_of(kind: &str, sub: &str) -> ActivityKind {
        let v =
            json!({"messages": [row("1", "2026-11-18T10:00:00Z", json!("false"), act(kind, sub))]});
        parse_activity(&v).remove(0).kind
    }

    #[test]
    fn parses_each_kind() {
        use ActivityKind::*;
        assert_eq!(kind_of("mention", ""), Mention);
        assert_eq!(kind_of("mentionInChat", "person"), Mention);
        assert_eq!(kind_of("mentionInChat", "everyone"), EveryoneMention);
        assert_eq!(
            kind_of("reactionInChat", "laugh"),
            Reaction {
                emoji_key: "laugh".into()
            }
        );
        assert_eq!(kind_of("follow", "channelNewMessage"), ChannelNewMessage);
        assert_eq!(kind_of("reply", ""), Reply);
        assert_eq!(
            kind_of("reaction", "heart"),
            Reaction {
                emoji_key: "heart".into()
            }
        );
        assert_eq!(kind_of("everyoneMention", ""), EveryoneMention);
        assert_eq!(kind_of("teamMention", ""), TeamMention);
        assert_eq!(kind_of("channelMention", ""), ChannelMention);
        assert_eq!(kind_of("tagMention", ""), TagMention);
        assert_eq!(kind_of("mention", "tag"), TagMention);
        assert_eq!(kind_of("missedCall", ""), MissedCall);
        assert_eq!(kind_of("channelNewMessage", ""), ChannelNewMessage);
        assert_eq!(kind_of("meetingStarted", ""), Meeting);
        assert_eq!(kind_of("appNotification", ""), App);
        assert_eq!(kind_of("somethingNew", ""), Other("somethingNew".into()));
    }

    #[test]
    fn parses_fields() {
        let v = json!({"messages": [row("1795", "2026-11-18T10:00:00Z", json!("true"), act("mention", ""))]});
        let i = &parse_activity(&v)[0];
        assert_eq!(i.id, "1795");
        assert_eq!(i.source_thread_id, "19:abc123@thread.v2");
        assert_eq!(i.source_message_id, "1795000000001");
        assert_eq!(i.source_reply_chain_id, "1795000000000");
        assert_eq!(i.actor_mri, "8:orgid:11111111-2222-3333-4444-555555555555");
        assert_eq!(i.actor_name, "Alex Example");
        assert_eq!(i.thread_topic, "Project Orchid");
        assert_eq!(i.preview, "hello there");
        assert_eq!(
            i.timestamp_ms,
            parse_iso_ms("2026-11-18T10:00:00.5Z").unwrap()
        );
        assert!(i.is_read);
    }

    /// Shape observed on the live feed: numeric ids, `activityContext`, chat-scoped type names.
    #[test]
    fn live_shape_with_numeric_ids() {
        let v = json!({"messages": [{
            "id": "1795016964779",
            "messagetype": "Text",
            "composetime": "2026-11-18T15:49:24.7790000Z",
            "properties": {
                "isread": "false",
                "activity": {
                    "activityId": 1795016964779_i64,
                    "activityType": "reactionInChat",
                    "activitySubtype": "heart",
                    "activityTimestamp": "2026-11-18T15:49:24.044Z",
                    "activityContext": {"heart": "x", "activityVersion": "1"},
                    "messagePreview": "ok",
                    "sourceMessageId": 1795016000000_i64,
                    "sourceReplyChainId": 1795016000000_i64,
                    "sourceThreadId": "19:abc123@thread.v2",
                    "sourceThreadType": "chat",
                    "sourceUserId": "8:orgid:11111111-2222-3333-4444-555555555555",
                    "sourceUserImDisplayName": "Alex Example",
                    "targetUserId": "8:orgid:66666666-7777-8888-9999-000000000000"
                }
            }
        }]});
        let i = &parse_activity(&v)[0];
        assert_eq!(
            i.kind,
            ActivityKind::Reaction {
                emoji_key: "heart".into()
            }
        );
        assert_eq!(i.source_message_id, "1795016000000");
        assert_eq!(i.source_reply_chain_id, "1795016000000");
        assert_eq!(i.thread_topic, "");
        assert!(!i.is_read);
        assert_eq!(
            i.timestamp_ms,
            parse_iso_ms("2026-11-18T15:49:24.044Z").unwrap()
        );
    }

    /// Rows of `48:mentions` carry the same payload with `activityType: "mentions"`.
    #[test]
    fn mentions_feed_rows() {
        let mut a = act("mentions", "mention");
        a["activityReason"] = json!("mention");
        a["threadParticipants"] = json!(["8:orgid:1", "8:orgid:2"]);
        let v = json!({"messages": [row("1", "2026-11-17T13:55:44.166Z", json!("True"), a)]});
        let items = parse_activity(&v);
        assert_eq!(items[0].kind, ActivityKind::Mention);
        assert!(items[0].is_read);
    }

    #[test]
    fn activity_as_json_string() {
        let s = act("reply", "").to_string();
        let v = json!({"messages": [row("1", "2026-11-18T10:00:00Z", json!(false), json!(s))]});
        let items = parse_activity(&v);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, ActivityKind::Reply);
        assert_eq!(items[0].actor_name, "Alex Example");
    }

    #[test]
    fn isread_variants() {
        let read = |x: Value| {
            let v = json!({"messages": [row("1", "2026-11-18T10:00:00Z", x, act("reply", ""))]});
            parse_activity(&v)[0].is_read
        };
        assert!(read(json!("true")));
        assert!(read(json!("True")));
        assert!(read(json!(true)));
        assert!(!read(json!("false")));
        assert!(!read(json!(false)));
        assert!(!read(Value::Null));
    }

    #[test]
    fn missing_isread_is_unread() {
        let mut r = row("1", "2026-11-18T10:00:00Z", Value::Null, act("reply", ""));
        r["properties"].as_object_mut().unwrap().remove("isread");
        assert!(!parse_activity(&json!({"messages": [r]}))[0].is_read);
    }

    #[test]
    fn skips_non_activity_rows_and_sorts_newest_first() {
        let v = json!({"messages": [
            row("1", "2026-11-18T09:00:00Z", json!("true"), json!({"activityType": "reply", "activityTimestamp": "2026-11-18T09:00:00Z"})),
            {"id": "2", "messagetype": "ThreadActivity/AddMember", "properties": {}},
            {"id": "3", "properties": {"activity": "not json"}},
            row("4", "2026-11-18T11:00:00Z", json!("false"), json!({"activityType": "mention", "activityTimestamp": "2026-11-18T11:00:00Z"})),
        ]});
        let items = parse_activity(&v);
        assert_eq!(
            items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            ["4", "1"]
        );
    }

    #[test]
    fn timestamp_falls_back_to_composetime() {
        let mut a = act("reply", "");
        a.as_object_mut().unwrap().remove("activityTimestamp");
        let v = json!({"messages": [row("1", "2026-11-18T10:00:00Z", json!("false"), a)]});
        assert_eq!(
            parse_activity(&v)[0].timestamp_ms,
            parse_iso_ms("2026-11-18T10:00:00Z").unwrap()
        );
    }

    #[test]
    fn filters() {
        let mk = |id: &str, kind: &str, sub: &str, read: bool| {
            row(
                id,
                "2026-11-18T10:00:00Z",
                json!(read.to_string()),
                act(kind, sub),
            )
        };
        let v = json!({"messages": [
            mk("1", "mention", "", false),
            mk("2", "tagMention", "", true),
            mk("3", "reaction", "like", false),
            mk("4", "everyoneMention", "", true),
            mk("5", "reply", "", false),
        ]});
        let items = parse_activity(&v);
        let ids = |f| {
            let mut ids: Vec<String> = filter(&items, f).into_iter().map(|i| i.id).collect();
            ids.sort();
            ids
        };
        assert_eq!(ids(ActivityFilter::All), ["1", "2", "3", "4", "5"]);
        assert_eq!(ids(ActivityFilter::Unread), ["1", "3", "5"]);
        assert_eq!(ids(ActivityFilter::Mentions), ["1", "2", "4"]);
        assert_eq!(ids(ActivityFilter::TagMentions), ["2"]);
    }

    #[test]
    fn feed_horizon_is_the_read_time_of_the_conversation() {
        let conv =
            |h: Value| json!({"id": "48:notifications", "properties": {"consumptionhorizon": h}});
        // Another client read the feed: `<last read id>;<read time>;<client message id>`.
        assert_eq!(
            feed_read_horizon_ms(&conv(json!("1795000000500;1795000009000;123"))),
            1_795_000_009_000
        );
        // The form "mark all read" sent before: no read id, only a time.
        assert_eq!(
            feed_read_horizon_ms(&conv(json!(all_read_horizon(1795)))),
            1795
        );
        // A read time that is missing falls back to the last read id, which is an arrival time.
        assert_eq!(
            feed_read_horizon_ms(&conv(json!("1795000000500;;"))),
            1_795_000_000_500
        );
        // Never read, or no property at all: nothing counts as read.
        assert_eq!(feed_read_horizon_ms(&conv(json!(""))), 0);
        assert_eq!(feed_read_horizon_ms(&json!({"id": "48:notifications"})), 0);
    }

    #[test]
    fn the_answers_the_feed_expects_are_the_ones_it_reads_as_empty() {
        let body = r#"{"errorCode":404,"message":"{\"subCode\":\"LocationLookupFailed\"}"}"#;
        assert!(missing_feed_answer(404, body));
        assert!(!missing_feed_answer(404, "Conversation was not found"));
        assert!(!missing_feed_answer(500, body));
        assert!(!missing_feed_answer(200, body));
        // Teams free's read position: any 404, nothing else.
        assert!(any_404(404, ""));
        assert!(!any_404(403, ""));
        assert!(!any_404(500, ""));
    }

    #[test]
    fn a_missing_feed_thread_is_an_empty_feed_not_an_error() {
        // The answer of a Teams free account that has had no activity yet (message shortened).
        let body = r#"{"errorCode":404,"message":"{\"subCode\":\"LocationLookupFailed\",\"details\":\"Location lookup failed for thread 19:stream01_x@thread.v2\"}"}"#;
        assert!(is_missing_feed(&Error::status("messages", 404, body)));
        // Any other 404, other statuses and other errors stay errors.
        assert!(!is_missing_feed(&Error::status(
            "messages",
            404,
            "Conversation was not found"
        )));
        assert!(!is_missing_feed(&Error::status("messages", 500, body)));
        assert!(!is_missing_feed(&Error::NotSignedIn));
    }

    #[test]
    fn request_bodies() {
        assert_eq!(mark_read_body(true), json!({"isread": "true"}));
        assert_eq!(mark_read_body(false), json!({"isread": "false"}));
        assert_eq!(all_read_horizon(1795), "0;1795;0");
    }

    /// A feed row as the service sends it, reduced to what the parser reads.
    fn reply_row(id: i64) -> Value {
        json!({"id": id.to_string(), "properties": {"isread": "false", "activity": {
            "activityType": "reply", "activityTimestamp": "",
        }}})
    }

    #[test]
    fn the_read_position_names_the_newest_item_like_a_chats_read_does() {
        let mut items = parse_activity(&json!([
            reply_row(1_795_000_000_100),
            reply_row(1_795_000_000_300),
            reply_row(1_795_000_000_200)
        ]));
        // The order of the list does not matter: the arrival id does.
        items.reverse();
        let item = newest(&items).expect("an item");
        assert_eq!(
            feed_read_body(item),
            json!({"consumptionhorizon": "1795000000300;1795000000300;1795000000300"})
        );
        // What the write says is what the read-back gives.
        let conv = json!({"properties": feed_read_body(item)});
        assert_eq!(feed_read_horizon_ms(&conv), item.timestamp_ms);
        assert!(newest(&[]).is_none(), "an empty feed has no position");
    }

    fn feed_page(ids: std::ops::Range<i64>, older: Option<&str>) -> Value {
        let mut v = json!({"messages": ids.rev().map(reply_row).collect::<Vec<_>>()});
        if let Some(o) = older {
            v["_metadata"] = json!({ "backwardLink": o });
        }
        v
    }

    /// Runs the collection over pages held by URL; gives the number of items and the URLs asked.
    async fn collect(
        pages: Vec<(&'static str, Value)>,
        read_ms: i64,
    ) -> (Result<usize>, Vec<String>) {
        let asked = std::sync::Mutex::new(Vec::new());
        let pages: std::collections::HashMap<_, _> = pages.into_iter().collect();
        let out = collect_activity("first".into(), read_ms, |url| {
            asked.lock().unwrap().push(url.clone());
            let page = pages.get(url.as_str()).cloned();
            async move { page.ok_or_else(|| Error::Protocol("no such page".into())) }
        })
        .await;
        (out.map(|v| v.len()), asked.into_inner().unwrap())
    }

    #[tokio::test]
    async fn the_count_follows_the_older_pages_to_the_end_of_the_feed() {
        let (n, asked) = collect(
            vec![
                ("first", feed_page(400..600, Some("p2"))),
                // Pages may overlap: an item counts once.
                ("p2", feed_page(210..410, Some("p3"))),
                ("p3", feed_page(100..210, None)),
            ],
            0,
        )
        .await;
        assert_eq!(n.unwrap(), 500);
        assert_eq!(asked, ["first", "p2", "p3"]);
    }

    #[tokio::test]
    async fn the_count_stops_at_the_read_position_and_at_its_limits() {
        let pages = vec![
            ("first", feed_page(800..1000, Some("p2"))),
            ("p2", feed_page(600..800, Some("p3"))),
            ("p3", feed_page(400..600, Some("p4"))),
            ("p4", feed_page(200..400, None)),
        ];
        // Read up to 749: 750 to 999 are newer, and the third page is not asked for.
        let (n, asked) = collect(pages.clone(), 749).await;
        assert_eq!(n.unwrap(), 250);
        assert_eq!(asked, ["first", "p2"]);
        // Never read: at most 600.
        let (n, asked) = collect(pages, 0).await;
        assert_eq!(n.unwrap(), COUNT_MAX_ITEMS);
        assert_eq!(asked, ["first", "p2", "p3"]);
        // A link that points back ends it.
        let (n, asked) = collect(vec![("first", feed_page(1..3, Some("first")))], 0).await;
        assert_eq!(n.unwrap(), 2);
        assert_eq!(asked, ["first", "first"]);
        // A page that fails is an error: half a count is not shown as the count.
        let (n, _) = collect(vec![("first", feed_page(1..3, Some("gone")))], 0).await;
        assert!(n.is_err());
    }
}
