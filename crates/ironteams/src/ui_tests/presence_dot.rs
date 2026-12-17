//! Presence is not told by colour alone (UI audit 2026-12-17, C33): Do not disturb is Busy's red
//! with a bar across it, on a dot big enough to show one (the profile card's).

use super::*;
use crate::{PeopleStore, PersonItem};

fn card_with(app: &AppWindow, presence: &str) {
    let ps = app.global::<PeopleStore>();
    ps.set_card(PersonItem {
        id: "8:orgid:00000000-0000-0000-0000-00000000000a".into(),
        name: "Sara Hassan".into(),
        ..Default::default()
    });
    ps.set_card_presence(presence.into());
    ps.set_card_by_hover(false);
    ps.set_card_open(true);
    testing::mock_elapsed_time(std::time::Duration::from_millis(16));
}

fn bars(app: &AppWindow) -> usize {
    ElementHandle::find_by_element_id(app, "PresenceDot::dnd-bar")
        .filter(|e| e.size().width > 0.)
        .count()
}

#[test]
fn do_not_disturb_has_a_bar_and_busy_does_not() {
    let app = app_with_messages(vec![]);
    card_with(&app, "Busy");
    assert_eq!(bars(&app), 0, "Busy: a plain red dot");
    card_with(&app, "DoNotDisturb");
    assert_eq!(bars(&app), 1, "Do not disturb: the dot has a bar");
    let bar = ElementHandle::find_by_element_id(&app, "PresenceDot::dnd-bar")
        .find(|e| e.size().width > 0.)
        .unwrap();
    // The card's 72px photo has a 21.6px dot: the bar is half its width, a short dash.
    let s = bar.size();
    assert!(
        s.width > 8. && s.width < 14.,
        "half the dot wide ({})",
        s.width
    );
    assert!(s.height < s.width / 2., "a dash, not a square");
}
