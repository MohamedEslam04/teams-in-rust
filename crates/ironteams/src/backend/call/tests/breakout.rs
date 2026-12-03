use super::super::breakout::{MAIN_MEETING, RoomNews};
use super::*;

fn in_room(can_return: bool) -> RoomNews {
    RoomNews {
        room: "Room 1".into(),
        can_return,
        left: Some(Duration::from_secs(300)),
        ..Default::default()
    }
}

#[test]
fn the_window_shows_the_room_its_time_left_and_the_way_back() {
    let t0 = Instant::now();
    let mut m = connected(t0);
    assert_eq!(m.data(t0).breakout_room, "");
    assert!(m.apply(Event::Breakout(in_room(true)), t0));
    let d = m.data(t0 + Duration::from_secs(10));
    assert_eq!(d.breakout_room, "Room 1");
    assert_eq!(d.breakout_left, "04:50");
    assert!(d.can_return);
    assert!(!m.apply(Event::Breakout(in_room(true)), t0), "no change");
}

#[test]
fn a_move_under_way_counts_down_in_the_notice() {
    let t0 = Instant::now();
    let mut m = connected(t0);
    m.apply(Event::Notice("Recording has started.".into()), t0);
    m.apply(
        Event::Breakout(RoomNews {
            moving: Some(("Room 2".into(), Duration::from_secs(5))),
            ..Default::default()
        }),
        t0,
    );
    assert_eq!(m.data(t0).notice, "Moving you to Room 2 in 5 s…");
    // The move went: the notice the call had shows again.
    m.apply(Event::Breakout(RoomNews::default()), t0);
    assert_eq!(m.data(t0).notice, "Recording has started.");
    m.apply(
        Event::Breakout(RoomNews {
            moving: Some((MAIN_MEETING.into(), Duration::ZERO)),
            ..Default::default()
        }),
        t0,
    );
    assert_eq!(m.data(t0).notice, "Moving you to the main meeting…");
}

#[test]
fn join_room_and_return_go_only_when_offered() {
    let t0 = Instant::now();
    let mut m = connected(t0);
    assert_eq!(m.breakout_control(Control::ReturnToMain), None);
    assert_eq!(m.breakout_control(Control::JoinRoom), None);
    m.apply(Event::Breakout(in_room(false)), t0);
    assert_eq!(m.breakout_control(Control::ReturnToMain), None);
    m.apply(Event::Breakout(in_room(true)), t0);
    assert_eq!(
        m.breakout_control(Control::ReturnToMain),
        Some(Control::ReturnToMain)
    );
    m.apply(
        Event::Breakout(RoomNews {
            offer: "Room 1".into(),
            ..Default::default()
        }),
        t0,
    );
    assert_eq!(m.data(t0).breakout_offer, "Room 1");
    assert_eq!(
        m.breakout_control(Control::JoinRoom),
        Some(Control::JoinRoom)
    );
}

#[test]
fn the_end_of_the_call_forgets_the_room() {
    let t0 = Instant::now();
    let mut m = connected(t0);
    m.apply(Event::Breakout(in_room(true)), t0);
    m.apply(Event::Ended("The meeting ended.".into()), t0);
    let d = m.data(t0);
    assert_eq!(d.breakout_room, "");
    assert!(!d.can_return);
    assert_eq!(m.breakout_control(Control::ReturnToMain), None);
}

#[test]
fn the_window_sends_them_as_breakout_commands() {
    assert_eq!(CallCmd::parse("breakout-join", ""), Some(CallCmd::JoinRoom));
    assert_eq!(
        CallCmd::parse("breakout-return", ""),
        Some(CallCmd::ReturnToMain)
    );
}
