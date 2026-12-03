//! Organizer and presenter controls: who may use them, on whom, and what the window shows.

use super::*;

const GUEST: &str = "8:orgid:guest";
const ADA: &str = "8:orgid:ada";

fn moderate(m: &mut CallModel, a: Moderate) -> Option<Control> {
    m.moderate(a)
}

#[test]
fn an_organizer_controls_the_people_in_the_meeting() {
    let t0 = Instant::now();
    let mut m = lobby_meeting("organizer", t0);
    for a in [
        Moderate::Mute(ADA.into()),
        Moderate::MuteAll,
        Moderate::Remove(ADA.into()),
        Moderate::Deny(GUEST.into()),
        Moderate::Spotlight(ADA.into()),
        Moderate::Lock(true),
        Moderate::EndForAll,
        Moderate::Role {
            mri: ADA.into(),
            presenter: true,
        },
    ] {
        assert_eq!(
            moderate(&mut m, a.clone()),
            Some(Control::Moderate(a.clone())),
            "{a:?}"
        );
    }
    let d = m.data(t0);
    assert!(d.can_moderate && d.can_organize);
}

#[test]
fn a_presenter_moderates_but_does_not_lock_end_or_change_roles() {
    let t0 = Instant::now();
    let mut m = lobby_meeting("presenter", t0);
    assert!(moderate(&mut m, Moderate::Mute(ADA.into())).is_some());
    assert!(moderate(&mut m, Moderate::Deny(GUEST.into())).is_some());
    assert_eq!(moderate(&mut m, Moderate::Lock(true)), None);
    assert_eq!(moderate(&mut m, Moderate::EndForAll), None);
    let d = m.data(t0);
    assert!(d.can_moderate && !d.can_organize);
}

#[test]
fn an_attendee_or_an_unknown_role_has_no_controls() {
    let t0 = Instant::now();
    for role in ["attendee", ""] {
        let mut m = lobby_meeting(role, t0);
        assert_eq!(
            moderate(&mut m, Moderate::Mute(ADA.into())),
            None,
            "{role:?}"
        );
        assert_eq!(moderate(&mut m, Moderate::MuteAll), None, "{role:?}");
        let d = m.data(t0);
        assert!(!d.can_moderate && !d.can_organize, "{role:?}");
    }
}

#[test]
fn each_control_needs_its_person_where_it_applies() {
    let t0 = Instant::now();
    let mut m = lobby_meeting("organizer", t0);
    // Deny is for the lobby; the others for people in the call.
    assert_eq!(moderate(&mut m, Moderate::Deny(ADA.into())), None);
    assert_eq!(moderate(&mut m, Moderate::Mute(GUEST.into())), None);
    assert_eq!(moderate(&mut m, Moderate::Remove(GUEST.into())), None);
    // Not on ourselves, nor on someone who is not here.
    assert_eq!(moderate(&mut m, Moderate::Mute("8:orgid:me".into())), None);
    assert_eq!(
        moderate(&mut m, Moderate::Remove("8:orgid:nobody".into())),
        None
    );
    // Nobody's hand is up and nobody is spotlit.
    assert_eq!(moderate(&mut m, Moderate::LowerHand(ADA.into())), None);
    assert_eq!(moderate(&mut m, Moderate::LowerAllHands), None);
    assert_eq!(moderate(&mut m, Moderate::StopSpotlight(ADA.into())), None);
    m.apply(
        Event::Roster(vec![
            Person {
                mri: "8:orgid:me".into(),
                me: true,
                role: "organizer".into(),
                ..Default::default()
            },
            Person {
                mri: ADA.into(),
                name: "Ada".into(),
                hand: true,
                spotlight: true,
                ..Default::default()
            },
        ]),
        t0,
    );
    assert!(moderate(&mut m, Moderate::LowerHand(ADA.into())).is_some());
    assert!(moderate(&mut m, Moderate::LowerAllHands).is_some());
    assert!(moderate(&mut m, Moderate::StopSpotlight(ADA.into())).is_some());
    assert_eq!(
        moderate(&mut m, Moderate::Spotlight(ADA.into())),
        None,
        "already spotlit"
    );
    assert!(m.data(t0).people.iter().any(|p| p.spotlight));
}

#[test]
fn a_call_that_is_not_a_running_meeting_has_no_controls() {
    let t0 = Instant::now();
    let mut m = lobby_meeting("organizer", t0);
    m.leave(t0);
    assert_eq!(moderate(&mut m, Moderate::MuteAll), None);
    assert!(!m.data(t0).can_moderate);
}

#[test]
fn the_lock_follows_the_service() {
    let t0 = Instant::now();
    let mut m = lobby_meeting("organizer", t0);
    assert!(!m.data(t0).locked);
    assert!(m.apply(Event::Locked(true), t0));
    assert!(m.data(t0).locked);
    assert!(!m.apply(Event::Locked(true), t0), "no change");
}

#[test]
fn the_window_sends_them_as_mod_commands() {
    assert_eq!(
        CallCmd::parse("mod-deny", GUEST),
        Some(CallCmd::Moderate(Moderate::Deny(GUEST.into())))
    );
    assert_eq!(
        CallCmd::parse("mod-lock", "on"),
        Some(CallCmd::Moderate(Moderate::Lock(true)))
    );
    assert_eq!(CallCmd::parse("mod-deny", ""), None);
}

/// Lower all hands shows only while someone else's hand is up, as Teams shows it.
#[test]
fn lower_all_hands_shows_only_while_a_hand_is_up() {
    let t0 = Instant::now();
    let mut m = lobby_meeting("organizer", t0);
    assert!(!m.data(t0).hands_up);
    m.hand = true;
    assert!(!m.data(t0).hands_up, "our own hand is not lowered by it");
    let mut people = m.roster.clone();
    for p in people.iter_mut().filter(|p| p.mri == ADA) {
        p.hand = true;
    }
    m.apply(Event::Roster(people), t0);
    assert!(m.data(t0).hands_up);
    assert_eq!(
        moderate(&mut m, Moderate::NoUnmute),
        Some(Control::Moderate(Moderate::NoUnmute))
    );
}
