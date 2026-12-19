//! The message list and the composer for the keyboard and for screen readers: J and K walk the
//! messages, Shift+F10 and the Menu key open the menu of the one they are on, a deleted message of
//! mine offers Undo, the controls of a row are named, an empty chat says so, a code block copies
//! and scrolls, the reaction picker takes the arrow keys, and the colours the fixes chose read.

use super::*;
use crate::{BodyPart, MediaStore, SettingsStore};
use appearance::oklch::contrast;
use appearance::tokens::{DARK, LIGHT, to_rgb};
use i_slint_backend_testing::AccessibleRole;
use std::time::Duration;

fn settle() {
    for _ in 0..4 {
        testing::mock_elapsed_time(Duration::from_millis(50));
    }
}

/// What Alt+Shift+M does: the keys go to the message list.
fn focus_messages(app: &AppWindow) {
    app.set_msg_focus_tick(app.get_msg_focus_tick() + 1);
    settle();
}

fn press(app: &AppWindow, text: impl Into<SharedString>) {
    let text = text.into();
    key(app, text.clone(), true);
    key(app, text, false);
    settle();
}

/// `text` with the modifiers held (Shift+F10).
fn press_with(app: &AppWindow, mods: &[Key], text: impl Into<SharedString>) {
    for m in mods {
        key(app, *m, true);
    }
    press(app, text);
    for m in mods.iter().rev() {
        key(app, *m, false);
    }
}

/// The rows from top to bottom.
fn rows_in_order(app: &AppWindow) -> Vec<ElementHandle> {
    let mut v = rows(app);
    v.sort_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
    v
}

/// The row the keyboard is on (the one with the focus ring), by its place in the list.
fn ring_row(app: &AppWindow) -> Option<usize> {
    let ring = ElementHandle::find_by_element_id(app, "MessageRow::kb-ring").next()?;
    let y = ring.absolute_position().y;
    rows_in_order(app)
        .iter()
        .position(|r| (r.absolute_position().y - y).abs() < 0.5)
}

fn bars(app: &AppWindow) -> usize {
    ElementHandle::find_by_element_id(app, "MessageRow::bar").count()
}

fn three() -> Vec<Msg> {
    vec![
        msg("m1", "one", false),
        msg("m2", "two", true),
        msg("m3", "three", false),
    ]
}

#[test]
fn j_and_k_walk_the_messages_with_a_ring_and_the_hover_bar() {
    let app = app_with_messages(three());
    focus_messages(&app);
    assert_eq!(ring_row(&app), None, "nothing is focused until a key");
    assert_eq!(bars(&app), 0);

    press(&app, "j");
    assert_eq!(ring_row(&app), Some(0), "the first J lands on the first");
    assert_eq!(bars(&app), 1, "the focused row shows its hover bar");
    press(&app, "j");
    assert_eq!(ring_row(&app), Some(1));
    press(&app, "j");
    assert_eq!(ring_row(&app), Some(2));
    press(&app, "j");
    assert_eq!(ring_row(&app), Some(2), "it stops at the newest");
    press(&app, "k");
    assert_eq!(ring_row(&app), Some(1));
    press(&app, "k");
    press(&app, "k");
    assert_eq!(ring_row(&app), Some(0), "and at the oldest");
}

#[test]
fn k_first_lands_on_the_newest_message() {
    let app = app_with_messages(three());
    focus_messages(&app);
    press(&app, "k");
    assert_eq!(ring_row(&app), Some(2));
}

#[test]
fn the_keyboard_skips_deleted_and_system_lines() {
    let mut deleted = msg("m2", "gone", true);
    deleted.deleted = true;
    let mut system = msg("m3", "Sara joined", false);
    system.system = true;
    let app = app_with_messages(vec![
        msg("m1", "one", false),
        deleted,
        system,
        msg("m4", "four", false),
    ]);
    focus_messages(&app);
    press(&app, "j");
    press(&app, "j");
    assert_eq!(ring_row(&app), Some(3), "m1, then m4");
    press(&app, "k");
    assert_eq!(ring_row(&app), Some(0));
}

#[test]
fn escape_drops_the_keyboard_focus_first() {
    let app = app_with_messages(three());
    focus_messages(&app);
    press(&app, "j");
    assert_eq!(ring_row(&app), Some(0));
    press(&app, Key::Escape);
    assert_eq!(ring_row(&app), None);
    assert_eq!(bars(&app), 0, "no focus, no hover: no bar");
}

#[test]
fn shift_f10_and_the_menu_key_open_the_menu_of_the_focused_message() {
    let app = app_with_messages(three());
    focus_messages(&app);
    press(&app, "j");
    press(&app, "j");
    assert!(!app.get_menu_open());

    press_with(&app, &[Key::Shift], Key::F10);
    assert!(app.get_menu_open());
    assert_eq!(app.get_menu_msg().id, "m2");
    assert!(app.get_menu_keyboard(), "its first row has the focus");
    app.set_menu_open(false);
    // The open menu took the keys; the message list gets them back (Alt+Shift+M) with its place.
    focus_messages(&app);

    press(&app, Key::Menu);
    assert!(app.get_menu_open());
    assert_eq!(app.get_menu_msg().id, "m2");
}

#[test]
fn the_menu_key_without_a_focused_row_uses_the_hovered_one() {
    let app = app_with_messages(three());
    focus_messages(&app);
    hover(&app, &rows_in_order(&app)[2]);
    settle();
    press(&app, Key::Menu);
    assert!(app.get_menu_open());
    assert_eq!(app.get_menu_msg().id, "m3");
}

#[test]
fn e_edits_the_message_of_mine_the_keyboard_is_on() {
    let app = app_with_messages(three());
    let log = record_actions(&app);
    focus_messages(&app);
    press(&app, "j");
    press(&app, "e");
    assert!(log.borrow().is_empty(), "m1 is theirs: nothing to edit");
    press(&app, "j");
    press(&app, "e");
    assert_eq!(*log.borrow(), vec!["edit m2"]);
}

#[test]
fn a_message_is_one_item_for_a_screen_reader_named_by_who_and_what() {
    let app = app_with_messages(vec![msg("m1", "hello there", false)]);
    let row = &rows(&app)[0];
    assert_eq!(row.accessible_role(), Some(AccessibleRole::ListItem));
    assert_eq!(label(row), "Me: hello there");
}

fn recorded_media(app: &AppWindow) -> Log {
    let log = Log::default();
    let l = log.clone();
    app.global::<MediaStore>()
        .on_command(move |n, a| l.borrow_mut().push(format!("media {n} {a}")));
    log
}

fn deleted_of_mine(undoable: bool) -> Msg {
    let mut m = msg("m1", "", true);
    m.deleted = true;
    m.undoable = undoable;
    m
}

#[test]
fn a_deleted_message_of_mine_offers_undo_and_it_asks_the_engine() {
    let app = app_with_messages(vec![deleted_of_mine(true)]);
    let log = recorded_media(&app);
    assert!(!find_label(&app, "This message has been deleted.").is_empty());
    let undo = find_label(&app, "Undo delete");
    assert_eq!(undo.len(), 1);
    assert_eq!(undo[0].accessible_role(), Some(AccessibleRole::Button));
    click(&undo[0]);
    assert_eq!(*log.borrow(), vec!["media undelete m1"]);
}

#[test]
fn a_deleted_message_that_cannot_come_back_has_no_undo() {
    let app = app_with_messages(vec![deleted_of_mine(false)]);
    assert!(!find_label(&app, "This message has been deleted.").is_empty());
    assert!(find_label(&app, "Undo delete").is_empty());

    // Not deleted: the flag alone shows nothing.
    let mut live = msg("m1", "still here", true);
    live.undoable = true;
    let app = app_with_messages(vec![live]);
    assert!(find_label(&app, "Undo delete").is_empty());
}

#[test]
fn the_controls_of_a_failed_row_and_the_quick_reactions_are_named() {
    let app = app_with_messages(vec![
        msg("m1", "sent earlier", false),
        outgoing("pending-77", "did not go", false, true),
    ]);
    for (name, role) in [
        ("Retry sending", AccessibleRole::Button),
        ("Delete unsent message", AccessibleRole::Button),
    ] {
        let found = find_label(&app, name);
        assert_eq!(found.len(), 1, "{name}");
        assert_eq!(found[0].accessible_role(), Some(role), "{name}");
    }
    hover(&app, &rows_in_order(&app)[0]);
    settle();
    let like = find_label(&app, "React with Like");
    assert_eq!(like.len(), 1);
    assert_eq!(like[0].accessible_role(), Some(AccessibleRole::Button));
}

#[test]
fn the_jump_buttons_are_named_buttons() {
    // Enough rows to scroll, then up: "Jump to newest" shows.
    let msgs: Vec<_> = (0..60)
        .map(|i| msg(&format!("m{i}"), &format!("message number {i}"), i % 2 == 0))
        .collect();
    let app = app_with_messages(msgs);
    settle();
    // The bar is always there; what shows depends on the scroll, so only the ones that show are
    // checked: each must be a button with a name.
    for name in [
        "Jump to the newest message",
        "Jump to the first message",
        "Back to new messages",
    ] {
        for e in find_label(&app, name) {
            assert_eq!(e.accessible_role(), Some(AccessibleRole::Button), "{name}");
        }
    }
}

#[test]
fn an_empty_chat_says_hello_and_a_loading_one_does_not() {
    let app = app_with_messages(vec![]);
    app.set_loading_latest(false);
    settle();
    assert!(!find_label(&app, "Say hello to Notes").is_empty());

    app.set_loading_latest(true);
    settle();
    assert!(
        find_label(&app, "Say hello to Notes").is_empty(),
        "still loading: not empty yet"
    );

    app.set_loading_latest(false);
    app.set_messages(ModelRc::new(VecModel::from(vec![msg("m1", "hi", false)])));
    settle();
    assert!(find_label(&app, "Say hello to Notes").is_empty());
}

fn style(app: &AppWindow, v: &str) {
    app.global::<SettingsStore>().set_message_style(v.into());
    settle();
}

fn mention() -> Msg {
    Msg {
        mentions_me: true,
        ..msg("m1", "@Me look", false)
    }
}

fn mention_bars(app: &AppWindow) -> usize {
    ElementHandle::find_by_element_id(app, "MessageRow::mention-bar").count()
}

#[test]
fn a_mention_has_a_bar_in_flat_and_compact_and_a_border_in_bubbles() {
    let app = app_with_messages(vec![mention(), msg("m2", "no mention", false)]);
    assert_eq!(mention_bars(&app), 0, "bubbles use their border");
    style(&app, "flat");
    assert_eq!(mention_bars(&app), 1, "only the mentioning line");
    style(&app, "compact");
    assert_eq!(mention_bars(&app), 1);
}

fn code_part(code: &str) -> BodyPart {
    BodyPart {
        code: code.into(),
        is_code: true,
        ..Default::default()
    }
}

fn with_code(code: &str) -> Msg {
    let mut m = msg("m1", code, false);
    m.parts = ModelRc::new(VecModel::from(vec![code_part(code)]));
    m
}

fn code_block(app: &AppWindow) -> ElementHandle {
    ElementHandle::find_by_element_type_name(app, "CodeBlock")
        .next()
        .expect("a code block")
}

#[test]
fn a_code_blocks_copy_says_copied_for_a_moment() {
    let app = app_with_messages(vec![with_code("let a = 1;")]);
    let log = recorded_media(&app);
    assert!(find_label(&app, "Copied").is_empty());
    let copy = find_label(&app, "Copy code");
    assert_eq!(copy.len(), 1);
    click(&copy[0]);
    assert_eq!(*log.borrow(), vec!["media text-copy let a = 1;"]);
    assert!(!find_label(&app, "Copied").is_empty(), "it says so");
    assert!(find_label(&app, "Copy code").is_empty());

    testing::mock_elapsed_time(Duration::from_millis(1600));
    assert!(
        find_label(&app, "Copied").is_empty(),
        "and stops after 1.5 s"
    );
    assert_eq!(find_label(&app, "Copy code").len(), 1);
}

#[test]
fn a_tall_code_block_stops_growing_and_scrolls() {
    let long: String = (0..80).map(|i| format!("let line_{i} = {i};\n")).collect();
    let app = app_with_messages(vec![with_code(long.trim_end())]);
    let tall = code_block(&app).size().height;
    assert!((tall - 320.).abs() < 1.0, "capped at 320 px, it was {tall}");

    let app = app_with_messages(vec![with_code("let a = 1;\nlet b = 2;")]);
    assert!(
        code_block(&app).size().height < 100.,
        "a short block keeps its own height"
    );
}

fn picker_log(app: &AppWindow) -> Log {
    let log = record_actions(app);
    let row = &rows(app)[0];
    hover(app, row);
    click(&bar_buttons(app, row)[0]);
    assert!(app.get_picker_open());
    let input = ElementHandle::find_by_element_id(app, "ReactionPicker::input")
        .next()
        .expect("search input");
    click(&input);
    log
}

#[test]
fn the_reaction_picker_takes_the_arrow_keys_and_enter() {
    let app = app_with_messages(vec![msg("m1", "theirs", false)]);
    let log = picker_log(&app);
    // Down starts the grid on the first cell, Right moves along it: Like, Heart, Laugh.
    press(&app, Key::DownArrow);
    press(&app, Key::RightArrow);
    press(&app, Key::RightArrow);
    press(&app, Key::Return);
    assert_eq!(*log.borrow(), vec!["react m1 laugh"]);
    assert!(!app.get_picker_open());
}

#[test]
fn enter_in_the_reaction_picker_takes_the_first_match() {
    let app = app_with_messages(vec![msg("m1", "theirs", false)]);
    let log = picker_log(&app);
    type_text(&app, "fire");
    press(&app, Key::Return);
    assert_eq!(*log.borrow(), vec!["react m1 fire"]);
}

fn ratio(t: &appearance::Tokens, fg: &str, bg: &str) -> f64 {
    contrast(
        to_rgb(t.get(fg).unwrap_or_else(|| panic!("token {fg}"))),
        to_rgb(t.get(bg).unwrap_or_else(|| panic!("token {bg}"))),
    )
}

/// What the fixes chose reads (WCAG 4.5:1 for these small texts), and what they replaced did not.
#[test]
fn the_text_colours_the_message_surface_uses_read_on_what_they_sit_on() {
    // "URGENT!", "Failed to send", "Could not translate" on the dark bubbles: the light red made
    // for text (`danger-text`), not `danger`.
    for bg in ["bubble-mine", "bubble-other", "bubble-mention", "surface"] {
        assert!(
            ratio(&DARK, "danger-text", bg) >= 4.5,
            "danger-text on {bg}"
        );
    }
    assert!(
        ratio(&DARK, "danger", "bubble-mine") < 4.5 && ratio(&DARK, "danger", "bubble-other") < 4.5,
        "danger as words was the finding"
    );
    // The light palette keeps `danger` (its `danger-text` is the dark palette's light red).
    for bg in ["bubble-mine", "bubble-other", "surface", "bg"] {
        assert!(ratio(&LIGHT, "danger", bg) >= 4.5, "light: danger on {bg}");
    }
    // The "Jump to newest" pill: white on `accent-strong`, in both.
    for t in [&DARK, &LIGHT] {
        assert!(ratio(t, "on-accent", "accent-strong") >= 4.5);
    }
    assert!(
        ratio(&DARK, "on-accent", "accent") < 4.5,
        "white on accent was 3.2:1"
    );
    // The composer's placeholder on its surface.
    for t in [&DARK, &LIGHT] {
        assert!(ratio(t, "fg-muted", "surface") >= 4.5);
    }
}

/// `danger` as the colour of words is the finding itself: no text in the message row uses it.
#[test]
fn no_text_in_the_message_row_is_drawn_in_plain_danger() {
    let source = include_str!("../../ui/organisms/message_row.slint");
    for (n, line) in source.lines().enumerate() {
        if line.contains("Text") && line.contains("color: Theme.danger;") {
            panic!("message_row.slint:{}: a text in `danger`: {line}", n + 1);
        }
    }
}
