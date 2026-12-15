use super::*;

/// What the call window sends as `CallStore.command(name, argument)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallCmd {
    /// The meeting chat header's Join: the pre-join screen for that chat's meeting.
    JoinChat(String),
    /// The live-call strip's Join in a chat or channel header (`ongoing_call`).
    JoinOngoing(String),
    JoinNow,
    /// Pre-join "Add this device": join with the mic and the sound off (we are in the call on
    /// another device too).
    JoinDevice,
    Cancel,
    /// The pre-join microphone switch.
    PrejoinMic(bool),
    /// The pre-join audio choice: Computer audio (`true`) or Don't use audio.
    PrejoinAudio(bool),
    Mic(usize),
    Speaker(usize),
    ToggleMute,
    /// Push to talk: Ctrl+Space pressed (`true`) or released, while the setting is on.
    PushToTalk(bool),
    /// The call window's "Turn on sound" / "Turn off sound".
    ToggleSound,
    ToggleHand,
    /// The React menu: send a live reaction (a wire name of [`REACTIONS`]).
    React(&'static str),
    /// Hold / Resume.
    ToggleHold,
    /// The Keypad: keys pressed (see [`is_keypad`]), sent as keypad tones.
    Dtmf(String),
    /// The Transfer dialog opened (it holds the call).
    TransferOpen,
    /// Search people for the invite box or the transfer dialog.
    Find(String),
    /// The invite box picked a person (an MRI from the search).
    Invite(String),
    /// "Transfer now" to a person from the search.
    Transfer(String),
    /// A click on a person's tile or a People panel row: their profile card opens over the call
    /// (an MRI).
    PersonCard(String),
    /// Share / Stop sharing; the options are what the Share picker chose (used when it starts).
    ToggleShare(ShareOptions),
    ToggleCamera,
    /// The pre-join camera switch.
    PrejoinCamera(bool),
    Leave,
    /// Close the call-ended screen.
    Close,
    /// Send feedback on the call-ended screen's quality survey; it closes the screen too.
    Feedback(Feedback),
    Rejoin,
    DismissError,
    /// More › Language and speech › Show live captions.
    Captions(bool),
    /// More › Language and speech › Spoken language (a `caption_language::SPOKEN` code).
    CaptionLanguage(&'static str),
    /// More › Language and speech › Translate captions to (`None`: don't translate).
    CaptionTranslation(Option<&'static str>),
    /// More › Record and transcribe › Start/Stop recording.
    Recording(bool),
    /// More › Record and transcribe › Start/Stop transcription.
    Transcription(bool),
    DismissNotice,
    /// The "On hold" bar's Resume: the held call comes back, the shown one goes on hold.
    Resume,
    /// The "On hold" bar's End: ends the call on hold.
    EndHeld,
    /// Remote control of a shared screen.
    Control(ControlAction),
    /// The People panel's Admit on a lobby row (an MRI).
    Admit(String),
    /// The People panel's "Admit all".
    AdmitAll,
    /// "Join room": the open breakout room we are assigned to.
    JoinRoom,
    /// "Return to main meeting" from a breakout room.
    ReturnToMain,
    /// An organizer or presenter control (`mod-*`: [`Moderate::parse`]).
    Moderate(Moderate),
    /// The People panel opened.
    PeopleOpen,
    /// The People panel's search box changed: its sections show the names that contain the text.
    PeopleFilter(String),
    /// The People panel's "Share invite": copy the meeting's join link.
    ShareInvite,
    /// The camera picker (an index into [`Devices::cameras`]).
    CameraDevice(usize),
    /// The Video effects panel.
    Fx(video_fx::FxCmd),
    /// The self-preview of the Video effects panel and the camera menu, on or off.
    VideoPreview(bool),
    /// "Apply and turn on video".
    VideoApply,
    /// The audio devices open again (a change of noise suppression applies).
    AudioRefresh,
    /// "Include computer sound" on or off.
    ComputerSound(bool),
    /// Who the window shows now, and how large (see [`view_plan::visible_roles`]): a meeting's
    /// camera subscriptions follow it. Sent by `ui/call.rs`, not by a click.
    VideoView(Vec<(String, view_plan::TileRole)>),
    /// Which unsubscribed video lines some surface shows (see [`view_plan::Seen`]): a line
    /// nobody sees is decoded but not drawn. Sent by `ui/call.rs`, not by a click.
    VideoSeen(view_plan::Seen),
}

/// Whether `keys` are keypad keys only (`0`-`9`, `*`, `#`, `A`-`D`), and there is one.
pub fn is_keypad(keys: &str) -> bool {
    !keys.is_empty()
        && keys
            .chars()
            .all(|k| k.is_ascii_digit() || matches!(k.to_ascii_uppercase(), '*' | '#' | 'A'..='D'))
}

impl CallCmd {
    pub fn parse(name: &str, arg: &str) -> Option<CallCmd> {
        if name.starts_with("fx-") {
            return video_fx::FxCmd::parse(name, arg).map(CallCmd::Fx);
        }
        if name.starts_with("mod-") {
            return Moderate::parse(name, arg).map(CallCmd::Moderate);
        }
        Some(match name {
            "join-chat" if is_meeting_chat(arg) => CallCmd::JoinChat(arg.into()),
            "join-ongoing" if arg.starts_with("19:") => CallCmd::JoinOngoing(arg.into()),
            "join-now" => CallCmd::JoinNow,
            "join-device" => CallCmd::JoinDevice,
            "sound" => CallCmd::ToggleSound,
            "cancel" => CallCmd::Cancel,
            "prejoin-mic" => CallCmd::PrejoinMic(arg == "on"),
            "prejoin-audio" => CallCmd::PrejoinAudio(arg == "computer"),
            "mic" => CallCmd::Mic(arg.parse().ok()?),
            "speaker" => CallCmd::Speaker(arg.parse().ok()?),
            "mute" => CallCmd::ToggleMute,
            "ptt" if arg == "down" || arg == "up" => CallCmd::PushToTalk(arg == "down"),
            "hand" => CallCmd::ToggleHand,
            "react" => CallCmd::React(reaction_named(arg)?),
            "hold" => CallCmd::ToggleHold,
            "dtmf" if is_keypad(arg) => CallCmd::Dtmf(arg.to_ascii_uppercase()),
            "transfer-open" => CallCmd::TransferOpen,
            "find" => CallCmd::Find(arg.into()),
            "invite" if !arg.is_empty() => CallCmd::Invite(arg.into()),
            "transfer" if !arg.is_empty() => CallCmd::Transfer(arg.into()),
            "person-card" if !arg.is_empty() => CallCmd::PersonCard(arg.into()),
            "share" => CallCmd::ToggleShare(ShareOptions::parse(arg)?),
            "camera" => CallCmd::ToggleCamera,
            "prejoin-camera" => CallCmd::PrejoinCamera(arg == "on"),
            "camera-device" => CallCmd::CameraDevice(arg.parse().ok()?),
            "video-preview" => CallCmd::VideoPreview(arg == "on"),
            "video-apply" => CallCmd::VideoApply,
            "audio-refresh" => CallCmd::AudioRefresh,
            "computer-sound" => CallCmd::ComputerSound(arg == "on"),
            "video-view" => CallCmd::VideoView(view_plan::decode(arg)?),
            "video-seen" => CallCmd::VideoSeen(view_plan::decode_seen(arg)?),
            "leave" => CallCmd::Leave,
            "close" => CallCmd::Close,
            "feedback" => CallCmd::Feedback(Feedback::parse(arg)?),
            "rejoin" => CallCmd::Rejoin,
            "dismiss-error" => CallCmd::DismissError,
            "captions" => CallCmd::Captions(arg == "on"),
            "caption-language" => {
                CallCmd::CaptionLanguage(caption_language::spoken_code(arg.parse().ok()?)?)
            }
            "caption-translation" => {
                CallCmd::CaptionTranslation(caption_language::translation_code(arg.parse().ok()?)?)
            }
            "recording" => CallCmd::Recording(arg == "start"),
            "transcription" => CallCmd::Transcription(arg == "start"),
            "dismiss-notice" => CallCmd::DismissNotice,
            "resume" => CallCmd::Resume,
            "end-held" => CallCmd::EndHeld,
            "admit" if !arg.is_empty() => CallCmd::Admit(arg.into()),
            "admit-all" => CallCmd::AdmitAll,
            "breakout-join" => CallCmd::JoinRoom,
            "breakout-return" => CallCmd::ReturnToMain,
            "people-open" => CallCmd::PeopleOpen,
            "people-filter" => CallCmd::PeopleFilter(arg.into()),
            "share-invite" => CallCmd::ShareInvite,
            "control-request" => CallCmd::Control(ControlAction::Request),
            "control-release" => CallCmd::Control(ControlAction::Release),
            "control-give" if !arg.is_empty() => CallCmd::Control(ControlAction::Give {
                mri: arg.into(),
                name: String::new(),
            }),
            "control-allow" => CallCmd::Control(ControlAction::Answer(true)),
            "control-deny" => CallCmd::Control(ControlAction::Answer(false)),
            "control-take-back" => CallCmd::Control(ControlAction::TakeBack),
            "control-key" if !arg.is_empty() => {
                CallCmd::Control(ControlAction::LocalKey(arg.into()))
            }
            "control-input" => CallCmd::Control(ControlAction::Input(ControlInput::parse(arg)?)),
            _ => return None,
        })
    }
}
