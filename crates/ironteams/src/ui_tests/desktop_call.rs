//! The desktop call window (docs/designs/desktop-call-window.md, slice 2) through the real main
//! window, engine and fake call driver. The main window's mode is set by hand (the watch is not
//! installed under the testing backend) and the window is made capable on any CI system; the
//! window's own buttons are clicked in its own `DesktopCallWindow`.

use super::call::{CallHarness, cs};
use super::*;
use crate::backend::call::{Event, Person};
use crate::ui::desktop_call;
use crate::window_watch::{Mode, set_test_mode};
use crate::{DesktopCallStore, DesktopCallWindow};
use i_slint_backend_testing::{AccessibleRole, ElementQuery};
use std::time::Duration;

/// A call harness with the desktop window possible; everything back as it was when dropped.
struct Desk {
    c: CallHarness,
}

impl Desk {
    fn new() -> Self {
        desktop_call::reset_for_test();
        desktop_call::set_test_capable(true);
        Desk {
            c: CallHarness::new(),
        }
    }

    fn app(&self) -> &AppWindow {
        &self.c.h.app
    }

    /// The main window goes out of sight (`Minimized` or `Hidden`), or comes back (`Visible`).
    fn mode(&self, m: Mode) {
        set_test_mode(Some(m));
        desktop_call::mode_changed(self.app(), m);
    }

    fn window(&self) -> DesktopCallWindow {
        desktop_call::test_window().expect("the desktop call window is open")
    }

    fn open(&self) -> bool {
        desktop_call::test_window().is_some()
    }

    fn shown(&self) -> String {
        self.window()
            .global::<DesktopCallStore>()
            .get_shown()
            .to_string()
    }

    /// The labels of the window's buttons. A query reaches a nested element once per level above
    /// it, so the labels are deduplicated.
    fn buttons(&self) -> Vec<String> {
        let mut v: Vec<_> = ElementQuery::from_root(&self.window())
            .match_accessible_role(AccessibleRole::Button)
            .find_all()
            .iter()
            .map(label)
            .collect();
        v.sort();
        v.dedup();
        v
    }

    fn button(&self, label: &str) -> ElementHandle {
        ElementHandle::find_by_accessible_label(&self.window(), label)
            .find(|e| e.accessible_role() == Some(AccessibleRole::Button))
            .unwrap_or_else(|| panic!("no button {label:?} in {:?}", self.buttons()))
    }

    fn has_button(&self, label: &str) -> bool {
        self.buttons().iter().any(|b| b == label)
    }

    fn shows(&self, text: &str) -> bool {
        ElementHandle::find_by_accessible_label(&self.window(), text)
            .next()
            .is_some()
    }

    /// Ada and us in the meeting; Ada's camera sends when `camera`.
    fn ada(&self, camera: bool) {
        self.c.fake.emit(Event::Roster(vec![
            Person {
                mri: "8:orgid:ada".into(),
                name: "Ada Lovelace".into(),
                camera_on: camera,
                ..Default::default()
            },
            Person {
                mri: "8:orgid:me".into(),
                name: "Me".into(),
                me: true,
                ..Default::default()
            },
        ]));
    }

    /// Two looks of the call's watch (a view is sent once it settled).
    fn look(&self) {
        crate::ui::call::watch(self.app());
        crate::ui::call::watch(self.app());
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        set_test_mode(None);
        desktop_call::reset_for_test();
    }
}

fn sorted(v: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = v.iter().map(|s| (*s).to_owned()).collect();
    v.sort();
    v
}

#[test]
fn minimizing_during_a_connected_call_opens_the_window_and_restoring_closes_it() {
    let d = Desk::new();
    d.c.connected();
    d.ada(false);
    assert!(!d.open(), "the main window is in sight");
    d.mode(Mode::Minimized);
    assert!(d.open());
    assert_eq!(d.shown(), "person");
    assert!(d.shows("Ada Lovelace"));
    d.mode(Mode::Visible);
    assert!(!d.open());
    // Closed to the tray: the same.
    d.mode(Mode::Hidden);
    assert!(d.open());
}

#[test]
fn with_the_floating_call_inside_the_main_window_only_call_mini_shows() {
    let d = Desk::new();
    d.c.connected();
    cs(d.app()).set_minimized(true);
    d.mode(Mode::Visible);
    desktop_call::call_changed(d.app());
    assert!(!d.open());
    assert!(
        ElementHandle::find_by_element_type_name(d.app(), "CallMini")
            .next()
            .is_some()
    );
}

#[test]
fn hide_keeps_the_call_and_only_the_call_stage_lets_the_window_back() {
    let d = Desk::new();
    d.c.connected();
    d.mode(Mode::Minimized);
    click(&d.button("Hide (call continues)"));
    assert!(!d.open());
    assert_eq!(d.c.phase(), "connected", "the call goes on");
    assert!(!d.c.fake.calls().iter().any(|c| c == "leave"));

    // Back onto a chat page (the floating call in the main window), then minimized: still hidden.
    cs(d.app()).set_minimized(true);
    d.mode(Mode::Visible);
    d.mode(Mode::Minimized);
    assert!(!d.open());

    // Back onto the call stage, then minimized: the window opens again.
    cs(d.app()).set_minimized(false);
    d.mode(Mode::Visible);
    d.mode(Mode::Minimized);
    assert!(d.open());
}

#[test]
fn leave_in_a_meeting_asks_first_even_with_confirm_leave_off() {
    let d = Desk::new();
    d.c.connected();
    assert!(!d.app().global::<crate::SettingsStore>().get_confirm_leave());
    d.mode(Mode::Minimized);
    click(&d.button("Leave call"));
    assert!(d.shows("Leave the meeting?"));
    assert!(!d.c.sent().iter().any(|s| s == "leave"), "asked first");
    assert_eq!(sorted(&["Cancel", "Leave"]), d.buttons(), "only those two");

    click(&d.button("Cancel"));
    assert!(!d.shows("Leave the meeting?"));
    assert!(
        !d.c.sent().iter().any(|s| s == "leave"),
        "Cancel sends nothing"
    );

    click(&d.button("Leave call"));
    click(&d.button("Leave"));
    assert_eq!(d.c.sent().last().map(String::as_str), Some("leave"));
}

#[test]
fn leave_in_a_direct_call_hangs_up_at_once() {
    let d = Desk::new();
    d.c.connected();
    d.mode(Mode::Minimized);
    cs(d.app()).set_kind("direct".into());
    desktop_call::call_changed(d.app());
    click(&d.button("Leave call"));
    assert_eq!(d.c.sent().last().map(String::as_str), Some("leave"));
    assert!(!d.open() || !d.shows("Leave the meeting?"));
}

#[test]
fn controls_that_do_not_apply_are_not_drawn() {
    let d = Desk::new();
    d.c.connected();
    let s = cs(d.app());
    s.set_can_camera(false);
    s.set_camera(false);
    s.set_sharing(false);
    d.mode(Mode::Minimized);
    desktop_call::call_changed(d.app());
    assert!(!d.has_button("Turn camera on"), "{:?}", d.buttons());
    assert!(!d.has_button("Stop sharing"), "{:?}", d.buttons());
    assert!(d.has_button("Mute"));

    s.set_can_camera(true);
    desktop_call::call_changed(d.app());
    assert!(d.has_button("Turn camera on"));
    click(&d.button("Turn camera on"));
    assert_eq!(d.c.sent().last().map(String::as_str), Some("camera"));
    click(&d.button("Mute"));
    assert_eq!(d.c.sent().last().map(String::as_str), Some("mute"));
}

#[test]
fn stop_sharing_shows_while_we_share_and_sends_the_share_toggle() {
    let d = Desk::new();
    d.c.connected();
    d.mode(Mode::Minimized);
    d.c.fake.emit(Event::Share {
        available: true,
        sharing: true,
    });
    assert!(cs(d.app()).get_sharing());
    click(&d.button("Stop sharing"));
    let sent = d.c.sent().last().cloned().unwrap_or_default();
    assert!(sent.starts_with("share any"), "{sent}");
}

#[test]
fn the_lobby_shows_waiting_with_back_hide_and_leave_and_admission_shows_the_person() {
    let d = Desk::new();
    d.c.open_prejoin();
    click(&d.c.button("Join now"));
    d.c.fake.emit(Event::Lobby);
    d.mode(Mode::Minimized);
    assert!(d.open());
    assert_eq!(d.shown(), "lobby");
    assert!(d.shows("Waiting to be let in"));
    assert_eq!(
        d.buttons(),
        sorted(&["Back to call", "Hide (call continues)", "Leave call"])
    );

    d.c.fake.emit(Event::Connecting);
    assert!(!d.open(), "connecting does not show it");
    d.c.fake.emit(Event::Connected);
    assert!(d.open());
    assert_eq!(d.shown(), "person");
    assert!(!d.shows("Waiting to be let in"));
    assert!(d.has_button("Mute"));
}

#[cfg(target_os = "linux")]
#[test]
fn on_linux_any_own_share_shows_the_bar_and_no_picture() {
    let d = Desk::new();
    d.c.connected();
    d.ada(true);
    d.c.fake.emit(Event::Share {
        available: true,
        sharing: true,
    });
    d.mode(Mode::Minimized);
    assert_eq!(d.shown(), "bar");
    assert!(d.shows("You are sharing"));
    assert!(!d.shows("Ada Lovelace"), "no faces");
    assert!(!d.shows("Ada Lovelace's video"), "no picture");
    assert_eq!(
        d.buttons(),
        sorted(&[
            "Back to call",
            "Hide (call continues)",
            "Leave call",
            "Mute",
            "Stop sharing"
        ])
    );
}

#[test]
fn with_the_setting_off_it_never_opens() {
    let d = Desk::new();
    d.c.connected();
    desktop_call::setting_changed(d.app(), false);
    d.mode(Mode::Minimized);
    assert!(!d.open());
    d.mode(Mode::Hidden);
    assert!(!d.open());
    // Switched on while out of sight: it opens at once.
    desktop_call::setting_changed(d.app(), true);
    assert!(d.open());
}

#[test]
fn a_call_that_ends_shows_call_ended_then_closes_after_three_seconds() {
    let d = Desk::new();
    d.c.connected();
    d.mode(Mode::Minimized);
    assert!(d.open());
    d.c.fake.emit(Event::Ended("The meeting ended.".into()));
    assert_eq!(d.c.phase(), "ended");
    assert!(d.open());
    assert_eq!(d.shown(), "ended");
    assert!(d.shows("Call ended"));
    assert!(d.buttons().is_empty(), "{:?}", d.buttons());
    testing::mock_elapsed_time(Duration::from_millis(2900));
    assert!(d.open());
    testing::mock_elapsed_time(Duration::from_millis(200));
    assert!(!d.open());
}

#[test]
fn back_to_call_opens_the_call_stage_and_closes_the_window_and_so_does_the_tray() {
    let d = Desk::new();
    d.c.connected();
    cs(d.app()).set_minimized(true);
    d.mode(Mode::Minimized);
    assert!(d.open());
    click(&d.button("Back to call"));
    assert!(!d.open());
    assert!(!cs(d.app()).get_minimized(), "on the call stage");
    assert!(d.app().window().is_visible());

    cs(d.app()).set_minimized(true);
    d.mode(Mode::Hidden);
    assert!(d.open());
    crate::tray_wiring::open(d.app());
    assert!(!d.open());
    assert!(!cs(d.app()).get_minimized());
}

#[test]
fn out_of_sight_in_a_meeting_the_window_asks_for_its_person_at_the_strip_size() {
    let d = Desk::new();
    d.c.connected();
    d.ada(true);
    d.mode(Mode::Minimized);
    d.look();
    let view =
        d.c.sent()
            .into_iter()
            .rfind(|s| s.starts_with("video-view"))
            .expect("a view was sent");
    assert_eq!(view, "video-view strip 8:orgid:ada");

    // Her camera goes off: nobody is asked for.
    d.ada(false);
    d.look();
    let view =
        d.c.sent()
            .into_iter()
            .rfind(|s| s.starts_with("video-view"))
            .unwrap();
    assert_eq!(view, "video-view");
}

#[test]
fn the_attributes_hook_changes_only_the_call_window() {
    use slint::winit_030::winit::window::{WindowAttributes, WindowLevel};
    let other = desktop_call::window_attributes(WindowAttributes::default());
    let plain = WindowAttributes::default();
    assert_eq!(other.active, plain.active);
    assert_eq!(other.decorations, plain.decorations);
    assert_eq!(other.window_level, plain.window_level);
    assert_eq!(other.content_protected, plain.content_protected);

    let call = desktop_call::call_window_attributes(WindowAttributes::default());
    assert!(!call.active, "takes no focus");
    assert!(!call.decorations);
    assert_eq!(call.window_level, WindowLevel::AlwaysOnTop);
    assert!(call.content_protected);
    // And the next window is left alone again.
    let after = desktop_call::window_attributes(WindowAttributes::default());
    assert_eq!(after.active, plain.active);
}
