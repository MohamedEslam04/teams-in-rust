//! The shell and the chat list after the UI audit of 2026-12-17 (wave 5): the open chat's tab,
//! the app bar while Settings is open, the filters that match nothing, the hover buttons of a
//! chat row, the small confirm dialogs and the Arabic text of the shell. The engine is offline,
//! so only the local state changes.

use super::*;
use crate::{ChatHeaderStore, FindStore, ListStore, SettingsStore, TCommunity, TeamsStore, Theme};
use appearance::GeneralPrefs;
use i_slint_backend_testing::AccessibleRole;

fn settle() {
    for _ in 0..4 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
}

fn arabic() {
    crate::language::apply(&GeneralPrefs {
        language: Some("ar".into()),
        ..Default::default()
    });
}

fn english() {
    crate::language::apply(&GeneralPrefs {
        language: Some("en".into()),
        ..Default::default()
    });
}

fn with_role(app: &AppWindow, name: &str, role: AccessibleRole) -> Vec<ElementHandle> {
    ElementHandle::find_by_accessible_label(app, name)
        .filter(|e| e.accessible_role() == Some(role))
        .collect()
}

/// `ListStore` commands, recorded as `"<name> <argument>"`.
fn record_lists(app: &AppWindow) -> Log {
    let log = Log::default();
    let l = log.clone();
    app.global::<ListStore>()
        .on_command(move |n, a| l.borrow_mut().push(format!("{n} {a}")));
    log
}

fn escape(app: &AppWindow) {
    key(app, Key::Escape, true);
    key(app, Key::Escape, false);
}

// ---- the header's tabs -------------------------------------------------------------------

/// Chat, Shared and Recap are three tabs of one row: only one is open at a time. The Chat tab
/// stayed open (and underlined) beside Recap, which was seen on a live meeting chat.
#[test]
fn only_one_header_tab_is_open_and_chat_is_not_while_recap_or_shared_is() {
    let h = Harness::new();
    h.select(BACKEND);
    let open = |name: &str| {
        with_role(&h.app, name, AccessibleRole::Tab)
            .first()
            .unwrap_or_else(|| panic!("the {name} tab"))
            .accessible_checked()
            == Some(true)
    };
    assert!(open("Chat"), "the conversation is open");
    assert!(!open("Shared"));
    let find = h.app.global::<FindStore>();
    for other in ["recap", "shared"] {
        find.set_chat_tab(other.into());
        settle();
        assert!(!open("Chat"), "Chat is not open while {other} is");
    }
    find.set_chat_tab("shared".into());
    settle();
    assert!(open("Shared"));
}

// ---- the app bar -------------------------------------------------------------------------

fn on_rail(app: &AppWindow, name: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(app, name)
        .find(|e| e.absolute_position().x < 68. && e.size().height > 0.)
        .unwrap_or_else(|| panic!("the {name} entry of the app bar"))
}

#[test]
fn the_app_bar_entries_are_list_items_and_none_is_open_while_settings_is() {
    let h = Harness::new();
    settle();
    let chat = on_rail(&h.app, "Chat");
    assert_eq!(
        chat.accessible_role(),
        Some(AccessibleRole::ListItem),
        "a screen reader finds the entries as items of a list, not as text"
    );
    assert_eq!(chat.accessible_description().as_deref(), Some("Current"));
    h.app.global::<SettingsStore>().set_open(true);
    settle();
    assert_ne!(
        on_rail(&h.app, "Chat").accessible_description().as_deref(),
        Some("Current"),
        "Settings is what shows, so no entry is marked open"
    );
}

// ---- the chat list -----------------------------------------------------------------------

#[test]
fn a_chat_row_names_its_star_and_keeps_it_off_the_preview() {
    let h = Harness::new();
    h.runner()(Cmd::SetFilter("all".into()));
    let ahmed = h
        .chats()
        .into_iter()
        .find(|c| c.title == "Ahmed Ali")
        .expect("a chat with Ahmed Ali");
    let title = find_label(&h.app, "Ahmed Ali").remove(0);
    hover(&h.app, &title);
    settle();
    let star: Vec<_> = ["Favorite", "Unfavorite"]
        .into_iter()
        .flat_map(|n| with_role(&h.app, n, AccessibleRole::Button))
        .collect();
    assert_eq!(star.len(), 1, "one star on the hovered row, with a name");
    let more = with_role(&h.app, "More options", AccessibleRole::Button);
    assert_eq!(more.len(), 1);
    // The preview and the time of that row end before the buttons begin.
    let buttons_left = more[0].absolute_position().x;
    let row_y = title.absolute_position().y;
    let mut seen = 0;
    for text in [ahmed.preview.as_str(), ahmed.time.as_str()] {
        if text.is_empty() {
            continue;
        }
        for t in find_label(&h.app, text) {
            if (t.absolute_position().y - row_y).abs() > 40. {
                continue;
            }
            seen += 1;
            let right = t.absolute_position().x + t.size().width;
            assert!(
                right <= buttons_left + 0.5,
                "{text:?} ends at {right}, the buttons begin at {buttons_left}"
            );
        }
    }
    assert!(seen > 0, "the row has a preview or a time to check");
}

/// A filter that matches no chat says so and has a way out; the headers of the empty sections
/// are not drawn above it.
#[test]
fn a_filter_that_matches_nothing_says_so_and_clears_from_the_list() {
    let h = Harness::new();
    h.app.set_synced(true);
    h.runner()(Cmd::SetFilter("meetings".into()));
    h.app.set_filter("meetings".into());
    settle();
    assert!(h.chats().is_empty(), "the demo has no meeting chat");
    assert!(!find_label(&h.app, "No meeting chats").is_empty());
    assert!(
        find_label(&h.app, "Favorites").is_empty(),
        "no empty section header over the message"
    );
    let clear = with_role(&h.app, "Clear filter", AccessibleRole::Button);
    assert_eq!(clear.len(), 1);
    click(&clear[0]);
    settle();
    assert_eq!(h.app.get_filter(), "all");
    assert!(!h.chats().is_empty(), "every chat again");
    assert!(find_label(&h.app, "No meeting chats").is_empty());
}

#[test]
fn the_filters_fit_one_row_and_the_rest_are_in_the_more_menu() {
    let h = Harness::new();
    let y_of = |name: &str| {
        with_role(&h.app, name, AccessibleRole::Button)
            .first()
            .unwrap_or_else(|| panic!("the {name} chip"))
            .absolute_position()
            .y
    };
    let row = y_of("Unread");
    assert_eq!(y_of("Channels"), row);
    assert_eq!(y_of("Chats"), row);
    assert_eq!(y_of("More filters"), row, "one row");
    assert!(
        with_role(&h.app, "Drafts", AccessibleRole::Button)
            .iter()
            .all(|e| e.absolute_position().y != row),
        "Drafts is not a chip of the row"
    );
}

// ---- Communities -------------------------------------------------------------------------

#[test]
fn a_community_shows_its_letters_not_the_same_letter_as_every_other() {
    let h = Harness::new();
    h.app
        .global::<TeamsStore>()
        .set_communities(slint::ModelRc::new(slint::VecModel::from(vec![
            TCommunity {
                id: "42".into(),
                name: "All Company".into(),
                initials: "AC".into(),
                ..Default::default()
            },
        ])));
    settle();
    assert!(!find_label(&h.app, "AC").is_empty());
}

// ---- the small dialogs -------------------------------------------------------------------

#[test]
fn leaving_a_channel_is_answered_from_the_keyboard() {
    let h = Harness::new();
    let log = record_lists(&h.app);
    let ls = h.app.global::<ListStore>();
    ls.set_dialog_target("19:private@thread.tacv2".into());
    ls.set_dialog("leave-channel".into());
    settle();
    assert!(!find_label(&h.app, "Leave this channel?").is_empty());
    escape(&h.app);
    assert_eq!(ls.get_dialog(), "", "Esc closes it");
    assert!(log.borrow().is_empty(), "and leaves nothing");

    ls.set_dialog("leave-channel".into());
    settle();
    enter(&h.app);
    assert_eq!(ls.get_dialog(), "", "Enter answers it");
    assert_eq!(*log.borrow(), ["channel-leave 19:private@thread.tacv2"]);
}

#[test]
fn removing_the_history_is_answered_from_the_keyboard() {
    let h = Harness::new();
    h.select(BACKEND);
    let log = record_lists(&h.app);
    let store = h.app.global::<ChatHeaderStore>();
    store.set_remove_history(BACKEND.into());
    settle();
    escape(&h.app);
    assert_eq!(store.get_remove_history(), "");
    assert!(log.borrow().is_empty());

    store.set_remove_history(BACKEND.into());
    settle();
    enter(&h.app);
    assert_eq!(*log.borrow(), [format!("remove-history {BACKEND}")]);
    assert_eq!(store.get_remove_history(), "");
}

/// The dialogs are as tall as their content: at the largest text the buttons are still inside.
#[test]
fn the_small_dialogs_hold_their_buttons_at_the_largest_text() {
    let h = Harness::new();
    h.app.global::<Theme>().set_font_scale(2.0);
    let ls = h.app.global::<ListStore>();
    ls.set_dialog_target("19:private@thread.tacv2".into());
    for (state, dialog, button) in [
        ("leave-channel", "LeaveChannelDialog", "Leave"),
        ("new-section", "SectionDialog", "Create"),
    ] {
        ls.set_dialog(state.into());
        settle();
        let frame = ElementHandle::find_by_element_type_name(&h.app, dialog)
            .next()
            .unwrap_or_else(|| panic!("the {dialog}"));
        let bottom = frame.absolute_position().y + frame.size().height;
        let b = with_role(&h.app, button, AccessibleRole::Button)
            .pop()
            .unwrap_or_else(|| panic!("the {button} button"));
        let b_bottom = b.absolute_position().y + b.size().height;
        assert!(
            b_bottom <= bottom + 0.5,
            "{button} ends at {b_bottom}, the dialog at {bottom}"
        );
        ls.set_dialog("".into());
        settle();
    }
}

// ---- Arabic ------------------------------------------------------------------------------

#[test]
fn the_shell_strings_that_stayed_english_are_arabic() {
    let h = Harness::new();
    h.select(BACKEND);
    let find = h.app.global::<FindStore>();
    find.set_chat_find_open(true);
    find.set_chat_find_query("a".into());
    find.set_details_open(true);
    settle();
    arabic();
    settle();
    for (english, arabic) in [
        ("Close find", "إغلاق البحث"),
        ("Previous match", "النتيجة السابقة"),
        ("In this chat", "في هذه الدردشة"),
        ("Close details", "إغلاق التفاصيل"),
    ] {
        assert!(
            !find_label(&h.app, arabic).is_empty(),
            "{english:?} is {arabic:?}"
        );
    }
    english();
}
