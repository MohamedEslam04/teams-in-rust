//! The rule: which conversation waits on the user's reply.
//!
//! A conversation waits on me when its last message:
//!
//! - is from a person other than me (not an app, a bot or a system event) and is chat content;
//! - is in a 1:1 chat, or @mentions me by name in a group chat, a meeting chat or a channel (not
//!   @everyone, a team, a channel or a tag);
//! - was read (up to it, and not marked unread), so it is not something Catch up already lists;
//! - has no answer: I wrote nothing after it, did not react to it and did not mark it Done;
//! - has waited at least [`WAIT_MS`] of working time ([`Clock`]), and was sent within the last
//!   [`LOOKBACK_MS`] (wall clock), so a first run does not bring back months of old chats.
//!
//! Nothing here stores a "waiting since": the list is worked out again from `now`.

use crate::clock::Clock;
use teams_proto::mentions::MentionKind;
use teams_proto::model::{Conversation, ConversationKind, Message};

/// How much working time a message waits before it is listed: two hours.
pub const WAIT_MS: i64 = 2 * 3_600_000;
/// How old a message may be and still be listed: seven days.
pub const LOOKBACK_MS: i64 = 7 * 86_400_000;

/// The conversations the rule looks at. The user's notes and anything else are never listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    OneOnOne,
    Group,
    Meeting,
    Channel,
}

impl Kind {
    pub fn from_proto(k: ConversationKind) -> Option<Kind> {
        Some(match k {
            ConversationKind::OneOnOne => Kind::OneOnOne,
            ConversationKind::Group => Kind::Group,
            ConversationKind::Meeting => Kind::Meeting,
            ConversationKind::Channel => Kind::Channel,
            ConversationKind::Notes | ConversationKind::Other => return None,
        })
    }
}

/// Why a conversation is listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The last message of a 1:1 chat is the other person's.
    OneOnOne,
    /// The last message @mentions me by name.
    Mention,
}

/// What is known about a conversation's last message. Each side fills it from its own data:
/// the desktop app from its sync and its cache, the MCP server from Teams.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub conversation_id: String,
    pub kind: Kind,
    pub message_id: String,
    pub sender_mri: String,
    pub sender_name: String,
    pub sent_ms: i64,
    /// Text or rich text, not a system event.
    pub content: bool,
    pub deleted: bool,
    /// It @mentions me by name ([`mentions_me`]).
    pub mentions_me: bool,
    /// I reacted to it.
    pub i_reacted: bool,
    /// I read it: read up to it, and the conversation is not marked unread.
    pub read: bool,
    /// Something of mine came after it that the conversation's last message does not show yet
    /// (a reply just sent from here).
    pub answered: bool,
}

/// A conversation that waits on me.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub candidate: Candidate,
    pub why: Why,
    /// The working time it has waited ([`Clock::counted_ms`]).
    pub waited_ms: i64,
}

impl Candidate {
    /// From one entry of the conversation list: its last message and read position. The list
    /// leaves out mentions and reactions; [`Candidate::learn`] adds them from the full message.
    /// `None` for a kind the rule does not look at, or a conversation with no last message.
    pub fn from_conversation(c: &Conversation, me: &str) -> Option<Candidate> {
        let kind = Kind::from_proto(c.kind)?;
        let m = c.last_message.as_ref()?;
        let mut cand = Candidate {
            conversation_id: c.id.clone(),
            kind,
            message_id: m.id.clone(),
            sender_mri: m.sender_mri.clone(),
            sender_name: m.sender_name.clone(),
            sent_ms: m.compose_ms,
            content: m.is_chat_content(),
            deleted: m.deleted,
            mentions_me: false,
            i_reacted: false,
            read: c.unread_bookmark.is_none() && c.read_horizon_ms >= m.compose_ms,
            answered: false,
        };
        cand.learn(m, me);
        Some(cand)
    }

    /// Adds what the full message says: its mentions, reactions and deletion. A message with
    /// another id changes nothing.
    pub fn learn(&mut self, m: &Message, me: &str) {
        if m.id != self.message_id {
            return;
        }
        self.mentions_me |= mentions_me(m, me);
        self.i_reacted |= m.reactions.iter().any(|r| r.users.iter().any(|u| u == me));
        self.deleted |= m.deleted;
    }
}

/// The message @mentions `me` by name. @everyone, team, channel and tag mentions do not count:
/// they ask nobody in particular.
pub fn mentions_me(m: &Message, me: &str) -> bool {
    m.mentions
        .iter()
        .any(|x| x.kind == MentionKind::Person && x.mri == me)
}

/// A person's id (`8:orgid:…`, `8:live:…`, `8:teamsvisitor:…`): not an app or bot (`28:`), not
/// a system id (`48:`), not empty.
pub fn is_person(mri: &str) -> bool {
    mri.starts_with("8:")
}

/// Whether `c` waits on `me` at `now_ms`, and why. `done`: the user marked this message Done.
pub fn check(c: &Candidate, me: &str, now_ms: i64, clock: &Clock, done: bool) -> Option<Item> {
    if done || !c.content || c.deleted || !c.read || c.answered || c.i_reacted {
        return None;
    }
    if c.sender_mri == me || !is_person(&c.sender_mri) {
        return None;
    }
    let why = match (c.kind, c.mentions_me) {
        (Kind::OneOnOne, _) => Why::OneOnOne,
        (_, true) => Why::Mention,
        _ => return None,
    };
    if now_ms - c.sent_ms > LOOKBACK_MS {
        return None;
    }
    let waited_ms = clock.counted_ms(c.sent_ms, now_ms);
    (waited_ms >= WAIT_MS).then(|| Item {
        candidate: c.clone(),
        why,
        waited_ms,
    })
}

/// Whether `c` could wait once its full message is known: [`check`] as if it mentioned me. A
/// caller that has only the conversation list fetches the full message of these only.
pub fn may_wait(c: &Candidate, me: &str, now_ms: i64, clock: &Clock) -> bool {
    let mut all = c.clone();
    all.mentions_me = true;
    check(&all, me, now_ms, clock, false).is_some()
}

/// The conversations of `candidates` that wait on `me` at `now_ms`, the longest waiting first.
/// `done` says whether the user marked a candidate's message Done.
pub fn waiting<'a>(
    candidates: impl IntoIterator<Item = &'a Candidate>,
    me: &str,
    now_ms: i64,
    clock: &Clock,
    done: impl Fn(&Candidate) -> bool,
) -> Vec<Item> {
    let mut items: Vec<Item> = candidates
        .into_iter()
        .filter_map(|c| check(c, me, now_ms, clock, done(c)))
        .collect();
    items.sort_by(|a, b| {
        b.waited_ms
            .cmp(&a.waited_ms)
            .then(a.candidate.sent_ms.cmp(&b.candidate.sent_ms))
            .then_with(|| {
                a.candidate
                    .conversation_id
                    .cmp(&b.candidate.conversation_id)
            })
    });
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use calendar::{Weekday, WorkingHours};
    use teams_proto::mentions::Mention;
    use teams_proto::model::Reaction;
    use teams_proto::time::parse_iso_ms;

    const ME: &str = "8:orgid:me";
    const SARA: &str = "8:orgid:sara";
    const H: i64 = 3_600_000;
    const M: i64 = 60_000;

    fn ms(s: &str) -> i64 {
        parse_iso_ms(s).unwrap()
    }

    /// Monday to Friday, 09:00 to 17:00 UTC.
    fn clock() -> Clock {
        use Weekday::*;
        Clock::new(
            Some(WorkingHours {
                days: vec![Monday, Tuesday, Wednesday, Thursday, Friday],
                start_min: 9 * 60,
                end_min: 17 * 60,
                time_zone: "UTC".into(),
                custom_zone: None,
            }),
            None,
            "UTC",
        )
    }

    /// Sara's read message in a 1:1 chat, sent Monday 2026-12-14 at 10:00 UTC.
    fn one_on_one() -> Candidate {
        Candidate {
            conversation_id: "19:me_sara@unq.gbl.spaces".into(),
            kind: Kind::OneOnOne,
            message_id: "1765706400000".into(),
            sender_mri: SARA.into(),
            sender_name: "Sara".into(),
            sent_ms: ms("2026-12-14T10:00:00Z"),
            content: true,
            deleted: false,
            mentions_me: false,
            i_reacted: false,
            read: true,
            answered: false,
        }
    }

    fn group(mentions_me: bool) -> Candidate {
        Candidate {
            conversation_id: "19:group@thread.v2".into(),
            kind: Kind::Group,
            mentions_me,
            ..one_on_one()
        }
    }

    fn at(s: &str) -> i64 {
        ms(s)
    }

    fn waits(c: &Candidate, now: &str) -> Option<Why> {
        check(c, ME, at(now), &clock(), false).map(|i| i.why)
    }

    #[test]
    fn a_read_1_1_message_waits_after_two_working_hours() {
        let c = one_on_one();
        assert_eq!(waits(&c, "2026-12-14T11:59:00Z"), None, "1h59m");
        assert_eq!(waits(&c, "2026-12-14T12:00:00Z"), Some(Why::OneOnOne));
        let item = check(&c, ME, at("2026-12-14T13:10:00Z"), &clock(), false).unwrap();
        assert_eq!(item.waited_ms, 3 * H + 10 * M);
    }

    #[test]
    fn the_two_hours_count_working_time_only() {
        // Friday 16:00: one working hour on Friday, the weekend does not count, the second hour
        // ends Monday at 10:00.
        let c = Candidate {
            sent_ms: at("2026-12-18T16:00:00Z"),
            ..one_on_one()
        };
        assert_eq!(waits(&c, "2026-12-21T09:30:00Z"), None);
        assert_eq!(waits(&c, "2026-12-21T10:00:00Z"), Some(Why::OneOnOne));
    }

    #[test]
    fn quiet_hours_stop_the_clock() {
        // Quiet 10:00 to 12:00 every day: a message at 10:00 waits from 12:00 to 14:00.
        use Weekday::*;
        let quiet_clock = Clock::new(
            Some(WorkingHours {
                days: vec![Monday, Tuesday, Wednesday, Thursday, Friday],
                start_min: 9 * 60,
                end_min: 17 * 60,
                time_zone: "UTC".into(),
                custom_zone: None,
            }),
            Some(crate::Quiet {
                days: [true; 7],
                start_min: 10 * 60,
                end_min: 12 * 60,
            }),
            "UTC",
        );
        let c = one_on_one();
        assert!(check(&c, ME, at("2026-12-14T13:59:00Z"), &quiet_clock, false).is_none());
        assert!(check(&c, ME, at("2026-12-14T14:00:00Z"), &quiet_clock, false).is_some());
    }

    #[test]
    fn an_unread_message_belongs_to_catch_up_not_here() {
        let c = Candidate {
            read: false,
            ..one_on_one()
        };
        assert_eq!(waits(&c, "2026-12-15T12:00:00Z"), None);
    }

    #[test]
    fn a_group_chat_waits_only_when_it_mentions_me() {
        assert_eq!(waits(&group(false), "2026-12-15T12:00:00Z"), None);
        assert_eq!(
            waits(&group(true), "2026-12-15T12:00:00Z"),
            Some(Why::Mention)
        );
        for kind in [Kind::Meeting, Kind::Channel] {
            let c = Candidate {
                kind,
                ..group(true)
            };
            assert_eq!(waits(&c, "2026-12-15T12:00:00Z"), Some(Why::Mention));
            let c = Candidate {
                kind,
                ..group(false)
            };
            assert_eq!(waits(&c, "2026-12-15T12:00:00Z"), None);
        }
        // A 1:1 message that also mentions me is listed as the 1:1 chat it is.
        let c = Candidate {
            mentions_me: true,
            ..one_on_one()
        };
        assert_eq!(waits(&c, "2026-12-15T12:00:00Z"), Some(Why::OneOnOne));
    }

    #[test]
    fn it_leaves_on_a_reply_a_reaction_or_done() {
        let now = "2026-12-15T12:00:00Z";
        // My reply is the conversation's last message now.
        let replied = Candidate {
            sender_mri: ME.into(),
            ..one_on_one()
        };
        assert_eq!(waits(&replied, now), None);
        // A reply sent from here that the list does not show yet.
        let sent = Candidate {
            answered: true,
            ..one_on_one()
        };
        assert_eq!(waits(&sent, now), None);
        let reacted = Candidate {
            i_reacted: true,
            ..one_on_one()
        };
        assert_eq!(waits(&reacted, now), None);
        assert!(check(&one_on_one(), ME, at(now), &clock(), true).is_none());
        assert!(check(&one_on_one(), ME, at(now), &clock(), false).is_some());
    }

    #[test]
    fn apps_system_events_deleted_and_old_messages_never_wait() {
        let now = "2026-12-15T12:00:00Z";
        for sender in ["28:bot-id", "48:notifications", ""] {
            let c = Candidate {
                sender_mri: sender.into(),
                ..one_on_one()
            };
            assert_eq!(waits(&c, now), None, "{sender}");
        }
        let event = Candidate {
            content: false,
            ..one_on_one()
        };
        assert_eq!(waits(&event, now), None);
        let deleted = Candidate {
            deleted: true,
            ..one_on_one()
        };
        assert_eq!(waits(&deleted, now), None);
        // Older than seven days: not listed, however long it waited.
        let old = one_on_one();
        assert_eq!(waits(&old, "2026-12-21T10:00:00Z"), Some(Why::OneOnOne));
        assert_eq!(waits(&old, "2026-12-21T10:01:00Z"), None);
    }

    #[test]
    fn the_list_puts_the_longest_waiting_first_and_leaves_done_out() {
        let first = one_on_one();
        let later = Candidate {
            conversation_id: "19:group@thread.v2".into(),
            kind: Kind::Group,
            mentions_me: true,
            sent_ms: at("2026-12-14T11:00:00Z"),
            ..one_on_one()
        };
        let mine = Candidate {
            conversation_id: "19:x@thread.v2".into(),
            sender_mri: ME.into(),
            ..one_on_one()
        };
        let all = [later.clone(), mine, first.clone()];
        let now = at("2026-12-14T15:00:00Z");
        let ids = |items: Vec<Item>| -> Vec<String> {
            items
                .into_iter()
                .map(|i| i.candidate.conversation_id)
                .collect()
        };
        assert_eq!(
            ids(waiting(&all, ME, now, &clock(), |_| false)),
            [first.conversation_id.clone(), later.conversation_id.clone()]
        );
        assert_eq!(
            ids(waiting(&all, ME, now, &clock(), |c| c.conversation_id
                == first.conversation_id)),
            [later.conversation_id]
        );
    }

    fn message(id: &str, sender: &str, at_ms: i64) -> Message {
        Message {
            id: id.into(),
            conversation_id: "19:group@thread.v2".into(),
            parent_id: None,
            sender_mri: sender.into(),
            sender_name: "Sara".into(),
            compose_ms: at_ms,
            edited_ms: None,
            deleted: false,
            message_type: "RichText/Html".into(),
            content: "<p>hi</p>".into(),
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

    fn mention(mri: &str, kind: MentionKind) -> Mention {
        Mention {
            item_id: 0,
            mri: mri.into(),
            display_name: "x".into(),
            kind,
        }
    }

    #[test]
    fn only_a_mention_of_me_by_name_counts() {
        let mut m = message("1", SARA, 0);
        m.mentions = vec![mention("8:orgid:other", MentionKind::Person)];
        assert!(!mentions_me(&m, ME));
        for kind in [
            MentionKind::Everyone,
            MentionKind::Team,
            MentionKind::Channel,
            MentionKind::Tag,
        ] {
            m.mentions = vec![mention(ME, kind)];
            assert!(!mentions_me(&m, ME), "{kind:?}");
        }
        m.mentions = vec![mention(ME, MentionKind::Person)];
        assert!(mentions_me(&m, ME));
    }

    #[test]
    fn a_candidate_comes_from_the_conversation_list_and_learns_from_the_full_message() {
        let sent = at("2026-12-14T10:00:00Z");
        let conv = |horizon: i64, bookmark: Option<i64>, kind| Conversation {
            id: "19:group@thread.v2".into(),
            kind,
            topic: Some("Team".into()),
            last_message: Some(message("77", SARA, sent)),
            read_horizon_ms: horizon,
            last_activity_ms: sent,
            unread_bookmark: bookmark,
        };
        let mut c =
            Candidate::from_conversation(&conv(sent, None, ConversationKind::Group), ME).unwrap();
        assert!(c.read && c.content && !c.mentions_me && !c.i_reacted);
        assert_eq!(
            (c.message_id.as_str(), c.sender_mri.as_str(), c.sent_ms),
            ("77", SARA, sent)
        );
        // Read before it, or marked unread: not read.
        let early =
            Candidate::from_conversation(&conv(sent - 1, None, ConversationKind::Group), ME);
        assert!(!early.unwrap().read);
        let marked =
            Candidate::from_conversation(&conv(sent, Some(5), ConversationKind::Group), ME);
        assert!(!marked.unwrap().read);
        // Notes and unknown kinds are not candidates.
        assert!(
            Candidate::from_conversation(&conv(sent, None, ConversationKind::Notes), ME).is_none()
        );
        assert!(
            Candidate::from_conversation(&conv(sent, None, ConversationKind::Other), ME).is_none()
        );

        // The full message: another message's mention changes nothing, this one's does.
        let mut other = message("78", SARA, sent);
        other.mentions = vec![mention(ME, MentionKind::Person)];
        c.learn(&other, ME);
        assert!(!c.mentions_me);
        let mut full = message("77", SARA, sent);
        full.mentions = vec![mention(ME, MentionKind::Person)];
        full.reactions = vec![Reaction {
            key: "like".into(),
            users: vec![ME.into()],
        }];
        c.learn(&full, ME);
        assert!(c.mentions_me && c.i_reacted);
    }

    #[test]
    fn may_wait_picks_the_ones_worth_fetching() {
        let now = at("2026-12-15T12:00:00Z");
        // A group message without a known mention may still wait: its full message decides.
        assert!(may_wait(&group(false), ME, now, &clock()));
        // Unread, mine or too new: never.
        let unread = Candidate {
            read: false,
            ..group(false)
        };
        assert!(!may_wait(&unread, ME, now, &clock()));
        let mine = Candidate {
            sender_mri: ME.into(),
            ..group(false)
        };
        assert!(!may_wait(&mine, ME, now, &clock()));
        assert!(!may_wait(
            &group(false),
            ME,
            at("2026-12-14T11:00:00Z"),
            &clock()
        ));
    }
}
