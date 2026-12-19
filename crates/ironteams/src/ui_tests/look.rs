//! The Look section, the 15-second trial with Keep and Revert, Back to default and Reset look
//! (docs/designs/ui-presets-release2.md, PR U1a), and the Customize sheet, Calm's tile and the
//! custom looks (PR U1b), driven through the real window. Settings is
//! installed with a temporary home, as in `settings.rs`; the trial's timer is moved on with
//! `testing::mock_elapsed_time`.

use super::settings::{Home, Ui, checked, control, open_page, store, window};
use super::themes::restart;
use super::*;
use crate::Theme;
use crate::backend::settings::Local;
use appearance::{StyleChanges, StyleChoice};
use std::time::Duration;

fn command(app: &AppWindow, name: &str, arg: &str) {
    store(app).invoke_command(name.into(), arg.into());
}

fn press(app: &AppWindow, label: &str) {
    control(app, label).invoke_accessible_default_action();
}

fn sizes(app: &AppWindow) -> crate::SizeTokens {
    app.global::<Theme>().get_sizes()
}

/// Lets `n` seconds of the trial pass, one tick at a time.
fn seconds(n: u64) {
    for _ in 0..n {
        testing::mock_elapsed_time(Duration::from_secs(1));
    }
}

fn saved(ui: &Ui) -> Option<StyleChoice> {
    Local::load(&ui.home.paths().config_dir).styles.choice
}

fn shape(n: u8) -> StyleChoice {
    StyleChoice {
        id: appearance::styles::CLASSIC_ID.into(),
        changes: StyleChanges {
            shape: Some(n),
            ..StyleChanges::default()
        },
    }
}

#[test]
fn the_look_section_shows_classic_as_the_look_drawn() {
    let ui = window(Home::new("look-section"));
    let app = &ui.app;
    open_page(app, "appearance");
    assert!(checked(app, "Look: Classic"));
    assert_eq!(store(app).get_look_status(), "Classic");
    assert!(!store(app).get_look_changed());
    assert_eq!(store(app).invoke_look_now(), "Now: Classic");
    // The tile of the look already drawn starts no trial.
    press(app, "Look: Classic");
    assert_eq!(store(app).get_look_trial_seconds(), 0);
}

#[test]
fn a_trial_reaches_the_main_window_and_an_open_popout_and_is_not_saved() {
    let ui = window(Home::new("look-trial"));
    let app = &ui.app;
    let cw = crate::ChatWindow::new().unwrap();
    crate::ui::popout::set_popout_for_test(cw.clone_strong());
    let classic = sizes(app);
    command(app, "look-set", "sh=4");
    assert_ne!(sizes(app), classic, "the trial is drawn");
    assert_eq!(
        cw.global::<Theme>().get_sizes(),
        sizes(app),
        "and in the popout"
    );
    assert_eq!(store(app).get_look_trial_seconds(), 15);
    assert!(store(app).get_look_changed());
    assert_eq!(store(app).invoke_look_now(), "Now: Classic (changed)");
    assert!(
        control(app, "Keep this look?").size().width > 0.,
        "the bar shows"
    );
    assert_eq!(saved(&ui), None, "a trial is never written");
}

#[test]
fn the_trial_goes_back_after_15_seconds() {
    let ui = window(Home::new("look-timeout"));
    let app = &ui.app;
    let classic = sizes(app);
    command(app, "look-set", "sh=4");
    seconds(14);
    assert_eq!(store(app).get_look_trial_seconds(), 1);
    assert_ne!(sizes(app), classic);
    seconds(1);
    assert_eq!(store(app).get_look_trial_seconds(), 0);
    assert_eq!(sizes(app), classic, "the saved look is back");
    assert!(!store(app).get_look_changed());
    assert_eq!(saved(&ui), None);
}

#[test]
fn each_change_starts_the_count_again() {
    let ui = window(Home::new("look-restart-count"));
    let app = &ui.app;
    let classic = sizes(app);
    command(app, "look-set", "sh=4");
    seconds(10);
    command(app, "look-set", "sp=2");
    assert_eq!(store(app).get_look_trial_seconds(), 15);
    seconds(14);
    assert_ne!(sizes(app), classic, "both changes are still tried");
    seconds(1);
    assert_eq!(sizes(app), classic);
}

#[test]
fn keep_saves_the_trial_and_it_survives_a_restart() {
    let ui = window(Home::new("look-keep"));
    let app = &ui.app;
    command(app, "look-set", "sh=4");
    let tried = sizes(app);
    press(app, "Keep");
    assert_eq!(store(app).get_look_trial_seconds(), 0);
    assert_eq!(saved(&ui), Some(shape(4)));
    seconds(15);
    assert_eq!(sizes(app), tried, "a kept look stays");
    let again = restart(&ui);
    assert_eq!(sizes(&again), tried, "the next start draws it");
}

#[test]
fn revert_puts_the_saved_look_back() {
    let ui = window(Home::new("look-revert"));
    let app = &ui.app;
    let classic = sizes(app);
    command(app, "look-set", "sh=4");
    press(app, "Revert");
    assert_eq!(sizes(app), classic);
    assert_eq!(store(app).get_look_trial_seconds(), 0);
    assert_eq!(saved(&ui), None);
}

#[test]
fn a_restart_during_a_trial_starts_with_the_saved_look() {
    let ui = window(Home::new("look-restart-trial"));
    let app = &ui.app;
    let classic = sizes(app);
    command(app, "look-set", "sh=4");
    let again = restart(&ui);
    assert_eq!(sizes(&again), classic);
    assert_eq!(store(&again).get_look_trial_seconds(), 0);
}

#[test]
fn a_bad_pair_or_a_theme_starts_no_trial() {
    let ui = window(Home::new("look-bad-pair"));
    let app = &ui.app;
    for pair in ["sh=9", "zz=1", "th=moss", "sh"] {
        command(app, "look-set", pair);
        assert_eq!(store(app).get_look_trial_seconds(), 0, "{pair}");
    }
}

#[test]
fn back_to_default_tries_classic_and_reset_look_saves_it() {
    let ui = window(Home::new("look-back"));
    let app = &ui.app;
    let classic = sizes(app);
    command(app, "look-set", "sh=4");
    command(app, "look-keep", "");
    assert_eq!(saved(&ui), Some(shape(4)));
    let kept = sizes(app);

    open_page(app, "appearance");
    assert!(!checked(app, "Look: Classic"), "Classic has changes on top");
    press(app, "Back to default");
    assert_eq!(sizes(app), classic, "Back to default draws Classic");
    assert_eq!(store(app).get_look_trial_seconds(), 15, "as a trial");
    press(app, "Keep");
    assert_eq!(saved(&ui).map(|c| c.changes), Some(StyleChanges::default()));

    command(app, "look-set", "sh=4");
    command(app, "look-keep", "");
    assert_eq!(sizes(app), kept);
    // The palette's Reset look: Classic at once, saved, no trial.
    command(app, "look-reset", "");
    assert_eq!(sizes(app), classic);
    assert_eq!(store(app).get_look_trial_seconds(), 0);
    assert_eq!(
        saved(&ui),
        Some(StyleChoice {
            id: appearance::styles::CLASSIC_ID.into(),
            changes: StyleChanges::default(),
        })
    );
    assert_eq!(store(app).get_notice(), "Look reset.");
}

#[test]
fn reset_look_ends_a_trial() {
    let ui = window(Home::new("look-reset-trial"));
    let app = &ui.app;
    let classic = sizes(app);
    command(app, "look-set", "sh=4");
    command(app, "look-reset", "");
    assert_eq!(store(app).get_look_trial_seconds(), 0);
    assert_eq!(sizes(app), classic);
    seconds(15);
    assert_eq!(sizes(app), classic);
}

/// Opens Settings > Appearance and presses Customize.
fn open_sheet(app: &AppWindow) {
    open_page(app, "appearance");
    press(app, "Customize");
}

fn custom(ui: &Ui) -> Vec<String> {
    Local::load(&ui.home.paths().config_dir)
        .styles
        .custom
        .into_iter()
        .map(|d| d.name)
        .collect()
}

#[test]
fn customize_opens_the_sheet_over_the_window_with_settings_closed() {
    let ui = window(Home::new("look-sheet-open"));
    let app = &ui.app;
    open_sheet(app);
    assert!(!store(app).get_open(), "Settings closes");
    assert!(store(app).get_look_sheet_open());
    // U1b's rows: Shape (corners, edges), Space (spacing), Layout (L4's chat list), More (motion,
    // tidy sizes).
    let keys: Vec<String> = store(app)
        .get_look_values()
        .iter()
        .map(|r| format!("{} {}", r.key, r.group))
        .collect();
    assert_eq!(
        keys,
        ["sh Shape", "ed ", "sp Space", "lr Layout", "mo More", "nz "]
    );
    assert!(checked(app, "Corners: Classic"));
    assert!(checked(app, "Edges: Classic"));
    assert!(checked(app, "Tidy sizes: Off"));
    assert!(checked(app, "Look: Classic"));
    assert!(control(app, "Look: Calm").size().width > 0.);
    // A step tries its value.
    press(app, "Corners: Round");
    assert_eq!(store(app).get_look_trial_seconds(), 15);
    assert!(checked(app, "Corners: Round"));
}

#[test]
fn closing_the_sheet_during_a_trial_reverts_and_after_keep_does_not() {
    let ui = window(Home::new("look-sheet-close"));
    let app = &ui.app;
    let classic = sizes(app);
    open_sheet(app);
    press(app, "Spacing: Roomy");
    assert_ne!(sizes(app), classic);
    // The close button and Esc send this.
    command(app, "look-sheet-close", "");
    assert!(!store(app).get_look_sheet_open());
    assert_eq!(sizes(app), classic, "closing reverts the trial");
    assert_eq!(store(app).get_look_trial_seconds(), 0);

    open_sheet(app);
    press(app, "Spacing: Roomy");
    let roomy = sizes(app);
    press(app, "Keep");
    command(app, "look-sheet-close", "");
    assert_eq!(sizes(app), roomy, "a kept look stays");
    assert_eq!(saved(&ui).and_then(|c| c.changes.spacing), Some(2));

    // Opening Settings closes the sheet and reverts a trial.
    open_sheet(app);
    press(app, "Spacing: Tight");
    open_page(app, "appearance");
    assert!(!store(app).get_look_sheet_open());
    assert_eq!(sizes(app), roomy);
}

#[test]
fn a_change_shows_changed_and_go_back_clears_it() {
    let ui = window(Home::new("look-go-back"));
    let app = &ui.app;
    let classic = sizes(app);
    open_sheet(app);
    press(app, "Edges: Lines");
    assert_eq!(store(app).invoke_look_now(), "Now: Classic (changed)");
    press(app, "Go back to Classic");
    assert!(!store(app).get_look_changed());
    assert_eq!(store(app).invoke_look_now(), "Now: Classic");
    assert_eq!(sizes(app), classic);
}

#[test]
fn calm_is_tried_from_its_tile_and_offers_its_theme_only_when_asked() {
    let ui = window(Home::new("look-calm"));
    let app = &ui.app;
    open_page(app, "appearance");
    let theme = store(app).get_theme_active();
    press(app, "Look: Calm");
    assert_eq!(store(app).get_look_status(), "Calm");
    assert_eq!(store(app).get_look_trial_seconds(), 15);
    assert_eq!(app.global::<Theme>().get_motion_pct(), 60, "Calm is calmer");
    assert_eq!(
        store(app).get_theme_active(),
        theme,
        "the theme is not changed"
    );
    assert_eq!(store(app).get_look_suggest_theme(), "builtin:moss");
    press(app, "Use Moss too");
    assert_eq!(store(app).get_theme_active(), "builtin:moss");
    assert_eq!(store(app).get_look_suggest_theme(), "", "Moss is drawn now");
    press(app, "Keep");
    press(app, "Look: Classic");
    assert_eq!(app.global::<Theme>().get_motion_pct(), 100);
}

#[test]
fn another_look_over_unsaved_changes_asks_once() {
    let ui = window(Home::new("look-pick-ask"));
    let app = &ui.app;
    open_sheet(app);
    press(app, "Corners: Square");
    press(app, "Look: Calm");
    assert_eq!(store(app).get_look_pick_ask(), "builtin:calm");
    assert_eq!(
        store(app).get_look_status(),
        "Classic",
        "nothing is picked yet"
    );
    press(app, "Cancel");
    assert_eq!(store(app).get_look_pick_ask(), "");
    assert!(store(app).get_look_changed(), "the changes stay");
    press(app, "Look: Calm");
    press(app, "Switch anyway");
    assert_eq!(store(app).get_look_status(), "Calm");
    assert_eq!(store(app).get_look_pick_ask(), "");
}

#[test]
fn save_as_my_own_asks_for_a_name_and_keeps_names_unique() {
    let ui = window(Home::new("look-save-as"));
    let app = &ui.app;
    open_sheet(app);
    press(app, "Corners: Round");
    press(app, "Save as my own");
    assert_eq!(store(app).get_look_ask(), "save");
    command(app, "look-save-as", "");
    assert_eq!(store(app).get_look_ask_error(), "name-empty");
    assert_eq!(store(app).get_look_ask(), "save", "the dialog stays");
    command(app, "look-save-as", "Mine");
    assert_eq!(store(app).get_look_ask(), "");
    assert_eq!(store(app).get_look_status(), "Mine");
    assert!(!store(app).get_look_changed());
    assert_eq!(
        store(app).get_look_trial_seconds(),
        0,
        "saving keeps the look"
    );
    assert!(store(app).get_look_custom());
    assert!(checked(app, "Look: Mine"));
    assert_eq!(custom(&ui), ["Mine"]);

    press(app, "Spacing: Roomy");
    command(app, "look-save-as", "Mine");
    command(app, "look-save-as", "classic");
    assert_eq!(custom(&ui), ["Mine", "Mine (2)", "classic (2)"]);
}

#[test]
fn a_custom_look_is_renamed_and_deleted() {
    let ui = window(Home::new("look-rename-delete"));
    let app = &ui.app;
    open_sheet(app);
    press(app, "Corners: Round");
    command(app, "look-save-as", "Mine");
    let shape = sizes(app);
    press(app, "Rename");
    assert_eq!(store(app).get_look_ask(), "rename");
    assert_eq!(store(app).get_look_ask_name(), "Mine");
    let id = store(app).get_look_active_id();
    command(app, "look-rename", &format!("{id}\u{1f}Ours"));
    assert_eq!(custom(&ui), ["Ours"]);
    assert_eq!(store(app).get_look_status(), "Ours");
    assert_eq!(sizes(app), shape);

    press(app, "Delete");
    assert_eq!(store(app).get_look_ask(), "delete");
    command(app, "look-delete", &id);
    assert!(custom(&ui).is_empty());
    assert_eq!(store(app).get_look_status(), "Classic");
    assert_eq!(
        saved(&ui).map(|c| c.id),
        Some(appearance::styles::CLASSIC_ID.into())
    );
}

#[test]
fn sentences_replace_the_pickers_under_high_contrast_and_reduce_motion() {
    let ui = window(Home::new("look-notes"));
    let app = &ui.app;
    let note = |key: &str| {
        store(app)
            .get_look_values()
            .iter()
            .find(|r| r.key == key)
            .map(|r| r.note.to_string())
            .unwrap_or_default()
    };
    assert_eq!(note("ed"), "");
    assert_eq!(note("mo"), "");
    command(app, "high-contrast", "on");
    command(app, "reduced-motion", "on");
    assert_eq!(
        note("ed"),
        "High contrast draws lines with every look except Classic"
    );
    assert_eq!(note("mo"), "Animations are off in Accessibility");
    store(app).set_look_sheet_open(true);
    assert_eq!(
        ElementHandle::find_by_accessible_label(app, "Edges: Lines").count(),
        0,
        "no picker"
    );
    assert!(
        ElementHandle::find_by_accessible_label(
            app,
            "High contrast draws lines with every look except Classic"
        )
        .next()
        .is_some()
    );
}

/// The bar of a look being tried never covers the Customize sheet: while the sheet is open the
/// sheet draws it, inside its edges, under the title and above the tiles (two lines when one does
/// not fit), at 900 and 1920 px in both directions; with the sheet closed the window draws it.
#[test]
fn the_trial_bar_never_covers_the_customize_sheet() {
    let ui = window(Home::new("look-bar-sheet"));
    let app = &ui.app;
    type Rect = (f32, f32, f32, f32);
    let rect = |e: &ElementHandle| -> Rect {
        let (p, s) = (e.absolute_position(), e.size());
        (p.x, p.y, p.x + s.width, p.y + s.height)
    };
    let all = |ty: &str| -> Vec<Rect> {
        ElementHandle::find_by_element_type_name(app, ty)
            .map(|e| rect(&e))
            .collect()
    };
    for rtl in [false, true] {
        app.global::<Theme>().set_rtl(rtl);
        for width in [900., 1920.] {
            let what = format!("{width} px, rtl {rtl}");
            app.window().set_size(LogicalSize::new(width, 800.));
            open_sheet(app);
            press(app, "Spacing: Roomy");
            let first_tile = rect(&control(app, "Look: Classic"));
            let (sheets, bars) = (all("LookSheet"), all("LookTrialBar"));
            assert_eq!((sheets.len(), bars.len()), (1, 1), "{what}");
            let (sheet, bar) = (sheets[0], bars[0]);
            assert!(
                bar.0 >= sheet.0 && bar.2 <= sheet.2 && bar.1 >= sheet.1 && bar.3 <= sheet.3,
                "{what}: the bar {bar:?} is inside the sheet {sheet:?}"
            );
            let close = ElementHandle::find_by_accessible_label(app, "Close")
                .map(|e| rect(&e))
                .find(|r| r.0 >= sheet.0 && r.2 <= sheet.2)
                .expect("the sheet's close button");
            assert!(bar.1 >= close.3, "{what}: under the title row");
            assert!(bar.3 <= first_tile.1, "{what}: above the tiles");
            command(app, "look-sheet-close", "");

            // With the sheet closed the window draws the bar.
            command(app, "look-set", "sp=2");
            for _ in 0..3 {
                testing::mock_elapsed_time(Duration::from_millis(16));
            }
            assert_eq!(all("LookSheet").len(), 0, "{what}");
            assert_eq!(all("LookTrialBar").len(), 1, "{what}");
            command(app, "look-revert", "");
        }
    }
}

/// PR L4's row: "Chat list" tries Cards, which every window draws from `Theme.layout.list-cards`,
/// and Keep saves it; Lines is today's list.
#[test]
fn the_chat_list_row_tries_cards_and_keep_saves_them() {
    let ui = window(Home::new("look-list-rows"));
    let app = &ui.app;
    let cards = || app.global::<Theme>().get_layout().list_cards;
    // Tall enough that every row of the sheet is in view.
    app.window().set_size(LogicalSize::new(1280., 1600.));
    open_sheet(app);
    assert!(checked(app, "Chat list: Lines"));
    assert!(!cards());

    press(app, "Chat list: Cards");
    assert_eq!(store(app).get_look_trial_seconds(), 15);
    assert!(checked(app, "Chat list: Cards"));
    assert!(cards());
    press(app, "Keep");
    assert_eq!(
        saved(&ui).expect("a kept look").changes.list_rows,
        Some(appearance::styles::ListRows::Cards)
    );

    press(app, "Chat list: Lines");
    assert!(!cards());
    assert!(checked(app, "Chat list: Lines"));
}
