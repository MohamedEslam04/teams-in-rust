use super::*;

/// The call's state, without the network: every transition is here, so it is unit tested.
#[derive(Debug, Clone, Default)]
pub struct CallModel {
    pub phase: Phase,
    pub kind: CallKind,
    pub target: Option<JoinTarget>,
    pub chat_id: String,
    /// The 1:1 chat a call came from before it became a group chat's call (`escalate.rs`), or
    /// empty: that chat's header no longer offers the call.
    pub former_chat: String,
    pub my_name: String,
    /// The pre-join microphone choice.
    pub mic_on: bool,
    /// The call plays no sound here ("Add this device": we are in the call on another device
    /// too, so two speakers in one room would echo). "Turn on sound" brings it back.
    pub sound_off: bool,
    pub muted: bool,
    /// A voice message or a dictation muted the call ([`CallModel::mute_for_recording`]): its end
    /// unmutes it, unless the user changed the mute since.
    pub muted_for_recording: bool,
    /// Push to talk holds the mic open right now ([`CallModel::push_to_talk`]).
    pub push_to_talk: bool,
    pub hand: bool,
    /// The driver can share a screen in this call (it negotiated a sharing line).
    pub can_share: bool,
    pub sharing: bool,
    /// "Include computer sound": mixed into what we send while we share (Linux).
    pub computer_sound: bool,
    /// The chat header's "Share screen": share (the picker opens) as soon as the call can.
    pub share_when_ready: bool,
    /// The driver can send our camera in this call (it negotiated a main-video line).
    pub can_camera: bool,
    pub camera: bool,
    /// The pre-join camera choice.
    pub prejoin_camera: bool,
    /// The Video effects panel's or the camera menu's self-preview is wanted: our camera is shown
    /// to us only, not sent (on the pre-join screen, or in a call while the camera is off).
    pub video_preview: bool,
    /// Who else shares a screen now, or empty.
    pub presenter: String,
    /// Remote control: "" | requested | incoming | controlling | controlled.
    pub control_mode: String,
    /// The other person of remote control.
    pub control_name: String,
    /// The call has no way to carry remote control (a 1:1 call without a data channel): the
    /// control choices are hidden ([`Event::ControlChannel`]). Not known to be missing until told.
    pub no_control_channel: bool,
    pub recording: bool,
    pub transcribing: bool,
    /// The meeting is locked: nobody new can join ([`Event::Locked`]).
    pub locked: bool,
    /// Breakout rooms: the room we are in, a move under way ([`Event::Breakout`]).
    pub breakout: breakout::Rooms,
    /// Live captions are on (asked for, and not refused).
    pub captions: bool,
    /// The latest captions, oldest first.
    pub caption_lines: Vec<Caption>,
    /// The captions' language choice (`caption_language.rs`), kept across calls.
    pub caption_prefs: caption_language::CaptionPrefs,
    /// The pre-join mic and camera switches as last left (`prejoin_prefs.rs`), kept across calls.
    pub prejoin_prefs: prejoin_prefs::PrejoinPrefs,
    /// The meeting's spoken language as the recorder bot says ([`Event::CaptionLanguage`]).
    pub meeting_language: String,
    /// We asked to start the transcription: we may change the spoken language while it runs.
    pub started_transcription: bool,
    pub notice: String,
    pub roster: Vec<Person>,
    pub error: String,
    pub ended: String,
    pub connected_at: Option<Instant>,
    /// How long the meeting had run when we joined it ([`head_start`]); the header's timer counts
    /// it too, so it shows the meeting's own time, the same for everyone.
    pub head_start: Duration,
    /// How long the call was connected, once it ended.
    pub duration: Option<Duration>,
    pub devices: Devices,
    /// On hold (by us).
    pub held: bool,
    /// The people search's results, for the latest query ([`Self::find_seq`]).
    pub found: Vec<Found>,
    pub find_seq: u64,
    /// A short status under the invite box ("Calling Ada…").
    pub invite_status: String,
    /// Who the invite box is ringing, and since when: the status goes when they join, when the
    /// add fails, or after `INVITE_RINGS` (60 s, model_state.rs).
    pub inviting: Option<(String, std::time::Instant)>,
    /// Who the meeting's calendar event invited and who its chat holds (the People panel).
    pub meeting_people: MeetingPeople,
    /// The text in the People panel's search box, which its sections filter by.
    pub people_filter: String,
    /// The reactions floating over the stage, oldest first.
    pub reactions: Vec<Floating>,
    /// The last [`Floating::id`] handed out.
    pub(super) reaction_seq: u64,
    /// When we last sent a reaction ([`REACTION_EVERY`]).
    pub(super) reacted_at: Option<Instant>,
}

pub const ALREADY_IN_CALL: &str = "You're already in a call. Leave it before joining another.";
pub const YOU_LEFT_MEETING: &str = "You left the meeting.";
#[cfg(any(test, feature = "calls"))]
pub const YOU_LEFT_CALL: &str = "You left the call.";

impl CallModel {
    /// The name the "On hold" bar shows for this call.
    pub(super) fn held_title(&self) -> String {
        match self.kind.title() {
            "" => "Call".into(),
            t => t.to_owned(),
        }
    }
}

pub(super) fn replace<T: PartialEq>(slot: &mut T, v: T) -> bool {
    if *slot == v {
        return false;
    }
    *slot = v;
    true
}

/// Whether a conversation update says the meeting is recorded. UNVERIFIED: no capture shows the
/// field yet, so this reads the likely shapes (`recordingStatus`/`recordingState` set to
/// `Started`/`Active`/`Recording` or `Stopped`/`None`, a boolean `isRecording`) anywhere in the
/// body. `None` when the body says nothing about recording.
#[cfg(any(test, feature = "calls"))]
pub fn recording_state(body: &Value) -> Option<bool> {
    match body {
        Value::Object(m) => {
            for (k, v) in m {
                let key = k.to_ascii_lowercase();
                if key == "isrecording"
                    && let Some(b) = v.as_bool()
                {
                    return Some(b);
                }
                if (key == "recordingstatus" || key == "recordingstate")
                    && let Some(s) = v.as_str()
                {
                    return match s.to_ascii_lowercase().as_str() {
                        "started" | "active" | "recording" | "inprogress" => Some(true),
                        "stopped" | "none" | "ended" | "notstarted" => Some(false),
                        _ => None,
                    };
                }
            }
            m.values().find_map(recording_state)
        }
        Value::Array(a) => a.iter().find_map(recording_state),
        _ => None,
    }
}

/// A meeting running longer than this is taken for a start that never got its end, and the timer
/// counts from the join instead.
const LONGEST_HEAD_START: Duration = Duration::from_secs(24 * 3600);

/// How long a meeting had run when we joined it: from the server's start time (unix ms, `None`
/// when the server gave none) to `joined_ms`. The join time wins when the server's start is
/// missing, not before it (clock skew), or too old to be this meeting's.
pub fn head_start(server_start_ms: Option<i64>, joined_ms: i64) -> Duration {
    let ran = server_start_ms
        .and_then(|s| u64::try_from(joined_ms.checked_sub(s)?).ok())
        .map(Duration::from_millis);
    ran.filter(|d| *d <= LONGEST_HEAD_START)
        .unwrap_or(Duration::ZERO)
}

/// Now, in unix ms (the server's message times are on this scale).
pub(super) fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

/// A conversation that is a meeting's chat (the header's Join button shows on it).
pub fn is_meeting_chat(id: &str) -> bool {
    id.starts_with("19:meeting_")
}
