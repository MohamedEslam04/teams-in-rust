//! Settings > Chats > "When I jump to a chat with something new: Only show it in the list",
//! through the real window: the Catch up chip and keys, a click on a message card and the
//! notification path mark the chat in the chat list (scrolled into view, an outline in the accent
//! colour) and open nothing, so nothing is read and no Seen is sent. Enter or a click opens it,
//! Escape lets it go.

use super::catch_up::{alt, app_with_unread, tap, unread_row};
use super::*;
use crate::backend::Cmd;
use crate::{ListStore, MessageToastStore, SectionRow, SettingsStore};
use store::{ConvFilter, ConvKind, ConversationRow, MessageRow};

fn jump_in_list(app: &AppWindow, on: bool) {
    app.global::<SettingsStore>().set_jump_in_list(on);
}

fn cursor(app: &AppWindow) -> String {
    app.global::<ListStore>().get_cursor_id().to_string()
}

/// Lets the `changed` handlers run (the list scrolls and takes the keyboard on them).
fn settle() {
    for _ in 0..10 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
}

#[test]
fn the_chip_only_marks_the_first_unread_chat_and_opens_nothing() {
    let (app, log) = app_with_unread();
    jump_in_list(&app, true);
    find_label(&app, "Catch up · 3")[0].mock_single_click(PointerEventButton::Left);
    settle();
    assert!(
        log.borrow().is_empty(),
        "no chat was selected, so none was read"
    );
    assert_eq!(app.get_current_id(), "c1", "the open chat is unchanged");
    assert_eq!(cursor(&app), "c3", "the one that mentions me is marked");
}

#[test]
fn catching_up_again_moves_the_mark_to_the_next_chat_with_something_new() {
    let (app, log) = app_with_unread();
    jump_in_list(&app, true);
    let chip = || find_label(&app, "Catch up · 3")[0].mock_single_click(PointerEventButton::Left);
    chip();
    settle();
    assert_eq!(cursor(&app), "c3");
    chip();
    settle();
    assert_eq!(cursor(&app), "c4");
    chip();
    settle();
    assert_eq!(
        cursor(&app),
        "c2",
        "it wraps around, never stays on the marked chat"
    );
    assert!(log.borrow().is_empty());
    assert!(
        app.get_banner().is_empty(),
        "no \"all caught up\" while one is marked"
    );
}

#[test]
fn the_keys_move_the_mark_from_the_marked_chat() {
    let (app, log) = app_with_unread();
    jump_in_list(&app, true);
    alt(&app, Key::DownArrow);
    settle();
    assert_eq!(cursor(&app), "c2");
    alt(&app, Key::DownArrow);
    settle();
    assert_eq!(cursor(&app), "c3");
    alt(&app, Key::DownArrow);
    settle();
    assert_eq!(cursor(&app), "c4");
    alt(&app, Key::UpArrow);
    settle();
    assert_eq!(cursor(&app), "c3");
    assert!(log.borrow().is_empty());
    assert_eq!(app.get_current_id(), "c1");
}

#[test]
fn enter_opens_the_marked_chat_and_escape_lets_it_go() {
    let (app, log) = app_with_unread();
    jump_in_list(&app, true);
    alt(&app, Key::DownArrow);
    settle();
    assert_eq!(cursor(&app), "c2");
    tap(&app, Key::Escape);
    assert_eq!(cursor(&app), "", "Escape clears the mark");
    assert!(log.borrow().is_empty());

    alt(&app, Key::DownArrow);
    settle();
    tap(&app, Key::Return);
    assert_eq!(*log.borrow(), vec!["c2"], "Enter opens it, the normal way");
    assert_eq!(cursor(&app), "", "and the mark is gone");
}

#[test]
fn a_click_on_the_marked_row_opens_it_and_opening_any_chat_clears_the_mark() {
    let (app, log) = app_with_unread();
    jump_in_list(&app, true);
    alt(&app, Key::DownArrow);
    settle();
    assert_eq!(cursor(&app), "c2");
    find_label(&app, "Omar")[0].mock_single_click(PointerEventButton::Left);
    assert_eq!(*log.borrow(), vec!["c2"]);
    assert_eq!(cursor(&app), "");

    // Another way of opening a chat clears the mark too.
    alt(&app, Key::DownArrow);
    settle();
    assert_ne!(cursor(&app), "");
    app.set_current_id("c4".into());
    assert_eq!(cursor(&app), "");
}

#[test]
fn with_the_setting_off_the_chip_and_keys_open_the_chat_as_before() {
    let (app, log) = app_with_unread();
    jump_in_list(&app, false);
    find_label(&app, "Catch up · 3")[0].mock_single_click(PointerEventButton::Left);
    assert_eq!(*log.borrow(), vec!["c3"]);
    assert_eq!(cursor(&app), "");
}

#[test]
fn a_chat_in_a_collapsed_section_opens_the_section_first() {
    let (app, log) = app_with_unread();
    jump_in_list(&app, true);
    app.set_chats_main(ModelRc::new(VecModel::from(vec![
        crate::ui_tests::chat_row("c1", "Sara"),
    ])));
    app.global::<ListStore>()
        .set_sections(ModelRc::new(VecModel::from(vec![SectionRow {
            id: "s1".into(),
            name: "Projects".into(),
            expanded: false,
            items: ModelRc::new(VecModel::from(vec![unread_row("c9", "Mona", false)])),
            ..Default::default()
        }])));
    let commands = Log::default();
    let l = commands.clone();
    app.global::<ListStore>()
        .on_command(move |name, arg| l.borrow_mut().push(format!("{name} {arg}")));
    app.invoke_reveal_chat("c9".into());
    settle();
    assert_eq!(*commands.borrow(), vec!["section-toggle s1"]);
    assert_eq!(cursor(&app), "c9");
    assert!(log.borrow().is_empty());
}

#[test]
fn a_chat_a_filter_hides_clears_the_filter_first() {
    let (app, log) = app_with_unread();
    jump_in_list(&app, true);
    app.set_filter("channels".into());
    let filters = Log::default();
    let l = filters.clone();
    app.on_set_filter(move |f| l.borrow_mut().push(f.to_string()));
    // The list under the "Channels" filter holds no such chat.
    app.invoke_reveal_chat("19:not-listed@thread.v2".into());
    settle();
    assert_eq!(app.get_filter(), "all");
    assert_eq!(*filters.borrow(), vec!["all"]);
    assert!(log.borrow().is_empty());
    assert_eq!(app.get_current_id(), "c1");
}

#[test]
fn a_click_on_a_message_card_only_marks_the_chat_when_asked_to() {
    let (app, _log) = app_with_unread();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Cmd>();
    crate::ui::message_toast::install(&app, tx);
    let store = app.global::<MessageToastStore>();

    jump_in_list(&app, true);
    store.invoke_open("c3".into());
    settle();
    assert!(rx.try_recv().is_err(), "nothing was sent to open the chat");
    assert_eq!(app.get_current_id(), "c1");
    assert_eq!(cursor(&app), "c3");

    jump_in_list(&app, false);
    app.global::<ListStore>().set_cursor_id("".into());
    store.invoke_open("c3".into());
    assert!(matches!(rx.try_recv(), Ok(Cmd::SelectChat(id)) if id == "c3"));
}

// ---- with the engine: nothing is read -------------------------------------------------

const SARA: &str = "19:jump-sara@thread.v2";
const HOUR: i64 = 3_600_000;

fn conv(id: &str, title: &str, ago: i64, unread: bool) -> ConversationRow {
    let now = teams_proto::time::now_ms();
    ConversationRow {
        id: id.into(),
        kind: ConvKind::Group,
        title: title.into(),
        team_id: None,
        team_name: None,
        last_activity_ms: now - ago,
        last_preview: String::new(),
        unread,
        favorite: false,
        read_horizon_ms: if unread { now - 5 * HOUR } else { i64::MAX },
    }
}

/// Twenty-five newer chats push "Sara chat" (unread, a message from her an hour ago) below the
/// bottom of the window.
fn harness() -> Harness {
    let h = Harness::new();
    h.engine.test_store(|st| {
        for c in st.conversations(ConvFilter::All, 1000).unwrap() {
            st.mark_read(&c.id, i64::MAX).unwrap();
        }
        for i in 0..25 {
            st.upsert_conversation(&conv(
                &format!("19:jump-fill{i}@thread.v2"),
                &format!("Filler {i}"),
                2000 + i * 1000,
                false,
            ))
            .unwrap();
        }
        st.upsert_conversation(&conv(SARA, "Sara chat", 2 * HOUR, true))
            .unwrap();
        st.upsert_message(&MessageRow {
            id: "jump-s1".into(),
            conversation_id: SARA.into(),
            parent_id: None,
            sender_mri: "8:sara".into(),
            sender_name: "Sara Hassan".into(),
            compose_ms: teams_proto::time::now_ms() - HOUR,
            edited_ms: None,
            deleted: false,
            message_type: "RichText/Html".into(),
            content_html: "<p>are you there?</p>".into(),
            client_message_id: None,
            reactions_json: "[]".into(),
        })
        .unwrap();
    });
    h.runner()(Cmd::SetFilter("all".into()));
    h
}

fn sara(h: &Harness) -> ConversationRow {
    h.engine
        .test_store(|st| st.conversation(SARA).unwrap().unwrap())
}

/// Where the chat's title is drawn, if its row is drawn (a row scrolled out draws nothing).
fn title_y(h: &Harness) -> Vec<f32> {
    find_label(&h.app, "Sara chat")
        .iter()
        .map(|e| e.absolute_position().y)
        .collect()
}

#[test]
fn the_chat_scrolls_into_view_marked_and_nothing_is_read() {
    let h = harness();
    h.select(NOTES);
    jump_in_list(&h.app, true);
    let before = sara(&h);
    assert!(before.unread);
    assert!(
        title_y(&h).iter().all(|&y| y >= 800.),
        "below the bottom of the window to begin with"
    );

    UiHandle::new(h.app.as_weak()).reveal_chat(SARA.into());
    settle();

    assert_eq!(h.app.get_current_id(), NOTES, "the open chat is unchanged");
    assert_eq!(cursor(&h.app), SARA, "the chat is marked");
    let y = title_y(&h);
    assert!(
        y.iter().any(|&y| (0. ..800.).contains(&y)),
        "scrolled into view: {y:?}"
    );
    let after = sara(&h);
    assert!(after.unread, "still unread: nothing marked it read");
    assert_eq!(
        after.read_horizon_ms, before.read_horizon_ms,
        "no read position moved"
    );
}

#[test]
fn enter_then_opens_it_and_reads_it() {
    let h = harness();
    h.select(NOTES);
    jump_in_list(&h.app, true);
    UiHandle::new(h.app.as_weak()).reveal_chat(SARA.into());
    settle();
    tap(&h.app, Key::Return);
    assert_eq!(h.app.get_current_id(), SARA);
    assert_eq!(cursor(&h.app), "");
    assert!(!sara(&h).unread, "opened, so read as always");
}
