//! The live call driver (feature `calls`): IronTeams's native calling engine behind the call window.
//!
//! A port of `ironteams-cli call join` (`crates/ironteams-cli/src/call.rs`), which was verified live:
//! discover, TURN, the calling trouter, a media session and the join; the lobby, whose admit
//! re-offer restarts ICE and is answered on a fresh media session (the sender follows a watch so
//! the audio pipeline survives the swap); keepAlive, the roster, the controls and leave.
//!
//! [`Hub`] owns the one calling trouter of the app (per endpoint id). It starts at sign-in, so
//! incoming call invitations always arrive, and routes every push: each live call's callbacks to
//! it (a call on hold keeps getting its own), invitations and every other push to the ringing
//! flows' subscriptions.
//!
//! Audio is the microphone through echo cancellation (AEC3, noise suppression, AGC2), fed by
//! what the speaker plays, as `call join --mic --speaker` runs it (`IRONTEAMS_NO_AEC=1` turns it off,
//! like `--no-aec`). `IRONTEAMS_CALL_DUMP=<dir>` writes every raw calling push there.

use super::answer_wait::{self, AnswerWait};
use super::bots::Bots;
use super::camera::{self, Camera, CameraMsg};
use super::ending::{self, Ending};
use super::fallback;
use super::reconnect::{self, Reconnect};
use super::remote_control::{self, Ctx, RemoteControl, Step};
use super::remote_video::{self, RemoteVideo};
use super::share::{self, Sending, SessionNews, Share, ShareMsg};
use super::{
    CallDriver, CallHandle, Caption, Control, ControlAction, Device, Devices, Event, EventSink,
    JoinOptions, JoinTarget, Link, Moderate, Person, Phase, REMOVE_FAILED, ShareOptions,
    live_phase, reaction_named, recording_state,
};
use crate::backend::outsider::{Standing, classify as classify_outsider};
use anyhow::Context;
use calling::audio::{
    AudioProcessor, Capture, OPUS_SILENCE, Playback, ProcessingOptions, echo_cancelled,
    spawn_capture_encoder, spawn_decoder_playback,
};
use calling::captions::{CAPTIONS_DATA_ID, DataMessage, Depacketizer, parse_caption_message};
use calling::invitation::{CallEvent, NgcPush, classify};
use calling::media::{AudioSender, MediaEvents, MediaOptions, MediaSession, MediaState};
use calling::ngc_trouter::{CallPush, NgcEvent, NgcTrouter};
use calling::remote_control::{
    CONTROL_DATA_ID, ControlMessage, NgcControlChannel, decode, parse_session_message,
};
use calling::signaling::bodies::declared_video_mids;
use calling::signaling::call_ops::{
    TransferOutcome, hold_offer, keep_media_running, parse_transfer_completion,
};
use calling::signaling::content_sharing::{SESSION_UPDATE, is_session_event};
use calling::signaling::controls::{Reaction, parse_reactions};
use calling::signaling::echo::EchoWatch;
use calling::signaling::meeting::{
    JoinVia, MeetingTarget, chat_call_target, meeting_from_csa_chat, meeting_from_join_url,
};
use calling::signaling::organizer::meeting_locked;
use calling::signaling::roster::{Presence, roster_snapshot};
use calling::signaling::{CallSession, Controls, NgcClient, Roster};
use calling::video::remote_input::InputInjector;
use calling::{CallInvitation, Links, Modality, OpusPacket, SdpBlob};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use teams_proto::Client;
use teams_proto::meeting_options::MeetingRef;
use teams_proto::mt::Profile;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

mod hub;
pub use hub::*;
mod dump;
pub(crate) use dump::*;
mod driver;
pub use driver::*;
mod join;
pub use join::*;
mod audio;
use audio::*;
mod breakout;
mod talk;
use talk::*;
mod controls;
mod lifecycle;
mod moderate;
mod renegotiate;
mod reoffers;
use reoffers::*;
mod run;

const CSA_ME: &str = "https://teams.microsoft.com/api/csa/api/v1/teams/users/me?isPrefetch=false&enableMembershipSummary=true";
const MODALITIES: [Modality; 1] = [Modality::Audio];
/// Incoming packets waiting for the decoder: about five seconds.
const PLAY_QUEUE: usize = 256;

/// One change a re-offer of ours carries (one re-offer may carry several: [`Sent::changes`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reoffer {
    /// Hold (`true`) or resume.
    Hold(bool),
    /// Camera on or off (1:1).
    Camera(bool),
    /// Share started or stopped (1:1).
    Share(bool),
}

impl Reoffer {
    /// What the UI hears when the other side refused it: the control back as it was, and why.
    pub(crate) fn refused(self) -> Vec<Event> {
        match self {
            Reoffer::Hold(on) => vec![
                Event::Held(!on),
                Event::Error(if on {
                    "Couldn't put the call on hold.".into()
                } else {
                    "Couldn't resume the call.".into()
                }),
            ],
            Reoffer::Camera(true) => vec![Event::Error(
                "Others can't see your video: the call refused it.".into(),
            )],
            Reoffer::Share(true) => vec![Event::Error(
                "Others can't see your screen: the call refused the share.".into(),
            )],
            Reoffer::Camera(false) | Reoffer::Share(false) => Vec::new(),
        }
    }
}

/// Which re-offer of ours a `call/rejection` refuses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Refused<T> {
    /// One their offer (or a media restart) left behind: nothing is put back (our answer to
    /// theirs already said what we send).
    Superseded(T),
    /// The one pending on the current session: put back as it was ([`Reoffer::refused`]).
    Pending(T),
}

/// The other side's offer (a media restart, or glare) while our re-offer is pending: theirs wins,
/// and the answer or rejection to ours may still come.
pub(crate) fn supersede<T>(pending: &mut Option<T>, superseded: &mut Option<T>) {
    if let Some(r) = pending.take() {
        *superseded = Some(r);
    }
}

/// Whether the service ended a call over the answer we gave: a native caller refused it (406/4122
/// `FinalAnswerError`, live 2026-11-25 and 2026-11-30), or the service could not read it (410/301000
/// `SdpParsingFailure`, a meeting participant's call answered live 2026-12-03, or another `Sdp…`
/// phrase). Such an end logs the offer and our answer, secrets redacted.
pub(crate) fn answer_refused(code: i64, sub_code: i64, phrase: &str) -> bool {
    matches!((code, sub_code), (406, 4122) | (410, 301000)) || phrase.starts_with("Sdp")
}

/// What a `call/rejection` refuses: the re-offer their offer superseded first (it went out
/// earlier), else the pending one. `None`: no re-offer of ours is out, the rejection is the call's.
pub(crate) fn refused_reoffer<T>(
    superseded: &mut Option<T>,
    pending: &mut Option<T>,
) -> Option<Refused<T>> {
    superseded
        .take()
        .map(Refused::Superseded)
        .or_else(|| pending.take().map(Refused::Pending))
}

/// Our answer to the other side's 1:1 offer as the wire carries it: what each video line sends
/// ([`calling::media::sdp::direct_answer`]), and, while we hold the call, every line `inactive`.
pub(crate) fn direct_reanswer(
    answer: &str,
    offer: &str,
    camera_on: bool,
    sharing: bool,
    held: bool,
) -> String {
    let ans = calling::media::sdp::direct_answer(answer, offer, camera_on, sharing);
    if held { hold_offer(&ans) } else { ans }
}

/// A media session answering the other side's restart offer while the current one keeps the
/// call's audio: it takes over once connected (ICE and DTLS), and is dropped if it fails, as
/// rusty-teams keeps its old peer until the new one is up.
struct NextMedia {
    media: MediaSession,
    events: MediaEvents,
    /// The latest offer it answered (its lines' stream ids, read when it takes over).
    offer: String,
    /// The new leg's links (the offer's and those our answer got back), the call's once it takes
    /// over.
    links: Links,
    since: Instant,
}

/// The next state of the session waiting to take over; never resolves without one.
async fn next_state(next: &mut Option<NextMedia>) -> Option<MediaState> {
    match next {
        Some(n) => n.events.state.recv().await,
        None => std::future::pending().await,
    }
}

/// The media of a multi-party call's ring answered as a meeting participant
/// ([`calling::incoming::AnswerAs::Participant`]): a meeting join's lines (the gallery, camera,
/// sharing and data lines), so the answer to the media server's offer keeps them as a meeting's
/// media restart keeps them ([`restart_options`]): with the ring's `offer`, no more gallery slots
/// than it has `main-video` lines beyond the camera's (a spare slot would take the sharing line).
/// A ring whose offer comes with the attach answer gets the join's slots.
pub fn participant_media_options(offer: Option<&str>) -> MediaOptions {
    match offer {
        Some(offer) => restart_options(true, true, offer),
        None => media_options(true, true),
    }
}

/// What the ended screen of a group call says when the media servers refused our declared video
/// lines: the call cannot be rejoined from here (no join is known for a group chat's call), and
/// the next group call is answered with audio.
pub const GROUP_VIDEO_REFUSED: &str = "The call didn't accept video from IronTeams and ended. Join it again from the chat; calls answered from now on use audio only.";

/// What the call says when `presenter` shares but this call has no open sharing line to show it.
pub(crate) fn share_unavailable_text(presenter: &str) -> String {
    format!(
        "{presenter} is presenting, but this call isn't sending the shared screen to IronTeams. Open the call in Teams on the web to see it."
    )
}

/// A multi-party call's ring answered as a meeting participant: the call runs as a meeting's
/// does (gallery and sharing subscriptions, camera and share through `UpdateMediaDescriptions`,
/// the roster), not as a 1:1 call's.
#[derive(Debug, Clone, Default)]
pub struct Participating {
    /// The group chat the call belongs to, when the ring named it.
    pub thread: Option<String>,
    /// The video lines our acceptance declared (empty after an audio acceptance).
    pub declared: Vec<String>,
    /// The media server's offer we answered: its lines' stream ids.
    pub offer: Option<String>,
    /// Who was already in the call when we answered: the roster snapshot of the attach answer
    /// (`calling::incoming::Answered::roster`). The roster updates only name who changes.
    pub roster: Option<serde_json::Value>,
    /// The ring was for a 1:1 chat's call ([`rings_for_one_on_one_chat`]): it ends when the other
    /// person leaves, as a 1:1 call does, instead of keeping us alone in it.
    pub one_on_one: bool,
}

/// A multi-party ring (`isMultiParty`) whose chat is a 1:1 chat (`19:<a>_<b>@unq.gbl.spaces`): a
/// 1:1 chat's call run on a media server, which stays up with only us in it once the other
/// person hangs up (live 2026-12-14 13:40).
pub fn rings_for_one_on_one_chat(inv: &CallInvitation) -> bool {
    ["/groupChat/threadId", "/groupContext/threadId"]
        .iter()
        .find_map(|p| inv.raw.pointer(p).and_then(serde_json::Value::as_str))
        .is_some_and(|t| t.starts_with("19:") && t.ends_with("@unq.gbl.spaces"))
}

/// How [`Call::run`] ended, for the join loop ([`run_meeting`]).
pub(super) enum Outcome {
    /// Over: we left, or the ended screen shows why the call ended.
    Over,
    /// The service ended the call refusing our video lines: the meeting is joined again audio
    /// only ([`fallback`]).
    VideoRefused,
    /// A meeting that dropped and may get back in by joining again ([`ending`]). Nothing is shown
    /// yet: the join loop rejoins with `opts` (the mic, devices, sound and camera as the call had
    /// them), on hold again when `held`, or shows the end.
    Dropped {
        ending: Ending,
        opts: JoinOptions,
        held: bool,
    },
    /// A breakout move: this call was left (or its room closed), and the join loop joins the
    /// room or the main meeting next with `opts` ([`breakout`]).
    Moved { go: breakout::Go, opts: JoinOptions },
    /// A meeting join whose media answer never came ([`answer_wait`]): this leg was left, and
    /// the join loop joins once more with `opts`, on hold again when `held`, or shows the end.
    NoAnswer {
        why: answer_wait::Why,
        opts: JoinOptions,
        held: bool,
    },
}

/// One joined call.
struct Call {
    hub: Arc<Hub>,
    ngc: NgcClient,
    s: CallSession,
    links: Links,
    controller: String,
    media: MediaSession,
    answered: bool,
    roster: Roster,
    controls: Controls,
    meeting: bool,
    /// The call offered video lines (false: the audio-only rejoin after the media servers
    /// refused them).
    video_lines: bool,
    /// The video mids a meeting's join declared (`mediaDescriptions`): the only lines it may
    /// switch with `UpdateMediaDescriptions`. None in a 1:1 call, with `IRONTEAMS_MEETING_VIDEO_DESCRIBE=0`
    /// and in the audio-only rejoin after the media servers refused the lines.
    declared: Vec<String>,
    keep_alive: Option<JoinHandle<()>>,
    link: Link,
    share: Share,
    /// Captions, recording and transcription (the recorder bot).
    bots: Bots,
    /// Our re-offers (hold, resume, camera, share): one out at a time, and what the other side
    /// was last told ([`Reoffers`]).
    reoffers: Reoffers,
    /// The NGC version (`application/sdp-ngc-*`) the call's session negotiated: every re-offer
    /// of ours carries it ([`Call::post_reoffer`]). An answered ring takes the caller's offer's
    /// (`sdp-ngc-0.5` from a native client); a join or a call we placed is `sdp-ngc-1.0`.
    content_type: String,
    /// The session answering a media restart, until it connects or fails ([`NextMedia`]).
    next: Option<NextMedia>,
    /// Who we are transferring the call to, until `call/transferCompletion`.
    transferring: Option<String>,
    camera: Camera,
    /// Other people's video: the 1:1 camera, a shared screen, the meeting gallery.
    video: RemoteVideo,
    /// Remote control of a shared screen (on by default; `IRONTEAMS_REMOTE_CONTROL=0` turns it off).
    control: RemoteControl,
    /// Whether Teams' echo bot was in the call and left: a test call ends then
    /// ([`TEST_CALL_OVER`]).
    echo: EchoWatch,
    /// The meeting's options page (`AttendeeRestrictions` for "Don't allow attendees to
    /// unmute"), when the join named its tenant, organizer and thread.
    meeting_ref: Option<MeetingRef>,
    /// Whether the join's answer said the meeting is locked (`meetingCapability.lockMeeting`),
    /// told to the window once the call runs. UNVERIFIED that the answer carries it.
    join_locked: Option<bool>,
    /// Breakout rooms: our room, the way back, a move counting down ([`breakout::Rooms`]).
    rooms: breakout::Rooms,
    /// A meeting join still waiting for its media answer ([`answer_wait`]).
    answer_wait: AnswerWait,
    /// An answered ring handed over by the ringing flows ([`adopt`]), not a join: it restarts
    /// ICE when its media goes away ([`Reconnect::for_call`]), and a group call that stays lost
    /// is joined again through its chat ([`rejoin_target`]).
    adopted: bool,
    /// A 1:1 chat's call answered as a meeting participant ([`Participating::one_on_one`]): it
    /// ends once the other person left ([`ending::other_left`]).
    one_on_one: bool,
    /// The call can be joined again (a meeting we joined, a group call with its chat): a calling
    /// trouter that moved to a new address during it rejoins it, else restarts ICE
    /// ([`answer_wait::moved_while_connected`]).
    rejoinable: bool,
}

/// The ended screen of a test call once the echo bot hung up, as Teams ends it.
pub(crate) const TEST_CALL_OVER: &str = "The test call ended.";

#[cfg(test)]
mod tests;
