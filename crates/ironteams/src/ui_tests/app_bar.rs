//! Customising the app bar: Settings > Appearance > App bar lists the built-in entries with Move
//! up, Move down and a Show box; a right click on an entry offers the same; Chat cannot be hidden;
//! the choice is saved and loaded again; and "Auto collapse app bar" shows icons only while the
//! window is narrower than the one-pane breakpoint. The style's App bar (Side, Top, Icons) is a
//! row of the Customize sheet (docs/designs/ui-presets-release2.md, PR L1): Top puts the bar in
//! the top bar (`Shell.bar-top`), Icons is the engine's icons-only state
//! (`AppsCmd::RailCollapsed`), which the bar's Collapse button still flips for the session.

use super::settings::{Home, checked, control, env, open_page, store, window, window_with};
use super::*;
use crate::backend::AppsCmd;
use crate::ui::settings::install;
use appearance::RailPrefs;
use std::path::Path;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use crate::{AppsStore, Shell};

fn settle() {
    for _ in 0..4 {
        testing::mock_elapsed_time(Duration::from_millis(16));
    }
}

/// A window tall enough to show the whole Appearance page.
fn tall(app: &AppWindow, width: f32) {
    // Tall enough for the whole Appearance page: the search only finds what the window shows, and
    // 18 theme tiles push "Auto collapse app bar" past 4000 px at 700 px wide.
    app.window().set_size(LogicalSize::new(width, 6000.));
    settle();
}

fn order(app: &AppWindow) -> Vec<String> {
    app.global::<AppsStore>()
        .get_rail_fixed()
        .iter()
        .map(|f| f.key.to_string())
        .collect()
}

/// The rail entry named `label` that takes room on the rail (a hidden one has no height).
fn on_rail(app: &AppWindow, label: &str) -> Option<ElementHandle> {
    settle();
    ElementHandle::find_by_accessible_label(app, label)
        .find(|e| e.absolute_position().x < 68. && e.size().height > 0.)
}

/// Where the rail entries are, top to bottom (by label).
fn rail_labels(app: &AppWindow, labels: &[&str]) -> Vec<String> {
    let mut v: Vec<(f32, String)> = labels
        .iter()
        .filter_map(|l| on_rail(app, l).map(|e| (e.absolute_position().y, l.to_string())))
        .collect();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v.into_iter().map(|(_, l)| l).collect()
}

fn press(app: &AppWindow, label: &str) {
    control(app, label).invoke_accessible_default_action();
}

fn right_click(e: &ElementHandle) {
    e.mock_single_click(PointerEventButton::Right);
    settle();
}

fn click_menu(app: &AppWindow, label: &str) {
    ElementHandle::find_by_accessible_label(app, label)
        .find(|e| e.type_name().as_deref() == Some("MenuItem"))
        .unwrap_or_else(|| panic!("no menu row {label:?}"))
        .mock_single_click(PointerEventButton::Left);
    settle();
}

fn on_disk(dir: &Path) -> RailPrefs {
    RailPrefs::load_from(&dir.join(appearance::rail::FILE_NAME))
}

const FIXED: [&str; 4] = ["Activity", "Chat", "Teams", "Calendar"];

#[test]
fn nothing_saved_shows_the_default_bar_and_chat_has_no_show_box() {
    let ui = window(Home::new("bar-default"));
    let app = &ui.app;
    assert_eq!(
        order(app),
        ["activity", "chat", "teams", "calendar", "calls", "onedrive"]
    );
    assert_eq!(rail_labels(app, &FIXED), FIXED);
    open_page(app, "appearance");
    tall(app, 1200.);
    assert!(checked(app, "Show: Teams"));
    assert!(
        ElementHandle::find_by_accessible_label(app, "Show: Chat")
            .next()
            .is_none(),
        "Chat cannot be hidden, so it has no box"
    );
}

/// A guest whose organization hosts no mailbox for it (Graph answers 404 `MailboxNotEnabledForRESTAPI`):
/// the Calendar page says so in plain words instead of showing an empty grid and its buttons.
#[test]
fn a_calendar_without_a_mailbox_says_so_instead_of_showing_the_grid() {
    let ui = window(Home::new("bar-no-mailbox"));
    let app = &ui.app;
    let says = |app: &AppWindow| {
        settle();
        ElementHandle::find_by_accessible_label(
            app,
            "This account has no calendar in this organization",
        )
        .next()
        .is_some()
    };
    app.set_view("calendar".into());
    assert!(!says(app));
    assert!(
        ElementHandle::find_by_accessible_label(app, "Pick dates")
            .next()
            .is_some(),
        "the grid's toolbar shows"
    );
    app.global::<crate::CalStore>().set_no_mailbox(true);
    assert!(says(app));
    assert!(
        ElementHandle::find_by_accessible_label(app, "Pick dates")
            .next()
            .is_none(),
        "no toolbar over an empty state"
    );
    app.global::<crate::CalStore>().set_no_mailbox(false);
    assert!(!says(app));
}

/// A personal (Teams free) account: no Teams entry (Teams free has no channels), no Calls and no
/// OneDrive entry (its app bar has neither), no app Store; Activity and Calendar open.
#[test]
fn a_personal_account_hides_teams_calls_onedrive_and_store_and_opens_activity_and_calendar() {
    let ui = window(Home::new("bar-personal"));
    let app = &ui.app;
    let says = |label: &str| {
        settle();
        ElementHandle::find_by_accessible_label(app, label)
            .next()
            .is_some()
    };
    // A build with calls shows the Calls entry to a work account.
    app.global::<crate::CallsPageStore>().set_available(true);
    app.global::<crate::AccountStore>().set_personal(false);
    assert!(on_rail(app, "Calls").is_some());
    assert!(on_rail(app, "OneDrive").is_some());
    assert!(on_rail(app, "Store").is_some());
    app.global::<crate::AccountStore>().set_personal(true);
    assert_eq!(rail_labels(app, &FIXED), ["Activity", "Chat", "Calendar"]);
    assert!(on_rail(app, "Calls").is_none(), "Teams free has no Calls");
    assert!(
        on_rail(app, "OneDrive").is_none(),
        "Teams free has no OneDrive"
    );
    assert!(
        on_rail(app, "Store").is_none(),
        "Teams free has no app Store"
    );
    // The Calendar page is the grid (read-only), not a "coming soon" page.
    app.set_view("calendar".into());
    assert!(says("Pick dates"));
    app.set_view("activity".into());
    assert!(!says("Pick dates"));
    // A command or a restored page cannot open a page the account has not got.
    app.invoke_navigate("onedrive".into());
    assert_eq!(app.get_view().as_str(), "activity");
    app.invoke_navigate("calls".into());
    assert_eq!(app.get_view().as_str(), "activity");
    app.invoke_navigate("store".into());
    assert_eq!(app.get_view().as_str(), "activity");
    // A work account has all of them.
    app.global::<crate::AccountStore>().set_personal(false);
    assert_eq!(rail_labels(app, &FIXED), FIXED);
    assert!(on_rail(app, "Calls").is_some());
    assert!(on_rail(app, "OneDrive").is_some());
    assert!(on_rail(app, "Store").is_some());
}

#[test]
fn settings_moves_an_entry_and_hides_another_and_the_rail_follows() {
    let home = Home::new("bar-settings");
    let dir = home.config_dir();
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "appearance");
    tall(app, 1200.);

    press(app, "Move down: Activity");
    assert_eq!(&order(app)[..2], ["chat", "activity"]);
    assert_eq!(
        rail_labels(app, &FIXED),
        ["Chat", "Activity", "Teams", "Calendar"]
    );
    // The first row cannot move up, the last cannot move down.
    assert!(
        !control(app, "Move up: Chat")
            .accessible_enabled()
            .unwrap_or(true)
    );

    press(app, "Show: Calendar");
    assert!(!checked(app, "Show: Calendar"));
    assert!(
        on_rail(app, "Calendar").is_none(),
        "hidden: no room on the rail"
    );
    assert_eq!(rail_labels(app, &FIXED), ["Chat", "Activity", "Teams"]);

    // Both choices are on disk.
    let p = on_disk(&dir);
    assert_eq!(&p.merged_order()[..2], ["chat", "activity"]);
    assert!(p.is_hidden("calendar"));

    press(app, "Show: Calendar");
    assert!(checked(app, "Show: Calendar"));
    assert!(on_rail(app, "Calendar").is_some());
    assert!(on_disk(&dir).hidden.is_empty());
}

#[test]
fn a_command_cannot_hide_chat() {
    let ui = window(Home::new("bar-chat"));
    let app = &ui.app;
    app.global::<crate::SettingsStore>()
        .invoke_command("rail-show".into(), "chat\u{1f}0".into());
    assert!(on_rail(app, "Chat").is_some());
    assert!(
        app.global::<AppsStore>()
            .get_rail_fixed()
            .iter()
            .all(|f| f.shown)
    );
}

#[test]
fn the_right_click_menu_moves_and_hides_an_entry() {
    let home = Home::new("bar-menu");
    let dir = home.config_dir();
    let ui = window(home);
    let app = &ui.app;

    right_click(&on_rail(app, "Teams").expect("Teams on the rail"));
    click_menu(app, "Move up");
    assert_eq!(
        rail_labels(app, &FIXED),
        ["Activity", "Teams", "Chat", "Calendar"]
    );

    right_click(&on_rail(app, "Calendar").expect("Calendar on the rail"));
    click_menu(app, "Hide");
    assert!(on_rail(app, "Calendar").is_none());
    assert!(on_disk(&dir).is_hidden("calendar"));

    // Chat has Move up and Move down, but no Hide.
    right_click(&on_rail(app, "Chat").expect("Chat on the rail"));
    assert!(
        ElementHandle::find_by_accessible_label(app, "Hide")
            .all(|e| e.type_name().as_deref() != Some("MenuItem")),
        "no Hide for Chat"
    );
    assert!(
        ElementHandle::find_by_accessible_label(app, "Move down")
            .any(|e| e.type_name().as_deref() == Some("MenuItem"))
    );
}

#[test]
fn the_menu_jumps_over_entries_that_are_hidden() {
    let ui = window(Home::new("bar-jump"));
    let app = &ui.app;
    open_page(app, "appearance");
    tall(app, 1200.);
    press(app, "Show: Teams");
    right_click(&on_rail(app, "Calendar").expect("Calendar on the rail"));
    click_menu(app, "Move up");
    assert_eq!(
        rail_labels(app, &FIXED),
        ["Activity", "Calendar", "Chat"],
        "Calendar passed Chat, which is shown; Teams is hidden"
    );
    // Calendar went above Chat; Teams, hidden, sits below them.
    assert_eq!(&order(app)[..3], ["activity", "calendar", "chat"]);
}

#[test]
fn a_saved_order_and_hidden_set_load_at_start_and_old_files_still_do() {
    let home = Home::new("bar-load");
    let dir = home.config_dir();
    std::fs::create_dir_all(&dir).unwrap();
    // A file from a build that knew fewer entries, with an id that no longer exists.
    std::fs::write(
        dir.join(appearance::rail::FILE_NAME),
        r#"{"order":["onedrive","gone","calendar"],"hidden":["teams","gone","chat"]}"#,
    )
    .unwrap();
    let ui = window(home);
    let app = &ui.app;
    assert_eq!(
        order(app),
        ["onedrive", "calendar", "activity", "chat", "teams", "calls"]
    );
    let fixed = app.global::<AppsStore>().get_rail_fixed();
    let shown = |k: &str| fixed.iter().find(|f| f.key == k).unwrap().shown;
    assert!(!shown("teams"));
    assert!(
        shown("chat"),
        "Chat is never hidden, whatever the file says"
    );
    assert!(on_rail(app, "Teams").is_none());
    assert!(on_rail(app, "Chat").is_some());
}

#[test]
fn auto_collapse_shows_icons_only_below_the_one_pane_width() {
    let home = Home::new("bar-auto");
    let dir = home.config_dir();
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "appearance");
    tall(app, 700.);
    let store = || app.global::<AppsStore>();
    // Off: a narrow window keeps the names.
    assert!(!store().get_icons_only());
    assert_eq!(store().get_rail_width(), 68.);

    press(app, "Auto collapse app bar");
    settle();
    assert!(store().get_auto_collapse());
    assert!(on_disk(&dir).auto_collapse);
    assert!(store().get_icons_only(), "700px is narrower than 800px");
    assert_eq!(store().get_rail_width(), 52.);
    assert_eq!(
        on_rail(app, "Activity").expect("Activity").size().width,
        52.
    );

    // Wide again: the names come back, the setting stays on.
    tall(app, 1000.);
    assert!(!store().get_icons_only());
    assert_eq!(store().get_rail_width(), 68.);
    assert!(store().get_auto_collapse());

    // Narrow, then off: back to full width.
    tall(app, 700.);
    assert_eq!(store().get_rail_width(), 52.);
    press(app, "Auto collapse app bar");
    settle();
    assert_eq!(store().get_rail_width(), 68.);
    assert!(!on_disk(&dir).auto_collapse);
}

#[test]
fn the_manual_collapse_still_wins_in_a_wide_window() {
    let ui = window(Home::new("bar-manual"));
    let app = &ui.app;
    let store = app.global::<AppsStore>();
    store.set_rail_collapsed(true);
    settle();
    assert!(store.get_icons_only());
    assert_eq!(store.get_rail_width(), 52.);
}

// -- The style's App bar (PR L1) --------------------------------------------------------------

/// The icons-only states sent to the engine since the last call, in order.
fn icons_sent(rx: &mut UnboundedReceiver<Cmd>) -> Vec<bool> {
    let mut v = Vec::new();
    while let Ok(c) = rx.try_recv() {
        if let Cmd::Apps(AppsCmd::RailCollapsed(on)) = c {
            v.push(on);
        }
    }
    v
}

fn look(app: &AppWindow, name: &str, arg: &str) {
    store(app).invoke_command(name.into(), arg.into());
    settle();
}

#[test]
fn the_app_bar_row_replaces_show_app_names() {
    let ui = window(Home::new("bar-look-row"));
    let app = &ui.app;
    open_page(app, "appearance");
    tall(app, 1200.);
    assert!(
        ElementHandle::find_by_accessible_label(app, "Show app names")
            .next()
            .is_none(),
        "the switch is gone"
    );
    // Auto collapse, the order and the hidden entries stay in Settings.
    assert!(control(app, "Auto collapse app bar").size().width > 0.);
    press(app, "Customize");
    let row = store(app)
        .get_look_values()
        .iter()
        .find(|r| r.key == "ab")
        .expect("the App bar row");
    assert_eq!(row.group, "Layout");
    assert_eq!(row.value, "side");
    assert!(checked(app, "App bar: Side"));
    press(app, "App bar: Top");
    assert!(app.global::<Shell>().get_bar_top());
    assert!(checked(app, "App bar: Top"));
    assert_eq!(store(app).get_look_trial_seconds(), 15);
    press(app, "App bar: Icons");
    assert!(!app.global::<Shell>().get_bar_top());
    assert!(checked(app, "App bar: Icons"));
}

#[test]
fn icons_reaches_the_engine_and_survives_a_restart() {
    let (tx, mut rx) = unbounded_channel();
    let ui = window_with(Home::new("bar-look-icons"), Some(tx), false);
    let app = &ui.app;
    // The first look sets the engine's state: Side, names shown.
    assert_eq!(icons_sent(&mut rx), [false]);
    look(app, "look-set", "ab=icons");
    assert_eq!(icons_sent(&mut rx), [true]);
    look(app, "look-keep", "");
    assert_eq!(
        icons_sent(&mut rx),
        Vec::<bool>::new(),
        "Keep changes nothing"
    );
    // The next start: the first look sends Icons.
    let (tx2, mut rx2) = unbounded_channel();
    let again = new_window();
    again.window().set_size(LogicalSize::new(1200., 800.));
    again.set_login_state("ready".into());
    install(
        &again,
        Some(tx2),
        env(
            &ui.home,
            &Log::default(),
            Arc::new(session::MemoryStore::default()),
        ),
    );
    assert_eq!(icons_sent(&mut rx2), [true]);
    assert!(!again.global::<Shell>().get_bar_top());
}

#[test]
fn a_collapse_press_survives_other_changes_and_revert_of_icons_undoes_it() {
    let (tx, mut rx) = unbounded_channel();
    let ui = window_with(Home::new("bar-look-trial"), Some(tx), false);
    let app = &ui.app;
    icons_sent(&mut rx);
    // A trial of something else sends nothing, so a Collapse press made meanwhile (the
    // engine's own state) stays through Revert and Keep.
    look(app, "look-set", "sh=4");
    look(app, "look-revert", "");
    look(app, "look-set", "ab=top");
    look(app, "look-keep", "");
    assert_eq!(icons_sent(&mut rx), Vec::<bool>::new());
    // A trial of Icons sets it, and Revert (or the timeout) puts the saved bar back.
    look(app, "look-set", "ab=icons");
    assert_eq!(icons_sent(&mut rx), [true]);
    look(app, "look-revert", "");
    assert_eq!(icons_sent(&mut rx), [false]);
    look(app, "look-set", "ab=icons");
    for _ in 0..15 {
        testing::mock_elapsed_time(Duration::from_secs(1));
    }
    assert_eq!(icons_sent(&mut rx), [true, false]);
}
