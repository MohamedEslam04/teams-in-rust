//! Writes wait as drafts. A `draft_*` tool freezes exactly what would happen (the `Action`) and
//! shows the user a preview; only `send_draft` with the draft's id does it, once, within
//! [`LIFETIME_MS`]. The action is never rebuilt from what the send call says.

use crate::policy::{KeyError, Resource};
use calendar::Rsvp;
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use teams_proto::delivery::Importance;
use teams_proto::model::Message;
use teams_proto::presence::Availability;

/// How long a draft can be sent: 10 minutes.
pub const LIFETIME_MS: i64 = 10 * 60 * 1000;

/// The last client message id this server handed out (see [`client_message_id`]).
static LAST_CLIENT_MESSAGE_ID: AtomicI64 = AtomicI64::new(0);

/// A client message id for a new message draft: `now` in milliseconds, or one more than the last
/// id handed out when that is not later. Two drafts made in the same millisecond (parallel
/// `draft_message` calls) must not share one: the official Teams client shows the messages that
/// carry the same client message id as one message, so all but one of them vanish there. Numeric,
/// like Teams' own ids; the files sent after a message add one digit to it (`gateway`).
pub fn client_message_id(now: i64) -> String {
    next_client_message_id(&LAST_CLIENT_MESSAGE_ID, now)
}

fn next_client_message_id(last: &AtomicI64, now: i64) -> String {
    let mut prev = last.load(Ordering::SeqCst);
    loop {
        let next = now.max(prev + 1);
        match last.compare_exchange(prev, next, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return next.to_string(),
            Err(actual) => prev = actual,
        }
    }
}

/// What sending a draft does.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// A message; `quote` is the `qtdMsgs` property of a reply in a chat. In a channel `chat_id`
    /// is the channel for a new post (with its `subject` line, if any) or the thread
    /// (`<channel>;messageid=<root>`) for a reply in it. The client message id is fixed when the
    /// draft is made, so a retried send does not post twice. `files` are files from this
    /// computer, frozen with their size and hash (`uploads`): pictures go inside the message,
    /// other files follow it, one message each. `html` is empty when only files are sent.
    Message {
        chat_id: String,
        html: String,
        quote: Option<String>,
        subject: Option<String>,
        client_message_id: String,
        files: Vec<super::uploads::Upload>,
        /// The people (or channel) the message @mentions: its HTML holds one span for each.
        mentions: Vec<teams_proto::mentions::Mention>,
        /// Standard, Important (a red "IMPORTANT!" label) or Urgent (Teams repeats the
        /// notification until it is read).
        importance: Importance,
    },
    /// A chat message Teams sends at `send_at_ms` (the user's scheduled send): text only, no
    /// files, mentions or quote, which the scheduled-message service does not carry.
    Schedule {
        chat_id: String,
        html: String,
        send_at_ms: i64,
    },
    /// Cancels a scheduled message of `chat_id` (`id` from the scheduled-message list).
    CancelScheduled { chat_id: String, id: String },
    /// Replaces the content of one of the user's own messages. In a channel `chat_id` is the
    /// channel for a post and the thread (`<channel>;messageid=<root>`) for a reply. `html` is the
    /// whole new content; `mentions` are the people (or channel) it @mentions, and an edit drops
    /// every mention not sent again. `files` are pictures from this computer (never other files),
    /// frozen like a message's: each is uploaded at send time and shown at the end of the
    /// message.
    EditMessage {
        chat_id: String,
        message_id: String,
        html: String,
        mentions: Vec<teams_proto::mentions::Mention>,
        files: Vec<super::uploads::Upload>,
    },
    /// Deletes one of the user's own messages (Teams keeps a soft-deleted message for a moment,
    /// so [`Action::UndeleteMessage`] can bring it back). In a channel `chat_id` is the channel
    /// for a post and the thread for a reply.
    DeleteMessage { chat_id: String, message_id: String },
    /// Brings back one of the user's own messages deleted a moment ago.
    UndeleteMessage { chat_id: String, message_id: String },
    /// A reaction, or (with `remove`) the user's own reaction taken away again; in a channel
    /// `chat_id` is the channel for a post and the thread for a reply.
    Reaction {
        chat_id: String,
        message_id: String,
        key: String,
        remove: bool,
    },
    /// Forwards one message of `from` (a chat, a channel, or a channel thread
    /// `<channel>;messageid=<root>`) to the chat or channel `to`, with an optional note (`note_html`
    /// is empty without one; `mentions` are the people the note @mentions). Both conversations
    /// are checked when it is sent.
    Forward {
        from: String,
        message_id: String,
        to: String,
        note_html: String,
        mentions: Vec<teams_proto::mentions::Mention>,
    },
    /// Pins (`pinned`) or unpins a message of a chat for everyone in it.
    PinMessage {
        chat_id: String,
        message_id: String,
        pinned: bool,
    },
    /// Saves (`saved`) or unsaves a message for the user only. `chat_id` is the chat or channel
    /// (never the thread); `root_id` is the post a channel reply belongs to, else the message
    /// itself.
    SaveMessage {
        chat_id: String,
        root_id: String,
        message_id: String,
        saved: bool,
    },
    /// Marks a chat unread from the message after `previous_id` (`"0"` for the whole chat).
    MarkUnread {
        chat_id: String,
        previous_id: String,
    },
    /// Marks everything up to `message` (the newest one when the draft was made) as read.
    MarkRead {
        chat_id: String,
        message: Box<Message>,
    },
    /// Forces a status until `until_iso`, or (with `None`) goes back to the automatic status.
    Presence {
        availability: Option<Availability>,
        until_iso: Option<String>,
    },
    /// Sets (or, with empty text, clears) the status message.
    StatusNote {
        text: String,
        until_iso: Option<String>,
    },
    /// Answers a meeting invitation; the organizer gets the answer. `meeting_chat` is the key of
    /// the meeting's chat, whose setting the answer needs: it is frozen with the draft, because
    /// the event id alone does not name it.
    MeetingResponse {
        event_id: String,
        meeting_chat: String,
        rsvp: Rsvp,
        comment: String,
    },
}

impl Action {
    /// The kind of write, as the audit log names it.
    pub fn kind(&self) -> &'static str {
        match self {
            Action::Message { chat_id, .. } if in_channel(chat_id) => {
                if chat_id.contains(";messageid=") {
                    "thread_reply"
                } else {
                    "post"
                }
            }
            Action::Message { quote: None, .. } => "message",
            Action::Message { quote: Some(_), .. } => "reply",
            Action::EditMessage { .. } => "edit_message",
            Action::DeleteMessage { .. } => "delete_message",
            Action::UndeleteMessage { .. } => "undelete_message",
            Action::Reaction { remove: false, .. } => "reaction",
            Action::Reaction { remove: true, .. } => "remove_reaction",
            Action::Forward { .. } => "forward",
            Action::PinMessage { pinned: true, .. } => "pin_message",
            Action::PinMessage { pinned: false, .. } => "unpin_message",
            Action::SaveMessage { saved: true, .. } => "save_message",
            Action::SaveMessage { saved: false, .. } => "unsave_message",
            Action::MarkUnread { .. } => "mark_unread",
            Action::Schedule { .. } => "schedule_message",
            Action::CancelScheduled { .. } => "cancel_scheduled",
            Action::MarkRead { .. } => "mark_read",
            Action::Presence { .. } => "presence",
            Action::StatusNote { .. } => "status_note",
            Action::MeetingResponse { .. } => "meeting_response",
        }
    }

    /// The chat or meeting it writes to, if any (for a forward, the chat it goes to).
    pub fn target(&self) -> Option<&str> {
        match self {
            Action::Message { chat_id, .. }
            | Action::EditMessage { chat_id, .. }
            | Action::DeleteMessage { chat_id, .. }
            | Action::UndeleteMessage { chat_id, .. }
            | Action::Reaction { chat_id, .. }
            | Action::PinMessage { chat_id, .. }
            | Action::SaveMessage { chat_id, .. }
            | Action::MarkUnread { chat_id, .. }
            | Action::Schedule { chat_id, .. }
            | Action::CancelScheduled { chat_id, .. }
            | Action::MarkRead { chat_id, .. } => Some(chat_id),
            Action::Forward { to, .. } => Some(to),
            Action::MeetingResponse { event_id, .. } => Some(event_id),
            Action::Presence { .. } | Action::StatusNote { .. } => None,
        }
    }

    /// What it touches, for the access check at send time: the chat (by canonical key), the
    /// meeting (by its chat's key) for a meeting answer, the user's own status for presence and
    /// status message. A channel or channel thread id gives the channel, whose level `send_draft`
    /// checks like a chat's. A forward touches the conversation it goes to; the one it comes from
    /// is [`Action::source`].
    pub fn resource(&self) -> Result<Resource, KeyError> {
        match self {
            Action::Message { chat_id, .. }
            | Action::EditMessage { chat_id, .. }
            | Action::DeleteMessage { chat_id, .. }
            | Action::UndeleteMessage { chat_id, .. }
            | Action::Reaction { chat_id, .. }
            | Action::PinMessage { chat_id, .. }
            | Action::SaveMessage { chat_id, .. }
            | Action::MarkUnread { chat_id, .. }
            | Action::Schedule { chat_id, .. }
            | Action::CancelScheduled { chat_id, .. }
            | Action::MarkRead { chat_id, .. } => Resource::from_conversation_id(chat_id),
            Action::Forward { to, .. } => Resource::from_conversation_id(to),
            Action::MeetingResponse { meeting_chat, .. } => Resource::meeting(meeting_chat),
            Action::Presence { .. } | Action::StatusNote { .. } => Ok(Resource::SelfStatus),
        }
    }
}

impl Action {
    /// The conversation a forward takes its message from, which send time checks as well as the
    /// one it goes to; `None` for every other action.
    pub fn source(&self) -> Option<Result<Resource, KeyError>> {
        match self {
            Action::Forward { from, .. } => Some(Resource::from_conversation_id(from)),
            _ => None,
        }
    }
}

/// True when a conversation id names a channel or one of its threads.
fn in_channel(id: &str) -> bool {
    matches!(Resource::from_conversation_id(id), Ok(Resource::Channel(_)))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub action: Action,
    /// What the draft touches, kept so `send_draft` checks the same resource again.
    pub resource: Resource,
    pub preview: String,
    created_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftError {
    /// No such draft: never made, already sent or discarded, or made by an earlier server.
    Unknown,
    /// Older than [`LIFETIME_MS`]; it is gone now.
    Expired,
}

impl std::fmt::Display for DraftError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            DraftError::Unknown => {
                "no such draft (it was sent, discarded, or made before this server started)"
            }
            DraftError::Expired => "the draft expired; make a new one and show it to the user",
        })
    }
}

/// The drafts of one server process.
#[derive(Debug)]
pub struct DraftStore {
    /// Part of every id, so an id from an earlier server never matches a new draft.
    prefix: String,
    next: u64,
    drafts: HashMap<String, Draft>,
}

impl DraftStore {
    pub fn new(started_ms: i64) -> DraftStore {
        DraftStore {
            prefix: format!("{:x}", started_ms.rem_euclid(1 << 32)),
            next: 1,
            drafts: HashMap::new(),
        }
    }

    /// Keeps a draft and returns its id.
    pub fn add(
        &mut self,
        action: Action,
        resource: Resource,
        preview: String,
        now_ms: i64,
    ) -> String {
        self.prune(now_ms);
        let id = format!("draft-{}-{}", self.prefix, self.next);
        self.next += 1;
        self.drafts.insert(
            id.clone(),
            Draft {
                action,
                resource,
                preview,
                created_ms: now_ms,
            },
        );
        id
    }

    /// Removes and returns a draft that can still be sent.
    pub fn take(&mut self, id: &str, now_ms: i64) -> Result<Draft, DraftError> {
        let d = self.drafts.remove(id).ok_or(DraftError::Unknown)?;
        if now_ms - d.created_ms > LIFETIME_MS {
            return Err(DraftError::Expired);
        }
        self.prune(now_ms);
        Ok(d)
    }

    /// Drops a draft; false when there was none.
    /// How many drafts are kept.
    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.drafts.len()
    }

    pub fn discard(&mut self, id: &str) -> bool {
        self.drafts.remove(id).is_some()
    }

    fn prune(&mut self, now_ms: i64) {
        self.drafts
            .retain(|_, d| now_ms - d.created_ms <= LIFETIME_MS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(text: &str) -> Action {
        Action::StatusNote {
            text: text.into(),
            until_iso: None,
        }
    }

    #[test]
    fn client_message_ids_never_repeat_within_a_millisecond_or_go_backwards() {
        let last = AtomicI64::new(0);
        let ids: Vec<i64> = [1000, 1000, 1000, 999, 5000]
            .into_iter()
            .map(|now| next_client_message_id(&last, now).parse().unwrap())
            .collect();
        assert_eq!(ids, [1000, 1001, 1002, 1003, 5000]);
    }

    #[test]
    fn parallel_drafts_get_different_client_message_ids() {
        let now = 1_796_888_903_256;
        let ids: std::collections::HashSet<String> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..16)
                .map(|_| s.spawn(|| client_message_id(now)))
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(ids.len(), 16);
    }

    #[test]
    fn a_draft_is_sent_once() {
        let mut s = DraftStore::new(1_000);
        let id = s.add(note("a"), Resource::SelfStatus, "preview".into(), 5_000);
        let d = s.take(&id, 6_000).unwrap();
        assert_eq!(d.action, note("a"));
        assert_eq!(d.preview, "preview");
        assert_eq!(s.take(&id, 6_000), Err(DraftError::Unknown));
    }

    #[test]
    fn an_old_draft_expires() {
        let mut s = DraftStore::new(1_000);
        let id = s.add(note("a"), Resource::SelfStatus, String::new(), 0);
        assert_eq!(s.take(&id, LIFETIME_MS + 1), Err(DraftError::Expired));
        let id = s.add(note("b"), Resource::SelfStatus, String::new(), 0);
        assert!(
            s.take(&id, LIFETIME_MS).is_ok(),
            "the last millisecond still counts"
        );
    }

    #[test]
    fn ids_are_unique_and_do_not_survive_a_restart() {
        let mut s = DraftStore::new(1_000);
        let a = s.add(note("a"), Resource::SelfStatus, String::new(), 0);
        let b = s.add(note("b"), Resource::SelfStatus, String::new(), 0);
        assert_ne!(a, b);
        let mut later = DraftStore::new(2_000);
        let c = later.add(note("c"), Resource::SelfStatus, String::new(), 0);
        assert_ne!(a, c, "a new server never reuses an old id");
        assert_eq!(later.take(&a, 0), Err(DraftError::Unknown));
    }

    #[test]
    fn a_discarded_draft_cannot_be_sent() {
        let mut s = DraftStore::new(1_000);
        let id = s.add(note("a"), Resource::SelfStatus, String::new(), 0);
        assert!(s.discard(&id));
        assert!(!s.discard(&id));
        assert_eq!(s.take(&id, 0), Err(DraftError::Unknown));
    }

    #[test]
    fn a_draft_keeps_the_resource_it_was_made_for() {
        let mut s = DraftStore::new(1_000);
        let chat = Resource::Chat("48:notes".into());
        let id = s.add(note("a"), chat.clone(), String::new(), 0);
        assert_eq!(s.take(&id, 0).unwrap().resource, chat);
    }

    #[test]
    fn an_action_names_the_resource_it_touches() {
        let msg = Action::Message {
            chat_id: " 19:abc@thread.v2 ".into(),
            html: String::new(),
            quote: None,
            subject: None,
            client_message_id: "1".into(),
            files: Vec::new(),
            mentions: Vec::new(),
            importance: Importance::Standard,
        };
        assert_eq!(
            msg.resource(),
            Ok(Resource::Chat("19:abc@thread.v2".into()))
        );
        // A channel thread is its channel: send_draft checks the channel's level.
        let in_channel = Action::Message {
            chat_id: "19:c@thread.tacv2;messageid=17".into(),
            html: String::new(),
            quote: None,
            subject: None,
            client_message_id: "1".into(),
            files: Vec::new(),
            mentions: Vec::new(),
            importance: Importance::Standard,
        };
        assert_eq!(
            in_channel.resource(),
            Ok(Resource::Channel("19:c@thread.tacv2".into()))
        );
        let unknown = Action::Reaction {
            chat_id: "48:calllogs".into(),
            message_id: "1".into(),
            key: "like".into(),
            remove: false,
        };
        assert_eq!(unknown.resource(), Err(KeyError::Unknown));
        let bad = Action::Reaction {
            chat_id: "a b".into(),
            message_id: "1".into(),
            key: "like".into(),
            remove: false,
        };
        assert_eq!(bad.resource(), Err(KeyError::Malformed));
        let rsvp = Action::MeetingResponse {
            event_id: "E".into(),
            meeting_chat: "19:meeting_abc@thread.v2".into(),
            rsvp: Rsvp::Accept,
            comment: String::new(),
        };
        assert_eq!(
            rsvp.resource(),
            Ok(Resource::Meeting("19:meeting_abc@thread.v2".into()))
        );
        let no_chat = Action::MeetingResponse {
            event_id: "E".into(),
            meeting_chat: "19:c@thread.tacv2".into(),
            rsvp: Rsvp::Accept,
            comment: String::new(),
        };
        assert_eq!(no_chat.resource(), Err(KeyError::Unknown));
        assert_eq!(note("x").resource(), Ok(Resource::SelfStatus));
    }

    #[test]
    fn actions_name_their_kind_and_target() {
        let reply = Action::Message {
            chat_id: "48:notes".into(),
            html: String::new(),
            quote: Some("[]".into()),
            subject: None,
            client_message_id: "1".into(),
            files: Vec::new(),
            mentions: Vec::new(),
            importance: Importance::Standard,
        };
        assert_eq!(reply.kind(), "reply");
        let in_channel = |chat_id: &str| Action::Message {
            chat_id: chat_id.into(),
            html: String::new(),
            quote: None,
            subject: Some("Release".into()),
            client_message_id: "1".into(),
            files: Vec::new(),
            mentions: Vec::new(),
            importance: Importance::Standard,
        };
        assert_eq!(in_channel("19:c@thread.tacv2").kind(), "post");
        let thread = in_channel("19:c@thread.tacv2;messageid=17");
        assert_eq!(thread.kind(), "thread_reply");
        assert_eq!(thread.target(), Some("19:c@thread.tacv2;messageid=17"));
        let rsvp = Action::MeetingResponse {
            event_id: "E1".into(),
            meeting_chat: "19:meeting_abc@thread.v2".into(),
            rsvp: Rsvp::Accept,
            comment: String::new(),
        };
        assert_eq!(rsvp.target(), Some("E1"));
        let edit = Action::EditMessage {
            chat_id: "19:c@thread.tacv2;messageid=17".into(),
            message_id: "18".into(),
            html: String::new(),
            mentions: Vec::new(),
            files: Vec::new(),
        };
        assert_eq!(edit.kind(), "edit_message");
        assert_eq!(edit.target(), Some("19:c@thread.tacv2;messageid=17"));
        assert_eq!(
            edit.resource(),
            Ok(Resource::Channel("19:c@thread.tacv2".into()))
        );
        assert_eq!(note("x").target(), None);
    }
    #[test]
    fn the_message_actions_name_their_kind_target_and_resource() {
        let chat = "19:abc@thread.v2".to_string();
        let thread = "19:c@thread.tacv2;messageid=17".to_string();
        let channel = Ok(Resource::Channel("19:c@thread.tacv2".into()));
        let delete = Action::DeleteMessage {
            chat_id: thread.clone(),
            message_id: "18".into(),
        };
        assert_eq!(delete.kind(), "delete_message");
        assert_eq!(delete.target(), Some(thread.as_str()));
        assert_eq!(delete.resource(), channel);
        let undelete = Action::UndeleteMessage {
            chat_id: chat.clone(),
            message_id: "18".into(),
        };
        assert_eq!(undelete.kind(), "undelete_message");
        assert_eq!(undelete.resource(), Ok(Resource::Chat(chat.clone())));
        let reaction = |remove| Action::Reaction {
            chat_id: chat.clone(),
            message_id: "18".into(),
            key: "like".into(),
            remove,
        };
        assert_eq!(reaction(false).kind(), "reaction");
        assert_eq!(reaction(true).kind(), "remove_reaction");
        let pin = |pinned| Action::PinMessage {
            chat_id: chat.clone(),
            message_id: "18".into(),
            pinned,
        };
        assert_eq!(pin(true).kind(), "pin_message");
        assert_eq!(pin(false).kind(), "unpin_message");
        let save = |saved| Action::SaveMessage {
            chat_id: "19:c@thread.tacv2".into(),
            root_id: "17".into(),
            message_id: "18".into(),
            saved,
        };
        assert_eq!(save(true).kind(), "save_message");
        assert_eq!(save(false).kind(), "unsave_message");
        assert_eq!(save(true).resource(), channel);
        let unread = Action::MarkUnread {
            chat_id: chat.clone(),
            previous_id: "0".into(),
        };
        assert_eq!(unread.kind(), "mark_unread");
        assert_eq!(unread.resource(), Ok(Resource::Chat(chat)));
    }

    #[test]
    fn a_forward_touches_where_it_goes_and_names_where_it_comes_from() {
        let forward = Action::Forward {
            from: "19:c@thread.tacv2;messageid=17".into(),
            message_id: "18".into(),
            to: "19:abc@thread.v2".into(),
            note_html: String::new(),
            mentions: Vec::new(),
        };
        assert_eq!(forward.kind(), "forward");
        assert_eq!(forward.target(), Some("19:abc@thread.v2"));
        assert_eq!(
            forward.resource(),
            Ok(Resource::Chat("19:abc@thread.v2".into()))
        );
        assert_eq!(
            forward.source(),
            Some(Ok(Resource::Channel("19:c@thread.tacv2".into())))
        );
        assert_eq!(note("x").source(), None);
    }
}
