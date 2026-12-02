//! Dictation in the message box: the button and Ctrl+Shift+S exist only once Settings turns
//! dictation on, a running dictation shows its panel and takes Esc and Ctrl+Shift+S first, and
//! the text goes in at the cursor of the box it was said in, or into the draft of the chat it was
//! said in once another chat is open. No microphone and no helper: the engine's session is tested
//! in `stt`.

use super::*;
use crate::ui_api::DictationView;
use crate::{DictationStore, SettingsStore, VoiceStore};
use std::time::Duration;

const BUTTON: &str = "Dictate: speak to type (Ctrl+Shift+S)";

/// Lets change handlers and zero-delay timers run.
fn settle() {
    testing::mock_elapsed_time(Duration::from_millis(16));
    testing::mock_elapsed_time(Duration::from_millis(16));
}

fn press(app: &AppWindow, k: Key) {
    key(app, k, true);
    key(app, k, false);
}

fn ctrl_shift(app: &AppWindow, ch: char) {
    key(app, Key::Control, true);
    key(app, Key::Shift, true);
    key(app, ch, true);
    key(app, ch, false);
    key(app, Key::Shift, false);
    key(app, Key::Control, false);
}

/// The store's toggles and cancels, in order.
fn record(app: &AppWindow) -> Log {
    let log = Log::default();
    let store = app.global::<DictationStore>();
    let l = log.clone();
    store.on_toggle(move || l.borrow_mut().push("toggle".into()));
    let l = log.clone();
    store.on_cancel(move || l.borrow_mut().push("cancel".into()));
    log
}

fn value(app: &AppWindow, label: &str) -> String {
    ElementHandle::find_by_accessible_label(app, label)
        .next()
        .unwrap_or_else(|| panic!("no element labelled {label:?}"))
        .accessible_value()
        .unwrap_or_default()
        .to_string()
}

#[test]
fn the_button_and_ctrl_shift_s_exist_only_once_dictation_is_turned_on() {
    let h = Harness::new();
    h.select(NOTES);
    let log = record(&h.app);
    h.app.global::<VoiceStore>().set_stt_installed(true);
    composer(&h.app).mock_single_click(PointerEventButton::Left);
    settle();
    assert_eq!(
        ElementHandle::find_by_accessible_label(&h.app, BUTTON).count(),
        0,
        "off by default"
    );
    ctrl_shift(&h.app, 'S');
    assert!(
        log.borrow().is_empty(),
        "the key does nothing while it is off"
    );

    h.app.global::<SettingsStore>().set_dictation(true);
    settle();
    let button = ElementHandle::find_by_accessible_label(&h.app, BUTTON)
        .next()
        .expect("the dictation button");
    button.invoke_accessible_default_action();
    composer(&h.app).mock_single_click(PointerEventButton::Left);
    ctrl_shift(&h.app, 'S');
    assert_eq!(*log.borrow(), ["toggle", "toggle"]);
}

#[test]
fn a_running_dictation_shows_its_panel_and_takes_esc_and_ctrl_shift_s_first() {
    let h = Harness::new();
    h.select(NOTES);
    let log = record(&h.app);
    h.app.global::<SettingsStore>().set_dictation(true);
    composer(&h.app).mock_single_click(PointerEventButton::Left);
    let ui = UiHandle::new(h.app.as_weak());
    ui.dictation(DictationView {
        state: "listening",
        elapsed_ms: 3_000,
        level: 0.5,
        preview: "مرحبا يا فريق".into(),
        ..DictationView::default()
    });
    settle();
    assert_eq!(value(&h.app, "Dictation status"), "Listening");
    assert_eq!(value(&h.app, "Dictated text"), "مرحبا يا فريق");
    // Nothing is in the box yet: the text goes in when the dictation ends.
    assert_eq!(h.app.get_draft(), "");

    press(&h.app, Key::Escape);
    ctrl_shift(&h.app, 's');
    assert_eq!(*log.borrow(), ["cancel", "toggle"]);

    ui.dictation(DictationView {
        state: "finishing",
        left: 2,
        ..DictationView::default()
    });
    settle();
    assert_eq!(value(&h.app, "Dictation status"), "Finishing: 2 parts left");
    ui.dictation(DictationView::default());
    settle();
    assert!(
        ElementHandle::find_by_accessible_label(&h.app, "Dictation status")
            .next()
            .is_none(),
        "the panel goes once it is done"
    );
}

#[test]
fn after_the_stop_with_elevenlabs_the_panel_shows_the_upload_then_the_wait() {
    let h = Harness::new();
    h.select(NOTES);
    h.app.global::<SettingsStore>().set_dictation(true);
    composer(&h.app).mock_single_click(PointerEventButton::Left);
    let ui = UiHandle::new(h.app.as_weak());
    let shown = |state: &'static str, phase: &'static str, progress: i32| {
        ui.dictation(DictationView {
            state,
            phase,
            progress,
            ..DictationView::default()
        });
        settle();
        value(&h.app, "Dictation status")
    };
    assert_eq!(shown("listening", "listening", 0), "Listening");
    assert_eq!(
        shown("finishing", "uploading", 40),
        "Sending to ElevenLabs… 40%"
    );
    assert_eq!(
        ElementHandle::find_by_accessible_label(&h.app, "Dictated text").count(),
        0,
        "the hint about speaking is not shown while it sends"
    );
    assert_eq!(shown("finishing", "transcribing", 100), "Transcribing…");
    assert_eq!(
        shown("finishing", "whisper", 0),
        "ElevenLabs failed: using Whisper on this computer…"
    );
    // A Whisper dictation after the stop still counts its parts.
    ui.dictation(DictationView {
        state: "finishing",
        left: 1,
        ..DictationView::default()
    });
    settle();
    assert_eq!(value(&h.app, "Dictation status"), "Finishing: 1 part left");
}

#[test]
fn the_text_goes_in_at_the_cursor_of_the_box_it_was_said_in_as_one_edit() {
    let h = Harness::new();
    h.select(NOTES);
    h.type_in_composer("abcdef");
    for _ in 0..3 {
        press(&h.app, Key::LeftArrow);
    }
    settle();
    let bound = h.engine.dictation_bound().expect("the open chat's box");
    h.engine.dictation_deliver(&bound, " مرحبا يا فريق ");
    settle();
    assert_eq!(h.app.get_draft(), "abc مرحبا يا فريق def");
    // The cursor is right after the text.
    type_text(&h.app, "!");
    assert_eq!(h.app.get_draft(), "abc مرحبا يا فريق! def");
}

#[test]
fn once_another_chat_is_open_the_text_goes_to_the_draft_of_the_chat_it_was_said_in() {
    let h = Harness::new();
    h.select(NOTES);
    h.type_in_composer("keep");
    let bound = h.engine.dictation_bound().expect("the open chat's box");
    h.select(BACKEND);
    h.engine.dictation_deliver(&bound, "hello");
    settle();
    assert_eq!(h.app.get_draft(), "", "the chat open now gets nothing");
    assert_eq!(
        h.engine.stored_draft(NOTES).map(|d| d.text).as_deref(),
        Some("keep hello")
    );
    h.select(NOTES);
    assert_eq!(h.app.get_draft(), "keep hello");
}

#[test]
fn holding_ctrl_shift_s_toggles_once() {
    let h = Harness::new();
    h.select(NOTES);
    let log = record(&h.app);
    h.app.global::<VoiceStore>().set_stt_installed(true);
    h.app.global::<SettingsStore>().set_dictation(true);
    composer(&h.app).mock_single_click(PointerEventButton::Left);
    settle();
    // The key held down: one press, then the repeats the keyboard sends (seen live: a
    // dictation started and stopped every 80 ms).
    key(&h.app, Key::Control, true);
    key(&h.app, Key::Shift, true);
    key(&h.app, 'S', true);
    for _ in 0..5 {
        h.app
            .window()
            .dispatch_event(WindowEvent::KeyPressRepeated { text: 'S'.into() });
    }
    key(&h.app, 'S', false);
    key(&h.app, Key::Shift, false);
    key(&h.app, Key::Control, false);
    assert_eq!(*log.borrow(), ["toggle"]);

    // While it listens, the window's keys take the chord: its repeats do nothing either.
    h.app
        .global::<DictationStore>()
        .set_state("listening".into());
    settle();
    key(&h.app, Key::Control, true);
    key(&h.app, Key::Shift, true);
    key(&h.app, 'S', true);
    for _ in 0..5 {
        h.app
            .window()
            .dispatch_event(WindowEvent::KeyPressRepeated { text: 'S'.into() });
    }
    key(&h.app, 'S', false);
    key(&h.app, Key::Shift, false);
    key(&h.app, Key::Control, false);
    assert_eq!(*log.borrow(), ["toggle", "toggle"]);
}
