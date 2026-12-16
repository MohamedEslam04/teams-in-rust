use super::*;

pub const RECORDING_NOTICE: &str =
    "Recording has started. By attending this meeting, you consent to being included.";
pub const TRANSCRIPTION_NOTICE: &str =
    "Transcription has started. By attending this meeting, you consent to being included.";
/// What a meeting says while nobody else is in it (it goes on: a meeting never ends by itself).
pub const ALONE_NOTICE: &str = "You're the only one here.";
/// What the call says while part of our shared picture shows black to the others.
pub const SHARE_HIDDEN_NOTICE: &str =
    "Part of your screen can't be shared, such as protected video.";

/// What a driver reports.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Connecting,
    Lobby,
    Connected,
    #[cfg(any(test, feature = "calls"))]
    Reconnecting,
    Roster(Vec<Person>),
    /// The meeting is (not) being recorded.
    Recording(bool),
    /// The meeting is (not) being transcribed.
    Transcribing(bool),
    /// Our live captions are on or off (off: the service refused them, or they stopped).
    Captions(bool),
    /// A live caption.
    Caption(Caption),
    /// The meeting's spoken language, as the recorder bot runs it (a BCP 47 code, lowercase).
    CaptionLanguage(String),
    /// Our hand (raised elsewhere, or lowered by an organizer).
    #[cfg(any(test, feature = "calls"))]
    Hand(bool),
    /// The meeting is locked (nobody new can join) or not: after our Lock or Unlock, or as a
    /// conversation update says.
    Locked(bool),
    /// Someone's live reaction (a wire name of [`REACTIONS`]).
    #[cfg(any(test, feature = "calls"))]
    Reaction {
        mri: String,
        name: &'static str,
    },
    /// Whether the call is on hold (a hold or resume that failed puts it back).
    #[cfg(any(test, feature = "calls"))]
    Held(bool),
    /// Whether the call can share a screen now, and whether we are sharing.
    #[cfg(any(test, feature = "calls"))]
    Share {
        available: bool,
        sharing: bool,
    },
    /// Whether the call can send our camera now, and whether it is on.
    #[cfg(any(test, feature = "calls"))]
    Camera {
        available: bool,
        on: bool,
    },
    /// Who else shares a screen now (their name), or nobody (empty).
    #[cfg(any(test, feature = "calls"))]
    Presenter(String),
    /// Remote control of a shared screen: `mode` is "" | requested | incoming | controlling |
    /// controlled, `name` the other person.
    #[cfg(any(test, feature = "calls"))]
    Control {
        mode: &'static str,
        name: String,
    },
    /// Whether the call has a way to carry remote control ([`remote_control::channel_available`]):
    /// without one the "Request control" and "Give control" choices are hidden, not shown dead.
    #[cfg(any(test, feature = "calls"))]
    ControlChannel(bool),
    /// A calm note on the call (the blue bar; dismissable): something the call did for the user.
    #[cfg(any(test, feature = "calls"))]
    Notice(String),
    /// Part of our shared picture shows black to the others (protected video), or no longer
    /// does: [`SHARE_HIDDEN_NOTICE`] is shown, or taken back if it still shows.
    #[cfg(any(test, feature = "calls"))]
    ShareHidden(bool),
    /// Breakout rooms: the room we are in, a move under way, a room we may join
    /// ([`breakout::RoomNews`]).
    Breakout(breakout::RoomNews),
    /// Something went wrong; the call may go on.
    Error(String),
    /// The call is over, and why.
    Ended(String),
}

/// What the UI asks of a running call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    Mute(bool),
    RaiseHand,
    LowerHand,
    /// Send a live reaction (a wire name of [`REACTIONS`]).
    React(&'static str),
    /// Switch the microphone and speaker (device ids; `None` is the system default).
    Devices {
        mic: Option<String>,
        speaker: Option<String>,
    },
    /// Start (the desktop's ScreenCast picker opens, `Some` with what the Share picker chose) or
    /// stop (`None`) sharing the screen.
    Share(Option<ShareOptions>),
    /// Live captions on or off.
    Captions(bool),
    /// The meeting's spoken language for the captions (a `caption_language::SPOKEN` code, empty
    /// for the service's default). `apply`: the user picked it, so it goes to the bot now if it
    /// listens; otherwise it only goes with the bot's invitation.
    CaptionLanguage {
        code: String,
        apply: bool,
    },
    /// Our captions translated to this language (a `caption_language::TRANSLATIONS` code), or
    /// not translated.
    CaptionTranslation(Option<String>),
    /// Start or stop recording the meeting.
    Recording(bool),
    /// Start or stop transcribing the meeting.
    Transcription(bool),
    /// Put the call on hold (`true`) or resume it.
    Hold(bool),
    /// The call window's Keypad: send these keys as keypad tones (`0`-`9`, `*`, `#`, `A`-`D`;
    /// RFC 4733 telephone-events, `calling::media::dtmf`), for a phone menu.
    Dtmf(String),
    /// Play no sound (`true`) or play it again ([`CallModel::sound_off`]).
    Sound(bool),
    /// Ring a person into the call (an MRI and their name). `thread`: the group chat the call
    /// belongs to (`addParticipantAndModality` with `groupChat`), or `None` for a plain add.
    AddPerson {
        mri: String,
        name: String,
        thread: Option<String>,
    },
    /// "Transfer now": hand the call over to a person and drop out.
    Transfer {
        mri: String,
        name: String,
    },
    /// Let a person in from the lobby (an MRI and their name).
    Admit {
        mri: String,
        name: String,
    },
    /// Let everyone in the lobby in.
    AdmitAll,
    /// An organizer or presenter control ([`Moderate`]).
    Moderate(Moderate),
    /// Turn the camera on (the Camera portal may ask) or off.
    Camera(bool),
    /// Remote control of a shared screen (on by default; `IRONTEAMS_REMOTE_CONTROL=0` turns it off).
    Remote(ControlAction),
    /// Who the window shows and how large ([`CallCmd::VideoView`]): the meeting's camera
    /// subscriptions follow it.
    VideoView(Vec<(String, view_plan::TileRole)>),
    /// Which unsubscribed video lines some surface shows ([`CallCmd::VideoSeen`]): a line nobody
    /// sees is decoded but not drawn.
    VideoSeen(view_plan::Seen),
    /// "Join room": move into the open breakout room we are assigned to.
    JoinRoom,
    /// "Return to main meeting" from a breakout room.
    ReturnToMain,
    Leave,
}

/// What the call window asks of remote control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlAction {
    /// "Request control" of the screen someone else shares.
    Request,
    /// Give control back, or withdraw our request.
    Release,
    /// "Give control › <person>" of the screen we share.
    Give { mri: String, name: String },
    /// Allow (`true`) or deny a viewer's request.
    Answer(bool),
    /// "Take back control".
    TakeBack,
    /// A key pressed in our window while someone controls our screen (Slint's key text).
    LocalKey(String),
    /// Our input on the presenter's picture while we control it.
    Input(ControlInput),
}

/// The controller's input on the shared picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlInput {
    /// The pointer at a point of the picture, in ten-thousandths of its width and height.
    Move { x: u16, y: u16 },
    /// A button (Slint's numbering: 1 left, 2 right, 3 middle) pressed or released.
    Button { button: u8, pressed: bool },
    /// Scrolling, in pixels (positive: right, down).
    Scroll { dx: i32, dy: i32 },
    /// A key as Slint names it.
    Key { text: String, pressed: bool },
}

impl ControlInput {
    /// `CallStore.command("control-input", ...)`: `move <x> <y>` (0..1), `down <button>`,
    /// `up <button>`, `scroll <dx> <dy>`, `key-down <text>`, `key-up <text>`.
    pub fn parse(arg: &str) -> Option<ControlInput> {
        let (kind, rest) = arg.split_once(' ').unwrap_or((arg, ""));
        let two = || {
            let (a, b) = rest.split_once(' ')?;
            Some((a.trim().parse::<f32>().ok()?, b.trim().parse::<f32>().ok()?))
        };
        let unit = |v: f32| (v.clamp(0.0, 1.0) * 10_000.0).round() as u16;
        Some(match kind {
            "move" => {
                let (x, y) = two().filter(|(x, y)| x.is_finite() && y.is_finite())?;
                ControlInput::Move {
                    x: unit(x),
                    y: unit(y),
                }
            }
            "down" | "up" => ControlInput::Button {
                button: rest.trim().parse().ok()?,
                pressed: kind == "down",
            },
            "scroll" => {
                let (dx, dy) = two().filter(|(x, y)| x.is_finite() && y.is_finite())?;
                ControlInput::Scroll {
                    dx: dx.round() as i32,
                    dy: dy.round() as i32,
                }
            }
            "key-down" | "key-up" if !rest.is_empty() => ControlInput::Key {
                text: rest.to_owned(),
                pressed: kind == "key-down",
            },
            _ => return None,
        })
    }
}

/// Whether calls offer remote control. On by default, so nobody has to set anything: the
/// presenter always sees an Allow / Deny prompt and the desktop's own input consent first.
/// `IRONTEAMS_REMOTE_CONTROL=0` (or `false`, `no`, `off`) is the kill switch. The wire format is
/// still a guess (`docs/protocol-calls.md`, Remote control) until a capture confirms it.
pub fn remote_control_wanted() -> bool {
    remote_control_wanted_by(compat::var_os("IRONTEAMS_REMOTE_CONTROL").as_deref())
}

pub(super) fn remote_control_wanted_by(v: Option<&std::ffi::OsStr>) -> bool {
    let Some(v) = v.and_then(std::ffi::OsStr::to_str) else {
        return true;
    };
    !["0", "false", "no", "off"]
        .iter()
        .any(|off| v.trim().eq_ignore_ascii_case(off))
}

/// A person the call window's people search found (the invite box, the transfer dialog).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    pub mri: String,
    pub name: String,
    /// Job title or email.
    pub subtitle: String,
}

/// Which picture a driver draws: our camera in our tile, the other side's video in theirs, a
/// shared screen on the stage, or one meeting gallery slot (in the tile of whom it shows).
#[cfg(feature = "calls")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoSlot {
    SelfView,
    /// Our camera on the pre-join screen.
    Preview,
    Remote,
    Content,
    Gallery(usize),
}

/// What to join.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinTarget {
    /// A Teams join link (calendar event, join banner).
    Link(String),
    /// A meeting ID and passcode ("Join with an ID").
    Code { id: String, passcode: String },
    /// A meeting chat (`19:meeting_...@thread.v2`); the live driver looks its meeting up.
    Chat(String),
}

impl JoinTarget {
    /// Short, id-free text for logs and the fake's record.
    pub fn describe(&self) -> String {
        match self {
            JoinTarget::Link(_) => "link".into(),
            JoinTarget::Code { .. } => "code".into(),
            JoinTarget::Chat(id) => format!("chat:{id}"),
        }
    }
}
