//! Keeps a device's error callback from flooding the log. cpal reports a stream's errors only
//! to a callback, and a PulseAudio ALSA plug can report the same `snd_pcm_avail_delay` I/O
//! error hundreds of times in a millisecond when a stream opens, then play on without a fault.
//! The first error of a stream is logged at once, the rest are counted, a count goes to the
//! log every [`SUMMARY_EVERY`] while they keep coming, and the rest when the stream closes, so
//! a device that really keeps failing stays visible.

use std::fmt::Display;
use std::time::{Duration, Instant};

/// How often a stream that keeps failing gets another log line.
pub const SUMMARY_EVERY: Duration = Duration::from_secs(5 * 60);

/// What to do with one error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    /// The first error of the stream: log it.
    First,
    /// Errors kept quiet since the last line, this one included: log the count.
    Summary(u64),
    /// Already covered by a line: say nothing.
    Quiet,
}

/// The counting behind [`StreamErrorLog`], with the clock passed in.
#[derive(Debug)]
pub struct ErrorLimiter {
    every: Duration,
    last_logged: Option<Instant>,
    pending: u64,
}

impl ErrorLimiter {
    pub fn new(every: Duration) -> Self {
        Self {
            every,
            last_logged: None,
            pending: 0,
        }
    }

    /// Records an error seen at `now`.
    pub fn note(&mut self, now: Instant) -> Note {
        let Some(last) = self.last_logged else {
            self.last_logged = Some(now);
            return Note::First;
        };
        self.pending += 1;
        if now.saturating_duration_since(last) >= self.every {
            self.last_logged = Some(now);
            Note::Summary(std::mem::take(&mut self.pending))
        } else {
            Note::Quiet
        }
    }

    /// The errors no line has counted yet, once, for the line written when the stream closes.
    pub fn finish(&mut self) -> Option<u64> {
        match std::mem::take(&mut self.pending) {
            0 => None,
            n => Some(n),
        }
    }
}

/// The error callback state of one stream. Move it into the callback: it is dropped, and writes
/// its last count, when the stream closes.
#[derive(Debug)]
pub struct StreamErrorLog {
    what: &'static str,
    limiter: ErrorLimiter,
}

impl StreamErrorLog {
    /// `what` names the stream in the log, for example `devices: output stream`.
    pub fn new(what: &'static str) -> Self {
        Self {
            what,
            limiter: ErrorLimiter::new(SUMMARY_EVERY),
        }
    }

    pub fn report(&mut self, err: &impl Display) {
        match self.limiter.note(Instant::now()) {
            Note::First => tracing::warn!(%err, "{} error", self.what),
            Note::Summary(count) => {
                tracing::warn!(count, last = %err, "{} still failing", self.what)
            }
            Note::Quiet => {}
        }
    }
}

impl Drop for StreamErrorLog {
    fn drop(&mut self) {
        if let Some(count) = self.limiter.finish() {
            tracing::warn!(count, "{} closed after more errors", self.what);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVERY: Duration = Duration::from_secs(60);

    fn at(start: Instant, secs: u64) -> Instant {
        start + Duration::from_secs(secs)
    }

    #[test]
    fn first_error_is_logged_and_a_burst_after_it_is_quiet() {
        let t0 = Instant::now();
        let mut l = ErrorLimiter::new(EVERY);
        assert_eq!(l.note(t0), Note::First);
        for _ in 0..358 {
            assert_eq!(l.note(t0), Note::Quiet);
        }
    }

    #[test]
    fn a_stream_that_keeps_failing_gets_a_count_every_interval() {
        let t0 = Instant::now();
        let mut l = ErrorLimiter::new(EVERY);
        assert_eq!(l.note(t0), Note::First);
        assert_eq!(l.note(at(t0, 10)), Note::Quiet);
        assert_eq!(l.note(at(t0, 59)), Note::Quiet);
        // Two quiet ones plus this one.
        assert_eq!(l.note(at(t0, 60)), Note::Summary(3));
        // The interval counts from the last line, not from the first error.
        assert_eq!(l.note(at(t0, 100)), Note::Quiet);
        assert_eq!(l.note(at(t0, 120)), Note::Summary(2));
    }

    #[test]
    fn finish_hands_over_what_no_line_counted_once() {
        let t0 = Instant::now();
        let mut l = ErrorLimiter::new(EVERY);
        assert_eq!(l.finish(), None);
        l.note(t0);
        assert_eq!(l.finish(), None, "the first error was logged itself");
        l.note(t0);
        l.note(t0);
        assert_eq!(l.finish(), Some(2));
        assert_eq!(l.finish(), None);
    }

    #[test]
    fn a_summary_resets_the_count_for_finish() {
        let t0 = Instant::now();
        let mut l = ErrorLimiter::new(EVERY);
        l.note(t0);
        assert_eq!(l.note(at(t0, 61)), Note::Summary(1));
        assert_eq!(l.finish(), None);
    }

    #[test]
    fn a_clock_that_goes_back_does_not_panic_or_log() {
        let t0 = Instant::now();
        let mut l = ErrorLimiter::new(EVERY);
        l.note(at(t0, 100));
        assert_eq!(l.note(t0), Note::Quiet);
    }
}
