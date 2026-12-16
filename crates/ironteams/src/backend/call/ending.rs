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
use super::{BOT_PREFIX, YOU_LEFT_CALL, YOU_LEFT_MEETING};
use calling::invitation::EndReason;
use calling::signaling::Roster;
use calling::signaling::roster::{Presence, RosterParticipant};
use std::time::Duration;

/// How many times one meeting rejoins on its own after a drop.
pub const REJOINS: u32 = 2;

/// How long a dropped meeting waits before rejoining: the network may still be coming back.
pub const REJOIN_AFTER: Duration = REJOIN_WAITS[0];

/// The waits before each attempt of one rejoin: the first, then after each attempt that failed
/// on the network (no connection, no name lookup, a timeout), about 90 s in all with the
/// attempts themselves. Live 2026-12-08 09:23: a meeting's rejoin gave up on its first DNS error,
/// 2 s after the drop, while the network came back seconds later.
pub const REJOIN_WAITS: [Duration; 5] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(20),
    Duration::from_secs(30),
];

/// Why a rejoin's join failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinFailure {
    /// It never reached the service, or got no answer: no connection, no name lookup, a timeout,
    /// the calling connection not up.
    Network,
    /// The service answered with an error (an HTTP status), or anything else.
    Refused,
}

/// What a failed join's error (`{e:#}`) says: an HTTP status is the service refusing; a request
/// that failed to send, a lookup, a connect or a timeout is the network. Anything else counts as
/// refused, so it never retries for long.
pub fn join_failure(text: &str) -> JoinFailure {
    if has_http_status(text) {
        return JoinFailure::Refused;
    }
    let t = text.to_ascii_lowercase();
    const NETWORK: [&str; 12] = [
        "error sending request",
        "dns",
        "lookup",
        "resolve",
        "connect",
        "connection",
        "timed out",
        "timeout",
        "unreachable",
        "no route to host",
        "didn't come up",
        "http: ",
    ];
    if NETWORK.iter().any(|n| t.contains(n)) {
        JoinFailure::Network
    } else {
        JoinFailure::Refused
    }
}

/// `HTTP <3 digits>`, as both crates' status errors print one.
fn has_http_status(text: &str) -> bool {
    text.match_indices("HTTP ").any(|(at, m)| {
        let code = &text.as_bytes()[at + m.len()..];
        code.len() >= 3 && code[..3].iter().all(u8::is_ascii_digit)
    })
}

/// One rejoin's retries: a join that failed on the network tries again after the next of
/// [`REJOIN_WAITS`], without using up one of the meeting's [`REJOINS`]; one the service refused
/// uses one up, and tries again after [`REJOIN_AFTER`] while any is left.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RejoinBackoff {
    /// Network failures so far.
    tried: usize,
}

impl RejoinBackoff {
    /// The join failed with `text`: the wait before the next attempt, or `None` to give up.
    /// `rejoins`: how many more rejoins the meeting may make (a refusal uses one).
    pub fn retry(&mut self, text: &str, rejoins: &mut u32) -> Option<Duration> {
        match join_failure(text) {
            JoinFailure::Network => {
                let wait = *REJOIN_WAITS.get(self.tried + 1)?;
                self.tried += 1;
                Some(wait)
            }
            JoinFailure::Refused if *rejoins > 0 => {
                *rejoins -= 1;
                Some(REJOIN_AFTER)
            }
            JoinFailure::Refused => None,
        }
    }
}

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
    /// meeting that may get back in by joining again. `counted`: the rejoin uses up one of the
    /// meeting's [`REJOINS`] (not after [`callbacks_moved`]: the call itself was fine).
    Dropped {
        text: String,
        rejoin: bool,
        counted: bool,
    },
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
        match self {
            Ending::Dropped {
                rejoin: true,
                counted,
                ..
            } => left > 0 || !counted,
            _ => false,
        }
    }

    /// How many of the meeting's [`REJOINS`] the rejoin after this uses up.
    pub fn rejoins_used(&self) -> u32 {
        u32::from(matches!(self, Ending::Dropped { counted: true, .. }))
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
        counted: true,
    }
}

/// The ended screen of a 1:1 chat's call the other person (`name`) left.
pub fn left_the_call(name: &str) -> String {
    format!("{name} left the call.")
}

/// A 1:1 chat's call answered as a meeting participant runs on a media server, which keeps it
/// going with only us in it once the other person hangs up (live 2026-12-14 13:40: we stayed
/// alone in it). The roster went from `before` to `after`: when somebody else was in the call
/// and now nobody is (`me` aside; bots and the lobby do not count), the name of who left, for
/// [`left_the_call`]. A meeting never ends so: it says "You're the only one here".
pub fn other_left(before: &Roster, after: &Roster, me: &str) -> Option<String> {
    let was = in_call_but(before, me);
    if was.is_empty() || !in_call_but(after, me).is_empty() {
        return None;
    }
    let name = was[0].display_name.trim();
    Some(if name.is_empty() {
        "The other person".to_owned()
    } else {
        name.to_owned()
    })
}

/// The people in the call (not the lobby) other than `me` and the bots.
fn in_call_but<'a>(roster: &'a Roster, me: &str) -> Vec<&'a RosterParticipant> {
    roster
        .participants()
        .iter()
        .filter(|p| p.mri != me && !p.mri.starts_with(BOT_PREFIX))
        .filter(|p| p.presence == Presence::Connected)
        .collect()
}

/// Our media connection died (ICE failed: the network went away, or the machine slept).
pub fn connection_lost(meeting: bool) -> Ending {
    Ending::Dropped {
        text: format!("{} the network connection was lost.", disconnected(meeting)),
        rejoin: meeting,
        counted: true,
    }
}

/// The calling trouter registered on a new address while a meeting (or a group call) ran: its
/// callback links point at the old one, so nothing more of the call (the roster, its end, the
/// media server's offers) would reach us. It is joined again on the new address. The call itself
/// was fine, so this rejoin uses none of the meeting's [`REJOINS`]; should the rejoin fail, the
/// ended screen says the connection was lost.
pub fn callbacks_moved(meeting: bool) -> Ending {
    Ending::Dropped {
        text: format!("{} the network connection was lost.", disconnected(meeting)),
        rejoin: meeting,
        counted: false,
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

    /// meetings #3, live 2026-12-08 09:23: the rejoin gave up on its first DNS error.
    #[test]
    fn a_rejoin_backs_off_on_network_errors_for_about_90_s() {
        let dns = "calling endpoints: http: error sending request for url (https://x.invalid/): \
                   client error (Connect): dns error: failed to lookup address information";
        assert_eq!(join_failure(dns), JoinFailure::Network);
        assert_eq!(
            join_failure("the calling connection didn't come up"),
            JoinFailure::Network
        );
        let mut b = RejoinBackoff::default();
        let mut rejoins = 1;
        let waits: Vec<_> = std::iter::from_fn(|| b.retry(dns, &mut rejoins)).collect();
        assert_eq!(waits, REJOIN_WAITS[1..]);
        assert_eq!(rejoins, 1, "network errors do not use up a rejoin");
        let total: Duration = REJOIN_WAITS.iter().sum();
        assert!(total >= Duration::from_secs(60) && total <= Duration::from_secs(90));
        assert_eq!(REJOIN_AFTER, REJOIN_WAITS[0]);
    }

    #[test]
    fn a_rejoin_the_service_refuses_uses_up_a_rejoin() {
        let refused = "join: HTTP 403: {\"error\": \"connection not allowed\"}";
        assert_eq!(join_failure(refused), JoinFailure::Refused);
        assert_eq!(
            join_failure("This chat has no meeting to join."),
            JoinFailure::Refused
        );
        let mut b = RejoinBackoff::default();
        let mut rejoins = 1;
        assert_eq!(b.retry(refused, &mut rejoins), Some(REJOIN_AFTER));
        assert_eq!(rejoins, 0);
        assert_eq!(b.retry(refused, &mut rejoins), None, "none left");
    }

    fn roster(people: &[(&str, &str)]) -> Roster {
        let mut r = Roster::default();
        let participants: serde_json::Map<String, serde_json::Value> = people
            .iter()
            .map(|(mri, name)| {
                (
                    (*mri).to_owned(),
                    serde_json::json!({"version": 1, "state": "active",
                        "details": {"displayName": name},
                        "endpoints": {"e": {"call": {}}}}),
                )
            })
            .collect();
        r.apply_snapshot(&serde_json::json!({ "participants": participants }));
        r
    }

    /// one-to-one #3, live 2026-12-14 13:40: we stayed alone in a 1:1 chat's call answered as a
    /// participant after the other person hung up.
    #[test]
    fn the_other_person_leaving_a_1_1_chat_s_call_names_them() {
        let me = "8:orgid:me";
        let both = roster(&[(me, "Me"), ("8:orgid:ada", "Ada")]);
        let alone = roster(&[(me, "Me")]);
        assert_eq!(other_left(&both, &alone, me).as_deref(), Some("Ada"));
        assert_eq!(left_the_call("Ada"), "Ada left the call.");
        // Nobody else was in it yet (the answer's roster names only us): nothing to end.
        assert_eq!(other_left(&alone, &alone, me), None);
        // Still somebody in it.
        assert_eq!(other_left(&both, &both, me), None);
        // A bot staying does not keep the call going.
        let with_bot = roster(&[(me, "Me"), ("28:bot-1", "Recorder")]);
        assert_eq!(other_left(&both, &with_bot, me).as_deref(), Some("Ada"));
        // No name: still said plainly.
        let unnamed = roster(&[(me, "Me"), ("8:orgid:x", "")]);
        assert_eq!(
            other_left(&unnamed, &alone, me).as_deref(),
            Some("The other person")
        );
    }

    /// meetings #5 / edge #8: a connected meeting lost every callback once the calling trouter
    /// moved to a new address. It rejoins on the new one, without using up a rejoin.
    #[test]
    fn a_trouter_move_rejoins_a_meeting_without_using_a_rejoin() {
        let moved = callbacks_moved(true);
        assert!(moved.rejoins(REJOINS));
        assert!(moved.rejoins(0), "the call itself was fine");
        assert_eq!(moved.rejoins_used(), 0);
        assert_eq!(connection_lost(true).rejoins_used(), 1);
        assert!(
            !callbacks_moved(false).rejoins(REJOINS),
            "a 1:1 call restarts ICE"
        );
        assert!(!moved.text().contains("trouter"));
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
