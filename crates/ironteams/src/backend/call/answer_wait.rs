//! A meeting join whose media answer never comes.
//!
//! A meeting's media answer comes inline in the join's 200, or as a `call/acceptance` callback on
//! the calling trouter: in the six meeting joins logged 2026-12-07 and 2026-12-08 it was always
//! the callback, 0.4 to 2.8 s after the 200 in the four that connected. A callback the trouter
//! does not deliver is gone: nothing re-sends it, and no endpoint with live evidence returns it
//! again. Twice the join was taken (200) and the call then sat at Connecting with nothing to send
//! audio on until the user left:
//!
//! - 2026-12-07 14:10:36, a rejoin after "Network is unreachable": the calling trouter's socket was
//!   already dead (it was found "silent for 119 s" only at 14:11:42), so the join's callbacks
//!   went nowhere.
//! - 2026-12-08 09:24:15: the calling trouter was reset ("Connection reset by peer") 0.25 s after
//!   the join's 200 and registered again at 09:24:19 on a new allocation; the acceptance, built on
//!   the old address, never came.
//!
//! So a meeting join waits [`ANSWER_WAIT`] for its answer, and less when the calling trouter
//! registers again on another address (the join's callback links point at the old one). Then it
//! leaves that leg and joins once more ([`RETRIES`]), on a fresh trouter connection when the old
//! one may be the dead one ([`Next::Rejoin`]); a second miss ends the call with [`FAILED`].
//!
//! A join that lands in the lobby gets its answer only once someone admits it: the wait pauses
//! while the roster shows us there, and starts over when we leave it ([`AnswerWait::lobby`]).

use std::time::{Duration, Instant};

/// How long a meeting join waits for its media answer after the join's 200.
pub const ANSWER_WAIT: Duration = Duration::from_secs(15);

/// How many times a meeting joins again by itself after a join whose answer never came.
pub const RETRIES: u32 = 1;

/// The call's notice while it joins again.
pub const RETRYING: &str = "IronTeams couldn't connect to the meeting, so it is joining again.";

/// The ended screen's text once the join that followed did not get an answer either.
pub const FAILED: &str = "You couldn't join the meeting: Teams didn't finish connecting the call. \
     Check your connection and join again.";

/// Why the join gave up waiting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// [`ANSWER_WAIT`] passed with no answer.
    TimedOut,
    /// The calling trouter registered again on another address: the join's callbacks, the answer
    /// among them, were built on the old one.
    TrouterMoved,
}

/// Whether one joined meeting still waits for its media answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerWait {
    /// When the join was taken; `None`: nothing to wait for (answered, or not a meeting join).
    since: Option<Instant>,
    /// The calling trouter address the join's callback links were built on.
    surl: String,
    /// The roster shows us waiting in the lobby: the wait is paused.
    lobby: bool,
}

impl AnswerWait {
    /// A meeting join taken at `at` on the trouter address `surl`; `answered`: its 200 carried the
    /// answer.
    pub fn joined(at: Instant, surl: &str, answered: bool) -> Self {
        AnswerWait {
            since: (!answered).then_some(at),
            surl: surl.to_owned(),
            lobby: false,
        }
    }

    /// A call with its answer already applied (an answered ring): nothing to wait for.
    pub fn done() -> Self {
        AnswerWait {
            since: None,
            surl: String::new(),
            lobby: false,
        }
    }

    /// The answer came and was applied.
    pub fn answered(&mut self) {
        self.since = None;
    }

    pub fn waiting(&self) -> bool {
        self.since.is_some()
    }

    /// When the wait runs out; `None` once answered, and while we wait in the lobby.
    pub fn deadline(&self) -> Option<Instant> {
        self.since.filter(|_| !self.lobby).map(|s| s + ANSWER_WAIT)
    }

    /// The roster shows us in the lobby (`in_lobby`) at `now`: the wait pauses there (the answer
    /// comes once someone admits us, which can take minutes), and the full wait starts over from
    /// when we leave it without an answer. True when it paused or started over now.
    pub fn lobby(&mut self, in_lobby: bool, now: Instant) -> bool {
        if self.since.is_none() || self.lobby == in_lobby {
            return false;
        }
        self.lobby = in_lobby;
        if !in_lobby {
            self.since = Some(now);
        }
        true
    }

    /// The deadline came at `now`: gives up when still waiting.
    pub fn expired(&self, now: Instant) -> Option<Why> {
        self.deadline().filter(|d| now >= *d).map(|_| Why::TimedOut)
    }

    /// The calling trouter registered on `surl`: gives up when still waiting and the address is
    /// not the one the join's callbacks were built on.
    pub fn registered(&self, surl: &str) -> Option<Why> {
        (self.waiting() && trimmed(surl) != trimmed(&self.surl)).then_some(Why::TrouterMoved)
    }
}

/// What a connected call does when the calling trouter registers on another address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moved {
    /// Leave and join again on the new address (a meeting, or a group call with a chat to join
    /// through): every callback of the call is built on the new one.
    Rejoin,
    /// Point the call's callback links at the new address and restart ICE: the re-offer carries
    /// them (a 1:1 call, or an answered call that cannot be joined again). UNVERIFIED live that
    /// the service then sends the call's other callbacks there too.
    Restart,
}

/// The calling trouter registered on `surl` while the call was connected, its callbacks built
/// as `callback` (one of its callback links): what to do, when the address is not theirs
/// (meetings #5 / edge #8: a connected meeting silently stopped getting its roster and its end
/// once the trouter moved). `rejoinable`: the call can be joined again.
pub fn moved_while_connected(callback: &str, surl: &str, rejoinable: bool) -> Option<Moved> {
    let base = trimmed(surl);
    if base.is_empty() || callback.starts_with(&format!("{base}/")) {
        return None;
    }
    Some(if rejoinable {
        Moved::Rejoin
    } else {
        Moved::Restart
    })
}

/// `CallbackLinks` adds the trailing slash an address may lack.
fn trimmed(surl: &str) -> &str {
    surl.trim_end_matches('/')
}

/// What the join loop does after a join whose answer never came.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Join again. `fresh_trouter`: start the calling trouter over first, since its connection
    /// may be dead without knowing it yet (a half-open socket is found only after two silent
    /// minutes); after [`Why::TrouterMoved`] it is new already.
    Rejoin { fresh_trouter: bool },
    /// No retry left: the call ends with [`FAILED`].
    GiveUp,
}

/// The step after a join that gave up for `why`, with `left` retries.
pub fn next(why: Why, left: u32) -> Next {
    if left == 0 {
        return Next::GiveUp;
    }
    Next::Rejoin {
        fresh_trouter: why == Why::TimedOut,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SURL: &str = "https://pub-ent-euno-01-t.trouter.teams.microsoft.com:3443/v4/f/abc/";

    #[test]
    fn a_join_without_an_answer_gives_up_after_the_wait() {
        // Live 2026-12-07 14:10:36 and 2026-12-08 09:24:15: the join's 200 had no answer and none
        // came; the call sat at Connecting until the user left 40 s later.
        let t0 = Instant::now();
        let wait = AnswerWait::joined(t0, SURL, false);
        assert!(wait.waiting());
        assert_eq!(wait.deadline(), Some(t0 + ANSWER_WAIT));
        assert_eq!(wait.expired(t0 + Duration::from_secs(3)), None);
        assert_eq!(
            wait.expired(t0 + ANSWER_WAIT - Duration::from_millis(1)),
            None
        );
        assert_eq!(wait.expired(t0 + ANSWER_WAIT), Some(Why::TimedOut));
    }

    #[test]
    fn an_answer_ends_the_wait() {
        let t0 = Instant::now();
        let mut wait = AnswerWait::joined(t0, SURL, false);
        wait.answered();
        assert!(!wait.waiting());
        assert_eq!(wait.deadline(), None);
        assert_eq!(wait.expired(t0 + Duration::from_secs(600)), None);
        assert_eq!(wait.registered("https://elsewhere/v4/f/xyz/"), None);
    }

    #[test]
    fn an_answer_inline_in_the_join_waits_for_nothing() {
        let t0 = Instant::now();
        let wait = AnswerWait::joined(t0, SURL, true);
        assert!(!wait.waiting());
        assert_eq!(wait.expired(t0 + ANSWER_WAIT), None);
        assert!(!AnswerWait::done().waiting());
        assert_eq!(AnswerWait::done().deadline(), None);
    }

    /// meetings #6: a join that lands in the lobby was given up 15 s later, while it waited to be
    /// admitted (its answer comes with the admission).
    #[test]
    fn the_wait_pauses_in_the_lobby_and_starts_over_once_admitted() {
        let t0 = Instant::now();
        let mut wait = AnswerWait::joined(t0, SURL, false);
        assert!(wait.lobby(true, t0 + Duration::from_secs(1)));
        assert!(wait.waiting(), "still waiting for the answer");
        assert_eq!(wait.deadline(), None);
        assert_eq!(wait.expired(t0 + Duration::from_secs(600)), None);
        assert!(!wait.lobby(true, t0 + Duration::from_secs(2)), "no change");
        // Admitted ten minutes later: the full wait from then on.
        let admitted = t0 + Duration::from_secs(600);
        assert!(wait.lobby(false, admitted));
        assert_eq!(wait.deadline(), Some(admitted + ANSWER_WAIT));
        assert_eq!(wait.expired(admitted + ANSWER_WAIT), Some(Why::TimedOut));
        // The trouter moving while in the lobby still gives up: the admission goes there too.
        let mut wait = AnswerWait::joined(t0, SURL, false);
        wait.lobby(true, t0);
        assert_eq!(
            wait.registered("https://elsewhere.invalid/v4/f/xyz/"),
            Some(Why::TrouterMoved)
        );
        // Nothing to pause once answered.
        let mut done = AnswerWait::done();
        assert!(!done.lobby(true, t0));
        assert!(!done.waiting());
    }

    #[test]
    fn the_trouter_registering_elsewhere_gives_up_at_once() {
        // Live 2026-12-08: reset 0.25 s after the join's 200, registered again 4 s later.
        let wait = AnswerWait::joined(Instant::now(), SURL, false);
        assert_eq!(
            wait.registered("https://pub-ent-euno-02-t.trouter.teams.microsoft.com:3443/v4/f/def/"),
            Some(Why::TrouterMoved)
        );
    }

    #[test]
    fn the_trouter_registering_on_the_same_address_keeps_waiting() {
        // A renewal, or the same allocation: the join's callbacks still reach us.
        let wait = AnswerWait::joined(Instant::now(), SURL, false);
        assert_eq!(wait.registered(SURL), None);
        assert_eq!(wait.registered(SURL.trim_end_matches('/')), None);
    }

    #[test]
    fn a_connected_call_follows_the_trouter_to_its_new_address() {
        let ours = format!("{SURL}callAgent/sess-1/0000abcd/call/callEnd/");
        let elsewhere = "https://pub-ent-euno-02-t.trouter.teams.microsoft.com:3443/v4/f/def/";
        assert_eq!(
            moved_while_connected(&ours, elsewhere, true),
            Some(Moved::Rejoin)
        );
        assert_eq!(
            moved_while_connected(&ours, elsewhere, false),
            Some(Moved::Restart)
        );
        // The same address (a renewal, with or without the slash): nothing to do.
        assert_eq!(moved_while_connected(&ours, SURL, true), None);
        assert_eq!(
            moved_while_connected(&ours, SURL.trim_end_matches('/'), true),
            None
        );
        // An address that only starts like ours is another one.
        let longer = format!("{}x/", SURL.trim_end_matches('/'));
        assert_eq!(
            moved_while_connected(&ours, &longer, true),
            Some(Moved::Rejoin)
        );
        assert_eq!(moved_while_connected(&ours, "", true), None);
    }

    #[test]
    fn one_retry_then_the_call_ends() {
        assert_eq!(
            next(Why::TimedOut, RETRIES),
            Next::Rejoin {
                fresh_trouter: true
            },
            "a silent trouter may be dead without knowing it: start it over"
        );
        assert_eq!(
            next(Why::TrouterMoved, RETRIES),
            Next::Rejoin {
                fresh_trouter: false
            },
            "it is new already"
        );
        assert_eq!(RETRIES, 1, "never a loop");
        assert_eq!(next(Why::TimedOut, RETRIES - 1), Next::GiveUp);
        assert_eq!(next(Why::TrouterMoved, 0), Next::GiveUp);
    }

    #[test]
    fn the_texts_say_what_happens_without_tech_words() {
        for text in [RETRYING, FAILED] {
            assert!(!text.contains("trouter") && !text.contains("SDP") && !text.contains("answer"));
        }
    }
}
