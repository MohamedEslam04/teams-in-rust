//! The message menu: its groups and the lines between them, the shortcuts on the rows, submenus
//! beside their row (the menu keeps its height), the keyboard inside it, where it opens near the
//! window's edges, scrolling in a short window, Arabic (mirrored), the link menu and the picture
//! menu.

use super::*;
use crate::{MediaStore, ReaderItem, RemindStore, Theme, VoiceItem};
use std::time::Duration;

/// A window whose menus open without their grow-in animation, so they can be measured at once.
fn still_window(msgs: Vec<Msg>) -> AppWindow {
    let app = app_with_messages(msgs);
    app.global::<Theme>().set_reduced_motion(true);
    app
}

fn tick(ms: u64) {
    testing::mock_elapsed_time(Duration::from_millis(ms));
}

/// A key pressed and released, then a frame so the menu's change handlers run.
fn tap_key(app: &AppWindow, k: impl Into<SharedString> + Clone) {
    key(app, k.clone(), true);
    key(app, k, false);
    tick(16);
}

/// The open menu top to bottom, a line between groups as "—": the rows of the menu itself (not
/// those of an open submenu).
fn outline(app: &AppWindow) -> Vec<String> {
    let main = panel(app, "main");
    let inside = |e: &ElementHandle| {
        let (_, t, _, b) = rect(e);
        let (l, r) = span(e);
        l >= main.0 - 0.5 && r <= main.2 + 0.5 && t >= main.1 - 0.5 && b <= main.3 + 0.5
    };
    let mut v: Vec<(f32, String)> = menu_items(app)
        .iter()
        .filter(|e| inside(e))
        .map(|e| (e.absolute_position().y, label(e)))
        .collect();
    v.extend(
        ElementHandle::find_by_element_type_name(app, "MenuSeparator")
            .filter(|e| inside(e))
            .map(|e| (e.absolute_position().y, "—".to_string())),
    );
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v.into_iter().map(|(_, l)| l).collect()
}

/// A card of the menu: "main", or "fly1" / "fly2" for the submenus.
fn panel(app: &AppWindow, id: &str) -> (f32, f32, f32, f32) {
    let e = ElementHandle::find_by_element_id(app, &format!("MessageMenu::{id}"))
        .next()
        .unwrap_or_else(|| panic!("the menu's {id} card"));
    rect(&e)
}

/// The row the keyboard is on (the one with the focus ring), if any.
fn ringed(app: &AppWindow) -> Option<String> {
    let ring = ElementHandle::find_by_element_id(app, "MenuItem::ring").next()?;
    let (l, t, r, b) = rect(&ring);
    let (x, y) = ((l + r) / 2., (t + b) / 2.);
    menu_items(app)
        .into_iter()
        .find(|i| {
            let (l, t, r, b) = rect(i);
            x >= l && x <= r && y >= t && y <= b
        })
        .map(|i| label(&i))
}

/// Opens the menu of `m` with the pointer at (`x`, `y`), as a right click there does.
fn open_at(app: &AppWindow, m: Msg, x: f32, y: f32) {
    app.set_menu_open(false);
    app.set_menu_msg(m);
    app.set_menu_preview(false);
    app.set_menu_x(x);
    app.set_menu_y(y);
    app.set_menu_open(true);
    tick(16);
}

fn remind_log(app: &AppWindow) -> Log {
    let log = Log::default();
    let l = log.clone();
    app.global::<RemindStore>()
        .on_command(move |n, a| l.borrow_mut().push(format!("{n} {}", a.replace('\t', "|"))));
    log
}

fn media_log(app: &AppWindow) -> Log {
    let log = Log::default();
    let l = log.clone();
    app.global::<MediaStore>()
        .on_command(move |n, a| l.borrow_mut().push(format!("{n} {a}")));
    log
}

fn moved_to(app: &AppWindow, e: &ElementHandle) {
    let (l, t, r, b) = rect(e);
    app.window().dispatch_event(WindowEvent::PointerMoved {
        position: LogicalPosition::new((l + r) / 2., (t + b) / 2.),
    });
}

// ---- groups, order and shortcuts ----------------------------------------------------------

#[test]
fn the_rows_come_in_groups_with_a_line_between_them() {
    let app = app_with_messages(vec![msg("m1", "theirs", false), msg("m2", "mine", true)]);
    open_menu(&app, &rows(&app)[1]);
    assert_eq!(
        outline(&app),
        [
            "Edit",
            "—",
            "Reply with quote",
            "Forward",
            "Share to Outlook",
            "—",
            "Copy text",
            "Copy message link",
            "—",
            "Save this message",
            "Pin for everyone",
            "Mark as unread",
            "Remind me",
            "—",
            "Translation",
            "Immersive Reader",
            "—",
            "More actions",
            "—",
            "Delete",
        ]
    );
    app.set_menu_open(false);

    open_menu(&app, &rows(&app)[0]);
    let theirs = outline(&app);
    assert_eq!(theirs.first().map(String::as_str), Some("Reply with quote"));
    assert_eq!(
        &theirs[theirs.len() - 3..],
        ["More actions", "—", "Report this message"],
        "Report alone at the bottom: {theirs:?}"
    );
}

#[test]
fn the_rows_show_their_shortcuts() {
    let app = app_with_messages(vec![msg("m1", "mine", true)]);
    open_menu(&app, &rows(&app)[0]);
    for (row, keys) in [
        ("Edit", "E"),
        ("Reply with quote", "R"),
        ("Forward", "F"),
        ("Copy text", "Ctrl+C"),
        ("Save this message", "S"),
        ("Pin for everyone", "P"),
        ("Mark as unread", "U"),
        ("Delete", "Del"),
    ] {
        let item = menu_item(&app, row);
        assert_eq!(
            item.accessible_description().as_deref(),
            Some(keys),
            "{row}"
        );
        assert!(
            item.query_descendants()
                .match_type_name("MenuTrail")
                .find_first()
                .is_some(),
            "{row} draws its shortcut"
        );
    }
}

#[test]
fn each_row_has_its_own_icon() {
    let menu = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/molecules/message_menu.slint"),
    )
    .unwrap();
    // The message rows, up to the link menu's.
    let rows = menu.split("component LinkRows").next().unwrap();
    let icons: Vec<&str> = rows
        .split("@image-url(\"")
        .skip(1)
        .filter_map(|s| s.split('"').next())
        .collect();
    let mut seen = std::collections::HashSet::new();
    for icon in &icons {
        assert!(seen.insert(*icon), "{icon} is used by two rows");
    }
    assert!(icons.len() >= 17, "{icons:?}");
}

/// The menu never lists the message's links, pictures or files.
#[test]
fn links_pictures_and_files_are_not_rows_of_the_message_menu() {
    let mut m = msg("m1", "see these", false);
    m.urls = ModelRc::new(VecModel::from(
        (0..30)
            .map(|i| SharedString::from(format!("https://example.com/{i}")))
            .collect::<Vec<_>>(),
    ));
    m.images = ModelRc::new(VecModel::from(vec![crate::ImageItem {
        url: "https://pics.invalid/a.png".into(),
        ..Default::default()
    }]));
    m.files = ModelRc::new(VecModel::from(vec![crate::FileItem {
        name: "plan.docx".into(),
        url: "https://example.com/plan.docx".into(),
        ext: "DOCX".into(),
        ..Default::default()
    }]));
    let app = app_with_messages(vec![m, msg("m2", "plain", false)]);
    open_menu(&app, &rows(&app)[1]);
    let plain = outline(&app);
    app.set_menu_open(false);
    open_menu(&app, &rows(&app)[0]);
    assert_eq!(outline(&app), plain);
}

// ---- submenus ---------------------------------------------------------------------------

#[test]
fn a_submenu_opens_beside_its_row_and_the_menu_keeps_its_height() {
    let app = still_window(vec![msg("m1", "theirs", false)]);
    let log = remind_log(&app);
    open_menu(&app, &rows(&app)[0]);
    let before = panel(&app, "main");

    click(&menu_item(&app, "Remind me"));
    tick(16);
    let labels = menu_labels(&app);
    for choice in [
        "In 20 minutes",
        "In 1 hour",
        "In 3 hours",
        "Tomorrow at 9:00",
    ] {
        assert!(labels.contains(&choice.to_string()), "{choice}: {labels:?}");
    }
    assert_eq!(panel(&app, "main"), before, "the menu did not grow or move");
    let fly = panel(&app, "fly1");
    assert!(
        fly.0 >= before.2 - 3.,
        "beside the menu, on its end side: {fly:?} vs {before:?}"
    );
    let remind = rect(&menu_item(&app, "Remind me"));
    let first = rect(&menu_item(&app, "In 20 minutes"));
    assert!(
        (first.1 - remind.1).abs() < 1.,
        "its first row is level with Remind me"
    );

    // Another row's submenu replaces it.
    click(&menu_item(&app, "Forward"));
    tick(16);
    let labels = menu_labels(&app);
    assert!(labels.contains(&"This message".to_string()), "{labels:?}");
    assert!(!labels.contains(&"In 1 hour".to_string()), "{labels:?}");
    assert_eq!(panel(&app, "main"), before);

    click(&menu_item(&app, "Remind me"));
    tick(16);
    click(&menu_item(&app, "In 1 hour"));
    assert_eq!(*log.borrow(), ["remind m1|1h"]);
    assert!(!app.get_menu_open());
}

#[test]
fn a_press_on_the_submenu_counts_as_inside_the_menu() {
    let app = still_window(vec![msg("m1", "theirs", false)]);
    open_menu(&app, &rows(&app)[0]);
    click(&menu_item(&app, "Remind me"));
    tick(16);
    let (l, t, r, b) = rect(&menu_item(&app, "Tomorrow at 9:00"));
    crate::pointer_pressed(&app, LogicalPosition::new((l + r) / 2., (t + b) / 2.));
    assert!(app.get_menu_open(), "a press on the submenu keeps it open");
}

#[test]
fn resting_on_a_row_opens_its_submenu_and_another_row_closes_it() {
    let app = app_with_messages(vec![msg("m1", "theirs", false)]);
    open_menu(&app, &rows(&app)[0]);
    moved_to(&app, &menu_item(&app, "Translation"));
    tick(16);
    assert!(
        !menu_labels(&app).contains(&"Translation settings".to_string()),
        "not at once"
    );
    tick(250);
    tick(16);
    assert!(
        menu_labels(&app).contains(&"Translation settings".to_string()),
        "after a moment: {:?}",
        menu_labels(&app)
    );

    moved_to(&app, &menu_item(&app, "Immersive Reader"));
    tick(16);
    tick(250);
    tick(16);
    assert!(
        !menu_labels(&app).contains(&"Translation settings".to_string()),
        "{:?}",
        menu_labels(&app)
    );
}

/// A click or Esc wins over a hover still waiting: a submenu closed with Esc stays closed.
#[test]
fn esc_right_after_a_click_keeps_the_submenu_closed() {
    let app = app_with_messages(vec![msg("m1", "theirs", false)]);
    open_menu(&app, &rows(&app)[0]);
    let remind = menu_item(&app, "Remind me");
    moved_to(&app, &remind);
    tick(16);
    click(&remind);
    tick(16);
    assert!(menu_labels(&app).contains(&"In 1 hour".to_string()));
    tap_key(&app, Key::Escape);
    tick(250);
    tick(16);
    assert!(app.get_menu_open());
    assert!(
        !menu_labels(&app).contains(&"In 1 hour".to_string()),
        "{:?}",
        menu_labels(&app)
    );
}

// ---- keyboard ---------------------------------------------------------------------------

#[test]
fn the_arrow_keys_move_through_the_rows_and_wrap() {
    let app = app_with_messages(vec![msg("m1", "theirs", false)]);
    open_menu(&app, &rows(&app)[0]);
    assert_eq!(ringed(&app), None, "opened with the mouse: no ring yet");
    tap_key(&app, Key::DownArrow);
    assert_eq!(ringed(&app).as_deref(), Some("Reply with quote"));
    tap_key(&app, Key::DownArrow);
    assert_eq!(ringed(&app).as_deref(), Some("Forward"));
    tap_key(&app, Key::UpArrow);
    tap_key(&app, Key::UpArrow);
    assert_eq!(
        ringed(&app).as_deref(),
        Some("Report this message"),
        "Up from the first row wraps to the last"
    );
    tap_key(&app, Key::DownArrow);
    assert_eq!(
        ringed(&app).as_deref(),
        Some("Reply with quote"),
        "and back"
    );
    tap_key(&app, Key::End);
    assert_eq!(ringed(&app).as_deref(), Some("Report this message"));
    tap_key(&app, Key::Home);
    assert_eq!(ringed(&app).as_deref(), Some("Reply with quote"));
}

/// Down to a row, until `name` has the ring.
fn down_to(app: &AppWindow, name: &str) {
    for _ in 0..30 {
        if ringed(app).as_deref() == Some(name) {
            return;
        }
        tap_key(app, Key::DownArrow);
    }
    panic!("{name} never had the ring");
}

#[test]
fn right_opens_a_submenu_left_and_escape_close_it_and_enter_picks() {
    let app = app_with_messages(vec![msg("m1", "theirs", false)]);
    let log = remind_log(&app);
    open_menu(&app, &rows(&app)[0]);
    down_to(&app, "Remind me");
    tap_key(&app, Key::RightArrow);
    assert_eq!(ringed(&app).as_deref(), Some("In 20 minutes"));
    tap_key(&app, Key::LeftArrow);
    assert!(!menu_labels(&app).contains(&"In 20 minutes".to_string()));
    assert_eq!(
        ringed(&app).as_deref(),
        Some("Remind me"),
        "back on its row"
    );

    tap_key(&app, Key::Return);
    assert_eq!(
        ringed(&app).as_deref(),
        Some("In 20 minutes"),
        "Enter opens it too"
    );
    tap_key(&app, Key::Escape);
    assert!(app.get_menu_open(), "Esc closes the submenu first");
    assert!(!menu_labels(&app).contains(&"In 20 minutes".to_string()));

    tap_key(&app, Key::RightArrow);
    tap_key(&app, Key::DownArrow);
    tap_key(&app, Key::Return);
    assert_eq!(*log.borrow(), ["remind m1|1h"]);
    assert!(!app.get_menu_open());
}

#[test]
fn enter_space_letters_delete_and_ctrl_c_act_on_the_message() {
    let app = app_with_messages(vec![msg("m1", "mine", true)]);
    let log = record_actions(&app);
    let copies = media_log(&app);

    open_menu(&app, &rows(&app)[0]);
    tap_key(&app, Key::DownArrow);
    assert_eq!(ringed(&app).as_deref(), Some("Edit"));
    tap_key(&app, Key::Space);
    assert_eq!(*log.borrow(), ["edit m1"]);
    assert!(!app.get_menu_open());

    open_menu(&app, &rows(&app)[0]);
    tap_key(&app, "e");
    open_menu(&app, &rows(&app)[0]);
    tap_key(&app, "s");
    open_menu(&app, &rows(&app)[0]);
    tap_key(&app, Key::Delete);
    assert_eq!(
        *log.borrow(),
        ["edit m1", "edit m1", "save m1", "delete m1"]
    );

    open_menu(&app, &rows(&app)[0]);
    key(&app, Key::Control, true);
    tap_key(&app, "c");
    key(&app, Key::Control, false);
    assert_eq!(*copies.borrow(), ["text-copy mine"]);
    assert!(!app.get_menu_open());
}

/// Opened from the keyboard (the message pane's Shift+F10 or Menu key sets `menu-keyboard`), the
/// first row has the ring at once; opened with the mouse, no row has it.
#[test]
fn opened_from_the_keyboard_the_first_row_has_the_ring() {
    let app = app_with_messages(vec![msg("m1", "theirs", false)]);
    app.set_menu_keyboard(true);
    open_at(&app, msg("m1", "theirs", false), 300., 200.);
    assert_eq!(ringed(&app).as_deref(), Some("Reply with quote"));
    tap_key(&app, Key::DownArrow);
    assert_eq!(ringed(&app).as_deref(), Some("Forward"));

    app.set_menu_keyboard(false);
    open_at(&app, msg("m1", "theirs", false), 300., 200.);
    assert_eq!(ringed(&app), None);
}

// ---- placement --------------------------------------------------------------------------

#[test]
fn it_opens_right_and_down_from_the_pointer_and_flips_at_the_edges() {
    let app = still_window(vec![msg("m1", "theirs", false)]);
    open_at(&app, msg("m1", "theirs", false), 100., 100.);
    let (l, t, r, _) = panel(&app, "main");
    assert!(
        (l - 100.).abs() < 0.5 && (t - 100.).abs() < 0.5,
        "at the pointer: {l},{t}"
    );
    assert!(
        (260.0..=320.5).contains(&(r - l)),
        "260 to 320 wide: {}",
        r - l
    );

    // Bottom right corner: to the left of and above the pointer, inside the window.
    open_at(&app, msg("m1", "theirs", false), 1190., 790.);
    let (l, t, r, b) = panel(&app, "main");
    assert!(r <= 1190.5 && b <= 790.5, "flipped: {l},{t},{r},{b}");
    assert!(l >= 7.5 && t >= 7.5, "inside the window: {l},{t}");

    // Its submenu has no room on the right either: it opens on the left.
    click(&menu_item(&app, "Remind me"));
    tick(16);
    let fly = panel(&app, "fly1");
    assert!(fly.2 <= l + 3., "left of the menu: {fly:?} vs {l}");
    assert!(fly.0 >= 7.5 && fly.3 <= 792.5, "inside the window: {fly:?}");
}

#[test]
fn a_short_window_scrolls_the_menu_and_end_reaches_the_last_row() {
    let mut m = msg("m1", "mine, read by two", true);
    m.reader_list = ModelRc::new(VecModel::from(vec![
        ReaderItem {
            name: "Reader One".into(),
            ..Default::default()
        },
        ReaderItem {
            name: "Reader Two".into(),
            ..Default::default()
        },
    ]));
    m.voices = ModelRc::new(VecModel::from(vec![VoiceItem {
        key: "v1".into(),
        url: "https://x.invalid/v1".into(),
        ..Default::default()
    }]));
    let app = still_window(vec![m.clone()]);
    app.set_current_is_channel(true);
    app.window().set_size(LogicalSize::new(1000., 560.));
    open_at(&app, m, 400., 300.);

    let main = panel(&app, "main");
    assert!(
        main.3 - main.1 <= 560. - 16. + 0.5,
        "no taller than the window: {main:?}"
    );
    assert!(
        main.1 >= 7.5 && main.3 <= 552.5,
        "inside the window: {main:?}"
    );
    assert_eq!(
        ElementHandle::find_by_element_type_name(&app, "ScrollThumb").count(),
        1,
        "a scroll bar says there is more"
    );
    let delete = || rect(&menu_item(&app, "Delete"));
    // Rows scrolled out of the card are not on screen (the search skips clipped elements).
    assert!(
        !menu_labels(&app).contains(&"Delete".to_string()),
        "Delete starts below the fold: {:?}",
        menu_labels(&app)
    );

    tap_key(&app, Key::End);
    tick(16);
    assert_eq!(ringed(&app).as_deref(), Some("Delete"));
    let (_, t, _, b) = delete();
    assert!(
        t >= main.1 - 0.5 && b <= main.3 + 0.5,
        "End scrolled it into view: {t}..{b} in {main:?}"
    );
    assert_eq!(
        panel(&app, "main"),
        main,
        "scrolling does not move the menu"
    );
}

// ---- Arabic -------------------------------------------------------------------------------

#[test]
fn in_arabic_it_opens_to_the_left_and_its_rows_are_mirrored() {
    let app = still_window(vec![msg("m1", "theirs", false)]);
    app.global::<Theme>().set_rtl(true);
    // Far enough right that the menu and its submenu fit left of the pointer inside the pane.
    open_at(&app, msg("m1", "theirs", false), 1100., 100.);
    let (l, _, r, _) = panel(&app, "main");
    assert!(
        (r - 1100.).abs() < 0.5,
        "its right edge at the pointer: {l}..{r}"
    );

    // The icon at the right of the label, the shortcut at its left.
    let row = menu_item(&app, "Reply with quote");
    let part = |q: i_slint_backend_testing::ElementQuery, what: &str| {
        q.find_first().unwrap_or_else(|| panic!("the row's {what}"))
    };
    let text = part(
        row.query_descendants().match_id("MenuItem::label-text"),
        "label",
    );
    let icon = part(row.query_descendants().match_type_name("Icon"), "icon");
    let keys = part(
        row.query_descendants().match_type_name("MenuTrail"),
        "shortcut",
    );
    let (tl, tr) = span(&text);
    assert!(
        icon.absolute_position().x >= tr - 0.5,
        "icon right of the label"
    );
    assert!(span(&keys).1 <= tl + 0.5, "shortcut left of the label");

    // Submenus open to the left, and Left opens them from the keyboard.
    down_to(&app, "Remind me");
    tap_key(&app, Key::LeftArrow);
    assert_eq!(ringed(&app).as_deref(), Some("In 20 minutes"));
    let fly = panel(&app, "fly1");
    assert!(fly.2 <= l + 3., "left of the menu: {fly:?} vs {l}");
    tap_key(&app, Key::RightArrow);
    assert!(!menu_labels(&app).contains(&"In 20 minutes".to_string()));
}

/// In Arabic the shell is mirrored: the pane the message was in starts at the window's left edge
/// and ends at the chat list's divider. A menu with no room left of the pointer opens to its
/// right, still inside the pane (and its submenu likewise).
#[test]
fn in_arabic_the_menu_stays_inside_the_message_pane() {
    let app = still_window(vec![msg("m1", "theirs", false)]);
    app.global::<Theme>().set_rtl(true);
    tick(16);
    let pane = ElementHandle::find_by_accessible_label(&app, "Chat list width")
        .next()
        .expect("the list divider")
        .absolute_position()
        .x;
    // Close to the pane's left edge: no room on the left of the pointer.
    open_at(&app, msg("m1", "theirs", false), 120., 100.);
    let (l, _, r, _) = panel(&app, "main");
    assert!(l >= 7.5, "inside the window: {l}..{r}");
    assert!(
        r <= pane,
        "not over the chat list: {l}..{r}, the pane ends at {pane}"
    );
    // Its submenu has no room on the left either: it opens on the right, still in the pane.
    click(&menu_item(&app, "Remind me"));
    tick(16);
    let fly = panel(&app, "fly1");
    assert!(fly.0 >= r - 3., "right of the menu: {fly:?} vs {r}");
    assert!(fly.2 <= pane, "the submenu stays in the pane: {fly:?}");
}

// ---- the link menu ------------------------------------------------------------------------

/// A right click on one link: its site as the heading, that link's actions only, then the
/// message's actions in a submenu. (`link_hover.rs` opens it with a real right click.)
#[test]
fn the_link_menu_offers_that_links_actions_and_the_message_actions_beside_it() {
    let mut m = msg("m1", "read the docs and the plan", false);
    m.urls = ModelRc::new(VecModel::from(vec![
        SharedString::from("https://docs.example.com/a"),
        SharedString::from("https://plan.example.com/b"),
    ]));
    let app = app_with_messages(vec![m.clone()]);
    let opened = Log::default();
    let o = opened.clone();
    app.on_open_url(move |u| o.borrow_mut().push(u.to_string()));
    let media = media_log(&app);
    let link = |app: &AppWindow| {
        app.set_menu_link_url("https://docs.example.com/a".into());
        app.set_menu_link_host("docs.example.com".into());
        app.set_menu_link_text("the docs".into());
        open_at(app, m.clone(), 200., 150.);
    };

    link(&app);
    assert!(!find_label(&app, "docs.example.com").is_empty(), "the site");
    assert_eq!(
        outline(&app),
        [
            "Open link",
            "Copy link address",
            "Copy link text",
            "—",
            "Message actions",
        ]
    );
    click(&menu_item(&app, "Open link"));
    assert_eq!(*opened.borrow(), ["https://docs.example.com/a"]);
    link(&app);
    click(&menu_item(&app, "Copy link address"));
    link(&app);
    click(&menu_item(&app, "Copy link text"));
    assert_eq!(
        *media.borrow(),
        ["link-copy https://docs.example.com/a", "text-copy the docs"]
    );

    // The message's actions, with their own submenus.
    link(&app);
    let log = remind_log(&app);
    click(&menu_item(&app, "Message actions"));
    tick(16);
    let labels = menu_labels(&app);
    assert!(
        labels.contains(&"Reply with quote".to_string()),
        "{labels:?}"
    );
    assert!(!labels.contains(&"https://plan.example.com/b".to_string()));
    click(&menu_item(&app, "Remind me"));
    tick(16);
    click(&menu_item(&app, "Tomorrow at 9:00"));
    assert_eq!(*log.borrow(), ["remind m1|tomorrow"]);
    assert!(!app.get_menu_open());
}

// ---- the picture menu ---------------------------------------------------------------------

/// A right click on one picture: that picture's actions only, with the menu's own keys and
/// placement. (`picture_menu.rs` opens it with a real right click.)
#[test]
fn the_picture_menu_has_the_menus_keys_and_placement() {
    let app = still_window(vec![msg("m1", "a picture", false)]);
    let media = media_log(&app);
    app.set_menu_image_url("https://pics.invalid/a.png".into());
    app.set_menu_image_loaded(true);
    open_at(&app, msg("m1", "a picture", false), 1190., 790.);
    let rows = ["Open", "Copy image", "Download", "Open in browser"];
    assert_eq!(outline(&app), rows, "no line, no message row");
    let (l, t, r, b) = panel(&app, "main");
    assert!(
        r <= 1190.5 && b <= 790.5 && l >= 7.5 && t >= 7.5,
        "flipped: {l},{t},{r},{b}"
    );

    for name in rows {
        tap_key(&app, Key::DownArrow);
        assert_eq!(ringed(&app).as_deref(), Some(name));
    }
    tap_key(&app, Key::DownArrow);
    assert_eq!(ringed(&app).as_deref(), Some("Open"), "Down wraps");
    tap_key(&app, Key::DownArrow);
    // The message menu's letters do nothing here.
    tap_key(&app, "r");
    assert!(app.get_menu_open());
    tap_key(&app, Key::Return);
    assert_eq!(
        *media.borrow(),
        ["image-do copy\u{1f}m1\u{1f}https://pics.invalid/a.png"]
    );
    assert!(!app.get_menu_open());

    app.global::<Theme>().set_rtl(true);
    open_at(&app, msg("m1", "a picture", false), 1100., 100.);
    let (l, _, r, _) = panel(&app, "main");
    assert!((r - 1100.).abs() < 0.5, "left of the pointer: {l}..{r}");
    tap_key(&app, Key::Escape);
    assert!(!app.get_menu_open());
}
