//! Breakout rooms as the call window shows them: the room we are in (its name and the time it
//! has left), "Return to main meeting" when the organizer allows it, a move under way ("Moving
//! you to Room 1 in 5 s"), and an open room we may join ourselves ("Join room").
//!
//! The live driver finds the moves (`live/breakout.rs`, from `calling::signaling::breakout`) and
//! reports them as [`super::Event::Breakout`]; this is the window's state of them, so it is unit tested.

use super::clock;
use std::time::{Duration, Instant};

/// The main meeting, as a move names it.
pub const MAIN_MEETING: &str = "the main meeting";

/// What the driver says about breakout rooms (each event says all of it).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoomNews {
    /// The room we are in; empty in the main meeting.
    pub room: String,
    /// We may go back to the main meeting ourselves.
    pub can_return: bool,
    /// The room's time left as it was read (the window counts down from it).
    pub left: Option<Duration>,
    /// A move under way: where to (a room's name or [`MAIN_MEETING`]) and how long until it goes.
    pub moving: Option<(String, Duration)>,
    /// An open room we may join ourselves ("Join room"); empty for none.
    pub offer: String,
}

/// The window's breakout state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rooms {
    pub room: String,
    pub can_return: bool,
    pub ends_at: Option<Instant>,
    pub moving: Option<(String, Instant)>,
    pub offer: String,
}

impl Rooms {
    /// Takes the driver's news at `now`. Returns whether anything changed.
    pub fn apply(&mut self, news: RoomNews, now: Instant) -> bool {
        let next = Rooms {
            room: news.room,
            can_return: news.can_return,
            ends_at: news.left.map(|d| now + d),
            moving: news.moving.map(|(to, d)| (to, now + d)),
            offer: news.offer,
        };
        if *self == next {
            return false;
        }
        *self = next;
        true
    }

    /// The room's time left (`mm:ss`), or empty when it has no timer.
    pub fn left(&self, now: Instant) -> String {
        self.ends_at
            .map(|end| clock(end.saturating_duration_since(now)))
            .unwrap_or_default()
    }

    /// The notice of a move under way, or `None`.
    pub fn moving_text(&self, now: Instant) -> Option<String> {
        let (to, at) = self.moving.as_ref()?;
        let secs = at.saturating_duration_since(now).as_secs_f32().ceil() as u64;
        Some(if secs == 0 {
            format!("Moving you to {to}…")
        } else {
            format!("Moving you to {to} in {secs} s…")
        })
    }
}

impl super::CallModel {
    /// "Join room" or "Return to main meeting": sent while the call runs and the window offers
    /// it (a room to join, or a room we may leave).
    pub(super) fn breakout_control(&mut self, c: super::Control) -> Option<super::Control> {
        let offered = match c {
            super::Control::JoinRoom => !self.breakout.offer.is_empty(),
            super::Control::ReturnToMain => self.breakout.can_return,
            _ => false,
        };
        (self.phase.active() && offered).then_some(c)
    }
}

/// The notice once a move went through.
pub fn moved_text(room: Option<&str>) -> String {
    match room {
        Some(r) => format!("You've been moved to {r}."),
        None => "You're back in the main meeting.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_room_counts_its_time_down_and_a_move_counts_to_zero() {
        let t0 = Instant::now();
        let mut r = Rooms::default();
        assert!(r.apply(
            RoomNews {
                room: "Room 1".into(),
                can_return: true,
                left: Some(Duration::from_secs(600)),
                ..Default::default()
            },
            t0,
        ));
        assert_eq!(r.left(t0), "10:00");
        assert_eq!(r.left(t0 + Duration::from_secs(61)), "08:59");
        assert_eq!(r.left(t0 + Duration::from_secs(900)), "00:00");
        assert_eq!(r.moving_text(t0), None);
        assert!(r.apply(
            RoomNews {
                moving: Some((MAIN_MEETING.into(), Duration::from_secs(5))),
                ..Default::default()
            },
            t0,
        ));
        assert_eq!(r.room, "");
        assert_eq!(r.left(t0), "");
        assert_eq!(
            r.moving_text(t0 + Duration::from_millis(1500)).as_deref(),
            Some("Moving you to the main meeting in 4 s…")
        );
        assert_eq!(
            r.moving_text(t0 + Duration::from_secs(9)).as_deref(),
            Some("Moving you to the main meeting…")
        );
    }

    #[test]
    fn the_same_news_twice_changes_nothing() {
        let t0 = Instant::now();
        let mut r = Rooms::default();
        assert!(!r.apply(RoomNews::default(), t0));
        let offer = RoomNews {
            offer: "Room 2".into(),
            ..Default::default()
        };
        assert!(r.apply(offer.clone(), t0));
        assert!(!r.apply(offer, t0));
    }

    #[test]
    fn a_finished_move_says_where_we_are() {
        assert_eq!(moved_text(Some("Room 1")), "You've been moved to Room 1.");
        assert_eq!(moved_text(None), "You're back in the main meeting.");
    }
}
