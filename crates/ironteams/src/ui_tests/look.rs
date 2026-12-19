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
    // U1b's rows: Shape (corners, edges), Space (spacing, and L3's list width and header), Layout
    // (L1's app bar, L2's message box, L4's chat list), L5's Text (messages), More (motion, tidy
    // sizes).
    let keys: Vec<String> = store(app)
        .get_look_values()
        .iter()
        .map(|r| format!("{} {}", r.key, r.group))
        .collect();
    assert_eq!(
        keys,
        [
            "sh Shape",
            "ed ",
            "sp Space",
            "lw ",
            "hd ",
            "ab Layout",
            "mb ",
            "lr ",
            "ms Text",
            "mo More",
            "nz "
        ]
    );
    assert!(checked(app, "Corners: Classic"));
    assert!(checked(app, "Message box: Bar"));
    assert!(checked(app, "Messages: Bubbles"));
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

// --- Sharing (PR U2): Copy look, Import of a look line ---

const MY_CALM: &str =
    "ironteams-style:1:My calm:sh=3;sp=2;ed=lines;mo=0;nz=1;hd=slim;ms=flat;th=moss";

#[test]
fn import_of_a_look_line_tries_it_under_its_name_and_keep_saves_it() {
    let ui = window(Home::new("look-import"));
    let app = &ui.app;
    let classic = sizes(app);
    open_page(app, "appearance");
    let st = store(app);
    st.set_import_look(true);
    st.set_import_open(true);
    command(app, "look-import", MY_CALM);
    assert!(!st.get_import_open(), "the dialog closes");
    assert_ne!(sizes(app), classic, "the look is tried on the window");
    assert_eq!(st.get_look_trial_seconds(), 15);
    assert_eq!(st.get_look_trial_name(), "My calm");
    assert_eq!(st.invoke_look_now(), "Now: My calm");
    assert!(!checked(app, "Look: Classic"), "no tile is the look drawn");
    assert_eq!(st.get_look_ignored_keys(), "");
    assert_eq!(st.get_look_suggest_theme(), "builtin:moss");
    assert_eq!(saved(&ui), None, "nothing is saved until Keep");
    assert!(custom(&ui).is_empty());

    let tried = sizes(app);
    command(app, "look-keep", "");
    assert_eq!(custom(&ui), ["My calm"], "saved as a custom look");
    let choice = saved(&ui).expect("saved");
    assert!(choice.id.starts_with("custom:"), "{}", choice.id);
    assert!(choice.changes.is_empty());
    assert_eq!(sizes(app), tried, "the look stays");
    assert_eq!(st.get_look_trial_seconds(), 0);
    assert_eq!(st.get_look_trial_name(), "");
    assert_eq!(restart(&ui).global::<Theme>().get_sizes(), tried);
}

#[test]
fn import_lists_unknown_keys_and_bad_values_and_revert_drops_them() {
    let ui = window(Home::new("look-import-unknown"));
    let app = &ui.app;
    let classic = sizes(app);
    command(
        app,
        "look-import",
        "ironteams-style:1:Later:sh=4;zz=1;mo=9;th=nope",
    );
    let st = store(app);
    assert_eq!(st.get_look_trial_seconds(), 15, "the known keys are tried");
    assert_ne!(sizes(app), classic);
    assert_eq!(st.get_look_ignored_keys(), "zz, th=nope, mo=9");
    assert_eq!(
        st.get_look_suggest_theme(),
        "",
        "a theme that is not built in is left out"
    );
    command(app, "look-revert", "");
    assert_eq!(sizes(app), classic);
    assert_eq!(st.get_look_ignored_keys(), "");
    assert_eq!(st.get_look_trial_name(), "");
    assert!(custom(&ui).is_empty());
}

#[test]
fn a_look_line_that_cannot_be_read_shows_one_sentence_and_applies_nothing() {
    let ui = window(Home::new("look-import-bad"));
    let app = &ui.app;
    let classic = sizes(app);
    open_page(app, "appearance");
    let st = store(app);
    st.set_import_look(true);
    st.set_import_open(true);
    for (line, code, sentence) in [
        (
            "ironteams-style:1:Bad:sh",
            "bad-keys",
            "This look line is damaged; its values cannot be read.",
        ),
        (
            "not a line",
            "not-a-style",
            "This is not an IronTeams look line.",
        ),
        (
            "ironteams-style:2:Later:sh=1",
            "look-version",
            "This look line comes from a newer IronTeams.",
        ),
        (
            "ironteams-style:1: :sh=1",
            "look-name-empty",
            "The look has no name.",
        ),
    ] {
        command(app, "look-import", line);
        assert_eq!(st.get_editor_error(), code, "{line}");
        assert_eq!(st.invoke_share_error(code.into()), sentence, "{line}");
        assert!(st.get_import_open(), "{line}: the dialog stays open");
        assert_eq!(st.get_look_trial_seconds(), 0, "{line}: nothing is tried");
        assert_eq!(sizes(app), classic, "{line}");
    }
    let long = format!("ironteams-style:1:Long:sh=1;{}", "x=1;".repeat(80));
    command(app, "look-import", &long);
    assert_eq!(st.get_editor_error(), "look-too-long");
    assert_eq!(saved(&ui), None);
    assert!(custom(&ui).is_empty());
}

#[test]
fn the_import_box_takes_a_theme_line_and_a_look_line() {
    const THEME: &str = "ironteams-theme:1:Night shift:#1d2b45,#e6ecf5,#2f4a75,#ffffff,#1c2430,#2f6fd6,#1f57b8,#d93f3f";
    let ui = window(Home::new("look-import-both"));
    let app = &ui.app;
    open_page(app, "appearance");
    let st = store(app);
    // A theme line in the look's Import opens the theme's import preview.
    command(app, "look-import", THEME);
    assert!(st.get_editor_open());
    assert_eq!(st.get_editor_mode(), "import");
    assert_eq!(st.get_editor_name(), "Night shift");
    assert_eq!(st.get_look_trial_seconds(), 0);
    command(app, "editor-cancel", "");
    // A look line in the theme's Import is tried on the window.
    command(app, "theme-import", MY_CALM);
    assert!(!st.get_editor_open());
    assert_eq!(st.get_look_trial_seconds(), 15);
    assert_eq!(st.get_look_trial_name(), "My calm");
}

#[test]
fn copy_look_puts_the_line_of_the_look_drawn_on_the_clipboard() {
    let ui = window(Home::new("look-copy"));
    let app = &ui.app;
    command(app, "look-set", "sh=4");
    open_page(app, "appearance");
    press(app, "Copy look");
    assert_eq!(store(app).get_notice(), "Look copied.");
    let line = ui
        .log
        .borrow()
        .iter()
        .find_map(|l| l.strip_prefix("copy ").map(str::to_string))
        .expect("a line was copied");
    assert!(
        line.starts_with("ironteams-style:1:Classic:sh=4;"),
        "{line}"
    );
    // The line is one Import accepts, and draws the same look.
    let tried = sizes(app);
    command(app, "look-revert", "");
    command(app, "look-import", &line);
    assert_eq!(store(app).get_editor_error(), "");
    assert_eq!(sizes(app), tried);
}

/// PR L3's rows: List width sets the shell's default width and drag limits, Header slims the chat
/// headers; both are tried, and kept with Keep.
#[test]
fn list_width_and_header_are_tried_from_the_sheet_and_kept() {
    let ui = window(Home::new("look-list-header"));
    let app = &ui.app;
    let shell = || {
        let sh = app.global::<crate::Shell>();
        (sh.get_list_default(), sh.get_list_min(), sh.get_list_max())
    };
    let headers = || {
        let s = sizes(app);
        (
            s.size_header_pane,
            s.size_header_column,
            s.size_header_column_plain,
        )
    };
    open_sheet(app);
    assert!(checked(app, "List width: Medium"));
    assert!(checked(app, "Header: Tall"));
    assert_eq!(shell(), (320., 220., 600.));
    assert_eq!(headers(), (60., 60., 52.));

    press(app, "List width: Narrow");
    assert_eq!(store(app).get_look_trial_seconds(), 15);
    assert_eq!(shell(), (260., 220., 360.));
    press(app, "List width: Wide");
    assert_eq!(shell(), (400., 300., 600.));
    press(app, "Header: Slim");
    assert!(checked(app, "Header: Slim"));
    assert!(app.global::<Theme>().get_layout().header_slim);
    assert_eq!(headers(), (44., 44., 44.));
    press(app, "Keep");
    let kept = saved(&ui).expect("a kept look");
    assert_eq!(
        (kept.changes.list_width, kept.changes.header),
        (
            Some(appearance::styles::ListWidth::Wide),
            Some(appearance::styles::Header::Slim)
        )
    );

    // Back to today's values.
    press(app, "Header: Tall");
    press(app, "List width: Medium");
    assert_eq!(shell(), (320., 220., 600.));
    assert_eq!(headers(), (60., 60., 52.));
    assert!(!app.global::<Theme>().get_layout().header_slim);
}

/// The sheet's tiles and rows scroll in the shortest window (560 px high) while a look is tried:
/// the last row comes into view, inside the sheet, and the title, the Keep/Revert bar and the foot
/// stay where they are.
#[test]
fn the_sheet_scrolls_to_its_last_row_in_the_shortest_window() {
    let ui = window(Home::new("look-sheet-scroll"));
    let app = &ui.app;
    type Rect = (f32, f32, f32, f32);
    let rect = |e: &ElementHandle| -> Rect {
        let (p, s) = (e.absolute_position(), e.size());
        (p.x, p.y, p.x + s.width, p.y + s.height)
    };
    let frames = || {
        for _ in 0..10 {
            testing::mock_elapsed_time(Duration::from_millis(16));
        }
    };
    app.window().set_size(LogicalSize::new(1280., 560.));
    open_sheet(app);
    // Roomy makes every row taller, and the trial adds the bar under the title.
    press(app, "Spacing: Roomy");
    frames();
    let last = store(app).get_look_values().iter().last().expect("rows");
    let step = last.steps.iter().last().expect("steps");
    let label = format!("{}: {}", last.label, step.l);
    // Controls scrolled out of the body are not found.
    let found = || {
        ElementHandle::find_by_accessible_label(app, &label)
            .find(|e| e.size().height > 0.)
            .map(|e| rect(&e))
    };
    let sheet = rect(
        &ElementHandle::find_by_element_type_name(app, "LookSheet")
            .next()
            .expect("the sheet"),
    );
    let body = rect(
        &ElementHandle::find_by_element_id(app, "LookSheet::body")
            .next()
            .expect("the sheet's body"),
    );
    // The tops of the title's close button, the bar's Keep and the foot's link (the bar's count
    // goes on, so only where things are is compared).
    let pinned = || {
        let close = ElementHandle::find_by_accessible_label(app, "Close")
            .map(|e| rect(&e))
            .find(|r| r.0 >= sheet.0 && r.2 <= sheet.2)
            .expect("the sheet's close button");
        let keep = rect(&control(app, "Keep"));
        let foot = rect(&control(app, "Back to default"));
        (close.1, keep.1, foot.1, foot.3)
    };
    let before = pinned();
    assert!(sheet.3 <= 560.5, "the sheet ends at the window's bottom");
    assert!(before.1 < body.1, "the bar is above the body");
    assert!(body.3 <= before.2, "the foot is under the body");
    assert!(before.3 <= sheet.3 + 0.5, "the foot is inside the sheet");
    assert!(
        found().is_none_or(|r| r.3 > body.3 + 0.5),
        "{label} starts out of sight, past {body:?}: {:?}",
        found()
    );

    let middle = LogicalPosition::new((body.0 + body.2) / 2., (body.1 + body.3) / 2.);
    for _ in 0..5 {
        app.window().dispatch_event(WindowEvent::PointerScrolled {
            position: middle,
            delta_x: 0.,
            delta_y: -400.,
        });
        frames();
    }
    let row = found().unwrap_or_else(|| panic!("{label} is reachable"));
    assert!(
        row.1 >= body.1 - 0.5 && row.3 <= body.3 + 0.5,
        "{label} {row:?} is inside the body {body:?}"
    );
    assert_eq!(pinned(), before, "the title, the bar and the foot stay");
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
