//! A 1:1 call whose media went away: we restart ICE ourselves and wait a while before hanging up.
//!
//! Live 2026-12-15 13:11 (v0.2.24): a native 1:1 call, connected 66 s with no loss, went ICE
//! `Disconnected`, sat there 25 s with no re-offer from either side, then webrtc-rs said `Failed`
//! (its defaults: `Disconnected` after 5 s without traffic, `Failed` 25 s later) and the run loop
//! hung up at once. The peer called back 13 s later and that call worked: the network was fine,
//! only the old path was gone. Teams keeps such a call in "Reconnecting" and restarts ICE.
//!
//! So once a connected 1:1 call's media goes away ([`Reconnect::lost`]) the run loop sends our
//! own ICE-restart re-offer at each of [`RESTARTS`] (counted from the loss) and hangs up only when
//! [`RECONNECT_WINDOW`] passes without the media coming back ([`Reconnect::back`]); webrtc-rs's
//! `Failed` inside the window is waited out ([`Reconnect::waits`]). A meeting we joined rejoins
//! instead (`ending::connection_lost`), so this is off there; an answered ring (a group call, or a
//! call answered as a meeting participant) restarts ICE too, and a group call that stays lost
//! rejoins through its chat afterwards ([`Reconnect::for_call`]).
//!
//! Pure: the run loop (`live/run.rs`) sends the re-offers (`live/reoffers.rs`).

use std::time::{Duration, Instant};

/// How long a 1:1 call stays in "Reconnecting" with no media before it ends as lost.
pub const RECONNECT_WINDOW: Duration = Duration::from_secs(60);

/// When our ICE-restart re-offers go out, counted from the media going away: a short grace
/// first (the path may come back by itself), then two retries backing off.
pub const RESTARTS: [Duration; 3] = [
    Duration::from_secs(3),
    Duration::from_secs(10),
    Duration::from_secs(20),
];

/// What the run loop does when [`Reconnect::deadline`] comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Send ICE-restart re-offer number `attempt` (from 1), `after` the media went away.
    Restart { attempt: u32, after: Duration },
    /// The window passed without the media coming back: the call ends as lost.
    GiveUp { after: Duration },
    /// Nothing yet.
    Wait,
}

/// One call's reconnection: whether it may reconnect at all, and the window while it does.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Reconnect {
    /// A 1:1 call (a meeting rejoins instead).
    on: bool,
    /// The media connected once: a call that never connected ends as before.
    connected: bool,
    /// When the media went away; `None` while it is up.
    since: Option<Instant>,
    /// Restarts due so far in this window (sent or skipped).
    tried: usize,
    /// The id of our latest ICE-restart re-offer whose answer or refusal has not come back.
    restart: Option<u64>,
}

impl Reconnect {
    /// `direct`: a 1:1 call (not a meeting or group call).
    pub fn new(direct: bool) -> Self {
        Reconnect {
            on: direct,
            ..Default::default()
        }
    }

    /// A call's reconnection: a 1:1 call, and any answered ring (`adopted`: a group call, or a
    /// call answered as a meeting participant), restart ICE; a meeting we joined rejoins instead.
    /// Answered calls had no recovery at all before the re-offers kept the session's SDP version
    /// (an ICE restart labelled `sdp-ngc-1.0` on a `sdp-ngc-0.5` session ended the call).
    pub fn for_call(meeting: bool, adopted: bool) -> Self {
        Self::new(!meeting || adopted)
    }

    /// The media went away at `now` (ICE `Disconnected` or `Failed`): opens the window, when the
    /// call may reconnect, its media connected before and no window is open yet. True when it
    /// opened.
    pub fn lost(&mut self, now: Instant) -> bool {
        if !self.on || !self.connected || self.since.is_some() {
            return false;
        }
        self.since = Some(now);
        self.tried = 0;
        true
    }

    /// The media is connected at `now`: the window closes. How long the media was away, when a
    /// window was open.
    pub fn back(&mut self, now: Instant) -> Option<Duration> {
        self.connected = true;
        self.restart = None;
        self.since.take().map(|s| now.saturating_duration_since(s))
    }

    /// Whether webrtc-rs's `Failed` at `now` is waited out: a 1:1 call whose media connected
    /// before, inside its window (or opening one now).
    pub fn waits(&self, now: Instant) -> bool {
        self.on
            && self.connected
            && self
                .since
                .is_none_or(|s| now.saturating_duration_since(s) < RECONNECT_WINDOW)
    }

    /// A window is open.
    pub fn active(&self) -> bool {
        self.since.is_some()
    }

    /// When the next step is due: the next restart, or the window's end.
    pub fn deadline(&self) -> Option<Instant> {
        let since = self.since?;
        let next = RESTARTS
            .get(self.tried)
            .copied()
            .unwrap_or(RECONNECT_WINDOW)
            .min(RECONNECT_WINDOW);
        Some(since + next)
    }

    /// What to do at `now`: a restart that is due (counted as tried whether or not it goes out),
    /// the end of the window, or nothing.
    pub fn step(&mut self, now: Instant) -> Step {
        let Some(since) = self.since else {
            return Step::Wait;
        };
        let after = now.saturating_duration_since(since);
        if after >= RECONNECT_WINDOW {
            return Step::GiveUp { after };
        }
        match RESTARTS.get(self.tried) {
            Some(at) if after >= *at => {
                self.tried += 1;
                Step::Restart {
                    attempt: self.tried as u32,
                    after,
                }
            }
            _ => Step::Wait,
        }
    }

    /// Our ICE-restart re-offer `id` went out.
    pub fn sent(&mut self, id: u64) {
        self.restart = Some(id);
    }

    /// Re-offer `id` was answered, refused or failed: true when it was our latest ICE restart
    /// (it is then done with).
    pub fn settled(&mut self, id: u64) -> bool {
        self.restart.take_if(|r| *r == id).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    /// A 1:1 call whose media connected at `t0`.
    fn connected(t0: Instant) -> Reconnect {
        let mut r = Reconnect::new(true);
        assert_eq!(r.back(t0), None, "no window was open");
        r
    }

    #[test]
    fn a_lost_1_1_call_restarts_at_3_10_and_20_s_then_gives_up_at_60_s() {
        // Live 2026-12-15 13:12:53: Disconnected; Failed 25 s later ended the call at once.
        let t0 = Instant::now();
        let mut r = connected(t0);
        let lost = t0 + s(66);
        assert!(r.lost(lost));
        assert!(r.active());
        assert_eq!(r.deadline(), Some(lost + s(3)));
        assert_eq!(r.step(lost + s(1)), Step::Wait, "the grace first");
        assert_eq!(
            r.step(lost + s(3)),
            Step::Restart {
                attempt: 1,
                after: s(3)
            }
        );
        assert_eq!(r.deadline(), Some(lost + s(10)));
        assert_eq!(r.step(lost + s(9)), Step::Wait);
        assert_eq!(
            r.step(lost + s(10)),
            Step::Restart {
                attempt: 2,
                after: s(10)
            }
        );
        assert_eq!(r.deadline(), Some(lost + s(20)));
        assert_eq!(
            r.step(lost + s(21)),
            Step::Restart {
                attempt: 3,
                after: s(21)
            }
        );
        // No restart left: the next step is the window's end.
        assert_eq!(r.deadline(), Some(lost + RECONNECT_WINDOW));
        assert_eq!(r.step(lost + s(59)), Step::Wait);
        assert_eq!(
            r.step(lost + RECONNECT_WINDOW),
            Step::GiveUp {
                after: RECONNECT_WINDOW
            }
        );
    }

    #[test]
    fn webrtc_s_failed_is_waited_out_inside_the_window_only() {
        // webrtc-rs says Failed 25 s after Disconnected: the call goes on reconnecting.
        let t0 = Instant::now();
        let mut r = connected(t0);
        let lost = t0 + s(10);
        r.lost(lost);
        assert!(r.waits(lost + s(25)));
        assert!(r.waits(lost + RECONNECT_WINDOW - Duration::from_millis(1)));
        assert!(!r.waits(lost + RECONNECT_WINDOW));
    }

    #[test]
    fn failed_with_no_disconnected_before_it_still_opens_the_window() {
        let t0 = Instant::now();
        let mut r = connected(t0);
        assert!(r.waits(t0 + s(5)), "no window yet: it opens now");
        assert!(r.lost(t0 + s(5)));
        assert_eq!(r.deadline(), Some(t0 + s(8)));
    }

    #[test]
    fn media_back_closes_the_window_and_says_how_long_it_was_away() {
        let t0 = Instant::now();
        let mut r = connected(t0);
        r.lost(t0 + s(30));
        assert!(matches!(
            r.step(t0 + s(33)),
            Step::Restart { attempt: 1, .. }
        ));
        r.sent(7);
        assert_eq!(r.back(t0 + s(35)), Some(s(5)));
        assert!(!r.active());
        assert_eq!(r.deadline(), None);
        assert_eq!(r.step(t0 + s(200)), Step::Wait);
        assert!(!r.settled(7), "the window closed: its restart is done with");
        // A later loss starts over, with every restart again.
        assert!(r.lost(t0 + s(100)));
        assert_eq!(r.deadline(), Some(t0 + s(103)));
        assert!(matches!(
            r.step(t0 + s(103)),
            Step::Restart { attempt: 1, .. }
        ));
    }

    #[test]
    fn a_second_loss_report_keeps_the_window_it_opened() {
        // Disconnected, then Failed: the window counts from the first.
        let t0 = Instant::now();
        let mut r = connected(t0);
        assert!(r.lost(t0 + s(10)));
        assert!(!r.lost(t0 + s(35)));
        assert_eq!(
            r.step(t0 + s(70)),
            Step::GiveUp {
                after: RECONNECT_WINDOW
            }
        );
    }

    #[test]
    fn a_meeting_never_opens_a_window_and_never_waits_out_failed() {
        // A meeting (or group call) rejoins on its own instead (`ending::connection_lost`).
        let t0 = Instant::now();
        let mut r = Reconnect::new(false);
        r.back(t0);
        assert!(!r.lost(t0 + s(1)));
        assert!(!r.active());
        assert!(!r.waits(t0 + s(26)));
        assert_eq!(r.deadline(), None);
    }

    #[test]
    fn an_answered_group_call_restarts_ice_but_a_joined_meeting_does_not() {
        // meetings #4 / one-to-one #5: an answered group (or participant) call dropped for good on
        // the first network blip.
        let t0 = Instant::now();
        let mut answered = Reconnect::for_call(true, true);
        answered.back(t0);
        assert!(answered.lost(t0 + s(1)));
        assert!(answered.waits(t0 + s(26)));
        let mut joined = Reconnect::for_call(true, false);
        joined.back(t0);
        assert!(!joined.lost(t0 + s(1)), "a joined meeting rejoins instead");
        let mut direct = Reconnect::for_call(false, false);
        direct.back(t0);
        assert!(direct.lost(t0 + s(1)));
    }

    #[test]
    fn a_call_whose_media_never_connected_ends_as_before() {
        let t0 = Instant::now();
        let mut r = Reconnect::new(true);
        assert!(!r.lost(t0));
        assert!(!r.waits(t0 + s(25)));
    }

    #[test]
    fn only_our_latest_restart_settles() {
        let mut r = Reconnect::new(true);
        r.sent(3);
        assert!(!r.settled(2), "another re-offer of ours (camera, hold)");
        assert!(r.settled(3));
        assert!(!r.settled(3), "settled once");
    }

    #[test]
    fn a_late_timer_skips_to_the_restart_that_is_due() {
        // The loop was busy past two restart times: one goes now, the next at its own time.
        let t0 = Instant::now();
        let mut r = connected(t0);
        r.lost(t0);
        assert!(matches!(
            r.step(t0 + s(12)),
            Step::Restart { attempt: 1, .. }
        ));
        assert!(matches!(
            r.step(t0 + s(12)),
            Step::Restart { attempt: 2, .. }
        ));
        assert_eq!(r.step(t0 + s(12)), Step::Wait);
    }
}
