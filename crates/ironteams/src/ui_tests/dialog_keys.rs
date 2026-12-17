//! Keys that belong to dialogs and to the call that rings, driven through the real window: Esc
//! closes a dialog and the keyboard comes back, the incoming call is answered with Ctrl+Shift+S,
//! Ctrl+Shift+A and Ctrl+Shift+D wherever the focus is (`ui/organisms/app_keys.slint`).

use super::*;
use crate::{DictationStore, DirectCallStore, PeopleStore};

fn chord(app: &AppWindow, mods: &[Key], text: &str) {
    for m in mods {
        key(app, *m, true);
    }
    key(app, text, true);
    key(app, text, false);
    for m in mods.iter().rev() {
        key(app, *m, false);
    }
}

fn press(app: &AppWindow, k: Key) {
    key(app, k, true);
    key(app, k, false);
}

fn settle() {
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
}

/// Builds what the open state added (dialogs are made when the tree is next walked).
fn realize(app: &AppWindow) {
    settle();
    let _ = ElementHandle::find_by_element_type_name(app, "DialogKeys").count();
}

/// A call rings; the commands the toast sends are what the log holds.
fn ringing(app: &AppWindow) -> Log {
    let log = Log::default();
    let l = log.clone();
    let d = app.global::<DirectCallStore>();
    d.on_command(move |n, a| l.borrow_mut().push(format!("{n} {a}").trim().to_string()));
    d.set_available(true);
    d.set_incoming_name("Ada".into());
    d.set_incoming_initials("AD".into());
    d.set_incoming_open(true);
    log
}

fn answer_keys(app: &AppWindow) {
    chord(app, &[Key::Control, Key::Shift], "s");
    chord(app, &[Key::Control, Key::Shift], "A");
    chord(app, &[Key::Control, Key::Shift], "d");
}

#[test]
fn a_ringing_call_is_answered_with_audio_video_or_declined_from_the_keyboard() {
    let app = app_with_messages(vec![]);
    let log = ringing(&app);
    // The composer has the keyboard: the call keys still work.
    composer(&app).mock_single_click(PointerEventButton::Left);
    answer_keys(&app);
    assert_eq!(
        *log.borrow(),
        ["accept-audio", "accept-video", "decline"],
        "Ctrl+Shift+S, A and D"
    );
}

#[test]
fn stopping_a_dictation_does_not_answer_the_call_that_rings() {
    let app = app_with_messages(vec![]);
    let log = ringing(&app);
    let dictation = app.global::<DictationStore>();
    let stops = Rc::new(std::cell::Cell::new(0));
    let n = stops.clone();
    dictation.on_toggle(move || n.set(n.get() + 1));
    dictation.set_state("listening".into());
    composer(&app).mock_single_click(PointerEventButton::Left);
    chord(&app, &[Key::Control, Key::Shift], "s");
    assert_eq!(stops.get(), 1, "the dictation stops");
    assert!(log.borrow().is_empty(), "answered: {:?}", log.borrow());
    // With no dictation running, the same keys answer.
    dictation.set_state("idle".into());
    chord(&app, &[Key::Control, Key::Shift], "s");
    assert_eq!(*log.borrow(), ["accept-audio"]);
    assert_eq!(stops.get(), 1);
}

#[test]
fn a_call_that_rings_over_another_call_holds_it_on_s_and_cannot_take_video() {
    let app = app_with_messages(vec![]);
    let log = ringing(&app);
    app.global::<DirectCallStore>().set_incoming_waiting(true);
    composer(&app).mock_single_click(PointerEventButton::Left);
    answer_keys(&app);
    assert_eq!(*log.borrow(), ["hold-accept", "decline"]);
}

#[test]
fn a_call_that_rings_in_another_window_can_only_be_declined() {
    let app = app_with_messages(vec![]);
    let log = ringing(&app);
    app.global::<DirectCallStore>().set_incoming_elsewhere(true);
    composer(&app).mock_single_click(PointerEventButton::Left);
    answer_keys(&app);
    assert_eq!(*log.borrow(), ["decline"]);
}

#[test]
fn the_call_keys_do_nothing_without_a_toast_to_answer() {
    let app = app_with_messages(vec![]);
    let log = ringing(&app);
    let d = app.global::<DirectCallStore>();
    composer(&app).mock_single_click(PointerEventButton::Left);
    // Already answered ("Connecting…"): a second press must not answer again.
    d.set_incoming_status("Connecting…".into());
    answer_keys(&app);
    assert!(log.borrow().is_empty(), "answered: {:?}", log.borrow());
    // The call rings on the desktop's banner instead (the window is out of focus).
    d.set_incoming_status("".into());
    d.set_incoming_shown(false);
    answer_keys(&app);
    assert!(log.borrow().is_empty(), "not shown: {:?}", log.borrow());
    // Nothing rings.
    d.set_incoming_shown(true);
    d.set_incoming_open(false);
    answer_keys(&app);
    assert!(log.borrow().is_empty(), "not ringing: {:?}", log.borrow());
}

#[test]
fn the_answer_buttons_say_which_keys_do_the_same() {
    let app = app_with_messages(vec![]);
    let _log = ringing(&app);
    realize(&app);
    let described = |label: &str| {
        ElementHandle::find_by_accessible_label(&app, label)
            .find(|e| {
                e.accessible_description()
                    .is_some_and(|d| d.contains("Ctrl+Shift+"))
            })
            .and_then(|e| e.accessible_description())
            .unwrap_or_else(|| panic!("no button {label:?} with its keys"))
            .to_string()
    };
    assert!(described("Accept with audio").contains("Ctrl+Shift+S"));
    assert!(described("Accept with video").contains("Ctrl+Shift+A"));
    assert!(described("Decline").contains("Ctrl+Shift+D"));
}

#[test]
fn esc_closes_a_small_dialog_with_no_click_and_gives_the_keyboard_back() {
    let app = app_with_messages(vec![]);
    let people = app.global::<PeopleStore>();
    let before = app.get_focus_tick();
    people.set_leave_confirm("48:notes".into());
    realize(&app);
    // Nothing was clicked: the dialog has the keyboard itself.
    press(&app, Key::Escape);
    assert_eq!(people.get_leave_confirm(), "");
    // With the dialog gone the window hands the keyboard to the open chat's composer.
    settle();
    assert!(
        app.get_focus_tick() > before,
        "the composer is asked to take the keyboard back"
    );
}
