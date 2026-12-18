//! "Waiting on me" (docs/designs/waiting-on-me.md): the chats whose last message I read and have
//! not answered for two working hours, shown as a chip next to Catch up with a short list.
//!
//! The rule and the working-hours clock are the `waiting` crate's, shared with the MCP server's
//! `waiting_on_me`. This side feeds it:
//!
//! - the last message of each conversation, from every sync (the conversation list has its
//!   sender and time, the store does not), kept for seven days and saved, so a start without a
//!   network still shows the list;
//! - whether I read it (the chat list's unread flag, reads kept back while away included), what
//!   the cache knows of the message (its mentions and my reactions), the activity feed's
//!   mentions of me, and a newer message of mine in the cache (a reply just sent from here);
//! - the Outlook working hours the calendar reads (`load_calendar_meta`; none for Teams free),
//!   Settings' quiet hours and time zone.
//!
//! Done is local to this computer and per account, saved with the rest in the store's key/value
//! table. Nothing is written to Teams. The list is worked out again from `now` on every redraw of
//! the chat list and once a minute.

use super::Engine;
use super::remind::{is_snoozed, preview_of};
use crate::data::{color_for, initials};
use ::waiting::{Candidate, Clock, Kind, LOOKBACK_MS, Why};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use teams_proto::mentions::{MentionKind, parse_mentions};
use teams_proto::model::Conversation;
use teams_proto::time::now_ms;

/// Key prefix of the saved state; the account follows, so accounts never mix.
const KV_PREFIX: &str = "waiting:";
/// How often the list is worked out again while nothing else changes (the two hours run out).
const TICK_EVERY: Duration = Duration::from_secs(60);

/// A conversation's last message, as the newest sync listed it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Last {
    pub id: String,
    /// `one_on_one`, `group`, `meeting` or `channel`.
    pub kind: String,
    pub sender_mri: String,
    pub sender_name: String,
    pub sent_ms: i64,
    /// Text or rich text, not a system event.
    pub content: bool,
    pub deleted: bool,
    /// The start of the message, on one line.
    pub text: String,
}

/// The Outlook working hours, as saved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Hours {
    /// `calendar::Weekday` numbers, Sunday 0.
    pub days: Vec<u8>,
    pub start_min: u32,
    pub end_min: u32,
    pub time_zone: String,
}

/// Everything saved, per account.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Saved {
    /// Conversation id -> its last message, for the conversations active in the last seven days.
    #[serde(default)]
    pub last: HashMap<String, Last>,
    /// Done: conversation id -> the message marked Done. A newer message brings the chat back.
    #[serde(default)]
    pub done: HashMap<String, String>,
    #[serde(default)]
    pub hours: Option<Hours>,
}

#[derive(Default)]
pub(super) struct State {
    loaded: bool,
    saved: Saved,
    /// The Outlook hours read this run (with a custom zone, which is not saved).
    outlook: Option<::calendar::WorkingHours>,
    /// The clock of the last tick: Settings are read once a minute, not on every redraw.
    clock: Option<Clock>,
    /// What the chip shows, so an unchanged list is not sent again.
    shown: Option<Vec<WaitingData>>,
}

/// Commands of the "Waiting on me" list (`WaitingStore.command(name, argument)`).
#[derive(Debug, Clone, PartialEq)]
pub enum WaitingCmd {
    /// Done on a row: the conversation and the message.
    Done(String, String),
    /// Work the list out again.
    Refresh,
}

impl WaitingCmd {
    pub fn parse(name: &str, arg: &str) -> Option<WaitingCmd> {
        Some(match name {
            "done" => {
                let (conv, message) = arg.split_once('\t')?;
                if conv.is_empty() || message.is_empty() {
                    return None;
                }
                WaitingCmd::Done(conv.to_string(), message.to_string())
            }
            "refresh" => WaitingCmd::Refresh,
            _ => return None,
        })
    }
}

/// A row of the list as the UI shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct WaitingData {
    pub conversation_id: String,
    pub message_id: String,
    pub channel: bool,
    pub title: String,
    pub sender: String,
    pub initials: String,
    pub color: u32,
    pub mention: bool,
    pub hours: i32,
    pub minutes: i32,
    pub text: String,
}

// ---- pure parts ----

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::OneOnOne => "one_on_one",
        Kind::Group => "group",
        Kind::Meeting => "meeting",
        Kind::Channel => "channel",
    }
}

fn kind_from(s: &str) -> Option<Kind> {
    Some(match s {
        "one_on_one" => Kind::OneOnOne,
        "group" => Kind::Group,
        "meeting" => Kind::Meeting,
        "channel" => Kind::Channel,
        _ => return None,
    })
}

/// The last messages a sync lists, merged into `last`: a full sync (`full`) replaces them all, a
/// push's sync (the first page only) updates the ones it lists. Conversations quiet for longer
/// than the lookback, notes and the like are dropped. A Done mark goes once its message is no
/// longer the last one.
pub(crate) fn note_sync(saved: &mut Saved, convs: &[Conversation], full: bool, now: i64) {
    let Saved { last, done, .. } = saved;
    if full {
        last.clear();
    }
    for c in convs {
        let Some(kind) = Kind::from_proto(c.kind) else {
            continue;
        };
        match &c.last_message {
            Some(m) if now - m.compose_ms <= LOOKBACK_MS => {
                let text = ::render::plain_text(&::render::parse_teams_html(&m.content));
                last.insert(
                    c.id.clone(),
                    Last {
                        id: m.id.clone(),
                        kind: kind_name(kind).into(),
                        sender_mri: m.sender_mri.clone(),
                        sender_name: m.sender_name.clone(),
                        sent_ms: m.compose_ms,
                        content: m.is_chat_content(),
                        deleted: m.deleted,
                        text: preview_of(&text),
                    },
                );
            }
            _ => {
                last.remove(&c.id);
            }
        }
    }
    last.retain(|_, l| now - l.sent_ms <= LOOKBACK_MS);
    done.retain(|conv, message| last.get(conv).is_some_and(|l| &l.id == message));
}

/// What a cached message's stored properties (`reactions_json`: `r` reactions, `m` mentions) say
/// about `me`: (mentions me by name, I reacted).
pub(crate) fn props_facts(props_json: &str, me: &str) -> (bool, bool) {
    let Ok(props) = serde_json::from_str::<Value>(props_json) else {
        return (false, false);
    };
    let mentioned = props.get("m").is_some_and(|m| {
        parse_mentions(Some(&json!({ "mentions": m })))
            .iter()
            .any(|x| x.kind == MentionKind::Person && x.mri == me)
    });
    let reacted = props.get("r").and_then(Value::as_array).is_some_and(|rs| {
        rs.iter().any(|r| {
            r.get("users")
                .and_then(Value::as_array)
                .is_some_and(|us| us.iter().any(|u| u.as_str() == Some(me)))
        })
    });
    (mentioned, reacted)
}

impl Hours {
    fn of(h: &::calendar::WorkingHours) -> Hours {
        Hours {
            days: h.days.iter().map(|d| *d as u8).collect(),
            start_min: h.start_min,
            end_min: h.end_min,
            time_zone: h.time_zone.clone(),
        }
    }

    fn working(&self) -> ::calendar::WorkingHours {
        use ::calendar::Weekday::*;
        let day = |n: &u8| match n {
            0 => Some(Sunday),
            1 => Some(Monday),
            2 => Some(Tuesday),
            3 => Some(Wednesday),
            4 => Some(Thursday),
            5 => Some(Friday),
            6 => Some(Saturday),
            _ => None,
        };
        ::calendar::WorkingHours {
            days: self.days.iter().filter_map(day).collect(),
            start_min: self.start_min,
            end_min: self.end_min,
            time_zone: self.time_zone.clone(),
            custom_zone: None,
        }
    }
}

// ---- the engine ----

impl Engine {
    fn waiting_key(&self) -> String {
        format!("{KV_PREFIX}{}", self.me)
    }

    /// Loads the saved state once.
    fn waiting_load(&self) {
        let mut st = self.waiting.lock().unwrap();
        if st.loaded {
            return;
        }
        st.loaded = true;
        let saved = self
            .store
            .lock()
            .unwrap()
            .get_kv(&self.waiting_key())
            .ok()
            .flatten()
            .and_then(|t| serde_json::from_str::<Saved>(&t).ok());
        if let Some(s) = saved {
            st.saved = s;
        }
    }

    fn waiting_save(&self) {
        let json = match serde_json::to_string(&self.waiting.lock().unwrap().saved) {
            Ok(j) => j,
            Err(err) => {
                tracing::warn!(%err, "saving Waiting on me failed");
                return;
            }
        };
        if let Err(err) = self
            .store
            .lock()
            .unwrap()
            .set_kv(&self.waiting_key(), &json)
        {
            tracing::warn!(%err, "saving Waiting on me failed");
        }
    }

    /// A sync listed the conversations: their last messages are noted. `full`: the whole list
    /// (not a push's first page).
    pub(super) fn waiting_note_sync(&self, convs: &[Conversation], full: bool) {
        self.waiting_load();
        note_sync(
            &mut self.waiting.lock().unwrap().saved,
            convs,
            full,
            now_ms(),
        );
        self.waiting_save();
    }

    /// The calendar read the user's Outlook working hours: the clock counts in them from now on.
    pub(super) fn waiting_set_hours(&self, hours: ::calendar::WorkingHours) {
        self.waiting_load();
        {
            let mut st = self.waiting.lock().unwrap();
            st.saved.hours = Some(Hours::of(&hours));
            st.outlook = Some(hours);
            st.clock = None;
        }
        self.waiting_save();
        self.render_waiting();
    }

    /// The clock: the Outlook hours (this run's, else the saved ones), Settings' quiet hours
    /// and time zone. Built again on every tick.
    fn waiting_clock(&self) -> Clock {
        let prefs = super::banner::general_prefs();
        let q = &prefs.quiet_hours;
        let quiet = q.enabled.then_some(::waiting::Quiet {
            days: q.days,
            start_min: q.start_min,
            end_min: q.end_min,
        });
        let outlook = {
            let st = self.waiting.lock().unwrap();
            st.outlook
                .clone()
                .or_else(|| st.saved.hours.as_ref().map(Hours::working))
        };
        Clock::new(
            outlook,
            quiet,
            &::waiting::local_zone(prefs.time_zone.as_deref()),
        )
    }

    /// The rows of the list at `now`, the longest waiting first.
    fn waiting_rows(&self, now: i64) -> Vec<WaitingData> {
        self.waiting_load();
        let snoozed = self.remind_snoozed();
        let mentioned: HashSet<String> = self.activity_person_mentions();
        let cached_clock = self.waiting.lock().unwrap().clock.clone();
        let clock = match cached_clock {
            Some(c) => c,
            None => {
                let c = self.waiting_clock();
                self.waiting.lock().unwrap().clock = Some(c.clone());
                c
            }
        };
        let (last, done) = {
            let st = self.waiting.lock().unwrap();
            (st.saved.last.clone(), st.saved.done.clone())
        };
        let mut candidates = Vec::new();
        let mut titles: HashMap<String, (String, String)> = HashMap::new();
        {
            let st = self.store.lock().unwrap();
            for (conv, l) in &last {
                let Some(kind) = kind_from(&l.kind) else {
                    continue;
                };
                // A chat that left the list (hidden, left, deleted) is not waiting either.
                let Ok(Some(row)) = st.conversation(conv) else {
                    continue;
                };
                if is_snoozed(&snoozed, conv, now) {
                    continue;
                }
                let cached = st
                    .message(&l.id)
                    .ok()
                    .flatten()
                    .filter(|m| &m.conversation_id == conv);
                let (mentions_me, i_reacted) = cached
                    .as_ref()
                    .map(|m| props_facts(&m.reactions_json, &self.me))
                    .unwrap_or_default();
                // A reply sent from here that no sync has listed yet.
                let answered = kind != Kind::Channel
                    && st
                        .messages_before(conv, None, 1)
                        .ok()
                        .and_then(|rows| rows.into_iter().next())
                        .is_some_and(|m| m.sender_mri == self.me && m.compose_ms > l.sent_ms);
                let sender_name = if l.sender_name.trim().is_empty() {
                    st.user(&l.sender_mri)
                        .ok()
                        .flatten()
                        .map(|u| u.display_name)
                        .unwrap_or_default()
                } else {
                    l.sender_name.clone()
                };
                titles.insert(conv.clone(), (row.title.clone(), l.text.clone()));
                candidates.push(Candidate {
                    conversation_id: conv.clone(),
                    kind,
                    message_id: l.id.clone(),
                    sender_mri: l.sender_mri.clone(),
                    sender_name,
                    sent_ms: l.sent_ms,
                    content: l.content,
                    deleted: l.deleted || cached.as_ref().is_some_and(|m| m.deleted),
                    mentions_me: mentions_me || mentioned.contains(&l.id),
                    i_reacted,
                    read: !row.unread,
                    answered,
                });
            }
        }
        ::waiting::waiting(&candidates, &self.me, now, &clock, |c| {
            done.get(&c.conversation_id) == Some(&c.message_id)
        })
        .into_iter()
        .map(|item| {
            let c = item.candidate;
            let (title, text) = titles.remove(&c.conversation_id).unwrap_or_default();
            let minutes = (item.waited_ms / 60_000) as i32;
            let name = if c.sender_name.is_empty() {
                title.clone()
            } else {
                c.sender_name.clone()
            };
            WaitingData {
                initials: initials(&name),
                color: color_for(&c.sender_mri),
                channel: c.kind == Kind::Channel,
                mention: item.why == Why::Mention,
                hours: minutes / 60,
                minutes: minutes % 60,
                conversation_id: c.conversation_id,
                message_id: c.message_id,
                title,
                sender: name,
                text,
            }
        })
        .collect()
    }

    /// Works the list out and sends it to the chip when it changed.
    pub(super) fn render_waiting(&self) {
        let rows = self.waiting_rows(now_ms());
        {
            let mut st = self.waiting.lock().unwrap();
            if st.shown.as_ref() == Some(&rows) {
                return;
            }
            let before = st.shown.as_ref().map_or(0, Vec::len);
            if before != rows.len() {
                tracing::debug!(before, now = rows.len(), "waiting on me: the list changed");
            }
            st.shown = Some(rows.clone());
        }
        self.ui.waiting(rows);
    }

    pub(super) fn waiting_cmd(&self, cmd: WaitingCmd) {
        self.waiting_load();
        match cmd {
            WaitingCmd::Done(conv, message) => {
                self.waiting
                    .lock()
                    .unwrap()
                    .saved
                    .done
                    .insert(conv, message);
                tracing::debug!("waiting on me: a chat marked done");
                self.waiting_save();
            }
            WaitingCmd::Refresh => {}
        }
        self.render_waiting();
    }

    /// Once a minute: Settings again (quiet hours, time zone) and the list, as the two hours
    /// run out.
    pub(super) fn start_waiting(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(TICK_EVERY).await;
                let Some(e) = weak.upgrade() else { break };
                e.waiting.lock().unwrap().clock = None;
                e.render_waiting();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use teams_proto::model::{ConversationKind, Message};

    const ME: &str = "8:orgid:me";
    const DAY: i64 = 86_400_000;

    fn message(id: &str, sender: &str, at: i64) -> Message {
        Message {
            id: id.into(),
            conversation_id: "c".into(),
            parent_id: None,
            sender_mri: sender.into(),
            sender_name: "Sara".into(),
            compose_ms: at,
            edited_ms: None,
            deleted: false,
            message_type: "RichText/Html".into(),
            content: "<p>can you   <b>review</b> it?</p>".into(),
            client_message_id: None,
            reactions: vec![],
            files: vec![],
            subject: None,
            mentions: vec![],
            card: None,
            importance: Default::default(),
            announcement: None,
            language_stamp: None,
            links: vec![],
            acknowledged_by: vec![],
        }
    }

    fn conv(id: &str, kind: ConversationKind, last: Option<Message>) -> Conversation {
        Conversation {
            id: id.into(),
            kind,
            topic: None,
            last_message: last,
            read_horizon_ms: 0,
            last_activity_ms: 0,
            unread_bookmark: None,
        }
    }

    #[test]
    fn a_sync_notes_the_last_message_of_each_chat_for_seven_days() {
        let now = 100 * DAY;
        let mut saved = Saved::default();
        note_sync(
            &mut saved,
            &[
                conv(
                    "a",
                    ConversationKind::OneOnOne,
                    Some(message("1", "8:orgid:sara", now - DAY)),
                ),
                conv(
                    "old",
                    ConversationKind::Group,
                    Some(message("2", "8:orgid:sara", now - 8 * DAY)),
                ),
                conv(
                    "48:notes",
                    ConversationKind::Notes,
                    Some(message("3", ME, now)),
                ),
                conv("empty", ConversationKind::Group, None),
            ],
            true,
            now,
        );
        assert_eq!(saved.last.keys().collect::<Vec<_>>(), ["a"]);
        let a = &saved.last["a"];
        assert_eq!(
            (a.id.as_str(), a.kind.as_str(), a.text.as_str()),
            ("1", "one_on_one", "can you review it?")
        );
        assert!(a.content && !a.deleted);
    }

    #[test]
    fn a_push_sync_updates_the_chats_it_lists_and_a_full_one_replaces_them() {
        let now = 100 * DAY;
        let mut saved = Saved::default();
        let one = |id: &str, msg: &str| {
            conv(
                id,
                ConversationKind::OneOnOne,
                Some(message(msg, "8:orgid:sara", now)),
            )
        };
        note_sync(&mut saved, &[one("a", "1"), one("b", "2")], true, now);
        note_sync(&mut saved, &[one("a", "3")], false, now);
        assert_eq!(saved.last["a"].id, "3");
        assert_eq!(saved.last["b"].id, "2", "a push's page keeps the others");
        note_sync(&mut saved, &[one("a", "3")], true, now);
        assert!(!saved.last.contains_key("b"), "a full list replaces them");
    }

    #[test]
    fn done_lasts_until_a_newer_message_comes() {
        let now = 100 * DAY;
        let mut saved = Saved::default();
        let one = |msg: &str| {
            conv(
                "a",
                ConversationKind::OneOnOne,
                Some(message(msg, "8:orgid:sara", now)),
            )
        };
        note_sync(&mut saved, &[one("1")], true, now);
        saved.done.insert("a".into(), "1".into());
        note_sync(&mut saved, &[one("1")], true, now);
        assert_eq!(saved.done.get("a").map(String::as_str), Some("1"));
        note_sync(&mut saved, &[one("2")], true, now);
        assert!(saved.done.is_empty(), "a new message brings the chat back");
    }

    #[test]
    fn the_cached_message_says_whether_it_mentions_me_and_whether_i_reacted() {
        let props = json!({
            "r": [{"key": "like", "users": [ME]}],
            "m": [{"itemid": "0", "mri": ME, "displayName": "Me", "mentionType": "person"}],
        })
        .to_string();
        assert_eq!(props_facts(&props, ME), (true, true));
        let others = json!({
            "r": [{"key": "like", "users": ["8:orgid:sara"]}],
            "m": [{"itemid": "0", "mri": "8:orgid:sara", "displayName": "Sara", "mentionType": "person"}],
        })
        .to_string();
        assert_eq!(props_facts(&others, ME), (false, false));
        assert_eq!(props_facts("", ME), (false, false));
        assert_eq!(props_facts("{}", ME), (false, false));
    }

    #[test]
    fn done_and_refresh_commands_parse() {
        assert_eq!(
            WaitingCmd::parse("done", "19:a@thread.v2\t1700"),
            Some(WaitingCmd::Done("19:a@thread.v2".into(), "1700".into()))
        );
        assert_eq!(WaitingCmd::parse("done", "no tab"), None);
        assert_eq!(WaitingCmd::parse("done", "\t1700"), None);
        assert_eq!(WaitingCmd::parse("refresh", ""), Some(WaitingCmd::Refresh));
        assert_eq!(WaitingCmd::parse("other", ""), None);
    }

    #[test]
    fn saved_hours_come_back_as_the_same_working_hours() {
        use ::calendar::Weekday::*;
        let h = ::calendar::WorkingHours {
            days: vec![Sunday, Thursday],
            start_min: 540,
            end_min: 1020,
            time_zone: "Egypt Standard Time".into(),
            custom_zone: None,
        };
        assert_eq!(Hours::of(&h).working(), h);
        let back: Saved =
            serde_json::from_str(&serde_json::to_string(&Saved::default()).unwrap()).unwrap();
        assert_eq!(back, Saved::default());
        // An older or broken file loads as nothing saved.
        assert!(serde_json::from_str::<Saved>(r#"{"last": 3}"#).is_err());
        assert_eq!(
            serde_json::from_str::<Saved>("{}").unwrap(),
            Saved::default()
        );
    }
}
