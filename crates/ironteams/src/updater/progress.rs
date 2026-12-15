//! The download's progress as Settings shows it: the bytes so far, a speed averaged over the last
//! few seconds, the time left at that speed, and whether the network has gone quiet. Pure: the
//! caller passes the time in, so the tests need no clock.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// The speed is the average over this much of the latest download time.
pub const SPEED_WINDOW: Duration = Duration::from_secs(4);
/// The speed and the time left change at most this often, so they can be read.
pub const SPEED_EVERY: Duration = Duration::from_secs(1);
/// No new bytes for this long: "Waiting for the network…".
pub const NETWORK_WAIT: Duration = Duration::from_secs(10);
/// The progress reaches the window at most this often (4 times a second).
pub const UI_EVERY: Duration = Duration::from_millis(250);
/// Samples closer together than this are not kept: one per chunk would be thousands a second.
const SAMPLE_EVERY: Duration = Duration::from_millis(100);

/// One look at a running download.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Transfer {
    /// Bytes on disk so far, a resumed part included.
    pub done: u64,
    /// The size of the package, from the feed.
    pub total: u64,
    /// Bytes a second over the last few seconds; 0 while not known.
    pub per_sec: u64,
    /// Seconds left at that speed; `None` while not known.
    pub secs_left: Option<u64>,
}

impl Transfer {
    /// The share done, 0 to 100.
    pub fn percent(&self) -> u8 {
        todo!("not implemented yet")
    }
}

/// Turns the byte counts of a download into [`Transfer`]s.
#[derive(Debug)]
pub struct Meter {
    done: u64,
    total: u64,
    /// When the count last changed (or the meter started).
    last_byte: Instant,
    /// A failed attempt said the network is gone; the next new byte clears it.
    no_network: bool,
    /// (time, bytes) samples, oldest first: the speed is measured from the oldest one kept.
    samples: VecDeque<(Instant, u64)>,
    /// The speed shown, and when it was worked out.
    speed: Option<(Instant, u64)>,
    /// When the window last got a [`Transfer`].
    last_shown: Option<Instant>,
}

impl Meter {
    pub fn new(now: Instant) -> Meter {
        Meter {
            done: 0,
            total: 0,
            last_byte: now,
            no_network: false,
            samples: VecDeque::new(),
            speed: None,
            last_shown: None,
        }
    }

    /// `done` of `total` bytes are on disk at `now`. Fewer than before: the download started over.
    pub fn bytes(&mut self, now: Instant, done: u64, total: u64) {
        let _ = (now, done, total, SAMPLE_EVERY);
        todo!("not implemented yet")
    }

    /// An attempt failed for want of a network: "Waiting for the network…" at once, not only
    /// after [`NETWORK_WAIT`].
    pub fn no_network(&mut self) {
        todo!("not implemented yet")
    }

    /// No new bytes for [`NETWORK_WAIT`], or an attempt failed since the last new byte.
    pub fn waiting(&self, now: Instant) -> bool {
        let _ = now;
        todo!("not implemented yet")
    }

    /// The download at `now`. The speed is worked out again at most every [`SPEED_EVERY`], over
    /// the last [`SPEED_WINDOW`].
    pub fn transfer(&mut self, now: Instant) -> Transfer {
        let _ = now;
        todo!("not implemented yet")
    }

    /// Whether the window may get a new [`Transfer`] at `now` (at most every [`UI_EVERY`]); a
    /// `true` counts as shown.
    pub fn due(&mut self, now: Instant) -> bool {
        let _ = now;
        todo!("not implemented yet")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1_000_000;

    fn at(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    #[test]
    fn the_speed_is_the_average_of_the_last_seconds_and_gives_the_time_left() {
        let t0 = Instant::now();
        let mut m = Meter::new(t0);
        for s in 0..=4 {
            m.bytes(at(t0, s * 1000), s * MB, 88 * MB);
        }
        let t = m.transfer(at(t0, 4000));
        assert_eq!(t.done, 4 * MB);
        assert_eq!(t.total, 88 * MB);
        assert_eq!(t.per_sec, MB);
        assert_eq!(t.secs_left, Some(84));
        assert_eq!(t.percent(), 4);
    }

    #[test]
    fn nothing_is_known_in_the_first_second() {
        let t0 = Instant::now();
        let mut m = Meter::new(t0);
        m.bytes(t0, 0, 10 * MB);
        m.bytes(at(t0, 500), MB, 10 * MB);
        let t = m.transfer(at(t0, 500));
        assert_eq!((t.done, t.per_sec, t.secs_left), (MB, 0, None));
    }

    #[test]
    fn the_speed_follows_the_last_seconds_only() {
        // 10 MB/s for 5 s, then 1 MB/s for 5 s.
        let t0 = Instant::now();
        let mut m = Meter::new(t0);
        for s in 0..=5 {
            m.bytes(at(t0, s * 1000), s * 10 * MB, 100 * MB);
        }
        assert_eq!(m.transfer(at(t0, 5000)).per_sec, 10 * MB);
        for s in 6..=10 {
            m.bytes(at(t0, s * 1000), 50 * MB + (s - 5) * MB, 100 * MB);
        }
        let t = m.transfer(at(t0, 10_000));
        assert_eq!(t.per_sec, MB, "the fast seconds have left the window");
        assert_eq!(t.secs_left, Some(45));
    }

    #[test]
    fn the_speed_changes_at_most_once_a_second_but_the_bytes_always() {
        let t0 = Instant::now();
        let mut m = Meter::new(t0);
        m.bytes(t0, 0, 100 * MB);
        m.bytes(at(t0, 2000), 2 * MB, 100 * MB);
        assert_eq!(m.transfer(at(t0, 2000)).per_sec, MB);
        m.bytes(at(t0, 2500), 7 * MB, 100 * MB);
        let t = m.transfer(at(t0, 2500));
        assert_eq!(t.done, 7 * MB, "the bytes are always current");
        assert_eq!(t.per_sec, MB, "the speed waits for its second");
        assert_eq!(m.transfer(at(t0, 3000)).per_sec, 7 * MB / 3);
    }

    #[test]
    fn no_bytes_for_a_while_is_waiting_for_the_network_and_new_bytes_end_it() {
        let t0 = Instant::now();
        let mut m = Meter::new(t0);
        m.bytes(t0, MB, 10 * MB);
        assert!(!m.waiting(at(t0, 9_999)));
        assert!(m.waiting(at(t0, 10_000)));
        // The same count again is no news.
        m.bytes(at(t0, 11_000), MB, 10 * MB);
        assert!(m.waiting(at(t0, 11_000)));
        m.bytes(at(t0, 12_000), 2 * MB, 10 * MB);
        assert!(!m.waiting(at(t0, 12_000)), "back as soon as bytes come");
        // A failed attempt says so at once.
        m.no_network();
        assert!(m.waiting(at(t0, 12_001)));
        m.bytes(at(t0, 13_000), 3 * MB, 10 * MB);
        assert!(!m.waiting(at(t0, 13_000)));
    }

    #[test]
    fn the_speed_drops_to_nothing_when_the_bytes_stop() {
        let t0 = Instant::now();
        let mut m = Meter::new(t0);
        m.bytes(t0, 0, 10 * MB);
        m.bytes(at(t0, 1000), MB, 10 * MB);
        assert_eq!(m.transfer(at(t0, 1000)).per_sec, MB);
        let t = m.transfer(at(t0, 6000));
        assert_eq!((t.per_sec, t.secs_left), (0, None));
        assert_eq!(t.done, MB, "what is on disk stays");
    }

    #[test]
    fn a_download_that_starts_over_measures_from_the_new_start() {
        let t0 = Instant::now();
        let mut m = Meter::new(t0);
        m.bytes(t0, 0, 10 * MB);
        m.bytes(at(t0, 2000), 6 * MB, 10 * MB);
        assert_eq!(m.transfer(at(t0, 2000)).per_sec, 3 * MB);
        // The server ignored the resume: the file comes again from its first byte.
        m.bytes(at(t0, 2100), 0, 10 * MB);
        let t = m.transfer(at(t0, 2100));
        assert_eq!((t.done, t.per_sec, t.secs_left), (0, 0, None));
        m.bytes(at(t0, 4100), 4 * MB, 10 * MB);
        assert_eq!(m.transfer(at(t0, 4100)).per_sec, 2 * MB);
    }

    #[test]
    fn a_resumed_download_counts_only_the_new_bytes_for_the_speed() {
        let t0 = Instant::now();
        let mut m = Meter::new(t0);
        // 60 MB were on disk from an earlier run.
        m.bytes(t0, 60 * MB, 88 * MB);
        m.bytes(at(t0, 2000), 62 * MB, 88 * MB);
        let t = m.transfer(at(t0, 2000));
        assert_eq!(t.per_sec, MB);
        assert_eq!(t.secs_left, Some(26));
        assert_eq!(t.percent(), 70);
    }

    #[test]
    fn the_window_hears_at_most_four_times_a_second() {
        let t0 = Instant::now();
        let mut m = Meter::new(t0);
        assert!(m.due(t0));
        assert!(!m.due(at(t0, 100)));
        assert!(!m.due(at(t0, 249)));
        assert!(m.due(at(t0, 250)));
        assert!(!m.due(at(t0, 400)));
        assert!(m.due(at(t0, 500)));
    }

    #[test]
    fn the_percent_is_whole_and_never_past_100() {
        let t = |done, total| Transfer {
            done,
            total,
            ..Transfer::default()
        };
        assert_eq!(t(0, 0).percent(), 0);
        assert_eq!(t(64, 88).percent(), 72);
        assert_eq!(t(88, 88).percent(), 100);
        assert_eq!(t(90, 88).percent(), 100);
    }
}
