//! Settings and the profile menu driven through the real window (plans/settings-and-platform.md
//! X1, X2.1; chat plan 9.1, 9.3, 9.9; activity plan A1.5). Each test gets its own temporary
//! IRONTEAMS_HOME-style directory (`<tmp>/config`, `data`, `cache`), an in-memory token store and
//! hooks that only record what they were asked to do. There is no engine and no async runtime
//! here, so nothing can reach the network.

use super::*;
use crate::backend::ringtone::RingtoneChoice;
use crate::backend::settings::{DeviceLists, Local, ServerData};
use crate::ui::settings::{
    AddKind, AddProgress, AddSession, Autostart, Hooks, MicPoll, SettingsEnv, install,
};
use crate::{SettingsStore, Theme};
use i_slint_backend_testing::AccessibleRole;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use teams_proto::user_settings::{NotificationSettings, PrivacySettings};

/// A temporary home, removed when dropped.
pub(super) struct Home(PathBuf);

impl Home {
    pub(super) fn new(tag: &str) -> Home {
        let d = std::env::temp_dir().join(format!(
            "ironteams-ui-settings-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Home(d)
    }

    /// The same layout `session::Paths` uses under `IRONTEAMS_HOME`.
    pub(super) fn paths(&self) -> session::Paths {
        session::Paths {
            config_dir: self.0.join("config"),
            data_dir: self.0.join("data"),
            cache_dir: self.0.join("cache"),
        }
    }

    /// Where the preference files are.
    pub(super) fn config_dir(&self) -> PathBuf {
        self.paths().config_dir
    }

    /// A config with two fake accounts; the first is active.
    pub(super) fn with_accounts(self) -> Home {
        let p = self.paths();
        let mut cfg = session::Config {
            display_name: Some("Test User".into()),
            ..Default::default()
        };
        cfg.normalize();
        cfg.accounts[0].upn = Some("test.user@example.invalid".into());
        cfg.accounts[0].orgs = vec![session::OrgRef {
            tenant_id: "home-tenant".into(),
            name: "Example Org".into(),
            is_home: true,
        }];
        cfg.add_account("second").unwrap();
        p.save_config(&cfg).unwrap();
        self
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

thread_local! {
    /// What the next "Add account" sign-in reports (a test sets it before the pick).
    pub(super) static ADD_SCRIPT: std::cell::RefCell<Vec<AddProgress>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// The local time Settings reads (`SettingsEnv::now_min`), in minutes after midnight.
    pub(super) static CLOCK: std::cell::Cell<u16> = const { std::cell::Cell::new(720) };
    /// The accounts open in IronTeams windows of their own (`Hooks::window_open`).
    pub(super) static OPEN_WINDOWS: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

pub(super) fn env(home: &Home, log: &Log, tokens: Arc<session::MemoryStore>) -> SettingsEnv {
    let rec = |l: &Log, what: &'static str| {
        let l = l.clone();
        move || l.borrow_mut().push(what.into())
    };
    let l2 = log.clone();
    let l3 = log.clone();
    let l4 = log.clone();
    let l5 = log.clone();
    let l6 = log.clone();
    let l7 = log.clone();
    let l8 = log.clone();
    SettingsEnv {
        paths: home.paths(),
        tokens,
        portal: false,
        background: false,
        apply_globals: false,
        crash_loop: Default::default(),
        reports_off: false,
        crash_notice: false,
        now_min: std::rc::Rc::new(|| CLOCK.with(|c| c.get())),
        hooks: Hooks {
            // The real autostart entry, written under the temp home instead of ~/.config.
            autostart: Autostart::desktop(Some(home.0.join("xdg"))),
            test_notification: Box::new(rec(log, "test-notification")),
            open_url: Box::new(move |u| l2.borrow_mut().push(format!("open {u}"))),
            copy_text: Box::new(move |t| {
                l5.borrow_mut().push(format!("copy {t}"));
                Ok(())
            }),
            restart: Box::new(rec(log, "restart")),
            relaunch: Box::new(move |a: String, open: Option<String>| {
                let open = open.map(|l| format!(" open {l}")).unwrap_or_default();
                l4.borrow_mut().push(format!("relaunch {a}{open}"))
            }),
            window_open: Box::new(|label| {
                OPEN_WINDOWS.with(|o| o.borrow().iter().any(|l| l == label))
            }),
            // Never a process: the new window and the raised one are recorded.
            open_window: Box::new(move |a: String| {
                l7.borrow_mut().push(format!("open-window {a}"));
                Ok(())
            }),
            focus_window: Box::new(move |label: &str| {
                l8.borrow_mut().push(format!("focus {label}"));
                true
            }),
            signed_out: Box::new(rec(log, "signed-out")),
            report_problem: Arc::new(|| Ok("/tmp/report.tar.gz".into())),
            enumerate: Arc::new(|| DeviceLists {
                inputs: vec![devices::AudioDevice {
                    id: "alsa:default".into(),
                    name: "Default microphone".into(),
                    is_default: true,
                    channels: 1,
                    sample_rates: vec![48_000],
                }],
                outputs: vec![devices::AudioDevice {
                    id: "alsa:pipewire".into(),
                    name: "PipeWire".into(),
                    is_default: false,
                    channels: 2,
                    sample_rates: vec![48_000],
                }],
                cameras: vec![],
                error: None,
            }),
            // Never played: the meter hears one buffer at a fifth of full scale.
            test_sound: Arc::new(|_, mut meter| {
                meter(0.2);
                Ok(())
            }),
            // Recorded, never played; the picker answers `None` (cancelled) unless a test says.
            play_sound: Box::new(move |kind, choice, file| {
                l3.borrow_mut().push(format!(
                    "play {kind:?} {} {}",
                    choice.slug(),
                    file.unwrap_or_default()
                ));
            }),
            pick_sound_file: Arc::new(|| None),
            mic_level: Arc::new(|_| Ok(Box::new(|| Some(0.5_f32)) as MicPoll)),
            // Never the network: a check that was not given a fake answer fails.
            check_update: Arc::new(|| Err("no network in tests".into())),
            // Not a Velopack install unless a test gives it a fake source.
            updates: None,
            // Never the network: the sign-in reports what the test scripted, and says so.
            add_account: Box::new(move |kind: AddKind| {
                l6.borrow_mut().push(format!("add {kind:?}"));
                let (tx, rx) = std::sync::mpsc::channel();
                for p in ADD_SCRIPT.with(|s| s.borrow_mut().drain(..).collect::<Vec<_>>()) {
                    tx.send(p).unwrap();
                }
                let l = l6.clone();
                AddSession {
                    progress: rx,
                    cancel: Box::new(move || {
                        let _keep = &tx;
                        l.borrow_mut().push("add-cancel".into())
                    }),
                }
            }),
            quit: Box::new(rec(log, "quit")),
        },
    }
}

pub(super) struct Ui {
    pub(super) app: AppWindow,
    pub(super) log: Log,
    tokens: Arc<session::MemoryStore>,
    pub(super) home: Home,
}

pub(super) fn window(home: Home) -> Ui {
    window_full(home, None, false, |_| {})
}

/// `window` with a change to the environment (a fake update check, say).
fn window_tweaked(home: Home, tweak: impl FnOnce(&mut SettingsEnv)) -> Ui {
    window_full(home, None, false, tweak)
}

/// A window whose engine commands arrive on `tx`, and that may apply the process-wide settings.
pub(super) fn window_with(
    home: Home,
    tx: Option<tokio::sync::mpsc::UnboundedSender<crate::backend::Cmd>>,
    apply_globals: bool,
) -> Ui {
    window_full(home, tx, apply_globals, |_| {})
}

fn window_full(
    home: Home,
    tx: Option<tokio::sync::mpsc::UnboundedSender<crate::backend::Cmd>>,
    apply_globals: bool,
    tweak: impl FnOnce(&mut SettingsEnv),
) -> Ui {
    let app = new_window();
    app.window().set_size(LogicalSize::new(1200., 800.));
    app.set_login_state("ready".into());
    app.set_me_initials("TU".into());
    let log = Log::default();
    let tokens = Arc::new(session::MemoryStore::default());
    let mut e = env(&home, &log, tokens.clone());
    e.apply_globals = apply_globals;
    tweak(&mut e);
    install(&app, tx, e);
    app.show().unwrap();
    Ui {
        app,
        log,
        tokens,
        home,
    }
}

pub(super) fn store(app: &AppWindow) -> SettingsStore<'_> {
    app.global::<SettingsStore>()
}

/// The one element with this label that is not plain text (a control and its caption share it).
pub(super) fn control(app: &AppWindow, label: &str) -> ElementHandle {
    // Let pending property changes reach the item tree first: an element behind an `if` (the
    // "Restart needed" section) is only created when the tree is next updated, which on a slower
    // machine (CI) has not happened yet right after the click that turned the condition on.
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
    let v: Vec<ElementHandle> = ElementHandle::find_by_accessible_label(app, label)
        .filter(|e| e.accessible_role() != Some(AccessibleRole::Text))
        .collect();
    assert_eq!(
        v.len(),
        1,
        "expected one control labelled {label:?}, found {}",
        v.len()
    );
    v.into_iter().next().unwrap()
}

fn press(app: &AppWindow, label: &str) {
    control(app, label).invoke_accessible_default_action();
}

fn value_of(app: &AppWindow, label: &str) -> String {
    ElementHandle::find_by_accessible_label(app, label)
        .next()
        .unwrap_or_else(|| panic!("no element labelled {label:?}"))
        .accessible_value()
        .unwrap_or_default()
        .to_string()
}

pub(super) fn checked(app: &AppWindow, label: &str) -> bool {
    control(app, label).accessible_checked().unwrap_or(false)
}

/// Controls scrolled out of the page are not found, so a long page needs a tall window to reach
/// its last rows.
fn tall_window(app: &AppWindow) {
    app.window().set_size(LogicalSize::new(1000., 4000.));
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
}

pub(super) fn open_page(app: &AppWindow, page: &str) {
    store(app).invoke_show(page.into());
}

/// Teams free has no work location: its profile menu does not show the row (it takes no room).
#[test]
fn a_personal_account_has_no_work_location_row_in_the_profile_menu() {
    let ui = window(Home::new("profile-personal").with_accounts());
    let app = &ui.app;
    let rows = |label: &str| {
        testing::mock_elapsed_time(std::time::Duration::from_millis(50));
        ElementHandle::find_by_accessible_label(app, label)
            .filter(|e| e.size().height > 0.)
            .count()
    };
    press(app, "Profile menu");
    assert_eq!(rows("Set work location"), 1, "work account");
    app.global::<crate::AccountStore>().set_personal(true);
    assert_eq!(rows("Set work location"), 0, "Teams free");
    assert_eq!(rows("Set status message"), 1, "the others stay");
    app.global::<crate::AccountStore>().set_personal(false);
    assert_eq!(rows("Set work location"), 1, "work account again");
}

#[test]
fn the_account_card_shows_who_is_signed_in_and_has_only_the_four_rows() {
    let ui = window(Home::new("profile").with_accounts());
    let app = &ui.app;
    press(app, "Profile menu");
    assert!(store(app).get_profile_open());
    assert_eq!(value_of(app, "Name"), "Test User");
    assert_eq!(value_of(app, "Email"), "test.user@example.invalid");
    assert_eq!(
        value_of(app, "Set status message"),
        "",
        "none set, so nothing to read out"
    );
    // The card is 230px wide and its rows are flat rows, 32px tall, across the card.
    let card = ElementHandle::find_by_accessible_label(app, "Your profile")
        .next()
        .expect("the card");
    assert!((card.size().width - 230.).abs() < 0.5, "{:?}", card.size());
    for row in [
        "Set status",
        "Pause notifications",
        "Set work location",
        "Set status message",
    ] {
        let r = control(app, row);
        assert!(
            r.size().width >= card.size().width - 20.,
            "{row} is {:?} wide, the card {:?}",
            r.size().width,
            card.size().width
        );
        assert!((r.size().height - 32.).abs() < 0.5, "{row}");
    }
    // Everything else moved to the "..." menu or into a flyout: no boxed buttons are left.
    for gone in [
        "Saved",
        "Zoom in",
        "Keyboard shortcuts",
        "Settings",
        "Remove photo",
        "Change profile photo",
        "Sign out",
    ] {
        assert!(
            ElementHandle::find_by_accessible_label(app, gone)
                .next()
                .is_none(),
            "{gone} is not on the card"
        );
    }

    // The photo offers the change dialog; Manage presence status opens Settings.
    press(app, "Profile photo");
    let photo = control(app, "Change profile photo");
    assert!(
        photo.absolute_position().x + photo.size().width <= card.absolute_position().x,
        "the flyout is left of the card"
    );
    press(app, "Set status");
    press(app, "Manage presence status");
    assert!(!store(app).get_profile_open());
    assert!(store(app).get_open());
    assert_eq!(value_of(app, "Settings page"), "General");
}

#[test]
fn the_profile_menu_sets_my_status_and_work_location_through_the_engine() {
    use crate::backend::settings::SettingsCmd;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("status").with_accounts(), Some(tx), false);
    let app = &ui.app;
    app.window().set_size(LogicalSize::new(1200., 2600.));
    press(app, "Profile menu");
    while rx.try_recv().is_ok() {}
    press(app, "Set status");
    press(app, "Busy");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Settings(SettingsCmd::SetStatus(s, None))) if s == "Busy"
    ));
    // Picking closes the flyout and the card.
    assert!(!store(app).get_status_open());
    assert!(!store(app).get_profile_open());
    press(app, "Profile menu");
    press(app, "Set status");
    press(app, "Reset status");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Settings(SettingsCmd::SetStatus(s, None))) if s.is_empty()
    ));
    assert!(!store(app).get_profile_open());
    press(app, "Profile menu");
    press(app, "Set status message");
    press(app, "Clear message");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Settings(SettingsCmd::SetStatusNote(t, None, false))) if t.is_empty()
    ));
    press(app, "Set work location");
    press(app, "In the office");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Settings(SettingsCmd::SetWorkLocation(w))) if w == "office"
    ));
    // The engine's answer shows on the card.
    let handle = UiHandle::new(app.as_weak());
    handle.settings_server(crate::backend::settings::ServerData {
        me_presence: Some("Busy".into()),
        me_work_location: Some("office".into()),
        ..Default::default()
    });
    assert_eq!(value_of(app, "Set status"), "Busy");
    assert_eq!(value_of(app, "Work location"), "In the office today");
    assert_eq!(value_of(app, "Presence"), "Busy");
}

/// The time a planned pause ends, from the request text.
fn pause_time(run: &str) -> i64 {
    let i = run.find("temporarilyPauseUntil").expect("a pause time");
    let rest = &run[i..];
    let j = rest.find("20").expect("a year");
    teams_proto::time::parse_iso_ms(&rest[j..j + 24]).expect("an ISO time")
}

#[test]
fn a_status_ends_after_the_chosen_duration_and_a_bad_custom_time_is_refused() {
    use crate::backend::settings::SettingsCmd;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("status-for").with_accounts(), Some(tx), false);
    let app = &ui.app;
    // Tall enough that the whole list of options is on screen (the menu scrolls otherwise).
    app.window().set_size(LogicalSize::new(1200., 2600.));
    press(app, "Profile menu");
    press(app, "Set status");
    // Duration opens a second flyout, left of the status one.
    press(app, "Duration");
    while rx.try_recv().is_ok() {}

    // Never is the default: no end.
    assert_eq!(store(app).get_status_duration(), "never");
    press(app, "Reset status after: 1 hour");
    assert_eq!(store(app).get_status_duration(), "1h");
    let (duration, busy) = (
        control(app, "Reset status after: 1 hour"),
        control(app, "Busy"),
    );
    assert!(
        duration.absolute_position().x + duration.size().width <= busy.absolute_position().x,
        "the duration flyout is left of the status flyout"
    );
    press(app, "Busy");
    let Ok(Cmd::Settings(SettingsCmd::SetStatus(status, Some(until)))) = rx.try_recv() else {
        panic!("a status that ends");
    };
    assert_eq!(status, "Busy");
    let ms = teams_proto::time::parse_iso_ms(&until).unwrap();
    assert!((ms - (teams_proto::time::now_ms() + 3_600_000)).abs() < 60_000);

    // Custom: the day starts as today and the time is typed or picked, never written in a format.
    // A time that has passed is refused under the time box and nothing is sent.
    press(app, "Profile menu");
    press(app, "Set status");
    press(app, "Duration");
    press(app, "Reset status after: Custom");
    // After 23:00 the Custom end starts on tomorrow (the next half-hour slot is past midnight), where
    // 00:00 is still ahead: put the day on today, so 00:00 has passed whenever the test runs.
    let today = crate::ui::pickers::today().format("%Y-%m-%d");
    store(app).set_status_custom(format!("{today} 12:00").into());
    settle_tree();
    type_status_time(app, "00:00");
    press(app, "Busy");
    assert!(rx.try_recv().is_err());
    settle_tree();
    assert!(
        ElementHandle::find_by_accessible_label(app, "Pick a time in the future.")
            .next()
            .is_some(),
        "the box says why"
    );
    // A time ahead goes out as a UTC time (the flyouts stayed open after the refusal): the last
    // minute of today, unless the test runs at that very minute.
    type_status_time(app, "23:59");
    press(app, "Do not disturb");
    let Ok(Cmd::Settings(SettingsCmd::SetStatus(status, Some(until)))) = rx.try_recv() else {
        panic!("a custom end");
    };
    assert_eq!(status, "DoNotDisturb");
    let ms = teams_proto::time::parse_iso_ms(&until).unwrap();
    let now = teams_proto::time::now_ms();
    assert!(
        ms > now && ms <= now + 26 * 3_600_000,
        "{until} is later today"
    );
    assert!(until.ends_with('Z'));

    // Resetting never has an end.
    press(app, "Profile menu");
    press(app, "Set status");
    press(app, "Reset status");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Settings(SettingsCmd::SetStatus(s, None))) if s.is_empty()
    ));
}

/// Types a time into the time box of the status flyout's custom end and presses Enter, which
/// takes it (the day box beside it starts as today).
fn type_status_time(app: &AppWindow, time: &str) {
    let input = control(app, "Reset status at: time");
    click(&input);
    input.set_accessible_value(time);
    enter(app);
    settle_tree();
}

fn settle_tree() {
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
}

#[test]
fn the_status_flyout_has_the_nine_rows_in_teams_order_with_their_icons() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("status-rows").with_accounts(), Some(tx), false);
    let app = &ui.app;
    app.window().set_size(LogicalSize::new(1200., 2600.));
    UiHandle::new(app.as_weak()).settings_server(ServerData {
        me_presence: Some("DoNotDisturb".into()),
        ..Default::default()
    });
    press(app, "Profile menu");
    // The card says it in words, and the status row is highlighted while the flyout is open.
    assert_eq!(value_of(app, "Set status"), "Do not disturb");
    press(app, "Set status");
    assert!(store(app).get_status_open());
    let description = |label: &str| {
        control(app, label)
            .accessible_description()
            .unwrap_or_default()
            .to_string()
    };
    assert_eq!(description("Do not disturb"), "Current status");
    assert_eq!(description("Available"), "");
    assert_eq!(description("Appear offline"), "");
    // Teams' order: six statuses, Duration, Reset status, Manage presence status.
    let order = [
        "Available",
        "Busy",
        "Do not disturb",
        "Be right back",
        "Appear away",
        "Appear offline",
        "Duration",
        "Reset status",
        "Manage presence status",
    ];
    let mut last = f32::MIN;
    for label in order {
        let r = control(app, label);
        let (y, h) = (r.absolute_position().y, r.size().height);
        assert!(y > last, "{label} is below the one before");
        assert!((h - 34.).abs() < 0.5, "{label} is 34px tall, not {h}");
        last = y;
    }
    // The six statuses and Duration have a presence glyph (the card's own makes eight); Reset
    // and Manage have plain icons.
    assert_eq!(
        ElementHandle::find_by_element_type_name(app, "PresenceIcon").count(),
        8
    );
    // The flyout is left of the card and about 215px wide.
    let card = ElementHandle::find_by_accessible_label(app, "Your profile")
        .next()
        .expect("the card");
    let first = control(app, "Available");
    assert!(first.absolute_position().x + first.size().width <= card.absolute_position().x);
    assert!(
        (first.size().width - 207.).abs() < 1.5,
        "a 215px flyout with 4px padding: {}",
        first.size().width
    );
    // Escape closes the card and its flyout.
    app.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Escape.into(),
    });
    settle_tree();
    assert!(!store(app).get_profile_open());
    assert!(!store(app).get_status_open());
}

#[test]
fn a_picked_status_shows_at_once_with_its_end_and_goes_back_when_teams_refuses() {
    use crate::backend::settings::SettingsCmd;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("status-now").with_accounts(), Some(tx), false);
    let app = &ui.app;
    app.window().set_size(LogicalSize::new(1200., 2600.));
    let handle = UiHandle::new(app.as_weak());
    handle.settings_server(ServerData {
        me_presence: Some("Available".into()),
        ..Default::default()
    });
    press(app, "Profile menu");
    press(app, "Set status");
    press(app, "Duration");
    press(app, "Reset status after: 1 hour");
    while rx.try_recv().is_ok() {}
    press(app, "Busy");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Settings(SettingsCmd::SetStatus(s, Some(_)))) if s == "Busy"
    ));
    // Before Teams answers: the card (opened again, without a new read) already shows it, and
    // when it ends.
    store(app).set_profile_open(true);
    settle_tree();
    assert_eq!(value_of(app, "Set status"), "Busy");
    let ends = value_of(app, "Status ends");
    assert!(ends.starts_with("Until "), "{ends}");

    // Teams refuses: the old status comes back and a red banner says why.
    handle.settings_status_failed("Could not change your status: refused".into());
    settle_tree();
    assert_eq!(value_of(app, "Set status"), "Available");
    assert!(
        ElementHandle::find_by_accessible_label(app, "Status ends")
            .next()
            .is_none()
    );
    assert!(
        app.get_banner().contains("Could not change your status"),
        "{}",
        app.get_banner()
    );
    assert!(!app.get_banner_info(), "an error banner");
}

#[test]
fn the_card_and_the_status_flyout_fit_a_short_window() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("status-short").with_accounts(), Some(tx), false);
    let app = &ui.app;
    app.window().set_size(LogicalSize::new(1000., 400.));
    press(app, "Profile menu");
    press(app, "Set status");
    press(app, "Duration");
    settle_tree();
    let panel = ElementHandle::find_by_accessible_label(app, "Your profile")
        .next()
        .expect("the profile menu");
    let (p, size) = (panel.absolute_position(), panel.size());
    assert!(
        p.y + size.height <= 400.,
        "the card ends at {}, below the window",
        p.y + size.height
    );
    // The flyout is moved up to stay inside the window, its first and last rows both in.
    for label in [
        "Available",
        "Manage presence status",
        "Reset status after: Never",
    ] {
        let r = control(app, label);
        let (top, bottom) = (
            r.absolute_position().y,
            r.absolute_position().y + r.size().height,
        );
        assert!(top >= 0. && bottom <= 400., "{label} is at {top}..{bottom}");
    }
}

#[test]
fn a_status_message_clears_after_the_chosen_time_and_can_show_when_people_message_me() {
    use crate::backend::settings::SettingsCmd;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("note-for").with_accounts(), Some(tx), false);
    let app = &ui.app;
    // Tall enough that the whole list of options is on screen (the menu scrolls otherwise).
    app.window().set_size(LogicalSize::new(1200., 2600.));
    press(app, "Profile menu");
    press(app, "Set status message");
    while rx.try_recv().is_ok() {}

    control(app, "New status message").set_accessible_value("Heads down");
    press(app, "Save message");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Settings(SettingsCmd::SetStatusNote(t, None, false))) if t == "Heads down"
    ));
    // Saving closes the editor.
    assert!(!store(app).get_message_open());

    press(app, "Set status message");
    control(app, "New status message").set_accessible_value("Out for lunch");
    press(app, "Clear message after: 4 hours");
    press(app, "Show when people message me");
    press(app, "Save message");
    let Ok(Cmd::Settings(SettingsCmd::SetStatusNote(text, Some(until), true))) = rx.try_recv()
    else {
        panic!("a message that clears and shows");
    };
    assert_eq!(text, "Out for lunch");
    let ms = teams_proto::time::parse_iso_ms(&until).unwrap();
    assert!((ms - (teams_proto::time::now_ms() + 4 * 3_600_000)).abs() < 60_000);

    // Clearing the message never has an end.
    press(app, "Set status message");
    press(app, "Clear message");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Settings(SettingsCmd::SetStatusNote(t, None, _))) if t.is_empty()
    ));
}

#[test]
fn a_status_message_can_clear_after_half_an_hour() {
    use crate::backend::settings::SettingsCmd;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("note-30m").with_accounts(), Some(tx), false);
    let app = &ui.app;
    app.window().set_size(LogicalSize::new(1200., 2600.));
    press(app, "Profile menu");
    press(app, "Set status message");
    while rx.try_recv().is_ok() {}
    control(app, "New status message").set_accessible_value("Quick call");
    press(app, "Clear message after: 30 minutes");
    press(app, "Save message");
    let Ok(Cmd::Settings(SettingsCmd::SetStatusNote(text, Some(until), false))) = rx.try_recv()
    else {
        panic!("a message that clears");
    };
    assert_eq!(text, "Quick call");
    let ms = teams_proto::time::parse_iso_ms(&until).unwrap();
    assert!((ms - (teams_proto::time::now_ms() + 30 * 60_000)).abs() < 60_000);
}

#[test]
fn an_emoji_picked_for_the_status_message_goes_first() {
    let ui = window_with(Home::new("note-emoji").with_accounts(), None, false);
    let app = &ui.app;
    app.window().set_size(LogicalSize::new(1200., 2600.));
    press(app, "Profile menu");
    press(app, "Set status message");
    control(app, "New status message").set_accessible_value("Heads down");
    press(app, "Add emoji to status message");
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
    let first = app
        .global::<crate::EmojiApi>()
        .invoke_list(0, "".into(), 0)
        .row_data(0)
        .expect("an emoji")
        .ch;
    ids(app, "EmojiGrid::cell")[0].mock_single_click(PointerEventButton::Left);
    assert_eq!(
        control(app, "New status message")
            .accessible_value()
            .unwrap_or_default(),
        format!("{first} Heads down")
    );
}

#[test]
fn the_status_editor_says_when_the_message_clears() {
    let ui = window_with(Home::new("note-clears").with_accounts(), None, false);
    let app = &ui.app;
    app.window().set_size(LogicalSize::new(1200., 2600.));
    press(app, "Profile menu");
    press(app, "Set status message");
    let handle = UiHandle::new(app.as_weak());
    let none = |app: &AppWindow| {
        ElementHandle::find_by_accessible_label(app, "Status message clears")
            .next()
            .is_none()
    };
    // No end: nothing to say.
    handle.settings_server(ServerData {
        me_status: Some("Heads down".into()),
        ..Default::default()
    });
    assert!(none(app));
    // An end ahead of us: the clock time.
    handle.settings_server(ServerData {
        me_status: Some("Heads down".into()),
        me_status_ends: Some(teams_proto::time::now_ms() + 3_600_000),
        ..Default::default()
    });
    assert!(value_of(app, "Status message clears").starts_with("Clears at "));
    // One that has passed: gone.
    handle.settings_server(ServerData {
        me_status: Some("Heads down".into()),
        me_status_ends: Some(teams_proto::time::now_ms() - 1_000),
        ..Default::default()
    });
    assert!(none(app));
}

#[test]
fn the_profile_card_shows_my_out_of_office_and_edits_it() {
    use crate::backend::settings::{Oof, SettingsCmd};
    use ::calendar::{AutoReplies, ReplyStatus};
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("oof").with_accounts(), Some(tx), false);
    let app = &ui.app;
    app.window().set_size(LogicalSize::new(1200., 2600.));
    press(app, "Profile menu");
    while rx.try_recv().is_ok() {}
    let now = teams_proto::time::now_ms();
    let handle = UiHandle::new(app.as_weak());
    // The mailbox says replies run now and end tomorrow: the card says so, with the reply.
    handle.settings_server(ServerData {
        oof: Oof::Read(AutoReplies {
            status: ReplyStatus::Scheduled,
            start_ms: Some(now - 3_600_000),
            end_ms: Some(now + 86_400_000),
            internal_message: "Back soon.".into(),
            ..Default::default()
        }),
        ..Default::default()
    });
    assert!(value_of(app, "My out of office").starts_with("Out of office until "));
    assert_eq!(value_of(app, "My out of office message"), "Back soon.");
    assert_eq!(store(app).get_oof_mode(), "scheduled");
    assert_eq!(store(app).get_oof_internal(), "Back soon.");
    assert_eq!(store(app).get_oof_audience(), "all");
    // The editor starts from the mailbox; turning the replies off and saving sends the setting.
    press(app, "Schedule out of office");
    assert!(store(app).get_oof_open());
    store(app).set_oof_mode("off".into());
    press(app, "Save out of office");
    match rx.try_recv() {
        Ok(Cmd::Settings(SettingsCmd::SetAutoReplies(r))) => {
            assert_eq!(r.status, ReplyStatus::Disabled);
            assert_eq!(r.internal_message, "Back soon.");
        }
        other => panic!("expected the setting, got {other:?}"),
    }
    assert!(store(app).get_oof_busy());
    // The answer closes the editor and the card reads the mailbox again.
    handle.settings_oof_done(Ok(()));
    assert!(!store(app).get_oof_open());
    assert!(!store(app).get_oof_busy());
    handle.settings_server(ServerData {
        oof: Oof::Read(AutoReplies::default()),
        ..Default::default()
    });
    assert!(
        ElementHandle::find_by_accessible_label(app, "My out of office")
            .next()
            .is_none()
    );
    assert_eq!(store(app).get_oof_mode(), "off");
}

#[test]
fn a_scheduled_reply_without_times_stays_in_the_editor_with_the_reason() {
    use crate::backend::settings::SettingsCmd;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("oof-bad").with_accounts(), Some(tx), false);
    let app = &ui.app;
    app.window().set_size(LogicalSize::new(1200., 2600.));
    press(app, "Profile menu");
    press(app, "Schedule out of office");
    store(app).set_oof_mode("scheduled".into());
    press(app, "Save out of office");
    assert!(
        value_of(app, "Out of office error").starts_with("Start: "),
        "the missing start is named"
    );
    assert!(store(app).get_oof_open());
    assert!(!store(app).get_oof_busy());
    while let Ok(cmd) = rx.try_recv() {
        assert!(
            !matches!(cmd, Cmd::Settings(SettingsCmd::SetAutoReplies(_))),
            "nothing is sent"
        );
    }
    // The engine refusing the write shows why and keeps the editor.
    UiHandle::new(app.as_weak()).settings_oof_done(Err("Microsoft said no.".into()));
    assert_eq!(value_of(app, "Out of office error"), "Microsoft said no.");
    assert!(store(app).get_oof_open());
}

#[test]
fn a_mailbox_that_refuses_the_automatic_replies_says_so_instead_of_offering_the_editor() {
    use crate::backend::settings::Oof;
    let ui = window_with(Home::new("oof-blocked").with_accounts(), None, false);
    let app = &ui.app;
    app.window().set_size(LogicalSize::new(1200., 2600.));
    press(app, "Profile menu");
    UiHandle::new(app.as_weak()).settings_server(ServerData {
        oof: Oof::Unavailable("Set them in Outlook or Teams.".into()),
        ..Default::default()
    });
    press(app, "Schedule out of office");
    assert_eq!(
        value_of(app, "Out of office unavailable"),
        "Set them in Outlook or Teams."
    );
    assert!(
        ElementHandle::find_by_accessible_label(app, "Save out of office")
            .next()
            .is_none()
    );
}

/// A guest with no mailbox in the organization (or a Teams free account) has no automatic
/// replies: the row is left out of the profile menu, not shown greyed out.
#[test]
fn an_account_with_no_automatic_replies_is_not_offered_the_row() {
    use crate::backend::settings::Oof;
    let ui = window_with(Home::new("oof-absent").with_accounts(), None, false);
    let app = &ui.app;
    app.window().set_size(LogicalSize::new(1200., 2600.));
    press(app, "Profile menu");
    let offered = |app: &AppWindow| {
        settle_tree();
        ElementHandle::find_by_accessible_label(app, "Schedule out of office")
            .next()
            .is_some()
    };
    UiHandle::new(app.as_weak()).settings_server(ServerData {
        oof: Oof::Read(::calendar::AutoReplies::default()),
        ..Default::default()
    });
    assert!(offered(app), "an account with a mailbox has the row");
    UiHandle::new(app.as_weak()).settings_server(ServerData {
        oof: Oof::Absent,
        ..Default::default()
    });
    assert!(!offered(app));
}

#[test]
fn the_profile_menu_changes_and_removes_the_photo_and_shows_it() {
    use crate::backend::settings::SettingsCmd;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("photo").with_accounts(), Some(tx), false);
    let app = &ui.app;
    press(app, "Profile menu");
    while rx.try_recv().is_ok() {}
    assert!(!store(app).get_me_has_photo());
    // Clicking the photo (a camera shows on hover) offers the change and remove choices.
    press(app, "Profile photo");
    assert!(
        ElementHandle::find_by_accessible_label(app, "Remove photo")
            .next()
            .is_none(),
        "nothing to remove yet"
    );
    press(app, "Change profile photo");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Settings(SettingsCmd::ChangePhoto))
    ));

    // The engine's answer: the photo shows, and can be removed.
    UiHandle::new(app.as_weak()).settings_photo(Some(
        slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(2, 2),
    ));
    assert!(store(app).get_me_has_photo());
    press(app, "Profile photo");
    press(app, "Remove photo");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Settings(SettingsCmd::RemovePhoto))
    ));
    UiHandle::new(app.as_weak()).settings_photo(None);
    assert!(!store(app).get_me_has_photo());
    UiHandle::new(app.as_weak()).settings_notice("Teams did not take the photo: 403".into());
    assert_eq!(
        value_of(app, "Profile notice"),
        "Teams did not take the photo: 403"
    );
}

#[test]
fn settings_zoom_keyboard_shortcuts_and_saved_are_in_the_more_menu() {
    let ui = window(Home::new("profile-more").with_accounts());
    let app = &ui.app;
    let quick = Log::default();
    let q = quick.clone();
    app.global::<crate::FindStore>()
        .on_command(move |n, a| q.borrow_mut().push(format!("{n} {a}")));
    app.set_view("calendar".into());

    // The account card no longer has them.
    press(app, "Profile menu");
    for gone in ["Saved", "Zoom in", "Keyboard shortcuts", "Settings"] {
        assert!(
            ElementHandle::find_by_accessible_label(app, gone)
                .next()
                .is_none(),
            "{gone} moved to the \"...\" menu"
        );
    }
    store(app).set_profile_open(false);

    press(app, "Settings and more");
    press(app, "Zoom in");
    assert!((app.global::<Theme>().get_font_scale() - 1.05).abs() < 1e-6);
    assert_eq!(value_of(app, "Zoom level"), "105%");
    press(app, "Zoom out");
    assert_eq!(value_of(app, "Zoom level"), "100%");

    press(app, "Keyboard shortcuts");
    assert!(app.get_shortcuts_open());
    assert!(!app.global::<crate::TopBarStore>().get_more_open());
    app.set_shortcuts_open(false);

    press(app, "Settings and more");
    press(app, "Saved");
    assert!(!app.global::<crate::TopBarStore>().get_more_open());
    assert_eq!(app.get_view(), "chat");
    assert_eq!(*quick.borrow(), ["quick saved"]);

    press(app, "Settings and more");
    press(app, "Settings");
    assert!(store(app).get_open());
    assert_eq!(value_of(app, "Settings page"), "General");
}

#[test]
fn the_account_card_says_in_a_call_while_the_presence_activity_is_a_call() {
    let ui = window(Home::new("in-a-call").with_accounts());
    let app = &ui.app;
    let handle = UiHandle::new(app.as_weak());
    let read = |presence: &str, activity: &str| {
        handle.settings_server(ServerData {
            me_presence: Some(presence.into()),
            me_activity: Some(activity.into()),
            ..Default::default()
        });
    };
    // In a call: Teams' words, and the dot stays the availability's (red for Busy).
    read("Busy", "InACall");
    press(app, "Profile menu");
    assert_eq!(value_of(app, "Set status"), "In a call");
    assert_eq!(store(app).get_me_status_label(), "In a call");
    assert_eq!(store(app).get_me_presence(), "Busy");
    assert_eq!(value_of(app, "Presence"), "Busy");

    // A meeting joined by link or from another device, and the end of the call.
    read("Busy", "InAConferenceCall");
    assert_eq!(store(app).get_me_status_label(), "In a call");
    read("Busy", "InAMeeting");
    assert_eq!(store(app).get_me_status_label(), "In a meeting");
    read("Busy", "");
    assert_eq!(value_of(app, "Set status"), "Busy");
    read("Available", "Available");
    assert_eq!(value_of(app, "Set status"), "Available");

    // The live read (every minute, and Teams' pushes) updates it while the card is open.
    handle.me_presence("Busy".into(), "InACall".into());
    settle_tree();
    assert_eq!(value_of(app, "Set status"), "In a call");
    handle.me_presence("Busy".into(), String::new());
    settle_tree();
    assert_eq!(value_of(app, "Set status"), "Busy");
}

#[test]
fn pausing_notifications_takes_a_duration_instead_of_a_plain_switch() {
    let ui = window(Home::new("pause"));
    let app = &ui.app;
    open_page(app, "notifications");
    UiHandle::new(app.as_weak()).settings_server(server(PrivacySettings::default()));
    let newest = || store(app).get_dry_runs().row_data(0).unwrap().to_string();
    let now = teams_proto::time::now_ms();

    for (pill, hours) in [("1 hour", 1), ("2 hours", 2)] {
        press(app, &format!("Pause notifications: {pill}"));
        let until = pause_time(&newest());
        assert!(
            (until - (now + hours * 3_600_000)).abs() < 120_000,
            "{pill}"
        );
    }
    // Until tomorrow is 8:00 the next morning, local time.
    press(app, "Pause notifications: Until tomorrow");
    let until = pause_time(&newest());
    assert!(until > now && until <= now + 33 * 3_600_000);
    use chrono::Timelike;
    assert_eq!(
        appearance::formats::local(until).unwrap().hour(),
        8,
        "8:00 in the morning"
    );

    // Custom: a day from the calendar (today to start with) and a time; nothing is typed in a
    // format. A time that is not a time is refused under the field and nothing is sent.
    press(app, "Pause notifications: Custom");
    let before = store(app).get_dry_runs().row_count();
    let time = control(app, "Pause until: time");
    click(&time);
    time.set_accessible_value("late");
    press(app, "Pause notifications until then");
    assert_eq!(store(app).get_dry_runs().row_count(), before);
    assert!(
        ElementHandle::find_by_accessible_label(app, "Not a time. Try 9:30 AM or 21:30.")
            .next()
            .is_some(),
        "the field says why"
    );
    // The last minute of today is in the future (unless the test runs at that very minute).
    time.set_accessible_value("23:59");
    press(app, "Pause notifications until then");
    let until = pause_time(&newest());
    assert!(until > now, "{}", newest());
    // A time that has passed today is refused by the engine under the field, not at the page's
    // bottom (a pause that was sent closed the custom box, so it is opened again).
    press(app, "Pause notifications: Custom");
    let time = control(app, "Pause until: time");
    click(&time);
    time.set_accessible_value("00:00");
    press(app, "Pause notifications until then");
    settle_tree();
    assert!(
        ElementHandle::find_by_accessible_label(app, "Pick a time in the future.")
            .next()
            .is_some()
    );

    // Off ends the pause: the request has no pause time.
    press(app, "Pause notifications: Off");
    assert!(!newest().contains("temporarilyPauseUntil"), "{}", newest());
}

#[test]
fn a_paused_state_from_teams_shows_when_it_ends() {
    let ui = window(Home::new("paused-shown"));
    let app = &ui.app;
    open_page(app, "notifications");
    let mut d = server(PrivacySettings::default());
    d.notifications = Some(NotificationSettings::from_properties(&serde_json::json!({
        "userPersonalSettings": serde_json::json!({
            "toastSettings": {"temporarilyPauseUntil": "2099-06-01T12:00:00.000Z"},
        }).to_string()
    })));
    UiHandle::new(app.as_weak()).settings_server(d);
    assert!(store(app).get_paused());
    assert!(
        store(app).get_pause_until().starts_with("Paused until"),
        "{}",
        store(app).get_pause_until()
    );
    assert!(!checked(app, "Pause notifications: Off"));
}

#[test]
fn the_chats_page_sets_where_a_chat_opens_enter_to_send_receipts_and_link_previews() {
    use crate::PeopleStore;
    use crate::backend::settings::SettingsCmd;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let home = Home::new("chats-page");
    let config = home.paths().config_dir;
    let ui = window_with(home, Some(tx), false);
    let app = &ui.app;
    // The Reactions section above Read receipts pushes it out of a window of the usual height.
    tall_window(app);
    let enter_log = Log::default();
    {
        let l = enter_log.clone();
        app.on_set_enter_sends(move |on| l.borrow_mut().push(format!("enter-sends {on}")));
    }
    let people = Log::default();
    {
        let l = people.clone();
        app.global::<PeopleStore>()
            .on_command(move |n, a| l.borrow_mut().push(format!("{n} {a}")));
    }
    open_page(app, "chats");
    // The Chat list section pushes the later rows below the window.
    tall_window(app);
    while rx.try_recv().is_ok() {}
    assert_eq!(value_of(app, "Settings page"), "Chats and channels");
    assert!(checked(app, "When I open a chat take me to: Last read"));

    press(app, "When I open a chat take me to: Newest message");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Settings(SettingsCmd::SetOpenChatAt(
            session::OpenChatAt::Newest
        )))
    ));
    assert_eq!(store(app).get_open_chat_at(), "newest");
    assert!(checked(
        app,
        "When I open a chat take me to: Newest message"
    ));

    assert!(app.get_enter_sends());
    press(app, "Press Enter to send");
    assert!(!app.get_enter_sends());
    assert_eq!(*enter_log.borrow(), ["enter-sends false"]);

    press(app, "Read receipts");
    assert_eq!(*people.borrow(), ["receipts off"]);

    assert!(checked(app, "Link previews"));
    press(app, "Link previews");
    assert!(!Local::load(&config).general.link_previews);
    assert!(
        matches!(rx.try_recv(), Ok(Cmd::Settings(SettingsCmd::Redraw))),
        "the messages are drawn again without their cards"
    );
}

/// Whether a line of text (a note, not a control) is on screen. The conditional ones are only
/// created when the tree is next updated.
fn text_shown(app: &AppWindow, text: &str) -> bool {
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
    ElementHandle::find_by_accessible_label(app, text)
        .next()
        .is_some()
}

const CPU_PILL: &str = "Graphics: CPU (low memory, default)";
const GPU_PILL: &str = "Graphics: GPU (smoother, uses more memory)";

/// A window on General with `saved` in `general.json` and `started` as what drew at start.
fn graphics_ui(
    tag: &str,
    saved: appearance::Renderer,
    started: crate::renderer::Started,
) -> (Ui, PathBuf) {
    let home = Home::new(tag);
    let config = home.paths().config_dir;
    let mut local = Local::load(&config);
    local.general.renderer = saved;
    local.save_general().unwrap();
    crate::renderer::set_running_for_test(started);
    let ui = window(home);
    open_page(&ui.app, "general");
    tall_window(&ui.app);
    (ui, config)
}

#[test]
fn graphics_shows_the_saved_choice_and_the_renderer_that_is_running() {
    use crate::renderer::Started;
    use appearance::Renderer::Gpu;
    let (ui, _) = graphics_ui(
        "graphics-gpu",
        Gpu,
        Started {
            wanted: Gpu,
            running: Gpu,
        },
    );
    let app = &ui.app;
    assert!(checked(app, GPU_PILL));
    assert!(!checked(app, CPU_PILL));
    assert_eq!(store(app).get_renderer(), "gpu");
    assert!(text_shown(app, "Running: GPU"));
    assert!(!text_shown(app, "Running: CPU"));
    assert!(!text_shown(app, "Restart IronTeams to apply"));
    assert!(!text_shown(
        app,
        "GPU graphics are not available here, using CPU"
    ));
}

#[test]
fn graphics_is_cpu_by_default() {
    use crate::renderer::Started;
    let (ui, _) = graphics_ui(
        "graphics-default",
        appearance::Renderer::Cpu,
        Started::default(),
    );
    assert!(checked(&ui.app, CPU_PILL));
    assert!(!checked(&ui.app, GPU_PILL));
    assert!(text_shown(&ui.app, "Running: CPU"));
    assert!(!text_shown(&ui.app, "Restart IronTeams to apply"));
}

#[test]
fn a_gpu_that_could_not_start_shows_the_cpu_as_running_and_says_so() {
    use crate::renderer::Started;
    use appearance::Renderer::{Cpu, Gpu};
    let (ui, _) = graphics_ui(
        "graphics-fallback",
        Gpu,
        Started {
            wanted: Gpu,
            running: Cpu,
        },
    );
    let app = &ui.app;
    assert!(checked(app, GPU_PILL), "the saved choice stays");
    assert!(text_shown(app, "Running: CPU"), "the effective renderer");
    assert!(text_shown(
        app,
        "GPU graphics are not available here, using CPU"
    ));
    assert!(
        !text_shown(app, "Restart IronTeams to apply"),
        "the choice is what this start asked for"
    );
}

#[test]
fn changing_graphics_saves_it_and_asks_for_a_restart_without_changing_what_runs() {
    use crate::renderer::Started;
    use appearance::Renderer::{Cpu, Gpu};
    let (ui, config) = graphics_ui("graphics-change", Cpu, Started::default());
    let app = &ui.app;
    assert!(!text_shown(app, "Restart IronTeams to apply"));

    press(app, GPU_PILL);
    assert_eq!(Local::load(&config).general.renderer, Gpu);
    assert!(checked(app, GPU_PILL));
    assert!(text_shown(app, "Restart IronTeams to apply"));
    assert!(
        text_shown(app, "Running: CPU"),
        "the renderer cannot change while the app runs"
    );

    press(app, "Restart now");
    assert_eq!(*ui.log.borrow(), ["restart"]);

    // Back to what is running: nothing to apply.
    press(app, CPU_PILL);
    assert_eq!(Local::load(&config).general.renderer, Cpu);
    assert!(!text_shown(app, "Restart IronTeams to apply"));
}

/// Chats > Scrolling: the mouse wheel speed is 2.5 times a notch until it is changed, a choice
/// is saved and read again by the next window, and a value out of range is brought into it.
#[test]
fn the_chats_page_sets_the_mouse_wheel_speed_and_keeps_it() {
    let ui = window(Home::new("wheel-speed"));
    let app = &ui.app;
    let config = ui.home.paths().config_dir;
    tall_window(app);
    open_page(app, "chats");
    assert_eq!(store(app).get_wheel_speed(), 2.5);
    assert!(checked(app, "Mouse wheel speed: 2.5×"));
    press(app, "Mouse wheel speed: 4×");
    assert_eq!(store(app).get_wheel_speed(), 4.0);
    assert!(checked(app, "Mouse wheel speed: 4×"));
    assert_eq!(Local::load(&config).general.wheel_speed, 4.0);
    let again = window(Home(ui.home.0.clone()));
    assert_eq!(
        store(&again.app).get_wheel_speed(),
        4.0,
        "a new window starts with the saved speed"
    );
    store(app).invoke_command("wheel-speed".into(), "40".into());
    assert_eq!(store(app).get_wheel_speed(), 5.0, "at most 5 times");
    store(app).invoke_command("wheel-speed".into(), "0.1".into());
    assert_eq!(store(app).get_wheel_speed(), 1.0, "at least once");
    assert_eq!(Local::load(&config).general.wheel_speed, 1.0);
}

/// Chats > Ticket links: the pairs the engine learned are listed with how often they were seen, a
/// prefix with two workspaces says so, and Remove sends that pair to the engine.
#[test]
fn the_chats_page_lists_the_ticket_links_and_removes_a_pair() {
    use crate::backend::settings::SettingsCmd;
    const EMPTY: &str =
        "No ticket links yet. They appear after someone in your organization sends a Linear link.";
    const CONFLICT: &str = "A prefix with two workspaces has its links off until you remove one.";
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("ticket-links"), Some(tx.clone()), false);
    let app = &ui.app;
    crate::ui::tickets::install(app, tx);
    tall_window(app);
    open_page(app, "chats");
    while rx.try_recv().is_ok() {}
    let shown = |label: &str| {
        for _ in 0..3 {
            testing::mock_elapsed_time(std::time::Duration::from_millis(16));
        }
        ElementHandle::find_by_accessible_label(app, label).count()
    };
    assert_eq!(
        shown(EMPTY),
        1,
        "nothing learned yet says when links appear"
    );
    assert_eq!(shown(CONFLICT), 0);

    let row = |prefix: &str, workspace: &str, seen: u32, conflict: bool| render::TicketRow {
        prefix: prefix.into(),
        workspace: workspace.into(),
        seen,
        conflict,
    };
    UiHandle::new(app.as_weak()).ticket_links(vec![
        row("AGH", "acme", 14, false),
        row("OPS", "acme", 5, true),
        row("OPS", "acme-labs", 1, true),
    ]);
    assert_eq!(shown(EMPTY), 0);
    assert_eq!(shown(CONFLICT), 1);
    let agh = control(app, "AGH");
    assert_eq!(
        agh.accessible_description().as_deref(),
        Some("linear.app/acme  ·  Seen: 14")
    );
    let ops: Vec<ElementHandle> = ElementHandle::find_by_accessible_label(app, "OPS")
        .filter(|e| e.accessible_role() != Some(AccessibleRole::Text))
        .collect();
    assert_eq!(ops.len(), 2, "one row for each workspace of OPS");
    for (e, workspace) in ops.iter().zip(["acme", "acme-labs"]) {
        let words = e.accessible_description().unwrap_or_default().to_string();
        assert!(
            words.starts_with(&format!("linear.app/{workspace}")),
            "{words}"
        );
        assert!(
            words.contains("Conflict: links are off until one is removed"),
            "{words}"
        );
    }

    press(app, "Remove AGH linear.app/acme");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Settings(SettingsCmd::RemoveTicketLink(p, w))) if p == "AGH" && w == "acme"
    ));
    press(app, "Remove OPS linear.app/acme-labs");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Settings(SettingsCmd::RemoveTicketLink(p, w))) if p == "OPS" && w == "acme-labs"
    ));

    // The engine's answer after the removals: the conflict is over.
    UiHandle::new(app.as_weak()).ticket_links(vec![row("AGH", "acme", 14, false)]);
    assert_eq!(shown(CONFLICT), 0);
    assert_eq!(
        control(app, "AGH").accessible_description().as_deref(),
        Some("linear.app/acme  ·  Seen: 14")
    );
}

/// Chats > Reactions: a slot opens the reaction picker above Settings, the reaction picked there
/// replaces it (an empty slot adds one) and is kept, and Reset to default brings Teams' four back.
#[test]
fn the_chats_page_chooses_the_quick_reactions_and_resets_them() {
    let ui = window(Home::new("quick-reactions"));
    let app = &ui.app;
    let config = ui.home.paths().config_dir;
    let keys = |app: &AppWindow| -> Vec<String> {
        store(app)
            .get_quick_reactions()
            .iter()
            .map(|i| i.key.to_string())
            .collect()
    };
    let pick = |name: &str| {
        let cell = ElementHandle::find_by_element_id(app, "ReactionPicker::cell")
            .find(|c| label(c) == name)
            .unwrap_or_else(|| panic!("no {name:?} in the picker"));
        click(&cell);
    };
    // The Chat list section above Reactions pushes its rows out of a window of the usual height.
    tall_window(app);
    open_page(app, "chats");
    assert_eq!(keys(app), ["like", "heart", "laugh", "surprised"]);

    // An empty slot adds.
    press(app, "Quick reaction 5: empty");
    assert!(app.get_picker_open());
    assert_eq!(app.get_picker_msg_id(), "quick-slot");
    pick("Sad");
    assert!(!app.get_picker_open());
    assert_eq!(keys(app), ["like", "heart", "laugh", "surprised", "sad"]);
    assert_eq!(
        Local::load(&config).general.quick_reactions,
        ["like", "heart", "laugh", "surprised", "sad"]
    );

    // A filled slot is replaced.
    press(app, "Quick reaction 1: Like");
    pick("Angry");
    assert_eq!(keys(app), ["angry", "heart", "laugh", "surprised", "sad"]);

    // A new window starts with the saved reactions.
    let again = window(Home(ui.home.0.clone()));
    assert_eq!(keys(&again.app).len(), 5);

    // Only reactions Teams accepts are kept.
    store(app).invoke_command("quick-reaction".into(), "0:follow".into());
    store(app).invoke_command("quick-reaction".into(), "x:like".into());
    assert_eq!(keys(app)[0], "angry");

    press(app, "Reset to default");
    assert_eq!(keys(app), ["like", "heart", "laugh", "surprised"]);
    assert_eq!(
        Local::load(&config).general.quick_reactions,
        ["like", "heart", "laugh", "surprised"]
    );
}

/// General > Start: IronTeams opens on Chat until another page is chosen; the choice is saved
/// and read again by the next window, and a name that is not a page gives the default.
#[test]
fn the_general_page_sets_the_start_page_and_keeps_it() {
    let ui = window(Home::new("start-page"));
    let app = &ui.app;
    let config = ui.home.paths().config_dir;
    open_page(app, "general");
    assert_eq!(store(app).get_start_page(), "chat");
    assert!(checked(app, "When IronTeams starts, open: Chat"));
    press(app, "When IronTeams starts, open: Calendar");
    assert_eq!(store(app).get_start_page(), "calendar");
    assert!(checked(app, "When IronTeams starts, open: Calendar"));
    assert_eq!(
        Local::load(&config).general.start_page,
        appearance::general::StartPage::Calendar
    );
    let again = window(Home(ui.home.0.clone()));
    assert_eq!(store(&again.app).get_start_page(), "calendar");
    press(app, "When IronTeams starts, open: Where I left off");
    assert_eq!(
        Local::load(&config).general.start_page,
        appearance::general::StartPage::Last
    );
    store(app).invoke_command("start-page".into(), "onedrive".into());
    assert_eq!(
        store(app).get_start_page(),
        "chat",
        "not a page: the default"
    );
    assert_eq!(
        Local::load(&config).general.start_page,
        appearance::general::StartPage::Chat
    );
}

/// The general page's rows all work: none is greyed out with "not available".
#[test]
fn the_general_page_confirms_leaving_and_chooses_how_the_arrow_keys_open() {
    let ui = window(Home::new("general-rows"));
    let app = &ui.app;
    let config = ui.home.config_dir();
    open_page(app, "general");
    tall_window(app);
    assert!(!text_shown(app, "Not available in IronTeams yet."));
    assert!(find_label(app, "New meeting controls").is_empty());

    const LEAVE: &str = "Ask me to confirm when I leave a meeting";
    assert!(!checked(app, LEAVE), "off by default, as in Teams");
    press(app, LEAVE);
    assert!(checked(app, LEAVE));
    assert!(store(app).get_confirm_leave());
    assert!(Local::load(&config).calls.confirm_leave);

    const ENTER: &str = "Use Enter or Spacebar to show content";
    assert!(!checked(app, ENTER));
    press(app, ENTER);
    assert!(store(app).get_enter_shows());
    assert!(Local::load(&config).general.enter_shows_content);
    let again = window(Home(ui.home.0.clone()));
    assert!(store(&again.app).get_confirm_leave() && store(&again.app).get_enter_shows());

    // The shortcuts row is a way to the Keyboard shortcuts page.
    press(app, "See keyboard shortcuts");
    assert_eq!(value_of(app, "Settings page"), "Keyboard shortcuts");
}

/// Settings › General › Prayer times: off until switched on, the city picker and today's five
/// prayers only while it is on, the choice kept in `prayer.json`.
#[test]
fn the_prayer_times_switch_is_off_until_switched_on_and_kept() {
    let ui = window(Home::new("prayer-times"));
    let app = &ui.app;
    let config = ui.home.config_dir();
    open_page(app, "general");
    tall_window(app);

    const SWITCH: &str = "Change my status at prayer times";
    assert!(!checked(app, SWITCH), "off by default");
    assert!(!text_shown(app, "City"), "no choices while it is off");
    assert_eq!(store(app).get_prayer_rows().row_count(), 0);

    press(app, SWITCH);
    assert!(checked(app, SWITCH));
    assert!(text_shown(app, "City"));
    let g = store(app);
    assert!(g.get_prayer_on());
    assert_eq!(g.get_prayer_city().as_str(), "Cairo");
    assert_eq!(
        (g.get_prayer_start().as_str(), g.get_prayer_lasts().as_str()),
        ("10", "20")
    );
    assert_eq!(g.get_prayer_rows().row_count(), 5);

    let saved = Local::load(&config).prayer;
    assert!(saved.enabled);
    assert_eq!((saved.start_after_min, saved.lasts_min), (10, 20));

    // The picker hands the city back as shown; a choice that is not on offer is ignored.
    g.invoke_command("prayer-city".into(), "Luxor".into());
    g.invoke_command("prayer-lasts".into(), "45".into());
    g.invoke_command("prayer-start".into(), "5".into());
    let saved = Local::load(&config).prayer;
    assert_eq!(
        (saved.city.as_str(), saved.start_after_min, saved.lasts_min),
        ("Luxor", 5, 20)
    );
    assert_eq!(g.get_prayer_city().as_str(), "Luxor");
}

/// Spell check languages: the installed dictionaries by name, up to three, the last one kept;
/// English and Arabic until the user chooses.
#[test]
fn spell_check_languages_are_chosen_from_the_installed_dictionaries() {
    use slint::Model;
    let home = Home::new("spell-languages");
    let dicts = home.config_dir().join("dictionaries");
    std::fs::create_dir_all(&dicts).unwrap();
    for stem in ["en_US", "ar", "fr_FR", "de_DE"] {
        std::fs::write(dicts.join(format!("{stem}.dic")), "1\nx\n").unwrap();
        std::fs::write(dicts.join(format!("{stem}.aff")), "SET UTF-8\n").unwrap();
    }
    let ui = window(home);
    let app = &ui.app;
    let config = ui.home.config_dir();
    open_page(app, "general");
    tall_window(app);
    let in_use = |app: &AppWindow| -> Vec<String> {
        store(app)
            .get_spell_languages()
            .iter()
            .map(|p| p.mri.to_string())
            .collect()
    };
    let choices = |app: &AppWindow| -> Vec<String> {
        store(app)
            .get_spell_choices()
            .iter()
            .map(|c| c.to_string())
            .collect()
    };
    assert!(store(app).get_spell_installed());
    assert_eq!(in_use(app), ["en_US", "ar"], "the default");
    assert!(choices(app).contains(&"French (France)".to_string()));
    assert!(!choices(app).contains(&"Arabic".to_string()));

    store(app).invoke_command("spell-language-add".into(), "French (France)".into());
    assert_eq!(in_use(app), ["en_US", "ar", "fr_FR"]);
    assert_eq!(
        Local::load(&config).general.spell_languages,
        ["en_US", "ar", "fr_FR"]
    );
    assert!(choices(app).is_empty(), "three is the most");
    assert!(find_label(app, "Add a spell check language").is_empty());
    store(app).invoke_command("spell-language-add".into(), "German (Germany)".into());
    assert_eq!(in_use(app).len(), 3);

    press(app, "Remove Arabic");
    press(app, "Remove English (United States)");
    assert_eq!(in_use(app), ["fr_FR"]);
    assert_eq!(Local::load(&config).general.spell_languages, ["fr_FR"]);
    assert!(
        find_label(app, "Remove French (France)").is_empty(),
        "the last language stays"
    );
    store(app).invoke_command("spell-language-remove".into(), "fr_FR".into());
    assert_eq!(in_use(app), ["fr_FR"]);

    // With no dictionary on the computer the section says how to get one.
    store(app).set_spell_installed(false);
    assert!(text_shown(
        app,
        "No spelling dictionaries are installed on this computer. Install the spelling dictionary for your language from your system's software center (it is usually called hunspell and the language, for example hunspell-en-us), then open Settings again."
    ));
}

#[test]
fn find_in_settings_reaches_the_chats_page() {
    let ui = window(Home::new("chats-find"));
    let app = &ui.app;
    open_page(app, "general");
    control(app, "Find in Settings").set_accessible_value("link preview");
    press(app, "Result: Link previews in Chats and channels");
    assert_eq!(value_of(app, "Settings page"), "Chats and channels");
}
#[test]
fn activity_notification_settings_entry_opens_the_notifications_page() {
    let ui = window(Home::new("activity"));
    let app = &ui.app;
    app.set_view("activity".into());
    ElementHandle::find_by_element_id(app, "ActivityView::more")
        .next()
        .unwrap()
        .mock_single_click(PointerEventButton::Left);
    ElementHandle::find_by_element_id(app, "ActivityView::settings-entry")
        .next()
        .unwrap()
        .mock_single_click(PointerEventButton::Left);
    assert!(store(app).get_open());
    assert_eq!(store(app).get_page(), "notifications");
    assert_eq!(value_of(app, "Settings page"), "Notifications and activity");
    // Not read from Teams yet: the types are listed, nothing is selected.
    tall_window(app);
    assert!(!checked(app, "Chat messages: Off"));
}

/// Settings covers the page right of the rail. A click on the rail leaves Settings for that
/// page, as in Teams, even for the page that is already open under it.
#[test]
fn a_rail_click_closes_settings_and_opens_the_page() {
    let ui = window(Home::new("rail"));
    let app = &ui.app;
    let rail = |label: &str| {
        ElementHandle::find_by_accessible_label(app, label)
            .find(|e| e.absolute_position().x < 68.)
            .unwrap_or_else(|| panic!("rail entry {label}"))
    };
    app.set_view("chat".into());
    open_page(app, "general");
    assert!(store(app).get_open());
    rail("Chat").mock_single_click(PointerEventButton::Left);
    testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    assert!(!store(app).get_open(), "Settings closed for the chat");
    assert_eq!(app.get_view(), "chat");

    open_page(app, "privacy");
    assert!(store(app).get_open());
    rail("Teams").mock_single_click(PointerEventButton::Left);
    testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    assert!(!store(app).get_open(), "Settings closed for Teams");
    assert_eq!(app.get_view(), "teams");
}

#[test]
fn the_page_list_and_find_in_settings_switch_pages() {
    let ui = window(Home::new("nav"));
    let app = &ui.app;
    open_page(app, "general");
    for (tab, title) in [
        ("Privacy", "Privacy"),
        ("Devices", "Devices"),
        ("Accounts and orgs", "Accounts and orgs"),
        ("About", "About"),
        ("Appearance", "Appearance"),
    ] {
        press(app, tab);
        assert_eq!(value_of(app, "Settings page"), title);
        assert!(checked(app, tab), "{tab} is the selected tab");
    }
    // The Devices page listed the (fake) devices, raw entries hidden.
    press(app, "Devices");
    assert!(
        ElementHandle::find_by_accessible_label(app, "Speaker: PipeWire")
            .next()
            .is_some()
    );

    // Find in Settings.
    let find = control(app, "Find in Settings");
    find.set_accessible_value("captions");
    assert!(store(app).get_found().row_count() >= 3);
    press(app, "Result: Always show captions in Accessibility");
    assert_eq!(store(app).get_query(), "");
    assert_eq!(value_of(app, "Settings page"), "Accessibility");

    store(app).invoke_close();
    assert!(!store(app).get_open());
}

#[test]
fn the_calls_page_picks_a_ringtone_and_waits_for_teams_for_forwarding() {
    let home = Home::new("ringtone");
    let dir = home.paths().config_dir;
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "general");
    press(app, "Calls");
    tall_window(app);
    assert_eq!(value_of(app, "Settings page"), "Calls");
    assert!(
        checked(app, "Ringtone: Default"),
        "Teams' own default ring is the default"
    );
    assert_eq!(store(app).get_ringtone(), "default");
    // Teams' ringtones come first, in Teams' order, then IronTeams's and the older ones.
    assert_listed_first(
        app,
        "Ringtone",
        "Default",
        &[
            "Beep",
            "Bubbles (Loud)",
            "Ring Ring",
            "Wobble",
            "IronTeams",
            "Chime",
            "Soft",
            "Pulse",
            "Custom file",
        ],
    );
    assert_listed_first(app, "Ringtone", "Wobble", &["IronTeams", "Custom file"]);
    assert!(!checked(app, "Ringtone: IronTeams"));
    assert!(!checked(app, "Ringtone: Beep"));
    // A Teams ringtone is a pick like any other, and Play previews what is picked.
    press(app, "Ringtone: Ripple");
    assert_eq!(store(app).get_ringtone(), "ripple");
    assert_eq!(Local::load(&dir).calls.ringtone.slug(), "ripple");
    assert!(checked(app, "Ringtone: Ripple"));
    press(app, "Play ringtone");
    assert_eq!(*ui.log.borrow(), ["play Ringtone ripple "]);
    ui.log.borrow_mut().clear();
    press(app, "Ringtone: Default");
    assert_eq!(Local::load(&dir).calls.ringtone, RingtoneChoice::Teams);
    press(app, "Play ringtone");
    assert_eq!(*ui.log.borrow(), ["play Ringtone default "]);

    press(app, "Ringtone: Soft");
    assert_eq!(store(app).get_ringtone(), "soft");
    assert!(checked(app, "Ringtone: Soft"));
    assert_eq!(Local::load(&dir).calls.ringtone, RingtoneChoice::Soft);
    // Play sends the preview command for the choice, and changes nothing.
    press(app, "Play ringtone");
    assert_eq!(ui.log.borrow().last().unwrap(), "play Ringtone soft ");
    assert_eq!(Local::load(&dir).calls.ringtone, RingtoneChoice::Soft);

    // The answering rules live in Teams: until Teams answers, they show and can't change
    // (`ui_tests/call_rules.rs` has them read).
    for label in [
        "When I get a call: Ring me",
        "If unanswered: Voicemail",
        "Ring for: 20 seconds",
    ] {
        let option = ElementHandle::find_by_accessible_label(app, label)
            .next()
            .unwrap_or_else(|| panic!("no {label}"));
        assert_eq!(option.accessible_enabled(), Some(false), "{label}");
    }
    // No dead "Record a greeting" button: recording is a call IronTeams cannot place.
    assert!(find_label(app, "Record a greeting").is_empty());

    // Find in Settings leads to the page.
    control(app, "Find in Settings").set_accessible_value("ringtone");
    press(app, "Result: Ringtone in Calls");
    assert_eq!(value_of(app, "Settings page"), "Calls");
}

#[test]
fn a_find_result_scrolls_its_setting_into_view() {
    // "Ask about call quality after calls" sits at the bottom of Devices: opening the page alone
    // left it below the window.
    let ui = window(Home::new("find-scroll"));
    let app = &ui.app;
    app.window().set_size(LogicalSize::new(1200., 500.));
    open_page(app, "general");
    let find = control(app, "Find in Settings");
    find.set_accessible_value("call quality");
    press(app, "Result: Ask about call quality after calls in Devices");
    assert_eq!(value_of(app, "Settings page"), "Devices");
    for _ in 0..4 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(100));
    }
    let pill =
        ElementHandle::find_by_accessible_label(app, "Ask about call quality after calls: Always")
            .next()
            .expect("the setting is in view");
    let (y, h) = (pill.absolute_position().y, pill.size().height);
    assert!(
        y >= 0. && y + h <= 500.,
        "the setting is in view: y={y} h={h}"
    );
}

#[test]
fn a_find_result_above_the_scrolled_page_comes_back_into_view() {
    // The page is already open and scrolled down to a lower setting: the next result's row sits
    // above the window, at a negative place.
    let ui = window(Home::new("find-scroll-up"));
    let app = &ui.app;
    app.window().set_size(LogicalSize::new(1200., 500.));
    open_page(app, "appearance");
    for (query, result, shown) in [
        (
            "show avatars",
            "Result: Show avatars in Appearance",
            "Show avatars",
        ),
        (
            "font size",
            "Result: Font size in Appearance",
            "Larger font",
        ),
    ] {
        control(app, "Find in Settings").set_accessible_value(query);
        press(app, result);
        for _ in 0..4 {
            testing::mock_elapsed_time(std::time::Duration::from_millis(100));
        }
        let row = ElementHandle::find_by_accessible_label(app, shown)
            .next()
            .unwrap_or_else(|| panic!("{shown:?} is in view"));
        let (y, h) = (row.absolute_position().y, row.size().height);
        assert!(
            y >= 0. && y + h <= 500.,
            "{shown:?} is in view: y={y} h={h}"
        );
    }
}

#[test]
fn theme_choice_changes_the_theme_global_live() {
    let ui = window(Home::new("theme"));
    let app = &ui.app;
    open_page(app, "appearance");
    press(app, "Theme: IronTeams Light");
    let t = app.global::<Theme>();
    assert!(!t.get_dark());
    assert_eq!(t.get_main(), slint::Color::from_rgb_u8(0xff, 0xff, 0xff));
    assert_eq!(t.get_fg(), slint::Color::from_rgb_u8(0x24, 0x24, 0x24));
    assert!(checked(app, "Theme: IronTeams Light"));
    assert!(!checked(app, "Theme: IronTeams Dark"));
    assert_eq!(store(app).get_theme_shown(), "light");

    press(app, "Theme: IronTeams Dark");
    assert!(t.get_dark());
    assert_eq!(t.get_main(), slint::Color::from_rgb_u8(0x14, 0x14, 0x14));

    // An accent colour and high contrast reach the same global.
    tall_window(app);
    press(app, "Accent colour: Blue");
    assert_eq!(
        t.get_accent_strong(),
        slint::Color::from_rgb_u8(0x0f, 0x6c, 0xbd)
    );
    open_page(app, "accessibility");
    press(app, "High contrast: On");
    assert!(t.get_high_contrast());
    assert_eq!(t.get_main(), slint::Color::from_rgb_u8(0, 0, 0));
    assert_eq!(t.get_border(), slint::Color::from_rgb_u8(0xff, 0xff, 0xff));
}

#[test]
fn regions_default_to_the_content_colours() {
    let ui = window(Home::new("regions"));
    let t = ui.app.global::<Theme>();
    assert_eq!(t.get_call(), t.get_content());
    assert_eq!(t.get_nav().bg, t.get_content().panel);
    // The flat colours are the content's.
    assert_eq!(t.get_main(), t.get_content().bg);
    assert_eq!(t.get_panel(), t.get_content().panel);
    assert_eq!(t.get_dark(), t.get_content().dark);
}

#[test]
fn look_reaches_an_open_popout() {
    let ui = window(Home::new("popout-look"));
    let app = &ui.app;
    let cw = crate::ChatWindow::new().unwrap();
    crate::ui::popout::set_popout_for_test(cw.clone_strong());
    open_page(app, "appearance");
    // The page is taller than the window: the accent row is under the theme gallery.
    tall_window(app);
    press(app, "Accent colour: Blue");
    let pt = cw.global::<Theme>();
    assert_eq!(
        pt.get_content().accent_strong,
        slint::Color::from_rgb_u8(0x0f, 0x6c, 0xbd)
    );
    assert_eq!(pt.get_content(), app.global::<Theme>().get_content());
    assert!(!pt.get_h24());
    open_page(app, "general");
    // The page is taller than the window: its last sections are below it.
    tall_window(app);
    press(app, "Time format: 24-hour (13:30)");
    assert!(pt.get_h24(), "the popout's time labels follow");
    assert!(app.global::<Theme>().get_h24());
}

#[test]
fn a_mention_colour_change_asks_for_a_redraw() {
    use crate::backend::settings::SettingsCmd;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("mention-redraw"), Some(tx), false);
    let app = &ui.app;
    open_page(app, "appearance");
    // The page is taller than the window: its last sections are below it.
    tall_window(app);
    while rx.try_recv().is_ok() {}
    press(app, "Accent colour: Blue");
    assert!(
        matches!(rx.try_recv(), Ok(Cmd::Settings(SettingsCmd::Redraw))),
        "the loaded messages are drawn again with the new mention colour"
    );
    assert!(rx.try_recv().is_err());
    // A message style tried from Customize (the look owns it from L5).
    store(app).invoke_command("look-set".into(), "ms=flat".into());
    assert!(
        rx.try_recv().is_err(),
        "the mention colour did not change: nothing to draw again"
    );
}

#[test]
fn the_same_look_is_not_applied_twice() {
    use appearance::{PortalChange, PortalScheme};
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("same-look"), Some(tx), false);
    let app = &ui.app;
    while rx.try_recv().is_ok() {}
    let redraws = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>| {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter(|c| {
                matches!(
                    c,
                    Cmd::Settings(crate::backend::settings::SettingsCmd::Redraw)
                )
            })
            .count()
    };
    crate::ui::settings::portal_changed(app, PortalChange::ColorScheme(PortalScheme::Light));
    assert!(
        !app.global::<Theme>().get_dark(),
        "the portal turned it light"
    );
    assert_eq!(redraws(&mut rx), 1);
    crate::ui::settings::portal_changed(app, PortalChange::ColorScheme(PortalScheme::Light));
    assert_eq!(redraws(&mut rx), 0, "the same look again: nothing to do");
}

#[test]
fn font_size_and_larger_text_scale_the_theme_font() {
    let ui = window(Home::new("font"));
    let app = &ui.app;
    open_page(app, "appearance");
    // The page is taller than the window: its last sections are below it.
    tall_window(app);
    let t = app.global::<Theme>();
    assert_eq!(t.get_font_scale(), 1.0);
    press(app, "Larger font");
    press(app, "Larger font");
    assert!((t.get_font_scale() - 1.1).abs() < 1e-6);
    assert_eq!(value_of(app, "Current font size"), "110%");
    press(app, "Smaller font");
    assert!((t.get_font_scale() - 1.05).abs() < 1e-6);
    // The window's default font follows the scale.
    open_page(app, "accessibility");
    press(app, "Larger text");
    assert!((t.get_font_scale() - 1.3125).abs() < 1e-5);
    open_page(app, "appearance");
    press(app, "Reset font size");
    assert!(
        (t.get_font_scale() - 1.25).abs() < 1e-6,
        "larger text stays on"
    );
}

/// Customize > Messages (PR L5): the look owns the message style. It starts as Bubbles; a step is
/// tried like any look change, and Keep saves it in styles.json and writes it back to
/// appearance.json for older builds (Dense lines as `compact`). The next window starts with it.
/// The old row on the Appearance page and its command are gone.
#[test]
fn the_appearance_page_sets_the_message_style_and_keeps_it() {
    use appearance::MessageStyle;
    use appearance::styles::Messages;
    let home = Home::new("message-style");
    let dir = home.paths().config_dir;
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "appearance");
    tall_window(app);
    for label in ["Message style: Bubbles", "Message style: Flat"] {
        assert_eq!(
            ElementHandle::find_by_accessible_label(app, label).count(),
            0,
            "{label:?} is not on the page"
        );
    }
    press(app, "Customize");
    assert_eq!(store(app).get_message_style(), "bubbles");
    assert!(checked(app, "Messages: Bubbles"));

    press(app, "Messages: Flat");
    assert_eq!(store(app).get_message_style(), "flat", "tried at once");
    assert!(checked(app, "Messages: Flat"));
    assert_eq!(
        Local::load(&dir).appearance.message_style,
        MessageStyle::Bubbles,
        "a trial is not written"
    );
    press(app, "Keep");
    let saved = Local::load(&dir);
    assert_eq!(
        saved.styles.choice.and_then(|c| c.changes.messages),
        Some(Messages::Flat)
    );
    assert_eq!(saved.appearance.message_style, MessageStyle::Flat);

    press(app, "Messages: Dense lines");
    assert_eq!(store(app).get_message_style(), "compact");
    press(app, "Keep");
    let saved = Local::load(&dir);
    assert_eq!(
        saved.styles.choice.and_then(|c| c.changes.messages),
        Some(Messages::DenseLines)
    );
    assert_eq!(saved.appearance.message_style, MessageStyle::Compact);
    // The old command does nothing now.
    store(app).invoke_command("message-style".into(), "flat".into());
    assert_eq!(store(app).get_message_style(), "compact");
    assert_eq!(
        Local::load(&dir).appearance.message_style,
        MessageStyle::Compact
    );

    let again = window(Home(ui.home.0.clone()));
    assert_eq!(store(&again.app).get_message_style(), "compact");
    std::mem::forget(again.home); // `ui.home` removes the directory
}

/// Appearance > Messages: photos, time stamps and reactions start on, each switch is saved to
/// appearance.json, and the next window starts with the choices.
#[test]
fn the_appearance_page_switches_photos_times_and_reactions_and_keeps_them() {
    let home = Home::new("message-switches");
    let dir = home.paths().config_dir;
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "appearance");
    tall_window(app);
    for label in ["Show avatars", "Show time stamps", "Show reactions"] {
        assert!(checked(app, label), "{label} starts on");
    }
    assert!(store(app).get_show_avatars() && store(app).get_show_timestamps());

    press(app, "Show avatars");
    assert!(!store(app).get_show_avatars());
    assert!(!checked(app, "Show avatars"));
    let saved = Local::load(&dir).appearance;
    assert!(!saved.show_avatars && saved.show_timestamps && saved.show_reactions);

    press(app, "Show time stamps");
    press(app, "Show reactions");
    assert!(!store(app).get_show_timestamps() && !store(app).get_show_reactions());
    let saved = Local::load(&dir).appearance;
    assert!(!saved.show_avatars && !saved.show_timestamps && !saved.show_reactions);
    // The style is a separate setting and stays as it was.
    assert_eq!(saved.message_style, appearance::MessageStyle::Bubbles);
    assert!(ui.log.borrow().is_empty());

    let again = window(Home(ui.home.0.clone()));
    assert!(!store(&again.app).get_show_avatars());
    assert!(!store(&again.app).get_show_timestamps());
    assert!(!store(&again.app).get_show_reactions());

    std::mem::forget(again.home); // `ui.home` removes the directory
}

/// The Find box of Settings has a clear button while it holds text.
#[test]
fn the_find_box_in_settings_has_a_clear_button() {
    let ui = window(Home::new("find-clear"));
    let app = &ui.app;
    open_page(app, "general");
    assert!(find_label(app, "Clear search").is_empty());
    control(app, "Find in Settings").set_accessible_value("sound");
    assert_eq!(store(app).get_query(), "sound");
    press(app, "Clear search");
    assert_eq!(store(app).get_query(), "");
    assert!(find_label(app, "Clear search").is_empty());
}

/// "Message density" did nothing, so the row and its search entry are gone. A file saved by an
/// older version may still hold the choice: it is read without a problem and then ignored.
#[test]
fn the_message_density_setting_is_gone_and_an_old_saved_value_is_ignored() {
    let home = Home::new("density-gone");
    let dir = home.paths().config_dir;
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("appearance.json"),
        r#"{"density":"compact","message_style":"flat"}"#,
    )
    .unwrap();
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "appearance");
    tall_window(app);
    for label in ["Message density: Comfy", "Message density: Compact"] {
        assert_eq!(
            ElementHandle::find_by_accessible_label(app, label).count(),
            0,
            "{label:?} is not on the page"
        );
    }
    // The rest still loads from the same file: with no styles.json, the look is derived from it
    // and draws Flat messages.
    assert_eq!(store(app).get_message_style(), "flat");
    assert_eq!(
        appearance::styles_file::from_legacy(Local::load(&dir).appearance.message_style)
            .changes
            .messages,
        Some(appearance::styles::Messages::Flat)
    );
    assert!(crate::backend::settings::find("message density").is_empty());
    assert!(crate::backend::settings::find("comfy").is_empty());
    assert!(ui.log.borrow().is_empty());
}

#[test]
fn local_preferences_round_trip_through_the_temp_home() {
    let home = Home::new("roundtrip");
    let dir = home.paths().config_dir;
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "appearance");
    // The page is taller than the window: its last sections are below it.
    tall_window(app);
    // The message style is the look's (Customize > Messages): Keep writes it to appearance.json.
    store(app).invoke_command("look-set".into(), "ms=flat".into());
    store(app).invoke_command("look-keep".into(), "".into());
    open_page(app, "files");
    press(app, "Open files in: Desktop app");
    open_page(app, "general");
    press(app, "Time format: 24-hour (13:30)");
    press(app, "Start IronTeams when I sign in");
    open_page(app, "devices");
    press(app, "Microphone: Default microphone (default)");

    let saved = Local::load(&dir);
    assert_eq!(
        saved.appearance.message_style,
        appearance::MessageStyle::Flat
    );
    assert_eq!(
        saved.files.open_office_in,
        crate::backend::settings::OpenFilesIn::Desktop
    );
    assert_eq!(saved.general.time_format, appearance::TimeFormat::H24);
    assert!(saved.general.auto_start);
    assert_eq!(saved.devices.microphone.as_deref(), Some("alsa:default"));
    assert!(dir.join("appearance.json").is_file());
    // The toggle wrote the real autostart entry (under the temp home), starting hidden.
    let entry = tray::autostart::entry_path_in(&ui.home.0.join("xdg"));
    let desktop = std::fs::read_to_string(&entry).unwrap();
    assert!(desktop.contains("--hidden"), "{desktop}");
    assert!(ui.log.borrow().is_empty());

    // A new window over the same home starts with the saved choices.
    let again = window(Home(ui.home.0.clone()));
    assert_eq!(store(&again.app).get_message_style(), "flat");
    assert_eq!(store(&again.app).get_time_format(), "h24");
    std::mem::forget(again.home); // `ui.home` removes the directory
}

pub(super) fn server(privacy: PrivacySettings) -> ServerData {
    ServerData {
        chat_service: "https://chat.invalid".into(),
        middle_tier: "https://mt.invalid".into(),
        notifications: Some(NotificationSettings::from_properties(
            &serde_json::json!({}),
        )),
        privacy: Some(privacy),
        blocked: vec![("8:orgid:blocked-1".into(), "Blocked Person".into())],
        me_name: "Test User".into(),
        ..Default::default()
    }
}

#[test]
fn sound_switches_and_meeting_chats_build_the_teams_write() {
    let ui = window(Home::new("sounds"));
    let app = &ui.app;
    open_page(app, "notifications");
    // The page's sound and preview rows sit below the notification style and the banner rows.
    tall_window(app);
    let mut d = server(PrivacySettings::default());
    d.notifications = Some(NotificationSettings::from_properties(&serde_json::json!({
        "userPersonalSettings": serde_json::json!({
            "toastSettings": {"ShowPreviewInToasts": "On"},
            "chatSettings": {"meetingChatNotification": "MeetingsUserParticipatesIn"},
        }).to_string()
    })));
    UiHandle::new(app.as_weak()).settings_server(d);
    assert!(checked(app, "Show message preview"));
    assert_eq!(store(app).get_meeting_chat(), "participated");
    press(app, "Show message preview");
    let first = store(app).get_dry_runs().row_data(0).unwrap().to_string();
    assert!(first.contains("ShowPreviewInToasts"), "{first}");
    assert!(first.contains("Off"), "{first}");
}

/// Teams free has no priority access list (its service answers 405): the section is left out of
/// Privacy, not shown greyed out. A work account keeps it.
#[test]
fn a_teams_free_account_has_no_priority_access_section() {
    let ui = window(Home::new("privacy"));
    let app = &ui.app;
    open_page(app, "privacy");
    let mut d = server(PrivacySettings::default());
    d.priority = vec![("8:orgid:priority-1".into(), "Priority Person".into())];
    UiHandle::new(app.as_weak()).settings_server(d);
    let shown = |app: &AppWindow| {
        settle_tree();
        ElementHandle::find_by_accessible_label(app, "Remove Priority Person").count() > 0
    };
    assert!(shown(app), "a work account lists its priority people");
    app.global::<crate::AccountStore>().set_personal(true);
    assert!(!shown(app), "Teams free leaves the section out");
    assert!(
        ElementHandle::find_by_accessible_label(app, "Nobody has priority access.")
            .next()
            .is_none()
    );
    app.global::<crate::AccountStore>().set_personal(false);
    assert!(shown(app));
}

#[test]
fn privacy_toggle_plans_a_dry_run_and_changes_nothing() {
    let ui = window(Home::new("privacy"));
    let app = &ui.app;
    open_page(app, "privacy");
    // Nothing read from Teams: the switches are disabled.
    assert_eq!(
        control(app, "Read receipts").accessible_enabled(),
        Some(false)
    );

    UiHandle::new(app.as_weak()).settings_server(server(PrivacySettings {
        read_receipts: true,
        ..Default::default()
    }));
    assert!(checked(app, "Read receipts"));
    press(app, "Read receipts");

    let runs: Vec<String> = store(app)
        .get_dry_runs()
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(
        runs,
        [
            "PUT https://chat.invalid/v1/users/ME/properties?name=readReceiptsEnabled\n{\"readReceiptsEnabled\":\"false\"}"
        ]
    );
    assert!(
        store(app)
            .get_notice()
            .starts_with("Dry run: Teams was not changed.")
    );
    assert!(
        checked(app, "Read receipts"),
        "Teams still has read receipts on"
    );

    press(app, "Unblock Blocked Person");
    let first = store(app).get_dry_runs().row_data(0).unwrap();
    assert_eq!(
        first,
        "POST https://mt.invalid/beta/userSettings/blocklist/manage\n{\"remove\":[\"8:orgid:blocked-1\"]}"
    );

    // A notification type is planned the same way.
    open_page(app, "notifications");
    tall_window(app);
    press(app, "Chat messages: Off");
    let first = store(app).get_dry_runs().row_data(0).unwrap();
    assert!(
        first.starts_with(
            "PUT https://chat.invalid/v1/users/ME/properties?name=userPersonalSettings"
        )
    );
    assert!(!checked(app, "Chat messages: Off"), "not changed in Teams");
    assert_eq!(store(app).get_dry_runs().row_count(), 3);
}

#[test]
fn sign_out_removes_the_tokens_after_confirming() {
    let ui = window(Home::new("signout").with_accounts());
    let app = &ui.app;
    use session::TokenStore;
    ui.tokens.set("default", "fake-refresh-token").unwrap();
    press(app, "Profile menu");
    press(app, "Sign out of IronTeams");
    assert_eq!(ui.tokens.keys(), ["default"], "asks first");
    press(app, "Cancel");
    press(app, "Sign out of IronTeams");
    press(app, "Yes, sign out");
    assert!(ui.tokens.keys().is_empty());
    assert_eq!(*ui.log.borrow(), ["signed-out"]);
}

#[test]
fn switching_with_nothing_in_flight_writes_the_config_and_relaunches_on_the_account() {
    let home = Home::new("switch").with_accounts();
    let paths = home.paths();
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "accounts");
    // The account's home organization is its entry.
    assert!(checked(app, "Account: Example Org"));

    // Picking the active account does nothing.
    press(app, "Account: Example Org");
    assert!(ui.log.borrow().is_empty());
    assert!(!store(app).get_switch_busy());

    // No engine (still signing in, say): nothing can be in flight, so it switches at once.
    press(app, "Account: second");
    assert_eq!(paths.load_config().unwrap().account, "second");
    assert_eq!(*ui.log.borrow(), ["relaunch second"]);
    assert!(
        !store(app).get_restart_needed(),
        "no \"Restart needed\" for an account switch"
    );
    assert!(!store(app).get_switch_confirm_open());
    assert!(
        store(app).get_switch_busy(),
        "Switching… until the process ends"
    );
}

#[test]
fn the_profile_menu_lists_the_accounts_with_their_saved_unread_counts() {
    let home = Home::new("menu-accounts").with_accounts();
    let paths = home.paths();
    // The second account had 5 unread when it last ran; an account of a kind this version does
    // not know is in the file too.
    paths
        .update_config(|c| {
            c.set_last_unread("second", 5)?;
            c.set_last_unread("default", 9)
        })
        .unwrap();
    let file = paths.config_dir.join("config.json");
    let mut raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let mut other = raw["accounts"][1].clone();
    other["label"] = "home".into();
    other["kind"] = "future".into();
    other["display_name"] = "Home Account".into();
    raw["accounts"].as_array_mut().unwrap().push(other);
    std::fs::write(&file, raw.to_string()).unwrap();

    let ui = window(home);
    let app = &ui.app;
    press(app, "Profile menu");
    // Its home organization names the running account's entry.
    assert!(checked(app, "Switch to Example Org"));
    assert!(!checked(app, "Switch to second"));
    assert_eq!(value_of(app, "Switch to second"), "5 unread");
    // The running account shows no saved count: its badges are live.
    assert_eq!(value_of(app, "Switch to Example Org"), "");
    assert!(
        ElementHandle::find_by_accessible_label(app, "Switch to Home Account")
            .next()
            .is_none(),
        "an account of an unknown kind is not listed"
    );
    // One entry per organization: the home one only once.
    assert_eq!(
        ElementHandle::find_by_accessible_label(app, "Switch to Example Org").count(),
        1
    );
    // Add account and Manage accounts open Settings > Accounts.
    press(app, "Add account");
    assert!(!store(app).get_profile_open());
    assert!(store(app).get_open());
    assert_eq!(store(app).get_page(), "accounts");
    // The chooser is what it opens on.
    control(app, "Work or school account");
    store(app).invoke_close();
    press(app, "Profile menu");
    press(app, "Manage accounts");
    assert_eq!(store(app).get_page(), "accounts");

    // The menu switches too.
    store(app).invoke_close();
    press(app, "Profile menu");
    press(app, "Switch to second");
    assert_eq!(paths.load_config().unwrap().account, "second");
    assert_eq!(*ui.log.borrow(), ["relaunch second"]);
}

#[test]
fn live_counts_of_other_accounts_and_orgs_show_and_a_notification_click_switches() {
    use crate::backend::other_accounts::Badge;
    let home = Home::new("other-accounts").with_accounts();
    let paths = home.paths();
    paths
        .update_config(|c| {
            c.set_last_unread("second", 5)?;
            c.set_orgs(vec![
                session::OrgRef {
                    tenant_id: "home-tenant".into(),
                    name: "Example Org".into(),
                    is_home: true,
                },
                session::OrgRef {
                    tenant_id: "guest-tenant".into(),
                    name: "Guest Org".into(),
                    is_home: false,
                },
            ]);
            Ok(())
        })
        .unwrap();
    let ui = window(home);
    let app = &ui.app;
    let h = crate::ui_api::UiHandle::new(slint::ComponentHandle::as_weak(app));
    h.other_unread(vec![
        Badge {
            label: "second".into(),
            org: None,
            unread: 2,
        },
        Badge {
            label: "default".into(),
            org: Some("guest-tenant".into()),
            unread: 4,
        },
    ]);
    assert_eq!(store(app).get_others_unread(), 6, "the dot on my photo");
    press(app, "Profile menu");
    assert_eq!(value_of(app, "Switch to second"), "2 unread", "live wins");
    assert_eq!(value_of(app, "Switch to Guest Org (Guest)"), "4 unread");
    assert_eq!(value_of(app, "Switch to Example Org"), "");
    // The listeners stopped: the count saved at the last quit again, no dot.
    h.other_unread(vec![]);
    assert_eq!(value_of(app, "Switch to second"), "5 unread");
    assert_eq!(value_of(app, "Switch to Guest Org (Guest)"), "");
    assert_eq!(store(app).get_others_unread(), 0);
    // A click on a notification of the guest organization: the switch, and the new process gets
    // the message's link.
    let link = "msteams:/l/message/19:a@thread.v2/123";
    h.switch_and_open(None, Some("guest-tenant".into()), link.into());
    assert_eq!(paths.load_config().unwrap().tenant, "guest-tenant");
    assert_eq!(
        *ui.log.borrow(),
        [format!("relaunch default@guest-tenant open {link}")]
    );
}

#[test]
fn a_call_in_progress_asks_first_and_cancel_keeps_everything() {
    use crate::backend::InFlight;
    use crate::backend::inflight::CallState;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let home = Home::new("switch-call").with_accounts();
    let paths = home.paths();
    let ui = window_with(home, Some(tx), false);
    let app = &ui.app;
    press(app, "Profile menu");
    while rx.try_recv().is_ok() {}

    press(app, "Switch to second");
    assert!(matches!(rx.try_recv(), Ok(Cmd::InFlight)));
    assert_eq!(
        paths.load_config().unwrap().account,
        "default",
        "nothing is written while the engine is asked"
    );
    assert!(store(app).get_switch_busy());
    // A second pick while one is decided is ignored.
    store(app).invoke_command("switch-account".into(), "second".into());
    assert!(rx.try_recv().is_err());

    UiHandle::new(app.as_weak()).switch_in_flight(InFlight {
        call: CallState::Active {
            with: "Ana Example".into(),
        },
        ..Default::default()
    });
    assert!(store(app).get_switch_confirm_open());
    assert!(!store(app).get_profile_open(), "the question stands alone");
    assert_eq!(
        value_of(app, "Will happen"),
        "End the call with Ana Example"
    );

    press(app, "Cancel");
    assert!(!store(app).get_switch_confirm_open());
    assert!(!store(app).get_switch_busy());
    assert_eq!(paths.load_config().unwrap().account, "default");
    assert!(ui.log.borrow().is_empty(), "no relaunch");
    // A late answer after Cancel changes nothing.
    UiHandle::new(app.as_weak()).switch_in_flight(InFlight::default());
    assert!(ui.log.borrow().is_empty());
}

#[test]
fn unsent_messages_are_counted_and_switch_goes_on() {
    use crate::backend::InFlight;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let home = Home::new("switch-unsent").with_accounts();
    let paths = home.paths();
    let ui = window_with(home, Some(tx), false);
    let app = &ui.app;
    open_page(app, "accounts");
    while rx.try_recv().is_ok() {}
    press(app, "Account: second");
    assert!(matches!(rx.try_recv(), Ok(Cmd::InFlight)));
    UiHandle::new(app.as_weak()).switch_in_flight(InFlight {
        unsent: 2,
        ..Default::default()
    });
    assert_eq!(
        value_of(app, "Will happen"),
        "2 messages will be sent the next time you use this account"
    );
    press(app, "Switch");
    assert!(!store(app).get_switch_confirm_open());
    assert_eq!(paths.load_config().unwrap().account, "second");
    assert_eq!(*ui.log.borrow(), ["relaunch second"]);
}

#[test]
fn an_engine_with_nothing_in_flight_or_no_answer_does_not_ask() {
    use crate::backend::InFlight;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let home = Home::new("switch-quiet").with_accounts();
    let paths = home.paths();
    let ui = window_with(home, Some(tx), false);
    let app = &ui.app;
    open_page(app, "accounts");
    while rx.try_recv().is_ok() {}
    press(app, "Account: second");
    assert!(matches!(rx.try_recv(), Ok(Cmd::InFlight)));
    UiHandle::new(app.as_weak()).switch_in_flight(InFlight::default());
    assert!(!store(app).get_switch_confirm_open());
    assert_eq!(paths.load_config().unwrap().account, "second");
    assert_eq!(*ui.log.borrow(), ["relaunch second"]);

    // An engine that does not answer (signing in): after 2 s the switch goes on.
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let home = Home::new("switch-silent").with_accounts();
    let paths = home.paths();
    let ui = window_with(home, Some(tx), false);
    let app = &ui.app;
    open_page(app, "accounts");
    while rx.try_recv().is_ok() {}
    press(app, "Account: second");
    assert!(matches!(rx.try_recv(), Ok(Cmd::InFlight)));
    testing::mock_elapsed_time(std::time::Duration::from_millis(1000));
    assert!(ui.log.borrow().is_empty(), "still waiting");
    testing::mock_elapsed_time(std::time::Duration::from_millis(1100));
    assert_eq!(paths.load_config().unwrap().account, "second");
    assert_eq!(*ui.log.borrow(), ["relaunch second"]);
}

#[test]
fn switching_back_relaunches_on_the_first_account_and_an_org_pick_names_the_tenant() {
    let home = Home::new("switch-back").with_accounts();
    let paths = home.paths();
    // Account A has a guest organization besides its home one.
    paths
        .update_config(|c| {
            let mut orgs = c.active_account().unwrap().orgs.clone();
            orgs.push(session::OrgRef {
                tenant_id: "guest-tenant".into(),
                name: "Guest Org".into(),
                is_home: false,
            });
            c.set_orgs(orgs);
            Ok(())
        })
        .unwrap();
    let ui = window(home);
    press(&ui.app, "Profile menu");
    press(&ui.app, "Switch to second");
    assert_eq!(*ui.log.borrow(), ["relaunch second"]);
    // The new process (a new window over the same data) runs B; A is picked again.
    let Ui { home, .. } = ui;
    let ui = window(home);
    let app = &ui.app;
    press(app, "Profile menu");
    assert!(checked(app, "Switch to second"));
    press(app, "Switch to Example Org");
    assert_eq!(paths.load_config().unwrap().account, "default");
    assert_eq!(*ui.log.borrow(), ["relaunch default"]);
    // And on A, its guest organization.
    let Ui { home, .. } = ui;
    let ui = window(home);
    let app = &ui.app;
    press(app, "Profile menu");
    assert!(checked(app, "Switch to Example Org"));
    press(app, "Switch to Guest Org (Guest)");
    let cfg = paths.load_config().unwrap();
    assert_eq!(
        (cfg.account.as_str(), cfg.tenant.as_str()),
        ("default", "guest-tenant")
    );
    assert_eq!(*ui.log.borrow(), ["relaunch default@guest-tenant"]);
}

#[test]
fn autostart_switch_follows_and_writes_the_desktop_entry() {
    let home = Home::new("autostart");
    let xdg = home.0.join("xdg");
    // An entry added outside IronTeams shows as on.
    tray::autostart::enable_in(&xdg, "ironteams", None).unwrap();
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "general");
    // The page is taller than the window: its last sections are below it.
    tall_window(app);
    assert!(checked(app, "Start IronTeams when I sign in"));
    press(app, "Start IronTeams when I sign in");
    assert!(!tray::autostart::is_enabled_in(&xdg));
    assert!(!checked(app, "Start IronTeams when I sign in"));
    press(app, "Start IronTeams when I sign in");
    assert!(tray::autostart::is_enabled_in(&xdg));
    let desktop = std::fs::read_to_string(tray::autostart::entry_path_in(&xdg)).unwrap();
    assert!(desktop.contains("--hidden"));
}

#[test]
fn notification_look_switches_start_on_and_save() {
    let home = Home::new("banner-look");
    let dir = home.paths().config_dir;
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "notifications");
    assert!(checked(app, "Show the sender's photo"));
    assert!(checked(app, "Show Reply and Like buttons"));
    press(app, "Show the sender's photo");
    press(app, "Show Reply and Like buttons");
    let g = Local::load(&dir).general;
    assert!(!g.banner_photo && !g.banner_actions);
}

#[test]
fn notification_style_starts_on_teams_cards_and_saves_the_choice() {
    let home = Home::new("notification-style");
    let dir = home.paths().config_dir;
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "notifications");
    tall_window(app);
    assert_eq!(store(app).get_notification_style(), "cards");
    press(app, "Notification style: System notifications");
    assert_eq!(
        Local::load(&dir).general.notification_style,
        appearance::NotificationStyle::System
    );
    assert_eq!(store(app).get_notification_style(), "system");
    press(app, "Notification style: Teams cards");
    assert_eq!(
        Local::load(&dir).general.notification_style,
        appearance::NotificationStyle::Cards
    );
}

#[test]
fn quiet_hours_and_keyword_alerts_save_to_the_temp_home() {
    let _turn = TIME_FORMAT.lock().unwrap_or_else(|e| e.into_inner());
    let home = Home::new("quiet-keywords");
    let dir = home.paths().config_dir;
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "notifications");
    assert!(!checked(app, "Turn on quiet hours"));
    press(app, "Turn on quiet hours");
    let cmd = |name: &str, arg: &str| store(app).invoke_command(name.into(), arg.into());
    cmd("quiet-day", "5"); // Saturday off
    cmd("quiet-start", "23:15");
    cmd("quiet-end", "6:30");
    cmd("quiet-end", "late"); // not a time: ignored
    let q = Local::load(&dir).general.quiet_hours;
    assert!(q.enabled && q.days[0] && !q.days[5]);
    assert_eq!((q.start_min, q.end_min), (23 * 60 + 15, 6 * 60 + 30));
    assert_eq!(
        store(app).get_quiet_start().as_str(),
        appearance::formats::clock(23 * 60 + 15)
    );

    cmd("keyword-add", "  Deploy   window ");
    cmd("keyword-add", "deploy window"); // the same words again
    cmd("keyword-add", "نشر");
    cmd("keyword-add", "   ");
    assert_eq!(
        Local::load(&dir).general.keyword_alerts,
        ["Deploy window", "نشر"]
    );
    assert_eq!(slint::Model::row_count(&store(app).get_keywords()), 2);
    cmd("keyword-remove", "Deploy window");
    assert_eq!(Local::load(&dir).general.keyword_alerts, ["نشر"]);
}

#[test]
fn the_test_sound_shows_what_the_speaker_played() {
    let ui = window(Home::new("test-sound"));
    let app = &ui.app;
    open_page(app, "devices");
    press(app, "Play test sound");
    let g = store(app);
    assert!(!g.get_speaker_testing(), "done playing");
    assert!((g.get_speaker_level() - 0.2).abs() < 1e-6);
    assert_eq!(g.get_notice(), "Played a test sound.");
}

#[test]
fn call_audio_switches_start_on_and_save_with_the_device_prefs() {
    let home = Home::new("call-audio");
    let dir = home.paths().config_dir;
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "devices");
    assert!(checked(app, "Noise suppression: Auto"));
    assert!(checked(app, "Echo cancellation"));
    // Teams' levels: High saves the level, Off turns suppression off and keeps the level.
    press(app, "Noise suppression: High");
    let saved = Local::load(&dir);
    assert!(saved.devices.noise_suppression);
    assert_eq!(saved.devices.noise_level, devices::NoiseLevel::High);
    press(app, "Noise suppression: Off");
    assert!(checked(app, "Noise suppression: Off"));
    let saved = Local::load(&dir);
    assert!(!saved.devices.noise_suppression);
    assert_eq!(saved.devices.noise_level, devices::NoiseLevel::High);
    assert!(saved.devices.echo_cancellation);
    press(app, "Echo cancellation");
    assert!(!Local::load(&dir).devices.echo_cancellation);
    // The call menu's switch turns it back on at the saved level.
    store(app).invoke_command("noise-suppression".into(), "1".into());
    assert_eq!(store(app).get_noise_level(), "high");
    press(app, "Noise suppression: Off");

    // A new window over the same home shows the saved switches.
    let again = window(Home(ui.home.0.clone()));
    assert!(!store(&again.app).get_noise_suppression());
    assert_eq!(store(&again.app).get_noise_level(), "off");
    assert!(!store(&again.app).get_echo_cancellation());
    std::mem::forget(again.home); // `ui.home` removes the directory
}

const FAKE_RELEASE_URL: &str =
    "https://github.com/MohamedEslam04/teams-in-rust/releases/tag/v999.0.0";

/// A fake update check that counts its calls and answers `r` (never the network).
fn fake_update(
    calls: &Arc<AtomicUsize>,
    r: Result<crate::update_check::Release, String>,
) -> impl FnOnce(&mut SettingsEnv) {
    let calls = calls.clone();
    move |e: &mut SettingsEnv| {
        e.hooks.check_update = Arc::new(move || {
            calls.fetch_add(1, Ordering::SeqCst);
            r.clone()
        });
    }
}

fn release(version: &str) -> crate::update_check::Release {
    crate::update_check::Release {
        version: version.into(),
        url: FAKE_RELEASE_URL.into(),
    }
}

#[test]
fn the_update_check_has_no_switch_and_runs_whatever_an_older_settings_file_says() {
    let home = Home::new("update-always");
    let dir = home.paths().config_dir;
    std::fs::create_dir_all(&dir).unwrap();
    // A file from when the check was opt-in and this user had left it off.
    std::fs::write(
        dir.join("general.json"),
        r#"{"check_updates":false,"auto_update":false}"#,
    )
    .unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let ui = window_tweaked(home, fake_update(&calls, Ok(release("999.0.0"))));
    let app = &ui.app;
    assert_eq!(calls.load(Ordering::SeqCst), 1, "the check runs at start");
    assert_eq!(app.get_banner().as_str(), "IronTeams 999.0.0 is available");
    assert!(Local::load(&dir).general.check_updates);
    open_page(app, "about");
    assert!(
        ElementHandle::find_by_accessible_label(app, "Check for updates")
            .next()
            .is_none(),
        "no switch to turn it off"
    );
    // The command of the old switch does nothing.
    store(app).invoke_command("check-updates".into(), "0".into());
    assert!(Local::load(&dir).general.check_updates);
    assert!(
        ElementHandle::find_by_accessible_label(app, "Check now")
            .next()
            .is_some()
    );
}

#[test]
fn a_newer_release_shows_the_banner_and_release_notes_opens_its_page() {
    let home = Home::new("update-newer");
    let calls = Arc::new(AtomicUsize::new(0));
    let ui = window_tweaked(home, fake_update(&calls, Ok(release("999.0.0"))));
    let app = &ui.app;
    open_page(app, "about");
    // The one automatic check of this start.
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(app.get_banner().as_str(), "IronTeams 999.0.0 is available");
    assert_eq!(app.get_banner_action().as_str(), "Release notes");
    assert!(app.get_banner_info());
    assert_eq!(
        store(app).get_update_status().as_str(),
        "Version 999.0.0 available"
    );

    app.invoke_banner_action_clicked();
    assert_eq!(*ui.log.borrow(), [format!("open {FAKE_RELEASE_URL}")]);

    // "Check now" is an explicit extra request; the switch alone does not repeat it.
    press(app, "Check now");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn the_automatic_check_runs_once_at_start() {
    let home = Home::new("update-start");
    let calls = Arc::new(AtomicUsize::new(0));
    let ui = window_tweaked(
        home,
        fake_update(&calls, Ok(release(env!("CARGO_PKG_VERSION")))),
    );
    let app = &ui.app;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    open_page(app, "about");
    assert_eq!(store(app).get_update_status().as_str(), "Up to date");
    assert_eq!(app.get_banner().as_str(), "", "same version: no banner");
    // Opening the page again does not make a second automatic request.
    open_page(app, "about");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn a_failed_check_only_says_so_on_the_about_page() {
    let home = Home::new("update-fail");
    let calls = Arc::new(AtomicUsize::new(0));
    let ui = window_tweaked(home, fake_update(&calls, Err("offline".into())));
    let app = &ui.app;
    open_page(app, "about");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        store(app).get_update_status().as_str(),
        "Could not check for updates"
    );
    assert_eq!(app.get_banner().as_str(), "");
    assert!(!store(app).get_update_available());
}

/// The old "Add account" took a typed name and only saved an empty account that nothing signed in
/// to (and its refusal of an empty name showed at the foot of the page, so the click seemed to do
/// nothing). It is gone: the page offers the two kinds and a pick runs the sign-in.
#[test]
fn the_accounts_page_offers_the_two_kinds_and_no_name_box() {
    let ui = window(Home::new("add-kinds").with_accounts());
    let app = &ui.app;
    open_page(app, "accounts");
    tall_window(app);
    control(app, "Work or school account");
    control(app, "Personal account (Teams free)");
    for gone in [
        "Name for the new account",
        "Add account",
        "Add a Teams (free) account",
    ] {
        assert!(
            ElementHandle::find_by_accessible_label(app, gone)
                .next()
                .is_none(),
            "{gone:?} is gone"
        );
    }
    assert_eq!(store(app).get_add_state(), "");
}

#[test]
fn a_pick_runs_the_sign_in_of_its_kind_with_progress_and_cancel() {
    let ui = window(Home::new("add-run").with_accounts());
    let app = &ui.app;
    open_page(app, "accounts");
    tall_window(app);

    // A work account: the device code shows in the page.
    ADD_SCRIPT.with(|s| {
        s.borrow_mut().push(AddProgress::Code {
            user_code: "ABCD1234".into(),
            url: "https://example.invalid/devicelogin".into(),
        })
    });
    press(app, "Work or school account");
    assert_eq!(*ui.log.borrow(), ["add Work"]);
    assert_eq!(store(app).get_add_state(), "code");
    assert_eq!(store(app).get_add_code(), "ABCD1234");
    press(app, "Copy the code");
    store(app).invoke_command("add-account-open-url".into(), "".into());
    assert_eq!(
        ui.log.borrow()[1..],
        ["copy ABCD1234", "open https://example.invalid/devicelogin"]
    );

    // An organization that refuses the code: the browser, started from the same step.
    ADD_SCRIPT.with(|s| {
        s.borrow_mut()
            .push(AddProgress::Browser { url: String::new() })
    });
    press(app, "Use the browser instead");
    assert_eq!(ui.log.borrow().last().unwrap(), "add WorkBrowser");
    assert!(
        ui.log.borrow().iter().any(|l| l == "add-cancel"),
        "the code sign-in was stopped"
    );
    assert_eq!(store(app).get_add_state(), "browser");

    // Cancel stops the sign-in and shows the chooser again.
    press(app, "Cancel adding the account");
    assert_eq!(ui.log.borrow().last().unwrap(), "add-cancel");
    assert_eq!(store(app).get_add_state(), "");

    // A personal account: the browser, whose page can be opened again.
    ADD_SCRIPT.with(|s| {
        s.borrow_mut().push(AddProgress::Browser {
            url: "https://example.invalid/consumers".into(),
        })
    });
    press(app, "Personal account (Teams free)");
    assert_eq!(ui.log.borrow().last().unwrap(), "add Personal");
    assert!(store(app).get_add_personal());
    assert_eq!(store(app).get_add_state(), "browser");
    press(app, "Open the sign-in page again");
    assert_eq!(
        ui.log.borrow().last().unwrap(),
        "open https://example.invalid/consumers"
    );
}

#[test]
fn a_signed_in_account_is_listed_and_switch_now_relaunches_on_it() {
    let home = Home::new("add-done").with_accounts();
    let paths = home.paths();
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "accounts");
    tall_window(app);
    // What the sign-in saves before it reports (`add_account::record`).
    paths
        .update_config(|c| c.add_account("sam-example.invalid").map(|_| ()))
        .unwrap();
    ADD_SCRIPT.with(|s| {
        s.borrow_mut().extend([
            AddProgress::Saving,
            AddProgress::Added {
                label: "sam-example.invalid".into(),
                name: "Sam Example".into(),
                email: "sam@example.invalid".into(),
                existed: false,
            },
        ])
    });
    press(app, "Work or school account");
    assert_eq!(store(app).get_add_state(), "done");
    assert_eq!(store(app).get_add_name(), "Sam Example");
    assert_eq!(
        paths.load_config().unwrap().account,
        "default",
        "adding does not switch"
    );
    control(app, "Account: sam-example.invalid");
    press(app, "Switch now");
    assert_eq!(paths.load_config().unwrap().account, "sam-example.invalid");
    assert_eq!(
        ui.log.borrow().last().unwrap(),
        "relaunch sam-example.invalid"
    );
}

#[test]
fn an_account_that_was_there_already_is_switched_to_not_added_twice() {
    let home = Home::new("add-existing").with_accounts();
    let paths = home.paths();
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "accounts");
    tall_window(app);
    ADD_SCRIPT.with(|s| {
        s.borrow_mut().push(AddProgress::Added {
            label: "second".into(),
            name: "second".into(),
            email: String::new(),
            existed: true,
        })
    });
    press(app, "Work or school account");
    assert_eq!(paths.load_config().unwrap().accounts.len(), 2);
    assert_eq!(paths.load_config().unwrap().account, "second");
    assert_eq!(ui.log.borrow().last().unwrap(), "relaunch second");
}

#[test]
fn a_refused_sign_in_shows_its_error_in_the_page_and_try_again_goes_back() {
    let ui = window(Home::new("add-error").with_accounts());
    let app = &ui.app;
    open_page(app, "accounts");
    tall_window(app);
    ADD_SCRIPT.with(|s| {
        s.borrow_mut()
            .push(AddProgress::Failed("Sign-in failed: refused".into()))
    });
    press(app, "Personal account (Teams free)");
    assert_eq!(store(app).get_add_state(), "error");
    assert_eq!(store(app).get_add_message(), "Sign-in failed: refused");
    press(app, "Try again");
    assert_eq!(store(app).get_add_state(), "");
    assert_eq!(store(app).get_accounts_status(), "", "nothing was added");
}

#[test]
fn removing_an_account_asks_first_and_forgets_its_tokens_and_entry() {
    use session::TokenStore;
    let home = Home::new("remove").with_accounts();
    let paths = home.paths();
    let ui = window(home);
    let app = &ui.app;
    ui.tokens.set("default", "fake-default").unwrap();
    ui.tokens.set("second", "fake-second").unwrap();
    open_page(app, "accounts");

    // Asks first; Cancel changes nothing.
    press(app, "Remove second");
    assert_eq!(store(app).get_confirm_remove(), "second");
    assert_eq!(ui.tokens.keys(), ["default", "second"]);
    press(app, "Cancel removal");
    assert_eq!(store(app).get_confirm_remove(), "");
    assert_eq!(paths.load_config().unwrap().accounts.len(), 2);

    press(app, "Remove second");
    press(app, "Yes, remove the account");
    let cfg = paths.load_config().unwrap();
    assert_eq!(cfg.accounts.len(), 1);
    assert!(cfg.account_by_label("second").is_none());
    assert_eq!(cfg.account, "default", "the active account is untouched");
    assert_eq!(
        ui.tokens.keys(),
        ["default"],
        "only the removed account's tokens went"
    );
    assert!(session::tokens_revoked("second"));
    assert!(
        !store(app).get_restart_needed(),
        "the running account did not change"
    );
    assert!(store(app).get_accounts_status().contains("Removed"));
    assert!(
        ui.log.borrow().is_empty(),
        "nothing was signed out or restarted"
    );
}

#[test]
fn a_removed_accounts_files_are_deleted() {
    // Issue #287: in the app (`env.background`) the folders are deleted on a thread of their own
    // (`remove_account_cache_soon`), after the tokens are forgotten off the window thread too;
    // that path finishes through `slint::spawn_local`, which needs the event loop these tests do
    // not run, so the inline path is driven here.
    let home = Home::new("remove-files").with_accounts();
    let paths = home.paths();
    let cache = paths.cache_dir.join("accounts").join("second");
    std::fs::create_dir_all(cache.join("images")).unwrap();
    for i in 0..50 {
        std::fs::write(cache.join("images").join(format!("{i}.png")), b"x").unwrap();
    }
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "accounts");
    press(app, "Remove second");
    press(app, "Yes, remove the account");
    assert!(store(app).get_accounts_status().contains("Removed"));
    let started = std::time::Instant::now();
    while cache.exists() {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the files stayed"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn removing_the_active_account_switches_and_asks_for_a_restart() {
    use session::TokenStore;
    let home = Home::new("remove-active").with_accounts();
    let paths = home.paths();
    let ui = window(home);
    let app = &ui.app;
    ui.tokens.set("default", "fake-default").unwrap();
    open_page(app, "accounts");
    press(app, "Remove Test User");
    press(app, "Yes, remove the account");
    let cfg = paths.load_config().unwrap();
    assert_eq!(cfg.account, "second");
    assert!(ui.tokens.keys().is_empty());
    assert!(store(app).get_restart_needed());
}

#[test]
fn refresh_license_asks_the_engine_and_restarts_only_when_it_worked() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("license").with_accounts(), Some(tx), false);
    let app = &ui.app;
    open_page(app, "accounts");
    // The page is taller than the window: its last sections are below it.
    tall_window(app);
    // Opening the page asked for the Teams settings; skip that read.
    while rx.try_recv().is_ok() {}
    press(app, "Refresh license and restart");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Settings(
            crate::backend::settings::SettingsCmd::RefreshLicense
        ))
    ));
    assert!(
        ui.log.borrow().is_empty(),
        "no restart before the engine answers"
    );

    let handle = UiHandle::new(app.as_weak());
    handle.settings_license(Err("no network".into()));
    assert!(
        ui.log.borrow().is_empty(),
        "a failed refresh does not restart"
    );
    assert!(store(app).get_notice().contains("no network"));
    handle.settings_license(Ok(()));
    assert_eq!(*ui.log.borrow(), ["restart"]);
}

#[test]
fn the_test_notification_button_raises_a_desktop_notification() {
    let ui = window(Home::new("test-notify"));
    let app = &ui.app;
    open_page(app, "notifications");
    press(app, "Test notification");
    assert_eq!(*ui.log.borrow(), ["test-notification"]);
    assert!(store(app).get_notice().contains("test notification"));
}

/// The tests that change the process-wide time format take turns.
static TIME_FORMAT: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn switching_the_time_format_changes_the_time_on_a_message() {
    let _turn = TIME_FORMAT.lock().unwrap_or_else(|e| e.into_inner());
    let set = |f: appearance::TimeFormat| {
        appearance::formats::set_from(&appearance::GeneralPrefs {
            time_format: f,
            ..Default::default()
        })
    };
    let h = Harness::new();
    let run = h.runner();
    h.select(BACKEND);
    let first = |h: &Harness| {
        h.app
            .get_messages()
            .iter()
            .map(|m| m.time.to_string())
            .find(|t| !t.is_empty())
            // Other tests switch the process-wide language to Arabic while this one runs
            // ("9:50 ص", seen on the Windows and macOS runners): read the Arabic day halves as
            // AM/PM, since this test is about the hour format, not the language.
            .map(|t| t.replace(" ص", " AM").replace(" م", " PM"))
            .expect("a message with a time")
    };
    // 12-hour is the default: "4:14 PM".
    set(appearance::TimeFormat::default());
    run(Cmd::Settings(crate::backend::settings::SettingsCmd::Redraw));
    let twelve = first(&h);
    assert!(
        twelve.ends_with(" AM") || twelve.ends_with(" PM"),
        "{twelve}"
    );
    // Switched to 24-hour and redrawn: "16:14", the same minute.
    set(appearance::TimeFormat::H24);
    run(Cmd::Settings(crate::backend::settings::SettingsCmd::Redraw));
    let twenty_four = first(&h);
    let digits_only = twenty_four.chars().all(|c| c.is_ascii_digit() || c == ':');
    assert!(digits_only && twenty_four.len() == 5, "{twenty_four}");
    assert_eq!(
        crate::send_options::parse_time(&twelve),
        crate::send_options::parse_time(&twenty_four)
    );
    set(appearance::TimeFormat::default());
}

#[test]
fn time_format_and_keep_running_reach_the_helpers_that_read_them() {
    let _turn = TIME_FORMAT.lock().unwrap_or_else(|e| e.into_inner());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("general-globals"), Some(tx), true);
    let app = &ui.app;
    open_page(app, "general");
    // The page is taller than the window: its last sections are below it.
    tall_window(app);
    while rx.try_recv().is_ok() {}

    assert!(!appearance::formats::is_h24(), "12-hour is the default");
    press(app, "Time format: 24-hour (13:30)");
    assert!(appearance::formats::is_h24());
    assert!(app.global::<Theme>().get_h24(), "the drawn labels follow");
    assert!(
        matches!(
            rx.try_recv(),
            Ok(Cmd::Settings(crate::backend::settings::SettingsCmd::Redraw))
        ),
        "the rows that show times are drawn again"
    );
    press(app, "Time format: 12-hour (1:30 PM)");
    assert!(!appearance::formats::is_h24());
    assert!(!app.global::<Theme>().get_h24());
    press(app, "Date format: 31/12/2026");
    assert_eq!(appearance::formats::date_pattern(true), "%-d/%-m/%y");

    assert!(crate::tray_wiring::keep_running(), "on by default");
    press(app, "Keep running when I close the window");
    assert!(!crate::tray_wiring::keep_running());
    let saved = Local::load(&ui.home.paths().config_dir);
    assert!(!saved.general.keep_running_on_close);

    // Leave the shared settings as every other test expects them.
    appearance::formats::set_from(&appearance::GeneralPrefs::default());
    crate::tray_wiring::set_keep_running(true);
}
#[test]
fn settings_rows_stay_inside_at_the_smallest_window() {
    let ui = window(Home::new("overflow").with_accounts());
    let app = &ui.app;
    app.window().set_size(LogicalSize::new(900., 560.));
    for page in [
        "general",
        "accounts",
        "privacy",
        "notifications",
        "appearance",
        "accessibility",
        "shortcuts",
        "devices",
        "files",
        "storage",
        "speech",
        "permissions",
        "about",
    ] {
        open_page(app, page);
        for _ in 0..3 {
            testing::mock_elapsed_time(std::time::Duration::from_millis(16));
        }
        for kind in [
            "SChoice",
            "Switch",
            "SettingsSwitchRow",
            "SettingsRow",
            "SettingsChoiceRow",
            "SettingsButtonRow",
            "Button",
            "SPersonRow",
            "Field",
        ] {
            for row in ElementHandle::find_by_element_type_name(app, kind)
                .filter(|r| !super::overflow::texts(r).is_empty())
            {
                super::overflow::assert_texts_inside(&row, &format!("{kind} on the {page} page"));
            }
        }
    }
}

#[test]
fn the_storage_page_shows_the_sizes_and_the_limit_choice_writes_the_config() {
    use crate::backend::CacheSizes;
    use crate::backend::settings::SettingsCmd;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let home = Home::new("storage");
    let paths = home.paths();
    let ui = window_with(home, Some(tx), false);
    let app = &ui.app;
    open_page(app, "general");
    while rx.try_recv().is_ok() {}

    // The page is in the list; opening it asks the engine for the sizes.
    press(app, "Storage");
    assert_eq!(value_of(app, "Settings page"), "Storage");
    assert!(checked(app, "Storage"), "Storage is the selected tab");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Settings(SettingsCmd::LoadStorage))
    ));
    tall_window(app);
    assert_eq!(value_of(app, "Messages database size"), "Calculating…");
    assert!(
        checked(app, "Media cache limit: 500 MB (default)"),
        "the default limit"
    );

    // The engine's answer shows as text.
    UiHandle::new(app.as_weak()).settings_storage(CacheSizes {
        db_bytes: 1_572_864,
        media_bytes: 1_073_741_824,
        media_total_bytes: 1_073_741_824,
        temp_bytes: 2048,
        backups_bytes: 0,
    });
    assert_eq!(value_of(app, "Messages database size"), "1.5 MB");
    assert_eq!(
        value_of(app, "Media (pictures, voice, video) size"),
        "1.0 GB"
    );
    assert_eq!(value_of(app, "Temporary files size"), "2 KB");
    assert_eq!(value_of(app, "Update backups size"), "0 B");
    assert_eq!(value_of(app, "Total size"), "1.0 GB");

    // With media of other accounts, the row shows this account's share and the total.
    UiHandle::new(app.as_weak()).settings_storage(CacheSizes {
        media_bytes: 1_048_576,
        media_total_bytes: 3_145_728,
        ..CacheSizes::default()
    });
    assert_eq!(
        value_of(app, "Media (pictures, voice, video) size"),
        "1.0 MB (all accounts: 3.0 MB)"
    );
    assert_eq!(value_of(app, "Total size"), "3.0 MB");

    // A limit is written to the config, and the engine sweeps to it.
    press(app, "Media cache limit: 250 MB");
    assert_eq!(paths.load_config().unwrap().media_cache_mb, Some(250));
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Settings(SettingsCmd::ApplyMediaLimit))
    ));
    press(app, "Media cache limit: No limit");
    assert_eq!(paths.load_config().unwrap().media_cache_mb, None);
    assert!(checked(app, "Media cache limit: No limit"));
    // The saved limit shows again when the page is opened later.
    open_page(app, "general");
    open_page(app, "storage");
    assert_eq!(store(app).get_media_cache_limit(), "none");
    assert!(!store(app).get_storage_loaded(), "measured again");
}

#[test]
fn the_storage_buttons_send_the_clear_commands_and_clearing_everything_asks_first() {
    use crate::backend::settings::SettingsCmd;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("storage-clear"), Some(tx), false);
    let app = &ui.app;
    open_page(app, "storage");
    tall_window(app);
    while rx.try_recv().is_ok() {}

    press(app, "Clear media cache");
    assert!(matches!(rx.try_recv(), Ok(Cmd::ClearMediaCache)));
    assert_eq!(store(app).get_notice(), "Clearing the media cache…");
    press(app, "Delete old update backups");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Settings(SettingsCmd::DeleteUpdateBackups))
    ));

    // Clearing everything asks first; Cancel changes nothing.
    press(app, "Clear all cached data");
    assert!(store(app).get_confirm_clear_all());
    assert!(rx.try_recv().is_err(), "nothing was sent yet");
    press(app, "Cancel clearing");
    assert!(!store(app).get_confirm_clear_all());
    assert!(rx.try_recv().is_err());

    press(app, "Clear all cached data");
    press(app, "Yes, clear all cached data");
    assert!(matches!(rx.try_recv(), Ok(Cmd::ClearAllCache)));
    assert!(!store(app).get_confirm_clear_all());
    assert_eq!(store(app).get_notice(), "Clearing the cached data…");
}

#[test]
fn the_speech_page_asks_the_engine_and_its_buttons_follow_the_answer() {
    use crate::backend::SpeechCmd;
    use crate::ui_api::SpeechView;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("speech"), Some(tx), false);
    let app = &ui.app;
    open_page(app, "general");
    while rx.try_recv().is_ok() {}

    // The page follows Storage; opening it asks the engine for the state.
    press(app, "Speech to text");
    assert_eq!(value_of(app, "Settings page"), "Speech to text");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Speech(SpeechCmd::LoadStatus))
    ));
    tall_window(app);
    assert_eq!(
        value_of(app, "Speech to text status"),
        "Checking this computer…"
    );
    let enabled = |label: &str| control(app, label).accessible_enabled() == Some(true);
    let handle = UiHandle::new(app.as_weak());

    // Supported, nothing installed: only Download.
    handle.settings_speech(SpeechView {
        status: "Supported".into(),
        detail: "Measured after the download.".into(),
        progress: -1,
        can_download: true,
        ..SpeechView::default()
    });
    assert_eq!(value_of(app, "Speech to text status"), "Supported");
    assert!(enabled("Download"));
    assert!(!enabled("Remove speech to text"));
    assert!(!enabled("Run the speed test again"));
    assert!(!enabled("Delete transcripts"));
    press(app, "Download");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Speech(SpeechCmd::Download))
    ));

    // Downloading: a bar and Cancel; Download waits.
    handle.settings_speech(SpeechView {
        status: "Downloading… 40%".into(),
        progress: 40,
        busy: true,
        can_download: true,
        ..SpeechView::default()
    });
    assert!(!enabled("Download"));
    assert_eq!(value_of(app, "Download progress"), "40%");
    press(app, "Cancel download");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Speech(SpeechCmd::CancelDownload))
    ));

    // Ready with transcripts: Remove, the speed test and Delete transcripts.
    handle.settings_speech(SpeechView {
        status: "Ready".into(),
        detail: "About 12 s per 30-second message (usable).".into(),
        progress: -1,
        installed: true,
        transcript_count: 2,
        ..SpeechView::default()
    });
    assert!(!enabled("Download"));
    assert!(
        ElementHandle::find_by_accessible_label(app, "Download progress")
            .next()
            .is_none()
    );
    for (label, cmd) in [
        ("Remove speech to text", "remove"),
        ("Run the speed test again", "test"),
        ("Delete transcripts", "delete"),
    ] {
        assert!(enabled(label), "{label}");
        press(app, label);
        let sent = rx.try_recv();
        assert!(
            matches!(
                (cmd, &sent),
                ("remove", Ok(Cmd::Speech(SpeechCmd::Remove)))
                    | ("test", Ok(Cmd::Speech(SpeechCmd::RunSpeedTest)))
                    | ("delete", Ok(Cmd::Speech(SpeechCmd::DeleteTranscripts)))
            ),
            "{label}: {sent:?}"
        );
    }
}

/// A made-up ElevenLabs key.
const STT_KEY: &str = "sk_0123456789abcdef0123456789abcdef";

#[test]
fn the_elevenlabs_key_field_hides_what_is_typed_and_never_shows_the_saved_key() {
    use crate::backend::SpeechCmd;
    use crate::ui_api::SpeechView;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("stt-key"), Some(tx), false);
    let app = &ui.app;
    open_page(app, "speech");
    tall_window(app);
    while rx.try_recv().is_ok() {}
    let enabled = |label: &str| control(app, label).accessible_enabled() == Some(true);
    let handle = UiHandle::new(app.as_weak());
    let key_text = || {
        control(app, "ElevenLabs key")
            .accessible_value()
            .unwrap_or_default()
            .to_string()
    };

    // No key yet: nothing to save or remove.
    assert!(!enabled("Save key"), "nothing typed");
    assert!(!enabled("Remove key"), "nothing saved");
    control(app, "ElevenLabs key").set_accessible_value(STT_KEY);
    assert!(enabled("Save key"));

    // Save sends the key to the engine and empties the field at once.
    press(app, "Save key");
    match rx.try_recv() {
        Ok(Cmd::Speech(SpeechCmd::SaveKey(k))) => assert_eq!(k.expose(), STT_KEY),
        other => panic!("{other:?}"),
    }
    assert!(
        !format!(
            "{:?}",
            SpeechCmd::SaveKey(crate::backend::SecretKey::new(STT_KEY))
        )
        .contains("0123456789abcdef")
    );
    assert_eq!(key_text(), "", "the field does not keep the key");
    assert!(!enabled("Save key"));

    // The engine answers with a flag, never the key.
    handle.settings_speech(SpeechView {
        progress: -1,
        engine: "whisper".into(),
        key_saved: true,
        key_status: "Key saved".into(),
        ..SpeechView::default()
    });
    assert_eq!(value_of(app, "ElevenLabs key status"), "Key saved");
    assert_eq!(key_text(), "");
    assert!(enabled("Remove key"));
    let g = store(app);
    for shown in [
        g.get_speech_status(),
        g.get_speech_detail(),
        g.get_speech_engine(),
        g.get_speech_key_status(),
    ] {
        assert!(!shown.contains("0123456789abcdef"), "{shown}");
    }
    assert!(g.get_speech_key_saved());
    press(app, "Remove key");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Speech(SpeechCmd::RemoveKey))
    ));
    assert!(rx.try_recv().is_err(), "nothing else was sent");
}

#[test]
fn the_elevenlabs_notice_opens_on_the_first_switch_and_cancel_keeps_whisper() {
    use crate::backend::SpeechCmd;
    use crate::ui_api::SpeechView;
    use appearance::general::SttEngine;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("stt-notice"), Some(tx), false);
    let app = &ui.app;
    open_page(app, "speech");
    tall_window(app);
    while rx.try_recv().is_ok() {}
    let handle = UiHandle::new(app.as_weak());
    let whisper = "Engine: Whisper, on this computer";
    let eleven = "Engine: ElevenLabs, with your key";
    let view = |engine: &str, notice_needed: bool| SpeechView {
        progress: -1,
        engine: engine.into(),
        key_saved: true,
        notice_needed,
        ..SpeechView::default()
    };
    let notice_open = || {
        ElementHandle::find_by_accessible_label(app, "What is sent")
            .next()
            .is_some()
    };
    handle.settings_speech(view("whisper", false));
    assert!(checked(app, whisper) && !checked(app, eleven));
    assert!(!notice_open());

    // The pick goes to the engine; the page keeps Whisper until the engine says otherwise.
    press(app, eleven);
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Speech(SpeechCmd::SetEngine(SttEngine::ElevenLabs)))
    ));
    assert!(checked(app, whisper) && !checked(app, eleven));

    // The engine asks for the notice: its text says what is sent.
    handle.settings_speech(view("whisper", true));
    assert!(store(app).get_speech_notice_needed());
    let text = value_of(app, "What is sent");
    assert!(text.contains("other people's included"), "{text}");
    assert!(text.contains("every dictation"), "{text}");
    assert!(text.contains("under your own key"), "{text}");

    // Cancel asks for Whisper and the engine closes the notice.
    press(app, "Cancel");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Speech(SpeechCmd::SetEngine(SttEngine::Whisper)))
    ));
    handle.settings_speech(view("whisper", false));
    assert!(!notice_open());
    assert!(checked(app, whisper) && !checked(app, eleven));
    assert!(rx.try_recv().is_err());

    // Asked again, Accept goes to the engine, which then reports ElevenLabs.
    handle.settings_speech(view("whisper", true));
    press(app, "Accept");
    assert!(matches!(
        rx.try_recv(),
        Ok(Cmd::Speech(SpeechCmd::AcceptNotice))
    ));
    handle.settings_speech(view("elevenlabs", false));
    assert!(!notice_open());
    assert!(checked(app, eleven) && !checked(app, whisper));
}

#[test]
fn dictation_is_off_until_its_switch_on_the_speech_page_turns_it_on() {
    let ui = window(Home::new("dictation"));
    let app = &ui.app;
    open_page(app, "speech");
    tall_window(app);
    assert!(!store(app).get_dictation(), "off by default");
    assert!(!checked(app, "Dictation in the message box"));
    press(app, "Dictation in the message box");
    assert!(store(app).get_dictation());
    let saved = Local::load(&ui.home.paths().config_dir);
    assert!(saved.general.dictation, "saved");
    press(app, "Dictation in the message box");
    assert!(!store(app).get_dictation());
    assert!(!Local::load(&ui.home.paths().config_dir).general.dictation);
}

// --- Self-updates (Velopack installs), with a fake source: never the network ---

use crate::updater::fake::FakeSource;

/// A window of a Velopack install whose updates come from `src`.
fn self_updating(home: Home, src: &Arc<FakeSource>) -> Ui {
    let src = src.clone();
    window_tweaked(home, move |e| {
        e.hooks.updates = Some(src as Arc<dyn crate::updater::Source>);
    })
}

/// The update chips in the top bar (none, or one): the download's or the button's.
fn update_chip_handles(app: &AppWindow) -> Vec<ElementHandle> {
    ["UpdateProgressChip", "UpdateActionChip"]
        .into_iter()
        .flat_map(|name| ElementHandle::find_by_element_type_name(app, name))
        .collect()
}

fn update_chips(app: &AppWindow) -> usize {
    update_chip_handles(app).len()
}

fn update_chip(app: &AppWindow) -> ElementHandle {
    update_chip_handles(app)
        .into_iter()
        .next()
        .expect("the update chip in the top bar")
}

/// A download `percent` of 100 MB along at 2 MB/s, as the updater's thread reports it.
fn progress(percent: u64) -> crate::updater::Event {
    crate::updater::Event::Progress(crate::updater::progress::Transfer {
        done: percent * 1_000_000,
        total: 100_000_000,
        per_sec: 2_000_000,
        secs_left: Some((100 - percent) / 2),
    })
}

/// The updater reports a download halfway, as its thread would.
fn downloading(app: &AppWindow, percent: u8) {
    use crate::updater::{Event, Found};
    crate::ui::settings::report_update_event(app, Event::Checked(Ok(Some(Found::new("999.1.0")))));
    crate::ui::settings::report_update_event(app, progress(u64::from(percent)));
}

#[test]
fn a_copy_that_cannot_update_itself_checks_for_a_release_and_has_no_switch() {
    let ui = window(Home::new("self-update-none"));
    let app = &ui.app;
    open_page(app, "about");
    assert!(!store(app).get_self_update());
    assert!(
        ElementHandle::find_by_accessible_label(app, "Check for updates")
            .next()
            .is_none()
    );
    assert!(
        ElementHandle::find_by_accessible_label(app, "Automatic updates")
            .next()
            .is_none()
    );
}

#[test]
fn check_now_downloads_the_update_and_restart_installs_it() {
    let src = Arc::new(FakeSource::with_latest("999.1.0"));
    let ui = self_updating(Home::new("self-update"), &src);
    let app = &ui.app;
    open_page(app, "about");
    assert!(store(app).get_self_update());
    assert!(
        ElementHandle::find_by_accessible_label(app, "Automatic updates")
            .next()
            .is_none(),
        "updates are required: no switch"
    );
    assert!(!checked(app, "Get beta updates"), "betas are opt-in");
    assert!(
        src.calls().is_empty(),
        "the first check waits for the timer"
    );
    assert_eq!(app.get_banner().as_str(), "");

    press(app, "Check now");
    assert_eq!(src.calls(), ["check beta=false", "download 999.1.0"]);
    assert_eq!(
        app.get_banner().as_str(),
        "",
        "the top bar chip replaces the ready banner"
    );
    assert!(store(app).get_update_ready());
    assert_eq!(update_chips(app), 1);
    assert_eq!(store(app).get_update_state().as_str(), "ready");
    assert_eq!(store(app).get_update_version().as_str(), "999.1.0");

    update_chip(app).invoke_accessible_default_action();
    assert_eq!(
        src.calls().last().map(String::as_str),
        Some("apply 999.1.0 restart=true")
    );
    assert_eq!(*ui.log.borrow(), ["quit"]);
    // Handed over once: quitting does not start the updater a second time.
    crate::ui::settings::apply_update_on_quit();
    assert_eq!(src.calls().len(), 3);
}

#[test]
fn a_ready_update_is_installed_on_quit_without_a_restart() {
    let src = Arc::new(FakeSource::with_latest("999.1.0"));
    let ui = self_updating(Home::new("self-update-quit"), &src);
    let app = &ui.app;
    store(app).invoke_command("check-now".into(), "".into());
    assert!(store(app).get_update_ready());
    crate::ui::settings::apply_update_on_quit();
    assert_eq!(
        src.calls().last().map(String::as_str),
        Some("apply 999.1.0 restart=false")
    );
    assert!(ui.log.borrow().is_empty(), "IronTeams was already quitting");
}

#[test]
fn the_update_switches_are_stored_and_betas_ask_for_pre_releases() {
    let home = Home::new("self-update-prefs");
    let dir = home.paths().config_dir;
    let src = Arc::new(FakeSource::default());
    let ui = self_updating(home, &src);
    let app = &ui.app;
    open_page(app, "about");
    // The old switch's command changes nothing: automatic updates cannot be turned off.
    store(app).invoke_command("auto-update".into(), "0".into());
    assert!(Local::load(&dir).general.auto_update);
    press(app, "Get beta updates");
    assert!(Local::load(&dir).general.beta_updates);
    press(app, "Check now");
    assert_eq!(src.calls(), ["check beta=true"]);
    assert_eq!(store(app).get_update_state().as_str(), "up-to-date");
    assert!(!store(app).get_update_ready());
}

#[test]
fn a_failed_update_keeps_this_version_and_shows_no_raw_error() {
    let src = Arc::new(FakeSource::with_latest("999.1.0"));
    *src.fail_download.lock().unwrap() = true;
    let ui = self_updating(Home::new("self-update-fail"), &src);
    let app = &ui.app;
    store(app).invoke_command("check-now".into(), "".into());
    assert_eq!(store(app).get_update_state().as_str(), "failed");
    assert_eq!(store(app).get_update_error().as_str(), "damaged");
    assert_eq!(app.get_banner().as_str(), "");
    crate::ui::settings::apply_update_on_quit();
    assert!(
        !src.calls().iter().any(|c| c.starts_with("apply")),
        "nothing half-downloaded is installed"
    );

    // The updater cannot start: this version keeps running.
    *src.fail_download.lock().unwrap() = false;
    *src.fail_apply.lock().unwrap() = true;
    store(app).invoke_command("check-now".into(), "".into());
    store(app).invoke_command("restart-update".into(), "".into());
    assert!(ui.log.borrow().is_empty(), "no quit");
    assert_eq!(app.get_banner().as_str(), "");
    assert_eq!(store(app).get_update_state().as_str(), "failed");
    assert_eq!(store(app).get_update_error().as_str(), "apply");
}

#[test]
fn an_update_downloaded_by_an_earlier_run_is_ready_at_the_start() {
    let src = Arc::new(FakeSource::default());
    *src.pending.lock().unwrap() = Some("999.2.0".into());
    let ui = self_updating(Home::new("self-update-pending"), &src);
    let app = &ui.app;
    assert_eq!(app.get_banner().as_str(), "");
    assert_eq!(update_chips(app), 1, "the chip offers the restart at once");
    open_page(app, "about");
    assert!(store(app).get_update_ready());
    // The About page's button (the top bar chip is not a `Button`).
    let button = ElementHandle::find_by_element_type_name(app, "Button")
        .find(|b| {
            b.accessible_label()
                .is_some_and(|l| l == "Restart to update")
        })
        .expect("Restart to update on the About page");
    button.invoke_accessible_default_action();
    assert_eq!(src.calls(), ["apply 999.2.0 restart=true"]);
    assert_eq!(*ui.log.borrow(), ["quit"]);
}

#[test]
fn a_download_shows_its_percent_in_the_top_bar() {
    let src = Arc::new(FakeSource::default());
    let ui = self_updating(Home::new("update-chip-progress"), &src);
    let app = &ui.app;
    assert_eq!(update_chips(app), 0, "nothing to show before a download");
    assert_eq!(store(app).get_update_progress(), -1);

    downloading(app, 45);
    assert_eq!(store(app).get_update_progress(), 45);
    let chip = ElementHandle::find_by_accessible_label(app, "Updating 45%")
        .next()
        .expect("the chip, found by its label");
    assert_eq!(
        chip.accessible_role(),
        Some(AccessibleRole::ProgressIndicator)
    );
    assert_eq!(chip.accessible_value().as_deref(), Some("45"));
    assert_eq!(
        chip.accessible_description().as_deref(),
        Some("Downloading IronTeams 45%")
    );
    assert_eq!(app.get_banner().as_str(), "", "no banner for a download");
}

#[test]
fn a_finished_download_turns_the_chip_into_restart_to_update_without_a_banner() {
    let src = Arc::new(FakeSource::with_latest("999.1.0"));
    let ui = self_updating(Home::new("update-chip-ready"), &src);
    let app = &ui.app;
    store(app).invoke_command("check-now".into(), "".into());
    assert!(store(app).get_update_ready());
    assert_eq!(store(app).get_update_progress(), -1);
    let chip = update_chip(app);
    assert_eq!(
        chip.accessible_label().as_deref(),
        Some("Restart to update")
    );
    assert_eq!(chip.accessible_role(), Some(AccessibleRole::Button));
    assert_eq!(app.get_banner().as_str(), "");
    assert_eq!(app.get_banner_action().as_str(), "");
}

#[test]
fn a_failed_download_shows_update_failed_and_a_new_check_clears_it() {
    let src = Arc::new(FakeSource::with_latest("999.1.0"));
    *src.fail_download.lock().unwrap() = true;
    let ui = self_updating(Home::new("update-chip-failed"), &src);
    let app = &ui.app;
    store(app).invoke_command("check-now".into(), "".into());
    assert!(store(app).get_update_failed());
    assert_eq!(store(app).get_update_progress(), -1);
    assert_eq!(
        update_chip(app).accessible_label().as_deref(),
        Some("Update failed")
    );
    assert!(!store(app).get_update_ready());

    // The next check starts clean.
    *src.fail_download.lock().unwrap() = false;
    src.latest.lock().unwrap().take();
    store(app).invoke_command("check-now".into(), "".into());
    assert!(!store(app).get_update_failed());
    assert_eq!(update_chips(app), 0);
}

#[test]
fn a_copy_that_cannot_update_itself_never_shows_the_chip() {
    let ui = window(Home::new("update-chip-none"));
    let app = &ui.app;
    // Even an update event (which only an updating copy gets) leaves the top bar alone.
    downloading(app, 45);
    assert_eq!(update_chips(app), 0);
    assert_eq!(store(app).get_update_progress(), -1);
    assert!(!store(app).get_update_failed());
    assert!(!store(app).get_update_ready());
}

#[test]
fn clicking_a_download_or_a_failure_opens_about() {
    let src = Arc::new(FakeSource::default());
    let ui = self_updating(Home::new("update-chip-about"), &src);
    let app = &ui.app;
    downloading(app, 10);
    update_chip(app).invoke_accessible_default_action();
    assert_eq!(store(app).get_page().as_str(), "about");
}

#[test]
fn clicking_update_failed_opens_about() {
    let src = Arc::new(FakeSource::with_latest("999.1.0"));
    *src.fail_download.lock().unwrap() = true;
    let ui = self_updating(Home::new("update-chip-failed-about"), &src);
    let app = &ui.app;
    store(app).invoke_command("check-now".into(), "".into());
    assert!(store(app).get_update_failed());
    assert_ne!(store(app).get_page().as_str(), "about");
    let chip = update_chip(app);
    assert_eq!(chip.accessible_label().as_deref(), Some("Update failed"));
    chip.invoke_accessible_default_action();
    assert_eq!(store(app).get_page().as_str(), "about");
}

#[test]
fn a_failed_check_shows_nothing_in_the_top_bar() {
    let src = Arc::new(FakeSource::with_latest("999.1.0"));
    *src.fail_check.lock().unwrap() = true;
    let ui = self_updating(Home::new("update-chip-check-failed"), &src);
    let app = &ui.app;
    store(app).invoke_command("check-now".into(), "".into());
    assert_eq!(src.calls(), ["check beta=false"], "no download began");
    assert!(!store(app).get_update_failed());
    assert_eq!(store(app).get_update_progress(), -1);
    assert_eq!(update_chips(app), 0);
}

#[test]
fn a_check_the_user_started_that_fails_says_so_in_about_and_can_be_retried() {
    let src = Arc::new(FakeSource::with_latest("999.1.0"));
    *src.fail_check.lock().unwrap() = true;
    let ui = self_updating(Home::new("update-check-failed-by-hand"), &src);
    let app = &ui.app;

    store(app).invoke_command("check-now".into(), "".into());
    assert!(store(app).get_update_check_failed());
    assert_eq!(store(app).get_update_state().as_str(), "failed");
    assert_eq!(store(app).get_update_error().as_str(), "check");
    assert!(!store(app).get_update_checking(), "the button works again");
    assert_eq!(update_chips(app), 0, "still nothing in the top bar");

    // The top bar menu starts a check by hand too, and a good answer clears the line.
    *src.fail_check.lock().unwrap() = false;
    store(app).invoke_command("check-updates-menu".into(), "".into());
    assert_eq!(src.calls().len(), 3, "the second click ran a check");
    assert!(!store(app).get_update_check_failed());
}

#[test]
fn an_automatic_check_that_fails_stays_silent() {
    let src = Arc::new(FakeSource::default());
    let ui = self_updating(Home::new("update-check-failed-auto"), &src);
    let app = &ui.app;
    // The updater's own schedule starts checks without a click (`begin`, not `begin_by_hand`).
    crate::ui::settings::report_update_event(
        app,
        crate::updater::Event::Checked(Err("timed out".into())),
    );
    assert!(!store(app).get_update_check_failed());
    assert!(!store(app).get_update_checking());
    assert_eq!(update_chips(app), 0);
}

#[test]
fn automatic_checks_that_keep_failing_say_so_in_settings() {
    let src = Arc::new(FakeSource::default());
    let ui = self_updating(Home::new("update-check-failed-repeated"), &src);
    let app = &ui.app;
    let fail = || {
        crate::ui::settings::report_update_event(
            app,
            crate::updater::Event::Checked(Err("403".into())),
        )
    };
    for _ in 1..crate::updater::FAILING_AFTER {
        fail();
        assert!(!store(app).get_update_check_failed(), "still silent");
    }
    fail();
    assert!(store(app).get_update_check_failed());
    assert_eq!(update_chips(app), 0, "Settings only, not the top bar");
    crate::ui::settings::report_update_event(app, crate::updater::Event::Checked(Ok(None)));
    assert!(!store(app).get_update_check_failed(), "an answer ends it");
}

#[test]
fn a_failed_apply_shows_update_failed() {
    let src = Arc::new(FakeSource::with_latest("999.1.0"));
    *src.fail_apply.lock().unwrap() = true;
    let ui = self_updating(Home::new("update-chip-apply-failed"), &src);
    let app = &ui.app;
    store(app).invoke_command("check-now".into(), "".into());
    assert!(store(app).get_update_ready());

    update_chip(app).invoke_accessible_default_action();
    assert_eq!(src.calls().last().unwrap(), "apply 999.1.0 restart=true");
    assert!(
        !ui.log.borrow().contains(&"quit".to_owned()),
        "this version keeps running"
    );
    assert!(!store(app).get_update_ready());
    assert!(store(app).get_update_failed());
    assert_eq!(update_chips(app), 1);
    assert_eq!(
        update_chip(app).accessible_label().as_deref(),
        Some("Update failed")
    );
}

/// A window that went through a crash loop: updates are paused and the banner offers 0.0.9.
fn after_a_crash_loop(home: Home, src: &Arc<FakeSource>) -> Ui {
    let src = src.clone();
    window_tweaked(home, move |e| {
        e.hooks.updates = Some(src as Arc<dyn crate::updater::Source>);
        e.crash_loop = crate::updater::guard::Verdict {
            paused: true,
            previous: Some("0.0.9".into()),
            ..Default::default()
        };
    })
}

#[test]
fn going_back_after_a_crash_loop_shows_its_download_in_the_chip() {
    let src = Arc::new(FakeSource::default());
    let ui = after_a_crash_loop(Home::new("update-chip-rollback"), &src);
    let app = &ui.app;

    // The older version's download is a download like any other.
    {
        use crate::updater::{Event, Found};
        let older = Found {
            downgrade: true,
            ..Found::new("0.0.9")
        };
        crate::ui::settings::report_update_event(app, Event::Checked(Ok(Some(older))));
        crate::ui::settings::report_update_event(app, progress(30));
    }
    assert_eq!(store(app).get_update_progress(), 30);
    assert_eq!(
        update_chip(app).accessible_label().as_deref(),
        Some("Updating 30%")
    );
    assert!(!store(app).get_update_failed());
}

#[test]
fn a_failed_download_of_the_older_version_shows_update_failed() {
    let src = Arc::new(FakeSource::default());
    src.versions.lock().unwrap().push("0.0.9".into());
    *src.fail_download.lock().unwrap() = true;
    let ui = after_a_crash_loop(Home::new("update-chip-rollback-failed"), &src);
    let app = &ui.app;
    app.invoke_banner_action_clicked();
    assert_eq!(src.calls(), ["find 0.0.9", "download 0.0.9"]);
    assert!(store(app).get_update_failed());
    assert_eq!(
        update_chip(app).accessible_label().as_deref(),
        Some("Update failed")
    );
}

#[test]
fn a_download_says_updating_without_a_percent_until_it_reports_one() {
    let src = Arc::new(FakeSource::default());
    let ui = self_updating(Home::new("update-chip-no-percent"), &src);
    let app = &ui.app;
    downloading(app, 0);
    let chip = ElementHandle::find_by_accessible_label(app, "Updating…")
        .next()
        .expect("the chip says Updating… at 0%");
    assert_eq!(
        chip.accessible_description().as_deref(),
        Some("Downloading IronTeams…")
    );
    assert_eq!(store(app).get_update_progress(), 0);

    crate::ui::settings::report_update_event(app, progress(7));
    assert!(
        ElementHandle::find_by_accessible_label(app, "Updating 7%")
            .next()
            .is_some()
    );
}

// The chip's timers need the app's own mode (`background`) and a clock the test moves.

/// A window of a Velopack install that runs like the app: the chip waits on timers.
fn self_updating_in_background(home: Home, src: &Arc<FakeSource>) -> Ui {
    let src = src.clone();
    window_tweaked(home, move |e| {
        e.background = true;
        e.hooks.updates = Some(src as Arc<dyn crate::updater::Source>);
    })
}

fn pass_ms(ms: u64) {
    testing::mock_elapsed_time(std::time::Duration::from_millis(ms));
}

#[test]
fn an_automatic_download_shows_in_the_top_bar_at_once_with_its_bytes_and_speed() {
    let src = Arc::new(FakeSource::default());
    let ui = self_updating_in_background(Home::new("update-chip-at-once"), &src);
    let app = &ui.app;
    // The schedule's own check found it: nobody clicked anything.
    downloading(app, 45);
    assert_eq!(store(app).get_update_progress(), 45, "no delay");
    assert_eq!(update_chips(app), 1);
    let chip = update_chip(app);
    assert_eq!(chip.accessible_label().as_deref(), Some("Updating 45%"));
    assert_eq!(store(app).get_update_state().as_str(), "downloading");
    assert_eq!(store(app).get_update_done().as_str(), "45 MB");
    assert_eq!(store(app).get_update_total().as_str(), "100 MB");
    assert_eq!(store(app).get_update_speed().as_str(), "2.0 MB/s");
    assert_eq!(store(app).get_update_secs_left(), 27);
    assert!((store(app).get_update_fraction() - 0.45).abs() < 0.001);
    assert_eq!(
        store(app).invoke_update_bytes_line().as_str(),
        "45 MB of 100 MB · 2.0 MB/s · about 27 s left"
    );
    assert_eq!(app.get_banner().as_str(), "", "no banner for a download");
}

#[test]
fn a_download_that_waits_for_the_network_says_so_with_the_bytes_so_far() {
    use crate::updater::Event;
    let src = Arc::new(FakeSource::default());
    let ui = self_updating(Home::new("update-waiting"), &src);
    let app = &ui.app;
    downloading(app, 64);
    let Event::Progress(t) = progress(64) else {
        unreachable!()
    };
    crate::ui::settings::report_update_event(app, Event::Waiting(t));
    assert_eq!(store(app).get_update_state().as_str(), "waiting");
    assert_eq!(store(app).get_update_progress(), 64, "the chip stays");
    assert_eq!(
        store(app).invoke_update_bytes_line().as_str(),
        "64 MB of 100 MB so far"
    );
    crate::ui::settings::report_update_event(app, Event::Damaged);
    assert!(store(app).get_update_damaged());
    crate::ui::settings::report_update_event(app, progress(70));
    assert_eq!(store(app).get_update_state().as_str(), "downloading");
    crate::ui::settings::report_update_event(app, Event::Verifying);
    assert_eq!(store(app).get_update_state().as_str(), "verifying");
    assert_eq!(store(app).get_update_progress(), 100);
}

#[test]
fn an_automatic_download_that_fails_just_goes_away() {
    use crate::updater::{Event, Found, Trouble};
    let src = Arc::new(FakeSource::default());
    let ui = self_updating_in_background(Home::new("update-auto-quiet"), &src);
    let app = &ui.app;
    downloading(app, 20);
    crate::ui::settings::report_update_event(
        app,
        Event::Downloaded(Found::new("999.1.0"), Err(Trouble::Network)),
    );
    assert!(!store(app).get_update_failed(), "no Update failed");
    assert_eq!(update_chips(app), 0, "the chip goes away");
    assert_eq!(store(app).get_update_state().as_str(), "", "log only");
    assert_eq!(app.get_banner().as_str(), "");
}

#[test]
fn update_failed_leaves_the_top_bar_after_ten_seconds() {
    use crate::updater::{Event, Found, Trouble};
    let src = Arc::new(FakeSource::default());
    let ui = self_updating_in_background(Home::new("update-chip-failed-clears"), &src);
    let app = &ui.app;
    // A download the user asked for.
    crate::ui::settings::begin_update_by_hand(app);
    downloading(app, 20);
    crate::ui::settings::report_update_event(
        app,
        Event::Downloaded(Found::new("999.1.0"), Err(Trouble::Damaged)),
    );
    assert!(store(app).get_update_failed());
    assert_eq!(update_chips(app), 1);
    assert_eq!(store(app).get_update_state().as_str(), "failed");

    pass_ms(9_900);
    assert!(store(app).get_update_failed(), "still there at 9.9 s");
    pass_ms(100);
    assert!(!store(app).get_update_failed(), "gone at 10 s");
    assert_eq!(update_chips(app), 0);
}

#[test]
fn the_first_start_after_an_update_says_so_once_with_the_release_notes() {
    let src = Arc::new(FakeSource::default());
    let s2 = src.clone();
    let ui = window_tweaked(Home::new("updated-note"), move |e| {
        e.hooks.updates = Some(s2 as Arc<dyn crate::updater::Source>);
        e.crash_loop = crate::updater::guard::Verdict {
            updated_from: Some("0.0.9".into()),
            ..Default::default()
        };
    });
    let app = &ui.app;
    assert_eq!(
        app.get_banner().as_str(),
        format!("Updated to IronTeams {}", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(app.get_banner_action().as_str(), "What's new");
    assert!(app.get_banner_info());
}

#[test]
fn a_crash_loop_pauses_updates_and_offers_the_previous_version() {
    let src = Arc::new(FakeSource::with_latest("999.1.0"));
    src.versions.lock().unwrap().push("0.0.9".into());
    let s2 = src.clone();
    let ui = window_tweaked(Home::new("self-update-crash"), move |e| {
        e.hooks.updates = Some(s2 as Arc<dyn crate::updater::Source>);
        e.crash_loop = crate::updater::guard::Verdict {
            paused: true,
            previous: Some("0.0.9".into()),
            ..Default::default()
        };
    });
    let app = &ui.app;
    assert_eq!(
        app.get_banner().as_str(),
        "IronTeams did not start properly the last 3 times. Automatic updates are paused."
    );
    assert_eq!(app.get_banner_action().as_str(), "Go back to 0.0.9");
    assert!(app.get_banner_info());
    assert!(
        src.calls().is_empty(),
        "nothing is downloaded before the click"
    );

    app.invoke_banner_action_clicked();
    assert_eq!(
        src.calls(),
        ["find 0.0.9", "download 0.0.9", "apply 0.0.9 restart=true"]
    );
    assert_eq!(*ui.log.borrow(), ["quit"]);
}

#[test]
fn going_back_remembers_the_version_so_the_next_check_does_not_undo_it() {
    use crate::updater::guard;
    let current = env!("CARGO_PKG_VERSION");
    // The broken version is still the newest on the feed.
    let src = Arc::new(FakeSource::with_latest(current));
    src.versions.lock().unwrap().push("0.0.9".into());
    let home = Home::new("update-go-back-remembered");
    let data_dir = home.paths().data_dir;
    assert_eq!(guard::skip_in(&data_dir), None);
    let ui = after_a_crash_loop(home, &src);
    ui.app.invoke_banner_action_clicked();
    assert_eq!(
        src.calls(),
        ["find 0.0.9", "download 0.0.9", "apply 0.0.9 restart=true"]
    );
    assert_eq!(guard::skip_in(&data_dir).as_deref(), Some(current));
    drop(ui);

    // The rolled-back copy starts: the feed still offers the version it went back from.
    let src = Arc::new(FakeSource::with_latest(current));
    let home = Home::new("update-go-back-remembered-2");
    guard::set_skip_in(&home.paths().data_dir, current);
    let ui = self_updating(home, &src);
    let app = &ui.app;
    open_page(app, "about");
    press(app, "Check now");
    assert_eq!(src.calls(), ["check beta=false"], "nothing is downloaded");
    assert_eq!(store(app).get_update_state().as_str(), "up-to-date");
    assert!(ui.log.borrow().is_empty(), "no restart either");
}

#[test]
fn a_release_newer_than_the_one_gone_back_from_is_taken_and_clears_the_memory() {
    use crate::updater::guard;
    let src = Arc::new(FakeSource::with_latest("999.1.0"));
    let home = Home::new("update-go-back-cleared");
    let data_dir = home.paths().data_dir;
    guard::set_skip_in(&data_dir, "0.0.9");
    let ui = self_updating(home, &src);
    let app = &ui.app;
    open_page(app, "about");
    press(app, "Check now");
    assert_eq!(src.calls(), ["check beta=false", "download 999.1.0"]);
    assert_eq!(guard::skip_in(&data_dir), None);
}

#[test]
fn a_downloaded_package_of_the_version_gone_back_from_is_not_offered() {
    use crate::updater::guard;
    let src = Arc::new(FakeSource::default());
    *src.pending.lock().unwrap() = Some("0.0.9".into());
    let home = Home::new("update-go-back-pending");
    guard::set_skip_in(&home.paths().data_dir, "0.0.9");
    let ui = self_updating(home, &src);
    assert!(!store(&ui.app).get_update_ready(), "it was gone back from");
}

#[test]
fn the_update_rows_stay_inside_a_narrow_window() {
    let src = Arc::new(FakeSource::with_latest("999.1.0"));
    let ui = self_updating(Home::new("self-update-narrow"), &src);
    let app = &ui.app;
    store(app).invoke_command("check-now".into(), "".into());
    app.window().set_size(LogicalSize::new(760., 900.));
    open_page(app, "about");
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
    assert_eq!(
        update_chips(app),
        1,
        "the ready chip is in the narrow top bar"
    );
    for kind in [
        "Switch",
        "SettingsSwitchRow",
        "SettingsButtonRow",
        "Button",
        "UpdateActionChip",
    ] {
        for row in ElementHandle::find_by_element_type_name(app, kind)
            .filter(|r| !super::overflow::texts(r).is_empty())
        {
            super::overflow::assert_texts_inside(&row, &format!("{kind} on the about page"));
        }
    }
}

#[test]
fn the_download_chip_stays_inside_a_narrow_window_and_a_hover_names_it() {
    let src = Arc::new(FakeSource::default());
    let ui = self_updating(Home::new("update-chip-narrow"), &src);
    let app = &ui.app;
    app.window().set_size(LogicalSize::new(760., 700.));
    downloading(app, 45);
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
    let chip = update_chip(app);
    // Icon and bar only, whole inside the window; the words are not drawn.
    let (p, s) = (chip.absolute_position(), chip.size());
    assert!(s.width < 60., "a narrow chip is just the icon: {s:?}");
    assert!(
        p.x >= 0. && p.x + s.width <= 760.,
        "the chip is inside the window: {p:?} {s:?}"
    );
    assert!(
        super::overflow::texts(&chip).is_empty(),
        "no words in a narrow chip"
    );

    // The words are not in the chip, so resting the pointer on it shows them in a tooltip,
    // with the bytes and the speed.
    let named = |app: &AppWindow| {
        ElementHandle::find_by_element_type_name(app, "Text")
            .filter(|t| {
                t.accessible_label().as_deref() == Some("Updating 45% · 45 MB of 100 MB · 2.0 MB/s")
            })
            .count()
    };
    let before = named(app);
    let (p, s) = (chip.absolute_position(), chip.size());
    app.window().dispatch_event(WindowEvent::PointerMoved {
        position: LogicalPosition::new(p.x + s.width / 2., p.y + s.height / 2.),
    });
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
    assert_eq!(named(app), before + 1, "the tooltip carries the words");
}

/// The options of a choice row are listed in reading order: `first` comes before each of
/// `others` (side by side, or one under the other when the row does not fit).
fn assert_listed_first(app: &AppWindow, group: &str, first: &str, others: &[&str]) {
    let at = |option: &str| {
        let p = control(app, &format!("{group}: {option}")).absolute_position();
        (p.y, p.x)
    };
    let top = at(first);
    for other in others {
        assert!(top < at(other), "{group}: {first} comes before {other}");
    }
}

/// A tiny valid WAV (8 kHz, mono, 16 bit, 0.1 s), to pick as a sound.
fn write_wav(path: &std::path::Path) {
    let data: Vec<u8> = (0..800i16).flat_map(|i| (i * 20).to_le_bytes()).collect();
    let mut f = Vec::new();
    f.extend(b"RIFF");
    f.extend((36 + data.len() as u32).to_le_bytes());
    f.extend(b"WAVEfmt ");
    f.extend(16u32.to_le_bytes());
    f.extend(1u16.to_le_bytes());
    f.extend(1u16.to_le_bytes());
    f.extend(8_000u32.to_le_bytes());
    f.extend(16_000u32.to_le_bytes());
    f.extend(2u16.to_le_bytes());
    f.extend(16u16.to_le_bytes());
    f.extend(b"data");
    f.extend((data.len() as u32).to_le_bytes());
    f.extend(data);
    std::fs::write(path, f).unwrap();
}

/// What the "Choose a file…" dialog answers in a test.
type NextFile = Arc<std::sync::Mutex<Option<PathBuf>>>;

/// A window whose "Choose a file…" dialog answers with whatever `next` holds.
fn window_picking(home: Home, next: &NextFile) -> Ui {
    let answer = next.clone();
    window_tweaked(home, move |env| {
        env.hooks.pick_sound_file = Arc::new(move || answer.lock().unwrap().clone());
    })
}

#[test]
fn the_file_dialog_never_holds_the_window() {
    // Issue #287: the dialog waits for the user, and the check reads the whole file. In the app
    // both ran on the UI thread, which drew nothing meanwhile.
    let home = Home::new("sound-dialog-thread");
    let (answer, waiting) = std::sync::mpsc::channel::<()>();
    let waiting = std::sync::Mutex::new(waiting);
    let ui = window_tweaked(home, move |env| {
        env.background = true;
        env.hooks.pick_sound_file = Arc::new(move || {
            // The user takes their time (at most 10 s here), then cancels.
            let _ = waiting
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(10));
            None
        });
    });
    let app = &ui.app;
    open_page(app, "notifications");
    tall_window(app);
    let started = std::time::Instant::now();
    press(app, "Message sound: Custom file");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "the window waited for the dialog"
    );
    let _ = answer.send(());
}

#[test]
fn the_notifications_page_picks_the_message_sound_and_plays_it() {
    let home = Home::new("message-sound");
    let dir = home.paths().config_dir;
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "notifications");
    tall_window(app);
    assert!(
        checked(app, "Message sound: Tap (default)"),
        "new users get Teams' Tap"
    );
    assert_eq!(store(app).get_message_sound(), "default");
    assert_listed_first(
        app,
        "Message sound",
        "Tap (default)",
        &[
            "Vibe",
            "Nudge",
            "Flick",
            "Pluck",
            "Summon",
            "Ping",
            "IronTeams",
            "Chime",
            "Soft",
            "Pulse",
            "Custom file",
        ],
    );
    assert!(!checked(app, "Message sound: IronTeams"));
    assert!(!checked(app, "Message sound: Vibe"));
    // Teams' message sounds each play when picked.
    press(app, "Message sound: Vibe");
    assert_eq!(Local::load(&dir).sounds.message.slug(), "vibe");
    press(app, "Play message sound");
    press(app, "Message sound: Tap (default)");
    assert_eq!(Local::load(&dir).sounds.message, RingtoneChoice::Teams);
    assert_eq!(
        *ui.log.borrow(),
        ["play Message vibe "],
        "Play previews the pick"
    );
    ui.log.borrow_mut().clear();

    press(app, "Play message sound");
    press(app, "Message sound: Pulse");
    assert_eq!(store(app).get_message_sound(), "pulse");
    assert_eq!(Local::load(&dir).sounds.message, RingtoneChoice::Pulse);
    press(app, "Play message sound");
    assert_eq!(
        *ui.log.borrow(),
        ["play Message default ", "play Message pulse "],
        "Play sends the preview command for the choice shown"
    );
    // The ringtone is its own setting.
    assert_eq!(Local::load(&dir).calls.ringtone, RingtoneChoice::Teams);
}

#[test]
fn the_urgent_message_sound_is_its_own_choice_next_to_the_message_sound() {
    let home = Home::new("urgent-sound");
    let dir = home.paths().config_dir;
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "notifications");
    tall_window(app);
    assert!(checked(app, "Urgent message sound: Prioritize (default)"));
    assert_eq!(store(app).get_urgent_sound(), "default");
    assert_listed_first(
        app,
        "Urgent message sound",
        "Prioritize (default)",
        &["Escalate", "Alarm"],
    );
    press(app, "Play urgent sound");
    press(app, "Urgent message sound: Alarm");
    assert_eq!(store(app).get_urgent_sound(), "alarm");
    assert_eq!(Local::load(&dir).sounds.urgent.slug(), "alarm");
    press(app, "Play urgent sound");
    assert_eq!(
        *ui.log.borrow(),
        ["play Urgent default ", "play Urgent alarm "]
    );
    // The message sound is untouched.
    assert_eq!(Local::load(&dir).sounds.message, RingtoneChoice::Teams);
    press(app, "Urgent message sound: Prioritize (default)");
    assert_eq!(Local::load(&dir).sounds.urgent, RingtoneChoice::Teams);
}

#[test]
fn the_ironteams_sounds_are_a_choice_and_the_teams_download_has_a_switch() {
    let home = Home::new("teams-sounds");
    let dir = home.paths().config_dir;
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "notifications");
    tall_window(app);
    // On by default (a file saved before the switch existed reads as on, see the prefs tests).
    assert!(checked(app, "Download Teams' original sounds"));
    assert!(store(app).get_download_teams_sounds());

    press(app, "Message sound: IronTeams");
    assert_eq!(store(app).get_message_sound(), "ironteams");
    assert_eq!(Local::load(&dir).sounds.message, RingtoneChoice::IronTeams);
    press(app, "Play message sound");
    assert_eq!(*ui.log.borrow(), ["play Message ironteams "]);

    // Off is kept in sounds.json and shown; the choice is not touched.
    press(app, "Download Teams' original sounds");
    assert!(!checked(app, "Download Teams' original sounds"));
    let saved = Local::load(&dir).sounds;
    assert!(!saved.download_teams_sounds);
    assert_eq!(saved.message, RingtoneChoice::IronTeams);
    press(app, "Download Teams' original sounds");
    assert!(checked(app, "Download Teams' original sounds"));
    assert!(Local::load(&dir).sounds.download_teams_sounds);
}

#[test]
fn a_sound_file_becomes_the_custom_message_sound_and_a_bad_one_is_refused() {
    let home = Home::new("message-file");
    let dir = home.paths().config_dir;
    let good = home.0.join("ping.wav");
    std::fs::create_dir_all(&home.0).unwrap();
    write_wav(&good);
    let bad = home.0.join("notes.mp3");
    std::fs::write(&bad, b"this is not audio").unwrap();
    let next = NextFile::default();
    let ui = window_picking(home, &next);
    let app = &ui.app;
    open_page(app, "notifications");
    tall_window(app);

    // Cancelled: Custom is chosen but there is no file, so it plays the default.
    press(app, "Message sound: Custom file");
    assert_eq!(Local::load(&dir).sounds.message, RingtoneChoice::Custom);
    assert_eq!(Local::load(&dir).sounds.message_file, None);

    *next.lock().unwrap() = Some(bad.clone());
    press(app, "Choose a file…");
    assert!(
        store(app).get_notice().contains("can't be used as a sound"),
        "{}",
        store(app).get_notice()
    );
    assert_eq!(Local::load(&dir).sounds.message_file, None);

    *next.lock().unwrap() = Some(good.clone());
    press(app, "Choose a file…");
    let saved = Local::load(&dir).sounds;
    assert_eq!(saved.message, RingtoneChoice::Custom);
    assert_eq!(
        saved.message_file.as_deref(),
        Some(good.to_str().unwrap()),
        "the path is what is saved"
    );
    assert_eq!(store(app).get_message_sound_file(), "ping.wav");
    assert!(checked(app, "Message sound: Custom file"));

    press(app, "Play message sound");
    assert_eq!(
        *ui.log.borrow(),
        [format!("play Message custom {}", good.display())]
    );
}

#[test]
fn a_sound_file_becomes_the_custom_ringtone() {
    let home = Home::new("ringtone-file");
    let dir = home.paths().config_dir;
    let good = home.0.join("ring.wav");
    write_wav(&good);
    let next = NextFile::default();
    let ui = window_picking(home, &next);
    let app = &ui.app;
    open_page(app, "general");
    press(app, "Calls");
    tall_window(app);

    *next.lock().unwrap() = Some(good.clone());
    press(app, "Choose a file…");
    let saved = Local::load(&dir).calls;
    assert_eq!(saved.ringtone, RingtoneChoice::Custom);
    assert_eq!(saved.ringtone_file.as_deref(), Some(good.to_str().unwrap()));
    assert_eq!(store(app).get_ringtone(), "custom");
    assert_eq!(store(app).get_ringtone_file(), "ring.wav");
    // The message sound is untouched.
    assert_eq!(Local::load(&dir).sounds.message, RingtoneChoice::Teams);

    press(app, "Play ringtone");
    assert_eq!(
        *ui.log.borrow(),
        [format!("play Ringtone custom {}", good.display())]
    );
    // Going back to a built-in one keeps the file for later.
    press(app, "Ringtone: Default");
    let kept = Local::load(&dir).calls;
    assert_eq!(kept.ringtone, RingtoneChoice::Teams);
    assert!(kept.ringtone_file.is_some());
}

#[test]
fn an_undo_notice_has_an_undo_button_that_sends_its_number_and_closes_the_notice() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("undo-notice"), Some(tx), false);
    let app = &ui.app;
    while rx.try_recv().is_ok() {}
    UiHandle::new(app.as_weak()).undo_toast("Message deleted".into(), 7);
    assert_eq!(app.get_banner().as_str(), "Message deleted");
    assert_eq!(app.get_banner_action().as_str(), "Undo");
    assert!(app.get_banner_info());

    app.invoke_banner_action_clicked();
    assert!(matches!(rx.try_recv(), Ok(Cmd::Undo(7))));
    assert_eq!(app.get_banner().as_str(), "", "the notice closes");
    assert_eq!(app.get_banner_action().as_str(), "");
}

#[test]
fn the_translation_settings_show_what_teams_has_and_a_change_goes_out_as_a_patch() {
    use crate::backend::settings::{SettingsCmd, Translation};
    use teams_proto::translate::{Language, parse_settings};
    let lang = |code: &str, name: &str| Language {
        code: code.into(),
        name: name.into(),
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = window_with(Home::new("translation"), Some(tx), false);
    let app = &ui.app;
    tall_window(app);
    open_page(app, "general");
    assert!(
        !store(app).get_translate_ready(),
        "nothing to change before Teams has answered"
    );

    UiHandle::new(app.as_weak()).settings_server(ServerData {
        middle_tier: "https://mt.example".into(),
        translation: Some(Translation {
            settings: parse_settings(&serde_json::json!({
                "defaultDisplayLanguage": {"locale": "en-US"},
                "defaultTranslationLanguage": {"locale": "ar-EG"},
                "translationPreferences": {"translationBehavior": "Yes"},
                "authoringLanguages": [{"locale": "en-US"}, {"locale": "de-DE"}],
            })),
            languages: vec![
                lang("ar", "Arabic"),
                lang("en", "English"),
                lang("de", "German"),
            ],
        }),
        ..Default::default()
    });
    tall_window(app);
    let g = store(app);
    assert!(g.get_translate_ready());
    assert_eq!(g.get_translate_target().as_str(), "Arabic");
    assert_eq!(g.get_translate_mode().as_str(), "auto");
    assert_eq!(g.get_translate_never().row_count(), 2);
    while rx.try_recv().is_ok() {}

    press(
        app,
        "When a message is in another language: Never offer translation",
    );
    let Ok(Cmd::Settings(SettingsCmd::Apply(req))) = rx.try_recv() else {
        panic!("the choice was not sent to Teams");
    };
    assert_eq!(req.method, reqwest::Method::PATCH);
    assert_eq!(
        req.url,
        "https://mt.example/beta/users/languageAccountSettings"
    );
    assert_eq!(
        req.body.unwrap()["translationPreferences"]["translationBehavior"],
        "No"
    );

    press(app, "Remove German");
    let Ok(Cmd::Settings(SettingsCmd::Apply(req))) = rx.try_recv() else {
        panic!("the removal was not sent to Teams");
    };
    assert_eq!(
        req.body.unwrap(),
        serde_json::json!({"authoringLanguages": [{"locale": "en-US"}]})
    );
}

/// The screenshot's list: the work account at home in Example Org with a guest organization, a
/// second work account, and a personal Microsoft account that is a guest in Example Org too.
fn with_accounts_and_orgs(home: Home) -> Home {
    home.paths()
        .update_config(|c| {
            c.set_orgs(vec![
                session::OrgRef {
                    tenant_id: "home-tenant".into(),
                    name: "Example Org".into(),
                    is_home: true,
                },
                session::OrgRef {
                    tenant_id: "guest-tenant".into(),
                    name: "Guest Org".into(),
                    is_home: false,
                },
            ]);
            c.add_personal_account("home")?;
            let a = c.accounts.iter_mut().find(|a| a.label == "home").unwrap();
            a.display_name = Some("Pat Example".into());
            a.upn = Some("pat@example.invalid".into());
            c.set_account_orgs(
                "home",
                vec![session::OrgRef {
                    tenant_id: "home-tenant".into(),
                    name: "Example Org".into(),
                    is_home: false,
                }],
            );
            Ok(())
        })
        .unwrap();
    home
}

fn entry_titles(app: &AppWindow) -> Vec<String> {
    store(app)
        .get_entries()
        .iter()
        .map(|e| {
            let title = if e.org.is_empty() {
                if e.name.is_empty() {
                    e.label.to_string()
                } else {
                    e.name.to_string()
                }
            } else if e.guest {
                format!("{} (Guest)", e.org)
            } else {
                e.org.to_string()
            };
            format!("{title}{}", if e.active { " *" } else { "" })
        })
        .collect()
}

#[test]
fn the_menu_lists_every_account_in_every_organization_and_a_pick_switches_account_or_org() {
    let home = with_accounts_and_orgs(Home::new("entries").with_accounts());
    let paths = home.paths();
    let ui = window(home);
    let app = &ui.app;
    press(app, "Profile menu");
    assert_eq!(
        entry_titles(app),
        [
            "Example Org *",
            "Guest Org (Guest)",
            "second",
            "Pat Example",
            "Example Org (Guest)",
        ]
    );
    // One row each, with the check mark on the active one.
    assert!(checked(app, "Switch to Example Org"));
    assert!(!checked(app, "Switch to Guest Org (Guest)"));
    assert!(!checked(app, "Switch to Pat Example"));
    // The account of this window has no "Open in new window"; the others do.
    assert!(
        ElementHandle::find_by_accessible_label(app, "Open Guest Org (Guest) in a new window")
            .next()
            .is_none()
    );
    control(app, "Open Pat Example in a new window");

    // Another account in an organization it is a guest of: the account and the organization.
    press(app, "Switch to Example Org (Guest)");
    let cfg = paths.load_config().unwrap();
    assert_eq!(
        (cfg.account.as_str(), cfg.tenant.as_str()),
        ("home", "home-tenant")
    );
    assert_eq!(*ui.log.borrow(), ["relaunch home@home-tenant"]);

    // The new process runs the personal account as a guest there; its own entry switches back
    // to its personal tenant.
    let Ui { home, .. } = ui;
    let ui = window(home);
    let app = &ui.app;
    press(app, "Profile menu");
    assert!(checked(app, "Switch to Example Org (Guest)"));
    press(app, "Switch to Pat Example");
    assert_eq!(paths.load_config().unwrap().tenant, "consumers");
    assert_eq!(*ui.log.borrow(), ["relaunch home@consumers"]);

    // Another organization of the running account: the organization only.
    let ui = window(ui.home);
    let app = &ui.app;
    press(app, "Profile menu");
    assert!(checked(app, "Switch to Pat Example"));
    press(app, "Switch to Guest Org (Guest)");
    let cfg = paths.load_config().unwrap();
    assert_eq!(
        (cfg.account.as_str(), cfg.tenant.as_str()),
        ("default", "guest-tenant")
    );
    assert_eq!(*ui.log.borrow(), ["relaunch default@guest-tenant"]);
}

#[test]
fn open_in_new_window_starts_the_account_beside_this_one_and_an_open_one_is_shown() {
    let home = with_accounts_and_orgs(Home::new("new-window").with_accounts());
    let paths = home.paths();
    let ui = window(home);
    let app = &ui.app;
    press(app, "Profile menu");
    press(app, "Open Example Org (Guest) in a new window");
    assert_eq!(*ui.log.borrow(), ["open-window home@home-tenant"]);
    assert!(!store(app).get_profile_open(), "the menu closes");
    // This window and the config's active account stay as they are.
    assert_eq!(paths.load_config().unwrap().account, "default");
    assert!(!store(app).get_switch_busy());

    // The account is open in its own window now: its entries say so, and a click shows that
    // window instead of switching.
    OPEN_WINDOWS.with(|o| o.borrow_mut().push("home".into()));
    ui.log.borrow_mut().clear();
    press(app, "Profile menu");
    assert!(
        ElementHandle::find_by_accessible_label(app, "Open Pat Example in a new window")
            .next()
            .is_none()
    );
    press(app, "Show the window of Pat Example");
    assert_eq!(*ui.log.borrow(), ["focus home"]);
    assert_eq!(paths.load_config().unwrap().account, "default");
    // The same account as a guest of an organization is another window: the window of its own
    // tenant is not raised for it, and it still opens in a window of its own.
    ui.log.borrow_mut().clear();
    press(app, "Profile menu");
    assert!(
        ElementHandle::find_by_accessible_label(app, "Show the window of Example Org (Guest)")
            .next()
            .is_none()
    );
    press(app, "Open Example Org (Guest) in a new window");
    assert_eq!(*ui.log.borrow(), ["open-window home@home-tenant"]);
    // The same from Settings > Accounts, where the entries are grouped under their account.
    open_page(app, "accounts");
    tall_window(app);
    let accounts: Vec<String> = ElementHandle::find_by_accessible_label(app, "Account")
        .filter_map(|e| e.accessible_value().map(|v| v.to_string()))
        .collect();
    assert_eq!(accounts, ["Test User", "second", "Pat Example"]);
    assert!(checked(app, "Account: Example Org"));
    press(app, "Account: Personal (Teams free)");
    assert_eq!(ui.log.borrow().last().unwrap(), "focus home");
    OPEN_WINDOWS.with(|o| o.borrow_mut().clear());
}

#[test]
fn add_account_in_the_menu_opens_the_chooser_again_after_a_finished_sign_in() {
    let ui = window(Home::new("add-again").with_accounts());
    let app = &ui.app;
    store(app).set_add_state("done".into());
    press(app, "Profile menu");
    press(app, "Add account");
    assert_eq!(store(app).get_page(), "accounts");
    assert_eq!(store(app).get_add_state(), "");
    control(app, "Personal account (Teams free)");
}

#[test]
fn the_problem_reports_switch_is_off_until_turned_on_and_is_saved() {
    let home = Home::new("problem-reports-switch");
    let dir = home.paths().config_dir;
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "privacy");
    tall_window(app);
    assert!(!checked(app, "Send problem reports"));
    assert!(!store(app).get_problem_reports());
    assert!(!Local::load(&dir).general.send_problem_reports);
    press(app, "Send problem reports");
    assert!(store(app).get_problem_reports());
    assert!(Local::load(&dir).general.send_problem_reports);
    assert_eq!(store(app).get_notice().as_str(), "Saved.");

    press(app, "Send problem reports");
    assert!(!store(app).get_problem_reports());
    assert!(!Local::load(&dir).general.send_problem_reports);

    // The list is one press away, with the switch on or off.
    press(app, "Reports sent");
    assert_eq!(store(app).get_page(), "reports-sent");
}

#[test]
fn crash_reports_are_on_for_a_fresh_home_and_turning_them_off_is_saved() {
    let home = Home::new("crash-reports-switch");
    let dir = home.config_dir();
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "privacy");
    tall_window(app);
    assert!(checked(app, "Send crash reports"));
    assert!(store(app).get_crash_reports());
    assert!(!store(app).get_reports_env_off());
    assert!(text_shown(
        app,
        "Crash reports are on and problem reports are off. Crash reports go to the IronTeams issue tracker and hold no message text, no names and no account identifiers."
    ));
    // This window may not show the notice (a test build): nothing is recorded.
    assert!(!crate::ui::settings::show_crash_notice(app));
    assert!(!app.get_crash_notice());

    press(app, "Send crash reports");
    assert!(!store(app).get_crash_reports());
    let saved = Local::load(&dir).general;
    assert!(!saved.crash_reports);
    assert_eq!(
        saved.crash_notice, 0,
        "the switch does not record the notice"
    );
    assert_eq!(store(app).get_notice().as_str(), "Saved.");
    assert!(text_shown(
        app,
        "IronTeams sends no reports. Report a problem (in About) writes a redacted bundle on this computer."
    ));

    press(app, "Send crash reports");
    assert!(Local::load(&dir).general.crash_reports);
}

#[test]
fn crash_reports_are_on_after_an_update_from_a_file_without_them() {
    let home = Home::new("crash-reports-old-file");
    let dir = home.config_dir();
    std::fs::create_dir_all(&dir).unwrap();
    // Saved by a version before crash reports, with problem reports turned off.
    std::fs::write(
        dir.join(appearance::general::FILE_NAME),
        r#"{"send_problem_reports":false}"#,
    )
    .unwrap();
    let ui = window(home);
    let app = &ui.app;
    open_page(app, "privacy");
    tall_window(app);
    assert!(checked(app, "Send crash reports"));
    assert!(!checked(app, "Send problem reports"));
}

#[test]
fn reports_turned_off_on_the_computer_show_a_line_instead_of_both_switches() {
    let ui = window_tweaked(Home::new("reports-env-off"), |e| e.reports_off = true);
    let app = &ui.app;
    open_page(app, "privacy");
    tall_window(app);
    assert!(store(app).get_reports_env_off());
    assert!(text_shown(
        app,
        "Reports are turned off on this computer (IRONTEAMS_REPORTS=off)."
    ));
    for label in ["Send crash reports", "Send problem reports"] {
        let switches = ElementHandle::find_by_accessible_label(app, label)
            .filter(|e| e.accessible_role() != Some(AccessibleRole::Text))
            .count();
        assert_eq!(switches, 0, "{label} is not offered");
    }
    assert!(text_shown(
        app,
        "IronTeams sends no reports from this computer. Report a problem (in About) writes a redacted bundle on this computer."
    ));
    // What was sent before stays one press away.
    press(app, "Reports sent");
    assert_eq!(store(app).get_page(), "reports-sent");
}

const CRASH_NOTICE_TEXT: &str = "IronTeams now sends short crash reports. They hold no message text, no names and no account identifiers, and name only the kind of account.";

#[test]
fn the_crash_notice_shows_once_when_signed_in_and_comes_back_after_another_notice() {
    use crate::backend::reports::crash::CRASH_NOTICE;
    let home = Home::new("crash-notice");
    let dir = home.config_dir();
    let ui = window_tweaked(home, |e| e.crash_notice = true);
    let app = &ui.app;
    let handle = UiHandle::new(app.as_weak());
    assert!(!app.get_crash_notice());
    assert!(!text_shown(app, CRASH_NOTICE_TEXT));

    // Signed in: the notice shows, and general.json says so at once.
    handle.ready("TU".into());
    assert!(app.get_crash_notice());
    assert!(text_shown(app, CRASH_NOTICE_TEXT));
    assert_eq!(Local::load(&dir).general.crash_notice, CRASH_NOTICE);
    // Once: the next sign-in does not show it again.
    assert!(!crate::ui::settings::show_crash_notice(app));

    // Another notice goes over it; once that one is gone the notice is back.
    handle.banner("Something else".into());
    assert!(text_shown(app, "Something else"));
    assert!(!text_shown(app, CRASH_NOTICE_TEXT));
    testing::mock_elapsed_time(std::time::Duration::from_secs(9));
    assert_eq!(app.get_banner().as_str(), "");
    assert!(text_shown(app, CRASH_NOTICE_TEXT));

    // Its close button puts it away; crash reports stay on.
    press(app, "Close the notice");
    assert!(!app.get_crash_notice());
    assert!(!text_shown(app, CRASH_NOTICE_TEXT));
    assert!(Local::load(&dir).general.crash_reports);
}

#[test]
fn turn_off_on_the_crash_notice_saves_the_switch_and_privacy_settings_opens_the_page() {
    use crate::backend::reports::crash::CRASH_NOTICE;
    let home = Home::new("crash-notice-off");
    let dir = home.config_dir();
    let ui = window_tweaked(home, |e| e.crash_notice = true);
    let app = &ui.app;
    assert!(crate::ui::settings::show_crash_notice(app));
    press(app, "Turn off crash reports");
    assert!(!app.get_crash_notice());
    assert!(!store(app).get_crash_reports());
    let saved = Local::load(&dir).general;
    assert!(!saved.crash_reports);
    assert_eq!(
        saved.crash_notice, CRASH_NOTICE,
        "turning off keeps the record"
    );

    // "Privacy settings": the notice goes and Settings opens on Privacy.
    app.set_crash_notice(true);
    press(app, "Privacy settings");
    assert!(!app.get_crash_notice());
    assert!(store(app).get_open());
    assert_eq!(store(app).get_page(), "privacy");
}

#[test]
fn reports_sent_says_in_words_what_a_crash_report_was_about() {
    use crate::backend::reports::crash::report::{AccountKind, Bucket, CrashReport, Kind, Side};
    use crate::backend::reports::sent_log::{CRASH_FILE, Entry, SentLog, Status};
    use slint::Model;

    let home = Home::new("reports-sent-crash");
    let data = home.paths().data_dir;
    let ui = window(home);
    let app = &ui.app;
    let panic = CrashReport {
        v: 1,
        install: "0123456789abcdef0123456789abcdef".into(),
        app_version: "0.3.0".into(),
        os: "windows".into(),
        arch: "x86_64".into(),
        account_kind: AccountKind::Work,
        kind: Kind::Panic,
        site: Some("crates/ironteams/src/backend/outbox.rs".into()),
        line: Some(212),
        fatal: Some(true),
        side: None,
        bucket: None,
        trail: vec!["SelectChat".into(), "Send".into()],
    };
    let freeze = CrashReport {
        kind: Kind::Freeze,
        site: None,
        line: None,
        fatal: None,
        side: Some(Side::Ui),
        bucket: Some(Bucket::UpToFiveMinutes),
        trail: vec!["Calendar".into()],
        ..panic.clone()
    };
    let log = SentLog::with_file(&data, "work", CRASH_FILE);
    log.append(&Entry {
        sent_at: "2026-12-10T08:00:00Z".into(),
        status: Status::Http(202),
        report: panic,
    });
    log.append(&Entry {
        sent_at: "2026-12-10T09:00:00Z".into(),
        status: Status::Http(202),
        report: freeze,
    });
    open_page(app, "reports-sent");
    tall_window(app);

    let rows = store(app).get_reports_sent();
    assert_eq!(rows.row_count(), 2);
    let newest = rows.row_data(0).unwrap();
    assert_eq!(
        (
            newest.kind.as_str(),
            newest.side.as_str(),
            newest.bucket.as_str()
        ),
        ("freeze", "ui", "1-5m")
    );
    assert!(
        newest.json.contains("\"bucket\": \"1-5m\""),
        "{}",
        newest.json
    );
    let oldest = rows.row_data(1).unwrap();
    assert_eq!(
        (oldest.kind.as_str(), oldest.site.as_str(), oldest.fatal),
        ("panic", "crates/ironteams/src/backend/outbox.rs", true)
    );
    assert!(oldest.json.contains("\"line\": 212"), "{}", oldest.json);
    assert!(text_shown(
        app,
        "A crash in crates/ironteams/src/backend/outbox.rs; the app closed"
    ));
    assert!(text_shown(
        app,
        "The UI stopped responding for 1 to 5 minutes"
    ));
}

#[test]
fn a_saved_problem_report_offers_a_github_issue_with_its_file_name() {
    let ui = window(Home::new("report-issue"));
    let app = &ui.app;
    open_page(app, "about");
    tall_window(app);
    assert_eq!(
        ElementHandle::find_by_accessible_label(app, "Open an issue on GitHub").count(),
        0,
        "no issue button before a report is saved"
    );
    press(app, "Report a problem");
    assert_eq!(store(app).get_last_report().as_str(), "/tmp/report.tar.gz");
    press(app, "Open an issue on GitHub");
    let opened = ui.log.borrow().last().unwrap().clone();
    assert!(
        opened.starts_with(
            "open https://github.com/MohamedEslam04/teams-in-rust/issues/new?template=bug_report.yml&version="
        ),
        "{opened}"
    );
    assert!(opened.ends_with("&report=report.tar.gz"), "{opened}");
    assert!(!opened.contains("/tmp"), "{opened}");
}

#[test]
fn reports_sent_lists_every_report_newest_first_and_marks_one_that_was_not_sent() {
    use crate::backend::reports::report::ProblemReport;
    use crate::backend::reports::sent_log::{Entry, SentLog, Status};
    use slint::Model;

    let home = Home::new("reports-sent");
    let data = home.paths().data_dir;
    let ui = window(home);
    let app = &ui.app;
    let report = |path: &str| ProblemReport {
        v: 1,
        install: "0123456789abcdef0123456789abcdef".into(),
        app_version: "0.2.7".into(),
        os: "linux".into(),
        account_kind: "work".into(),
        endpoint: "conversation_list".into(),
        path: path.into(),
        change: "missing".into(),
        from: None,
        to: None,
    };

    // Nothing sent yet.
    open_page(app, "reports-sent");
    tall_window(app);
    assert_eq!(value_of(app, "Settings page"), "Reports sent");
    assert_eq!(store(app).get_reports_sent().row_count(), 0);

    // One delivered report from one account window and one that never got an answer from another.
    SentLog::new(&data, "work").append(&Entry {
        sent_at: "2026-12-10T08:00:00Z".into(),
        status: Status::Http(202),
        report: report("conversations[].id"),
    });
    SentLog::new(&data, "personal").append(&Entry {
        sent_at: "2026-12-10T09:30:00Z".into(),
        status: Status::NotSent,
        report: report("conversations[].topic"),
    });
    open_page(app, "reports-sent");
    tall_window(app);

    let rows = store(app).get_reports_sent();
    assert_eq!(rows.row_count(), 2);
    let newest = rows.row_data(0).unwrap();
    assert_eq!(newest.when.as_str(), "2026-12-10 09:30 UTC");
    assert_eq!(newest.status.as_str(), "not_sent");
    assert!(!newest.delivered);
    assert!(newest.json.contains("\"path\": \"conversations[].topic\""));
    let oldest = rows.row_data(1).unwrap();
    assert_eq!(oldest.status.as_str(), "202");
    assert!(oldest.delivered);
    assert!(oldest.json.contains("\"endpoint\": \"conversation_list\""));

    // The page says which is which, and the two are not worded alike.
    let described = |label: &str| {
        ElementHandle::find_by_accessible_label(app, label)
            .next()
            .unwrap_or_else(|| panic!("no entry labelled {label:?}"))
            .accessible_description()
            .unwrap_or_default()
            .to_string()
    };
    assert_eq!(described("Report sent 2026-12-10 09:30 UTC"), "Not sent");
    assert_eq!(described("Report sent 2026-12-10 08:00 UTC"), "Sent");

    // Back goes to Privacy.
    press(app, "Back to Privacy");
    assert_eq!(store(app).get_page(), "privacy");
}
