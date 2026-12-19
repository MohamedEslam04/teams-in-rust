//! The chat list beyond Favorites / Chats / Teams (plan 8.1 to 8.3, 8.5), driven through the real
//! window: sections, the chat item menu, the filter pills, the list options and the channel
//! menu. The window's `ListStore` commands are wired to the engine the way `main.rs` wires them;
//! the engine has no network, so account calls are skipped and only the local state changes.

use super::*;
use crate::ListStore;
use crate::backend::ListsCmd;
use crate::lists_sort::SortBy;
use serde_json::json;
use store::{ConvKind, ConversationRow};
use teams_proto::chat_sections::ChatSection;
use teams_proto::sections::{Folder, FolderItem, FolderKind, Folders};

const STANDUP: &str = "19:standup@thread.v2";
const GENERAL: &str = "19:team1@thread.tacv2";
const TECH: &str = "19:tech@thread.tacv2";
const MEETING: &str = "19:meeting@thread.v2";
const AHMED: &str =
    "19:00000000-0000-0000-0000-000000000001_00000000-0000-0000-0000-000000000002@unq.gbl.spaces";

/// Sends every `ListStore` command to the engine and records `"<name> <argument>"`.
fn wire(h: &Harness) -> Log {
    let log = Log::default();
    let run = h.runner();
    let l = log.clone();
    h.app.global::<ListStore>().on_command(move |name, arg| {
        l.borrow_mut()
            .push(format!("{name} {}", arg.replace('\t', " | ")));
        if let Some(c) = ListsCmd::parse(&name, &arg) {
            run(Cmd::Lists(c));
        }
    });
    log
}

fn ls(app: &AppWindow) -> ListStore<'_> {
    app.global::<ListStore>()
}

fn section_names(app: &AppWindow) -> Vec<String> {
    ls(app)
        .get_sections()
        .iter()
        .map(|s| s.name.to_string())
        .collect()
}

fn section_items(app: &AppWindow, name: &str) -> Vec<String> {
    ls(app)
        .get_sections()
        .iter()
        .find(|s| s.name == name)
        .map(|s| s.items.iter().map(|c| c.id.to_string()).collect())
        .unwrap_or_default()
}

fn ids_in(rows: slint::ModelRc<crate::ChatRow>) -> Vec<String> {
    rows.iter().map(|c| c.id.to_string()).collect()
}

fn folders(list: Vec<(&str, &str, Vec<&str>)>) -> Folders {
    Folders {
        folders: list
            .into_iter()
            .map(|(id, name, items)| Folder {
                id: id.into(),
                name: name.into(),
                kind: FolderKind::User,
                folder_type: "UserCreated".into(),
                expanded: true,
                items: items
                    .into_iter()
                    .map(|c| FolderItem {
                        conversation_id: c.into(),
                        thread_type: "chat".into(),
                    })
                    .collect(),
            })
            .collect(),
        ..Folders::default()
    }
}

/// A harness whose demo store also has a meeting chat.
fn harness() -> Harness {
    let store = Store::open_in_memory().unwrap();
    demo::seed(&store, teams_proto::time::now_ms()).unwrap();
    store
        .upsert_conversation(&ConversationRow {
            id: MEETING.into(),
            kind: ConvKind::Meeting,
            title: "Sprint review".into(),
            team_id: None,
            team_name: None,
            last_activity_ms: teams_proto::time::now_ms() - 60_000,
            last_preview: "Recording started".into(),
            unread: false,
            favorite: false,
            read_horizon_ms: 0,
        })
        .unwrap();
    // A private channel that has not had any activity yet (it only shows in the Teams view).
    store
        .upsert_conversation(&ConversationRow {
            id: "19:private@thread.tacv2".into(),
            kind: ConvKind::Channel,
            title: "Leads".into(),
            team_id: Some("19:team1@thread.tacv2".into()),
            team_name: Some("Contoso Ltd.".into()),
            last_activity_ms: 0,
            last_preview: String::new(),
            unread: false,
            favorite: false,
            read_horizon_ms: 0,
        })
        .unwrap();
    let h = Harness::with_store(store);
    // The Quick views start collapsed: these tests click rows by position, and an item menu that
    // opens over the section below would cover the next row.
    h.app.global::<crate::QuickViewsStore>().set_open(false);
    // Tall enough that the Teams and channels rows are on screen below the chats and the Quick
    // views header, short enough that a chat's item menu opens upwards and does not cover them.
    h.app
        .window()
        .set_size(slint::LogicalSize::new(1200., 900.));
    // Render the list once so the rows exist.
    h.runner()(Cmd::SetFilter("all".into()));
    h
}

fn right_click(app: &AppWindow, e: &ElementHandle) {
    let p = e.absolute_position();
    let s = e.size();
    let at = LogicalPosition::new(p.x + s.width / 2., p.y + s.height / 2.);
    app.window()
        .dispatch_event(WindowEvent::PointerMoved { position: at });
    app.window().dispatch_event(WindowEvent::PointerPressed {
        position: at,
        button: PointerEventButton::Right,
    });
    app.window().dispatch_event(WindowEvent::PointerReleased {
        position: at,
        button: PointerEventButton::Right,
    });
}

/// Right-clicks the chat list row titled `title`.
fn open_item_menu(app: &AppWindow, title: &str) {
    let rows = find_label(app, title);
    assert!(!rows.is_empty(), "a row titled {title:?}");
    right_click(app, &rows[0]);
}

/// Labels of the open list menu (the rows of `MenuItem`), top to bottom.
fn menu_rows(app: &AppWindow) -> Vec<String> {
    let mut v: Vec<_> = ElementHandle::find_by_element_type_name(app, "MenuItem").collect();
    v.sort_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
    v.iter().map(label).collect()
}

fn menu_row(app: &AppWindow, name: &str) -> ElementHandle {
    ElementHandle::find_by_element_type_name(app, "MenuItem")
        .find(|r| label(r) == name)
        .unwrap_or_else(|| panic!("menu row {name:?} in {:?}", menu_rows(app)))
}

/// Labels of the open menu's back rows (the first row of a second view).
fn back_rows(app: &AppWindow) -> Vec<String> {
    ElementHandle::find_by_element_type_name(app, "MenuBackRow")
        .map(|e| label(&e))
        .collect()
}

fn alt_key(app: &AppWindow, ch: &str) {
    key(app, Key::Alt, true);
    key(app, ch, true);
    key(app, ch, false);
    key(app, Key::Alt, false);
}

// ---- 8.1 sections ------------------------------------------------------------------------

#[test]
fn sections_of_the_account_show_between_favorites_and_chats_in_teams_order() {
    let h = harness();
    h.engine.test_set_folders(&folders(vec![
        ("s1", "Operations", vec![BACKEND]),
        ("s2", "Dev", vec![STANDUP, AHMED]),
    ]));
    h.runner()(Cmd::SetFilter("all".into()));
    assert_eq!(section_names(&h.app), vec!["Operations", "Dev"]);
    assert_eq!(section_items(&h.app, "Operations"), vec![BACKEND]);
    assert_eq!(section_items(&h.app, "Dev"), vec![STANDUP, AHMED]);
    // A chat in a section is not also in Chats or Favorites, even though it was starred.
    assert!(!ids_in(h.app.get_chats_main()).contains(&STANDUP.to_string()));
    assert!(!ids_in(h.app.get_chats_favorites()).contains(&BACKEND.to_string()));
    // The headers are drawn between the Favorites and Chats headers.
    let y = |name: &str| {
        find_label(&h.app, name)
            .iter()
            .map(|e| e.absolute_position().y as i32)
            .max()
    };
    // "Chats" is also a filter pill above the list: the header is the lowest one.
    let (fav, ops, dev, chats) = (
        y("Favorites"),
        y("Operations, expanded"),
        y("Dev, expanded"),
        y("Chats"),
    );
    assert!(
        fav < ops && ops < dev && dev < chats,
        "{fav:?} {ops:?} {dev:?} {chats:?}"
    );
}

/// At start-up the list draws the sections and favorites Teams had last time, before the
/// `conversationFolders` read answers: no empty Favorites, no missing sections.
#[test]
fn the_last_known_sections_and_favorites_show_at_start_before_teams_answers() {
    let h = harness();
    let mut f = folders(vec![("s1", "Operations", vec![BACKEND])]);
    f.folders.push(Folder {
        id: "fav".into(),
        name: "Favorites".into(),
        kind: FolderKind::Favorites,
        folder_type: "Favorites".into(),
        expanded: true,
        items: vec![FolderItem {
            conversation_id: STANDUP.into(),
            thread_type: "chat".into(),
        }],
    });
    h.engine.test_set_folders(&f);
    let saved = h
        .engine
        .test_store(|st| st.get_kv("lists-server").unwrap())
        .expect("the sections are saved");

    // The next start: the same store, nothing read from Teams yet.
    let store = Store::open_in_memory().unwrap();
    demo::seed(&store, teams_proto::time::now_ms()).unwrap();
    store.set_kv("lists-server", &saved).unwrap();
    let next = Harness::with_store(store);
    next.runner()(Cmd::SetFilter("all".into()));
    assert_eq!(section_names(&next.app), vec!["Operations"]);
    assert_eq!(section_items(&next.app, "Operations"), vec![BACKEND]);
    assert!(ids_in(next.app.get_chats_favorites()).contains(&STANDUP.to_string()));

    // What Teams answers then replaces them.
    next.engine
        .test_set_folders(&folders(vec![("s2", "Dev", vec![AHMED])]));
    next.runner()(Cmd::SetFilter("all".into()));
    assert_eq!(section_names(&next.app), vec!["Dev"]);
    assert!(!ids_in(next.app.get_chats_favorites()).contains(&STANDUP.to_string()));
}

#[test]
fn a_new_section_from_the_move_menu_is_created_and_takes_the_chat() {
    let h = harness();
    let log = wire(&h);
    open_item_menu(&h.app, "Morning Standup");
    click(&menu_row(&h.app, "Move to section"));
    // The submenu offers Favorites, then "New section".
    assert_eq!(
        menu_rows(&h.app).last().map(String::as_str),
        Some("New section")
    );
    click(&menu_row(&h.app, "New section"));
    assert_eq!(ls(&h.app).get_dialog(), "new-section");
    assert_eq!(ls(&h.app).get_dialog_target(), STANDUP);
    // The name dialog has the focus: type a name and press Enter.
    type_text(&h.app, "Ops");
    enter(&h.app);
    assert_eq!(ls(&h.app).get_dialog(), "", "the dialog closes");
    assert_eq!(*log.borrow(), vec![format!("new-section {STANDUP} | Ops")]);
    assert_eq!(section_names(&h.app), vec!["Ops"]);
    assert_eq!(section_items(&h.app, "Ops"), vec![STANDUP]);
    let (local, _) = h.engine.test_lists();
    assert_eq!(local.sections.len(), 1);
    assert_eq!(local.assign.get(STANDUP), Some(&local.sections[0].0));
}

#[test]
fn move_to_a_section_and_remove_from_section_round_trip() {
    let h = harness();
    wire(&h);
    let run = h.runner();
    run(Cmd::Lists(ListsCmd::NewSection {
        move_chat: None,
        name: "Ops".into(),
    }));
    let id = h.engine.test_lists().0.sections[0].0.clone();
    run(Cmd::Lists(ListsCmd::Move(AHMED.into(), id.clone())));
    assert_eq!(section_items(&h.app, "Ops"), vec![AHMED]);
    // The item menu of a chat in a section offers "Remove from section".
    open_item_menu(&h.app, "Ahmed Ali");
    assert!(menu_rows(&h.app).contains(&"Remove from section".to_string()));
    click(&menu_row(&h.app, "Remove from section"));
    assert!(section_items(&h.app, "Ops").is_empty());
    assert!(ids_in(h.app.get_chats_main()).contains(&AHMED.to_string()));
    // Moving to Favorites uses the Favorites section.
    run(Cmd::Lists(ListsCmd::Move(AHMED.into(), "favorites".into())));
    assert!(ids_in(h.app.get_chats_favorites()).contains(&AHMED.to_string()));
}

#[test]
fn sections_can_be_renamed_and_deleted_and_names_are_checked() {
    let h = harness();
    let run = h.runner();
    let new = |name: &str| {
        Cmd::Lists(ListsCmd::NewSection {
            move_chat: Some(STANDUP.into()),
            name: name.into(),
        })
    };
    run(new("Ops"));
    run(new("ops")); // same name, other case: refused
    run(new("   ")); // empty: refused
    assert_eq!(section_names(&h.app), vec!["Ops"]);
    let id = h.engine.test_lists().0.sections[0].0.clone();
    run(Cmd::Lists(ListsCmd::RenameSection(
        id.clone(),
        "Platform".into(),
    )));
    assert_eq!(section_names(&h.app), vec!["Platform"]);
    run(Cmd::Lists(ListsCmd::DeleteSection(id)));
    assert!(section_names(&h.app).is_empty());
    assert!(
        ids_in(h.app.get_chats_main()).contains(&STANDUP.to_string()),
        "the chat goes back to Chats"
    );
}

#[test]
fn clicking_a_section_header_collapses_it_and_alt_q_collapses_them_all() {
    let h = harness();
    let log = wire(&h);
    h.engine
        .test_set_folders(&folders(vec![("s1", "Operations", vec![BACKEND])]));
    h.runner()(Cmd::SetFilter("all".into()));
    assert!(ls(&h.app).get_sections().row_data(0).unwrap().expanded);
    click(&find_label(&h.app, "Operations, expanded")[0]);
    assert_eq!(*log.borrow(), vec!["section-toggle s1"]);
    assert!(!ls(&h.app).get_sections().row_data(0).unwrap().expanded);
    // Open it again; "Collapse all sections" from the list menu collapses them all.
    click(&find_label(&h.app, "Operations, collapsed")[0]);
    assert!(ls(&h.app).get_sections().row_data(0).unwrap().expanded);
    let more = ElementHandle::find_by_element_id(&h.app, "IconButton::touch")
        .filter(|b| b.absolute_position().x < 400. && b.absolute_position().y < 120.)
        .max_by(|a, b| a.absolute_position().x.total_cmp(&b.absolute_position().x))
        .expect("list menu button");
    click(&more);
    click(&find_label(&h.app, "Collapse all sections")[0]);
    assert!(!ls(&h.app).get_sections().row_data(0).unwrap().expanded);
    assert!(!ls(&h.app).get_favorites_open());
    assert!(!ls(&h.app).get_chats_open());
    assert!(!ls(&h.app).get_channels_open());
}

#[test]
fn alt_q_asks_to_collapse_every_section() {
    let app = app_with_messages(vec![]);
    let log = Log::default();
    {
        let l = log.clone();
        ls(&app).on_command(move |name, arg| l.borrow_mut().push(format!("{name} {arg}")));
    }
    composer(&app).mock_single_click(PointerEventButton::Left);
    alt_key(&app, "q");
    assert_eq!(*log.borrow(), vec!["collapse-all "]);
}

// ---- 8.2 chat item menu -----------------------------------------------------------------

#[test]
fn the_item_menu_of_a_chat_has_the_teams_entries() {
    let h = harness();
    wire(&h);
    open_item_menu(&h.app, "Ahmed Ali");
    assert_eq!(
        menu_rows(&h.app),
        vec![
            "Mark as unread",
            "Favorite",
            "Pop out chat",
            "Open in split view",
            "Move to section",
            "Snooze",
            "Mute",
            "Notify when available",
            "Manage apps",
            "Set workflows",
            "Copy link",
            "Remove chat history",
            "Hide"
        ]
    );
}

/// The MRI of the other person in the chat with Ahmed Ali.
const AHMED_MRI: &str = "8:orgid:00000000-0000-0000-0000-000000000002";

#[test]
fn notify_when_available_switches_to_turn_off_notifications_and_is_saved() {
    let h = harness();
    let log = wire(&h);
    open_item_menu(&h.app, "Ahmed Ali");
    click(&menu_row(&h.app, "Notify when available"));
    assert_eq!(
        log.borrow().last().unwrap(),
        &format!("notify-available {AHMED_MRI}")
    );
    // Kept for the next start, not only in memory.
    assert_eq!(h.engine.test_saved_watchers(), [AHMED_MRI]);
    h.runner()(Cmd::SetFilter("all".into()));
    open_item_menu(&h.app, "Ahmed Ali");
    let rows = menu_rows(&h.app);
    assert!(
        rows.contains(&"Turn off notifications".to_string()),
        "{rows:?}"
    );
    assert!(
        !rows.contains(&"Notify when available".to_string()),
        "{rows:?}"
    );
    click(&menu_row(&h.app, "Turn off notifications"));
    assert_eq!(
        log.borrow().last().unwrap(),
        &format!("notify-available-off {AHMED_MRI}")
    );
    assert!(h.engine.test_saved_watchers().is_empty());
    h.runner()(Cmd::SetFilter("all".into()));
    open_item_menu(&h.app, "Ahmed Ali");
    assert!(menu_rows(&h.app).contains(&"Notify when available".to_string()));
}

#[test]
fn notify_when_available_is_only_offered_for_a_chat_with_another_person() {
    for (title, what) in [
        ("Backend Team", "a group chat"),
        ("Mohamed Eslam (You)", "the notes chat"),
    ] {
        let h = harness();
        wire(&h);
        open_item_menu(&h.app, title);
        let rows = menu_rows(&h.app);
        assert!(rows.contains(&"Mute".to_string()), "{what}: {rows:?}");
        assert!(
            !rows.contains(&"Notify when available".to_string()),
            "{what}: {rows:?}"
        );
    }
}

#[test]
fn a_watched_person_turning_available_raises_the_notice_but_others_do_not() {
    let h = harness();
    wire(&h);
    let other = "8:orgid:00000000-0000-0000-0000-000000000003";
    assert!(
        !h.engine.raises_notice(AHMED_MRI, Some("Busy"), "Available"),
        "not on the list"
    );
    h.runner()(Cmd::Lists(ListsCmd::NotifyWhenAvailable(
        AHMED_MRI.into(),
        true,
    )));
    assert!(h.engine.raises_notice(AHMED_MRI, Some("Busy"), "Available"));
    assert!(
        h.engine
            .raises_notice(AHMED_MRI, Some("Offline"), "Available")
    );
    assert!(
        !h.engine.raises_notice(AHMED_MRI, None, "Available"),
        "first sight"
    );
    assert!(
        !h.engine
            .raises_notice(AHMED_MRI, Some("Available"), "Available")
    );
    assert!(!h.engine.raises_notice(other, Some("Busy"), "Available"));
    // Turned off again: nothing more.
    h.runner()(Cmd::Lists(ListsCmd::NotifyWhenAvailable(
        AHMED_MRI.into(),
        false,
    )));
    assert!(!h.engine.raises_notice(AHMED_MRI, Some("Busy"), "Available"));
}

#[test]
fn nobody_who_cannot_be_watched_gets_on_the_list() {
    let h = harness();
    wire(&h);
    // Ourselves and a bot are refused, as the menu does not offer them.
    h.runner()(Cmd::Lists(ListsCmd::NotifyWhenAvailable(
        demo::ME.into(),
        true,
    )));
    h.runner()(Cmd::Lists(ListsCmd::NotifyWhenAvailable(
        "28:bot".into(),
        true,
    )));
    assert!(h.engine.test_saved_watchers().is_empty());
}

#[test]
fn the_item_menu_manages_apps_honestly_opens_workflows_and_asks_before_removing_history() {
    let h = harness();
    let log = wire(&h);
    let flows = Log::default();
    let f = flows.clone();
    h.app
        .global::<crate::FlowsStore>()
        .on_command(move |n, a| f.borrow_mut().push(format!("{n} {a}")));
    open_item_menu(&h.app, "Ahmed Ali");
    click(&menu_row(&h.app, "Manage apps"));
    assert_eq!(
        log.borrow().last().unwrap(),
        &format!("manage-apps {AHMED}")
    );
    assert_eq!(h.app.get_banner(), crate::backend::MANAGE_APPS_NOTE);
    open_item_menu(&h.app, "Ahmed Ali");
    click(&menu_row(&h.app, "Set workflows"));
    assert_eq!(*flows.borrow(), ["flows-enter "]);
    open_item_menu(&h.app, "Ahmed Ali");
    click(&menu_row(&h.app, "Remove chat history"));
    assert_eq!(
        h.app
            .global::<crate::ChatHeaderStore>()
            .get_remove_history(),
        AHMED,
        "the window's confirmation opens"
    );
}

#[test]
fn a_group_chat_can_also_be_left_and_a_channel_has_the_channel_entries() {
    let h = harness();
    wire(&h);
    open_item_menu(&h.app, "Morning Standup");
    assert!(menu_rows(&h.app).contains(&"Leave".to_string()));
    // Another right click elsewhere replaces the menu; a channel row has the channel items.
    open_item_menu(&h.app, "tech only");
    let rows = menu_rows(&h.app);
    for want in [
        "Mark as unread",
        "Move to section",
        "Manage notifications",
        "Copy link",
        "Go to team",
        "Hide channel",
    ] {
        assert!(rows.contains(&want.to_string()), "{want:?} in {rows:?}");
    }
    assert!(
        !rows.contains(&"Mute".to_string()),
        "channels use Manage notifications"
    );
}

#[test]
fn mute_marks_the_row_silences_notifications_and_offers_unmute() {
    let h = harness();
    let log = wire(&h);
    open_item_menu(&h.app, "Ahmed Ali");
    click(&menu_row(&h.app, "Mute"));
    click(&menu_row(&h.app, "Until I turn it off"));
    assert_eq!(*log.borrow(), vec![format!("mute {AHMED}")]);
    assert!(h.engine.test_is_muted(AHMED));
    assert_eq!(h.engine.test_mute_until(AHMED), None, "no end time");
    assert!(
        h.engine.test_silenced(AHMED),
        "no desktop notification for it"
    );
    let row = h.chats().into_iter().find(|c| c.id == AHMED).unwrap();
    assert!(row.muted);
    open_item_menu(&h.app, "Ahmed Ali");
    click(&menu_row(&h.app, "Unmute"));
    assert!(!h.engine.test_is_muted(AHMED));
    assert!(!h.chats().into_iter().find(|c| c.id == AHMED).unwrap().muted);
}

#[test]
fn mute_offers_durations_and_a_timed_mute_says_when_it_ends() {
    let h = harness();
    let log = wire(&h);
    open_item_menu(&h.app, "Ahmed Ali");
    click(&menu_row(&h.app, "Mute"));
    assert_eq!(back_rows(&h.app), vec!["Mute"], "the way back to the menu");
    assert_eq!(
        menu_rows(&h.app),
        vec![
            "For 1 hour",
            "For 8 hours",
            "Until tomorrow 8:00",
            "For 1 week",
            "Until I turn it off"
        ]
    );
    click(&menu_row(&h.app, "For 8 hours"));
    assert_eq!(*log.borrow(), vec![format!("mute-for {AHMED} | 8h")]);
    assert!(h.engine.test_is_muted(AHMED));
    let until = h.engine.test_mute_until(AHMED).expect("an end time");
    let eight_hours = 8 * 3_600_000;
    assert!((until - teams_proto::time::now_ms() - eight_hours).abs() < 60_000);
    let row = h.chats().into_iter().find(|c| c.id == AHMED).unwrap();
    assert!(row.muted && !row.muted_until.is_empty());
    // The menu names the end and still unmutes.
    open_item_menu(&h.app, "Ahmed Ali");
    let rows = menu_rows(&h.app);
    let unmute = format!("Unmute (muted until {})", row.muted_until);
    assert!(rows.contains(&unmute), "{unmute:?} in {rows:?}");
    click(&menu_row(&h.app, &unmute));
    assert!(!h.engine.test_is_muted(AHMED));
    assert_eq!(h.engine.test_mute_until(AHMED), None);
    assert!(
        h.chats()
            .into_iter()
            .find(|c| c.id == AHMED)
            .unwrap()
            .muted_until
            .is_empty()
    );
}

#[test]
fn hide_removes_the_chat_until_it_gets_a_newer_message() {
    let h = harness();
    wire(&h);
    open_item_menu(&h.app, "Ahmed Ali");
    click(&menu_row(&h.app, "Hide"));
    assert!(!h.chats().iter().any(|c| c.id == AHMED));
    // Another chat is untouched, and a newer message brings it back.
    assert!(h.chats().iter().any(|c| c.id == STANDUP));
    let (local, _) = h.engine.test_lists();
    assert!(local.hidden.contains_key(AHMED));
    h.engine
        .test_touch_conversation(AHMED, teams_proto::time::now_ms() + 5_000);
    h.runner()(Cmd::SetFilter("all".into()));
    assert!(
        h.chats().iter().any(|c| c.id == AHMED),
        "back with its next message"
    );
}

#[test]
fn mark_as_unread_and_copy_link_from_the_menu() {
    let h = harness();
    let log = wire(&h);
    let unread = Log::default();
    {
        let l = unread.clone();
        h.app
            .on_mark_chat_unread(move |id| l.borrow_mut().push(format!("unread {id}")));
    }
    open_item_menu(&h.app, "Ahmed Ali");
    click(&menu_row(&h.app, "Mark as unread"));
    assert_eq!(*unread.borrow(), vec![format!("unread {AHMED}")]);
    // Copy link asks the engine (the clipboard is skipped without a display in demo mode).
    open_item_menu(&h.app, "Ahmed Ali");
    click(&menu_row(&h.app, "Copy link"));
    assert_eq!(*log.borrow(), vec![format!("copy-link {AHMED}")]);
}

// ---- 8.3 filters and list options -------------------------------------------------------

/// Teams free has no channels: its chat list has no Channels chip and no "Teams and channels"
/// section (neither is greyed out, they are not there), and a work account has both.
#[test]
fn a_personal_account_has_no_channels_chip_and_no_teams_and_channels_section() {
    let h = harness();
    let both = |h: &Harness| {
        testing::mock_elapsed_time(std::time::Duration::from_millis(50));
        (
            !find_label(&h.app, "Channels").is_empty(),
            !find_label(&h.app, "Teams and channels").is_empty(),
        )
    };
    assert_eq!(both(&h), (true, true), "work account");
    h.app.global::<crate::AccountStore>().set_personal(true);
    assert_eq!(both(&h), (false, false), "Teams free");
    h.app.global::<crate::AccountStore>().set_personal(false);
    assert_eq!(both(&h), (true, true), "work account again");
}

#[test]
fn each_filter_pill_narrows_the_list_and_a_second_click_clears_it() {
    let h = harness();
    for (pill, filter) in [
        ("Unread", "unread"),
        ("Channels", "channels"),
        ("Chats", "chats"),
    ] {
        let seen = Log::default();
        let s = seen.clone();
        let run = h.runner();
        h.app.on_set_filter(move |f| {
            s.borrow_mut().push(f.to_string());
            run(Cmd::SetFilter(f.into()));
        });
        click(&find_label(&h.app, pill)[0]);
        assert_eq!(*seen.borrow(), vec![filter], "{pill}");
        let rows = h.chats();
        match filter {
            "unread" => assert!(
                !rows.is_empty() && rows.iter().all(|r| r.unread),
                "unread only"
            ),
            "channels" => assert!(!rows.is_empty() && rows.iter().all(|r| r.channel)),
            "chats" => assert!(!rows.is_empty() && rows.iter().all(|r| !r.channel)),
            _ => assert_eq!(
                rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
                vec![MEETING],
                "meeting chats only"
            ),
        }
        // Clicking the active pill clears the filter.
        click(&find_label(&h.app, pill)[0]);
        assert_eq!(seen.borrow().last().map(String::as_str), Some("all"));
        assert!(h.chats().len() > 4, "everything again");
    }
}

/// Picks a filter from the "More" chip's menu.
fn pick_more(app: &AppWindow, name: &str) {
    click(&find_label(app, "More filters")[0]);
    click(&menu_row(app, name));
}

#[test]
fn meeting_chats_are_picked_from_the_more_menu_and_the_chip_names_the_filter() {
    let h = harness();
    let seen = Log::default();
    let s = seen.clone();
    let run = h.runner();
    h.app.on_set_filter(move |f| {
        s.borrow_mut().push(f.to_string());
        run(Cmd::SetFilter(f.into()));
    });
    pick_more(&h.app, "Meeting chats");
    assert_eq!(*seen.borrow(), vec!["meetings"]);
    assert_eq!(
        h.chats().iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        vec![MEETING],
        "meeting chats only"
    );
    // The row says which filter is on: the chip now reads as the filter.
    assert!(!find_label(&h.app, "More filters: Meeting chats").is_empty());
    // Picking it again clears it.
    click(&find_label(&h.app, "More filters: Meeting chats")[0]);
    click(&menu_row(&h.app, "Meeting chats"));
    assert_eq!(seen.borrow().last().map(String::as_str), Some("all"));
    assert!(h.chats().len() > 4, "everything again");
    assert!(!find_label(&h.app, "More filters").is_empty());
}

#[test]
fn the_drafts_pill_still_lists_only_chats_with_a_draft() {
    let h = harness();
    h.select(NOTES);
    h.type_in_composer("half a thought");
    h.select(BACKEND);
    h.app.on_set_filter({
        let run = h.runner();
        move |f| run(Cmd::SetFilter(f.into()))
    });
    pick_more(&h.app, "Drafts");
    let ids: Vec<String> = h.chats().into_iter().map(|c| c.id.to_string()).collect();
    assert_eq!(ids, vec![NOTES]);
}

#[test]
fn list_options_hide_previews_and_time_stamps_and_combine_chats_and_channels() {
    let h = harness();
    let log = wire(&h);
    let preview = "Youssef: Fixed in 2.4.1";
    assert_eq!(find_label(&h.app, preview).len(), 1, "previews are on");
    // The "…" menu of the list carries the options behind "Customize view", and stays open
    // while they are toggled.
    let more = ElementHandle::find_by_element_id(&h.app, "IconButton::touch")
        .filter(|b| b.absolute_position().x < 400. && b.absolute_position().y < 120.)
        .max_by(|a, b| a.absolute_position().x.total_cmp(&b.absolute_position().x))
        .expect("list menu button");
    click(&more);
    click(&find_label(&h.app, "Customize view")[0]);
    click(&find_label(&h.app, "Show message previews")[0]);
    assert!(!ls(&h.app).get_show_previews());
    assert!(find_label(&h.app, preview).is_empty(), "previews hidden");
    click(&find_label(&h.app, "Show time stamps")[0]);
    assert!(!ls(&h.app).get_show_times());
    // Chats and channels together: the channel rows move into the Chats section.
    assert!(
        !h.app.get_chats_channels().iter().next().is_none(),
        "separate at first"
    );
    click(&find_label(&h.app, "Chats and channels together")[0]);
    assert!(ls(&h.app).get_combined());
    assert_eq!(h.app.get_chats_channels().row_count(), 0);
    assert!(h.app.get_chats_main().iter().any(|c| c.channel));
    assert_eq!(
        *log.borrow(),
        vec![
            "option previews | off",
            "option times | off",
            "option combined | on"
        ]
    );
    // And they come back.
    h.runner()(Cmd::Lists(ListsCmd::Option("combined".into(), false)));
    h.runner()(Cmd::Lists(ListsCmd::Option("previews".into(), true)));
    assert!(h.app.get_chats_channels().row_count() > 0);
    assert_eq!(find_label(&h.app, preview).len(), 1);
}

/// The heights of every chat row in the list.
fn row_heights(app: &AppWindow) -> Vec<f32> {
    ElementHandle::find_by_element_type_name(app, "ChatItem")
        .map(|r| r.size().height)
        .collect()
}

#[test]
fn with_the_previews_off_each_chat_row_is_one_line_tall() {
    let h = harness();
    wire(&h);
    let full = row_heights(&h.app);
    assert!(
        !full.is_empty() && full.iter().all(|&y| y == 56.),
        "{full:?}"
    );
    h.runner()(Cmd::Lists(ListsCmd::Option("previews".into(), false)));
    let compact = row_heights(&h.app);
    assert_eq!(compact.len(), full.len());
    assert!(compact.iter().all(|&y| y == 40.), "{compact:?}");
    h.runner()(Cmd::Lists(ListsCmd::Option("previews".into(), true)));
    assert_eq!(row_heights(&h.app), full, "and they grow back");
}

/// The style's chat list rows (Customize > Chat list), set on the window as `apply_look` does.
fn set_cards(app: &AppWindow, on: bool) {
    let t = app.global::<crate::Theme>();
    let mut layout = t.get_layout();
    layout.list_cards = on;
    t.set_layout(layout);
}

fn list_option(h: &Harness, name: &str, on: bool) {
    h.runner()(Cmd::Lists(ListsCmd::Option(name.into(), on)));
}

/// An element's `(x, y, width, height)` in the window.
fn rect(e: &ElementHandle) -> (f32, f32, f32, f32) {
    let (p, s) = (e.absolute_position(), e.size());
    (p.x, p.y, s.width, s.height)
}

/// Every chat row with the fill drawn inside it (the card under Cards).
fn rows_and_cards(app: &AppWindow) -> Vec<((f32, f32, f32, f32), (f32, f32, f32, f32))> {
    let rows: Vec<_> = ElementHandle::find_by_element_type_name(app, "ChatItem")
        .map(|e| rect(&e))
        .collect();
    let cards: Vec<_> = ElementHandle::find_by_element_id(app, "ChatItem::card")
        .map(|e| rect(&e))
        .collect();
    assert_eq!(rows.len(), cards.len());
    rows.into_iter().zip(cards).collect()
}

/// Each row's height is `height`, and its fill sits `side` px in from the start and the end and
/// `top` px down, one `side` shorter than the row (Technical Plan, section 4).
fn assert_rows(app: &AppWindow, height: f32, side: f32, top: f32) {
    let all = rows_and_cards(app);
    assert!(!all.is_empty());
    for (row, card) in all {
        assert_eq!(row.3, height, "row {row:?}");
        assert_eq!(
            card,
            (row.0 + side, row.1 + top, row.2 - 2. * side, height - side),
            "the fill of row {row:?}"
        );
    }
}

/// The row roles per kind: Lines as today (56, 40 and compact 32 px, no margin), Cards (64 and
/// 48 px with a 6 px margin) and small cards when compact is on (32 px, a 3 px margin).
#[test]
fn chat_rows_take_their_height_and_margin_from_the_row_roles_under_lines_and_cards() {
    let h = harness();
    wire(&h);
    let app = &h.app;
    assert_rows(app, 56., 0., 0.);
    list_option(&h, "previews", false);
    assert_rows(app, 40., 0., 0.);
    list_option(&h, "compact", true);
    assert_rows(app, 32., 0., 0.);

    set_cards(app, true);
    assert_rows(app, 32., 3., 1.);
    list_option(&h, "compact", false);
    assert_rows(app, 48., 6., 3.);
    list_option(&h, "previews", true);
    assert_rows(app, 64., 6., 3.);
    // A compact account keeps one-line small cards even with the previews on.
    list_option(&h, "compact", true);
    assert_rows(app, 32., 3., 1.);
    list_option(&h, "compact", false);

    set_cards(app, false);
    assert_rows(app, 56., 0., 0.);
}

/// Under Cards the star and "…" of a hovered row are drawn inside its card.
#[test]
fn under_cards_the_hover_buttons_sit_inside_the_card() {
    let h = harness();
    wire(&h);
    set_cards(&h.app, true);
    let row = find_label(&h.app, "Ahmed Ali").remove(0);
    hover(&h.app, &row);
    let (x, y) = {
        let (p, s) = (row.absolute_position(), row.size());
        (p.x + s.width / 2., p.y + s.height / 2.)
    };
    let card = rows_and_cards(&h.app)
        .into_iter()
        .map(|(_, card)| card)
        .find(|c| x >= c.0 && x <= c.0 + c.2 && y >= c.1 && y <= c.1 + c.3)
        .expect("the hovered row's card");
    // The star is "Favorite" or "Unfavorite", as the chat is.
    for labels in [&["More options"][..], &["Favorite", "Unfavorite"]] {
        let label = labels.join(" or ");
        let b = labels
            .iter()
            .flat_map(|l| find_label(&h.app, l))
            .map(|e| rect(&e))
            .find(|b| b.2 > 0.)
            .unwrap_or_else(|| panic!("{label} on the hovered row"));
        assert!(
            b.0 >= card.0
                && b.0 + b.2 <= card.0 + card.2
                && b.1 >= card.1
                && b.1 + b.3 <= card.1 + card.3,
            "{label} {b:?} inside the card {card:?}"
        );
    }
}

/// The button or switch labelled `label` on the Settings page (the list's own menu is closed, so
/// it is the only one).
fn settings_control(app: &AppWindow, label: &str) -> ElementHandle {
    find_label(app, label)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("no {label:?} on the Settings page"))
}

#[test]
fn settings_chats_has_the_chat_list_options_and_new_section() {
    let h = harness();
    let log = wire(&h);
    let settings = h.app.global::<crate::SettingsStore>();
    settings.set_open(true);
    settings.set_page("chats".into());
    let on = |label: &str| settings_control(&h.app, label).accessible_checked() == Some(true);
    assert!(on("Show message previews"));
    assert!(on("Show time stamps"));
    assert!(!on("Chats and channels together"));

    // The same state and commands as the list's "Customize view" menu.
    settings_control(&h.app, "Show message previews").invoke_accessible_default_action();
    assert!(!ls(&h.app).get_show_previews());
    assert!(!on("Show message previews"));
    settings_control(&h.app, "Show time stamps").invoke_accessible_default_action();
    assert!(!ls(&h.app).get_show_times());
    settings_control(&h.app, "Chats and channels together").invoke_accessible_default_action();
    assert!(ls(&h.app).get_combined());
    assert_eq!(
        *log.borrow(),
        vec![
            "option previews | off",
            "option times | off",
            "option combined | on"
        ]
    );
    assert!(row_heights(&h.app).iter().all(|&y| y == 40.));

    // New section opens the name dialog for an empty section.
    assert_eq!(ls(&h.app).get_dialog(), "");
    settings_control(&h.app, "New section").invoke_accessible_default_action();
    assert_eq!(ls(&h.app).get_dialog(), "new-section");
    assert_eq!(ls(&h.app).get_dialog_target(), "");
    assert_eq!(
        ElementHandle::find_by_element_type_name(&h.app, "SectionDialog").count(),
        1
    );
}

// ---- 8.5 channel menu --------------------------------------------------------------------

fn teams_json() -> teams_proto::teams::TeamEntry {
    let v = json!({"teams": [{
        "id": "19:team1@thread.tacv2", "displayName": "Contoso Ltd.",
        "teamSiteInformation": {"groupId": "g-1"}, "isFavorite": true,
        "channels": [
            {"id": GENERAL, "displayName": "General", "isGeneral": true, "isFavorite": true},
            {"id": TECH, "displayName": "tech only", "isFavorite": true},
            {"id": "19:private@thread.tacv2", "displayName": "Leads", "channelType": 1, "isFavorite": true}
        ]
    }]});
    teams_proto::teams::parse_teams(&v).remove(0)
}

fn teams_view(h: &Harness) {
    h.app.set_view("teams".into());
    // Expand the team (the demo team starts collapsed state-free: expanded).
}

#[test]
fn the_channel_menu_hides_a_channel_and_shows_it_again_in_the_teams_view() {
    let h = harness();
    let log = wire(&h);
    h.engine.test_set_teams(&[teams_json()]);
    teams_view(&h);
    h.runner()(Cmd::SetFilter("all".into()));
    let row = find_label(&h.app, "tech only");
    assert!(!row.is_empty(), "the channel is in the Teams view");
    right_click(&h.app, &row[0]);
    assert_eq!(
        menu_rows(&h.app),
        vec![
            "Manage notifications",
            "Hide channel",
            "Pin",
            "Copy link",
            "Go to team"
        ]
    );
    click(&menu_row(&h.app, "Hide channel"));
    assert_eq!(h.engine.test_channel_shown(TECH), Some(false));
    assert_eq!(
        log.borrow().last().map(String::as_str),
        Some(format!("channel-hide {TECH}").as_str())
    );
    // Hidden channels leave the chat list and sit under the team's "1 hidden channel" row in the
    // Teams view, dimmed once it is opened, where the menu offers Show channel.
    assert!(!h.chats().iter().any(|c| c.id == TECH));
    assert!(find_label(&h.app, "tech only (hidden)").is_empty());
    click(&find_label(&h.app, "1 hidden channel")[0]);
    assert_eq!(find_label(&h.app, "tech only (hidden)").len(), 1);
    right_click(&h.app, &find_label(&h.app, "tech only (hidden)")[0]);
    click(&menu_row(&h.app, "Show channel"));
    assert_eq!(h.engine.test_channel_shown(TECH), Some(true));
    assert!(h.chats().iter().any(|c| c.id == TECH));
}

const PRIVATE: &str = "19:private@thread.tacv2";

/// The demo team with the channels in `hidden` (and the whole team when `team_hidden`) hidden in
/// Teams' own list (`isFavorite` off), as the management page reads them.
fn teams_json_hiding(team_hidden: bool, hidden: &[&str]) -> teams_proto::teams::TeamEntry {
    let shown = |id: &str| !hidden.contains(&id);
    let v = json!({"teams": [{
        "id": GENERAL, "displayName": "Contoso Ltd.",
        "teamSiteInformation": {"groupId": "g-1"}, "isFavorite": !team_hidden,
        "channels": [
            {"id": GENERAL, "displayName": "General", "isGeneral": true, "isFavorite": shown(GENERAL)},
            {"id": TECH, "displayName": "tech only", "isFavorite": shown(TECH)},
            {"id": PRIVATE, "displayName": "Leads", "channelType": 1, "isFavorite": shown(PRIVATE)}
        ]
    }]});
    teams_proto::teams::parse_teams(&v).remove(0)
}

#[test]
fn hidden_channels_sit_under_a_row_that_opens_and_closes_them_in_the_teams_view() {
    let h = harness();
    wire(&h);
    let entry = teams_json_hiding(false, &[TECH, PRIVATE]);
    h.engine.test_set_teams(std::slice::from_ref(&entry));
    h.engine.manage_set_entries(vec![entry]);
    teams_view(&h);
    h.runner()(Cmd::SetFilter("all".into()));
    // Closed at first: the row counts them and none is listed.
    assert_eq!(find_label(&h.app, "2 hidden channels").len(), 1);
    assert!(find_label(&h.app, "tech only (hidden)").is_empty());
    assert!(find_label(&h.app, "Leads (hidden)").is_empty());
    // Open: the hidden channels are listed, dimmed, below the row.
    click(&find_label(&h.app, "2 hidden channels")[0]);
    assert_eq!(find_label(&h.app, "tech only (hidden)").len(), 1);
    assert_eq!(find_label(&h.app, "Leads (hidden)").len(), 1);
    // A hidden channel opens like any other, and its menu offers Show channel.
    right_click(&h.app, &find_label(&h.app, "tech only (hidden)")[0]);
    assert!(menu_rows(&h.app).contains(&"Show channel".to_string()));
    click(&menu_row(&h.app, "Show channel"));
    assert_eq!(h.engine.test_channel_shown(TECH), Some(true));
    // It joins the shown channels: one hidden channel is left.
    assert_eq!(find_label(&h.app, "tech only (hidden)").len(), 0);
    assert_eq!(find_label(&h.app, "1 hidden channel").len(), 1);
    // Closed again by a second click.
    click(&find_label(&h.app, "1 hidden channel")[0]);
    assert!(find_label(&h.app, "Leads (hidden)").is_empty());
}

#[test]
fn a_team_without_hidden_channels_has_no_hidden_row() {
    let h = harness();
    wire(&h);
    let entry = teams_json_hiding(false, &[]);
    h.engine.test_set_teams(std::slice::from_ref(&entry));
    h.engine.manage_set_entries(vec![entry]);
    teams_view(&h);
    h.runner()(Cmd::SetFilter("all".into()));
    assert!(find_label(&h.app, "2 hidden channels").is_empty());
    assert!(find_label(&h.app, "1 hidden channel").is_empty());
}

#[test]
fn a_hidden_team_sits_in_a_closed_hidden_teams_group_and_can_be_shown() {
    let h = harness();
    wire(&h);
    let other = wire_other_stores(&h);
    let entry = teams_json_hiding(true, &[]);
    h.engine.test_set_teams(std::slice::from_ref(&entry));
    h.engine.manage_set_entries(vec![entry]);
    teams_view(&h);
    h.runner()(Cmd::SetFilter("all".into()));
    let listed = |h: &Harness| find_label(&h.app, "Contoso Ltd.").len();
    let closed = listed(&h);
    assert_eq!(find_label(&h.app, "Hidden teams (1)").len(), 1);
    click(&find_label(&h.app, "Hidden teams (1)")[0]);
    assert_eq!(listed(&h), closed + 1, "the group lists the hidden team");
    // The team menu offers Show team.
    right_click(&h.app, &find_label(&h.app, "Contoso Ltd.").remove(0));
    click(&find_label(&h.app, "Show team")[0]);
    assert_eq!(
        other.borrow().last().unwrap(),
        "team-show 19:team1@thread.tacv2|1"
    );
    // Closed again by a second click.
    click(&find_label(&h.app, "Hidden teams (1)")[0]);
    assert_eq!(listed(&h), closed);
}

#[test]
fn a_channel_hidden_in_the_team_list_still_shows_in_favorites_and_sections() {
    let h = harness();
    let entry = teams_json_hiding(false, &[TECH]);
    h.engine.test_set_teams(std::slice::from_ref(&entry));
    h.engine.manage_set_entries(vec![entry]);
    h.runner()(Cmd::SetFilter("all".into()));
    assert!(
        !h.chats().iter().any(|c| c.id == TECH),
        "hidden and not favorited: out of the chat list"
    );
    // Favorited (in Teams' Favorites folder): drawn in Favorites although hidden in its team.
    h.engine.test_set_folders(&Folders {
        folders: vec![Folder {
            id: "fav".into(),
            name: "Favorites".into(),
            kind: FolderKind::Favorites,
            folder_type: "Favorites".into(),
            expanded: true,
            items: vec![FolderItem {
                conversation_id: TECH.into(),
                thread_type: "topic".into(),
            }],
        }],
        ..Folders::default()
    });
    h.runner()(Cmd::SetFilter("all".into()));
    assert!(ids_in(h.app.get_chats_favorites()).contains(&TECH.to_string()));
    // In a section of the account: drawn in the section.
    h.engine
        .test_set_folders(&folders(vec![("s1", "Ops", vec![TECH])]));
    h.runner()(Cmd::SetFilter("all".into()));
    assert_eq!(section_items(&h.app, "Ops"), vec![TECH]);
}

#[test]
fn manage_notifications_offers_three_levels_and_off_silences_the_channel() {
    let h = harness();
    let log = wire(&h);
    h.engine.test_set_teams(&[teams_json()]);
    teams_view(&h);
    h.runner()(Cmd::SetFilter("all".into()));
    right_click(&h.app, &find_label(&h.app, "tech only")[0]);
    click(&menu_row(&h.app, "Manage notifications"));
    assert_eq!(back_rows(&h.app), vec!["Manage notifications"]);
    assert_eq!(
        menu_rows(&h.app),
        vec!["All activity", "Only show in the feed", "Off"]
    );
    assert!(!h.engine.test_silenced(TECH));
    click(&menu_row(&h.app, "Off"));
    assert_eq!(
        log.borrow().last().map(String::as_str),
        Some(format!("channel-notify {TECH} | off").as_str())
    );
    assert!(
        h.engine.test_silenced(TECH),
        "no notifications for a channel set to Off"
    );
    // The choice shows as checked when the menu opens again.
    right_click(&h.app, &find_label(&h.app, "tech only")[0]);
    click(&menu_row(&h.app, "Manage notifications"));
    assert_eq!(ls(&h.app).get_channel_level(), "off");
}

#[test]
fn go_to_team_opens_the_teams_view_and_a_private_channel_can_be_left_after_confirming() {
    let h = harness();
    let log = wire(&h);
    h.engine.test_set_teams(&[teams_json()]);
    // From the chat list: Go to team switches the rail to Teams.
    assert_eq!(h.app.get_view(), "chat");
    open_item_menu(&h.app, "tech only");
    click(&menu_row(&h.app, "Go to team"));
    assert_eq!(h.app.get_view(), "teams");
    // A private channel's menu has Leave channel, which asks first.
    right_click(&h.app, &find_label(&h.app, "Leads")[0]);
    assert!(ls(&h.app).get_channel_private());
    click(&menu_row(&h.app, "Leave channel"));
    assert_eq!(ls(&h.app).get_dialog(), "leave-channel");
    assert!(
        !log.borrow().iter().any(|l| l.starts_with("channel-leave")),
        "nothing is sent before the answer"
    );
    click(&find_label(&h.app, "Leave")[0]);
    assert!(
        log.borrow()
            .iter()
            .any(|l| l == "channel-leave 19:private@thread.tacv2")
    );
    assert_eq!(ls(&h.app).get_dialog(), "");
}

// ---- "…" buttons, Pin and the team menu in the sidebar -----------------------------------

/// Records the `TeamsStore` and `MediaStore` commands as `"<name> <argument>"` (the unit
/// separator shown as `|`).
fn wire_other_stores(h: &Harness) -> Log {
    let log = Log::default();
    let l = log.clone();
    h.app.global::<crate::TeamsStore>().on_command(move |n, a| {
        l.borrow_mut()
            .push(format!("{n} {}", a.replace('\u{1f}', "|")))
    });
    let l = log.clone();
    h.app
        .global::<crate::MediaStore>()
        .on_command(move |n, a| l.borrow_mut().push(format!("{n} {a}")));
    log
}

#[test]
fn hovering_a_chat_shows_a_more_button_that_opens_its_menu() {
    let h = harness();
    wire(&h);
    let other = wire_other_stores(&h);
    let row = find_label(&h.app, "Ahmed Ali").remove(0);
    hover(&h.app, &row);
    let more = find_label(&h.app, "More options");
    assert_eq!(more.len(), 1, "one \"…\" on the hovered row");
    click(&more[0]);
    let rows = menu_rows(&h.app);
    assert!(rows.contains(&"Favorite".to_string()), "{rows:?}");
    click(&menu_row(&h.app, "Pop out chat"));
    assert_eq!(other.borrow().len(), 1);
    assert!(
        other.borrow()[0].starts_with("popout 19:"),
        "{:?}",
        other.borrow()
    );
}

#[test]
fn favorite_in_the_item_menu_toggles_the_favorite() {
    let h = harness();
    wire(&h);
    let toggled = Log::default();
    let t = toggled.clone();
    h.app
        .on_toggle_favorite(move |id| t.borrow_mut().push(id.to_string()));
    open_item_menu(&h.app, "Ahmed Ali");
    click(&menu_row(&h.app, "Favorite"));
    assert_eq!(toggled.borrow().len(), 1);
}

#[test]
fn a_channel_in_the_teams_view_has_a_more_button_and_can_be_pinned() {
    let h = harness();
    wire(&h);
    let other = wire_other_stores(&h);
    h.engine.test_set_teams(&[teams_json()]);
    teams_view(&h);
    h.runner()(Cmd::SetFilter("all".into()));
    let row = find_label(&h.app, "tech only").remove(0);
    hover(&h.app, &row);
    click(&find_label(&h.app, "More options for tech only")[0]);
    click(&menu_row(&h.app, "Pin"));
    assert_eq!(
        other.borrow().last().unwrap(),
        &format!("chan-pin {TECH}|1")
    );
}

#[test]
fn a_team_in_the_teams_view_has_the_team_menu_on_its_more_button_and_right_click() {
    let h = harness();
    wire(&h);
    let other = wire_other_stores(&h);
    h.engine.test_set_teams(&[teams_json()]);
    h.engine.manage_set_entries(vec![teams_json()]);
    teams_view(&h);
    h.runner()(Cmd::SetFilter("all".into()));
    let team = find_label(&h.app, "Contoso Ltd.").remove(0);
    right_click(&h.app, &team);
    for want in [
        "Go to team",
        "New channel",
        "Manage team",
        "Get link to team",
        "Leave the team",
    ] {
        assert!(
            !find_label(&h.app, want).is_empty(),
            "{want:?} in the team menu"
        );
    }
    click(&find_label(&h.app, "Get link to team")[0]);
    assert_eq!(
        other.borrow().last().unwrap(),
        "team-link 19:team1@thread.tacv2"
    );

    hover(&h.app, &find_label(&h.app, "Contoso Ltd.").remove(0));
    click(&find_label(&h.app, "More options for Contoso Ltd.")[0]);
    click(&find_label(&h.app, "Hide team")[0]);
    assert_eq!(
        other.borrow().last().unwrap(),
        "team-show 19:team1@thread.tacv2|0"
    );
}

// ---- meeting chats and row kinds ----------------------------------------------------------

/// A meeting chat `ago_min` minutes old whose last message is `preview` ("" for none).
fn meeting(id: &str, title: &str, ago_min: i64, preview: &str) -> ConversationRow {
    ConversationRow {
        id: id.into(),
        kind: ConvKind::Meeting,
        title: title.into(),
        team_id: None,
        team_name: None,
        last_activity_ms: teams_proto::time::now_ms() - ago_min * 60_000,
        last_preview: preview.into(),
        unread: false,
        favorite: false,
        read_horizon_ms: 0,
    }
}

/// The lists harness, tall enough for the whole list, with more meeting chats: seven that were
/// written in (one a "Meet now"), and one nobody wrote in.
fn meetings_harness() -> Harness {
    let h = harness();
    h.app
        .window()
        .set_size(slint::LogicalSize::new(1200., 2400.));
    h.engine.test_store(|st| {
        for (n, title) in ["Design sync", "Budget call", "Retro", "Kickoff", "Weekly"]
            .iter()
            .enumerate()
        {
            let id = format!("19:meeting_{n}@thread.v2");
            st.upsert_conversation(&meeting(&id, title, 10 + n as i64 * 10, "See you there"))
                .unwrap();
        }
        st.upsert_conversation(&meeting(MEET_NOW, "Meet now", 5, "Let's start"))
            .unwrap();
        st.upsert_conversation(&meeting(EMPTY_MEETING, "Planning sync", 3, ""))
            .unwrap();
    });
    h.runner()(Cmd::SetFilter("all".into()));
    h
}

const MEET_NOW: &str = "19:meetnow@thread.v2";
const EMPTY_MEETING: &str = "19:emptymeeting@thread.v2";

fn meeting_rows(app: &AppWindow) -> Vec<String> {
    app.get_chats_main()
        .iter()
        .filter(|c| c.section == "meetings")
        .map(|c| c.title.to_string())
        .collect()
}

#[test]
fn meeting_chats_gather_in_a_collapsed_meetings_section_that_shows_five_then_all() {
    let h = meetings_harness();
    // Newest first, out of the Chats rows, after them in the main list.
    assert_eq!(
        meeting_rows(&h.app),
        [
            "Sprint review",
            "Meet now",
            "Design sync",
            "Budget call",
            "Retro",
            "Kickoff",
            "Weekly"
        ]
    );
    let main: Vec<_> = h.app.get_chats_main().iter().collect();
    let first = main.iter().position(|c| c.section == "meetings").unwrap();
    assert!(main[first..].iter().all(|c| c.section == "meetings"));
    assert!(main[..first].iter().all(|c| c.kind != "meeting"));
    assert_eq!(ls(&h.app).get_meetings_count(), 7);

    // Collapsed by default: the header shows, its rows do not.
    assert!(!ls(&h.app).get_meetings_open());
    assert_eq!(find_label(&h.app, "Meetings, collapsed").len(), 1);
    assert!(find_label(&h.app, "Sprint review").is_empty());
    assert!(find_label(&h.app, "Meeting chat").is_empty());

    // Opened: the newest five and "See all".
    click(&find_label(&h.app, "Meetings, collapsed")[0]);
    assert!(ls(&h.app).get_meetings_open());
    assert_eq!(find_label(&h.app, "Meeting chat").len(), 5);
    assert_eq!(find_label(&h.app, "Retro").len(), 1);
    assert!(find_label(&h.app, "Kickoff").is_empty());
    click(&find_label(&h.app, "See all (7)")[0]);
    assert_eq!(find_label(&h.app, "Meeting chat").len(), 7);
    assert_eq!(find_label(&h.app, "Weekly").len(), 1);
    click(&find_label(&h.app, "Show less")[0]);
    assert_eq!(find_label(&h.app, "Meeting chat").len(), 5);

    // "Collapse all sections" closes it with the others.
    let log = wire(&h);
    let more = ElementHandle::find_by_element_id(&h.app, "IconButton::touch")
        .filter(|b| b.absolute_position().x < 400. && b.absolute_position().y < 120.)
        .max_by(|a, b| a.absolute_position().x.total_cmp(&b.absolute_position().x))
        .expect("list menu button");
    click(&more);
    click(&find_label(&h.app, "Collapse all sections")[0]);
    slint::platform::update_timers_and_animations();
    // The fixed sections that closed report it, for Teams to keep (in no set order).
    let mut sent = log.borrow().clone();
    assert_eq!(sent.remove(0), "collapse-all ");
    sent.sort();
    assert_eq!(
        sent,
        [
            "fixed-open channels | off",
            "fixed-open chats | off",
            "fixed-open favorites | off",
            "fixed-open meetings | off"
        ]
    );
    assert!(!ls(&h.app).get_meetings_open());
}

/// Opening or closing a fixed section is reported, so the engine can write it to Teams; Teams'
/// own state arriving in the list is reported too and finds nothing to write (the engine compares).
#[test]
fn opening_and_closing_a_fixed_section_is_reported_for_teams_to_keep() {
    let h = meetings_harness();
    let log = wire(&h);
    click(&find_label(&h.app, "Meetings, collapsed")[0]);
    // Change handlers run with the timers.
    slint::platform::update_timers_and_animations();
    assert_eq!(*log.borrow(), vec!["fixed-open meetings | on"]);
    click(&find_label(&h.app, "Meetings, expanded")[0]);
    slint::platform::update_timers_and_animations();
    assert_eq!(
        *log.borrow(),
        vec!["fixed-open meetings | on", "fixed-open meetings | off"]
    );
    assert_eq!(
        ListsCmd::parse("fixed-open", "meetings\toff"),
        Some(ListsCmd::FixedOpen("meetings".into(), false))
    );
}

/// Sections made here before sections were written to Teams can be sent to Teams from the
/// settings; the row is there only while there are some. (In the demo nothing is sent.)
#[test]
fn settings_offers_to_send_sections_made_here_to_teams_only_while_there_are_some() {
    let h = harness();
    let log = wire(&h);
    let settings = h.app.global::<crate::SettingsStore>();
    settings.set_open(true);
    settings.set_page("chats".into());
    assert!(find_label(&h.app, "Send to Teams").is_empty());
    h.runner()(Cmd::Lists(ListsCmd::NewSection {
        move_chat: None,
        name: "Ops".into(),
    }));
    assert_eq!(ls(&h.app).get_local_sections(), 1);
    settings_control(&h.app, "Send to Teams").invoke_accessible_default_action();
    assert_eq!(*log.borrow(), vec!["push-local-sections "]);
}

/// The meetings harness with seven muted group chats, "Quiet 0" the newest.
fn muted_harness() -> Harness {
    let h = meetings_harness();
    let ids: Vec<String> = (0..7).map(|n| format!("19:quiet_{n}@thread.v2")).collect();
    h.engine.test_store(|st| {
        for (n, id) in ids.iter().enumerate() {
            st.upsert_conversation(&ConversationRow {
                id: id.clone(),
                kind: ConvKind::Group,
                title: format!("Quiet {n}"),
                team_id: None,
                team_name: None,
                last_activity_ms: teams_proto::time::now_ms() - (n as i64 + 1) * 1_000,
                last_preview: "shh".into(),
                unread: false,
                favorite: false,
                read_horizon_ms: 0,
            })
            .unwrap();
        }
    });
    for id in ids {
        h.runner()(Cmd::Lists(ListsCmd::Mute(id)));
    }
    h.runner()(Cmd::SetFilter("all".into()));
    h
}

fn muted_rows(app: &AppWindow) -> Vec<String> {
    app.get_chats_main()
        .iter()
        .filter(|c| c.section == "muted")
        .map(|c| c.title.to_string())
        .collect()
}

#[test]
fn muted_chats_gather_in_a_muted_section_once_it_is_on_that_shows_five_then_all() {
    let h = muted_harness();
    // Off until the account turns it on: the muted chats stay among the chats, with their bell.
    assert!(!ls(&h.app).get_muted_section());
    assert_eq!(ls(&h.app).get_muted_count(), 0);
    assert!(find_label(&h.app, "Muted, collapsed").is_empty());
    assert!(h.chats().iter().any(|c| c.title == "Quiet 0" && c.muted));

    h.runner()(Cmd::Lists(ListsCmd::ChatSection(ChatSection::Muted, true)));
    assert!(ls(&h.app).get_muted_section());
    assert_eq!(ls(&h.app).get_muted_count(), 7);
    // Newest first, after the Meetings rows at the end of the main list.
    assert_eq!(
        muted_rows(&h.app),
        [
            "Quiet 0", "Quiet 1", "Quiet 2", "Quiet 3", "Quiet 4", "Quiet 5", "Quiet 6"
        ]
    );
    let main: Vec<_> = h.app.get_chats_main().iter().collect();
    let first = main.iter().position(|c| c.section == "muted").unwrap();
    assert!(main[first..].iter().all(|c| c.section == "muted"));
    assert!(main[..first].iter().all(|c| !c.muted));

    // Collapsed by default, then the newest five and "See all".
    assert_eq!(find_label(&h.app, "Muted, collapsed").len(), 1);
    assert!(find_label(&h.app, "Quiet 0").is_empty());
    click(&find_label(&h.app, "Muted, collapsed")[0]);
    assert!(ls(&h.app).get_muted_open());
    assert_eq!(find_label(&h.app, "Quiet 0").len(), 1);
    assert_eq!(find_label(&h.app, "Quiet 4").len(), 1);
    assert!(find_label(&h.app, "Quiet 5").is_empty());
    click(&find_label(&h.app, "See all (7)")[0]);
    assert_eq!(find_label(&h.app, "Quiet 6").len(), 1);
    click(&find_label(&h.app, "Show less")[0]);
    assert!(find_label(&h.app, "Quiet 6").is_empty());

    // Turned off again: they are back among the chats.
    h.runner()(Cmd::Lists(ListsCmd::ChatSection(ChatSection::Muted, false)));
    assert!(!ls(&h.app).get_muted_section());
    assert_eq!(ls(&h.app).get_muted_count(), 0);
    assert!(muted_rows(&h.app).is_empty());
    assert!(find_label(&h.app, "Muted, collapsed").is_empty());
}

#[test]
fn the_meeting_chats_section_follows_its_switch_and_a_muted_meeting_chat_goes_to_muted() {
    let h = muted_harness();
    h.runner()(Cmd::Lists(ListsCmd::Mute("19:meeting_0@thread.v2".into())));
    h.runner()(Cmd::Lists(ListsCmd::ChatSection(ChatSection::Muted, true)));
    assert_eq!(ls(&h.app).get_muted_count(), 8);
    assert_eq!(ls(&h.app).get_meetings_count(), 6);
    assert!(muted_rows(&h.app).contains(&"Design sync".to_string()));

    h.runner()(Cmd::Lists(ListsCmd::ChatSection(
        ChatSection::Meeting,
        false,
    )));
    assert!(!ls(&h.app).get_meeting_section());
    assert_eq!(ls(&h.app).get_meetings_count(), 0);
    assert!(meeting_rows(&h.app).is_empty());
    assert!(find_label(&h.app, "Meetings, collapsed").is_empty());
    // The meeting chats are plain chats now (the one nobody wrote in stays out of the list).
    let sections = |kind: &str| -> Vec<String> {
        h.chats()
            .into_iter()
            .filter(|c| c.kind == kind)
            .map(|c| c.section.to_string())
            .collect()
    };
    assert!(
        sections("meeting")
            .iter()
            .all(|s| s == "chats" || s == "muted")
    );
    assert_eq!(ls(&h.app).get_muted_count(), 8);
}

#[test]
fn an_empty_meeting_chat_is_left_out_of_the_list_but_the_filter_and_search_find_it() {
    let h = meetings_harness();
    let ids = |h: &Harness| -> Vec<String> { h.chats().iter().map(|c| c.id.to_string()).collect() };
    assert!(!ids(&h).contains(&EMPTY_MEETING.to_string()));
    assert!(ids(&h).contains(&MEET_NOW.to_string()));

    // The Meeting chats filter lists every meeting chat, among the chats (no section header).
    h.runner()(Cmd::SetFilter("meetings".into()));
    let rows = h.chats();
    assert_eq!(rows.len(), 8);
    assert!(rows.iter().any(|c| c.id == EMPTY_MEETING));
    assert!(
        rows.iter()
            .all(|c| c.kind == "meeting" && c.section == "chats")
    );
    assert_eq!(ls(&h.app).get_meetings_count(), 0);
    assert!(find_label(&h.app, "Meetings, collapsed").is_empty());

    // Search finds it too.
    h.runner()(Cmd::SetFilter("all".into()));
    h.runner()(Cmd::Search("Planning".into()));
    assert_eq!(ids(&h), [EMPTY_MEETING]);
    h.runner()(Cmd::Search(String::new()));

    // A favorite meeting chat stays in Favorites, empty or not.
    h.engine
        .test_store(|st| st.set_favorite(EMPTY_MEETING, true).unwrap());
    h.runner()(Cmd::SetFilter("all".into()));
    assert!(ids_in(h.app.get_chats_favorites()).contains(&EMPTY_MEETING.to_string()));
    assert!(!meeting_rows(&h.app).contains(&"Planning sync".to_string()));
}

#[test]
fn a_meet_now_chat_names_its_day_and_a_titled_one_keeps_its_line() {
    let h = meetings_harness();
    let row = |id: &str| h.chats().into_iter().find(|c| c.id == id).unwrap();
    let meet_now = row(MEET_NOW);
    assert_eq!(meet_now.title, "Meet now");
    let (day, rest) = meet_now
        .preview
        .split_once(" · ")
        .unwrap_or_else(|| panic!("a day first: {:?}", meet_now.preview));
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    assert!(
        months.iter().any(|m| day.starts_with(m)),
        "a day like \"Nov 10\": {day:?}"
    );
    assert_eq!(rest, "Let's start");
    assert_eq!(row("19:meeting_0@thread.v2").preview, "See you there");
    assert_eq!(row(MEETING).preview, "Recording started");
}

#[test]
fn each_kind_of_row_has_its_own_avatar() {
    let h = meetings_harness();
    click(&find_label(&h.app, "Meetings, collapsed")[0]);
    let kind = |id: &str| {
        h.chats()
            .into_iter()
            .find(|c| c.id == id)
            .map(|c| c.kind.to_string())
            .unwrap()
    };
    assert_eq!(kind(AHMED), "chat");
    assert_eq!(kind(NOTES), "notes");
    assert_eq!(kind(BACKEND), "group");
    assert_eq!(kind(MEETING), "meeting");
    assert_eq!(kind(GENERAL), "channel");
    // Drawn: a people glyph per group chat, a calendar per meeting chat, a "#" square per
    // channel; people keep their photo or initials.
    let count = |k: &str| h.chats().iter().filter(|c| c.kind == k).count();
    assert_eq!(find_label(&h.app, "Group chat").len(), count("group"));
    assert_eq!(find_label(&h.app, "Meeting chat").len(), 5);
    assert_eq!(find_label(&h.app, "Channel").len(), count("channel"));
    // A channel without its team's picture shows the team's initials, not the channel's.
    let general = h.chats().into_iter().find(|c| c.id == GENERAL).unwrap();
    assert_eq!(general.initials, "CL");
}

// ---- "Sort by" of a section --------------------------------------------------------------

const SARA: &str =
    "19:00000000-0000-0000-0000-000000000001_00000000-0000-0000-0000-000000000003@unq.gbl.spaces";
const ADMIN: &str = "19:admin@thread.v2";
const PRODBUGS: &str = "19:prodbugs@thread.v2";

fn sort_cmd(h: &Harness, id: &str, by: SortBy) {
    h.runner()(Cmd::Lists(ListsCmd::Sort(id.into(), by)));
}

/// The lowest element labelled `name`: "Chats" is also a filter pill above the list.
fn section_header(app: &AppWindow, name: &str) -> ElementHandle {
    find_label(app, name)
        .into_iter()
        .max_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y))
        .unwrap_or_else(|| panic!("a header labelled {name:?}"))
}

/// Hovers the header, opens its "…" menu and picks `choice`.
fn pick_sort(app: &AppWindow, header: &str, choice: &str) {
    hover(app, &section_header(app, header));
    let more = find_label(app, "Section options");
    assert_eq!(more.len(), 1, "one \"…\" on the hovered header");
    click(&more[0]);
    let rows = menu_rows(app);
    for want in ["Recent activity", "A to Z", "Unread first"] {
        assert!(rows.contains(&want.to_string()), "{want:?} in {rows:?}");
    }
    click(&menu_row(app, choice));
}

#[test]
fn chats_sort_from_the_header_menu_a_to_z_unread_first_and_back_to_recent() {
    let h = harness();
    let log = wire(&h);
    let recent = ids_in(h.app.get_chats_main());
    assert_eq!(recent[..5], [AHMED, SARA, STANDUP, ADMIN, PRODBUGS]);
    assert_eq!(ls(&h.app).get_chats_sort(), "recent");

    pick_sort(&h.app, "Chats", "A to Z");
    assert_eq!(log.borrow().last().unwrap(), "sort chats | alpha");
    assert_eq!(ls(&h.app).get_chats_sort(), "alpha");
    // Latin names first, ignoring case; the Arabic one after them.
    assert_eq!(
        ids_in(h.app.get_chats_main())[..5],
        [AHMED, STANDUP, PRODBUGS, SARA, ADMIN]
    );
    // Saved, and only for this section.
    let saved = h.engine.test_lists().0.sort;
    assert_eq!(saved.get("chats"), Some(&SortBy::Alpha));
    assert_eq!(saved.len(), 1);
    assert_eq!(ls(&h.app).get_favorites_sort(), "recent");

    pick_sort(&h.app, "Chats", "Unread first");
    assert_eq!(log.borrow().last().unwrap(), "sort chats | unread");
    // Sara has unread messages: she moves above Ahmed, the rest stay newest first.
    assert_eq!(
        ids_in(h.app.get_chats_main())[..5],
        [SARA, AHMED, STANDUP, ADMIN, PRODBUGS]
    );

    pick_sort(&h.app, "Chats", "Recent activity");
    assert_eq!(ids_in(h.app.get_chats_main()), recent);
    assert!(h.engine.test_lists().0.sort.is_empty());
}

#[test]
fn favorites_and_channels_have_their_own_sort() {
    let h = harness();
    wire(&h);
    let favorites = || ids_in(h.app.get_chats_favorites());
    assert_eq!(favorites(), [NOTES, BACKEND]);
    pick_sort(&h.app, "Favorites", "A to Z");
    assert_eq!(favorites(), [BACKEND, NOTES]);
    assert_eq!(ls(&h.app).get_favorites_sort(), "alpha");
    // The Chats section was not touched.
    assert_eq!(ls(&h.app).get_chats_sort(), "recent");
    assert_eq!(ids_in(h.app.get_chats_main())[0], AHMED);
    // Unread first: Backend Team is unread, the notes chat is not.
    sort_cmd(&h, "favorites", SortBy::Unread);
    assert_eq!(favorites(), [BACKEND, NOTES]);
    sort_cmd(&h, "favorites", SortBy::Recent);
    assert_eq!(favorites(), [NOTES, BACKEND]);
    // Teams and channels sorts on its own too.
    sort_cmd(&h, "channels", SortBy::Alpha);
    assert_eq!(ls(&h.app).get_channels_sort(), "alpha");
    assert_eq!(ids_in(h.app.get_chats_channels()), [GENERAL, TECH]);
}

#[test]
fn a_section_of_the_account_sorts_instead_of_keeping_teams_order_and_forgets_it_when_deleted() {
    let h = harness();
    wire(&h);
    h.engine
        .test_set_folders(&folders(vec![("s1", "Dev", vec![STANDUP, SARA, AHMED])]));
    h.runner()(Cmd::SetFilter("all".into()));
    assert_eq!(section_items(&h.app, "Dev"), [STANDUP, SARA, AHMED]);
    assert_eq!(
        ls(&h.app).get_sections().row_data(0).unwrap().sort,
        "recent"
    );

    pick_sort(&h.app, "Dev, expanded", "A to Z");
    // Ahmed Ali, Morning Standup, Sara Hassan.
    assert_eq!(section_items(&h.app, "Dev"), [AHMED, STANDUP, SARA]);
    assert_eq!(ls(&h.app).get_sections().row_data(0).unwrap().sort, "alpha");

    pick_sort(&h.app, "Dev, expanded", "Unread first");
    assert_eq!(section_items(&h.app, "Dev"), [SARA, AHMED, STANDUP]);
    // The count of unread chats is not changed by the order.
    assert_eq!(ls(&h.app).get_sections().row_data(0).unwrap().unread, 1);

    // A section made here sorts too, and deleting it drops its choice.
    h.runner()(Cmd::Lists(ListsCmd::NewSection {
        move_chat: Some(PRODBUGS.into()),
        name: "Later".into(),
    }));
    let id = h.engine.test_lists().0.sections[0].0.clone();
    sort_cmd(&h, &id, SortBy::Alpha);
    assert_eq!(h.engine.test_lists().0.sort.len(), 2);
    h.runner()(Cmd::Lists(ListsCmd::DeleteSection(id)));
    let saved = h.engine.test_lists().0.sort;
    assert_eq!(saved.len(), 1);
    assert!(saved.contains_key("s1"));
}

#[test]
fn the_meetings_section_has_no_sort_menu() {
    let h = meetings_harness();
    let header = section_header(&h.app, "Meetings, collapsed");
    hover(&h.app, &header);
    assert!(find_label(&h.app, "Section options").is_empty());
}

// ---- compact rows ----------------------------------------------------------------------

/// The widths of the avatars drawn inside the chat rows, and which half of its row each one is in
/// (`true`: the right half).
fn row_avatars(app: &AppWindow) -> Vec<(f32, bool)> {
    let rows: Vec<_> = ElementHandle::find_by_element_type_name(app, "ChatItem").collect();
    let mut found = Vec::new();
    for av in ElementHandle::find_by_element_type_name(app, "Avatar") {
        let (p, s) = (av.absolute_position(), av.size());
        let inside = rows.iter().find(|r| {
            let (rp, rs) = (r.absolute_position(), r.size());
            p.y >= rp.y && p.y < rp.y + rs.height && p.x >= rp.x && p.x < rp.x + rs.width
        });
        if let Some(r) = inside {
            let (rp, rs) = (r.absolute_position(), r.size());
            found.push((s.width, p.x + s.width / 2. > rp.x + rs.width / 2.));
        }
    }
    found
}

#[test]
fn compact_rows_are_one_line_with_a_small_avatar_and_no_preview() {
    let h = harness();
    wire(&h);
    let preview = "Youssef: Fixed in 2.4.1";
    assert!(!ls(&h.app).get_compact(), "comfortable until chosen");
    assert!(row_heights(&h.app).iter().all(|&y| y == 56.));
    assert_eq!(find_label(&h.app, preview).len(), 1);
    let comfortable = row_avatars(&h.app);
    assert!(!comfortable.is_empty() && comfortable.iter().all(|a| a.0 == 32.));

    h.runner()(Cmd::Lists(ListsCmd::Option("compact".into(), true)));
    assert!(ls(&h.app).get_compact());
    assert!(
        ls(&h.app).get_show_previews(),
        "the previews switch is untouched"
    );
    let heights = row_heights(&h.app);
    assert!(
        !heights.is_empty() && heights.iter().all(|&y| y == 32.),
        "{heights:?}"
    );
    assert!(
        find_label(&h.app, preview).is_empty(),
        "no preview line even with previews on"
    );
    let compact = row_avatars(&h.app);
    assert_eq!(compact.len(), comfortable.len());
    assert!(compact.iter().all(|a| a.0 == 20.), "{compact:?}");

    // Right to left: Slint does not mirror layouts (only the text alignment follows the language),
    // so the compact row keeps the avatar where the comfortable one has it, at its own size.
    let side = |rows: Vec<(f32, bool)>| rows.iter().map(|a| a.1).collect::<Vec<_>>();
    h.app.global::<crate::Theme>().set_rtl(true);
    let compact_rtl = row_avatars(&h.app);
    assert!(compact_rtl.iter().all(|a| a.0 == 20.));
    assert!(row_heights(&h.app).iter().all(|&y| y == 32.));
    h.runner()(Cmd::Lists(ListsCmd::Option("compact".into(), false)));
    assert_eq!(
        side(compact_rtl),
        side(row_avatars(&h.app)),
        "the same side as comfortable"
    );
    h.app.global::<crate::Theme>().set_rtl(false);
    assert!(
        row_heights(&h.app).iter().all(|&y| y == 56.),
        "and they grow back"
    );
}

#[test]
fn settings_chats_picks_the_row_size_and_the_choice_is_kept_by_the_list_options() {
    let h = harness();
    let log = wire(&h);
    let settings = h.app.global::<crate::SettingsStore>();
    settings.set_open(true);
    settings.set_page("chats".into());
    let picked = |label: &str| settings_control(&h.app, label).accessible_checked() == Some(true);
    assert!(picked("Chat list rows: Comfortable"));
    settings_control(&h.app, "Chat list rows: Compact").invoke_accessible_default_action();
    assert_eq!(*log.borrow(), vec!["option compact | on"]);
    assert!(ls(&h.app).get_compact());
    assert!(picked("Chat list rows: Compact"));
    assert!(row_heights(&h.app).iter().all(|&y| y == 32.));
    // The engine keeps it with the other list options, and an old file without it reads as off.
    assert!(h.engine.test_lists().0.opts.compact);
    settings_control(&h.app, "Chat list rows: Comfortable").invoke_accessible_default_action();
    assert!(!h.engine.test_lists().0.opts.compact);
    assert!(!ls(&h.app).get_compact());
}

#[test]
fn settings_chats_picks_what_a_jump_to_a_chat_does() {
    let h = harness();
    let commands = Log::default();
    let l = commands.clone();
    let settings = h.app.global::<crate::SettingsStore>();
    settings.on_command(move |n, a| l.borrow_mut().push(format!("{n} {a}")));
    settings.set_open(true);
    settings.set_page("chats".into());
    h.app
        .window()
        .set_size(slint::LogicalSize::new(1000., 4000.));
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
    let on = |label: &str| settings_control(&h.app, label).accessible_checked() == Some(true);
    let group = "When I jump to a chat with something new";
    assert!(
        on(&format!("{group}: Open the chat")),
        "today's behaviour is the default"
    );
    settings_control(&h.app, &format!("{group}: Only show it in the list"))
        .invoke_accessible_default_action();
    assert!(settings.get_jump_in_list());
    assert!(on(&format!("{group}: Only show it in the list")));
    settings_control(&h.app, &format!("{group}: Open the chat")).invoke_accessible_default_action();
    assert!(!settings.get_jump_in_list());
    assert_eq!(*commands.borrow(), vec!["jump-in-list 1", "jump-in-list 0"]);
}
