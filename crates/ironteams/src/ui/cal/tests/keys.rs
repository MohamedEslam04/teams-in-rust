//! The Calendar's keys, taken by the window (`ui/organisms/app_keys.slint`): Esc closes what is on
//! top, and the plain keys move the view while nothing is open.

use super::*;
use slint::platform::Key;

fn settle() {
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
}

/// Builds what the open state added (the dialogs are made when the tree is next walked).
fn realize(app: &AppWindow) {
    settle();
    let _ = ElementHandle::find_by_element_type_name(app, "DialogKeys").count();
}

fn press(app: &AppWindow, k: impl Into<slint::SharedString>) {
    let text = k.into();
    app.window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    app.window()
        .dispatch_event(WindowEvent::KeyReleased { text });
}

#[test]
fn esc_closes_what_is_on_top_first() {
    let e = ev("Standup", 0, 9.0, 9.5, json!({}));
    let app = app(View::WorkWeek, std::slice::from_ref(&e));
    let s = app.global::<CalStore>();

    // A popover opened from the toolbar: nobody clicked into the window, so the window takes the
    // keyboard when the popover opens, and Esc closes it.
    click(&button(&app, "More options"));
    settle();
    assert_eq!(s.get_popup(), "more");
    press(&app, Key::Escape);
    assert_eq!(s.get_popup(), "");

    // The peek and its own menu: the menu goes first, then the peek.
    show_peek(&app, &e);
    settle();
    s.set_peek_menu("more".into());
    settle();
    press(&app, Key::Escape);
    assert_eq!(s.get_peek_menu(), "");
    assert!(s.get_peek_open(), "the peek stays until the next Esc");
    press(&app, Key::Escape);
    assert!(!s.get_peek_open());

    // A dialog over the peek goes before the peek.
    show_peek(&app, &e);
    settle();
    s.set_modal("settings".into());
    realize(&app);
    press(&app, Key::Escape);
    assert_eq!(s.get_modal(), "");
    // The dialog's keys are gone with it: the window takes the keyboard back.
    settle();
    assert!(s.get_peek_open());
    press(&app, Key::Escape);
    assert!(!s.get_peek_open());
}

#[test]
fn esc_discards_the_event_form_from_its_subject_box() {
    let (app, mut rx) = open_blank_form();
    realize(&app);
    assert!(app.global::<CalForm>().get_open());
    // The subject box has the keyboard on its own: typing needs no click.
    for ch in "Review".chars() {
        press(&app, ch);
    }
    assert_eq!(app.global::<CalForm>().get_subject(), "Review");
    press(&app, Key::Escape);
    assert!(!app.global::<CalForm>().get_open());
    assert!(rx.try_recv().is_err(), "nothing was sent");
}

#[test]
fn a_calendar_dialog_takes_the_keyboard_and_esc_closes_it() {
    let app = app(View::WorkWeek, &[]);
    let s = app.global::<CalStore>();
    s.invoke_ask(
        "meet-now".into(),
        "Meet now".into(),
        "Starts a meeting.".into(),
        "Meeting title (optional)".into(),
        "".into(),
        "".into(),
        "Start meeting".into(),
    );
    realize(&app);
    assert_eq!(s.get_modal(), "prompt");
    // The first box has the keyboard.
    for ch in "Plan".chars() {
        press(&app, ch);
    }
    assert_eq!(s.get_prompt_text1(), "Plan");
    press(&app, Key::Escape);
    assert_eq!(s.get_modal(), "");
}

#[test]
fn the_plain_keys_move_the_view_while_nothing_is_open() {
    let app = app(View::WorkWeek, &[]);
    let log = commands(&app);
    let s = app.global::<CalStore>();
    // Showing a popover takes the keyboard for the window; closing it leaves it there.
    s.set_popup("more".into());
    settle();
    press(&app, Key::Escape);
    press(&app, Key::RightArrow);
    press(&app, Key::LeftArrow);
    press(&app, "t");
    press(&app, "4");
    press(&app, "n");
    assert_eq!(
        log_of(&log),
        ["next ", "prev ", "today ", "view month", "new event"]
    );
    // Not while a popover is open.
    s.set_popup("more".into());
    settle();
    log.borrow_mut().clear();
    press(&app, Key::RightArrow);
    assert!(log_of(&log).is_empty());
}

#[test]
fn an_empty_range_says_so_and_offers_a_new_event() {
    let app = app(View::WorkWeek, &[]);
    let log = commands(&app);
    assert!(
        ElementHandle::find_by_accessible_label(&app, "Nothing scheduled")
            .next()
            .is_some(),
        "the empty state is shown"
    );
    let add = ElementHandle::find_by_accessible_label(&app, "New event")
        .find(|e| e.accessible_role() == Some(testing::AccessibleRole::Button))
        .expect("the empty state's button");
    click(&add);
    assert_eq!(log_of(&log), ["new event"]);

    // With an event in the range there is nothing to explain.
    let e = ev("Standup", 0, 9.0, 9.5, json!({}));
    let busy = super::app(View::WorkWeek, std::slice::from_ref(&e));
    assert!(
        ElementHandle::find_by_accessible_label(&busy, "Nothing scheduled")
            .next()
            .is_none()
    );
}
