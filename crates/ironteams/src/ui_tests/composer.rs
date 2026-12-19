//! The floating message box (docs/designs/ui-presets-release2.md, PR L2): "Message box: Floating"
//! of the look draws the conversation's box as a card with its own margin, corners and shadow. The
//! box is the same element in both shapes, so a switch keeps the draft and the keyboard, and it
//! stays in the flow under the messages, so it covers none of them.

use super::settings::{Home, store, window};
use super::*;
use crate::Theme;
use std::time::Duration;

fn settle() {
    testing::mock_elapsed_time(Duration::from_millis(16));
    testing::mock_elapsed_time(Duration::from_millis(16));
}

fn set_floating(app: &AppWindow, on: bool) {
    let theme = app.global::<Theme>();
    let mut layout = theme.get_layout();
    layout.composer_floating = on;
    theme.set_layout(layout);
    settle();
}

/// The open chat's message box (the first `Composer` drawn).
fn main_box(app: &AppWindow) -> ElementHandle {
    ElementHandle::find_by_element_type_name(app, "Composer")
        .find(|e| e.size().height > 0.)
        .expect("the open chat's message box")
}

#[test]
fn the_draft_and_the_keyboard_survive_a_switch_between_bar_and_floating() {
    let app = app_with_messages(vec![msg("1", "First", false), msg("2", "Second", true)]);
    composer(&app).mock_single_click(PointerEventButton::Left);
    type_text(&app, "Half a thought");
    assert!(app.get_composer_focused());
    let bar_x = composer(&app).absolute_position().x;

    set_floating(&app, true);
    assert_eq!(app.get_draft(), "Half a thought");
    assert!(app.get_composer_focused(), "the box keeps the keyboard");
    // The box moved: its own margin (12 px) instead of the bar's (20 px).
    assert!(composer(&app).absolute_position().x < bar_x);
    type_text(&app, ", and more");
    assert_eq!(app.get_draft(), "Half a thought, and more");

    set_floating(&app, false);
    assert_eq!(app.get_draft(), "Half a thought, and more");
    assert!(app.get_composer_focused());
    assert_eq!(composer(&app).absolute_position().x, bar_x);
}

#[test]
fn the_floating_box_covers_no_message() {
    let app = app_with_messages(vec![
        msg("1", "First", false),
        msg("2", "Second", true),
        msg("3", "The last one", false),
    ]);
    set_floating(&app, true);
    let top = main_box(&app).absolute_position().y;
    let rows = rows(&app);
    let last = rows
        .iter()
        .filter(|r| r.size().height > 0.)
        .max_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y))
        .expect("the messages are drawn");
    assert!(
        last.absolute_position().y + last.size().height <= top,
        "the last message ends at {} under the box's top {top}",
        last.absolute_position().y + last.size().height
    );
}

#[test]
fn the_message_box_row_of_customize_tries_floating() {
    let ui = window(Home::new("composer-floating"));
    let app = &ui.app;
    assert!(!app.global::<Theme>().get_layout().composer_floating);
    store(app).invoke_command("look-set".into(), "mb=float".into());
    assert!(app.global::<Theme>().get_layout().composer_floating);
    assert_eq!(store(app).get_look_trial_seconds(), 15);
    store(app).invoke_command("look-revert".into(), "".into());
    assert!(!app.global::<Theme>().get_layout().composer_floating);
}
