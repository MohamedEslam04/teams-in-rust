//! The chat header's Teams basics, driven through the real window: "View and add participants"
//! for group chats only (a 1:1 chat has none), the "More chat options" menu (Share screen, Mark as unread, Move to
//! section, Mute, Copy link, Remove chat history) and the call button's dropdown. The engine is
//! offline, so account calls are skipped and only the local state changes.

use super::settings::Home;
use super::*;
use crate::backend::settings::{Local, look};
use crate::backend::{ListsCmd, MediaCmd, PeopleCmd};
use crate::data::HeaderData;
use crate::ui::settings::apply_look;
use crate::{
    CallChatStore, CallStore, ChatHeaderStore, FindStore, ListStore, MediaStore, PeopleStore, Theme,
};
use i_slint_backend_testing::AccessibleRole;

const DIRECT: &str =
    "19:00000000-0000-0000-0000-000000000001_00000000-0000-0000-0000-000000000002@unq.gbl.spaces";

fn buttons(app: &AppWindow, label: &str) -> Vec<ElementHandle> {
    ElementHandle::find_by_accessible_label(app, label)
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .collect()
}

fn button(app: &AppWindow, label: &str) -> ElementHandle {
    let mut b = buttons(app, label);
    assert_eq!(b.len(), 1, "one '{label}' button");
    b.remove(0)
}

/// The header's chat menu, opened.
fn open_more(app: &AppWindow) {
    click(&button(app, "More chat options"));
}

/// Labels of the open header menu, top to bottom.
fn menu_items(app: &AppWindow) -> Vec<String> {
    let mut v: Vec<_> = ElementHandle::find_by_element_type_name(app, "MenuItem")
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .collect();
    v.sort_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
    v.iter().map(label).collect()
}

fn menu_item(app: &AppWindow, name: &str) -> ElementHandle {
    ElementHandle::find_by_element_type_name(app, "MenuItem")
        .find(|r| label(r) == name)
        .unwrap_or_else(|| panic!("menu item {name:?} in {:?}", menu_items(app)))
}

/// `ListStore` commands go to the engine (as `main.rs` wires them) and are recorded.
fn wire_lists(h: &Harness) -> Log {
    let log = Log::default();
    let run = h.runner();
    let l = log.clone();
    h.app.global::<ListStore>().on_command(move |name, arg| {
        l.borrow_mut()
            .push(format!("{name} {}", arg.replace('\t', " | ")));
        // The clipboard is not touched in tests.
        if name == "copy-link" {
            return;
        }
        if let Some(c) = ListsCmd::parse(&name, &arg) {
            run(Cmd::Lists(c));
        }
    });
    log
}

fn wire_people(h: &Harness) -> Log {
    let log = Log::default();
    let run = h.runner();
    let l = log.clone();
    h.app.global::<PeopleStore>().on_command(move |name, arg| {
        l.borrow_mut().push(format!("{name} {arg}"));
        if let Some(c) = PeopleCmd::parse(&name, &arg) {
            run(Cmd::People(c));
        }
    });
    log
}

fn listed(h: &Harness, id: &str) -> bool {
    h.chats().iter().any(|c| c.id == id)
}

/// Teams free has a read-only calendar, so its chat menu has no "Schedule a meeting".
#[test]
fn a_personal_account_has_no_schedule_a_meeting_in_the_chat_menu() {
    let h = Harness::new();
    h.select(BACKEND);
    h.app.global::<crate::AccountStore>().set_personal(true);
    open_more(&h.app);
    let items = menu_items(&h.app);
    assert!(
        !items.contains(&"Schedule a meeting".to_string()),
        "{items:?}"
    );
    assert!(items.contains(&"Share screen".to_string()), "{items:?}");
}

#[test]
fn the_menu_has_the_teams_items_in_order() {
    let h = Harness::new();
    h.select(BACKEND);
    open_more(&h.app);
    assert_eq!(
        menu_items(&h.app),
        [
            "Schedule a meeting",
            "Share screen",
            "Open in split view",
            "Mark as unread",
            "Move to section",
            "Mute",
            "Copy link",
            "Jump to first message",
            "Jump to a date",
            "Remove chat history"
        ]
    );
    // Teams greys Share screen out when it can't share (here: a group chat, no call).
    assert_eq!(
        menu_item(&h.app, "Share screen").accessible_enabled(),
        Some(false)
    );
}

#[test]
fn channels_have_no_chat_menu() {
    let h = Harness::new();
    h.runner()(Cmd::SelectChannel(
        "19:team1@thread.tacv2".into(),
        "General".into(),
    ));
    assert!(buttons(&h.app, "More chat options").is_empty());
}

#[test]
fn mark_as_unread_marks_the_open_chat() {
    let h = Harness::new();
    let marked = Log::default();
    let m = marked.clone();
    h.app
        .on_mark_chat_unread(move |id| m.borrow_mut().push(id.to_string()));
    h.select(BACKEND);
    open_more(&h.app);
    click(&menu_item(&h.app, "Mark as unread"));
    assert_eq!(*marked.borrow(), [BACKEND]);
    assert!(menu_items(&h.app).is_empty(), "the menu closed");
}

#[test]
fn mute_from_the_header_mutes_the_chat_and_then_offers_unmute() {
    let h = Harness::new();
    let log = wire_lists(&h);
    h.select(BACKEND);
    open_more(&h.app);
    click(&menu_item(&h.app, "Mute"));
    assert_eq!(*log.borrow(), [format!("mute {BACKEND}")]);
    assert!(h.engine.test_is_muted(BACKEND));
    assert!(h.app.get_current_muted());
    open_more(&h.app);
    click(&menu_item(&h.app, "Unmute"));
    assert!(!h.engine.test_is_muted(BACKEND));
    assert!(!h.app.get_current_muted());
}

#[test]
fn copy_link_and_move_to_section_reuse_the_list_commands() {
    let h = Harness::new();
    let log = wire_lists(&h);
    h.runner()(Cmd::Lists(ListsCmd::NewSection {
        move_chat: None,
        name: "Ops".into(),
    }));
    h.select(BACKEND);
    open_more(&h.app);
    click(&menu_item(&h.app, "Copy link"));
    assert_eq!(
        log.borrow().last().unwrap(),
        &format!("copy-link {BACKEND}")
    );

    open_more(&h.app);
    click(&menu_item(&h.app, "Move to section"));
    let items = menu_items(&h.app);
    assert!(items.contains(&"Ops".to_string()), "{items:?}");
    assert!(items.contains(&"New section".to_string()));
    click(&menu_item(&h.app, "Ops"));
    let moved = log.borrow().last().unwrap().clone();
    assert!(moved.starts_with(&format!("move {BACKEND} | ")), "{moved}");
    let ops = h
        .app
        .global::<ListStore>()
        .get_sections()
        .iter()
        .find(|s| s.name == "Ops")
        .unwrap();
    assert!(ops.items.iter().any(|c| c.id == BACKEND));

    open_more(&h.app);
    click(&menu_item(&h.app, "Move to section"));
    click(&menu_item(&h.app, "New section"));
    let ls = h.app.global::<ListStore>();
    assert_eq!(ls.get_dialog(), "new-section");
    assert_eq!(ls.get_dialog_target(), BACKEND);
}

#[test]
fn remove_chat_history_asks_first_then_clears_the_chat_for_me() {
    let h = Harness::new();
    let log = wire_lists(&h);
    h.select(BACKEND);
    assert!(listed(&h, BACKEND));
    open_more(&h.app);
    click(&menu_item(&h.app, "Remove chat history"));
    assert_eq!(
        h.app.global::<ChatHeaderStore>().get_remove_history(),
        BACKEND
    );
    assert!(!find_label(&h.app, "Remove chat history?").is_empty());
    assert!(log.borrow().is_empty(), "nothing before the confirmation");

    click(&button(&h.app, "Cancel"));
    assert_eq!(h.app.global::<ChatHeaderStore>().get_remove_history(), "");
    assert!(log.borrow().is_empty());

    open_more(&h.app);
    click(&menu_item(&h.app, "Remove chat history"));
    click(&button(&h.app, "Remove"));
    assert_eq!(*log.borrow(), [format!("remove-history {BACKEND}")]);
    assert!(h.engine.test_is_hidden(BACKEND));
    assert!(!listed(&h, BACKEND), "the chat left the list");
    assert_eq!(h.app.get_current_id(), "", "and is closed");
    assert!(
        h.engine.latest_message_id(BACKEND).is_none(),
        "its cached messages are gone"
    );
}

#[test]
fn a_one_on_one_chat_has_no_participants_button() {
    // Its two people are in its title; a third joins through a call, which makes a group chat
    // (the user, 2026-12-02: no People or Add people in a 1:1 chat).
    let h = Harness::new();
    wire_people(&h);
    h.select(DIRECT);
    assert_eq!(h.app.global::<PeopleStore>().get_member_count(), 2);
    assert!(buttons(&h.app, "View and add participants").is_empty());
}

#[test]
fn the_participants_button_is_for_chats_with_members_only() {
    let h = Harness::new();
    h.select(NOTES);
    assert!(buttons(&h.app, "View and add participants").is_empty());
}

#[test]
fn hiding_a_chat_offers_undo_and_undo_brings_it_back() {
    let h = Harness::new();
    h.engine.render_dirty();
    assert!(listed(&h, BACKEND));
    h.runner()(Cmd::Lists(ListsCmd::Hide(BACKEND.into())));
    assert!(h.engine.test_is_hidden(BACKEND));
    assert!(!listed(&h, BACKEND), "the chat left the list");
    assert_eq!(h.app.get_banner().as_str(), "Chat hidden");

    // The first undo offered carries number 1 (the button of the notice sends it).
    h.runner()(Cmd::Undo(1));
    assert!(!h.engine.test_is_hidden(BACKEND));
    assert!(listed(&h, BACKEND), "the chat is back in the list");
}

#[test]
fn an_undo_that_was_replaced_does_nothing() {
    let h = Harness::new();
    h.runner()(Cmd::Lists(ListsCmd::Hide(BACKEND.into())));
    // Another notice replaced it (number 2), so the first one's button is dead.
    h.runner()(Cmd::Lists(ListsCmd::Hide(DIRECT.into())));
    h.runner()(Cmd::Undo(1));
    assert!(h.engine.test_is_hidden(BACKEND));
    h.runner()(Cmd::Undo(2));
    assert!(!h.engine.test_is_hidden(DIRECT));
}

const OOF_PERSON: &str = "8:orgid:00000000-0000-0000-0000-0000000000f7";
const OOF_CHAT: &str =
    "19:00000000-0000-0000-0000-000000000001_00000000-0000-0000-0000-0000000000f7@unq.gbl.spaces";

/// The "<Name> is out of office" strip above the composer (not the caption text inside it).
fn oof_notice(app: &AppWindow, name: &str) -> Vec<ElementHandle> {
    ElementHandle::find_by_accessible_label(app, &format!("{name} is out of office"))
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Groupbox))
        .collect()
}

#[test]
fn a_one_on_one_chat_says_above_the_composer_when_the_other_person_is_out_of_office() {
    let store = Store::open_in_memory().unwrap();
    demo::seed(&store, teams_proto::time::now_ms()).unwrap();
    store
        .upsert_conversation(&store::ConversationRow {
            id: OOF_CHAT.into(),
            kind: store::ConvKind::OneOnOne,
            title: "Layla Omar".into(),
            team_id: None,
            team_name: None,
            last_activity_ms: teams_proto::time::now_ms() - 60_000,
            last_preview: "See you".into(),
            unread: false,
            favorite: false,
            read_horizon_ms: 0,
        })
        .unwrap();
    let h = Harness::with_store(store);
    h.select(OOF_CHAT);
    assert!(
        oof_notice(&h.app, "Layla Omar").is_empty(),
        "present people have none"
    );

    h.engine
        .test_set_oof(OOF_PERSON, Some("Back on Monday".into()));
    h.engine.render_dirty();
    assert_eq!(oof_notice(&h.app, "Layla Omar").len(), 1);
    assert_eq!(h.app.get_current_oof_note(), "Back on Monday");

    h.engine.test_set_oof(OOF_PERSON, None);
    h.engine.render_dirty();
    assert!(
        oof_notice(&h.app, "Layla Omar").is_empty(),
        "back in the office"
    );
}

#[test]
fn a_chat_that_is_not_one_on_one_never_shows_the_out_of_office_strip() {
    let h = Harness::new();
    h.select(BACKEND);
    UiHandle::new(h.app.as_weak()).header(HeaderData {
        id: BACKEND.into(),
        title: "Backend".into(),
        kind: "group".into(),
        oof: true,
        ..Default::default()
    });
    assert!(oof_notice(&h.app, "Backend").is_empty());
}

// ---- "Header: slim" (PR L3) -----------------------------------------------------------------

type Rect = (f32, f32, f32, f32);

fn frames() {
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
}

/// Applies Classic with the header tall or slim to the window, as Settings does.
fn header_slim(app: &AppWindow, slim: bool) {
    let home = Home::new("chat-header-slim");
    let mut lk = look(&Local::load(&home.config_dir()), None, None, 0);
    lk.style.layout.header_slim = slim;
    apply_look(&app.global::<Theme>(), &lk);
    frames();
}

/// The open chat's header.
fn pane_header(app: &AppWindow) -> Rect {
    let h: Vec<Rect> = ElementHandle::find_by_element_type_name(app, "ChatPaneHeader")
        .map(|e| rect(&e))
        .filter(|r| r.2 > r.0)
        .collect();
    assert_eq!(h.len(), 1, "one chat header");
    h[0]
}

/// The header's buttons: label and place.
fn header_buttons(app: &AppWindow) -> Vec<(String, Rect)> {
    let header = ElementHandle::find_by_element_type_name(app, "ChatPaneHeader")
        .find(|e| e.size().width > 0.)
        .expect("the chat header");
    let mut v: Vec<(String, Rect)> = header
        .query_descendants()
        .match_accessible_role(AccessibleRole::Button)
        .find_all()
        .iter()
        .filter(|e| e.size().width > 0.)
        .map(|e| (label(e), rect(e)))
        .collect();
    v.sort_by(|a, b| a.1.0.total_cmp(&b.1.0));
    v
}

#[test]
fn every_header_button_stays_reachable_and_at_least_24px_in_slim() {
    let h = Harness::new();
    h.select(BACKEND);
    let tall = header_buttons(&h.app);
    assert!(tall.len() >= 5, "a group chat's header buttons: {tall:?}");
    assert_eq!(pane_header(&h.app).3 - pane_header(&h.app).1, 60.);
    header_slim(&h.app, true);
    let head = pane_header(&h.app);
    assert_eq!(head.3 - head.1, 44., "the slim header");
    let slim = header_buttons(&h.app);
    let names = |v: &[(String, Rect)]| v.iter().map(|b| b.0.clone()).collect::<Vec<_>>();
    assert_eq!(names(&slim), names(&tall), "every button stays");
    for (name, r) in &slim {
        assert!(
            r.2 - r.0 >= 24. && r.3 - r.1 >= 24.,
            "{name} {r:?} is at least 24 px"
        );
        assert!(
            r.1 >= head.1 - 0.5 && r.3 <= head.3 + 0.5,
            "{name} {r:?} is inside the header {head:?}"
        );
    }
    header_slim(&h.app, false);
    assert_eq!(names(&header_buttons(&h.app)), names(&tall));
}

#[test]
fn the_panes_start_right_under_a_slim_header_and_reach_the_bottom() {
    let h = Harness::new();
    h.select(BACKEND);
    let app = &h.app;
    let pane = |name: &str| -> Rect {
        let v: Vec<Rect> = ElementHandle::find_by_element_type_name(app, name)
            .map(|e| rect(&e))
            .filter(|r| r.2 > r.0)
            .collect();
        assert_eq!(v.len(), 1, "one {name}");
        v[0]
    };
    let open = |tab: &str, details: bool| {
        let f = app.global::<FindStore>();
        f.set_chat_tab(tab.into());
        f.set_details_open(details);
        frames();
    };
    for (name, tab, details) in [
        ("StorylineView", "storyline", false),
        ("SharedView", "shared", false),
        ("RecapsChatPane", "recap", false),
        ("DetailsPane", "chat", true),
    ] {
        header_slim(app, false);
        open(tab, details);
        let tall = pane(name);
        assert_eq!(tall.1, pane_header(app).3, "{name} under the tall header");
        header_slim(app, true);
        let slim = pane(name);
        let head = pane_header(app);
        assert_eq!(head.3 - head.1, 44.);
        assert_eq!(slim.1, head.3, "{name} starts right under the slim header");
        assert_eq!(slim.3, tall.3, "{name} reaches the bottom");
        open("chat", false);
    }
}

#[test]
fn the_split_pane_follows_slim_and_the_call_chat_keeps_60px() {
    let h = Harness::new();
    let run = h.runner();
    h.app.global::<MediaStore>().on_command(move |n, a| {
        if let Some(c) = MediaCmd::parse(&n, &a) {
            run(Cmd::Media(c));
        }
    });
    h.select(NOTES);
    h.app
        .global::<MediaStore>()
        .invoke_command("split".into(), BACKEND.into());
    let heads = |app: &AppWindow| -> Vec<f32> {
        ElementHandle::find_by_element_id(app, "ChatColumn::head")
            .map(|e| e.size().height)
            .filter(|h| *h > 0.)
            .collect()
    };
    header_slim(&h.app, true);
    assert_eq!(heads(&h.app), [44.], "the split pane's header");
    header_slim(&h.app, false);
    assert_eq!(heads(&h.app), [60.]);

    // The call's chat beside the stage.
    let app = new_window();
    app.window().set_size(LogicalSize::new(1200., 800.));
    app.set_login_state("ready".into());
    app.show().unwrap();
    let call = app.global::<CallStore>();
    call.set_phase("connected".into());
    call.set_panel("chat".into());
    app.global::<CallChatStore>().set_open(true);
    header_slim(&app, true);
    assert_eq!(heads(&app), [60.], "the call's chat keeps today's header");
}
