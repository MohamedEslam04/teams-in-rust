//! Breakout rooms in a live meeting, the participant side: the run loop hands the pushes here
//! ([`Rooms`]), and a move ends the call with [`Outcome::Moved`]; the join loop then leaves this
//! meeting and joins the next one (the room, or the main meeting) with the same mic, devices and
//! camera.
//!
//! - In the main meeting, our assignment (`localParticipantUpdate`) or a room invite (a `replaces`
//!   call) moves us into a room after a short countdown ([`MOVE_IN`]), as Teams does; an invite
//!   that does not auto-accept, or a room we left by choice, is offered as "Join room".
//! - In a room, its conversation says the way back, whether we may go back ourselves ("Return to
//!   main meeting") and its time left; a room the organizer closes or whose timer runs out
//!   (sub codes 4097, 5030) or a main-meeting invite takes us back.
//!
//! Every move is logged at info with the rooms' short thread ids. UNVERIFIED live: every wire
//! shape (`calling::signaling::breakout`), the countdown's length, and that a fresh join of the
//! room (rather than answering the `replaces` call) is what the service expects.

use super::*;
use crate::backend::call::breakout::{MAIN_MEETING, RoomNews, moved_text};
use calling::signaling::breakout::{self as wire, Move, Tracker};

/// How long a move counts down before it goes (Teams spreads moves over a few seconds too).
pub(super) const MOVE_IN: Duration = Duration::from_secs(5);

/// Where a move goes, once the call is left.
#[derive(Debug, Clone)]
pub(crate) struct Go {
    pub target: JoinTarget,
    /// The room's name; `None` for the main meeting.
    pub room: Option<String>,
    /// The room's join link (into a room), or the one we left by choice (back to the main
    /// meeting), so the main meeting does not move us straight back.
    pub room_url: Option<String>,
    /// Back to the main meeting by our own choice ("Return to main meeting").
    pub by_choice: bool,
}

/// Breakout state of one live call.
#[derive(Debug, Clone, Default)]
pub(super) struct Rooms {
    /// Moves are followed: a joined meeting (not a group call answered as a participant).
    pub on: bool,
    /// The main meeting's join: where "Return" and a closed room go.
    pub main: Option<JoinTarget>,
    /// The room this call is in (its name and join link); `None` in the main meeting.
    pub room: Option<(String, String)>,
    can_return: bool,
    /// The room's time left as last read, and when.
    left: Option<(Duration, Instant)>,
    tracker: Tracker,
    /// An open room we may join ourselves: its name and link.
    offer: Option<(String, String)>,
    /// A move counting down.
    pending: Option<(Go, Instant)>,
    /// The move to make once the call is left.
    pub go: Option<Go>,
}

/// The room's thread in six characters, for the log.
fn short(url: &str) -> String {
    let thread = wire::thread_of_link(url).unwrap_or_default();
    let bare = thread.split('@').next().unwrap_or_default();
    calling::diag::short(bare)
}

impl Rooms {
    /// The main meeting `main`, joined from the window.
    pub(super) fn main(main: JoinTarget) -> Rooms {
        Rooms {
            on: true,
            main: Some(main),
            ..Default::default()
        }
    }

    /// The state the next call starts with after `go`.
    pub(super) fn after(&self, go: &Go) -> Rooms {
        let main = match go.room {
            Some(_) => self.main.clone(),
            None => Some(go.target.clone()),
        };
        let mut next = Rooms {
            on: true,
            main,
            ..Default::default()
        };
        match (&go.room, &go.room_url) {
            (Some(name), Some(url)) => next.room = Some((name.clone(), url.clone())),
            (None, Some(url)) if go.by_choice => next.tracker.left_by_choice(url),
            _ => {}
        }
        next
    }

    /// What the window shows now.
    pub(super) fn news(&self) -> RoomNews {
        let now = Instant::now();
        RoomNews {
            room: self
                .room
                .as_ref()
                .map(|(n, _)| n.clone())
                .unwrap_or_default(),
            can_return: self.room.is_some() && self.can_return && self.main.is_some(),
            left: self
                .left
                .map(|(d, at)| d.saturating_sub(now.saturating_duration_since(at))),
            moving: self.pending.as_ref().map(|(go, at)| {
                (
                    go.room.clone().unwrap_or_else(|| MAIN_MEETING.into()),
                    at.saturating_duration_since(now),
                )
            }),
            offer: self
                .offer
                .as_ref()
                .filter(|_| self.pending.is_none())
                .map(|(n, _)| n.clone())
                .unwrap_or_default(),
        }
    }

    /// When the move counting down goes.
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref().map(|(_, at)| *at)
    }

    fn to_room(name: String, url: String) -> Go {
        Go {
            target: JoinTarget::Link(url.clone()),
            room: Some(name),
            room_url: Some(url),
            by_choice: false,
        }
    }

    fn to_main(&self, by_choice: bool) -> Option<Go> {
        Some(Go {
            target: self.main.clone()?,
            room: None,
            room_url: self.room.as_ref().map(|(_, u)| u.clone()),
            by_choice,
        })
    }

    fn schedule(&mut self, go: Go, sink: &EventSink) {
        tracing::info!(
            room = go.room_url.as_deref().map_or_else(|| "-".to_owned(), short),
            main = go.room.is_none(),
            after_s = MOVE_IN.as_secs(),
            "breakout: move scheduled"
        );
        self.pending = Some((go, Instant::now() + MOVE_IN));
        sink.send(Event::Breakout(self.news()));
    }

    /// The main meeting's `localParticipantUpdate`: our room opened, closed or changed.
    pub(super) fn participant_update(&mut self, body: &serde_json::Value, sink: &EventSink) {
        if !self.on || self.room.is_some() {
            return;
        }
        let Some(a) = wire::assignment(body) else {
            return;
        };
        let before = self.news();
        match self.tracker.apply(a) {
            Some(Move::Room { name, join_url }) => {
                tracing::info!(room = %short(&join_url), "breakout: our room opened");
                self.schedule(Rooms::to_room(name, join_url), sink);
            }
            // We are in the main meeting already: a room that closed takes nothing away but its
            // offer.
            Some(Move::Main) | None => {}
        }
        self.offer = self
            .tracker
            .open_room()
            .map(|r| (r.name.clone(), r.join_url.clone()));
        if self.news() != before {
            sink.send(Event::Breakout(self.news()));
        }
    }

    /// A room or main-meeting invite (a `replaces` call). Returns whether `body` was one.
    pub(super) fn invite(&mut self, body: &serde_json::Value, sink: &EventSink) -> bool {
        let Some(inv) = wire::invite(body) else {
            return false;
        };
        tracing::info!(
            to = %short(&inv.join_url),
            main = inv.room.is_none(),
            auto = inv.auto,
            in_room = self.room.is_some(),
            "breakout: invite"
        );
        if !self.on {
            return true;
        }
        let here = self
            .room
            .as_ref()
            .is_some_and(|(_, u)| wire::same_meeting(u, &inv.join_url));
        match inv.room {
            Some(_) if here => {}
            Some(name) if inv.auto => self.schedule(Rooms::to_room(name, inv.join_url), sink),
            Some(name) => {
                self.offer = Some((name, inv.join_url));
                sink.send(Event::Breakout(self.news()));
            }
            // Back to the main meeting, as the invite names it.
            None if self.room.is_some() => {
                let go = Go {
                    target: JoinTarget::Link(inv.join_url),
                    room: None,
                    room_url: self.room.as_ref().map(|(_, u)| u.clone()),
                    by_choice: false,
                };
                self.schedule(go, sink);
            }
            None => {}
        }
        true
    }

    /// A room's conversation: the way back, whether we may take it, and its time left.
    pub(super) fn conversation(&mut self, body: &serde_json::Value, sink: &EventSink) {
        if !self.on || self.room.is_none() {
            return;
        }
        let Some(info) = wire::room_info(body) else {
            return;
        };
        let before = self.news();
        if let Some(url) = info.main_join_url {
            self.main = Some(JoinTarget::Link(url));
        }
        if let Some(can) = info.can_return {
            self.can_return = can;
        }
        if let Some(d) = info.remaining {
            self.left = Some((d, Instant::now()));
        }
        if self.news() != before {
            sink.send(Event::Breakout(self.news()));
        }
    }

    /// The room call ended with `sub_code`: a closed room (the organizer, or its timer) goes
    /// back to the main meeting at once. Returns whether it does.
    pub(super) fn ended(&mut self, sub_code: i64) -> bool {
        if !self.on || self.room.is_none() || !wire::room_closed(sub_code) {
            return false;
        }
        self.go = self.to_main(false);
        tracing::info!(
            sub_code,
            back = self.go.is_some(),
            "breakout: the room closed"
        );
        self.go.is_some()
    }

    /// "Join room" or "Return to main meeting". Returns whether the call is left now.
    pub(super) fn control(&mut self, c: &Control) -> bool {
        self.go = match c {
            Control::JoinRoom => self
                .offer
                .take()
                .map(|(name, url)| Rooms::to_room(name, url)),
            Control::ReturnToMain if self.room.is_some() && self.can_return => self.to_main(true),
            _ => None,
        };
        if let Some(go) = &self.go {
            tracing::info!(
                room = go.room_url.as_deref().map_or_else(|| "-".to_owned(), short),
                main = go.room.is_none(),
                "breakout: moving by choice"
            );
        }
        self.go.is_some()
    }

    /// The countdown is over: the move goes. Returns whether the call is left now.
    pub(super) fn fire(&mut self) -> bool {
        self.go = self.pending.take().map(|(go, _)| go);
        self.go.is_some()
    }
}

/// Resolves at `at`; never without one.
pub(super) async fn at(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
        None => std::future::pending().await,
    }
}

/// The window between two calls of a move: what the left call had going is gone, and the
/// notice says where we are going.
pub(super) fn leaving(go: &Go, sink: &EventSink) {
    sink.send(Event::Reconnecting);
    sink.send(Event::Hand(false));
    sink.send(Event::Presenter(String::new()));
    sink.send(Event::Captions(false));
    sink.send(Event::Share {
        available: false,
        sharing: false,
    });
    sink.send(Event::Camera {
        available: false,
        on: false,
    });
    sink.send(Event::Breakout(RoomNews {
        moving: Some((
            go.room.clone().unwrap_or_else(|| MAIN_MEETING.into()),
            Duration::ZERO,
        )),
        ..Default::default()
    }));
}

/// The next call of a move is in: the window shows where we are.
pub(super) fn arrived(rooms: &Rooms, sink: &EventSink) {
    let room = rooms.room.as_ref().map(|(n, _)| n.as_str());
    tracing::info!(
        room = rooms
            .room
            .as_ref()
            .map_or_else(|| "main".to_owned(), |(_, u)| short(u)),
        "breakout: moved"
    );
    sink.send(Event::Breakout(rooms.news()));
    sink.send(Event::Notice(moved_text(room)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MAIN: &str = "https://teams.microsoft.com/l/meetup-join/19%3ameeting_Main%40thread.v2/0?context=%7b%22Tid%22%3a%22t%22%2c%22Oid%22%3a%22o%22%7d";
    const ROOM: &str = "https://teams.microsoft.com/l/meetup-join/19%3ameeting_Room1%40thread.v2/0?context=%7b%22Tid%22%3a%22t%22%2c%22Oid%22%3a%22o%22%7d";

    fn sink() -> EventSink {
        EventSink::detached()
    }

    fn assigned(open: bool, version: u64) -> serde_json::Value {
        json!({"breakoutDetails": {"mainMeetingProperties": {"breakoutRoomVersion": version,
            "assignedBreakoutRooms": [{"name": "Room 1", "isOpen": open, "meetingJoinUrl": ROOM}]}}})
    }

    #[test]
    fn an_opening_room_counts_down_then_moves_us_and_the_room_knows_its_way_back() {
        let s = sink();
        let mut r = Rooms::main(JoinTarget::Link(MAIN.into()));
        r.participant_update(&assigned(false, 1), &s);
        assert!(r.deadline().is_none());
        r.participant_update(&assigned(true, 2), &s);
        assert!(r.deadline().is_some());
        let moving = r.news().moving.unwrap();
        assert_eq!(moving.0, "Room 1");
        assert!(moving.1 <= MOVE_IN);
        assert!(r.fire());
        let go = r.go.take().unwrap();
        assert_eq!(go.target, JoinTarget::Link(ROOM.into()));
        let mut room = r.after(&go);
        assert_eq!(room.news().room, "Room 1");
        assert!(!room.news().can_return, "not until the room says so");
        room.conversation(
            &json!({"breakoutDetails": {"breakoutRoomProperties": {"mainMeetingJoinUrl": MAIN,
                "remainingRoomDuration": "00:10:00"},
                "additionalData": "{\"allowJoinBackToMainMeeting\":\"true\"}"}}),
            &s,
        );
        let news = room.news();
        assert!(news.can_return);
        assert!(news.left.is_some_and(|d| d > Duration::from_secs(590)));
        // "Return to main meeting": back by choice, and the main meeting does not move us back.
        assert!(room.control(&Control::ReturnToMain));
        let back = room.go.take().unwrap();
        assert_eq!(back.target, JoinTarget::Link(MAIN.into()));
        let mut main = room.after(&back);
        assert_eq!(main.news().room, "");
        main.participant_update(&assigned(true, 3), &s);
        assert!(main.deadline().is_none());
        assert_eq!(main.news().offer, "Room 1");
        assert!(main.control(&Control::JoinRoom));
        assert_eq!(main.go.unwrap().target, JoinTarget::Link(ROOM.into()));
    }

    #[test]
    fn a_closed_room_takes_us_back_and_other_ends_do_not() {
        let mut room = Rooms::main(JoinTarget::Link(MAIN.into()))
            .after(&Rooms::to_room("Room 1".into(), ROOM.into()));
        assert!(!room.ended(0));
        assert!(!room.ended(5000));
        assert!(room.ended(4097));
        assert_eq!(room.go.unwrap().target, JoinTarget::Link(MAIN.into()));
        // In the main meeting a closed room ends nothing.
        assert!(!Rooms::main(JoinTarget::Link(MAIN.into())).ended(4097));
    }

    #[test]
    fn invites_move_us_or_offer_the_room() {
        let s = sink();
        let body = |room: bool, auto: bool| {
            json!({"callNotification": {"invitationData": {"breakoutRoomData": {
                "isRoomInvite": room, "isMainMeetingInvite": !room, "meetingName": "Room 2",
                "relatedMeetingCoords": "t/o/19_meeting_Room2@thread.v2/0",
                "shouldAutoAcceptInvite": auto}}}})
        };
        let mut main = Rooms::main(JoinTarget::Link(MAIN.into()));
        assert!(!main.invite(&json!({"callNotification": {}}), &s));
        assert!(main.invite(&body(true, false), &s));
        assert!(main.deadline().is_none());
        assert_eq!(main.news().offer, "Room 2");
        assert!(main.invite(&body(true, true), &s));
        assert!(main.deadline().is_some());
        assert_eq!(main.news().offer, "", "no offer while a move counts down");
        // A main-meeting invite in the main meeting changes nothing; in a room it takes us back.
        let mut plain = Rooms::main(JoinTarget::Link(MAIN.into()));
        assert!(plain.invite(&body(false, true), &s));
        assert!(plain.deadline().is_none());
        let mut room = plain.after(&Rooms::to_room("Room 1".into(), ROOM.into()));
        assert!(room.invite(&body(false, true), &s));
        assert!(room.fire());
        assert!(room.go.unwrap().room.is_none());
        // A call that follows no moves (a group call) takes the invite and does nothing.
        let mut off = Rooms::default();
        assert!(off.invite(&body(true, true), &s));
        assert!(off.deadline().is_none());
    }
}
