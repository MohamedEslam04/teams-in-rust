//! 1:1 calls (plans/calls.md K1.5, K2.1, K3.2): the incoming-call toast and the outgoing ringing
//! screen, up to the moment the call connects. Then the call manager (`super::call`, which also
//! owns the calling trouter) adopts the call and shows the in-call window.
//!
//! Incoming: the manager hands us each `callInvitation`. The toast rings (a generated tone through
//! cpal) and, when the window is not in front, the desktop's banner replaces the toast (one at a
//! time, swapped as the window's focus changes: `sync_ring_banner`). Accept builds a
//! media session and runs `calling::incoming::answer_invitation`: attach first when the
//! invitation is forked (asking for the caller's offer when the ring has none, as seen live
//! 2026-11-19), then ringing, then accept with our answer; or, when no offer comes at all, accept
//! with our own offer and apply the caller's answer from our `mediaAnswer` callback. Decline posts
//! to the invitation's rejection link (or to the leg `attach` hands back). The caller cancelling
//! closes the toast.
//!
//! Call waiting: an invitation while a call runs rings too, with a short beep instead of the
//! ringtone, and the toast offers Hold and accept, End and accept, and Decline. The call in
//! progress is held (or left) once the new one is answered ([`CallManager::adopt`]); the manager
//! keeps both, the held one on the call window's "On hold" bar. A third call, while one is on
//! hold, is ignored (left to ring on the other clients).
//!
//! Outgoing: Call in a 1:1 chat's header (or on a profile card) places an audio call with
//! `place_call`; the ringing screen follows the callbacks of our session until the far end
//! accepts (adopt), declines, does not answer, or we cancel. The header's Video call (Alt+Shift+V)
//! places the same call with `Video` among the `callModalities` and the camera line `sendrecv`,
//! and the camera starts once the call connects, as after "Accept with video" (UNVERIFIED live).
//!
//! The signalling is ported from rusty-teams and mautrix-teams and is UNVERIFIED live. In demo
//! mode and in tests (the engine is offline) a fake backend stands in: nothing leaves the process,
//! and the ringtone and notifications stay silent (`crate::external::suppressed`).

use super::Engine;
use super::call::{self, CallKind, CallManager, CurrentCall};
use super::ringtone::RingtoneChoice;
use super::test_call::{TEST_CALL_FAILED, TEST_CALL_NAME};
use crate::data::{Pixels, color_for, initials};
use anyhow::Context;
use calling::incoming::{AnswerAs, NoOffer};
use calling::invitation::{CallEvent, EndReason, NgcPush, classify};
use calling::media::{MediaOptions, MediaSession};
use calling::ngc_trouter::CallPush;
use calling::signaling::echo::ECHO_BOT_MRI;
use calling::signaling::video::video_modalities;
use calling::signaling::{CallSession, NgcClient};
use calling::video::VideoRole;
use calling::{CallInvitation, Modality, Participant, SdpBlob};
use serde_json::Value;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

/// An outgoing call that is not answered within this is cancelled ("No answer").
pub const OUTGOING_RING: Duration = Duration::from_secs(60);
/// An incoming call still ringing after this is treated as missed (the caller's cancel normally
/// comes first).
pub const INCOMING_RING: Duration = Duration::from_secs(60);
/// How long an ended outgoing call's screen ("Declined", "No answer") stays up.
const OVER_SCREEN: Duration = Duration::from_secs(3);

// ---------------------------------------------------------------------------------------------
// The flows as pure state machines.

/// An incoming call, from the toast's point of view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IncomingState {
    Ringing,
    /// Accept was pressed; the answer is being built and sent.
    Accepting,
    /// Answered and handed to the call manager.
    Connected,
    Declined,
    CallerCancelled,
    /// Answered on another of our devices: the ring closes quietly, it is not a missed call.
    AnsweredElsewhere,
    /// Rang out without an answer.
    Missed,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IncomingEvent {
    Accept,
    Decline,
    CallerCancelled,
    /// The ring ended because another of our devices answered it ([`answered_elsewhere`]).
    AnsweredElsewhere,
    RingTimeout,
    Connected,
    Failed(String),
}

impl IncomingState {
    pub fn on(&self, ev: IncomingEvent) -> IncomingState {
        use IncomingEvent as E;
        use IncomingState as S;
        match (self, ev) {
            (S::Ringing, E::Accept) => S::Accepting,
            // Decline is also how quitting abandons a call that is being answered.
            (S::Ringing | S::Accepting, E::Decline) => S::Declined,
            (S::Ringing, E::RingTimeout) => S::Missed,
            (S::Ringing | S::Accepting, E::CallerCancelled) => S::CallerCancelled,
            (S::Ringing | S::Accepting, E::AnsweredElsewhere) => S::AnsweredElsewhere,
            (S::Accepting, E::Connected) => S::Connected,
            (S::Ringing | S::Accepting, E::Failed(e)) => S::Failed(e),
            (s, _) => s.clone(),
        }
    }

    /// The toast is gone for good.
    pub fn is_over(&self) -> bool {
        !matches!(self, IncomingState::Ringing | IncomingState::Accepting)
    }
}

/// An outgoing call, from the ringing screen's point of view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutgoingState {
    /// Placing the call (building media, posting to the conversation service).
    Placing,
    Ringing,
    /// Unanswered, the callee's rule forwarded the call to voicemail. Still live: the voicemail
    /// answers it, or the caller cancels.
    Voicemail,
    /// Answered and handed to the call manager.
    Connected,
    Cancelled,
    Rejected,
    NoAnswer,
    /// Ended before it was answered, for a reason the screen says in plain words
    /// ([`outgoing_end`]).
    Unreached(String),
    Ended,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutgoingEvent {
    Ringing,
    /// `call/progress` with `forwardingDestinationType: voicemail`.
    Voicemail,
    Accepted,
    Rejected,
    /// The service ended the ring unanswered (a no-answer code, [`outgoing_end`]).
    NoAnswer,
    /// The service ended the call before it was answered, with this reason ([`outgoing_end`]).
    Unreached(String),
    Cancel,
    RingTimeout,
    Ended,
    Failed(String),
}

impl OutgoingState {
    pub fn on(&self, ev: OutgoingEvent) -> OutgoingState {
        use OutgoingEvent as E;
        use OutgoingState as S;
        match (self, ev) {
            (S::Placing | S::Ringing, E::Ringing) => S::Ringing,
            (S::Placing | S::Ringing | S::Voicemail, E::Voicemail) => S::Voicemail,
            (S::Placing | S::Ringing | S::Voicemail, E::Accepted) => S::Connected,
            (S::Placing | S::Ringing | S::Voicemail, E::Rejected) => S::Rejected,
            (S::Placing | S::Ringing | S::Voicemail, E::Cancel) => S::Cancelled,
            (S::Placing | S::Ringing | S::Voicemail, E::RingTimeout | E::NoAnswer) => S::NoAnswer,
            (S::Placing | S::Ringing | S::Voicemail, E::Unreached(why)) => S::Unreached(why),
            (S::Placing | S::Ringing | S::Voicemail | S::Connected, E::Ended) => S::Ended,
            (S::Placing | S::Ringing | S::Voicemail, E::Failed(e)) => S::Failed(e),
            (s, _) => s.clone(),
        }
    }

    /// Still ringing (or about to).
    pub fn is_live(&self) -> bool {
        matches!(
            self,
            OutgoingState::Placing | OutgoingState::Ringing | OutgoingState::Voicemail
        )
    }

    /// The line under the callee's name.
    pub fn label(&self) -> String {
        match self {
            OutgoingState::Placing => "Calling…".into(),
            OutgoingState::Ringing => "Ringing…".into(),
            OutgoingState::Voicemail => "Forwarded to voicemail".into(),
            OutgoingState::Connected => "Connected".into(),
            OutgoingState::Cancelled => "Cancelled".into(),
            OutgoingState::Rejected => "Declined".into(),
            OutgoingState::NoAnswer => "No answer".into(),
            OutgoingState::Unreached(why) => why.clone(),
            OutgoingState::Ended => "Call ended".into(),
            OutgoingState::Failed(e) => format!("Call failed: {e}"),
        }
    }
}

/// SIP-style codes a `call/end` may carry when the callee refused: decline and busy.
const REFUSED_CODES: [i64; 2] = [603, 486];
/// The sub-code of a declined ring, whatever its code (rusty-teams `end.rs`).
const DECLINED_SUB_CODE: i64 = 10603;
/// Sub-codes of a ring nobody answered (rusty-teams `end.rs`).
const NO_ANSWER_SUB_CODES: [i64; 2] = [10408, 10486];

/// The ringing screen's line for a call the callee's organization does not take from ours.
pub const OTHER_ORGANIZATION: &str = "Can't be called from your organization";
/// For any other call the service refused to put through.
pub const NOT_ALLOWED: &str = "Teams didn't allow this call";
/// The callee is signed in nowhere that can take the call (480).
pub const UNAVAILABLE: &str = "Unavailable";
/// The media connection failed before the callee answered (410).
pub const NETWORK_BLOCKING: &str = "Couldn't connect: your network may be blocking calls";
/// No audio format both sides take (1000 `CannotSupportAnyMedia`, live 2026-11-25).
pub const NO_COMMON_AUDIO: &str = "Couldn't connect: the call couldn't agree on audio";
/// A failure on the service's side (5xx).
pub const TEAMS_PROBLEM: &str = "Couldn't connect: Teams had a problem on its side";

/// Why the service ended (or refused) our call before it was answered, as the ringing screen
/// says it (edge #5: every end said "Call ended"): declined, not answered, or a plain reason.
/// `None` for an end that says nothing more than that the call ended.
pub fn outgoing_end(r: &EndReason) -> Option<OutgoingEvent> {
    if REFUSED_CODES.contains(&r.code) || r.sub_code == DECLINED_SUB_CODE {
        return Some(OutgoingEvent::Rejected);
    }
    if r.code == 408 || NO_ANSWER_SUB_CODES.contains(&r.sub_code) {
        return Some(OutgoingEvent::NoAnswer);
    }
    let why = match r.code {
        403 if r.phrase.to_ascii_lowercase().contains("federat") => OTHER_ORGANIZATION,
        403 => NOT_ALLOWED,
        480 => UNAVAILABLE,
        410 => NETWORK_BLOCKING,
        1000 => NO_COMMON_AUDIO,
        500..=599 => TEAMS_PROBLEM,
        _ => return None,
    };
    Some(OutgoingEvent::Unreached(why.into()))
}

/// What a callback of our outgoing call means for the ringing screen.
pub fn outgoing_event(ev: &CallEvent) -> Option<OutgoingEvent> {
    match ev {
        CallEvent::Progress { forwarding, .. } if forwarding.eq_ignore_ascii_case("voicemail") => {
            Some(OutgoingEvent::Voicemail)
        }
        CallEvent::Progress { .. } => Some(OutgoingEvent::Ringing),
        CallEvent::Accepted { .. } => Some(OutgoingEvent::Accepted),
        CallEvent::Rejected(r) => Some(outgoing_end(r).unwrap_or(OutgoingEvent::Rejected)),
        CallEvent::Ended(r) => Some(outgoing_end(r).unwrap_or(OutgoingEvent::Ended)),
        _ => None,
    }
}

/// The end code a body carries anywhere in it (`addParticipantFailure` nests it under the
/// participant that failed): the first object with a numeric `code`.
fn embedded_end(body: &Value) -> Option<EndReason> {
    match body {
        Value::Object(m) => {
            if let Some(code) = m.get("code").and_then(Value::as_i64) {
                return Some(EndReason {
                    code,
                    sub_code: m.get("subCode").and_then(Value::as_i64).unwrap_or_default(),
                    phrase: m
                        .get("phrase")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                });
            }
            m.values().find_map(embedded_end)
        }
        Value::Array(a) => a.iter().find_map(embedded_end),
        _ => None,
    }
}

/// Someone other than us is in the call with a device (an endpoint with a `call`).
fn callee_in(roster: &calling::signaling::Roster, me: &str) -> bool {
    use calling::signaling::roster::Presence;
    roster.participants().iter().any(|p| {
        !p.mri.eq_ignore_ascii_case(me)
            && p.presence == Presence::Connected
            && p.endpoints.iter().any(|e| e.in_call)
    })
}

/// Our placed call between the media server taking it and the callee picking up (one-to-one #4).
///
/// The conversation's media server accepts every call we place about a second after it is
/// placed (`call/acceptance` with an answer and no `acceptedBy`, on every outgoing call in the
/// logs 2026-12-01..16), while the callee's devices still ring; the callee appears in the roster
/// only once they pick up (live 2026-12-14: 11 s later, with `addParticipantSuccess`). Taken as
/// the answer, the call window opened on "Connected" with nobody in it. So the call stays
/// Ringing, ringback on, until someone else is in the roster with a device in the call (or an
/// acceptance names who took it: the callee, or their voicemail), as rusty-teams'
/// `callee_gate.rs` does. Ungated (the test call) every callback reads as [`outgoing_event`].
pub struct CalleeGate {
    me: String,
    gated: bool,
    roster: calling::signaling::Roster,
    /// The roster updates seen while it rang: they go to the adopted call, so it knows who is in.
    deltas: Vec<Value>,
    /// The media server's answer to our offer came.
    media: bool,
    /// The callee is in the roster.
    joined: bool,
}

impl CalleeGate {
    /// `gated`: wait for the callee (every call but the test call, whose echo bot is added
    /// once the media server answered).
    pub fn new(me: &str, gated: bool) -> Self {
        CalleeGate {
            me: me.to_owned(),
            gated,
            roster: calling::signaling::Roster::default(),
            deltas: Vec::new(),
            media: false,
            joined: false,
        }
    }

    /// What a callback of our placed call means for the ringing screen.
    pub fn on(&mut self, ev: &CallEvent) -> Option<OutgoingEvent> {
        if !self.gated {
            return outgoing_event(ev);
        }
        match ev {
            CallEvent::RosterUpdate(delta) => {
                self.deltas.push(delta.clone());
                self.roster.apply(delta);
                if !callee_in(&self.roster, &self.me) {
                    return None;
                }
                self.callee_joined("roster")
            }
            // Came with the callee's roster entry when they picked up (live 2026-12-14).
            CallEvent::Other { event, .. } if event == "addParticipantSuccess" => {
                self.callee_joined("addParticipantSuccess")
            }
            CallEvent::Accepted {
                answer,
                accepted_by,
                ..
            } => {
                self.media |= answer.is_some();
                let by_someone = accepted_by
                    .as_ref()
                    .is_some_and(|p| !p.mri.eq_ignore_ascii_case(&self.me));
                if by_someone || (self.joined && self.media) {
                    Some(OutgoingEvent::Accepted)
                } else {
                    tracing::info!("1:1 outgoing call: the media server took it; still ringing");
                    Some(OutgoingEvent::Ringing)
                }
            }
            CallEvent::MediaAnswer { .. } => {
                let first = !self.media;
                self.media = true;
                (first && self.joined).then_some(OutgoingEvent::Accepted)
            }
            // The service could not add the callee: the end it names, else unavailable.
            CallEvent::Other { event, body, .. } if event == "addParticipantFailure" => Some(
                embedded_end(body)
                    .and_then(|r| outgoing_end(&r))
                    .unwrap_or_else(|| OutgoingEvent::Unreached(UNAVAILABLE.into())),
            ),
            ev => outgoing_event(ev),
        }
    }

    /// The callee is in the call: connected now if the media server's answer came, else once it
    /// does. `None` after the first time.
    fn callee_joined(&mut self, seen_in: &str) -> Option<OutgoingEvent> {
        if self.joined {
            return None;
        }
        self.joined = true;
        tracing::info!(
            media = self.media,
            seen_in,
            "1:1 outgoing call: the callee joined"
        );
        self.media.then_some(OutgoingEvent::Accepted)
    }

    /// The roster updates seen so far, for the call that adopts this one.
    pub fn take_roster(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.deltas)
    }
}

/// Whether `ev` is the callee's voicemail answering our call rather than the callee. The voicemail
/// accepts under the callee's own MRI, so only its `endpointType: voicemail` tells (live
/// 2026-11-25); without one, an acceptance after a forward to voicemail (`before`) is the
/// voicemail's.
pub fn answered_by_voicemail(ev: &CallEvent, before: &OutgoingState) -> bool {
    let CallEvent::Accepted { accepted_by, .. } = ev else {
        // Connected by the roster ([`CalleeGate`]): after a forward to voicemail, it is the
        // voicemail that joined.
        return matches!(
            ev,
            CallEvent::RosterUpdate(_) | CallEvent::MediaAnswer { .. }
        ) && *before == OutgoingState::Voicemail;
    };
    match accepted_by
        .as_ref()
        .and_then(|p| p.endpoint_type.as_deref())
    {
        Some(t) => t.eq_ignore_ascii_case("voicemail"),
        None => *before == OutgoingState::Voicemail,
    }
}

/// The call window's title while the callee's voicemail takes the call, so it is not passed off
/// as the person having answered.
pub fn voicemail_title(name: &str) -> String {
    format!("{name} (voicemail)")
}

/// Keys of a body that ends or cancels a call.
const END_KEYS: [&str; 6] = [
    "callEnd",
    "conversationEnd",
    "callTransactionEnd",
    "callCancellation",
    "cancellation",
    "cancelation",
];

fn has_key(v: &Value, keys: &[&str]) -> bool {
    match v {
        Value::Object(m) => m
            .iter()
            .any(|(k, v)| keys.contains(&k.as_str()) || has_key(v, keys)),
        Value::Array(a) => a.iter().any(|v| has_key(v, keys)),
        _ => false,
    }
}

/// True when a calling push tells a ringing invitation (`call_id`) that the caller gave up: an
/// end/cancel body that names the call. The exact shape is UNVERIFIED (no capture yet), so this
/// reads any push that carries an end reason and the call id; `ironteams-cli call listen --ring-only
/// --dump DIR` records the real one.
pub fn cancels_invitation(call_id: &str, url: &str, body: &Value) -> bool {
    if call_id.is_empty() {
        return false;
    }
    if let NgcPush::Invitation(_) = classify(url, body) {
        return false;
    }
    has_key(body, &END_KEYS) && body.to_string().contains(call_id)
}

/// Whether a push that ends a ringing invitation says another of our devices answered it: an
/// `acceptedElsewhere` / `acceptedElsewhereBy` field, or an end with code 450 (rusty-teams
/// `end.rs`, `trouter_events.rs`; UNVERIFIED here). Such a ring closes quietly instead of
/// reading as a missed call (one-to-one #7).
pub fn answered_elsewhere(body: &Value) -> bool {
    match body {
        Value::Object(m) => m.iter().any(|(k, v)| {
            k.to_ascii_lowercase().starts_with("acceptedelsewhere")
                || (END_KEYS.contains(&k.as_str()) && v["code"].as_i64() == Some(450))
                || answered_elsewhere(v)
        }),
        Value::Array(a) => a.iter().any(answered_elsewhere),
        _ => false,
    }
}

/// `8:orgid:<id>`, `28:<bot>`, `4:+<number>`: a type number, a colon, then the id.
fn looks_like_mri(s: &str) -> bool {
    s.split_once(':').is_some_and(|(t, rest)| {
        !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) && !rest.is_empty()
    })
}

/// `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`.
fn looks_like_guid(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// A name a person could read: not empty, not an id.
fn is_a_name(name: &str) -> bool {
    let n = name.trim();
    !n.is_empty() && !looks_like_mri(n) && !looks_like_guid(n)
}

/// What a ring, a missed call and the ringing screen call the other side (edge #7: a ring
/// showed the caller's raw id): `name` when it is one, else a phone caller's number, else a
/// plain word for an app, a guest, or someone unknown. Never an MRI or a GUID.
pub fn caller_label(mri: &str, name: Option<&str>) -> String {
    if let Some(n) = name.filter(|n| is_a_name(n)) {
        return n.trim().to_owned();
    }
    if calling::pstn::is_pstn(mri) {
        return mri.trim_start_matches("4:").to_owned();
    }
    if mri.starts_with("28:") {
        "A Teams app".into()
    } else if mri.contains("teamsvisitor") {
        "Guest".into()
    } else {
        "Unknown caller".into()
    }
}

/// A 1:1 chat: its header offers Call and Video. Its id names the two people
/// (`19:<a>_<b>@unq.gbl.spaces`), or the sync stored it as a chat of two (a chat with a Teams free
/// user or a guest is a `19:uni01_…@thread.v2` thread).
pub fn is_direct_chat(id: &str) -> bool {
    super::util::one_on_one_members(id).len() == 2 || super::util::is_known_direct(id)
}

/// What a call or a ring says when another account window of the user is in a call.
const BUSY_ELSEWHERE: &str = "You're in a call in another window. Finish it there first.";

/// The 1:1 chat that goes with the ring of an outgoing call: the echo bot's chat, else the chat
/// the call was placed from, else the one the two people's ids make (`@unq.gbl.spaces`; empty for
/// a guest or a bot, which the ring then goes without).
fn ring_chat(echo: Option<&str>, given: Option<&str>, me: &str, callee: &str) -> String {
    echo.or(given)
        .map(str::to_owned)
        .or_else(|| super::util::one_on_one_chat_id(me, callee))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// Commands from the UI.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallCmd {
    /// Accept the ringing call; `video` when "Accept with video" was pressed (the camera starts
    /// once the call runs, unless `IRONTEAMS_CAMERA=0`).
    Accept {
        video: bool,
    },
    /// Call waiting: "Hold and accept" (`CurrentCall::Hold`) or "End and accept".
    AcceptWaiting(CurrentCall),
    Decline,
    /// Call the other person of this 1:1 chat.
    DialChat(String),
    /// The chat header's Video call: call the other person of this 1:1 chat with the camera on.
    DialVideo(String),
    /// The chat header's "Share screen": call the other person of this 1:1 chat and share once
    /// connected (the screen and window picker opens).
    ShareScreen(String),
    /// Call this MRI (profile card).
    DialPerson(String),
    /// Settings > Devices "Make a test call": call Teams' echo bot ([`super::test_call`]).
    TestCall,
    /// Call this phone number (E.164, `calling::pstn::normalise`d): the Calls page's dial pad
    /// and a `tel:` link (`super::dial`).
    DialNumber(String),
    /// Cancel the outgoing call while it rings.
    Cancel,
    /// Close the screen of an outgoing call that is over.
    Close,
}

impl CallCmd {
    pub fn parse(name: &str, arg: &str) -> Option<Self> {
        Some(match name {
            "accept-video" => CallCmd::Accept { video: true },
            "accept-audio" => CallCmd::Accept { video: false },
            "hold-accept" => CallCmd::AcceptWaiting(CurrentCall::Hold),
            "end-accept" => CallCmd::AcceptWaiting(CurrentCall::End),
            "decline" => CallCmd::Decline,
            "dial" if !arg.is_empty() => CallCmd::DialChat(arg.to_owned()),
            "dial-video" if !arg.is_empty() => CallCmd::DialVideo(arg.to_owned()),
            "share-screen" if !arg.is_empty() => CallCmd::ShareScreen(arg.to_owned()),
            "dial-person" if !arg.is_empty() => CallCmd::DialPerson(arg.to_owned()),
            "test-call" => CallCmd::TestCall,
            "dial-number" if arg.starts_with('+') => CallCmd::DialNumber(arg.to_owned()),
            "cancel" => CallCmd::Cancel,
            "close" => CallCmd::Close,
            _ => return None,
        })
    }
}

/// What an outgoing call starts with besides audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialWith {
    Audio,
    /// Video call: the camera line sends from the first offer and the camera starts once the
    /// call connects.
    Video,
    /// Share screen: the screen and window picker opens once the call connects.
    Share,
}

impl DialWith {
    /// A Video call goes ahead as an audio call when the camera is switched off (`camera`:
    /// [`call::camera::wanted`], false with `IRONTEAMS_CAMERA=0`).
    pub fn or_audio(self, camera: bool) -> Self {
        if self == DialWith::Video && !camera {
            DialWith::Audio
        } else {
            self
        }
    }
}

/// What a Video call that goes ahead with audio alone says.
/// What the window says when a group call's ring was accepted with audio only: the service
/// refused the participant acceptance, or this session already saw a call refuse video.
pub const GROUP_CALL_AUDIO_ONLY: &str =
    "You joined the group call with audio only: video and shared screens won't show here.";

/// How a ring is answered: a multi-party call as a meeting participant unless this session saw
/// the media servers refuse our video lines; a 1:1 call as a 1:1 call.
pub fn answer_as(multi_party: bool, video_allowed: bool) -> AnswerAs {
    if multi_party && video_allowed {
        AnswerAs::Participant
    } else {
        AnswerAs::Direct
    }
}

/// A group call window's title: the group chat's name, else "Group call with" who called.
pub fn group_call_title(chat_name: Option<String>, caller: &str) -> String {
    chat_name.unwrap_or_else(|| {
        if caller.trim().is_empty() {
            "Group call".to_owned()
        } else {
            format!("Group call with {caller}")
        }
    })
}

pub const AUDIO_ONLY: &str = "Video isn't available: the call is audio only.";

/// Our first offer of an outgoing call and its `callModalities`. `camera_line`: the media has a
/// main-video line; `video`: a Video call. A Video call offers the camera line `sendrecv` and
/// names `Video`, so the other side rings it as a video call; otherwise the camera line receives
/// only and the call is `Audio` alone. The sharing line receives only either way
/// ([`call::share::direct_offer`]; webrtc-rs says every line sends): a media server that takes
/// the call over mirrors what our offer said on each line, and a sharing line we offered
/// `inactive` came back `inactive`, so the callee's share never arrived (live 2026-11-30; the
/// Teams client's own sharing line said `recvonly` until it presented).
pub fn dial_offer(offer: &str, camera_line: bool, video: bool) -> (String, Vec<Modality>) {
    let video = video && camera_line;
    let offer = call::share::direct_offer(offer, false, camera_line.then_some(video));
    let sending: &[VideoRole] = if video { &[call::camera::ROLE] } else { &[] };
    (offer, video_modalities(sending))
}

/// What the toast or the ringing screen shows.
#[derive(Clone, Default)]
pub struct CallView {
    pub open: bool,
    pub name: String,
    pub initials: String,
    pub color: u32,
    pub avatar: Option<Pixels>,
    pub video: bool,
    pub status: String,
    pub over: bool,
    /// The call rings while another runs: the toast offers Hold and accept and End and accept.
    pub waiting: bool,
    /// The other call runs in another account window: the toast can only decline.
    pub elsewhere: bool,
}

// ---------------------------------------------------------------------------------------------
// Engine state.

struct IncomingCall {
    id: u64,
    call_id: String,
    mri: String,
    name: String,
    video: bool,
    /// It rang while another call ran (call waiting).
    waiting: bool,
    /// The group chat whose call rings ([`calling::invitation::group_thread`]): Join there
    /// answers this ring instead of joining a second time.
    thread: Option<String>,
    state: IncomingState,
    /// `None` for the fake (demo and test) invitation.
    inv: Option<Box<CallInvitation>>,
    /// Our session (endpoint) id once Accept started: its callbacks go to `events`.
    session: Option<String>,
    events: Option<mpsc::UnboundedSender<CallEvent>>,
    /// The desktop's banner rings it, not the toast in the window ([`Engine::sync_ring_banner`]).
    global: bool,
    /// Its card on the desktop (`desktop_cards`), taken away when it stops ringing or the window
    /// takes the ring over.
    card: Option<u32>,
    /// Its system notification: dropping this (or sending on it) takes the notification away.
    system: Option<std::sync::mpsc::Sender<()>>,
}

struct OutgoingCall {
    id: u64,
    mri: String,
    name: String,
    state: OutgoingState,
    /// Our session (endpoint) id: callbacks under it belong to this call.
    session: Option<String>,
    events: Option<mpsc::UnboundedSender<CallEvent>>,
    cancel: Option<oneshot::Sender<()>>,
}

/// A placed call that connected and whose adopted call has not taken its session yet: its
/// callbacks in that gap (the media server's first re-offer came 106 ms after, live 2026-12-21) are
/// held here and handed to the adopted call ([`Engine::release_handoff`]).
struct Handoff {
    session: String,
    held: Vec<CallPush>,
}

#[derive(Default)]
struct Inner {
    next_id: u64,
    incoming: Option<IncomingCall>,
    outgoing: Option<OutgoingCall>,
    handoff: Option<Handoff>,
    ringtone: Option<Ringtone>,
    /// The soft tone pair our own call plays while it rings.
    ringback: Option<super::sounds::Loop>,
    /// The tasks placing and answering calls, so quitting can wait for their hang-ups.
    flows: Vec<tokio::task::JoinHandle<()>>,
    /// What the fake backend was asked to do, oldest first.
    log: Vec<String>,
}

/// The 1:1 call flows of one engine.
#[derive(Default)]
pub struct Calls {
    inner: Mutex<Inner>,
}

/// The banner's words for a failed answer: plain text for what the service refused (the raw
/// answer stays in the log), else the error as it reads.
fn answer_failure_text(err: &anyhow::Error) -> String {
    err.chain()
        .find_map(|e| e.downcast_ref::<calling::Error>())
        .map_or_else(|| err.to_string(), calling::incoming::answer_error_text)
}

/// Runs `f` in the background, except in tests (they drive every step themselves) and outside a
/// runtime.
fn later(f: impl Future<Output = ()> + Send + 'static) {
    if cfg!(test) {
        return;
    }
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        rt.spawn(f);
    }
}

impl Engine {
    /// Like [`later`], and the task is remembered for [`Self::quit_direct`].
    fn flow(&self, f: impl Future<Output = ()> + Send + 'static) {
        if cfg!(test) {
            return;
        }
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let task = rt.spawn(f);
            let mut c = self.direct();
            c.flows.retain(|t| !t.is_finished());
            c.flows.push(task);
        }
    }

    /// The other person of a 1:1 call that rings out (not connected yet) or is being answered,
    /// for the account switch's question. Read-only: unlike [`Self::quit_direct`] it cancels
    /// nothing.
    pub(crate) fn direct_ringing(&self) -> Option<String> {
        let c = self.direct();
        c.outgoing
            .as_ref()
            .filter(|o| o.state.is_live())
            .map(|o| o.name.clone())
            .or_else(|| {
                c.incoming
                    .as_ref()
                    .filter(|i| i.state == IncomingState::Accepting)
                    .map(|i| i.name.clone())
            })
    }

    /// IronTeams is quitting: a call still ringing out or being answered is given up (the
    /// tasks that place and answer calls hang up on the service). Whether there was one, and
    /// those tasks, to wait for.
    pub(crate) fn quit_direct(self: &Arc<Self>) -> (bool, Vec<tokio::task::JoinHandle<()>>) {
        let outgoing = self
            .direct()
            .outgoing
            .as_ref()
            .is_some_and(|o| o.state.is_live());
        if outgoing {
            self.cancel_outgoing();
        }
        let answering = self
            .direct()
            .incoming
            .as_ref()
            .filter(|i| i.state == IncomingState::Accepting)
            .map(|i| i.id);
        if let Some(id) = answering {
            self.incoming_event(id, IncomingEvent::Decline);
        }
        let flows = std::mem::take(&mut self.direct().flows);
        (outgoing || answering.is_some(), flows)
    }
}

/// The desktop's notification for a call, shown on a blocking thread. On Linux, `stop` takes it
/// away again: a message on it, or its sender dropped, closes the notification (it closes by
/// itself after 30 s otherwise). `failed` runs (on that thread) when the desktop did not show it.
fn system_call_notification(
    summary: String,
    body: String,
    stop: Option<std::sync::mpsc::Receiver<()>>,
    failed: Option<Box<dyn FnOnce() + Send>>,
) {
    tokio::task::spawn_blocking(move || {
        let shown = notify_rust::Notification::new()
            .appname("IronTeams")
            .summary(&summary)
            .body(&body)
            .icon("call-start")
            .timeout(notify_rust::Timeout::Milliseconds(30_000))
            .show();
        let handle = match shown {
            Ok(handle) => handle,
            Err(err) => {
                tracing::warn!(%err, "the desktop did not show the call notification");
                if let Some(failed) = failed {
                    failed();
                }
                return;
            }
        };
        #[cfg(target_os = "linux")]
        if let Some(stop) = stop
            && !matches!(
                stop.recv_timeout(Duration::from_secs(30)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            )
        {
            handle.close();
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (handle, stop);
    });
}

/// What Accept does with a ring that carries no offer: `IRONTEAMS_CALL_NO_OFFER=fetch|new-offer|
/// accept-offer|attach-offer` (see `calling::incoming::NoOffer`), `fetch` by default. For trying
/// the unverified paths live without a rebuild.
fn no_offer_mode() -> NoOffer {
    let mode = compat::var("IRONTEAMS_CALL_NO_OFFER").ok();
    match mode.as_deref().map(NoOffer::parse) {
        Some(Some(m)) => m,
        Some(None) => {
            tracing::warn!("IRONTEAMS_CALL_NO_OFFER: unknown mode; using fetch");
            NoOffer::default()
        }
        None => NoOffer::default(),
    }
}

fn manager() -> anyhow::Result<Arc<CallManager>> {
    call::manager().context("calling is not ready yet")
}

/// Applies the callee's media answer to our placed call's media.
async fn take_answer(media: &MediaSession, answer: &SdpBlob) -> anyhow::Result<()> {
    media.set_answer(&answer.decode()?).await?;
    Ok(())
}

/// Ends a call we placed: its `leave` or `callLeg` link, else the conversation controller.
async fn hang_up_placed(
    ngc: &NgcClient,
    s: &CallSession,
    links: &calling::Links,
    controller: &str,
) {
    let r = if links.get("leave").is_some() || links.get("callLeg").is_some() {
        ngc.hang_up(s, links).await
    } else {
        ngc.leave_controller(s, controller).await
    };
    if let Err(err) = r {
        tracing::warn!(%err, "cancelling the call failed");
    }
}

impl Engine {
    fn direct(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.direct_calls
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    fn person_name(&self, mri: &str) -> String {
        let stored = self
            .store
            .lock()
            .unwrap()
            .user(mri)
            .ok()
            .flatten()
            .map(|u| u.display_name);
        caller_label(mri, stored.as_deref())
    }

    fn call_view(self: &Arc<Self>, mri: &str, name: &str) -> CallView {
        CallView {
            open: true,
            name: name.to_owned(),
            initials: initials(name),
            color: color_for(mri),
            avatar: self.avatar(mri),
            ..CallView::default()
        }
    }

    /// Listens for incoming calls and ringing-phase callbacks once the call manager runs.
    pub(super) fn start_calls(self: &Arc<Self>) {
        let e = self.clone();
        tokio::spawn(async move {
            let m = loop {
                if let Some(m) = call::manager() {
                    break m;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            };
            let mut invitations = m.subscribe_invitations();
            let mut unmatched = m.subscribe_unmatched();
            loop {
                tokio::select! {
                    Some(inv) = invitations.recv() => { e.on_invitation(inv); }
                    Some(push) = unmatched.recv() => e.on_unmatched(&push),
                    else => break,
                }
            }
        });
    }

    /// Demo mode: `IRONTEAMS_DEMO_CALL=1` rings a fake incoming call a few seconds after start.
    pub(super) fn start_calls_demo(self: &Arc<Self>) {
        if compat::var_os("IRONTEAMS_DEMO_CALL").is_none() {
            return;
        }
        let e = self.clone();
        later(async move {
            tokio::time::sleep(Duration::from_secs(3)).await;
            // The other person of the demo's first 1:1 chat.
            let mri = "8:orgid:00000000-0000-0000-0000-000000000002".to_owned();
            let name = e.person_name(&mri);
            e.ring_incoming(mri, name, false, "demo-call".into(), None);
        });
    }

    /// Runs in order with the other call commands (`in_order`): nothing here waits on the network.
    pub(super) fn direct_call_cmd(self: &Arc<Self>, c: CallCmd) -> anyhow::Result<()> {
        match c {
            CallCmd::Accept { video } => self.accept_incoming(video, None),
            CallCmd::AcceptWaiting(current) => self.accept_incoming(false, Some(current)),
            CallCmd::Decline => self.decline_incoming(),
            CallCmd::DialChat(chat) => self.dial_chat(&chat, DialWith::Audio),
            CallCmd::DialVideo(chat) => self.dial_chat(&chat, DialWith::Video),
            CallCmd::ShareScreen(chat) => self.dial_chat(&chat, DialWith::Share),
            CallCmd::DialPerson(mri) => {
                if mri == self.me {
                    anyhow::bail!("You can't call yourself");
                }
                let name = self.person_name(&mri);
                self.dial(mri, name, DialWith::Audio)
            }
            CallCmd::TestCall => {
                tracing::info!("test call asked for");
                self.dial(
                    ECHO_BOT_MRI.to_owned(),
                    TEST_CALL_NAME.to_owned(),
                    DialWith::Audio,
                )
            }
            // The number is its own name: it has no profile.
            CallCmd::DialNumber(number) => {
                self.dial(calling::pstn::mri(&number), number, DialWith::Audio)
            }
            CallCmd::Cancel => {
                self.cancel_outgoing();
                Ok(())
            }
            CallCmd::Close => {
                let mut c = self.direct();
                if c.outgoing.as_ref().is_some_and(|o| !o.state.is_live()) {
                    c.outgoing = None;
                    drop(c);
                    self.ui.call_outgoing(CallView::default());
                }
                Ok(())
            }
        }
    }

    // --- incoming ------------------------------------------------------------------------------

    /// A `callInvitation` from the manager. Ignored (left to ring on the other clients) while
    /// another call rings or connects here, or while two calls already run (one on hold).
    pub(crate) fn on_invitation(self: &Arc<Self>, inv: Box<CallInvitation>) -> bool {
        let mri = inv.from.mri.clone();
        let name = inv
            .from
            .display_name
            .clone()
            .filter(|n| is_a_name(n))
            .unwrap_or_else(|| self.person_name(&mri));
        let video = inv.modalities.contains(&Modality::Video);
        let call_id = inv.call_id.clone();
        self.ring_incoming(mri, name, video, call_id, Some(inv))
    }

    fn ring_incoming(
        self: &Arc<Self>,
        mri: String,
        name: String,
        video: bool,
        call_id: String,
        inv: Option<Box<CallInvitation>>,
    ) -> bool {
        // A group call we run, join or hold here rings us too (meetings #2, live 2026-12-13):
        // answering it would put us in the call a second time.
        let thread = inv
            .as_deref()
            .and_then(calling::invitation::group_thread)
            .map(str::to_owned);
        if thread.as_deref().is_some_and(|t| self.calls.has_call_on(t)) {
            tracing::info!("incoming call ignored: it is the group call already running here");
            return false;
        }
        // Call waiting: a call runs in the call window. Two already (one on hold) is the limit.
        // A call in another account window of the user is call waiting too, though it cannot be
        // held from here.
        let in_call = self.calls.in_call();
        let elsewhere = !in_call && super::call_presence::lock::busy_elsewhere();
        let waiting = in_call || elsewhere;
        let full = in_call && self.calls.has_held();
        let mut c = self.direct();
        let busy = c.incoming.as_ref().is_some_and(|i| !i.state.is_over())
            || c.outgoing.as_ref().is_some_and(|o| o.state.is_live())
            || full;
        if busy {
            tracing::info!("incoming call ignored: another call is in progress");
            return false;
        }
        c.next_id += 1;
        let id = c.next_id;
        c.incoming = Some(IncomingCall {
            id,
            call_id,
            mri: mri.clone(),
            name: name.clone(),
            video,
            waiting,
            thread,
            state: IncomingState::Ringing,
            inv,
            session: None,
            events: None,
            global: false,
            card: None,
            system: None,
        });
        // Over a call, a short beep rather than the full ringtone.
        c.ringtone = if waiting {
            Ringtone::waiting()
        } else {
            let prefs = super::settings::calls_prefs();
            Ringtone::start(prefs.ringtone, prefs.ringtone_file.as_deref())
        };
        drop(c);
        let mut view = self.call_view(&mri, &name);
        view.video = video;
        view.waiting = waiting;
        view.elsewhere = elsewhere;
        // One banner rings it: the toast here, or the desktop's while the window is away.
        self.ui.call_incoming(view);
        self.sync_ring_banner();
        let e = self.clone();
        later(async move {
            // The photo may arrive after the toast opened.
            tokio::time::sleep(Duration::from_millis(1500)).await;
            e.refresh_incoming(id);
            tokio::time::sleep(INCOMING_RING).await;
            e.incoming_event(id, IncomingEvent::RingTimeout);
        });
        true
    }

    fn refresh_incoming(self: &Arc<Self>, id: u64) {
        // Copied out first: the photo lookup takes the avatar cache and the store, and may decode.
        let (mri, name, video, waiting, accepting) = {
            let c = self.direct();
            let Some(i) = c
                .incoming
                .as_ref()
                .filter(|i| i.id == id && !i.state.is_over())
            else {
                return;
            };
            (
                i.mri.clone(),
                i.name.clone(),
                i.video,
                i.waiting,
                i.state == IncomingState::Accepting,
            )
        };
        let mut view = self.call_view(&mri, &name);
        view.video = video;
        view.waiting = waiting;
        view.elsewhere =
            waiting && !self.calls.in_call() && super::call_presence::lock::busy_elsewhere();
        if accepting {
            view.status = "Connecting…".into();
        }
        self.ui.call_incoming(view);
    }

    /// Moves the incoming call `id` on; closes the toast and stops the ringtone once it is over.
    fn incoming_event(self: &Arc<Self>, id: u64, ev: IncomingEvent) -> Option<IncomingState> {
        let mut c = self.direct();
        let call = c.incoming.as_mut().filter(|i| i.id == id)?;
        let before = call.state.clone();
        call.state = call.state.on(ev);
        let (state, name, video) = (call.state.clone(), call.name.clone(), call.video);
        if state == before {
            return Some(state);
        }
        // Answered, declined or over: its desktop card and notification go.
        let (card, system) = if state != IncomingState::Ringing {
            call.global = false;
            (call.card.take(), call.system.take())
        } else {
            (None, None)
        };
        if state != IncomingState::Ringing {
            c.ringtone = None;
        }
        if state.is_over() {
            c.incoming = None;
        }
        drop(c);
        if let Some(card) = card {
            crate::desktop_cards::client::dismiss(card);
        }
        drop(system);
        match &state {
            IncomingState::Accepting => {
                // "Connecting…" shows in the window, whichever banner rang.
                self.ui.call_incoming_shown(true);
                self.refresh_incoming(id)
            }
            IncomingState::Connected => {
                self.ui.call_incoming(CallView::default());
                // Only with the camera switched off (`IRONTEAMS_CAMERA=0`).
                if video && !call::camera::wanted() {
                    self.ui
                        .banner("Video isn't available yet: the call is audio only.".into());
                }
            }
            IncomingState::CallerCancelled | IncomingState::Missed => {
                self.ui.call_incoming(CallView::default());
                // The service writes the missed call into the call log (`48:calllogs`), which
                // IronTeams only reads (`calling::history`); IronTeams adds no entry of its own.
                self.ui.banner(format!("Missed call from {name}"));
                self.notify_missed(&name);
            }
            IncomingState::Failed(e) => {
                self.ui.call_incoming(CallView::default());
                self.ui.banner(format!("Couldn't answer the call: {e}"));
            }
            // Taken on another of our devices: nothing was missed.
            IncomingState::Declined | IncomingState::AnsweredElsewhere | IncomingState::Ringing => {
                self.ui.call_incoming(CallView::default());
            }
        }
        Some(state)
    }

    /// Accept. `current`: what happens to the call in progress, if one runs (call waiting); a
    /// plain Accept over a call holds it, as Teams does.
    fn accept_incoming(
        self: &Arc<Self>,
        video: bool,
        current: Option<CurrentCall>,
    ) -> anyhow::Result<()> {
        // A call runs in another account window: it ends there first, never two at once.
        if !self.calls.in_call() && super::call_presence::lock::busy_elsewhere() {
            self.ui.banner(BUSY_ELSEWHERE.into());
            return Ok(());
        }
        let current = self
            .calls
            .in_call()
            .then(|| current.unwrap_or(CurrentCall::Hold));
        let (id, inv, name, mri) = {
            let c = self.direct();
            let Some(i) = c
                .incoming
                .as_ref()
                .filter(|i| i.state == IncomingState::Ringing)
            else {
                return Ok(());
            };
            (i.id, i.inv.clone(), i.name.clone(), i.mri.clone())
        };
        self.incoming_event(id, IncomingEvent::Accept);
        super::status_back::note(teams_proto::status_back::Action::AnswerCall);
        let Some(inv) = inv else {
            // Fake invitation (demo and tests).
            self.direct().log.push(format!(
                "{}accept audio{}",
                match current {
                    Some(CurrentCall::Hold) => "hold and ",
                    Some(CurrentCall::End) => "end and ",
                    None => "",
                },
                if video { " (video asked)" } else { "" }
            ));
            self.incoming_event(id, IncomingEvent::Connected);
            // Over a call, the fake call joins the call window so both can be seen.
            if current.is_some() {
                let chat_id = super::util::one_on_one_chat_id(&self.me, &mri).unwrap_or_default();
                self.calls.adopt_without_engine(
                    CallKind::Direct {
                        peer_name: name,
                        chat_id,
                    },
                    current,
                );
                return Ok(());
            }
            if self.offline.load(Ordering::Relaxed) && !cfg!(test) {
                self.ui.banner(format!(
                    "Demo: call with {name} accepted. Calls need a signed-in account."
                ));
            }
            return Ok(());
        };
        // Read once by the call this answer adopts; set only now that a ring is being answered,
        // and cleared after it whatever happened, so it never reaches a later call.
        call::camera::accept_with_video(video);
        let e = self.clone();
        self.flow(async move {
            let r = e.accept_live(id, &inv, name, current).await;
            call::camera::take_accept_with_video();
            if let Err(err) = r {
                tracing::warn!(%err, "answering a call failed");
                e.incoming_event(id, IncomingEvent::Failed(answer_failure_text(&err)));
            }
        });
        Ok(())
    }

    /// Answers `inv` and hands the call to the manager: a 1:1 call with audio, a multi-party call
    /// (a group chat's call: [`calling::invitation::is_multi_party`]) as a meeting participant
    /// with the meeting's video lines, run as a meeting is (live 2026-12-02: a group chat's call
    /// answered as a 1:1 call was audio only, its gallery and shared screen never came, and only
    /// the people who changed something later were shown). UNVERIFIED live.
    async fn accept_live(
        self: &Arc<Self>,
        id: u64,
        inv: &CallInvitation,
        name: String,
        current: Option<CurrentCall>,
    ) -> anyhow::Result<()> {
        let m = manager()?;
        let ngc = m.ngc().await?;
        let surl = m.surl().context("the calling connection is down")?;
        let mut s = CallSession::for_invitation(&surl, &self.me, &self.my_name, inv);
        // Callbacks under our session (the caller's media answer) come to this flow.
        let (tx, mut events) = mpsc::unbounded_channel();
        if let Some(i) = self.direct().incoming.as_mut().filter(|i| i.id == id) {
            i.session = Some(s.callbacks.session_id().to_owned());
            i.events = Some(tx);
        }
        // UDP raced against TLS 443, cached per region: no 10-21 s probe before the answer.
        let relay = match calling::relay::resolve(&self.client, &ngc.endpoints().region, None).await
        {
            Ok(relay) => relay,
            Err(err) => {
                tracing::warn!(%err, "no TURN relay; host candidates only");
                calling::relay::Relay::none()
            }
        };
        let multi_party = calling::invitation::is_multi_party(inv);
        let how = answer_as(multi_party, m.video_allowed());
        tracing::info!(multi_party, answer_as = ?how, "answering a ring");
        let options = match how {
            AnswerAs::Participant => {
                let offer = inv.offer.as_ref().and_then(|b| b.decode().ok());
                call::live::participant_media_options(offer.as_deref())
            }
            AnswerAs::Direct => call::share::media_options(),
        };
        let (media, media_events) = MediaSession::with_relay(relay, options).await?;
        let observe = |name: &str, text: &str| call::live::dump_answer(name, text);
        let answered = match calling::incoming::answer_invitation_as(
            &ngc,
            &mut s,
            inv,
            &media,
            &mut events,
            no_offer_mode(),
            how,
            &observe,
        )
        .await
        {
            Ok(a) => a,
            Err(e) => {
                let _ = media.close().await;
                return Err(e.into());
            }
        };
        let links = answered.links.clone();
        // Callbacks that came while the acceptance was on its way: the roster updates go to the
        // adopted call (the first ones say who is already in it); the rest the answer did not need,
        // and the adopted call never sees them (it only gets what comes after `adopt`).
        let mut early = Vec::new();
        while let Ok(ev) = events.try_recv() {
            match ev {
                CallEvent::RosterUpdate(delta) => early.push(delta),
                ev => {
                    tracing::info!(event = %ev.summary(), "callback during the answer, not passed on to the call")
                }
            }
        }
        // The caller may have given up while we answered.
        if self.incoming_event(id, IncomingEvent::Connected) != Some(IncomingState::Connected) {
            let _ = ngc.hang_up(&s, &links).await;
            let _ = media.close().await;
            return Ok(());
        }
        if multi_party {
            let thread = calling::invitation::group_thread(inv).map(str::to_owned);
            let title = self.group_call_title(thread.as_deref(), &name);
            let group = call::live::Participating {
                thread,
                // Declared only when the participant acceptance went through; empty after the
                // audio acceptance that follows a refusal.
                declared: answered.declared,
                offer: answered.offer,
                roster: answered.roster,
                one_on_one: call::live::rings_for_one_on_one_chat(inv),
            };
            if group.declared.is_empty() {
                self.ui.banner(GROUP_CALL_AUDIO_ONLY.into());
            }
            return m.adopt(
                s,
                links,
                media,
                media_events,
                CallKind::Meeting { title },
                current,
                Some(group),
                early,
                answered.content_type,
            );
        }
        // The ring names the 1:1 chat; else it follows from both of us.
        let chat_id = inv.raw["groupChat"]["threadId"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| super::util::one_on_one_chat_id(&self.me, &inv.from.mri))
            .unwrap_or_default();
        m.adopt(
            s,
            links,
            media,
            media_events,
            CallKind::Direct {
                peer_name: name,
                chat_id,
            },
            current,
            None,
            early,
            answered.content_type,
        )
    }

    /// The call window's title for a group chat's call: the chat's name, else who called.
    fn group_call_title(&self, thread: Option<&str>, caller: &str) -> String {
        let named = thread.and_then(|t| {
            self.store
                .lock()
                .unwrap()
                .conversation(t)
                .ok()
                .flatten()
                .map(|c| c.title)
                .filter(|t| !t.trim().is_empty())
        });
        group_call_title(named, caller)
    }

    fn decline_incoming(self: &Arc<Self>) -> anyhow::Result<()> {
        let (id, inv) = {
            let c = self.direct();
            let Some(i) = c
                .incoming
                .as_ref()
                .filter(|i| i.state == IncomingState::Ringing)
            else {
                return Ok(());
            };
            (i.id, i.inv.clone())
        };
        self.incoming_event(id, IncomingEvent::Decline);
        let Some(inv) = inv else {
            self.direct().log.push("decline".into());
            return Ok(());
        };
        let e = self.clone();
        later(async move {
            let r = async {
                let m = manager()?;
                let ngc = m.ngc().await?;
                let surl = m.surl().context("the calling connection is down")?;
                let s = CallSession::for_invitation(&surl, &e.me, &e.my_name, &inv);
                ngc.decline(&s, &inv).await?;
                anyhow::Ok(())
            }
            .await;
            if let Err(err) = r {
                tracing::warn!(%err, "declining a call failed");
            }
        });
        Ok(())
    }

    /// A calling push no adopted call claimed: our outgoing call's callbacks, or the caller
    /// cancelling a ringing invitation.
    pub(crate) fn on_unmatched(self: &Arc<Self>, push: &CallPush) {
        if let NgcPush::Call { session_id, event } = classify(&push.url, &push.body) {
            let mut c = self.direct();
            let ours = |s: &Option<String>| s.as_deref() == Some(session_id.as_str());
            let answering = c.incoming.as_ref().is_some_and(|i| ours(&i.session));
            let placing = c.outgoing.as_ref().is_some_and(|o| ours(&o.session));
            let handing = c.handoff.as_ref().is_some_and(|h| h.session == session_id);
            // A placed call's callbacks are logged by its loop; the rest here, so a callback that
            // reaches no call shows too.
            if !placing {
                let to = if answering {
                    "the call being answered"
                } else if handing {
                    "held for the call being adopted"
                } else {
                    "no call"
                };
                tracing::info!(event = %event.summary(), to, "calling callback");
            }
            // The placed call connected and its adopted call has not taken the session yet.
            if handing && let Some(h) = c.handoff.as_mut() {
                h.held.push(push.clone());
                return;
            }
            // The call we are answering: it waits for the caller's media answer. An end still
            // falls through to the cancel check below.
            if let Some(i) = c
                .incoming
                .as_ref()
                .filter(|i| i.session.as_deref() == Some(session_id.as_str()))
                && let Some(tx) = &i.events
            {
                let _ = tx.send(event.clone());
            }
            if let Some(o) = c
                .outgoing
                .as_ref()
                .filter(|o| o.session.as_deref() == Some(session_id.as_str()))
                && let Some(tx) = &o.events
            {
                let _ = tx.send(event);
                return;
            }
        }
        let cancelled = {
            let c = self.direct();
            c.incoming
                .as_ref()
                .filter(|i| cancels_invitation(&i.call_id, &push.url, &push.body))
                .map(|i| i.id)
        };
        if let Some(id) = cancelled {
            let ev = if answered_elsewhere(&push.body) {
                tracing::info!("the ringing call was answered on another device");
                IncomingEvent::AnsweredElsewhere
            } else {
                IncomingEvent::CallerCancelled
            };
            self.incoming_event(id, ev);
        }
    }

    /// Join on the chat whose group call rings here: the ring is answered instead, so the call
    /// is not joined a second time beside it (meetings #2). True when a ring was answered.
    pub(super) fn accept_ring_of(self: &Arc<Self>, thread: &str) -> bool {
        let ringing = self.direct().incoming.as_ref().is_some_and(|i| {
            i.state == IncomingState::Ringing && i.thread.as_deref() == Some(thread)
        });
        if !ringing {
            return false;
        }
        tracing::info!("Join on the chat whose call rings: answering the ring instead");
        self.accept_incoming(false, None).is_ok()
    }

    /// Rings the incoming call on one banner only: the toast in the window while it is in sight
    /// and focused, else the desktop's (a card with Accept and Decline, or the system
    /// notification). Called when the call starts ringing and at every focus or visibility change
    /// of the window while it rings: the banner that is not wanted is taken away and the other
    /// put up. The ringtone and the call's state are not touched, so a swap loses nothing.
    pub(super) fn sync_ring_banner(self: &Arc<Self>) {
        let global_ok =
            !crate::external::suppressed() && !crate::tray_wiring::notifications_muted();
        let which = super::banner::ring_banner(
            self.is_visible(),
            self.focused.load(Ordering::Relaxed),
            global_ok,
        );
        let want = which == super::banner::RingBanner::Global;
        let mut c = self.direct();
        let Some(i) = c
            .incoming
            .as_mut()
            .filter(|i| i.state == IncomingState::Ringing)
        else {
            return;
        };
        let (id, mri, name, video) = (i.id, i.mri.clone(), i.name.clone(), i.video);
        let was = std::mem::replace(&mut i.global, want);
        let gone = (was && !want).then(|| (i.card.take(), i.system.take()));
        drop(c);
        self.ui.call_incoming_shown(!want);
        if let Some((card, system)) = gone {
            if let Some(card) = card {
                crate::desktop_cards::client::dismiss(card);
            }
            drop(system);
        }
        if want && !was {
            let what = if video {
                "Incoming video call"
            } else {
                "Incoming call"
            };
            self.ring_on_desktop(id, &mri, &name, what);
        }
    }

    /// The desktop's banner for the ringing call `id`: a call card when the cards are on
    /// (`cards.rs`), else the system notification.
    fn ring_on_desktop(self: &Arc<Self>, id: u64, mri: &str, name: &str, what: &str) {
        let e = self.clone();
        let (n, w) = (name.to_owned(), what.to_owned());
        let Some(card) = self.call_card(mri, name, what, move || e.ring_system(id, &n, &w)) else {
            return self.ring_system(id, name, what);
        };
        // The window may have taken the ring back meanwhile: then this card is not wanted.
        let wanted = match self.direct().incoming.as_mut() {
            Some(i) if i.id == id && i.global => {
                i.card = Some(card);
                true
            }
            _ => false,
        };
        if !wanted {
            crate::desktop_cards::client::dismiss(card);
        }
    }

    /// The system notification of the ringing call `id`, while it still rings on the desktop.
    /// It is taken away again when the window takes the ring over or the call stops ringing.
    fn ring_system(self: &Arc<Self>, id: u64, name: &str, what: &str) {
        let (stop, listen) = std::sync::mpsc::channel();
        match self.direct().incoming.as_mut() {
            Some(i) if i.id == id && i.global && i.state == IncomingState::Ringing => {
                i.system = Some(stop);
            }
            _ => return,
        }
        let e = self.clone();
        let failed = Box::new(move || e.ring_in_window(id));
        system_call_notification(name.to_owned(), what.to_owned(), Some(listen), Some(failed));
    }

    /// The desktop did not show the ring of `id` (no notification service, or it refused): the
    /// window's toast rings it instead, else the call rang on no banner at all. A later focus
    /// change tries the desktop again ([`Self::sync_ring_banner`]).
    fn ring_in_window(&self, id: u64) {
        match self.direct().incoming.as_mut() {
            Some(i) if i.id == id && i.global && i.state == IncomingState::Ringing => {
                i.global = false;
                i.system = None;
            }
            _ => return,
        }
        self.ui.call_incoming_shown(true);
    }

    /// "Missed call" as a desktop card, or the system notification.
    fn notify_missed(self: &Arc<Self>, name: &str) {
        if crate::external::suppressed()
            || self.focused.load(Ordering::Relaxed)
            || crate::tray_wiring::notifications_muted()
        {
            return;
        }
        let e = self.clone();
        let n = name.to_owned();
        if !self.missed_call_card(name, move || e.notify_call(&n, "Missed call")) {
            self.notify_call(name, "Missed call");
        }
    }

    fn notify_call(&self, name: &str, what: &str) {
        if crate::external::suppressed()
            || self.focused.load(Ordering::Relaxed)
            || crate::tray_wiring::notifications_muted()
        {
            return;
        }
        system_call_notification(name.to_owned(), what.to_owned(), None, None);
    }

    // --- outgoing ------------------------------------------------------------------------------

    /// Calls the other person of the 1:1 chat `chat`, with audio, video or a share (`with`).
    fn dial_chat(self: &Arc<Self>, chat: &str, with: DialWith) -> anyhow::Result<()> {
        let peer = super::util::direct_peer(chat, &self.me).context("not a 1:1 chat")?;
        let title = self
            .store
            .lock()
            .unwrap()
            .conversation(chat)
            .ok()
            .flatten()
            .map(|c| c.title)
            .filter(|t| !t.is_empty());
        let name = title.unwrap_or_else(|| self.person_name(&peer));
        // The chat the user is looking at goes with the ring as it is: a chat with a Teams free
        // user is no id that can be rebuilt from the two people.
        self.dial_in(peer, name, with, Some(chat.to_owned()))
    }

    fn dial(self: &Arc<Self>, mri: String, name: String, with: DialWith) -> anyhow::Result<()> {
        self.dial_in(mri, name, with, None)
    }

    /// Places the call; `thread` is the 1:1 chat it goes with, when the caller knows it.
    fn dial_in(
        self: &Arc<Self>,
        mri: String,
        name: String,
        with: DialWith,
        thread: Option<String>,
    ) -> anyhow::Result<()> {
        // A call placed over a running one rang the callee, and its answer had nowhere to go
        // (the window runs one call): the callee was left in a call with nobody.
        if self.calls.in_call() {
            anyhow::bail!("{}", call::ALREADY_IN_CALL);
        }
        // Another account window of this user is in a call: one call at a time.
        if super::call_presence::lock::busy_elsewhere() {
            anyhow::bail!("{}", BUSY_ELSEWHERE);
        }
        let mut c = self.direct();
        let busy = c.incoming.as_ref().is_some_and(|i| !i.state.is_over())
            || c.outgoing.as_ref().is_some_and(|o| o.state.is_live());
        if busy {
            anyhow::bail!("Another call is in progress");
        }
        // A Video call sets it again once it connects; nothing earlier may start this call's
        // camera.
        call::camera::take_accept_with_video();
        c.next_id += 1;
        let id = c.next_id;
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        c.outgoing = Some(OutgoingCall {
            id,
            mri: mri.clone(),
            name: name.clone(),
            state: OutgoingState::Placing,
            session: None,
            events: Some(ev_tx),
            cancel: Some(cancel_tx),
        });
        drop(c);
        self.push_outgoing(id);
        super::status_back::note(teams_proto::status_back::Action::PlaceCall);
        // With the camera switched off a Video call still goes through, with audio.
        let asked = with;
        let with = with.or_audio(call::camera::wanted());
        if with != asked {
            self.ui.banner(AUDIO_ONLY.into());
        }
        if self.offline.load(Ordering::Relaxed) {
            self.direct().log.push(format!("dial {mri}"));
            match with {
                DialWith::Share => self.direct().log.push("share when connected".into()),
                DialWith::Video => self.direct().log.push("camera on when connected".into()),
                DialWith::Audio => {}
            }
            let e = self.clone();
            // Demo: rings, then connects (there is no in-call window without an account).
            later(async move {
                tokio::time::sleep(Duration::from_secs(1)).await;
                e.outgoing_event(id, OutgoingEvent::Ringing);
                tokio::time::sleep(Duration::from_secs(4)).await;
                if e.outgoing_event(id, OutgoingEvent::Accepted) == Some(OutgoingState::Connected) {
                    e.ui.banner(format!(
                        "Demo: {name} answered. Calls need a signed-in account."
                    ));
                }
            });
            return Ok(());
        }
        let e = self.clone();
        let pstn = calling::pstn::is_pstn(&mri);
        self.flow(async move {
            if let Err(err) = e
                .dial_live(id, mri, name, with, thread, cancel_rx, ev_rx)
                .await
            {
                // A number's call: the error may name it, and the tenant may refuse the call.
                let (why, refused) = if pstn {
                    let why = calling::pstn::scrub(&err.to_string());
                    let refused = err
                        .downcast_ref::<calling::Error>()
                        .and_then(super::dial::refusal_of_error);
                    (why, refused)
                } else {
                    (err.to_string(), None)
                };
                tracing::warn!(err = %why, ?refused, "placing a call failed");
                let shown = match refused {
                    Some(r) => e.pstn_refused(r).to_owned(),
                    None => why,
                };
                e.outgoing_event(id, OutgoingEvent::Failed(shown));
            }
        });
        Ok(())
    }

    /// Places the call and follows it until it is answered (adopt), refused or cancelled.
    /// UNVERIFIED live.
    #[allow(clippy::too_many_arguments)]
    async fn dial_live(
        self: &Arc<Self>,
        id: u64,
        mri: String,
        name: String,
        with: DialWith,
        thread: Option<String>,
        mut cancel: oneshot::Receiver<()>,
        mut events: mpsc::UnboundedReceiver<CallEvent>,
    ) -> anyhow::Result<()> {
        let m = manager()?;
        let ngc = m.ngc().await?;
        let surl = m.surl().context("the calling connection is down")?;
        // UDP raced against TLS 443, cached per region: no 10-21 s probe before the answer.
        let relay = match calling::relay::resolve(&self.client, &ngc.endpoints().region, None).await
        {
            Ok(relay) => relay,
            Err(err) => {
                tracing::warn!(%err, "no TURN relay; host candidates only");
                calling::relay::Relay::none()
            }
        };
        // A test call talks to Teams' echo bot: audio only, as rusty-teams runs it live.
        let test = mri == ECHO_BOT_MRI;
        let options = if test {
            MediaOptions::default()
        } else {
            call::share::media_options()
        };
        let (media, media_events) = MediaSession::with_relay(relay, options).await?;
        // Nothing is shared yet: the sharing line receives only. The camera line receives only,
        // unless this is a Video call (see `dial_offer`).
        let camera_line = media.video_sender(VideoRole::MainVideo).is_some();
        let (offer, modalities) = dial_offer(
            &media.create_offer().await?,
            camera_line,
            with == DialWith::Video,
        );
        let video = modalities.contains(&Modality::Video);
        if with == DialWith::Video && !video {
            self.ui.banner(AUDIO_ONLY.into());
        }
        tracing::info!(
            ours = %calling::media::sdp::directions(&offer),
            ours_transport = %calling::media::sdp::transport_summary(&offer),
            // A voicemail takes G.711 only: an Opus-only offer ended with "CannotSupportAnyMedia"
            // (live 2026-11-25), so the log says which audio formats went out.
            audio = ?calling::media::sdp::audio_formats(&offer),
            ?modalities,
            callee = calling::invitation::mri_kind(&mri),
            "1:1 call offered"
        );
        let s = CallSession::new(&surl, &self.me, &self.my_name);
        // Callbacks under our session come to this call from now on.
        if let Some(o) = self.direct().outgoing.as_mut().filter(|o| o.id == id) {
            o.session = Some(s.callbacks.session_id().to_owned());
        }
        // The 1:1 chat with the echo bot goes with the bot's add (and the call window's Chat).
        let echo_thread = if test {
            match super::test_call::echo_thread(&self.client, &self.me).await {
                Ok(t) => Some(t),
                Err(err) => {
                    let _ = media.close().await;
                    return Err(err);
                }
            }
        } else {
            None
        };
        let chat_id = ring_chat(echo_thread.as_deref(), thread.as_deref(), &self.me, &mri);
        let callee_pstn = calling::pstn::is_pstn(&mri);
        let callee = Participant {
            mri,
            display_name: Some(name.clone()),
            ..Participant::default()
        };
        // The 1:1 chat goes with the ring, as the official client's does: without it the callee's
        // devices did not ring and the call went to voicemail (live 2026-11-29).
        let thread = Some(chat_id.as_str()).filter(|c| !c.is_empty());
        let conv = if test {
            ngc.place_test_call(&s, &SdpBlob::ngc(offer), &modalities)
                .await?
        } else {
            ngc.place_call(&s, &[callee], thread, &SdpBlob::ngc(offer), &modalities)
                .await?
        };
        let mut links = conv.links.clone();
        // What the ring carried and where it went, no ids: whether the 1:1 chat went with it
        // (without it a callee was never rung, live 2026-11-29) and the conversation's region.
        tracing::info!(
            chat = thread.is_some(),
            region = conv.raw["region"].as_str().unwrap_or("-"),
            links = %links.0.keys().cloned().collect::<Vec<_>>().join(","),
            "1:1 call placed; waiting for the callee's callbacks"
        );
        let ring = tokio::time::sleep(OUTGOING_RING);
        tokio::pin!(ring);
        let mut answered = false;
        // Connected once the callee picks up, not when the media server takes the call.
        let mut gate = CalleeGate::new(&self.me, !test);
        loop {
            if !self.outgoing_live(id) {
                // Cancelled while the call was being placed.
                tracing::info!(
                    "1:1 outgoing call over: not live any more (cancelled while placing)"
                );
                hang_up_placed(&ngc, &s, &links, &conv.controller).await;
                let _ = media.close().await;
                return Ok(());
            }
            tokio::select! {
                _ = &mut cancel => {
                    tracing::info!("1:1 outgoing call over: cancelled here");
                    hang_up_placed(&ngc, &s, &links, &conv.controller).await;
                    let _ = media.close().await;
                    return Ok(());
                }
                _ = &mut ring => {
                    tracing::info!(after = ?OUTGOING_RING, "1:1 outgoing call over: no answer");
                    self.outgoing_event(id, OutgoingEvent::RingTimeout);
                    hang_up_placed(&ngc, &s, &links, &conv.controller).await;
                    let _ = media.close().await;
                    return Ok(());
                }
                ev = events.recv() => {
                    if let Some(ev) = &ev {
                        tracing::info!(event = %ev.summary(), "1:1 outgoing call: callback");
                    }
                    let Some(ev) = ev else {
                        // The call was dropped here (cancelled): end it on the service too.
                        tracing::info!("1:1 outgoing call over: its callback channel closed");
                        hang_up_placed(&ngc, &s, &links, &conv.controller).await;
                        let _ = media.close().await;
                        return Ok(());
                    };
                    let answer = match &ev {
                        CallEvent::Accepted { answer, links: l, .. } => {
                            links.0.extend(l.0.clone());
                            answer.as_ref()
                        }
                        CallEvent::MediaAnswer { answer, links: l } => {
                            links.0.extend(l.0.clone());
                            Some(answer)
                        }
                        _ => None,
                    };
                    if let Some(a) = answer.filter(|_| !answered) {
                        // The callee may have answered already: a media answer we cannot take
                        // ends the call on the service too, not only here.
                        if let Err(err) = take_answer(&media, a).await {
                            hang_up_placed(&ngc, &s, &links, &conv.controller).await;
                            let _ = media.close().await;
                            return Err(err);
                        }
                        answered = true;
                    }
                    // A number's call the tenant refused says why (no Teams Phone licence).
                    let refused = callee_pstn.then(|| super::dial::refusal_of_event(&ev)).flatten();
                    let oe = match refused {
                        Some(r) => Some(OutgoingEvent::Failed(self.pstn_refused(r).to_owned())),
                        None => gate.on(&ev),
                    };
                    let Some(oe) = oe else { continue };
                    let before = self.direct().outgoing.as_ref().filter(|o| o.id == id).map_or(OutgoingState::Placing, |o| o.state.clone());
                    match self.outgoing_event(id, oe) {
                        Some(OutgoingState::Connected) => {
                            // A Video call's camera starts once the call runs, as after "Accept
                            // with video"; a camera that does not open says so and the call
                            // goes on with audio.
                            if video {
                                call::camera::accept_with_video(true);
                            }
                            // The voicemail took the call: the call window says so instead of
                            // showing the callee as if they had answered.
                            let peer_name = if answered_by_voicemail(&ev, &before) {
                                tracing::info!("1:1 outgoing call answered by the callee's voicemail");
                                self.ui.banner(format!("{name} didn't answer: you're leaving a voicemail."));
                                voicemail_title(&name)
                            } else {
                                name
                            };
                            // A test call runs once the media server answered: the echo bot is
                            // added now; the roster updates that bring it go to the call.
                            let mut early = gate.take_roster();
                            if let Some(t) = &echo_thread {
                                if let Err(err) = ngc.add_echo_bot(&s, &links, &conv.controller, t).await {
                                    tracing::warn!(%err, "test call: adding the echo bot failed");
                                    self.ui.banner(TEST_CALL_FAILED.into());
                                    self.release_handoff();
                                    hang_up_placed(&ngc, &s, &links, &conv.controller).await;
                                    let _ = media.close().await;
                                    return Ok(());
                                }
                                tracing::info!("test call: the echo bot is asked in");
                                while let Ok(ev) = events.try_recv() {
                                    if let CallEvent::RosterUpdate(delta) = ev {
                                        early.push(delta);
                                    }
                                }
                            }
                            // Kept to end the call with: the window may refuse it (a call
                            // started meanwhile), and the callee must not stay in a call with
                            // nobody (the media is closed by `adopt` then).
                            let placed = (s.clone(), links.clone());
                            let adopted = m.adopt(s, links, media, media_events, CallKind::Direct { peer_name, chat_id }, None, None, early, calling::media::sdp::CONTENT_TYPE_NGC.into());
                            // The call has its session now: what came in between goes to it.
                            let held = self.release_handoff();
                            if adopted.is_ok() {
                                for p in held {
                                    m.route(p);
                                }
                            }
                            if let Err(err) = adopted {
                                if video {
                                    call::camera::take_accept_with_video();
                                }
                                hang_up_placed(&ngc, &placed.0, &placed.1, &conv.controller).await;
                                return Err(err);
                            }
                            if with == DialWith::Share {
                                m.share_when_ready();
                            }
                            return Ok(());
                        }
                        Some(st) if !st.is_live() => {
                            tracing::info!(state = %st.label(), event = %ev.summary(), "1:1 outgoing call over");
                            let _ = media.close().await;
                            return Ok(());
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    /// Ends the hand-over of a connected placed call and returns the callbacks held meanwhile,
    /// oldest first.
    fn release_handoff(&self) -> Vec<CallPush> {
        self.direct()
            .handoff
            .take()
            .map(|h| h.held)
            .unwrap_or_default()
    }

    fn outgoing_live(&self, id: u64) -> bool {
        self.direct()
            .outgoing
            .as_ref()
            .is_some_and(|o| o.id == id && o.state.is_live())
    }

    fn push_outgoing(self: &Arc<Self>, id: u64) {
        // Copied out first: the photo lookup takes the avatar cache and the store, and may decode.
        let (mri, name, status, over) = {
            let c = self.direct();
            let Some(o) = c.outgoing.as_ref().filter(|o| o.id == id) else {
                return;
            };
            (
                o.mri.clone(),
                o.name.clone(),
                o.state.label(),
                !o.state.is_live(),
            )
        };
        let mut view = self.call_view(&mri, &name);
        view.status = status;
        view.over = over;
        self.ui.call_outgoing(view);
    }

    /// Moves the outgoing call `id` on. Connected and Cancelled close the screen at once; the
    /// other ends show their reason for a moment.
    fn outgoing_event(self: &Arc<Self>, id: u64, ev: OutgoingEvent) -> Option<OutgoingState> {
        let mut c = self.direct();
        let o = c.outgoing.as_mut().filter(|o| o.id == id)?;
        let before = o.state.clone();
        o.state = o.state.on(ev.clone());
        let state = o.state.clone();
        if state == before {
            return Some(state);
        }
        // Why the ringing screen says what it says, or closes (Connected and Cancelled close it
        // at once, the other ends after `OVER_SCREEN`).
        tracing::info!(?ev, from = %before.label(), to = %state.label(), "1:1 outgoing call state");
        if matches!(state, OutgoingState::Connected | OutgoingState::Cancelled) {
            let session = o
                .session
                .clone()
                .filter(|_| state == OutgoingState::Connected);
            if let Some(cancel) = o.cancel.take()
                && state == OutgoingState::Cancelled
            {
                let _ = cancel.send(());
            }
            c.outgoing = None;
            c.handoff = session.map(|session| Handoff {
                session,
                held: Vec::new(),
            });
            c.ringback = None;
            drop(c);
            self.ui.call_outgoing(CallView::default());
            return Some(state);
        }
        // Rings while the far end rings, and stops with any other state (answered, declined, over).
        c.ringback = (state == OutgoingState::Ringing)
            .then(super::sounds::start_ringback)
            .flatten();
        drop(c);
        self.push_outgoing(id);
        if !state.is_live() {
            let e = self.clone();
            later(async move {
                tokio::time::sleep(OVER_SCREEN).await;
                let mut c = e.direct();
                if c.outgoing.as_ref().is_some_and(|o| o.id == id) {
                    c.outgoing = None;
                    drop(c);
                    e.ui.call_outgoing(CallView::default());
                }
            });
        }
        Some(state)
    }

    fn cancel_outgoing(self: &Arc<Self>) {
        let id = self
            .direct()
            .outgoing
            .as_ref()
            .filter(|o| o.state.is_live())
            .map(|o| o.id);
        if let Some(id) = id {
            if self.offline.load(Ordering::Relaxed) {
                self.direct().log.push("cancel".into());
            }
            self.outgoing_event(id, OutgoingEvent::Cancel);
        }
    }
}

/// Test and demo hooks: a fake invitation, fake progress and what the fake backend was asked.
#[cfg(test)]
impl Engine {
    pub(crate) fn fake_incoming_call(self: &Arc<Self>, mri: &str, name: &str, video: bool) {
        self.ring_incoming(mri.into(), name.into(), video, "fake-call".into(), None);
    }

    pub(crate) fn fake_caller_cancel(self: &Arc<Self>) {
        let id = self.direct().incoming.as_ref().map(|i| i.id);
        if let Some(id) = id {
            self.incoming_event(id, IncomingEvent::CallerCancelled);
        }
    }

    pub(crate) fn fake_outgoing(self: &Arc<Self>, ev: OutgoingEvent) -> Option<OutgoingState> {
        let id = self.direct().outgoing.as_ref().map(|o| o.id)?;
        self.outgoing_event(id, ev)
    }

    pub(crate) fn incoming_call_state(&self) -> Option<IncomingState> {
        self.direct().incoming.as_ref().map(|i| i.state.clone())
    }

    pub(crate) fn outgoing_call_state(&self) -> Option<OutgoingState> {
        self.direct().outgoing.as_ref().map(|o| o.state.clone())
    }

    pub(crate) fn call_log(&self) -> Vec<String> {
        self.direct().log.clone()
    }

    pub(crate) fn ringtone_playing(&self) -> bool {
        self.direct().ringtone.is_some()
    }
}

// ---------------------------------------------------------------------------------------------
// The ringtone: a generated two-note chime through cpal, no asset.

const RING_RATE: u64 = calling::SAMPLE_RATE as u64;
/// One ring: two 400 ms notes, then silence, every 3 s.
const RING_CYCLE: u64 = RING_RATE * 3;
const NOTE: u64 = RING_RATE * 2 / 5;
const SECOND_NOTE_AT: u64 = RING_RATE / 2;
/// A ringtone stops by itself after this, whatever happens to the call.
const RING_MAX: Duration = Duration::from_secs(90);

/// Sample `n` (48 kHz mono) of the ringtone.
pub fn ring_sample(n: u64) -> i16 {
    let t = n % RING_CYCLE;
    let (start, freq) = if t < NOTE {
        (0, 784.0)
    } else if (SECOND_NOTE_AT..SECOND_NOTE_AT + NOTE).contains(&t) {
        (SECOND_NOTE_AT, 1046.5)
    } else {
        return 0;
    };
    let i = (t - start) as f64;
    // 10 ms fades keep the notes from clicking.
    let fade = (i / 480.0).min((NOTE as f64 - i) / 480.0).min(1.0);
    let x = 2.0 * std::f64::consts::PI * freq * n as f64 / RING_RATE as f64;
    let s = (x.sin() + 0.3 * (2.0 * x).sin()) / 1.3;
    (0.2 * 32767.0 * fade * s) as i16
}

/// The call-waiting beep (a call rings over another): two short 440 Hz beeps every 4 s,
/// quieter than the ringtone, since it plays over the call.
const WAIT_CYCLE: u64 = RING_RATE * 4;
const BEEP: u64 = RING_RATE * 3 / 20;
const SECOND_BEEP_AT: u64 = RING_RATE / 4;

/// Sample `n` (48 kHz mono) of the call-waiting beep.
pub fn waiting_sample(n: u64) -> i16 {
    let t = n % WAIT_CYCLE;
    let start = if t < BEEP {
        0
    } else if (SECOND_BEEP_AT..SECOND_BEEP_AT + BEEP).contains(&t) {
        SECOND_BEEP_AT
    } else {
        return 0;
    };
    let i = (t - start) as f64;
    let fade = (i / 480.0).min((BEEP as f64 - i) / 480.0).min(1.0);
    let x = 2.0 * std::f64::consts::PI * 440.0 * n as f64 / RING_RATE as f64;
    (0.12 * 32767.0 * fade * x.sin()) as i16
}

impl RingtoneChoice {
    /// The generator of the older ringtones; the Teams and IronTeams sounds and a file are made in
    /// `sounds`.
    fn sample(self) -> Option<fn(u64) -> i16> {
        match self {
            RingtoneChoice::Chime => Some(ring_sample),
            RingtoneChoice::Soft => Some(soft_sample),
            RingtoneChoice::Pulse => Some(pulse_sample),
            RingtoneChoice::Teams
            | RingtoneChoice::Original(_)
            | RingtoneChoice::IronTeams
            | RingtoneChoice::Custom => None,
        }
    }
}

/// The "Soft" ringtone: one 800 ms note of 660 Hz with slow fades, every 3 s.
const SOFT_NOTE: u64 = RING_RATE * 4 / 5;

/// Sample `n` (48 kHz mono) of the soft ringtone.
pub fn soft_sample(n: u64) -> i16 {
    let t = n % RING_CYCLE;
    if t >= SOFT_NOTE {
        return 0;
    }
    let i = t as f64;
    let fade = (i / 4800.0).min((SOFT_NOTE as f64 - i) / 4800.0).min(1.0);
    let x = 2.0 * std::f64::consts::PI * 660.0 * n as f64 / RING_RATE as f64;
    (0.18 * 32767.0 * fade * x.sin()) as i16
}

/// The "Pulse" ringtone: three 120 ms beeps of 880 Hz, 250 ms apart, every 3 s.
const PULSE_BEEP: u64 = RING_RATE * 3 / 25;
const PULSE_GAP: u64 = RING_RATE / 4;

/// Sample `n` (48 kHz mono) of the pulse ringtone.
pub fn pulse_sample(n: u64) -> i16 {
    let t = n % RING_CYCLE;
    let beep = t / PULSE_GAP;
    let i = t % PULSE_GAP;
    if beep > 2 || i >= PULSE_BEEP {
        return 0;
    }
    let i = i as f64;
    let fade = (i / 240.0).min((PULSE_BEEP as f64 - i) / 240.0).min(1.0);
    let x = 2.0 * std::f64::consts::PI * 880.0 * n as f64 / RING_RATE as f64;
    (0.18 * 32767.0 * fade * x.sin()) as i16
}

/// Plays a ringtone for three seconds, for the Settings preview. Silent in tests and demo mode.
pub(crate) fn preview_ringtone(choice: RingtoneChoice) {
    if let Some(tone) = Ringtone::start(choice, None) {
        let _ = std::thread::Builder::new()
            .name("ironteams-ringtone-preview".into())
            .spawn(move || {
                std::thread::sleep(Duration::from_secs(3));
                drop(tone);
            });
    }
}

/// Plays while it lives. Never plays in tests or demo mode.
pub(crate) struct Ringtone {
    stop: Arc<AtomicBool>,
    /// The Default or a chosen file, played by `sounds`; it stops when this is dropped.
    _tone: Option<super::sounds::Loop>,
}

impl Ringtone {
    fn start(choice: RingtoneChoice, file: Option<&str>) -> Option<Ringtone> {
        match choice.sample() {
            Some(sample) => Self::play(sample),
            None => super::sounds::start_ringtone(choice, file).map(|tone| Ringtone {
                stop: Arc::new(AtomicBool::new(false)),
                _tone: Some(tone),
            }),
        }
    }

    /// The call-waiting beep instead of the ringtone.
    fn waiting() -> Option<Ringtone> {
        Self::play(waiting_sample)
    }

    fn play(sample: fn(u64) -> i16) -> Option<Ringtone> {
        if crate::external::suppressed() {
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let spawned = std::thread::Builder::new()
            .name("ironteams-ringtone".into())
            .spawn(move || play_ring(&flag, sample));
        match spawned {
            Ok(_) => Some(Ringtone { stop, _tone: None }),
            Err(err) => {
                tracing::warn!(%err, "ringtone not started");
                None
            }
        }
    }
}

impl Drop for Ringtone {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn play_ring(stop: &AtomicBool, sample: fn(u64) -> i16) {
    use calling::audio::FrameSink;
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            tracing::warn!(%err, "ringtone runtime");
            return;
        }
    };
    let mut out = match calling::audio::Playback::start(None) {
        Ok(p) => p,
        Err(err) => {
            tracing::warn!(%err, "no speaker for the ringtone");
            return;
        }
    };
    let frame = calling::FRAME_SAMPLES as u64;
    let started = Instant::now();
    let mut next = started;
    let mut n = 0u64;
    while !stop.load(Ordering::Relaxed) && started.elapsed() < RING_MAX {
        let samples: Vec<i16> = (n..n + frame).map(sample).collect();
        n += frame;
        if rt.block_on(out.write_frame(&samples)).is_err() {
            break;
        }
        next += Duration::from_millis(20);
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use calling::invitation::EndReason;
    use serde_json::json;

    /// A group chat's call is answered as a meeting participant (live 2026-12-02: answered as a
    /// 1:1 call it was audio only), unless this session already saw the media servers refuse our
    /// video lines; a 1:1 call stays a 1:1 call.
    #[test]
    fn a_group_call_is_answered_as_a_participant_unless_video_was_refused() {
        assert_eq!(answer_as(true, true), AnswerAs::Participant);
        assert_eq!(answer_as(true, false), AnswerAs::Direct);
        assert_eq!(answer_as(false, true), AnswerAs::Direct);
        assert_eq!(answer_as(false, false), AnswerAs::Direct);
    }

    #[test]
    fn a_group_call_window_is_titled_by_its_chat_else_by_who_called() {
        assert_eq!(
            group_call_title(Some("Design review".into()), "Ada"),
            "Design review"
        );
        assert_eq!(group_call_title(None, "Ada"), "Group call with Ada");
        assert_eq!(group_call_title(None, " "), "Group call");
    }

    /// The stage no longer waits for a shared screen that cannot arrive: the call says why and
    /// where to see it.
    #[test]
    fn a_share_that_cannot_arrive_is_explained() {
        let text = call::live::share_unavailable_text("Ada");
        assert!(text.starts_with("Ada is presenting"), "{text}");
        assert!(text.contains("Teams on the web"), "{text}");
    }

    #[test]
    fn a_late_answer_reads_as_the_call_having_ended_even_under_context() {
        let late = calling::Error::Status {
            op: "attach",
            status: 412,
            body: r#"{"operationFailure":{"code":487,"subCode":10021}}"#.into(),
        };
        let plain: anyhow::Error = late.into();
        assert_eq!(
            answer_failure_text(&plain),
            "The call ended before you answered."
        );
        let wrapped = plain.context("answering the call");
        assert_eq!(
            answer_failure_text(&wrapped),
            "The call ended before you answered.",
            "found through the context chain"
        );
        assert_eq!(
            answer_failure_text(&anyhow::anyhow!("the calling connection is down")),
            "the calling connection is down"
        );
    }

    /// An offline engine (kept with its window) with a 1:1 call ringing from `PEER`.
    fn ringing() -> (Arc<Engine>, crate::AppWindow, u64) {
        let (e, window) = offline();
        e.fake_incoming_call(PEER, "Sara Example", false);
        let id = e.direct().incoming.as_ref().map(|i| i.id).expect("ringing");
        (e, window, id)
    }

    /// An offline engine, kept with its window.
    fn offline() -> (Arc<Engine>, crate::AppWindow) {
        i_slint_backend_testing::init_no_event_loop();
        let window = crate::AppWindow::new().unwrap();
        let ui = crate::ui_api::UiHandle::new(slint::ComponentHandle::as_weak(&window));
        let e = Engine::new(
            teams_proto::Client::offline("test").unwrap(),
            store::Store::open_in_memory().unwrap(),
            session::Config::default(),
            ui,
            "8:orgid:me".into(),
            "Me".into(),
        );
        e.offline.store(true, Ordering::Relaxed);
        (e, window)
    }

    const PEER: &str = "8:orgid:00000000-0000-0000-0000-000000000002";

    /// Runs `f` while another thread holds the avatar cache (as a photo being decoded into it
    /// does), and tells whether the 1:1 calls' lock was free while `f` waited for the photo.
    fn calls_lock_free_during_photo_lookup(e: &Arc<Engine>, f: fn(&Arc<Engine>)) -> bool {
        let photos = e.avatars.lock().unwrap();
        let looking = {
            let e = e.clone();
            std::thread::spawn(move || f(&e))
        };
        std::thread::sleep(Duration::from_millis(300));
        let free = e.direct_calls.inner.try_lock().is_ok();
        drop(photos);
        looking.join().unwrap();
        free
    }

    /// The ringing toast's refresh looks the caller's photo up (the avatar cache, then the store
    /// and a decode on a miss). The 1:1 calls' lock, which every call event takes, must not be
    /// held meanwhile.
    #[test]
    fn refreshing_the_ringing_toast_holds_no_calls_lock_over_the_photo_lookup() {
        let (e, _window, _) = ringing();
        let free = calls_lock_free_during_photo_lookup(&e, |e| {
            let id = e.direct().incoming.as_ref().map(|i| i.id).unwrap();
            e.refresh_incoming(id);
        });
        assert!(free, "the calls' lock was held over the photo lookup");
    }

    /// The same for the ringing screen of a call I place.
    #[test]
    fn pushing_the_outgoing_screen_holds_no_calls_lock_over_the_photo_lookup() {
        let (e, _window, _) = ringing();
        {
            let mut c = e.direct();
            c.incoming = None;
            c.next_id += 1;
            let id = c.next_id;
            c.outgoing = Some(OutgoingCall {
                id,
                mri: PEER.into(),
                name: "Sara Example".into(),
                state: OutgoingState::Placing,
                session: None,
                events: None,
                cancel: None,
            });
        }
        let free = calls_lock_free_during_photo_lookup(&e, |e| {
            let id = e.direct().outgoing.as_ref().map(|o| o.id).unwrap();
            e.push_outgoing(id);
        });
        assert!(free, "the calls' lock was held over the photo lookup");
    }

    /// "Accept with video" reaches only the call it answers: not set without a ringing call or
    /// for a call answered without the engine, and gone once a call is dialed.
    #[test]
    fn accept_with_video_never_reaches_a_later_call() {
        let (e, _window) = offline();
        e.accept_incoming(true, None).unwrap();
        assert!(
            !call::camera::take_accept_with_video(),
            "set with nothing ringing"
        );
        e.fake_incoming_call(PEER, "Sara Example", true);
        e.accept_incoming(true, None).unwrap();
        assert_eq!(e.call_log(), ["accept audio (video asked)"], "answered");
        assert!(
            !call::camera::take_accept_with_video(),
            "left set by a call that never read it"
        );
        // Left over from before: an audio call does not start the camera.
        call::camera::accept_with_video(true);
        e.dial(PEER.into(), "Sara Example".into(), DialWith::Audio)
            .unwrap();
        assert!(!call::camera::take_accept_with_video(), "kept by a dial");
    }

    /// A ring the desktop could not show rings in the window instead of on no banner at all.
    #[test]
    fn a_ring_the_desktop_did_not_show_rings_in_the_window() {
        use slint::ComponentHandle as _;
        let (e, window, id) = ringing();
        let store = window.global::<crate::DirectCallStore>();
        // The window is out of sight: the desktop's banner was chosen and the toast hidden.
        e.direct().incoming.as_mut().unwrap().global = true;
        store.set_incoming_shown(false);
        e.ring_in_window(id);
        assert!(store.get_incoming_shown(), "the window's toast is back");
        let c = e.direct();
        let i = c.incoming.as_ref().unwrap();
        assert!(!i.global && i.system.is_none());
        assert_eq!(i.state, IncomingState::Ringing, "still ringing");
        drop(c);
        // Only for the call it was about, while it rings.
        e.direct().incoming.as_mut().unwrap().global = true;
        store.set_incoming_shown(false);
        e.ring_in_window(id + 1);
        assert!(!store.get_incoming_shown());
    }

    /// Dialing over a running call is refused before anything rings: the callee's answer
    /// would have had nowhere to go (the window runs one call), leaving them in a call with
    /// nobody.
    #[test]
    fn dialing_while_in_a_call_is_refused_before_anything_rings() {
        let (e, _window) = offline();
        assert!(e.calls.adopt_without_engine(
            CallKind::Direct {
                peer_name: "Sara Example".into(),
                chat_id: String::new(),
            },
            None,
        ));
        let err = e
            .dial(PEER.into(), "Sara Example".into(), DialWith::Audio)
            .unwrap_err();
        assert_eq!(err.to_string(), call::ALREADY_IN_CALL);
        assert_eq!(e.outgoing_call_state(), None, "nothing placed");
        assert!(e.call_log().iter().all(|l| !l.starts_with("dial")));
    }

    #[test]
    fn incoming_accept_then_connect() {
        let s = IncomingState::Ringing.on(IncomingEvent::Accept);
        assert_eq!(s, IncomingState::Accepting);
        assert!(!s.is_over());
        let s = s.on(IncomingEvent::Connected);
        assert_eq!(s, IncomingState::Connected);
        assert!(s.is_over());
        // Nothing moves a connected call back.
        assert_eq!(s.on(IncomingEvent::Decline), IncomingState::Connected);
    }

    #[test]
    fn incoming_decline_cancel_timeout_and_failure() {
        assert_eq!(
            IncomingState::Ringing.on(IncomingEvent::Decline),
            IncomingState::Declined
        );
        assert_eq!(
            IncomingState::Ringing.on(IncomingEvent::CallerCancelled),
            IncomingState::CallerCancelled
        );
        assert_eq!(
            IncomingState::Accepting.on(IncomingEvent::CallerCancelled),
            IncomingState::CallerCancelled
        );
        assert_eq!(
            IncomingState::Ringing.on(IncomingEvent::RingTimeout),
            IncomingState::Missed
        );
        // Quitting while the answer is on its way gives the call up (the answering task then
        // hangs up instead of adopting it).
        assert_eq!(
            IncomingState::Accepting.on(IncomingEvent::Decline),
            IncomingState::Declined
        );
        // A timeout while answering does not drop the call.
        assert_eq!(
            IncomingState::Accepting.on(IncomingEvent::RingTimeout),
            IncomingState::Accepting
        );
        assert_eq!(
            IncomingState::Accepting.on(IncomingEvent::Failed("x".into())),
            IncomingState::Failed("x".into())
        );
        // Connected is only reached through Accept.
        assert_eq!(
            IncomingState::Ringing.on(IncomingEvent::Connected),
            IncomingState::Ringing
        );
        assert_eq!(
            IncomingState::Declined.on(IncomingEvent::Accept),
            IncomingState::Declined
        );
    }

    #[test]
    fn outgoing_ringing_then_connected() {
        let s = OutgoingState::Placing;
        assert_eq!(s.label(), "Calling…");
        let s = s.on(OutgoingEvent::Ringing);
        assert_eq!(s, OutgoingState::Ringing);
        assert_eq!(s.label(), "Ringing…");
        assert!(s.is_live());
        let s = s.on(OutgoingEvent::Accepted);
        assert_eq!(s, OutgoingState::Connected);
        assert!(!s.is_live());
        assert_eq!(s.on(OutgoingEvent::Cancel), OutgoingState::Connected);
        assert_eq!(s.on(OutgoingEvent::Ended), OutgoingState::Ended);
    }

    #[test]
    fn outgoing_cancelled_rejected_unanswered_failed() {
        assert_eq!(
            OutgoingState::Ringing.on(OutgoingEvent::Cancel),
            OutgoingState::Cancelled
        );
        assert_eq!(
            OutgoingState::Placing.on(OutgoingEvent::Cancel),
            OutgoingState::Cancelled
        );
        let r = OutgoingState::Ringing.on(OutgoingEvent::Rejected);
        assert_eq!(r, OutgoingState::Rejected);
        assert_eq!(r.label(), "Declined");
        let n = OutgoingState::Ringing.on(OutgoingEvent::RingTimeout);
        assert_eq!(n.label(), "No answer");
        assert_eq!(
            OutgoingState::Placing.on(OutgoingEvent::Failed("no relay".into())),
            OutgoingState::Failed("no relay".into())
        );
        // A late answer after a cancel changes nothing.
        assert_eq!(
            OutgoingState::Cancelled.on(OutgoingEvent::Accepted),
            OutgoingState::Cancelled
        );
    }

    fn ended(code: i64) -> CallEvent {
        CallEvent::Ended(EndReason {
            code,
            ..EndReason::default()
        })
    }

    #[test]
    fn callbacks_map_to_outgoing_events() {
        assert_eq!(
            outgoing_event(&CallEvent::Progress {
                status: "ringing".into(),
                forwarding: String::new(),
            }),
            Some(OutgoingEvent::Ringing)
        );
        assert_eq!(
            outgoing_event(&CallEvent::Rejected(EndReason::default())),
            Some(OutgoingEvent::Rejected)
        );
        assert_eq!(outgoing_event(&ended(603)), Some(OutgoingEvent::Rejected));
        assert_eq!(outgoing_event(&ended(486)), Some(OutgoingEvent::Rejected));
        assert_eq!(outgoing_event(&ended(0)), Some(OutgoingEvent::Ended));
        assert_eq!(outgoing_event(&CallEvent::RosterUpdate(json!({}))), None);
    }

    /// Forwarded unanswered to voicemail: the screen says so instead of "Ringing…", stays live
    /// (the voicemail may answer, Cancel still works), and a later `ringing` does not undo it.
    #[test]
    fn a_call_forwarded_to_voicemail_says_so() {
        let progress = |status: &str, forwarding: &str| CallEvent::Progress {
            status: status.into(),
            forwarding: forwarding.into(),
        };
        assert_eq!(
            outgoing_event(&progress("forwarded", "voicemail")),
            Some(OutgoingEvent::Voicemail)
        );
        assert_eq!(
            outgoing_event(&progress("forwarded", "Voicemail")),
            Some(OutgoingEvent::Voicemail)
        );
        // Forwarded elsewhere (another person, a call queue) still rings.
        assert_eq!(
            outgoing_event(&progress("forwarded", "user")),
            Some(OutgoingEvent::Ringing)
        );
        let s = OutgoingState::Ringing.on(OutgoingEvent::Voicemail);
        assert_eq!(s, OutgoingState::Voicemail);
        assert_eq!(s.label(), "Forwarded to voicemail");
        assert!(s.is_live());
        assert_eq!(
            OutgoingState::Placing.on(OutgoingEvent::Voicemail),
            OutgoingState::Voicemail
        );
        assert_eq!(s.on(OutgoingEvent::Ringing), OutgoingState::Voicemail);
        assert_eq!(s.on(OutgoingEvent::Cancel), OutgoingState::Cancelled);
        assert_eq!(s.on(OutgoingEvent::Accepted), OutgoingState::Connected);
        assert_eq!(s.on(OutgoingEvent::Ended), OutgoingState::Ended);
    }

    /// The voicemail answering is told from the person answering (live 2026-11-25/29: forwarded
    /// after ~30 s, then accepted by the callee's own MRI with `endpointType: voicemail`), so the
    /// call window does not pass the voicemail off as the person.
    #[test]
    fn an_answer_by_the_voicemail_is_told_from_the_person() {
        let accepted = |endpoint_type: Option<&str>| CallEvent::Accepted {
            answer: None,
            links: Default::default(),
            accepted_by: Some(Participant {
                mri: "8:orgid:b2".into(),
                endpoint_type: endpoint_type.map(Into::into),
                ..Participant::default()
            }),
            keep_alive_interval_s: None,
        };
        let ringing = OutgoingState::Ringing;
        let forwarded = OutgoingState::Voicemail;
        assert!(answered_by_voicemail(
            &accepted(Some("voicemail")),
            &ringing
        ));
        assert!(answered_by_voicemail(
            &accepted(Some("Voicemail")),
            &forwarded
        ));
        // No endpoint type named: forwarded to voicemail before, so the voicemail answered.
        assert!(answered_by_voicemail(&accepted(None), &forwarded));
        assert!(!answered_by_voicemail(&accepted(None), &ringing));
        // The answer names another endpoint type: that wins over the earlier forward.
        assert!(!answered_by_voicemail(
            &accepted(Some("default")),
            &forwarded
        ));
        // Not an acceptance at all.
        assert!(!answered_by_voicemail(&ended(0), &forwarded));
        assert_eq!(voicemail_title("Ada Example"), "Ada Example (voicemail)");
    }

    #[test]
    fn a_cancel_must_name_the_ringing_call() {
        let body = json!({"callEnd": {"code": 487}, "debugContent": {"callId": "abc-123"}});
        assert!(cancels_invitation(
            "abc-123",
            "https://t/NGCallManagerWin",
            &body
        ));
        assert!(!cancels_invitation(
            "other",
            "https://t/NGCallManagerWin",
            &body
        ));
        assert!(!cancels_invitation("", "https://t/NGCallManagerWin", &body));
        let no_end = json!({"debugContent": {"callId": "abc-123"}});
        assert!(!cancels_invitation("abc-123", "https://t/x", &no_end));
    }

    // --- ring and ending fixes (calls audit 2026-12-16) -----------------------------------------

    const GROUP: &str = "19:00000000000000000000000000000001@thread.v2";
    const OTHER_GROUP: &str = "19:00000000000000000000000000000002@thread.v2";

    /// A ring of the group chat `thread`'s call, as the manager hands it over.
    fn group_ring(thread: &str) -> Box<CallInvitation> {
        Box::new(CallInvitation {
            call_id: "group-call".into(),
            from: Participant {
                mri: PEER.into(),
                display_name: Some("Sara Example".into()),
                ..Participant::default()
            },
            modalities: vec![Modality::Audio],
            links: Default::default(),
            offer: None,
            raw: json!({"groupChat": {"threadId": thread}}),
        })
    }

    /// The fake ring of `PEER` marked as the group chat `thread`'s call.
    fn fake_group_ring(e: &Arc<Engine>, thread: &str) {
        e.fake_incoming_call(PEER, "Sara Example", false);
        e.direct().incoming.as_mut().unwrap().thread = Some(thread.into());
    }

    /// Meetings #2 (live 2026-12-13): joining a group chat's call, its ring came too, and
    /// answering it put us in the call twice. A ring of the call we join is not shown.
    #[test]
    fn a_ring_of_the_group_call_being_joined_is_ignored() {
        let (e, _window) = offline();
        e.calls.prejoin(
            "Team sync".into(),
            call::JoinTarget::Chat(GROUP.into()),
            GROUP.into(),
        );
        e.calls.join_now();
        assert!(e.calls.has_call_on(GROUP), "joining");
        assert!(!e.on_invitation(group_ring(GROUP)), "the same call rang");
        assert_eq!(e.incoming_call_state(), None, "nothing rings");
        // Another group's call still rings (call waiting).
        assert!(!e.calls.has_call_on(OTHER_GROUP));
        assert!(e.on_invitation(group_ring(OTHER_GROUP)));
        assert_eq!(e.incoming_call_state(), Some(IncomingState::Ringing));
    }

    /// Nothing runs on the chat: its ring rings, and a call on the pre-join screen is not one.
    #[test]
    fn a_ring_of_a_chat_with_no_call_here_rings() {
        let (e, _window) = offline();
        e.calls.prejoin(
            "Team sync".into(),
            call::JoinTarget::Chat(GROUP.into()),
            GROUP.into(),
        );
        assert!(
            !e.calls.has_call_on(GROUP),
            "the pre-join screen joins nothing"
        );
        assert!(!e.calls.has_call_on(""));
        assert!(e.on_invitation(group_ring(GROUP)));
        assert_eq!(
            e.direct().incoming.as_ref().unwrap().thread.as_deref(),
            Some(GROUP),
            "the ring knows its chat"
        );
    }

    /// Meetings #2: Join on the chat whose call rings answers the ring instead of joining the
    /// call a second time.
    #[test]
    fn join_on_a_ringing_chat_answers_the_ring() {
        let (e, _window) = offline();
        fake_group_ring(&e, GROUP);
        e.call_cmd(call::CallCmd::JoinOngoing(GROUP.into()))
            .unwrap();
        assert_eq!(e.call_log(), ["accept audio"], "the ring was answered");
        assert_eq!(e.calls.prejoin_chat(), None, "no pre-join screen");
        assert_eq!(e.incoming_call_state(), None);
        // The same from the chat's own Join (a meeting chat's header).
        fake_group_ring(&e, GROUP);
        e.call_cmd(call::CallCmd::JoinChat(GROUP.into())).unwrap();
        assert_eq!(e.call_log(), ["accept audio", "accept audio"]);
        assert_eq!(e.calls.prejoin_chat(), None);
    }

    /// The same from the pre-join screen: Join now on the ringing chat answers the ring, and the
    /// pre-join screen closes; no second join goes out.
    #[test]
    fn join_now_on_a_ringing_chat_answers_the_ring() {
        let (e, _window) = offline();
        e.calls.prejoin(
            "Team sync".into(),
            call::JoinTarget::Chat(GROUP.into()),
            GROUP.into(),
        );
        fake_group_ring(&e, GROUP);
        e.call_cmd(call::CallCmd::JoinNow).unwrap();
        assert_eq!(e.call_log(), ["accept audio"]);
        assert_eq!(e.calls.prejoin_chat(), None, "the pre-join screen closed");
        assert!(!e.calls.in_call(), "not joined a second time");
    }

    /// Join on another chat, or with nothing ringing, joins as before.
    #[test]
    fn join_elsewhere_still_joins() {
        let (e, _window) = offline();
        fake_group_ring(&e, GROUP);
        e.call_cmd(call::CallCmd::JoinChat(OTHER_GROUP.into()))
            .unwrap();
        assert!(e.call_log().is_empty(), "the ring was left alone");
        assert_eq!(e.calls.prejoin_chat().as_deref(), Some(OTHER_GROUP));
        assert_eq!(e.incoming_call_state(), Some(IncomingState::Ringing));
    }

    /// A mixer's answer to our offer, as every placed call got about a second in (live
    /// 2026-12-14: `acceptance answer=yes by=-`).
    fn mixer_acceptance() -> CallEvent {
        CallEvent::Accepted {
            answer: Some(SdpBlob::ngc("v=0\r\n")),
            links: Default::default(),
            accepted_by: None,
            keep_alive_interval_s: Some(2700),
        }
    }

    const ME: &str = "8:orgid:00000000-0000-0000-0000-000000000001";

    /// A roster delta with `mri`, in the call with a device (`in_call`) or not yet.
    fn roster(mri: &str, in_call: bool) -> CallEvent {
        let endpoint = if in_call {
            json!({"call": {"mediaStreams": []}})
        } else {
            json!({})
        };
        CallEvent::RosterUpdate(json!({"participants": {mri: {
            "state": "active", "version": 1, "endpoints": {"e1": endpoint}
        }}}))
    }

    /// One-to-one #4 (live 2026-12-14 09:22 and 13:29): the media server took the call, and the
    /// call showed Connected while the callee's phone still rang. It stays Ringing until the
    /// callee is in the roster.
    #[test]
    fn a_placed_call_rings_until_the_callee_joins() {
        let mut gate = CalleeGate::new(ME, true);
        assert_eq!(gate.on(&mixer_acceptance()), Some(OutgoingEvent::Ringing));
        let s = OutgoingState::Placing.on(OutgoingEvent::Ringing);
        assert_eq!(s.label(), "Ringing…", "ringback on");
        // Only us in the roster, then the callee listed with no device in the call yet.
        assert_eq!(gate.on(&roster(ME, true)), None);
        assert_eq!(gate.on(&roster(PEER, false)), None);
        assert_eq!(gate.on(&roster(PEER, true)), Some(OutgoingEvent::Accepted));
        assert_eq!(s.on(OutgoingEvent::Accepted), OutgoingState::Connected);
        // Once only, and the adopted call learns who is in it.
        assert_eq!(gate.on(&roster(PEER, true)), None);
        assert_eq!(gate.take_roster().len(), 4);
        assert!(gate.take_roster().is_empty());
        // `addParticipantSuccess` (it came with the callee's roster entry) says the same.
        let mut gate = CalleeGate::new(ME, true);
        gate.on(&mixer_acceptance());
        let added = CallEvent::Other {
            scope: "conversation".into(),
            event: "addParticipantSuccess".into(),
            body: json!({"participantInfos": []}),
        };
        assert_eq!(gate.on(&added), Some(OutgoingEvent::Accepted));
        assert_eq!(gate.on(&roster(PEER, true)), None, "once");
    }

    /// The callee in the roster before the media server answered: connected once the answer
    /// comes, so the call never runs without media.
    #[test]
    fn a_callee_before_the_answer_connects_with_the_answer() {
        let mut gate = CalleeGate::new(ME, true);
        assert_eq!(gate.on(&roster(PEER, true)), None);
        assert_eq!(gate.on(&mixer_acceptance()), Some(OutgoingEvent::Accepted));
        let mut gate = CalleeGate::new(ME, true);
        assert_eq!(gate.on(&roster(PEER, true)), None);
        let answer = CallEvent::MediaAnswer {
            answer: SdpBlob::ngc("v=0\r\n"),
            links: Default::default(),
        };
        assert_eq!(gate.on(&answer), Some(OutgoingEvent::Accepted));
        assert_eq!(gate.on(&answer), None, "once");
    }

    /// An acceptance that names who took the call (the callee, or their voicemail under the
    /// callee's id) connects at once; the test call's echo bot comes after the media server's
    /// acceptance, so the test call is not gated.
    #[test]
    fn a_named_acceptance_and_the_test_call_connect_at_once() {
        let mut gate = CalleeGate::new(ME, true);
        let by_callee = CallEvent::Accepted {
            answer: Some(SdpBlob::ngc("v=0\r\n")),
            links: Default::default(),
            accepted_by: Some(Participant {
                mri: PEER.into(),
                endpoint_type: Some("voicemail".into()),
                ..Participant::default()
            }),
            keep_alive_interval_s: None,
        };
        assert_eq!(gate.on(&by_callee), Some(OutgoingEvent::Accepted));
        let mut test_call = CalleeGate::new(ME, false);
        assert_eq!(
            test_call.on(&mixer_acceptance()),
            Some(OutgoingEvent::Accepted)
        );
        // After a forward to voicemail, the one joining by the roster is the voicemail.
        assert!(answered_by_voicemail(
            &roster(PEER, true),
            &OutgoingState::Voicemail
        ));
        assert!(!answered_by_voicemail(
            &roster(PEER, true),
            &OutgoingState::Ringing
        ));
    }

    /// While it rings, the ends say declined or not answered, not "Call ended".
    #[test]
    fn a_ring_that_ends_says_declined_or_no_answer() {
        let mut gate = CalleeGate::new(ME, true);
        gate.on(&mixer_acceptance());
        let end = |code, sub_code| {
            CallEvent::Ended(EndReason {
                code,
                sub_code,
                ..EndReason::default()
            })
        };
        assert_eq!(gate.on(&end(603, 0)), Some(OutgoingEvent::Rejected));
        assert_eq!(gate.on(&end(0, 10603)), Some(OutgoingEvent::Rejected));
        assert_eq!(gate.on(&end(408, 0)), Some(OutgoingEvent::NoAnswer));
        assert_eq!(gate.on(&end(487, 10408)), Some(OutgoingEvent::NoAnswer));
        let failure = |body: Value| CallEvent::Other {
            scope: "conversation".into(),
            event: "addParticipantFailure".into(),
            body,
        };
        assert_eq!(
            gate.on(&failure(
                json!({"participantInfos": [{"code": 603, "subCode": 10603}]})
            )),
            Some(OutgoingEvent::Rejected)
        );
        assert_eq!(
            gate.on(&failure(json!({"participantInfos": [{"code": 408}]}))),
            Some(OutgoingEvent::NoAnswer)
        );
        assert_eq!(
            gate.on(&failure(json!({"participantInfos": []}))),
            Some(OutgoingEvent::Unreached(UNAVAILABLE.into()))
        );
        let s = OutgoingState::Ringing.on(OutgoingEvent::NoAnswer);
        assert_eq!(s, OutgoingState::NoAnswer);
        assert_eq!(s.label(), "No answer");
        assert_eq!(
            OutgoingState::Ringing.on(OutgoingEvent::Rejected).label(),
            "Declined"
        );
    }

    /// Edge #5: an outgoing call that ends before it is answered says why in plain words.
    #[test]
    fn an_unanswered_end_says_why() {
        let end = |code, sub_code, phrase: &str| EndReason {
            code,
            sub_code,
            phrase: phrase.into(),
        };
        let why = |r: EndReason| match outgoing_event(&CallEvent::Ended(r)) {
            Some(OutgoingEvent::Unreached(t)) => t,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            why(end(403, 0, "Call blocked by the Federation policy")),
            OTHER_ORGANIZATION
        );
        assert_eq!(why(end(403, 0, "Forbidden")), NOT_ALLOWED);
        assert_eq!(why(end(480, 0, "")), UNAVAILABLE);
        assert_eq!(
            why(end(410, 301005, "MediaConnectivityFailure")),
            NETWORK_BLOCKING
        );
        // Live 2026-11-25.
        assert_eq!(
            why(end(
                1000,
                0,
                "InternalDiagCode: CannotSupportAnyMedia, InternalErrorPhrase: Invalid SDP offer: no media acceptable"
            )),
            NO_COMMON_AUDIO
        );
        assert_eq!(why(end(503, 0, "")), TEAMS_PROBLEM);
        // A rejection with such a code says the same.
        assert_eq!(
            outgoing_event(&CallEvent::Rejected(end(480, 0, ""))),
            Some(OutgoingEvent::Unreached(UNAVAILABLE.into()))
        );
        // A plain end stays "Call ended".
        assert_eq!(
            outgoing_event(&CallEvent::Ended(end(0, 0, ""))),
            Some(OutgoingEvent::Ended)
        );
        let s = OutgoingState::Ringing.on(OutgoingEvent::Unreached(UNAVAILABLE.into()));
        assert_eq!(s.label(), "Unavailable");
        assert!(!s.is_live());
        assert_eq!(
            OutgoingState::Connected.on(OutgoingEvent::Unreached(UNAVAILABLE.into())),
            OutgoingState::Connected,
            "nothing after it connected"
        );
    }

    /// Live 2026-12-21: the media server's first re-offer (the share line's stream id) of a placed
    /// call came after the outgoing call was Connected and before the adopted call took its
    /// session, was logged `to="no call"` and dropped; the share showed a minute later. Callbacks
    /// of that session in between are held for the adopted call, in order; other sessions' are not.
    #[test]
    fn a_callback_between_connected_and_adopted_is_held_for_the_adopted_call() {
        let (e, _window) = offline();
        e.dial(PEER.into(), "Sara Example".into(), DialWith::Audio)
            .unwrap();
        e.direct().outgoing.as_mut().unwrap().session = Some("sess-1".into());
        let push = |session: &str, event: &str, body: Value| CallPush {
            id: 0,
            url: format!("https://surl/callAgent/{session}/abcd1234/call/{event}/"),
            headers: Default::default(),
            body,
        };
        let reoffer = json!({"mediaNegotiation": {
            "mediaContent": {"contentType": "application/sdp-ngc-1.0", "blob": "v=0\r\n"},
            "links": {"mediaAnswer": "https://cc.example.skype.com/ma"},
        }});
        let progress = json!({"callProgress": {"status": "ringing"}});
        assert_eq!(
            e.fake_outgoing(OutgoingEvent::Accepted),
            Some(OutgoingState::Connected)
        );
        assert_eq!(e.outgoing_call_state(), None, "the outgoing entry is gone");
        e.on_unmatched(&push("sess-1", "mediaRenegotiation", reoffer));
        e.on_unmatched(&push("sess-2", "mediaRenegotiation", json!({})));
        e.on_unmatched(&push("sess-1", "progress", progress));
        let held = e.release_handoff();
        let events: Vec<_> = held
            .iter()
            .map(|p| match classify(&p.url, &p.body) {
                NgcPush::Call { session_id, event } => (session_id, event.summary()),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(events.len(), 2, "only this call's callbacks: {events:?}");
        assert_eq!(events[0].0, "sess-1");
        assert!(events[0].1.starts_with("mediaRenegotiation"), "{events:?}");
        assert!(events[1].1.starts_with("progress"), "in order: {events:?}");
        assert!(e.release_handoff().is_empty(), "handed over once");
    }

    /// One-to-one #7: a ring answered on another of our devices closes without "Missed call".
    #[test]
    fn a_ring_answered_on_another_device_closes_quietly() {
        assert!(answered_elsewhere(&json!({"callEnd": {"code": 450}})));
        assert!(answered_elsewhere(
            &json!({"callEnd": {"code": 0, "acceptedElsewhereBy": {"id": "8:orgid:x"}}})
        ));
        assert!(!answered_elsewhere(&json!({"callEnd": {"code": 487}})));
        assert!(!answered_elsewhere(&json!({"debugContent": {"code": 450}})));

        let push = |body: Value| CallPush {
            id: 0,
            url: "https://t/NGCallManagerWin".into(),
            headers: Default::default(),
            body,
        };
        let (e, window, _) = ringing();
        e.on_unmatched(&push(json!({
            "callEnd": {"code": 450, "subCode": 0},
            "debugContent": {"callId": "fake-call"}
        })));
        assert_eq!(e.incoming_call_state(), None, "the ring closed");
        assert!(
            !window.get_banner().starts_with("Missed call"),
            "{}",
            window.get_banner()
        );
        // The caller giving up is still a missed call.
        e.fake_incoming_call(PEER, "Sara Example", false);
        e.on_unmatched(&push(json!({
            "callEnd": {"code": 487},
            "debugContent": {"callId": "fake-call"}
        })));
        assert_eq!(e.incoming_call_state(), None);
        assert_eq!(window.get_banner(), "Missed call from Sara Example");
        assert_eq!(
            IncomingState::Accepting.on(IncomingEvent::AnsweredElsewhere),
            IncomingState::AnsweredElsewhere
        );
    }

    /// Edge #7: a ring never shows a raw id.
    #[test]
    fn a_caller_is_named_never_shown_as_an_id() {
        let guid = "00000000-0000-0000-0000-000000000009";
        let mri = format!("8:orgid:{guid}");
        assert_eq!(caller_label(&mri, Some(" Sara Example ")), "Sara Example");
        assert_eq!(caller_label(&mri, None), "Unknown caller");
        assert_eq!(caller_label(&mri, Some("")), "Unknown caller");
        assert_eq!(caller_label(&mri, Some(mri.as_str())), "Unknown caller");
        assert_eq!(caller_label(&mri, Some(guid)), "Unknown caller");
        assert_eq!(caller_label("4:+15550100000", None), "+15550100000");
        assert_eq!(caller_label("28:00000000-bot", None), "A Teams app");
        assert_eq!(caller_label("8:teamsvisitor:abc", None), "Guest");
        assert_eq!(
            caller_label("8:live:someone", Some("+15550100000")),
            "+15550100000"
        );

        let (e, _window) = offline();
        assert_eq!(e.person_name(&mri), "Unknown caller", "not in the store");
        let mut inv = group_ring(GROUP);
        inv.from.mri = mri.clone();
        inv.from.display_name = Some(mri.clone());
        inv.raw = json!({});
        assert!(e.on_invitation(inv));
        assert_eq!(e.direct().incoming.as_ref().unwrap().name, "Unknown caller");
    }

    #[test]
    fn commands_parse_from_the_store() {
        assert_eq!(
            CallCmd::parse("accept-video", ""),
            Some(CallCmd::Accept { video: true })
        );
        assert_eq!(
            CallCmd::parse("accept-audio", ""),
            Some(CallCmd::Accept { video: false })
        );
        assert_eq!(CallCmd::parse("decline", ""), Some(CallCmd::Decline));
        assert_eq!(
            CallCmd::parse("dial", "19:a_b@unq.gbl.spaces"),
            Some(CallCmd::DialChat("19:a_b@unq.gbl.spaces".into()))
        );
        assert_eq!(CallCmd::parse("dial", ""), None);
        assert_eq!(
            CallCmd::parse("dial-video", "19:a_b@unq.gbl.spaces"),
            Some(CallCmd::DialVideo("19:a_b@unq.gbl.spaces".into()))
        );
        assert_eq!(CallCmd::parse("dial-video", ""), None);
        assert_eq!(
            CallCmd::parse("share-screen", "19:a_b@unq.gbl.spaces"),
            Some(CallCmd::ShareScreen("19:a_b@unq.gbl.spaces".into()))
        );
        assert_eq!(CallCmd::parse("share-screen", ""), None);
        assert_eq!(
            CallCmd::parse("dial-person", "8:orgid:x"),
            Some(CallCmd::DialPerson("8:orgid:x".into()))
        );
        assert_eq!(CallCmd::parse("test-call", ""), Some(CallCmd::TestCall));
        assert_eq!(
            CallCmd::parse("hold-accept", ""),
            Some(CallCmd::AcceptWaiting(CurrentCall::Hold))
        );
        assert_eq!(
            CallCmd::parse("end-accept", ""),
            Some(CallCmd::AcceptWaiting(CurrentCall::End))
        );
        assert_eq!(CallCmd::parse("cancel", ""), Some(CallCmd::Cancel));
        assert_eq!(CallCmd::parse("close", ""), Some(CallCmd::Close));
        assert_eq!(CallCmd::parse("video", ""), None);
    }

    /// webrtc-rs offers every line it has a track for as sending.
    const OFFER: &str = "v=0\r\n\
        m=audio 9 RTP/SAVP 111\r\na=mid:0\r\na=sendrecv\r\n\
        m=video 9 RTP/SAVP 107\r\na=mid:1\r\na=sendrecv\r\na=label:main-video\r\n\
        m=video 9 RTP/SAVP 107\r\na=mid:2\r\na=sendrecv\r\n\
        a=label:applicationsharing-video\r\n";

    fn directions(sdp: &str) -> Vec<&str> {
        sdp.lines()
            .filter(|l| ["a=sendrecv", "a=sendonly", "a=recvonly", "a=inactive"].contains(l))
            .collect()
    }

    #[test]
    fn an_audio_call_offers_the_camera_line_receive_only_and_names_audio() {
        let (offer, modalities) = dial_offer(OFFER, true, false);
        assert_eq!(
            directions(&offer),
            ["a=sendrecv", "a=recvonly", "a=recvonly"]
        );
        assert_eq!(modalities, [Modality::Audio]);
    }

    /// Live 2026-11-30: our call offered the sharing line `inactive`, the media server that took
    /// the call over re-offered it `inactive` too, and the callee's share never arrived ("Waiting
    /// for the shared screen..." for good). The first offer receives on the sharing line, as the
    /// Teams client's own line said `recvonly` until it presented.
    #[test]
    fn a_placed_call_can_receive_the_other_sides_share() {
        for video in [false, true] {
            let (offer, _) = dial_offer(OFFER, true, video);
            let share_line = offer
                .split("m=video")
                .find(|m| m.contains("a=label:applicationsharing-video"))
                .unwrap();
            assert!(share_line.contains("a=recvonly"), "{offer}");
            assert!(!offer.contains("a=inactive"), "{offer}");
        }
    }

    #[test]
    fn a_video_call_sends_on_the_camera_line_and_names_video() {
        let (offer, modalities) = dial_offer(OFFER, true, true);
        assert_eq!(
            directions(&offer),
            ["a=sendrecv", "a=sendrecv", "a=recvonly"]
        );
        // The other side rings it as a video call (`on_invitation` reads the same modalities).
        assert_eq!(modalities, [Modality::Audio, Modality::Video]);
    }

    #[test]
    fn a_video_call_without_a_camera_goes_ahead_with_audio() {
        // The camera switched off (`IRONTEAMS_CAMERA=0`): an audio call, and it says so.
        assert_eq!(DialWith::Video.or_audio(false), DialWith::Audio);
        assert_eq!(DialWith::Video.or_audio(true), DialWith::Video);
        assert_eq!(DialWith::Audio.or_audio(true), DialWith::Audio);
        assert_eq!(DialWith::Share.or_audio(false), DialWith::Share);
        assert!(AUDIO_ONLY.contains("audio only"));
        // No camera line in the media: nothing is sent and the call is audio alone.
        let audio_only = "v=0\r\nm=audio 9 RTP/SAVP 111\r\na=mid:0\r\na=sendrecv\r\n";
        let (offer, modalities) = dial_offer(audio_only, false, true);
        assert_eq!(directions(&offer), ["a=sendrecv"]);
        assert_eq!(modalities, [Modality::Audio]);
    }

    #[test]
    fn only_one_on_one_chats_are_direct() {
        assert!(is_direct_chat("19:aaa_bbb@unq.gbl.spaces"));
        assert!(!is_direct_chat("19:abc@thread.v2"));
        assert!(!is_direct_chat("48:notes"));
        assert!(!is_direct_chat("19:abc@thread.tacv2"));
    }

    /// A chat with a Teams free user is a `19:uni01_…@thread.v2` thread: it is a 1:1 chat when
    /// the sync stored it as a chat of two, and only then.
    #[test]
    fn a_stored_chat_of_two_is_direct_whatever_its_id_looks_like() {
        let chat = "19:uni01_directchattest0001@thread.v2";
        assert!(!is_direct_chat(chat), "not stored yet");
        super::super::util::note_direct_chat(chat, Some(PEER_LIVE.into()));
        assert!(is_direct_chat(chat));
        super::super::util::note_direct_chat(chat, None);
        assert!(!is_direct_chat(chat), "a group again");
    }

    const PEER_LIVE: &str = "8:live:.cid.0000000000000002";

    /// The ring carries the chat the call was placed from (the echo bot's chat first): the id
    /// is rebuilt from the two people only when no chat was given, and only for work accounts.
    #[test]
    fn a_ring_names_the_chat_it_was_placed_from() {
        let me = "8:orgid:00000000-0000-0000-0000-000000000001";
        let uni = "19:uni01_ringthreadtest0001@thread.v2";
        assert_eq!(ring_chat(None, Some(uni), me, PEER_LIVE), uni);
        assert_eq!(
            ring_chat(Some("19:echo@thread.v2"), Some(uni), me, PEER_LIVE),
            "19:echo@thread.v2"
        );
        assert_eq!(
            ring_chat(None, None, me, PEER),
            "19:00000000-0000-0000-0000-000000000001_00000000-0000-0000-0000-000000000002@unq.gbl.spaces"
        );
        assert_eq!(
            ring_chat(None, None, me, PEER_LIVE),
            "",
            "no chat to rebuild for a guest"
        );
    }

    /// Calling from a chat with a Teams free user finds the other person from what the sync
    /// stored and rings them.
    #[test]
    fn calling_a_stored_one_on_one_thread_rings_its_other_person() {
        let (e, _window) = offline();
        let chat = "19:uni01_dialchattest0001@thread.v2";
        assert!(e.dial_chat(chat, DialWith::Audio).is_err(), "unknown chat");
        super::super::util::note_direct_chat(chat, Some(PEER_LIVE.into()));
        e.dial_chat(chat, DialWith::Audio).unwrap();
        assert_eq!(e.direct().outgoing.as_ref().unwrap().mri, PEER_LIVE);
        super::super::util::note_direct_chat(chat, None);
    }

    #[test]
    fn the_ringtone_rings_twice_then_rests() {
        assert_ne!(ring_sample(RING_RATE / 10), 0, "first note");
        assert_ne!(
            ring_sample(SECOND_NOTE_AT + RING_RATE / 10),
            0,
            "second note"
        );
        assert_eq!(ring_sample(NOTE + 10), 0, "gap between the notes");
        assert_eq!(ring_sample(RING_RATE * 2), 0, "rest");
        // It starts from silence (no click) and repeats every cycle.
        assert_eq!(ring_sample(0), 0);
        assert_eq!(ring_sample(1234), ring_sample(RING_CYCLE + 1234));
        let peak = (0..RING_CYCLE).map(|n| ring_sample(n).unsigned_abs()).max();
        assert!(peak.unwrap() < 8000, "quiet enough: {peak:?}");
    }

    #[test]
    fn every_ringtone_choice_sounds_repeats_and_stays_quiet() {
        for choice in RingtoneChoice::all() {
            // The Default and a file are played by `sounds`, which tests its own.
            let Some(f) = choice.sample() else { continue };
            let peak = (0..RING_CYCLE).map(|n| f(n).unsigned_abs()).max().unwrap();
            assert!(peak > 1000, "{choice:?} is audible: {peak}");
            assert!(peak < 8000, "{choice:?} is quiet enough: {peak}");
            assert_eq!(f(0), 0, "{choice:?} starts from silence");
            assert_eq!(
                f(RING_RATE / 10),
                f(RING_CYCLE + RING_RATE / 10),
                "{choice:?} repeats"
            );
            assert_eq!(f(RING_RATE * 2), 0, "{choice:?} rests");
            assert_eq!(RingtoneChoice::from_slug(choice.slug()), Some(choice));
        }
        // The pulse beeps three times, not four.
        assert_ne!(
            pulse_sample(PULSE_GAP * 2 + PULSE_BEEP / 2),
            0,
            "third beep"
        );
        assert_eq!(pulse_sample(PULSE_GAP * 3 + PULSE_BEEP / 2), 0, "no fourth");
    }

    #[test]
    fn tests_never_ring() {
        assert!(Ringtone::start(RingtoneChoice::default(), None).is_none());
        assert!(Ringtone::start(RingtoneChoice::Chime, None).is_none());
        assert!(Ringtone::start(RingtoneChoice::Custom, Some("/x.wav")).is_none());
        assert!(Ringtone::waiting().is_none());
    }

    #[test]
    fn the_waiting_beep_is_two_short_quiet_beeps_then_a_long_rest() {
        assert_ne!(waiting_sample(BEEP / 2 + 7), 0, "first beep");
        assert_ne!(
            waiting_sample(SECOND_BEEP_AT + BEEP / 2 + 7),
            0,
            "second beep"
        );
        assert_eq!(waiting_sample(BEEP + 10), 0, "gap");
        assert_eq!(waiting_sample(RING_RATE), 0, "rest");
        assert_eq!(waiting_sample(0), 0, "starts from silence");
        assert_eq!(waiting_sample(77), waiting_sample(WAIT_CYCLE + 77));
        let peak = (0..WAIT_CYCLE)
            .map(|n| waiting_sample(n).unsigned_abs())
            .max();
        let ring = (0..RING_CYCLE).map(|n| ring_sample(n).unsigned_abs()).max();
        assert!(
            peak < ring,
            "quieter than the ringtone: {peak:?} < {ring:?}"
        );
        // Under a second of sound in every four.
        let loud = (0..WAIT_CYCLE).filter(|n| waiting_sample(*n) != 0).count() as u64;
        assert!(loud < RING_RATE / 2, "{loud}");
    }
}
