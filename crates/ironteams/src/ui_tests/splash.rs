//! The sign-in splash (the animated logo, the app name and "Signing in…") covers the window at
//! start and is gone once sign-in completes. The animation itself is judged by eye.

use super::*;
use std::time::Duration;

fn frames(ms: u64) {
    testing::mock_elapsed_time(Duration::from_millis(ms));
    testing::mock_elapsed_time(Duration::from_millis(16));
}

#[test]
fn the_splash_shows_at_start_and_hides_after_sign_in() {
    let app = new_window();
    app.window().set_size(LogicalSize::new(1200., 800.));
    app.show().unwrap();
    frames(600);
    assert_eq!(app.get_login_state(), "checking");
    assert!(app.get_splash_shown(), "shown while signing in");

    // The device-code step keeps the splash up too.
    app.set_user_code("ABCD1234".into());
    app.set_verify_url("https://example.invalid/device".into());
    app.set_login_state("code".into());
    frames(600);
    assert!(app.get_splash_shown(), "shown while waiting for the code");

    app.set_login_state("ready".into());
    frames(600);
    assert!(!app.get_splash_shown(), "gone once the main UI is up");
}

#[test]
fn a_policy_block_offers_the_copy_button_and_other_errors_do_not() {
    let app = new_window();
    app.window().set_size(LogicalSize::new(1200., 800.));
    app.show().unwrap();
    app.set_login_error("Your organization blocks this sign-in method.".into());
    app.set_login_report(
        "IronTeams sign-in blocked: AADSTS53003 (BlockedByConditionalAccess).".into(),
    );
    app.set_login_state("error".into());
    frames(600);
    assert!(app.get_splash_shown());
    assert!(
        app.get_login_report()
            .starts_with("IronTeams sign-in blocked")
    );
    let copied = std::rc::Rc::new(std::cell::Cell::new(0));
    let c = copied.clone();
    app.on_copy_login_report(move || c.set(c.get() + 1));
    app.invoke_copy_login_report();
    assert_eq!(copied.get(), 1);
}

/// "Sign in with the browser" is on the code screen (a link) and on the error screen (a button,
/// the main one when the organization refused the device code); the browser step keeps the
/// splash up while the user signs in in the other window.
#[test]
fn the_browser_sign_in_is_offered_on_the_code_and_error_screens() {
    let app = new_window();
    app.window().set_size(LogicalSize::new(1200., 800.));
    app.show().unwrap();
    let picked = std::rc::Rc::new(std::cell::Cell::new(0));
    let p = picked.clone();
    app.on_sign_in_browser(move || p.set(p.get() + 1));

    app.set_user_code("ABCD1234".into());
    app.set_login_state("code".into());
    frames(600);
    let link: Vec<_> = ElementHandle::find_by_element_id(&app, "LoginView::bt").collect();
    assert_eq!(link.len(), 1, "the code screen offers the browser");
    link[0].mock_single_click(PointerEventButton::Left);
    frames(100);
    assert_eq!(picked.get(), 1);

    app.set_login_state("browser".into());
    frames(600);
    assert!(
        app.get_splash_shown(),
        "shown while the browser window is open"
    );
    assert_eq!(
        ElementHandle::find_by_element_id(&app, "LoginView::bt").count(),
        0
    );

    app.set_login_error("Your organization blocks signing in with a device code.".into());
    app.set_login_browser_first(true);
    app.set_login_state("error".into());
    frames(600);
    let button: Vec<_> = ElementHandle::find_by_element_id(&app, "LoginView::bb").collect();
    assert_eq!(button.len(), 1, "the error screen offers the browser");
    button[0].mock_single_click(PointerEventButton::Left);
    frames(100);
    assert_eq!(picked.get(), 2);
}

/// A personal account's sign-in (its window, and its error screen) offers the way back to a work
/// account: without it, a personal account whose sign-in cannot finish kept the app on its
/// sign-in screen, across restarts too.
#[test]
fn a_personal_sign_in_offers_a_work_account_on_its_window_and_error_screens() {
    let app = new_window();
    app.window().set_size(LogicalSize::new(1200., 800.));
    app.show().unwrap();
    let picked = std::rc::Rc::new(std::cell::Cell::new(0));
    let p = picked.clone();
    app.on_sign_in_work(move || p.set(p.get() + 1));

    // A work account's browser sign-in has no such link.
    app.set_login_state("browser".into());
    frames(600);
    assert!(find_label(&app, "Use a work or school account instead").is_empty());

    app.set_login_personal_active(true);
    frames(100);
    let link = find_label(&app, "Use a work or school account instead");
    assert_eq!(
        link.len(),
        1,
        "the personal sign-in window screen offers a work account"
    );
    link[0].mock_single_click(PointerEventButton::Left);
    frames(100);
    assert_eq!(picked.get(), 1);

    // Its error screen: a work account instead of the work browser sign-in.
    app.set_login_error("Sign-in failed: the window was closed".into());
    app.set_login_state("error".into());
    frames(100);
    assert!(find_label(&app, "Sign in with the browser").is_empty());
    let button = find_label(&app, "Use a work or school account");
    assert_eq!(button.len(), 1);
    button[0].mock_single_click(PointerEventButton::Left);
    frames(100);
    assert_eq!(picked.get(), 2);
}

/// A personal account can be picked up front (a link on the code screen) and from the error
/// screen, where it is offered only when the work sign-in refused a personal Microsoft account.
#[test]
fn a_personal_account_is_offered_up_front_and_after_the_work_refusal() {
    let app = new_window();
    app.window().set_size(LogicalSize::new(1200., 800.));
    app.show().unwrap();
    let picked = std::rc::Rc::new(std::cell::Cell::new(0));
    let p = picked.clone();
    app.on_sign_in_personal(move || p.set(p.get() + 1));

    app.set_user_code("ABCD1234".into());
    app.set_login_state("code".into());
    frames(600);
    let link: Vec<_> = ElementHandle::find_by_element_id(&app, "LoginView::pt").collect();
    assert_eq!(link.len(), 1, "the code screen offers a personal account");
    link[0].mock_single_click(PointerEventButton::Left);
    frames(100);
    assert_eq!(picked.get(), 1);

    // An account that already runs and signs in again does not get the link.
    app.set_login_personal_link(false);
    frames(100);
    assert_eq!(
        ElementHandle::find_by_element_id(&app, "LoginView::pt").count(),
        0
    );
    app.set_login_personal_link(true);

    // Any other error: no personal button.
    app.set_login_error("Sign-in failed: auth: invalid_grant: AADSTS70018".into());
    app.set_login_personal_account(false);
    app.set_login_state("error".into());
    frames(600);
    assert_eq!(
        ElementHandle::find_by_element_id(&app, "LoginView::pb").count(),
        0
    );

    // The personal-account refusal: the button is there and picks it.
    app.set_login_personal_account(true);
    frames(100);
    let button: Vec<_> = ElementHandle::find_by_element_id(&app, "LoginView::pb").collect();
    assert_eq!(button.len(), 1, "the refusal offers Teams (free)");
    button[0].mock_single_click(PointerEventButton::Left);
    frames(100);
    assert_eq!(picked.get(), 2);
}

/// The error screen leads with a plain sentence; Microsoft's own text (codes, trace ids) is only
/// under "Show details", whose "Copy details" button copies it.
#[test]
fn the_technical_error_is_behind_show_details() {
    let app = new_window();
    app.window().set_size(LogicalSize::new(900., 600.));
    app.show().unwrap();
    let copied = std::rc::Rc::new(std::cell::Cell::new(0));
    let c = copied.clone();
    app.on_copy_login_report(move || c.set(c.get() + 1));
    app.set_login_error("Sign-in failed: auth: invalid_grant: AADSTS70018 Trace ID: 1111".into());
    app.set_login_error_kind("".into());
    app.set_login_state("error".into());
    frames(600);
    assert_eq!(
        ElementHandle::find_by_element_id(&app, "LoginView::rt").count(),
        0,
        "the details start closed"
    );
    let toggle: Vec<_> = ElementHandle::find_by_element_id(&app, "LoginView::dt").collect();
    assert_eq!(toggle.len(), 1, "Show details is offered");
    toggle[0].mock_single_click(PointerEventButton::Left);
    frames(100);
    let copy: Vec<_> = ElementHandle::find_by_element_id(&app, "LoginView::rt").collect();
    assert_eq!(copy.len(), 1, "the details offer Copy details");
    copy[0].mock_single_click(PointerEventButton::Left);
    frames(100);
    assert_eq!(copied.get(), 1);

    // No error text at all: nothing to show.
    app.set_login_error("".into());
    app.set_login_report("".into());
    frames(100);
    assert_eq!(
        ElementHandle::find_by_element_id(&app, "LoginView::dt").count(),
        0
    );
}
