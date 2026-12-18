//! What a global shortcut does, given the state of the calls: the command to run and the short
//! notice the user sees, since IronTeams is probably not in front ("Microphone off", "No call").

use crate::Action;

/// A call ringing in this window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ring {
    /// Nothing rings.
    None,
    /// A call rings and nothing else is going on.
    Ringing,
    /// A call rings while the user is in another call (call waiting), here or in another
    /// account's window. Answering it puts that call on hold or cannot be done here, so the key
    /// does not decide it: the window comes up instead.
    WhileInCall,
}

/// The call state the app reads when a key is pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallView {
    /// A call or meeting is on (connecting, in the lobby, connected or reconnecting).
    pub in_call: bool,
    pub muted: bool,
    pub camera_on: bool,
    /// The call has a video line and a camera, so Camera can work.
    pub camera_usable: bool,
    pub ring: Ring,
}

/// What the app runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    ToggleMute,
    ToggleCamera,
    /// Answer with audio only: a key pressed by accident never turns the camera on.
    AnswerAudio,
    Decline,
    Raise,
}

/// The notice after a key, as a code the app turns into translated words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    MicrophoneOn,
    MicrophoneOff,
    CameraOn,
    CameraOff,
    /// Microphone or Camera without a call.
    NoCall,
    /// Camera in a call without a camera or video line.
    NoCamera,
    /// Answer or Decline with nothing ringing.
    NoRing,
    Answering,
    Declined,
    /// Answer while another call is on: the window comes up to choose there.
    AnswerInWindow,
}

impl Notice {
    pub fn code(self) -> &'static str {
        match self {
            Notice::MicrophoneOn => "mic-on",
            Notice::MicrophoneOff => "mic-off",
            Notice::CameraOn => "camera-on",
            Notice::CameraOff => "camera-off",
            Notice::NoCall => "no-call",
            Notice::NoCamera => "no-camera",
            Notice::NoRing => "no-ring",
            Notice::Answering => "answering",
            Notice::Declined => "declined",
            Notice::AnswerInWindow => "answer-in-window",
        }
    }
}

/// The result of one press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    pub command: Option<Command>,
    /// `None` for Raise: the window itself is the answer.
    pub notice: Option<Notice>,
}

impl Outcome {
    fn run(command: Command, notice: Notice) -> Outcome {
        Outcome {
            command: Some(command),
            notice: Some(notice),
        }
    }

    fn say(notice: Notice) -> Outcome {
        Outcome {
            command: None,
            notice: Some(notice),
        }
    }
}

/// What `action` does now. A ring comes first for Answer and Decline; Microphone and Camera act on
/// the call that is on, and say so when there is none.
pub fn dispatch(action: Action, view: CallView) -> Outcome {
    match action {
        Action::Microphone if view.in_call => Outcome::run(
            Command::ToggleMute,
            if view.muted {
                Notice::MicrophoneOn
            } else {
                Notice::MicrophoneOff
            },
        ),
        Action::Camera if view.in_call && (view.camera_usable || view.camera_on) => Outcome::run(
            Command::ToggleCamera,
            if view.camera_on {
                Notice::CameraOff
            } else {
                Notice::CameraOn
            },
        ),
        Action::Camera if view.in_call => Outcome::say(Notice::NoCamera),
        Action::Microphone | Action::Camera => Outcome::say(Notice::NoCall),
        Action::Answer => match view.ring {
            Ring::Ringing => Outcome::run(Command::AnswerAudio, Notice::Answering),
            Ring::WhileInCall => Outcome::run(Command::Raise, Notice::AnswerInWindow),
            Ring::None => Outcome::say(Notice::NoRing),
        },
        Action::Decline => match view.ring {
            Ring::Ringing | Ring::WhileInCall => Outcome::run(Command::Decline, Notice::Declined),
            Ring::None => Outcome::say(Notice::NoRing),
        },
        Action::Raise => Outcome {
            command: Some(Command::Raise),
            notice: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDLE: CallView = CallView {
        in_call: false,
        muted: false,
        camera_on: false,
        camera_usable: false,
        ring: Ring::None,
    };

    fn in_call(muted: bool, camera_on: bool, camera_usable: bool) -> CallView {
        CallView {
            in_call: true,
            muted,
            camera_on,
            camera_usable,
            ring: Ring::None,
        }
    }

    #[test]
    fn microphone_toggles_in_a_call_and_says_which_way() {
        assert_eq!(
            dispatch(Action::Microphone, in_call(false, false, true)),
            Outcome::run(Command::ToggleMute, Notice::MicrophoneOff)
        );
        assert_eq!(
            dispatch(Action::Microphone, in_call(true, false, true)),
            Outcome::run(Command::ToggleMute, Notice::MicrophoneOn)
        );
        assert_eq!(
            dispatch(Action::Microphone, IDLE),
            Outcome::say(Notice::NoCall)
        );
    }

    #[test]
    fn camera_needs_a_call_and_a_camera() {
        assert_eq!(
            dispatch(Action::Camera, in_call(false, false, true)),
            Outcome::run(Command::ToggleCamera, Notice::CameraOn)
        );
        assert_eq!(
            dispatch(Action::Camera, in_call(false, true, true)),
            Outcome::run(Command::ToggleCamera, Notice::CameraOff)
        );
        // A camera that is on can always be turned off, even when the line went away.
        assert_eq!(
            dispatch(Action::Camera, in_call(false, true, false)),
            Outcome::run(Command::ToggleCamera, Notice::CameraOff)
        );
        assert_eq!(
            dispatch(Action::Camera, in_call(false, false, false)),
            Outcome::say(Notice::NoCamera)
        );
        assert_eq!(dispatch(Action::Camera, IDLE), Outcome::say(Notice::NoCall));
    }

    #[test]
    fn answer_is_audio_only_and_never_decides_call_waiting() {
        let ringing = CallView {
            ring: Ring::Ringing,
            ..IDLE
        };
        assert_eq!(
            dispatch(Action::Answer, ringing),
            Outcome::run(Command::AnswerAudio, Notice::Answering)
        );
        let waiting = CallView {
            ring: Ring::WhileInCall,
            ..in_call(false, false, true)
        };
        assert_eq!(
            dispatch(Action::Answer, waiting),
            Outcome::run(Command::Raise, Notice::AnswerInWindow)
        );
        assert_eq!(dispatch(Action::Answer, IDLE), Outcome::say(Notice::NoRing));
        // A ring does not change what Microphone does in the call that is on.
        assert_eq!(
            dispatch(Action::Microphone, waiting).command,
            Some(Command::ToggleMute)
        );
    }

    #[test]
    fn decline_works_on_any_ring() {
        for ring in [Ring::Ringing, Ring::WhileInCall] {
            assert_eq!(
                dispatch(Action::Decline, CallView { ring, ..IDLE }),
                Outcome::run(Command::Decline, Notice::Declined)
            );
        }
        assert_eq!(
            dispatch(Action::Decline, in_call(false, false, true)),
            Outcome::say(Notice::NoRing)
        );
    }

    #[test]
    fn raise_always_raises_without_a_notice() {
        for view in [IDLE, in_call(true, true, true)] {
            assert_eq!(
                dispatch(Action::Raise, view),
                Outcome {
                    command: Some(Command::Raise),
                    notice: None
                }
            );
        }
    }

    #[test]
    fn every_notice_has_its_own_code() {
        let all = [
            Notice::MicrophoneOn,
            Notice::MicrophoneOff,
            Notice::CameraOn,
            Notice::CameraOff,
            Notice::NoCall,
            Notice::NoCamera,
            Notice::NoRing,
            Notice::Answering,
            Notice::Declined,
            Notice::AnswerInWindow,
        ];
        let codes: std::collections::BTreeSet<_> = all.iter().map(|n| n.code()).collect();
        assert_eq!(codes.len(), all.len());
    }
}
