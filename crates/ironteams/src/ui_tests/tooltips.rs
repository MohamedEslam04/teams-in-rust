//! The app's one tooltip and the keyboard focus ring (UI audit 2026-12-17, L1 and C1): an icon
//! button's `tooltip` shows a moment after the pointer rests on it, below it and inside the
//! window; moving to another button shows its tip at once; a press or leaving hides it; Tab puts
//! a ring on an icon button and shows its tip at once; in Arabic the side placement and the
//! shortcut mirror.

use super::*;
use crate::{Theme, TipStore};

/// Left, top, right, bottom.
fn rect(e: &ElementHandle) -> (f32, f32, f32, f32) {
    let p = e.absolute_position();
    let s = e.size();
    (p.x, p.y, p.x + s.width, p.y + s.height)
}

/// Lets `ms` pass in steps, running the timers and the `changed` handlers.
fn wait(ms: u64) {
    for _ in 0..ms / 50 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(50));
    }
}

/// The drawn tooltip card, if there is one.
fn card(app: &AppWindow) -> Option<ElementHandle> {
    ElementHandle::find_by_element_id(app, "TipLayer::card").find(|e| e.size().height > 0.)
}

/// The composer's icon button with this name.
fn icon_button(app: &AppWindow, name: &str) -> ElementHandle {
    ElementHandle::find_by_element_type_name(app, "IconButton")
        .find(|e| e.size().height > 0. && label(e) == name)
        .unwrap_or_else(|| panic!("an icon button {name:?}"))
}

/// The pointer leaves the window.
fn leave(app: &AppWindow) {
    app.window().dispatch_event(WindowEvent::PointerExited);
    wait(50);
}

fn tips(app: &AppWindow) -> TipStore<'_> {
    app.global::<TipStore>()
}

#[test]
fn an_icon_button_shows_its_tooltip_after_a_moment_below_it_and_inside_the_window() {
    let app = app_with_messages(vec![msg("m1", "hello", false)]);
    let attach = icon_button(&app, "Attach file");
    hover(&app, &attach);
    wait(300);
    assert!(card(&app).is_none(), "no tip before the hover delay");
    wait(300);
    let c = card(&app).expect("the tip after 500 ms");
    assert_eq!(tips(&app).get_text(), "Attach file");
    let (bl, bt, br, bb) = rect(&attach);
    let (cl, ct, cr, cb) = rect(&c);
    let win = app.window().size().to_logical(app.window().scale_factor());
    assert!(
        ct >= bb || cb <= bt,
        "below or above the button, not over it"
    );
    assert!(
        cl >= 8. - 0.5 && cr <= win.width - 8. + 0.5,
        "inside the window"
    );
    assert!(
        ct >= 8. - 0.5 && cb <= win.height - 8. + 0.5,
        "inside the window"
    );
    let (bc, cc) = ((bl + br) / 2., (cl + cr) / 2.);
    assert!(
        (bc - cc).abs() < 1. || cl <= 8.5 || cr >= win.width - 8.5,
        "centred on the button unless the window edge stops it ({bc} vs {cc})"
    );

    leave(&app);
    assert!(card(&app).is_none(), "leaving hides the tip");
}

#[test]
fn moving_to_another_button_at_once_shows_its_tip_without_the_delay_and_a_press_hides_it() {
    let app = app_with_messages(vec![msg("m1", "hello", false)]);
    let attach = icon_button(&app, "Attach file");
    hover(&app, &attach);
    wait(600);
    assert!(card(&app).is_some());
    // The next button of the composer's toolbar, on the same row.
    let y = attach.absolute_position().y;
    let other = ElementHandle::find_by_element_type_name(&app, "IconButton")
        .find(|e| {
            e.size().height > 0.
                && (e.absolute_position().y - y).abs() < 2.
                && !label(e).is_empty()
                && label(e) != "Attach file"
        })
        .expect("another named button of the toolbar");
    let name = label(&other);
    hover(&app, &other);
    wait(50);
    assert!(card(&app).is_some(), "the next tip shows at once");
    assert_eq!(tips(&app).get_text(), name.as_str());

    // A press hides it, and it stays hidden while the pointer stays. The pointer is released
    // away from the button, so nothing is clicked.
    let p = other.absolute_position();
    let s = other.size();
    let at = LogicalPosition::new(p.x + s.width / 2., p.y + s.height / 2.);
    app.window().dispatch_event(WindowEvent::PointerPressed {
        position: at,
        button: PointerEventButton::Left,
    });
    wait(50);
    assert!(card(&app).is_none(), "a press hides the tip");
    wait(600);
    assert!(card(&app).is_none(), "and it stays hidden");
    let away = LogicalPosition::new(p.x + s.width / 2., p.y - 200.);
    app.window()
        .dispatch_event(WindowEvent::PointerMoved { position: away });
    app.window().dispatch_event(WindowEvent::PointerReleased {
        position: away,
        button: PointerEventButton::Left,
    });
    leave(&app);

    // After a pause the delay is back.
    wait(400);
    hover(&app, &icon_button(&app, "Attach file"));
    wait(100);
    assert!(card(&app).is_none(), "a pause brings the delay back");
    wait(500);
    assert!(card(&app).is_some());
}

#[test]
fn a_tip_whose_button_goes_away_under_the_pointer_closes() {
    let app = app_with_messages(vec![msg("m1", "hello", false)]);
    hover(&app, &icon_button(&app, "Attach file"));
    wait(600);
    assert!(card(&app).is_some());
    // The owner stops ticking (as a button that is rebuilt or hidden does); a stale tip is not
    // left on screen.
    let _ = tips(&app).invoke_enter("Gone".into(), "".into(), false, true, 100., 100., 32., 32.);
    assert_eq!(tips(&app).get_text(), "Gone");
    wait(1500);
    assert!(card(&app).is_none(), "no ticks: the tip closes");
}

/// The tip's text and shortcut, by their element ids.
fn part(app: &AppWindow, id: &str) -> ElementHandle {
    ElementHandle::find_by_element_id(app, id)
        .find(|e| e.size().width > 0.)
        .unwrap_or_else(|| panic!("{id}"))
}

#[test]
fn beside_placement_and_the_shortcut_mirror_in_arabic() {
    let app = app_with_messages(vec![]);
    let anchor = (60., 200., 48., 48.);
    let show = |app: &AppWindow| {
        tips(app).invoke_enter(
            "Chat".into(),
            "Ctrl+2".into(),
            true,
            true,
            anchor.0,
            anchor.1,
            anchor.2,
            anchor.3,
        );
        wait(50);
    };

    show(&app);
    let (cl, ct, cr, cb) = rect(&card(&app).expect("the tip"));
    assert!(
        cl >= anchor.0 + anchor.2,
        "left to right: on the right of the anchor"
    );
    let mid = (ct + cb) / 2.;
    assert!(
        (mid - (anchor.1 + anchor.3 / 2.)).abs() < 1.,
        "centred on the anchor's height"
    );
    let (text, sc) = (
        part(&app, "TipLayer::label"),
        part(&app, "TipLayer::shortcut"),
    );
    assert!(rect(&sc).0 > rect(&text).0, "the shortcut after the text");
    assert!(cr > cl);

    tips(&app).invoke_dismiss();
    app.global::<Theme>().set_rtl(true);
    // In Arabic the end side is the left; there is no room on the left of an anchor 60px from
    // the edge, so the tip goes to its right, still inside the window.
    show(&app);
    let (cl, _, _, _) = rect(&card(&app).expect("the tip"));
    assert!(
        cl >= anchor.0 + anchor.2,
        "no room on the left: on the right"
    );
    tips(&app).invoke_dismiss();
    let far = (700., 200., 48., 48.);
    tips(&app).invoke_enter(
        "Chat".into(),
        "Ctrl+2".into(),
        true,
        true,
        far.0,
        far.1,
        far.2,
        far.3,
    );
    wait(50);
    let (_, _, cr, _) = rect(&card(&app).expect("the tip"));
    assert!(cr <= far.0, "right to left: on the left of the anchor");
    let (text, sc) = (
        part(&app, "TipLayer::label"),
        part(&app, "TipLayer::shortcut"),
    );
    assert!(
        rect(&sc).0 < rect(&text).0,
        "the shortcut on the left of the text"
    );
    app.global::<Theme>().set_rtl(false);
}

#[test]
fn near_the_bottom_the_tip_goes_above_and_near_the_edge_it_stays_inside() {
    let app = app_with_messages(vec![]);
    let win = app.window().size().to_logical(app.window().scale_factor());
    tips(&app).invoke_enter(
        "Send".into(),
        "".into(),
        false,
        true,
        win.width - 20.,
        win.height - 30.,
        20.,
        24.,
    );
    wait(50);
    let (cl, ct, cr, cb) = rect(&card(&app).expect("the tip"));
    assert!(cb <= win.height - 30., "above the anchor");
    assert!(
        cr <= win.width - 8. + 0.5 && cl >= 8.,
        "8px inside the right edge"
    );
    assert!(ct >= 8.);
}

#[test]
fn tab_rings_an_icon_button_and_shows_its_tip_at_once_and_the_pointer_shows_no_ring() {
    let app = app_with_messages(vec![msg("m1", "hello", false)]);
    let rings = |app: &AppWindow| {
        ElementHandle::find_by_element_id(app, "FocusRing::ring")
            .filter(|e| e.size().width > 0.)
            .collect::<Vec<_>>()
    };
    // The pointer on an icon button gives it no ring.
    hover(&app, &icon_button(&app, "Attach file"));
    wait(100);
    assert!(rings(&app).is_empty(), "no ring under the pointer");
    leave(&app);

    // Tab walks the window until it reaches an icon button: the ring is 3px around it.
    let around = |ring: &ElementHandle, btn: &ElementHandle| {
        let (rl, rt, rr, rb) = rect(ring);
        let (l, t, r, b) = rect(btn);
        b > t
            && (rl - (l - 3.)).abs() < 1.
            && (rt - (t - 3.)).abs() < 1.
            && (rr - (r + 3.)).abs() < 1.
            && (rb - (b + 3.)).abs() < 1.
    };
    let mut found = None;
    for _ in 0..120 {
        key(&app, Key::Tab, true);
        key(&app, Key::Tab, false);
        wait(50);
        let on = rings(&app);
        let Some(ring) = on.first() else { continue };
        if let Some(btn) = ElementHandle::find_by_element_type_name(&app, "IconButton")
            .find(|btn| around(ring, btn))
        {
            assert_eq!(on.len(), 1, "one ring at a time");
            found = Some(btn);
            break;
        }
    }
    let btn = found.expect("Tab reaches an icon button");
    let name = label(&btn);
    assert!(!name.is_empty(), "the button has a name");
    assert!(card(&app).is_some(), "Tab shows the tip at once");
    assert_eq!(tips(&app).get_text(), name.as_str());
}

#[test]
fn icon_buttons_and_pills_tell_screen_readers_they_are_enabled() {
    // Every icon button and pill on screen says whether it is enabled; all of these are.
    let app = app_with_messages(vec![msg("m1", "hello", false)]);
    for e in ElementHandle::find_by_element_type_name(&app, "IconButton")
        .chain(ElementHandle::find_by_element_type_name(&app, "Pill"))
        .filter(|e| e.size().height > 0.)
    {
        assert_eq!(e.accessible_enabled(), Some(true), "{}", label(&e));
    }
}
