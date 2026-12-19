//! The Look section, the 15-second trial with Keep and Revert, Back to default and Reset look,
//! driven through the real window (docs/designs/ui-presets-release2.md, PR U1a). Settings is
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
