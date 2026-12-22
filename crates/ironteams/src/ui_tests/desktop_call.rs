//! The desktop call window (docs/designs/desktop-call-window.md, slice 2) through the real main
//! window, engine and fake call driver. The main window's mode is set by hand (the watch is not
//! installed under the testing backend) and the window is made capable on any CI system; the
//! window's own buttons are clicked in its own `DesktopCallWindow`.

use super::call::{CallHarness, cs};
use super::*;
use crate::backend::call::{Event, Person};
use crate::ui::desktop_call;
use crate::window_watch::{Mode, set_test_focus, set_test_mode};
use crate::{DesktopCallStore, DesktopCallWindow};
use i_slint_backend_testing::{AccessibleRole, ElementQuery};
use slint::Model;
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

    /// The main window, in sight, gets or loses the keyboard focus.
    fn focus(&self, on: bool) {
        set_test_mode(Some(Mode::Visible));
        set_test_focus(on);
        desktop_call::focus_changed(self.app());
    }

    /// The user goes to another app and stays there; the main window is still in sight.
    fn leave(&self) {
        self.focus(false);
        testing::mock_elapsed_time(Duration::from_millis(700));
    }

    fn mini_inside(&self) -> bool {
        ElementHandle::find_by_element_type_name(self.app(), "CallMini")
            .next()
            .is_some()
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

    /// Clicks the "Leave the meeting?" card's Leave (`yes`) or Cancel (`no`).
    fn answer(&self, id: &str) {
        let card =
            ElementHandle::find_by_element_id(&self.window(), &format!("LeaveConfirm::{id}"))
                .next()
                .expect("the card is up");
        click(&card);
    }

    /// The people the window's own `CallStore` holds, in order.
    fn people(&self) -> Vec<String> {
        cs_of(&self.window())
            .get_mini_people()
            .iter()
            .map(|p| p.name.to_string())
            .collect()
    }

    /// The last cameras asked for.
    fn view(&self) -> String {
        self.look();
        self.c
            .sent()
            .into_iter()
            .rfind(|s| s.starts_with("video-view"))
            .expect("a view was sent")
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
        set_test_focus(true);
        desktop_call::reset_for_test();
    }
}

/// The desktop call window's own `CallStore`.
fn cs_of(w: &DesktopCallWindow) -> crate::CallStore<'_> {
    w.global::<crate::CallStore>()
}

/// Someone in the meeting whose camera sends; `spoke` orders the speakers.
fn speaker(name: &str, spoke: u64) -> Person {
    Person {
        mri: format!("8:orgid:{name}"),
        name: name.into(),
        camera_on: true,
        spoke,
        ..Default::default()
    }
}

fn picture() -> slint::Image {
    slint::Image::from_rgb8(slint::SharedPixelBuffer::new(4, 2))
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
    assert!(d.mini_inside());
}

#[test]
fn leaving_the_main_window_for_700_ms_opens_it_and_coming_back_closes_it() {
    let d = Desk::new();
    d.c.connected();
    d.focus(false);
    testing::mock_elapsed_time(Duration::from_millis(600));
    desktop_call::call_changed(d.app());
    assert!(!d.open(), "too soon");
    testing::mock_elapsed_time(Duration::from_millis(100));
    assert!(d.open());
    assert_eq!(d.shown(), "person");
    d.focus(true);
    assert!(!d.open());

    // A look at another window and back opens nothing, and the next one counts from zero.
    d.focus(false);
    testing::mock_elapsed_time(Duration::from_millis(500));
    d.focus(true);
    testing::mock_elapsed_time(Duration::from_millis(500));
    d.focus(false);
    testing::mock_elapsed_time(Duration::from_millis(500));
    assert!(!d.open());
    testing::mock_elapsed_time(Duration::from_millis(200));
    assert!(d.open());
}

#[test]
fn a_call_that_connects_while_the_user_is_elsewhere_opens_it() {
    let d = Desk::new();
    d.leave();
    assert!(!d.open(), "no call");
    d.c.connected();
    assert!(d.open());
}

#[test]
fn only_one_floating_call_is_drawn() {
    let d = Desk::new();
    d.c.connected();
    cs(d.app()).set_minimized(true);
    assert!(d.mini_inside());
    d.leave();
    assert!(d.open());
    assert!(!d.mini_inside(), "it is on the desktop");
    d.focus(true);
    assert!(!d.open());
    assert!(d.mini_inside());

    // Hidden outside: the one inside is back.
    d.leave();
    click(&d.button("Hide (call continues)"));
    assert!(!d.open());
    assert!(d.mini_inside());
}

#[test]
fn hide_stays_hidden_while_the_call_stage_is_in_sight_without_the_focus() {
    let d = Desk::new();
    d.c.connected();
    d.leave();
    click(&d.button("Hide (call continues)"));
    assert!(!d.open());
    desktop_call::call_changed(d.app());
    testing::mock_elapsed_time(Duration::from_secs(2));
    desktop_call::call_changed(d.app());
    assert!(!d.open(), "a call update does not bring it back");
    d.mode(Mode::Minimized);
    assert!(!d.open());

    // Seen again, then left again: it opens.
    d.focus(true);
    d.leave();
    assert!(d.open());
}

#[test]
fn back_to_call_does_not_flash_it_before_the_focus_arrives() {
    let d = Desk::new();
    d.c.connected();
    d.leave();
    click(&d.button("Back to call"));
    assert!(!d.open());
    desktop_call::call_changed(d.app());
    testing::mock_elapsed_time(Duration::from_millis(300));
    assert!(!d.open());
    d.focus(true);
    testing::mock_elapsed_time(Duration::from_secs(1));
    assert!(!d.open());
}

#[test]
fn with_the_setting_off_leaving_the_main_window_opens_nothing() {
    let d = Desk::new();
    d.c.connected();
    cs(d.app()).set_minimized(true);
    desktop_call::setting_changed(d.app(), false);
    d.leave();
    assert!(!d.open());
    assert!(d.mini_inside());
}

#[test]
fn with_the_switch_off_leaving_the_main_window_opens_nothing() {
    let d = Desk::new();
    d.c.connected();
    desktop_call::read_switch(Some(std::ffi::OsStr::new("off")));
    d.leave();
    assert!(!d.open());
}

#[test]
fn with_both_windows_in_sight_the_main_windows_larger_size_wins() {
    let d = Desk::new();
    d.c.connected();
    d.ada(true);
    let main = d.view();
    assert!(
        main.contains("8:orgid:ada") && !main.contains("strip"),
        "{main}"
    );
    d.leave();
    assert!(d.open());
    assert_eq!(d.view(), main);
    // Someone else speaks: both windows are served, nobody is asked for twice.
    d.c.fake
        .emit(Event::Roster(vec![speaker("Ada", 2), speaker("Bo", 1)]));
    let both = d.view();
    assert_eq!(both.matches("8:orgid:Ada").count(), 1, "{both}");
    assert!(both.contains("8:orgid:Bo"), "{both}");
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
    click(&d.button("Leave"));
    assert!(d.shows("Leave the meeting?"));
    assert!(!d.c.sent().iter().any(|s| s == "leave"), "asked first");

    d.answer("no");
    assert!(!d.shows("Leave the meeting?"));
    assert!(
        !d.c.sent().iter().any(|s| s == "leave"),
        "Cancel sends nothing"
    );

    click(&d.button("Leave"));
    d.answer("yes");
    assert_eq!(d.c.sent().last().map(String::as_str), Some("leave"));
}

#[test]
fn leave_in_a_direct_call_hangs_up_at_once() {
    let d = Desk::new();
    d.c.connected();
    d.mode(Mode::Minimized);
    cs(d.app()).set_kind("direct".into());
    desktop_call::call_changed(d.app());
    click(&d.button("Leave"));
    assert_eq!(d.c.sent().last().map(String::as_str), Some("leave"));
    assert!(!d.open() || !d.shows("Leave the meeting?"));
}

#[test]
fn it_is_the_floating_call_with_hide_added() {
    let d = Desk::new();
    d.c.connected();
    d.ada(false);
    cs(d.app()).set_minimized(true);
    let mini = |root: ElementHandle| (root.size().width, root.size().height);
    let inside = ElementHandle::find_by_element_type_name(d.app(), "CallMini")
        .next()
        .expect("the floating call in the main window");
    let inside_size = mini(inside);
    d.mode(Mode::Minimized);
    let outside = ElementHandle::find_by_element_type_name(&d.window(), "CallMini")
        .next()
        .expect("the same component outside");
    assert_eq!(mini(outside), inside_size);
    assert_eq!(
        d.buttons(),
        sorted(&[
            "Back to call",
            "Camera",
            "Hide (call continues)",
            "Leave",
            "Mute",
            "Share",
            "Show more people"
        ])
    );
    let (own, main) = (d.window(), cs(d.app()));
    let own = cs_of(&own);
    assert_eq!(own.get_title(), main.get_title());
    assert_eq!(own.get_timer(), main.get_timer());
}

#[test]
fn its_buttons_go_to_the_main_windows_call() {
    let d = Desk::new();
    d.c.connected();
    let s = cs(d.app());
    s.set_can_camera(false);
    s.set_camera(false);
    d.mode(Mode::Minimized);
    desktop_call::call_changed(d.app());
    assert_eq!(d.button("Camera").accessible_enabled(), Some(false));

    s.set_can_camera(true);
    desktop_call::call_changed(d.app());
    click(&d.button("Camera"));
    assert_eq!(d.c.sent().last().map(String::as_str), Some("camera"));
    click(&d.button("Mute"));
    assert_eq!(d.c.sent().last().map(String::as_str), Some("mute"));
}

#[test]
fn more_people_shows_them_asks_for_their_cameras_and_is_kept_in_the_main_window() {
    let d = Desk::new();
    d.c.connected();
    d.c.fake
        .emit(Event::Roster(vec![speaker("Ada", 2), speaker("Bo", 1)]));
    d.mode(Mode::Minimized);
    assert_eq!(d.people(), ["Ada", "Bo"]);
    assert_eq!(d.view(), "video-view strip 8:orgid:Ada");

    click(&d.button("Show more people"));
    assert_eq!(cs(d.app()).get_mini_layout(), "gallery");
    assert_eq!(d.view(), "video-view strip 8:orgid:Ada\nstrip 8:orgid:Bo");

    click(&d.button("Show the speaker"));
    assert_eq!(cs(d.app()).get_mini_layout(), "speaker");
    assert_eq!(d.view(), "video-view strip 8:orgid:Ada");
}

#[test]
fn a_new_speaker_does_not_take_the_tile_at_once() {
    let d = Desk::new();
    d.c.connected();
    d.c.fake
        .emit(Event::Roster(vec![speaker("Ada", 2), speaker("Bo", 1)]));
    d.mode(Mode::Minimized);
    d.c.fake
        .emit(Event::Roster(vec![speaker("Ada", 2), speaker("Bo", 3)]));
    let first = cs(d.app()).get_mini_people().row_data(0).unwrap();
    assert_eq!(first.name, "Bo", "the floating call inside follows at once");
    assert_eq!(d.people(), ["Ada", "Bo"], "2.5 s must pass first");
}

#[test]
fn it_follows_the_other_sides_camera_and_ours_when_we_are_alone() {
    let d = Desk::new();
    d.c.connected();
    d.ada(false);
    cs(d.app()).set_kind("direct".into());
    d.mode(Mode::Minimized);
    cs(d.app()).set_remote_video(picture());
    cs(d.app()).set_has_remote_video(true);
    cs(d.app()).set_self_view(picture());
    cs(d.app()).set_has_self_view(true);
    desktop_call::frame(d.app());
    let w = d.window();
    assert!(cs_of(&w).get_has_remote_video());
    assert_eq!(cs_of(&w).get_remote_video().size().width, 4);
    assert!(!cs_of(&w).get_has_self_view(), "no tile of ours here");

    // Alone: our own tile.
    d.c.fake.emit(Event::Roster(vec![Person {
        name: "Me".into(),
        me: true,
        ..Default::default()
    }]));
    cs(d.app()).set_self_view(picture());
    cs(d.app()).set_has_self_view(true);
    desktop_call::frame(d.app());
    assert!(cs_of(&w).get_has_self_view());
    assert!(!cs_of(&w).get_has_remote_video());
}

#[test]
fn someone_elses_share_takes_the_tiles_place() {
    let d = Desk::new();
    d.c.connected();
    d.ada(true);
    d.c.fake.emit(Event::Presenter("Ada Lovelace".into()));
    d.mode(Mode::Minimized);
    assert_eq!(d.shown(), "share");
    assert!(d.shows("Ada Lovelace is presenting"));
    assert!(d.shows("Waiting for the shared screen…"));
    cs(d.app()).set_content_video(picture());
    cs(d.app()).set_has_content(true);
    desktop_call::frame(d.app());
    assert!(d.shows("Shared screen"));
    assert!(!d.shows("Waiting for the shared screen…"));
    assert!(!d.has_button("Show more people"));
    assert!(d.has_button("Mute"));
}

#[test]
fn reconnecting_and_on_hold_are_said() {
    let d = Desk::new();
    d.c.connected();
    d.ada(true);
    d.mode(Mode::Minimized);
    let s = cs(d.app());
    s.set_phase("reconnecting".into());
    desktop_call::call_changed(d.app());
    assert!(d.shows("Reconnecting…"));

    s.set_phase("connected".into());
    s.set_held(true);
    s.set_held_name("Standup".into());
    desktop_call::call_changed(d.app());
    assert!(!d.shows("Reconnecting…"));
    assert_eq!(d.shown(), "person");
    assert!(d.shows("Standup · On hold"));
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
        sorted(&["Back to call", "Hide (call continues)", "Leave"])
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
    let w = d.window();
    let own = cs_of(&w);
    assert!(d.people().is_empty(), "no person in the window's copy");
    assert_eq!(own.get_title(), "", "a 1:1 call's title is a person");
    assert_eq!(own.get_held_name(), "");
    assert_eq!(own.get_slot_videos().row_count(), 0);
    assert!(!own.get_has_remote_video() && !own.get_has_content() && !own.get_has_self_view());
    assert!(!d.shows("Ada Lovelace"), "no faces");
    assert!(!d.shows("Ada Lovelace's video"), "no picture");
    assert_eq!(
        d.buttons(),
        sorted(&[
            "Back to call",
            "Hide (call continues)",
            "Leave",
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
    assert_eq!(d.view(), "video-view strip 8:orgid:ada");

    // Her camera goes off: nobody is asked for.
    d.ada(false);
    assert_eq!(d.view(), "video-view");
}

/// Presses the window at `from` and moves to `to`, the button still held.
fn press_and_move(d: &Desk, from: (f32, f32), to: (f32, f32)) {
    let w = d.window();
    let at = |(x, y): (f32, f32)| slint::LogicalPosition::new(x, y);
    w.window()
        .dispatch_event(WindowEvent::PointerMoved { position: at(from) });
    w.window().dispatch_event(WindowEvent::PointerPressed {
        position: at(from),
        button: PointerEventButton::Left,
    });
    w.window()
        .dispatch_event(WindowEvent::PointerMoved { position: at(to) });
}

#[test]
fn a_free_spot_drags_the_window_and_its_buttons_still_work_after() {
    let d = Desk::new();
    d.c.connected();
    d.ada(false);
    d.leave();
    // The handle at the top, then a person's tile. The system takes the pointer over: the release
    // never comes.
    for from in [(180., 14.), (180., 200.)] {
        let before = desktop_call::test_drags();
        press_and_move(&d, from, (from.0 + 30., from.1 + 10.));
        let w = d.window();
        w.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(from.0 + 60., from.1 + 10.),
        });
        assert_eq!(
            desktop_call::test_drags(),
            before + 1,
            "once, from {from:?}"
        );
        testing::mock_elapsed_time(Duration::from_millis(16));
        // The window took the focus with the drag: only the main window's counts.
        d.focus(false);
        assert!(d.open());
        let label = if d.has_button("Mute") {
            "Mute"
        } else {
            "Unmute"
        };
        let sent = d.c.sent().len();
        click(&d.button(label));
        assert!(d.c.sent().len() > sent, "{label} works after a drag");
    }
}

#[test]
fn a_click_or_a_press_on_a_button_drags_nothing() {
    let d = Desk::new();
    d.c.connected();
    d.leave();
    let before = desktop_call::test_drags();
    // A click that shakes a little.
    press_and_move(&d, (180., 14.), (182., 15.));
    testing::mock_elapsed_time(Duration::from_millis(16));
    assert_eq!(desktop_call::test_drags(), before);
    d.window()
        .window()
        .dispatch_event(WindowEvent::PointerReleased {
            position: slint::LogicalPosition::new(182., 15.),
            button: PointerEventButton::Left,
        });
    let mute = d.button("Mute");
    let (p, s) = (mute.absolute_position(), mute.size());
    let from = (p.x + s.width / 2., p.y + s.height / 2.);
    press_and_move(&d, from, (from.0 - 60., from.1));
    assert_eq!(desktop_call::test_drags(), before);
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
