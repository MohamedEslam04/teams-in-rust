//! The log of a long-lived connection: the two Trouter websockets (notifications, and the calling
//! pushes). Each connection attempt writes its steps with their timings (`debug`), the outcome
//! at `info` (up) or `warn` (down, with the close code and reason, and the wait before the next
//! attempt), and every 10 minutes one `info` summary line:
//!
//! ```text
//! INFO teams_proto::linklog: trouter up attempt=1 ms=842 steps="allocate=120 handshake=90 websocket=210"
//! WARN teams_proto::linklog: trouter down reason=closed close="code=1006 reason=-" up_s=1830 messages=212
//! WARN teams_proto::linklog: trouter retry attempt=1 wait_s=1
//! INFO teams_proto::linklog: trouter summary window_s=600 connected_s=598 messages=42 reconnects=0 state=up
//! ```
//!
//! Only counts, timings and the close frame's code and reason (through [`crate::logsafe::text`])
//! go in: no payload, no token, no URL (the allocation and the socket address carry secrets).

use crate::logsafe;
use std::time::{Duration, Instant};

/// How long the summary window is.
const WINDOW: Duration = Duration::from_secs(600);

/// One connection's log state. The connection loop owns it and calls it in the order a
/// connection goes: [`Link::attempt`], [`Link::step`]s, [`Link::up`], [`Link::message`]s and
/// [`Link::tick`]s, then [`Link::down`] and [`Link::retry`].
pub struct Link {
    name: &'static str,
    /// Attempts since the last time the connection came up.
    attempts: u32,
    /// Set by [`Link::attempt`]: when it began and when the last step ended.
    began: Instant,
    mark: Instant,
    steps: Vec<(&'static str, u64)>,
    /// While up: when the session began, and until when its time is in the window's total.
    session: Option<(Instant, Instant)>,
    session_messages: u64,
    ever_up: bool,
    close: Option<String>,
    window_start: Instant,
    window_connected: Duration,
    window_messages: u64,
    window_reconnects: u64,
}

impl Link {
    pub fn new(name: &'static str) -> Link {
        let now = Instant::now();
        Link {
            name,
            attempts: 0,
            began: now,
            mark: now,
            steps: Vec::new(),
            session: None,
            session_messages: 0,
            ever_up: false,
            close: None,
            window_start: now,
            window_connected: Duration::ZERO,
            window_messages: 0,
            window_reconnects: 0,
        }
    }

    /// A new connection attempt begins.
    pub fn attempt(&mut self) {
        self.attempts += 1;
        self.began = Instant::now();
        self.mark = self.began;
        self.steps.clear();
        self.close = None;
        tracing::debug!(
            link = self.name,
            attempt = self.attempts,
            "{} connecting",
            self.name
        );
    }

    /// A step of the attempt (`allocate`, `handshake`, `websocket`) is done; its time is the
    /// time since the step before.
    pub fn step(&mut self, step: &'static str) {
        let now = Instant::now();
        let ms = ms(now.saturating_duration_since(self.mark));
        self.mark = now;
        self.steps.push((step, ms));
        tracing::debug!(link = self.name, step, ms, "{} step", self.name);
    }

    /// The connection is up: the server's `connect` frame came.
    pub fn up(&mut self) {
        let now = Instant::now();
        if self.ever_up {
            self.window_reconnects += 1;
        }
        self.ever_up = true;
        self.session = Some((now, now));
        self.session_messages = 0;
        let total = ms(now.saturating_duration_since(self.began));
        tracing::info!(
            link = self.name,
            attempt = self.attempts,
            ms = total,
            steps = %steps_text(&self.steps),
            "{} up",
            self.name
        );
        self.attempts = 0;
    }

    /// A message of the server was handled.
    pub fn message(&mut self) {
        self.session_messages += 1;
        self.window_messages += 1;
    }

    /// Notes how the server ended the connection, for [`Link::down`]: a [`close_note`], or
    /// another short text (`socket.io disconnect frame`).
    pub fn closed_by(&mut self, note: impl Into<String>) {
        self.close = Some(note.into());
    }

    /// Called now and then while up (the keep-alive ping): writes the summary when its window
    /// is over.
    pub fn tick(&mut self) {
        if let Some(line) = self.summary(Instant::now()) {
            tracing::info!(link = self.name, "{line}");
        }
    }

    /// The connection ended, with `reason` (what the loop returned).
    pub fn down(&mut self, reason: &str) {
        let now = Instant::now();
        self.account(now);
        let up_s = self.session.take().map_or(0, |(began, _)| {
            now.saturating_duration_since(began).as_secs()
        });
        let close = self.close.take().unwrap_or_else(|| "-".to_owned());
        tracing::warn!(
            link = self.name,
            reason = %logsafe::text(reason),
            close = %close,
            up_s,
            messages = self.session_messages,
            "{} down",
            self.name
        );
        self.session_messages = 0;
        if let Some(line) = self.summary(now) {
            tracing::info!(link = self.name, "{line}");
        }
    }

    /// The next attempt comes after `wait`.
    pub fn retry(&self, wait: Duration) {
        tracing::warn!(
            link = self.name,
            attempt = self.attempts + 1,
            wait_s = wait.as_secs(),
            "{} retry",
            self.name
        );
    }

    /// The time up since the last accounting goes into the window.
    fn account(&mut self, now: Instant) {
        if let Some((_, counted)) = &mut self.session {
            self.window_connected += now.saturating_duration_since(*counted);
            *counted = now;
        }
    }

    /// The summary line of the window when it is over (and a new window starts).
    fn summary(&mut self, now: Instant) -> Option<String> {
        if now.saturating_duration_since(self.window_start) < WINDOW {
            return None;
        }
        self.account(now);
        let line = format!(
            "{} summary window_s={} connected_s={} messages={} reconnects={} state={}",
            self.name,
            now.saturating_duration_since(self.window_start).as_secs(),
            self.window_connected.as_secs(),
            self.window_messages,
            self.window_reconnects,
            if self.session.is_some() { "up" } else { "down" },
        );
        self.window_start = now;
        self.window_connected = Duration::ZERO;
        self.window_messages = 0;
        self.window_reconnects = 0;
        Some(line)
    }
}

fn ms(d: Duration) -> u64 {
    d.as_millis() as u64
}

/// `allocate=120 handshake=90`.
fn steps_text(steps: &[(&'static str, u64)]) -> String {
    steps
        .iter()
        .map(|(name, ms)| format!("{name}={ms}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// How the server ended a connection: `code=1006 reason=...` for a close frame (the reason is a
/// server's text, shortened and masked), `no close frame` when the stream just ended.
pub fn close_note(frame: Option<(u16, &str)>) -> String {
    match frame {
        Some((code, reason)) => {
            let reason = logsafe::text(reason);
            let reason = if reason.is_empty() { "-" } else { &reason };
            format!("code={code} reason={reason}")
        }
        None => "no close frame".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(link: &Link, secs: u64) -> Instant {
        link.window_start + Duration::from_secs(secs)
    }

    #[test]
    fn a_close_frame_is_logged_with_its_code_and_a_short_reason() {
        assert_eq!(
            close_note(Some((1000, "normal"))),
            "code=1000 reason=normal"
        );
        assert_eq!(close_note(Some((1006, ""))), "code=1006 reason=-");
        assert_eq!(close_note(None), "no close frame");
        let long = close_note(Some((1011, &"x ".repeat(300))));
        assert!(long.len() < 240 && long.ends_with("..."), "{long}");
        assert_eq!(
            close_note(Some((4000, "Bearer abc123"))),
            "code=4000 reason=Bearer <secret>"
        );
    }

    #[test]
    fn the_steps_are_written_as_name_and_milliseconds() {
        assert_eq!(
            steps_text(&[("allocate", 120), ("handshake", 90)]),
            "allocate=120 handshake=90"
        );
        assert_eq!(steps_text(&[]), "");
    }

    #[test]
    fn there_is_no_summary_before_the_window_is_over() {
        let mut l = Link::new("trouter");
        assert_eq!(l.summary(at(&l, 599)), None);
    }

    #[test]
    fn the_summary_counts_connected_time_messages_and_reconnects_then_starts_over() {
        let mut l = Link::new("trouter");
        let t0 = l.window_start;
        // Up from the start, 3 messages, down at 200 s, up again at 300 s (a reconnect).
        l.session = Some((t0, t0));
        l.ever_up = true;
        for _ in 0..3 {
            l.message();
        }
        l.account(t0 + Duration::from_secs(200));
        let again = t0 + Duration::from_secs(300);
        l.session = Some((again, again));
        l.window_reconnects += 1;
        l.message();
        let secs = |n| t0 + Duration::from_secs(n);
        assert_eq!(
            l.summary(secs(600)).as_deref(),
            Some("trouter summary window_s=600 connected_s=500 messages=4 reconnects=1 state=up")
        );
        // A new window: nothing yet, then only what happens in it.
        assert_eq!(l.summary(secs(700)), None);
        assert_eq!(
            l.summary(secs(1200)).as_deref(),
            Some("trouter summary window_s=600 connected_s=600 messages=0 reconnects=0 state=up")
        );
    }

    #[test]
    fn a_connection_that_is_down_says_so() {
        let mut l = Link::new("calling trouter");
        assert_eq!(
            l.summary(at(&l, 600)).as_deref(),
            Some(
                "calling trouter summary window_s=600 connected_s=0 messages=0 reconnects=0 state=down"
            )
        );
    }

    #[test]
    fn the_first_connection_is_not_a_reconnect_the_second_is() {
        let mut l = Link::new("trouter");
        l.attempt();
        l.step("allocate");
        l.up();
        assert_eq!(l.window_reconnects, 0);
        assert_eq!(
            l.attempts, 0,
            "an attempt that came up starts the count over"
        );
        l.down("closed");
        l.attempt();
        l.attempt();
        l.up();
        assert_eq!(l.window_reconnects, 1);
        assert_eq!(l.steps.len(), 0);
    }

    #[test]
    fn a_close_note_is_used_once_and_the_session_count_starts_over() {
        let mut l = Link::new("trouter");
        l.attempt();
        l.up();
        l.message();
        l.closed_by(close_note(Some((1006, ""))));
        assert!(l.close.is_some());
        l.down("closed");
        assert!(l.close.is_none());
        assert_eq!(l.session_messages, 0);
        assert_eq!(l.window_messages, 1);
    }
}
