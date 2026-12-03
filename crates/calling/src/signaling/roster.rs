//! The meeting roster: who is in the call or the lobby, their role, mute state and raised hand.
//!
//! The join answer carries a snapshot (`roster`); `conversation/rosterUpdate/` pushes are deltas
//! (`type: Delta`) that carry each changed participant in full, keyed by MRI, with a rising
//! `version`. A participant whose `state` is no longer `active` has left.
//!
//! Shapes: rusty-teams `crates/calling/src/roster.rs` (MIT), mautrix-teams `calls.go` and
//! `docs/openapi/teams-webclient.yaml` `RosterUpdate` (AGPL, facts only), teams-lite
//! `NATIVE-CALLING.md` (measured frame, facts only).

use crate::types::Links;
use serde_json::Value;

const ACTIVE: &str = "active";
/// A camera stream's `type` (its `label` is `main-video`).
const VIDEO: &str = "video";
/// A screen share's stream `type` and `label`.
const SCREEN: &str = "applicationsharing-video";
const SENDING: [&str; 2] = ["sendonly", "sendrecv"];
/// A stream direction that neither sends nor receives: every stream of a participant on hold.
const INACTIVE: &str = "inactive";
const RAISE_HANDS: &str = "raiseHands";
const SPOTLIGHT: &str = "spotlight";
const ROLE_KEYS: [&str; 2] = ["meetingRole", "role"];
/// The role lists Teams web reads beside `meetingRole`: the participant's, and each endpoint's.
const ROLE_LISTS: [&str; 2] = ["meetingRoles", "endpointMeetingRoles"];

/// A participant's role in the meeting (`meetingRole`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeetingRole {
    Organizer,
    Presenter,
    Attendee,
}

impl MeetingRole {
    /// A role as the roster names it (any case). A co-organizer counts as an organizer; `role`
    /// values such as `admin` or `guest` are no meeting role.
    pub fn parse(text: &str) -> Option<MeetingRole> {
        match text.to_ascii_lowercase().as_str() {
            "organizer" | "coorganizer" => Some(MeetingRole::Organizer),
            "presenter" => Some(MeetingRole::Presenter),
            "attendee" => Some(MeetingRole::Attendee),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            MeetingRole::Organizer => "organizer",
            MeetingRole::Presenter => "presenter",
            MeetingRole::Attendee => "attendee",
        }
    }
}

/// Where a participant is: waiting in the lobby, or in the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// Every endpoint waits under `lobby`, none is under `call`.
    Lobby,
    Connected,
}

/// A raised hand (`publishedStates[]` entry of type `raiseHands`). A spotlight (type `spotlight`)
/// has the same shape: what `removeState` names to withdraw it, and its place in the queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RaisedHand {
    /// What `removeState` names to lower it.
    pub state_id: String,
    /// The place in the hand queue (`typeRank`, 1 = first).
    pub rank: Option<u64>,
}

/// One device of a participant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RosterEndpoint {
    pub id: String,
    pub participant_id: Option<String>,
    /// Has a `call` (media joined).
    pub in_call: bool,
    /// Has a `lobby` (waiting to be admitted).
    pub in_lobby: bool,
    /// `endpointState.state.isMuted`: muted by its own user.
    pub self_muted: bool,
    /// An audio stream of its call is `serverMuted` (muted by the meeting).
    pub server_muted: bool,
    /// `endpointState.endpointStateSequenceNumber`: the last mute update the service took from
    /// this device (ours must rise above it to be taken).
    pub state_sequence: Option<u64>,
    /// `sourceId`s of its call's audio streams.
    pub audio_sources: Vec<u32>,
    /// The `sourceId` (MSI) of its camera stream while that stream sends.
    pub video_source: Option<u32>,
    /// The `sourceId` of its screen share (`applicationsharing-video`) while that stream sends.
    pub screen_source: Option<u32>,
    /// `(type, direction)` of every stream of its call, in the roster's order: what [`hold_trace`]
    /// logs and what `held` is read from.
    pub streams: Vec<(String, String)>,
    /// In the call, and every stream of its call is `inactive` (a call with no stream is not on
    /// hold). UNVERIFIED: how Teams marks a participant who joined another meeting; no roster of
    /// a held participant was captured yet, [`hold_trace`] logs what the live one looks like.
    pub held: bool,
}

/// One participant as the roster last reported them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RosterParticipant {
    pub mri: String,
    pub display_name: String,
    /// The tenant the participant belongs to (`details.tenantId`; UNVERIFIED in a roster, the
    /// call invitation's `from` carries it), as the service wrote it.
    pub tenant_id: Option<String>,
    /// The roster flags them as a guest (`details.isGuest`, or `details.userType` `Guest`;
    /// UNVERIFIED shape).
    pub guest: bool,
    pub role: Option<MeetingRole>,
    pub presence: Presence,
    /// Every endpoint in the call is self-muted.
    pub self_muted: bool,
    /// Every endpoint in the call is server-muted.
    pub server_muted: bool,
    /// Every endpoint in the call is on hold ([`RosterEndpoint::held`]): they are in another
    /// meeting or call.
    pub held: bool,
    pub hand: Option<RaisedHand>,
    /// Spotlit for everyone by an organizer or presenter (a `spotlight` published state; shape
    /// from rusty-teams `roster.rs`, verified live there).
    pub spotlight: Option<RaisedHand>,
    pub endpoints: Vec<RosterEndpoint>,
    pub version: u64,
    /// The roster names them as the presenter of the meeting's content-sharing session: a
    /// `contentSharing` object on the participant or one of its endpoints (the web client's
    /// shape; UNVERIFIED, teams-lite's tenant never sent one).
    pub content_sharing: bool,
    /// The `links` of that `contentSharing` object, if it has any (a viewer's way to ask the
    /// presenter for control, UNVERIFIED).
    pub sharing_links: Links,
}

impl RosterParticipant {
    /// Not heard in the call, whoever muted them.
    pub fn muted(&self) -> bool {
        self.self_muted || self.server_muted
    }

    fn in_call(&self) -> impl Iterator<Item = &RosterEndpoint> {
        self.endpoints.iter().filter(|e| e.in_call)
    }

    /// How many of their devices are in the call or its lobby. One account on two devices (a
    /// phone and a laptop) is one participant with two endpoints.
    pub fn devices(&self) -> usize {
        self.endpoints
            .iter()
            .filter(|e| e.in_call || e.in_lobby)
            .count()
    }

    /// The MSI of the camera they send, from their first endpoint in the call that sends one.
    pub fn video_source(&self) -> Option<u32> {
        self.in_call().find_map(|e| e.video_source)
    }

    /// The MSI of the screen they share, if they share one.
    pub fn screen_source(&self) -> Option<u32> {
        self.in_call().find_map(|e| e.screen_source)
    }
}

/// The roster of one conversation, in the order people first appeared.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Roster {
    participants: Vec<RosterParticipant>,
    /// `participantCounts.lobbyParticipants`, when the service reported it.
    pub lobby_count: Option<u32>,
}

/// The roster snapshot inside a conversation answer (the join answer, a `conversationUpdate`):
/// its `roster`, top level or under `conversationResponse`.
pub fn roster_snapshot(body: &Value) -> Option<&Value> {
    [
        body.get("roster"),
        body.pointer("/conversationResponse/roster"),
    ]
    .into_iter()
    .flatten()
    .find(|r| r.is_object())
}

// Adapted from rusty-teams (MIT), crates/calling/src/roster.rs `Roster::apply`/`apply_snapshot`.
impl Roster {
    pub fn participants(&self) -> &[RosterParticipant] {
        &self.participants
    }

    pub fn get(&self, mri: &str) -> Option<&RosterParticipant> {
        self.participants.iter().find(|p| p.mri == mri)
    }

    pub fn hand_of(&self, mri: &str) -> Option<&RaisedHand> {
        self.get(mri)?.hand.as_ref()
    }

    /// Everyone else in the call (not `own_mri`, not the lobby).
    fn others<'a>(&'a self, own_mri: &'a str) -> impl Iterator<Item = &'a RosterParticipant> {
        self.participants
            .iter()
            .filter(move |p| p.mri != own_mri && p.presence == Presence::Connected)
    }

    /// The others whose camera sends, with its MSI, in the roster's order: who a meeting's
    /// gallery can subscribe to (rusty-teams `roster.rs` `video_candidates`).
    pub fn video_candidates(&self, own_mri: &str) -> Vec<(String, u32)> {
        self.others(own_mri)
            .filter_map(|p| Some((p.mri.clone(), p.video_source()?)))
            .collect()
    }

    /// Who else shares a screen now, with the share's MSI (the first one, if several do).
    pub fn screen_sharer(&self, own_mri: &str) -> Option<(String, u32)> {
        self.others(own_mri)
            .find_map(|p| Some((p.mri.clone(), p.screen_source()?)))
    }

    /// Who else the roster names as the content-sharing presenter ([`RosterParticipant::
    /// content_sharing`]), whether or not their stream says it sends yet.
    pub fn content_presenter(&self, own_mri: &str) -> Option<String> {
        self.others(own_mri)
            .find(|p| p.content_sharing)
            .map(|p| p.mri.clone())
    }

    /// Applies a delta. An older `version` than the one known is ignored; a participant whose
    /// `state` is not `active` is removed. Returns whether anything changed.
    pub fn apply(&mut self, delta: &Value) -> bool {
        let before = self.clone();
        if let Some(n) = delta
            .pointer("/participantCounts/lobbyParticipants")
            .and_then(Value::as_u64)
        {
            self.lobby_count = Some(u32::try_from(n).unwrap_or(u32::MAX));
        }
        for (mri, p) in delta["participants"].as_object().into_iter().flatten() {
            let version = p["version"].as_u64().unwrap_or_default();
            let known = self.participants.iter().position(|m| &m.mri == mri);
            if known.is_some_and(|i| self.participants[i].version > version) {
                continue;
            }
            if p["state"].as_str() != Some(ACTIVE) {
                if let Some(i) = known {
                    self.participants.remove(i);
                }
                continue;
            }
            let next = participant_from(mri, p, version, known.map(|i| &self.participants[i]));
            match known {
                Some(i) => self.participants[i] = next,
                None => self.participants.push(next),
            }
        }
        *self != before
    }

    /// Applies a snapshot, which lists everyone present: people it no longer lists are dropped,
    /// unless a delta newer than the snapshot (`sequenceNumber`) reported them.
    pub fn apply_snapshot(&mut self, snapshot: &Value) -> bool {
        let before = self.clone();
        self.apply(snapshot);
        if let (Some(seq), Some(listed)) = (
            snapshot["sequenceNumber"].as_u64(),
            snapshot["participants"].as_object(),
        ) {
            self.participants
                .retain(|p| listed.contains_key(&p.mri) || p.version > seq);
        }
        *self != before
    }

    /// One line for a terminal: counts, then each person with their role and flags.
    /// `own_mri` is marked `you`. Holds display names: never write it to a file.
    pub fn summary(&self, own_mri: &str) -> String {
        let (lobby, call): (Vec<_>, Vec<_>) = self
            .participants
            .iter()
            .partition(|p| p.presence == Presence::Lobby);
        let name = |p: &RosterParticipant| {
            if p.display_name.is_empty() {
                "?".to_owned()
            } else {
                p.display_name.clone()
            }
        };
        let mut out = format!("{} in the call", call.len());
        if !lobby.is_empty() {
            out.push_str(&format!(", {} in the lobby", lobby.len()));
        }
        let people: Vec<String> = call
            .iter()
            .map(|p| {
                let mut flags = Vec::new();
                if p.mri == own_mri {
                    flags.push("you".to_owned());
                }
                if let Some(r) = p.role {
                    flags.push(r.name().to_owned());
                }
                if p.self_muted {
                    flags.push("muted".to_owned());
                }
                if p.server_muted {
                    flags.push("server-muted".to_owned());
                }
                if p.held {
                    flags.push("on hold".to_owned());
                }
                if let Some(h) = &p.hand {
                    flags.push(match h.rank {
                        Some(r) => format!("hand #{r}"),
                        None => "hand".to_owned(),
                    });
                }
                if flags.is_empty() {
                    name(p)
                } else {
                    format!("{} ({})", name(p), flags.join(", "))
                }
            })
            .collect();
        if !people.is_empty() {
            out.push_str(": ");
            out.push_str(&people.join(", "));
        }
        if !lobby.is_empty() {
            let waiting: Vec<String> = lobby.iter().map(|p| name(p)).collect();
            out.push_str("; lobby: ");
            out.push_str(&waiting.join(", "));
        }
        out
    }
}

/// A log line for each person in the call whose hold state or stream layout is new or changed
/// since `before`: the way to see what a participant on hold looks like in the live roster (the
/// shape is UNVERIFIED). `body` is the delta or snapshot that turned `before` into `after`; the
/// raw key names of each endpoint and of its `call` are listed, never their values, and never a
/// display name.
pub fn hold_trace(before: &Roster, after: &Roster, body: &Value) -> Vec<String> {
    let keys = |v: &Value| {
        v.as_object()
            .map(|o| o.keys().cloned().collect::<Vec<_>>().join(","))
            .unwrap_or_default()
    };
    after
        .participants()
        .iter()
        .filter(|p| p.presence == Presence::Connected)
        .filter(|p| {
            before.get(&p.mri).is_none_or(|old| {
                old.held != p.held
                    || !old
                        .endpoints
                        .iter()
                        .map(|e| &e.streams)
                        .eq(p.endpoints.iter().map(|e| &e.streams))
            })
        })
        .map(|p| {
            let raw = &body["participants"][p.mri.as_str()]["endpoints"];
            let endpoints: Vec<String> = p
                .endpoints
                .iter()
                .map(|e| {
                    let streams: Vec<String> = e
                        .streams
                        .iter()
                        .map(|(kind, dir)| format!("{kind}:{dir}"))
                        .collect();
                    format!(
                        "[in_call={} held={} streams={} keys={} call_keys={}]",
                        e.in_call,
                        e.held,
                        streams.join(","),
                        keys(&raw[e.id.as_str()]),
                        keys(&raw[e.id.as_str()]["call"]),
                    )
                })
                .collect();
            let tail: String = p
                .mri
                .chars()
                .rev()
                .take(6)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            format!(
                "roster hold: who=..{tail} held={} self_muted={} endpoints={} {}",
                p.held,
                p.self_muted,
                p.endpoints.len(),
                endpoints.join(" "),
            )
        })
        .collect()
}

fn participant_from(
    mri: &str,
    p: &Value,
    version: u64,
    previous: Option<&RosterParticipant>,
) -> RosterParticipant {
    let display_name = p
        .pointer("/details/displayName")
        .and_then(Value::as_str)
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .or_else(|| previous.map(|m| m.display_name.clone()))
        .unwrap_or_default();
    let tenant_id = p
        .pointer("/details/tenantId")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .or_else(|| previous.and_then(|m| m.tenant_id.clone()));
    let guest = p.pointer("/details/isGuest").and_then(Value::as_bool) == Some(true)
        || p.pointer("/details/userType")
            .and_then(Value::as_str)
            .is_some_and(|t| t.eq_ignore_ascii_case("guest"))
        || previous.is_some_and(|m| m.guest);
    let raw_endpoints: Vec<(&String, &Value)> =
        p["endpoints"].as_object().into_iter().flatten().collect();
    let endpoints: Vec<RosterEndpoint> = raw_endpoints
        .iter()
        .map(|(id, e)| endpoint_from(id, e))
        .collect();
    let in_call: Vec<&RosterEndpoint> = endpoints.iter().filter(|e| e.in_call).collect();
    let presence = if in_call.is_empty() && endpoints.iter().any(|e| e.in_lobby) {
        Presence::Lobby
    } else {
        Presence::Connected
    };
    let sharing = content_sharing_of(p, raw_endpoints.iter().map(|(_, e)| *e));
    let all = |f: fn(&RosterEndpoint) -> bool| !in_call.is_empty() && in_call.iter().all(|e| f(e));
    RosterParticipant {
        mri: mri.to_owned(),
        display_name,
        tenant_id,
        guest,
        role: role_of(p, raw_endpoints.iter().map(|(_, e)| *e)),
        presence,
        self_muted: all(|e| e.self_muted),
        server_muted: all(|e| e.server_muted),
        held: all(|e| e.held),
        hand: published_state(p, raw_endpoints.iter().map(|(_, e)| *e), RAISE_HANDS),
        spotlight: published_state(p, raw_endpoints.iter().map(|(_, e)| *e), SPOTLIGHT),
        content_sharing: sharing.is_some(),
        sharing_links: sharing
            .map(|c| super::bodies::parse_links(&c["links"]))
            .unwrap_or_default(),
        endpoints,
        version,
    }
}

/// The participant's `contentSharing` object: on the participant, on an endpoint, or on an
/// endpoint's call.
fn content_sharing_of<'a>(
    p: &'a Value,
    endpoints: impl Iterator<Item = &'a Value>,
) -> Option<&'a Value> {
    std::iter::once(p)
        .chain(endpoints.flat_map(|e| [e, &e["call"]]))
        .filter_map(|holder| holder.get("contentSharing"))
        .find(|c| c.is_object())
}

fn present(v: &Value, key: &str) -> bool {
    v.get(key).is_some_and(|x| !x.is_null())
}

/// The `sourceId` of the first stream of `endpoint`'s call that is of `kind` (by `type` or
/// `label`) and sends.
fn sending_source(endpoint: &Value, kind: &[&str]) -> Option<u32> {
    endpoint
        .pointer("/call/mediaStreams")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|s| {
            kind.contains(&s["type"].as_str().unwrap_or_default())
                || kind.contains(&s["label"].as_str().unwrap_or_default())
        })
        .filter(|s| SENDING.contains(&s["direction"].as_str().unwrap_or_default()))
        .find_map(|s| source_id(&s["sourceId"]))
}

fn endpoint_from(id: &str, e: &Value) -> RosterEndpoint {
    let audio: Vec<&Value> = e
        .pointer("/call/mediaStreams")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|s| s["type"].as_str() == Some("audio"))
        .collect();
    let streams: Vec<(String, String)> = e
        .pointer("/call/mediaStreams")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|s| {
            let text = |k: &str| s[k].as_str().unwrap_or_default().to_owned();
            (text("type"), text("direction"))
        })
        .collect();
    let in_call = present(e, "call");
    RosterEndpoint {
        held: in_call && !streams.is_empty() && streams.iter().all(|(_, d)| d == INACTIVE),
        streams,
        id: id.to_owned(),
        participant_id: e["participantId"].as_str().map(str::to_owned),
        in_call,
        in_lobby: present(e, "lobby"),
        self_muted: e
            .pointer("/endpointState/state/isMuted")
            .and_then(Value::as_bool)
            == Some(true),
        server_muted: audio
            .iter()
            .any(|s| s["serverMuted"].as_bool() == Some(true)),
        state_sequence: e
            .pointer("/endpointState/endpointStateSequenceNumber")
            .and_then(Value::as_u64),
        audio_sources: audio
            .iter()
            .filter_map(|s| source_id(&s["sourceId"]))
            .collect(),
        video_source: sending_source(e, &[VIDEO, "main-video"]),
        screen_source: sending_source(e, &[SCREEN]),
    }
}

fn source_id(v: &Value) -> Option<u32> {
    v.as_u64()
        .or_else(|| v.as_str()?.parse().ok())
        .and_then(|id| u32::try_from(id).ok())
}

/// The participant's role, as Teams web reads it: `meetingRole` (else a `role` that names one),
/// the `meetingRoles` list and every endpoint's `endpointMeetingRoles`. An attendee in any of
/// them is an attendee (Teams web's own test), else an organizer in any is an organizer, else a
/// presenter.
fn role_of<'a>(p: &'a Value, endpoints: impl Iterator<Item = &'a Value>) -> Option<MeetingRole> {
    let named = ROLE_KEYS
        .iter()
        .filter_map(|k| p[*k].as_str())
        .find_map(MeetingRole::parse);
    let listed = std::iter::once(p)
        .chain(endpoints)
        .flat_map(|holder| ROLE_LISTS.iter().map(move |k| &holder[*k]))
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(Value::as_str);
    let roles: Vec<MeetingRole> = named
        .into_iter()
        .chain(listed.filter_map(MeetingRole::parse))
        .collect();
    [
        MeetingRole::Attendee,
        MeetingRole::Organizer,
        MeetingRole::Presenter,
    ]
    .into_iter()
    .find(|r| roles.contains(r))
}

/// The first published state of `state_type` (`raiseHands`, `spotlight`), on the participant or
/// one of its endpoints.
fn published_state<'a>(
    p: &'a Value,
    endpoints: impl Iterator<Item = &'a Value>,
    state_type: &str,
) -> Option<RaisedHand> {
    std::iter::once(p)
        .chain(endpoints)
        .flat_map(|holder| holder["publishedStates"].as_array().into_iter().flatten())
        .filter(|s| s["stateType"].as_str() == Some(state_type))
        .find_map(|s| {
            let state_id = match &s["stateId"] {
                Value::String(t) => t.clone(),
                Value::Null => return None,
                other => other.to_string(),
            };
            Some(RaisedHand {
                state_id,
                rank: s["typeRank"].as_u64(),
            })
        })
}

#[cfg(test)]
mod content_sharing_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_contentsharing_object_names_the_presenter() {
        let mut r = Roster::default();
        r.apply(&json!({"participants": {
            "8:orgid:me": {"state": "active", "version": 1, "details": {"displayName": "Me"},
                "endpoints": {"e0": {"call": {}}}},
            "8:orgid:ada": {"state": "active", "version": 1, "details": {"displayName": "Ada"},
                "endpoints": {"e1": {"call": {"contentSharing": {
                    "sessionInformation": {"contentSharingSessionId": "cs"},
                    "links": {"takeControl": "https://x/tc"}
                }}}}}
        }}));
        assert_eq!(
            r.content_presenter("8:orgid:me").as_deref(),
            Some("8:orgid:ada")
        );
        let ada = r.get("8:orgid:ada").unwrap();
        assert!(ada.content_sharing);
        assert_eq!(ada.sharing_links.get("takeControl"), Some("https://x/tc"));
        // Our own session is not someone else's presentation.
        assert_eq!(r.content_presenter("8:orgid:ada"), None);
        // A null field is no presenter.
        r.apply(&json!({"participants": {
            "8:orgid:ada": {"state": "active", "version": 2, "contentSharing": null,
                "endpoints": {"e1": {"call": {}}}}
        }}));
        assert_eq!(r.content_presenter("8:orgid:me"), None);
    }
}

#[cfg(test)]
mod origin_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_roster_keeps_a_participants_tenant_and_guest_flag() {
        let mut r = Roster::default();
        r.apply(&json!({"participants": {
            "8:orgid:ada": {"state": "active", "version": 1,
                "details": {"displayName": "Ada", "tenantId": "tenant-a"}},
            "8:orgid:bo": {"state": "active", "version": 1,
                "details": {"displayName": "Bo", "isGuest": true}},
            "8:orgid:cy": {"state": "active", "version": 1,
                "details": {"displayName": "Cy", "userType": "Guest"}},
            "8:orgid:di": {"state": "active", "version": 1, "details": {"displayName": "Di"}}
        }}));
        let get = |m: &str| r.get(m).unwrap().clone();
        assert_eq!(get("8:orgid:ada").tenant_id.as_deref(), Some("tenant-a"));
        assert!(!get("8:orgid:ada").guest);
        assert!(get("8:orgid:bo").guest && get("8:orgid:cy").guest);
        assert_eq!(get("8:orgid:di").tenant_id, None);
        assert!(!get("8:orgid:di").guest);
        // A delta that leaves the details out keeps what was known.
        r.apply(&json!({"participants": {
            "8:orgid:ada": {"state": "active", "version": 2},
            "8:orgid:bo": {"state": "active", "version": 2}
        }}));
        assert_eq!(
            r.get("8:orgid:ada").unwrap().tenant_id.as_deref(),
            Some("tenant-a")
        );
        assert!(r.get("8:orgid:bo").unwrap().guest);
    }
}

#[cfg(test)]
mod hold_tests {
    use super::*;
    use serde_json::json;

    fn stream(kind: &str, direction: &str) -> Value {
        json!({"type": kind, "direction": direction, "sourceId": 1})
    }

    /// A delta with one participant whose endpoints are `endpoints` (`id`, stream list).
    fn delta(version: u64, endpoints: &[(&str, Vec<Value>)]) -> Value {
        let eps: serde_json::Map<String, Value> = endpoints
            .iter()
            .map(|(id, s)| ((*id).to_owned(), json!({"call": {"mediaStreams": s}})))
            .collect();
        json!({"participants": {"8:orgid:ada": {
            "state": "active", "version": version,
            "details": {"displayName": "Ada"}, "endpoints": eps
        }}})
    }

    fn held(r: &Roster) -> bool {
        r.get("8:orgid:ada").unwrap().held
    }

    #[test]
    fn every_stream_inactive_is_on_hold() {
        let mut r = Roster::default();
        r.apply(&delta(
            1,
            &[(
                "e1",
                vec![stream("audio", "inactive"), stream("video", "inactive")],
            )],
        ));
        assert!(held(&r));
        assert!(r.summary("8:orgid:me").contains("on hold"));
    }

    #[test]
    fn a_camera_that_is_off_is_not_on_hold() {
        let mut r = Roster::default();
        r.apply(&delta(
            1,
            &[(
                "e1",
                vec![stream("audio", "sendrecv"), stream("video", "inactive")],
            )],
        ));
        assert!(!held(&r));
    }

    #[test]
    fn a_call_without_streams_is_not_on_hold() {
        let mut r = Roster::default();
        r.apply(&delta(1, &[("e1", vec![])]));
        assert!(!held(&r));
        // No `call` at all: not in the call, so not on hold either.
        r.apply(&json!({"participants": {"8:orgid:ada": {
            "state": "active", "version": 2, "endpoints": {"e1": {"lobby": {}}}
        }}}));
        assert!(!held(&r));
    }

    #[test]
    fn a_person_is_on_hold_only_when_every_device_in_the_call_is() {
        let mut r = Roster::default();
        let inactive = || vec![stream("audio", "inactive")];
        r.apply(&delta(
            1,
            &[
                ("phone", inactive()),
                ("laptop", vec![stream("audio", "sendrecv")]),
            ],
        ));
        assert!(!held(&r));
        r.apply(&delta(2, &[("phone", inactive()), ("laptop", inactive())]));
        assert!(held(&r));
    }

    #[test]
    fn a_later_delta_with_sending_streams_resumes() {
        let mut r = Roster::default();
        r.apply(&delta(1, &[("e1", vec![stream("audio", "inactive")])]));
        assert!(held(&r));
        r.apply(&delta(2, &[("e1", vec![stream("audio", "sendrecv")])]));
        assert!(!held(&r));
    }

    #[test]
    fn the_trace_lists_new_or_changed_people_and_key_names_only() {
        let before = Roster::default();
        let mut after = Roster::default();
        let d = delta(1, &[("e1", vec![stream("audio", "inactive")])]);
        after.apply(&d);
        let lines = hold_trace(&before, &after, &d);
        assert_eq!(lines.len(), 1);
        let line = &lines[0];
        assert!(line.contains("held=true") && line.contains("audio:inactive"));
        assert!(line.contains("call_keys=mediaStreams"));
        assert!(!line.contains("Ada"), "no display name in the log");
        // The same layout again: nothing to say.
        let mut same = after.clone();
        let d2 = delta(2, &[("e1", vec![stream("audio", "inactive")])]);
        same.apply(&d2);
        assert!(hold_trace(&after, &same, &d2).is_empty());
        // A resume is a change.
        let mut resumed = same.clone();
        let d3 = delta(3, &[("e1", vec![stream("audio", "sendrecv")])]);
        resumed.apply(&d3);
        assert_eq!(hold_trace(&same, &resumed, &d3).len(), 1);
    }
}
