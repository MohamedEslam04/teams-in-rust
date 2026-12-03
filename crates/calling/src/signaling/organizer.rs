//! What an organizer or presenter does to others in a meeting: mute them, remove them (or deny a
//! person waiting in the lobby), spotlight them, lower their hands, lock the meeting, change a
//! role, and end the meeting for everyone.
//!
//! Each operation is one request on the conversation's link of its name (else
//! `<controller>/<name>`, as [`super::controls`] addresses its own); the outcome shows in the
//! roster that follows (`serverMuted`, a `spotlight` state, the person gone), not in the answer.
//! The link names are the ones Teams web reads from a joined conversation (`mute`,
//! `removeParticipant`, `publishState`, `removeState`, `updateMeetingSettings`,
//! `updateParticipantRole`, and `DELETE` on the `conversationController` for the end).
//!
//! Bodies: rusty-teams `crates/calling/src/organizer.rs` and `signaling.rs` (MIT), each run live
//! there with guests (its ROADMAP, "Organizer controls" and "People panel, roles, lock"): mute and
//! mute all, deny, remove, spotlight on and off, lower a hand and all hands, lock and unlock,
//! make attendee, End meeting. Facts also from the Teams web client's code (read, not copied):
//! the mute body (`from`, `scope`, `muteParticipants`, `mediaTypes: ["audio"]`) and the end for
//! all (`DELETE` with `ConversationEndForAllInitiated`). Mute all names everyone with the
//! `specified` scope: rusty-teams found that `all` answers 202 and mutes nobody.
//!
//! UNVERIFIED live in IronTeams: every operation here (the shapes are rusty-teams' live ones);
//! "make presenter" (rusty-teams ran "make attendee"); spotlighting ourselves (rusty-teams' body,
//! not run there either); reading the lock from a conversation update ([`meeting_locked`]: the
//! shape rusty-teams parses).

use super::CallSession;
use super::controls::{Controls, control_url, remove_state_body};
use super::roster::MeetingRole;
use crate::error::{Error, Result};
use crate::types::Links;
use reqwest::Method;
use serde_json::{Value, json};

const SPECIFIED: &str = "specified";

/// One operation of an organizer or presenter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Moderation {
    /// Mute these people (their MRIs) for everyone: the service mutes them (`serverMuted`).
    Mute(Vec<String>),
    /// Remove a person from the meeting, or deny one waiting in the lobby.
    Remove { mri: String, display_name: String },
    /// Spotlight a person for everyone.
    Spotlight(String),
    /// Withdraw published states by their `stateId`: a spotlight, or someone's raised hand.
    RemoveStates(Vec<String>),
    /// Lower every raised hand.
    LowerAllHands,
    /// Lock (`true`) or unlock the meeting: nobody new can join while it is locked.
    Lock(bool),
    /// Make a person a presenter or an attendee.
    Role { mri: String, role: MeetingRole },
    /// End the meeting for everyone in it.
    EndForAll,
}

/// The request one [`Moderation`] sends.
#[derive(Debug, Clone, PartialEq)]
pub struct ModerationRequest {
    /// The operation's name for the request log.
    pub op: &'static str,
    pub method: Method,
    pub url: String,
    pub body: Value,
}

/// The request for `m`. Published-state operations take the next sequence number of
/// `controls`. Fails only for the end for all with no controller to delete.
pub fn moderation_request(
    s: &CallSession,
    links: &Links,
    controller: &str,
    controls: &mut Controls,
    m: &Moderation,
) -> Result<ModerationRequest> {
    let at = |name: &str| control_url(links, controller, name);
    let (op, method, url, body) = match m {
        Moderation::Mute(mris) => (
            "mute_participants",
            Method::POST,
            at("mute"),
            mute_body(s, mris),
        ),
        Moderation::Remove { mri, display_name } => (
            "remove_participant",
            Method::POST,
            at("removeParticipant"),
            remove_participant_body(s, mri, display_name),
        ),
        Moderation::Spotlight(mri) => (
            "publish_state",
            Method::POST,
            at("publishState"),
            spotlight_body(s, controls.next_state_sequence(), mri),
        ),
        Moderation::RemoveStates(ids) => (
            "remove_state",
            Method::POST,
            at("removeState"),
            remove_state_body(s, controls.next_state_sequence(), ids),
        ),
        Moderation::LowerAllHands => (
            "remove_state",
            Method::POST,
            at("removeState"),
            lower_all_hands_body(s, controls.next_state_sequence()),
        ),
        Moderation::Lock(locked) => (
            "update_meeting_settings",
            Method::PUT,
            at("updateMeetingSettings"),
            lock_body(s, *locked, controls.next_state_sequence()),
        ),
        Moderation::Role { mri, role } => (
            "update_participant_role",
            Method::POST,
            at("updateParticipantRole"),
            role_body(s, mri, *role),
        ),
        Moderation::EndForAll => {
            if controller.is_empty() {
                return Err(Error::Protocol(
                    "no conversation controller to end the meeting on".into(),
                ));
            }
            (
                "end_for_all",
                Method::DELETE,
                controller.to_owned(),
                end_for_all_body(s),
            )
        }
    };
    Ok(ModerationRequest {
        op,
        method,
        url,
        body,
    })
}

/// `POST mute`: mute each of `mris`.
pub fn mute_body(s: &CallSession, mris: &[String]) -> Value {
    json!({
        "from": s.me.wire(),
        "scope": SPECIFIED,
        "muteParticipants": mris.iter().map(|mri| json!({"id": mri})).collect::<Vec<_>>(),
        "mediaTypes": ["audio"],
    })
}

/// `POST removeParticipant`: take `mri` out of the meeting or its lobby. The outcome comes on our
/// `conversation/removeParticipantSuccess` or `removeParticipantFailure` callback.
pub fn remove_participant_body(s: &CallSession, mri: &str, display_name: &str) -> Value {
    json!({
        "participants": {
            "from": s.me.wire(),
            "to": [{"id": mri, "displayName": display_name}],
        },
        "links": {
            "removeParticipantSuccess": s.callbacks.conversation("removeParticipantSuccess"),
            "removeParticipantFailure": s.callbacks.conversation("removeParticipantFailure"),
        },
    })
}

/// `POST publishState`: spotlight `mri` for everyone. Someone else is named in `to`; our own
/// spotlight has no target.
pub fn spotlight_body(s: &CallSession, sequence: u64, mri: &str) -> Value {
    let mut body = json!({
        "from": s.me.wire(),
        "publishedState": {
            "stateType": "spotlight",
            "level": "user",
            "content": {},
            "sequenceNumber": sequence,
        },
    });
    if mri != s.me.mri {
        body["scope"] = json!(SPECIFIED);
        body["to"] = json!([{"id": mri}]);
    }
    body
}

/// `POST removeState`: every raised hand goes down.
pub fn lower_all_hands_body(s: &CallSession, sequence: u64) -> Value {
    json!({
        "from": s.me.wire(),
        "sequenceNumber": sequence,
        "scope": "all",
        "stateType": "raiseHands",
    })
}

/// `PUT updateMeetingSettings`: lock or unlock the meeting.
pub fn lock_body(s: &CallSession, locked: bool, sequence: u64) -> Value {
    json!({
        "from": s.me.wire(),
        "meetingSettings": {"lockMeeting": locked},
        "sequenceNumber": sequence,
    })
}

/// `POST updateParticipantRole`: give `mri` the role.
pub fn role_body(s: &CallSession, mri: &str, role: MeetingRole) -> Value {
    json!({
        "from": s.me.wire(),
        "scope": SPECIFIED,
        "to": [{"id": mri, "meetingRole": role.name()}],
    })
}

/// `DELETE <conversationController>`: the meeting ends for everyone.
pub fn end_for_all_body(s: &CallSession) -> Value {
    json!({
        "participants": {"from": s.me.wire()},
        "conversationTransactionEnd": {"reason": "noError", "code": 0, "phrase": "ConversationEndForAllInitiated"},
        "callTransactionEnd": {"code": 0, "phrase": "CallEndReasonLocalUserInitiated"},
    })
}

/// Whether the meeting is locked, from a conversation answer or update: its `meetingCapability`
/// (under `meetingDetails`, or anywhere in the body) `lockMeeting`. `None` when it says nothing.
pub fn meeting_locked(body: &Value) -> Option<bool> {
    find_key(body, "meetingCapability")?["lockMeeting"].as_bool()
}

/// The first value named `key`, searching the body depth first.
fn find_key<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(map) => map
            .get(key)
            .or_else(|| map.values().find_map(|x| find_key(x, key))),
        Value::Array(items) => items.iter().find_map(|x| find_key(x, key)),
        _ => None,
    }
}

impl super::NgcClient {
    /// Sends one organizer operation ([`moderation_request`]). Returns the service's status; the
    /// effect shows in the roster that follows.
    pub async fn moderate(&self, s: &CallSession, r: &ModerationRequest) -> Result<u16> {
        self.send(r.op, s, r.method.clone(), &r.url, Some(&r.body))
            .await
            .map(|answer| answer.status)
    }
}
