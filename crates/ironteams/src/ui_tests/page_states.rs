//! What the Calls page and the Teams page show when a list is empty or failed to load: a title, a
//! line of help and a way out (clear a filter, try again), not a bare line of text.

use super::*;
use crate::{CallsPageStore, TeamsStore};
use i_slint_backend_testing::AccessibleRole;

fn window() -> AppWindow {
    testing::init_no_event_loop();
    let app = AppWindow::new().unwrap();
    app.window().set_size(LogicalSize::new(1200., 800.));
    app.set_login_state("ready".into());
    app.show().unwrap();
    app
}

fn button(app: &AppWindow, name: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(app, name)
        .find(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .unwrap_or_else(|| panic!("no button {name:?}"))
}

fn calls_page() -> (AppWindow, Log) {
    let app = window();
    let log = Log::default();
    let l = log.clone();
    app.global::<CallsPageStore>()
        .on_command(move |n, a| l.borrow_mut().push(format!("{n} {a}")));
    let cp = app.global::<CallsPageStore>();
    cp.set_available(true);
    app.set_view("calls".into());
    (app, log)
}

#[test]
fn a_call_history_that_failed_to_load_offers_to_try_again() {
    let (app, log) = calls_page();
    let cp = app.global::<CallsPageStore>();
    cp.set_error("Your call history could not be loaded.".into());
    assert!(!find_label(&app, "Your call history could not be loaded.").is_empty());
    click(&button(&app, "Try again"));
    assert_eq!(log.borrow().last().unwrap(), "open ");
}

#[test]
fn an_empty_filter_of_the_call_history_can_go_back_to_all_calls() {
    let (app, log) = calls_page();
    let cp = app.global::<CallsPageStore>();
    cp.set_filter("missed".into());
    assert!(!find_label(&app, "No missed calls").is_empty());
    click(&button(&app, "Show all calls"));
    assert_eq!(log.borrow().last().unwrap(), "filter all");
    // With every call shown, an empty history only says what will show up.
    cp.set_filter("all".into());
    assert!(!find_label(&app, "No calls yet").is_empty());
    assert!(find_label(&app, "Show all calls").is_empty());
}

#[test]
fn missed_calls_are_not_drawn_in_the_error_colour() {
    // The name of a missed call is text: it takes the text variant of the danger colour.
    let src = include_str!("../../ui/pages/calls_page.slint");
    assert!(src.contains("root.item.missed ? Theme.danger-text : Theme.fg;"));
    assert!(src.contains("root.item.missed ? Theme.danger-text : Theme.fg-subtle;"));
}

#[test]
fn a_teams_page_error_can_be_retried_and_dismissed() {
    let app = window();
    let log = Log::default();
    let l = log.clone();
    let t = app.global::<TeamsStore>();
    t.on_command(move |n, a| l.borrow_mut().push(format!("{n} {a}")));
    t.set_open(true);
    t.set_error("Could not load your teams.".into());
    assert!(!find_label(&app, "Error: Could not load your teams.").is_empty());
    click(&button(&app, "Try again"));
    assert_eq!(log.borrow().last().unwrap(), "refresh ");
    click(&button(&app, "Dismiss"));
    assert!(find_label(&app, "Error: Could not load your teams.").is_empty());
    // A new message shows again.
    t.set_error("Another problem.".into());
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
    assert!(!find_label(&app, "Error: Another problem.").is_empty());
}

#[test]
fn a_teams_page_with_no_teams_says_so() {
    let app = window();
    let t = app.global::<TeamsStore>();
    t.set_open(true);
    t.set_loading(false);
    assert!(!find_label(&app, "You are not in any team yet").is_empty());
    assert!(find_label(&app, "Clear filters").is_empty());
    t.set_filter("owned".into());
    assert!(!find_label(&app, "No teams match").is_empty());
    assert!(find_label(&app, "You are not in any team yet").is_empty());
    assert!(!find_label(&app, "Clear filters").is_empty());
}
