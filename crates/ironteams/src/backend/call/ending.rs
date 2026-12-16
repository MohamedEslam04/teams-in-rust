//! What the call-ended screen says when the call ended without us leaving it, and whether a
//! meeting that dropped gets back in by itself.
//!
//! Live 2026-12-01: a meeting's `callEnd` came with 410, subCode 301005,
//! "MediaConnectivityFailure" (the media servers lost our media) and the ended screen said the
//! meeting had ended, while it went on without us. A failure code (400 and up) is a drop: the
//! screen says we were disconnected, and why. A meeting dropped for its media (or a service
//! error) rejoins on its own, at most [`REJOINS`] times a call; the window shows "Reconnecting…"
//! meanwhile.

use super::fallback;
use super::{YOU_LEFT_CALL, YOU_LEFT_MEETING};
use calling::invitation::EndReason;
use std::time::Duration;

/// How many times one meeting rejoins on its own after a drop.
pub const REJOINS: u32 = 2;

/// How long a dropped meeting waits before rejoining: the network may still be coming back.
pub const REJOIN_AFTER: Duration = Duration::from_secs(2);

/// The call's notice while a rejoin is under way, and once it got back in.
pub const REJOINING: &str = "Your connection dropped, so IronTeams is rejoining the meeting.";
pub const REJOINED: &str = "Your connection dropped, so IronTeams rejoined the meeting.";

/// The sub-code of a call or meeting moved to another of our devices ("Removed from the
/// conversation for Transfer", live 2026-12-13 07:30, code 0).
const MOVED_TO_ANOTHER_DEVICE: i64 = 5027;
pub const YOU_MOVED_CALL: &str = "You moved the call to another device.";
pub const YOU_MOVED_MEETING: &str = "You moved the meeting to another device.";

/// How a call ended that we did not leave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ending {
    /// Someone ended it (the other side hung up, the meeting was ended, we left on another
    /// device): the ended screen says so.
    Over(String),
    /// It failed under us: the ended screen says we were disconnected, and why. `rejoin`: a
    /// meeting that may get back in by joining again.
    Dropped { text: String, rejoin: bool },
}

impl Ending {
    /// The ended screen's text.
    pub fn text(&self) -> &str {
        match self {
            Ending::Over(t) | Ending::Dropped { text: t, .. } => t,
        }
    }

    /// Whether a meeting rejoins after this, with `left` of its [`REJOINS`] still to use.
    pub fn rejoins(&self, left: u32) -> bool {
        left > 0 && matches!(self, Ending::Dropped { rejoin: true, .. })
    }

    /// The ended screen's text once the rejoin did not get back in.
    pub fn rejoin_failed(&self) -> String {
        format!("{} Rejoining didn't work.", self.text())
    }
}

/// The service ended (or refused) a meeting or a 1:1 call with `r`.
pub fn by_service(meeting: bool, r: &EndReason) -> Ending {
    // Our own hang-up, done on another of our devices (or echoed back).
    if r.phrase.contains("LocalUserInitiated") {
        return Ending::Over(
            if meeting {
                YOU_LEFT_MEETING
            } else {
                YOU_LEFT_CALL
            }
            .into(),
        );
    }
    // Moved to another of our devices: it goes on there (it read as "The meeting ended.").
    if r.sub_code == MOVED_TO_ANOTHER_DEVICE {
        return Ending::Over(
            if meeting {
                YOU_MOVED_MEETING
            } else {
                YOU_MOVED_CALL
            }
            .into(),
        );
    }
    if r.code < 400 {
        return Ending::Over(
            if meeting {
                "The meeting ended."
            } else {
                "The call ended."
            }
            .into(),
        );
    }
    let why = match r.code {
        410 => "the call's media connection failed",
        408 => "the connection timed out",
        500..=599 => "Teams had a problem on its side",
        _ => "Teams ended the call",
    };
    let text = format!(
        "{} {why} ({}/{}).",
        disconnected(meeting),
        r.code,
        r.sub_code
    );
    // Video lines the media servers refused are refused again on a plain rejoin (the audio-only
    // one is `fallback`'s).
    let media = matches!(r.code, 408 | 410 | 500..=599)
        && !fallback::call_refused_video(true, r, Duration::ZERO);
    Ending::Dropped {
        text,
        rejoin: meeting && media,
    }
}

/// Our media connection died (ICE failed: the network went away, or the machine slept).
pub fn connection_lost(meeting: bool) -> Ending {
    Ending::Dropped {
        text: format!("{} the network connection was lost.", disconnected(meeting)),
        rejoin: meeting,
    }
}

fn disconnected(meeting: bool) -> &'static str {
    if meeting {
        "You were disconnected from the meeting:"
    } else {
        "You were disconnected from the call:"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end(code: i64, sub_code: i64, phrase: &str) -> EndReason {
        EndReason {
            code,
            sub_code,
            phrase: phrase.into(),
        }
    }

    #[test]
    fn a_media_connectivity_failure_is_a_drop_not_the_meeting_ending() {
        // Live 2026-12-01 (the meeting went on without us).
        let e = by_service(true, &end(410, 301005, "MediaConnectivityFailure"));
        assert_eq!(
            e.text(),
            "You were disconnected from the meeting: the call's media connection failed (410/301005)."
        );
        assert!(
            e.rejoins(REJOINS),
            "a meeting dropped for its media rejoins"
        );
        assert!(!e.rejoins(0), "but only so many times");
        assert!(!e.text().contains("left"), "we did not leave");
    }

    #[test]
    fn only_our_own_hang_up_says_we_left() {
        let ours = end(0, 0, "CallEndReasonLocalUserInitiated");
        assert_eq!(
            by_service(true, &ours),
            Ending::Over(YOU_LEFT_MEETING.into())
        );
        assert_eq!(by_service(false, &ours), Ending::Over(YOU_LEFT_CALL.into()));
    }

    #[test]
    fn a_normal_end_says_it_ended() {
        // The other side hung up (live: code 0, subCode 0, no phrase), or the conversation ended.
        assert_eq!(
            by_service(false, &end(0, 0, "")),
            Ending::Over("The call ended.".into())
        );
        let conversation = end(
            0,
            5003,
            "Removing modality controller as this conversation has ended.",
        );
        assert_eq!(
            by_service(true, &conversation),
            Ending::Over("The meeting ended.".into())
        );
    }

    /// Live 2026-12-13: a meeting moved to another of our devices ended with code 0, sub-code
    /// 5027, and the ended screen said the meeting had ended.
    #[test]
    fn a_call_moved_to_another_device_says_so() {
        let moved = end(0, 5027, "Removed from the conversation for Transfer");
        assert_eq!(
            by_service(false, &moved),
            Ending::Over(YOU_MOVED_CALL.into())
        );
        assert_eq!(YOU_MOVED_CALL, "You moved the call to another device.");
        assert_eq!(
            by_service(true, &moved),
            Ending::Over(YOU_MOVED_MEETING.into())
        );
        assert!(
            !by_service(true, &moved).rejoins(REJOINS),
            "nothing to rejoin"
        );
    }

    #[test]
    fn other_failures_are_drops_that_do_not_rejoin() {
        // Live 2026-11-25: a caller refused our answer.
        let refused = by_service(false, &end(406, 4122, "FinalAnswerError"));
        assert_eq!(
            refused.text(),
            "You were disconnected from the call: Teams ended the call (406/4122)."
        );
        assert!(!refused.rejoins(REJOINS));
        let forbidden = by_service(true, &end(403, 1, ""));
        assert!(matches!(forbidden, Ending::Dropped { rejoin: false, .. }));
        // A 1:1 call never rejoins by itself, whatever dropped it.
        assert!(!by_service(false, &end(410, 301005, "")).rejoins(REJOINS));
    }

    #[test]
    fn service_errors_and_timeouts_rejoin_a_meeting() {
        assert!(by_service(true, &end(500, 0, "")).rejoins(1));
        assert!(by_service(true, &end(503, 0, "")).rejoins(1));
        assert!(by_service(true, &end(408, 0, "")).rejoins(1));
    }

    #[test]
    fn refused_video_lines_do_not_rejoin_the_same_way() {
        let refused = end(410, 301999, "InvalidUpdatedMediaDescriptions");
        assert!(!by_service(true, &refused).rejoins(REJOINS));
    }

    #[test]
    fn a_lost_connection_drops_and_a_meeting_rejoins() {
        let lost = connection_lost(true);
        assert_eq!(
            lost.text(),
            "You were disconnected from the meeting: the network connection was lost."
        );
        assert!(lost.rejoins(1));
        assert!(!connection_lost(false).rejoins(1));
        assert_eq!(
            lost.rejoin_failed(),
            "You were disconnected from the meeting: the network connection was lost. Rejoining didn't work."
        );
    }
}
