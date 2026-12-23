//! The call window driven through the real window and engine, with the fake call driver: no
//! network and no audio device. Every `CallStore.command` goes through `CallCmd::parse` and the
//! engine, the fake records what the call was asked, and the tests send the events the live engine
//! would (lobby, connected, roster, end).

use super::*;
use crate::CallStore;
use crate::backend::CalCmd;
use crate::backend::call::{Absent, CallCmd, Event, FakeDriver, JoinTarget, MeetingPeople, Person};
use i_slint_backend_testing::AccessibleRole;
use store::UserRow;

mod keypad;

const THREAD: &str = "19:meeting_abc@thread.v2";

pub(super) fn cs(app: &AppWindow) -> CallStore<'_> {
    app.global::<CallStore>()
}

pub(super) struct CallHarness {
    pub(super) h: Harness,
    pub(super) fake: FakeDriver,
    /// Every `name argument` the window sent, in order.
    log: Log,
    /// While set, commands wait in `pending` instead of running (see `click_racing`).
    racing: Rc<std::cell::Cell<bool>>,
    pending: Rc<RefCell<Vec<Cmd>>>,
}

impl CallHarness {
    pub(super) fn new() -> Self {
        Self::on(Harness::new())
    }

    fn on(h: Harness) -> Self {
        let fake = FakeDriver::manual();
        h.engine.calls.set_driver(Arc::new(fake.clone()));
        crate::ui::call::wire(&h.app);
        let log = Log::default();
        let racing = Rc::new(std::cell::Cell::new(false));
        let pending: Rc<RefCell<Vec<Cmd>>> = Rc::default();
        let (l, run) = (log.clone(), h.runner());
        let (r, p) = (racing.clone(), pending.clone());
        cs(&h.app).on_command(move |name, arg| {
            l.borrow_mut()
                .push(format!("{name} {arg}").trim().to_owned());
            if let Some(c) = CallCmd::parse(&name, &arg) {
                if r.get() {
                    p.borrow_mut().push(Cmd::Call(c));
                } else {
                    run(Cmd::Call(c));
                }
            }
        });
        CallHarness {
            h,
            fake,
            log,
            racing,
            pending,
        }
    }

    /// A click whose commands run out of order, last to first: what the live app did before the
    /// call commands had their ordered lane (`backend/in_order.rs`, where the real dispatch path is
    /// tested), and what every other store's commands still risk. The window must not depend on
    /// the order of the commands one click sends.
    fn click_racing(&self, el: &ElementHandle) {
        self.racing.set(true);
        click(el);
        self.racing.set(false);
        let run = self.h.runner();
        let mut cmds = std::mem::take(&mut *self.pending.borrow_mut());
        cmds.reverse();
        for c in cmds {
            run(c);
        }
    }

    /// The meeting chat header's Join, as the window shows it for a meeting chat.
    pub(super) fn open_prejoin(&self) {
        self.h.app.set_current_id(THREAD.into());
        click(&self.button("Join meeting"));
        assert_eq!(self.phase(), "prejoin");
    }

    /// Pre-join, Join now, then the call connects.
    pub(super) fn connected(&self) {
        self.open_prejoin();
        click(&self.button("Join now"));
        self.fake.emit(Event::Connected);
        assert_eq!(self.phase(), "connected");
    }

    /// A call that lasted 95 s and was left: the call-ended screen, with the quality survey when
    /// the Settings choice asks. The ratings go to the returned file.
    fn long_call_ended(&self) -> std::path::PathBuf {
        let file = std::env::temp_dir().join(format!(
            "ironteams-call-feedback-{}-{:?}.jsonl",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_file(&file);
        self.h.engine.calls.set_feedback_file(file.clone());
        self.connected();
        self.h
            .engine
            .calls
            .backdate_connected(std::time::Duration::from_secs(95));
        click(&self.button("Leave"));
        assert_eq!(self.phase(), "ended");
        file
    }

    pub(super) fn phase(&self) -> String {
        cs(&self.h.app).get_phase().to_string()
    }

    fn all(&self, label: &str) -> Vec<ElementHandle> {
        ElementHandle::find_by_accessible_label(&self.h.app, label).collect()
    }

    pub(super) fn button(&self, label: &str) -> ElementHandle {
        self.all(label)
            .into_iter()
            .find(|e| e.accessible_role() == Some(AccessibleRole::Button))
            .unwrap_or_else(|| panic!("no button {label:?}"))
    }

    fn with_role(&self, label: &str, role: AccessibleRole) -> ElementHandle {
        self.all(label)
            .into_iter()
            .find(|e| e.accessible_role() == Some(role))
            .unwrap_or_else(|| panic!("no {role:?} {label:?}"))
    }

    fn row(&self, label: &str) -> ElementHandle {
        self.with_role(label, AccessibleRole::ListItem)
    }

    fn shows(&self, label: &str) -> bool {
        !self.all(label).is_empty()
    }

    pub(super) fn sent(&self) -> Vec<String> {
        self.log.borrow().clone()
    }
}

#[test]
fn the_prejoin_screen_shows_the_meeting_your_name_and_devices() {
    let c = CallHarness::new();
    c.open_prejoin();
    assert_eq!(c.sent(), [format!("join-chat {THREAD}")]);
    assert!(c.shows("Join as Me"));
    assert!(c.shows("Your camera is off"));

    // With the camera switched off (`IRONTEAMS_CAMERA=0`); on by default, see
    // `the_prejoin_camera_switch_works_when_the_build_has_video`.
    cs(&c.h.app).set_camera_available(false);
    let camera = c.button("Camera");
    assert_eq!(camera.accessible_enabled(), Some(false));
    assert_eq!(
        camera.accessible_description().unwrap(),
        "Video isn't available yet"
    );

    let mic = c
        .all("Microphone")
        .into_iter()
        .find(|e| e.accessible_role() == Some(AccessibleRole::Switch))
        .unwrap();
    assert_eq!(mic.accessible_checked(), Some(true));
    click(&mic);
    assert!(!cs(&c.h.app).get_prejoin_mic());
    assert!(c.shows("Mic off"));

    let pickers: Vec<_> = ElementHandle::find_by_accessible_label(&c.h.app, "Speaker")
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Combobox))
        .collect();
    assert_eq!(pickers.len(), 1);
    assert_eq!(pickers[0].accessible_value().unwrap(), "Built-in Speakers");
    click(&pickers[0]);
    let usb = c
        .all("USB Headset")
        .into_iter()
        .find(|e| e.accessible_role() == Some(AccessibleRole::ListItem))
        .unwrap();
    click(&usb);
    assert_eq!(cs(&c.h.app).get_speaker(), 1);
    assert!(
        c.all("USB Headset")
            .iter()
            .all(|e| e.accessible_role() != Some(AccessibleRole::ListItem)),
        "the list closes after a pick"
    );

    click(&c.button("Cancel"));
    assert_eq!(c.phase(), "");
    assert_eq!(
        c.sent()[1..],
        ["prejoin-mic off", "speaker 1", "cancel"].map(String::from)
    );
    assert!(c.fake.calls().is_empty(), "nothing joined");
}

#[test]
fn joining_goes_through_the_lobby_to_connected() {
    let c = CallHarness::new();
    c.open_prejoin();
    click(&c.button("Join now"));
    assert_eq!(c.fake.calls(), [format!("join chat:{THREAD} mic=on")]);
    assert_eq!(c.phase(), "connecting");
    assert!(c.shows("Connecting…"));

    c.fake.emit(Event::Lobby);
    assert_eq!(c.phase(), "lobby");
    assert!(c.shows("Someone in the meeting should let you in soon"));

    // Admission re-offers the media: connecting again, then in the meeting.
    c.fake.emit(Event::Connecting);
    c.fake.emit(Event::Connected);
    assert_eq!(c.phase(), "connected");
    assert!(!c.shows("Someone in the meeting should let you in soon"));
    assert!(c.shows("Call duration 00:00"));
    assert!(c.shows("You're the only one here"));
    assert!(
        !c.shows("Recording"),
        "hidden unless the call says it is recorded"
    );
    c.fake.emit(Event::Recording(true));
    assert!(c.shows("Recording"));

    c.fake.emit(Event::Reconnecting);
    assert!(c.shows("Reconnecting… Your connection was interrupted."));
    c.fake.emit(Event::Connected);
    assert!(!c.shows("Reconnecting… Your connection was interrupted."));
}

/// The meeting started `ago` ms before now, by the server's clock.
fn meeting_started(c: &CallHarness, ago: i64) {
    let started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
        - ago;
    c.h.engine
        .calls
        .set_meeting_start(move |chat| (chat == THREAD).then_some(started));
}

fn timer(c: &CallHarness) -> String {
    cs(&c.h.app).get_timer().to_string()
}

#[test]
fn a_meeting_joined_late_shows_the_time_since_it_started() {
    let c = CallHarness::new();
    meeting_started(&c, 21 * 60_000);
    c.connected();
    // The timer runs on the wall clock: a slow runner can cross a second between steps.
    let near_21 = |t: String| t == "21:00" || t == "21:01";
    assert!(near_21(timer(&c)), "the meeting's time, not ours");
    // Leaving and joining again does not restart it.
    click(&c.button("Leave"));
    let ours = timer(&c);
    assert!(
        ours.starts_with("00:0"),
        "the ended screen's call duration is ours, not the meeting's: {ours}"
    );
    click(&c.button("Rejoin"));
    click(&c.button("Join now"));
    c.fake.emit(Event::Connected);
    let t = timer(&c);
    assert!(near_21(t.clone()), "still the meeting's time: {t}");
}

#[test]
fn a_meeting_with_no_start_time_counts_from_our_join() {
    let c = CallHarness::new();
    c.h.engine.calls.set_meeting_start(|_| None);
    c.connected();
    assert_eq!(timer(&c), "00:00");
}

#[test]
fn a_start_time_after_our_join_is_not_believed() {
    let c = CallHarness::new();
    meeting_started(&c, -5 * 60_000);
    c.connected();
    assert_eq!(timer(&c), "00:00");
}

#[test]
fn joining_with_the_mic_off_joins_muted() {
    let c = CallHarness::new();
    c.open_prejoin();
    click(&c.with_role("Microphone", AccessibleRole::Switch));
    click(&c.button("Join now"));
    assert_eq!(c.fake.calls(), [format!("join chat:{THREAD} mic=off")]);
    assert!(cs(&c.h.app).get_muted());
    assert!(c.shows("Unmute"));
}

#[test]
fn mute_and_hand_call_the_engine() {
    let c = CallHarness::new();
    c.connected();
    click(&c.button("Mute"));
    assert!(cs(&c.h.app).get_muted());
    assert_eq!(c.button("Unmute").accessible_checked(), Some(true));
    click(&c.button("Unmute"));
    assert!(!cs(&c.h.app).get_muted());

    click(&c.button("Raise"));
    assert!(cs(&c.h.app).get_hand());
    assert_eq!(c.button("Lower").accessible_checked(), Some(true));
    click(&c.button("Lower"));
    assert!(!cs(&c.h.app).get_hand());

    // A hand lowered by an organizer comes back as an event.
    click(&c.button("Raise"));
    c.fake.emit(Event::Hand(false));
    assert!(c.shows("Raise"));

    assert_eq!(
        c.fake.calls()[1..],
        ["mute on", "mute off", "hand up", "hand down", "hand up"].map(String::from)
    );
}

#[test]
fn the_roster_lists_people_with_mute_and_hand_and_the_lobby() {
    let c = CallHarness::new();
    c.connected();
    let p = |name: &str, muted, hand, lobby, me, role: &str| Person {
        name: name.into(),
        muted,
        hand,
        lobby,
        me,
        role: role.into(),
        ..Default::default()
    };
    c.fake.emit(Event::Roster(vec![
        p("Guest", false, false, true, false, ""),
        p("Ada Lovelace", false, false, false, false, "organizer"),
        p("Me", false, false, false, true, "attendee"),
        p("Bo Ström", true, true, false, false, "attendee"),
    ]));
    click(&c.button("People"));
    assert_eq!(c.button("People").accessible_checked(), Some(true));
    assert!(c.shows("In this meeting (3)"));
    assert!(c.shows("Waiting in lobby (1)"));
    let mut rows: Vec<(f32, String, String)> = ["Ada Lovelace", "Me", "Bo Ström", "Guest"]
        .into_iter()
        .map(|n| {
            let e = c.row(n);
            let d = e.accessible_description().unwrap().to_string();
            (e.absolute_position().y, label(&e), d)
        })
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    let rows: Vec<(String, String)> = rows.into_iter().map(|(_, n, d)| (n, d)).collect();
    assert_eq!(
        rows,
        [
            ("Ada Lovelace", "Unmuted, organizer"),
            ("Me", "Unmuted, attendee"),
            ("Bo Ström", "Muted, hand raised, attendee"),
            ("Guest", "In lobby"),
        ]
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
    );
    assert!(c.shows("Me (You)"));

    // Our own row follows our controls.
    click(&c.button("Mute"));
    assert_eq!(
        c.row("Me").accessible_description().unwrap(),
        "Muted, attendee"
    );

    click(&c.button("Close People"));
    assert_eq!(cs(&c.h.app).get_panel(), "");
}

#[test]
fn share_asks_the_engine_and_follows_what_it_reports() {
    let c = CallHarness::new();
    c.connected();
    assert_eq!(c.button("Share").accessible_enabled(), Some(false));
    c.fake.emit(Event::Share {
        available: true,
        sharing: false,
    });
    click(&c.button("Share"));
    // The Share picker opens first (Screen or Window); the desktop's own dialog comes after.
    assert_eq!(cs(&c.h.app).get_menu(), "share-picker");
    // Where the picker lists screens and windows itself (Windows), those rows replace Screen and
    // Window: see the test below. Here the rows of the other systems.
    cs(&c.h.app).set_share_lists(false);
    assert!(c.shows("Optimize for motion and video"));
    assert_eq!(
        c.shows("Include computer sound"),
        calling::audio::COMPUTER_SOUND_SUPPORTED
    );
    click(&c.button("Screen"));
    assert_eq!(cs(&c.h.app).get_menu(), "", "choosing closes the picker");
    // The button turns only when the engine says it shares.
    c.fake.emit(Event::Share {
        available: true,
        sharing: true,
    });
    assert_eq!(c.button("Stop sharing").accessible_checked(), Some(true));
    click(&c.button("Stop sharing"));
    assert_eq!(
        c.fake.calls()[1..],
        ["share on screen", "share off"].map(String::from)
    );
}

/// "Include computer sound" sits in the sharing options while we share (where it can be captured);
/// the model keeps it and the window shows it checked. Turned off again at the end: the switch it drives is
/// process-wide.
#[test]
fn include_computer_sound_is_a_switch_of_the_sharing_options() {
    let c = CallHarness::new();
    c.connected();
    c.fake.emit(Event::Share {
        available: true,
        sharing: true,
    });
    click(&c.button("Sharing options"));
    // Where the computer sound cannot be captured (not Linux yet) the row is absent, not greyed.
    if !calling::audio::COMPUTER_SOUND_SUPPORTED {
        assert!(!c.shows("Include computer sound"));
        return;
    }
    let item = || c.button("Include computer sound");
    assert_eq!(item().accessible_checked(), Some(false));
    click(&item());
    assert!(
        c.sent().iter().any(|s| s == "computer-sound on"),
        "{:?}",
        c.sent()
    );
    assert_eq!(item().accessible_checked(), Some(true));
    assert!(cs(&c.h.app).get_computer_sound());
    click(&item());
    assert_eq!(item().accessible_checked(), Some(false));
}

#[test]
fn the_share_picker_sends_the_window_and_the_motion_choice_and_remembers_it() {
    let c = CallHarness::new();
    c.connected();
    c.fake.emit(Event::Share {
        available: true,
        sharing: false,
    });
    click(&c.button("Share"));
    cs(&c.h.app).set_share_lists(false);
    assert!(!cs(&c.h.app).get_share_motion());
    click(&c.button("Optimize for motion and video"));
    assert!(cs(&c.h.app).get_share_motion());
    assert_eq!(
        cs(&c.h.app).get_menu(),
        "share-picker",
        "a switch keeps it open"
    );
    // macOS offers no Window (the next test); this one is about what Window sends.
    cs(&c.h.app).set_share_no_window(false);
    click(&c.button("Window"));
    assert_eq!(c.fake.calls().last().unwrap(), "share on window motion");
    // The chord starts with the remembered motion choice and no source chosen.
    call_chord(&c, &[Key::Control, Key::Shift], "e");
    assert_eq!(c.fake.calls().last().unwrap(), "share on any motion");
}

/// macOS cannot share one window (it shares the whole screen whatever was chosen): the Share picker
/// offers Screen only there, and never a Window that would share more than it says.
#[test]
fn the_share_picker_offers_no_window_where_the_system_cannot_share_one() {
    let c = CallHarness::new();
    c.connected();
    c.fake.emit(Event::Share {
        available: true,
        sharing: false,
    });
    click(&c.button("Share"));
    let s = cs(&c.h.app);
    s.set_share_lists(false);
    s.set_share_no_window(false);
    assert!(c.shows("Window"));
    s.set_share_no_window(true);
    assert!(!c.shows("Window"), "no Window choice");
    assert!(c.shows("Screen"));
    click(&c.button("Screen"));
    assert_eq!(c.fake.calls().last().unwrap(), "share on screen");
}

/// Windows without its own share picker: the picker lists every screen and window with a
/// picture itself, and a picture shares exactly that one, with the motion choice. With nothing
/// found, Screen shares the main screen.
#[test]
fn the_share_picker_lists_screens_and_windows_and_shares_the_one_chosen() {
    let c = CallHarness::new();
    c.connected();
    c.fake.emit(Event::Share {
        available: true,
        sharing: false,
    });
    let s = cs(&c.h.app);
    // What the system found, as the list's thread hands it over (on Windows the real one may
    // also come; this is set after it).
    let found = || {
        s.set_share_lists(true);
        s.set_share_listing(false);
        s.set_share_screens(slint::ModelRc::new(slint::VecModel::from(vec![
            crate::ShareScreenRow {
                id: "11".into(),
                number: 1,
                main: true,
                picture: slint::Image::default(),
                has_picture: false,
            },
            crate::ShareScreenRow {
                id: "12".into(),
                number: 2,
                main: false,
                picture: slint::Image::default(),
                has_picture: false,
            },
        ])));
        s.set_share_windows(slint::ModelRc::new(slint::VecModel::from(vec![
            crate::ShareWindowRow {
                id: "77".into(),
                title: "Budget.xlsx - Excel".into(),
                app: "EXCEL".into(),
                picture: slint::Image::default(),
                has_picture: false,
            },
        ])));
    };
    click(&c.button("Share"));
    assert_eq!(s.get_menu(), "share-picker");
    found();
    assert!(!c.shows("Window"), "no plain rows");
    assert!(!c.shows("Screen"), "no plain rows");
    assert!(c.shows("Main screen"));
    assert!(c.shows("Windows"));
    click(&c.button("Screen 2"));
    assert_eq!(c.fake.calls().last().unwrap(), "share on screen:12");
    assert_eq!(s.get_menu(), "", "choosing closes the picker");
    click(&c.button("Share"));
    found();
    click(&c.button("Optimize for motion and video"));
    click(&c.button("Budget.xlsx - Excel"));
    assert_eq!(c.fake.calls().last().unwrap(), "share on window:77 motion");
    // Still reading: a line says so. Nothing found: Screen shares the main screen.
    click(&c.button("Share"));
    s.set_share_lists(true);
    s.set_share_listing(true);
    s.set_share_screens(slint::ModelRc::default());
    s.set_share_windows(slint::ModelRc::default());
    assert!(c.shows("Finding screens and windows…"));
    assert!(!c.shows("Screen"));
    s.set_share_listing(false);
    click(&c.button("Screen"));
    assert_eq!(c.fake.calls().last().unwrap(), "share on screen motion");
}

#[test]
fn camera_asks_the_engine_and_follows_what_it_reports() {
    let c = CallHarness::new();
    c.connected();
    assert_eq!(c.button("Camera").accessible_enabled(), Some(false));
    c.fake.emit(Event::Camera {
        available: true,
        on: false,
    });
    click(&c.button("Camera"));
    // The portal may still refuse; the button turns only when the engine says it is on.
    assert_eq!(c.button("Camera").accessible_checked(), Some(false));
    c.fake.emit(Event::Camera {
        available: true,
        on: true,
    });
    assert_eq!(c.button("Camera").accessible_checked(), Some(true));
    click(&c.button("Camera"));
    assert_eq!(
        c.fake.calls()[1..],
        ["camera on", "camera off"].map(String::from)
    );
}

#[test]
fn the_prejoin_camera_switch_works_when_the_build_has_video() {
    let c = CallHarness::new();
    c.open_prejoin();
    cs(&c.h.app).set_camera_available(true);
    let camera = c.button("Camera");
    assert_eq!(camera.accessible_enabled(), Some(true));
    click(&camera);
    assert!(c.shows("Your camera turns on when you join"));
    assert!(c.sent().contains(&"prejoin-camera on".to_owned()));
}

#[test]
fn unavailable_controls_are_shown_disabled_and_say_why() {
    let c = CallHarness::new();
    c.connected();
    for (label, why) in [
        // A meeting can't switch its video lines yet (live 2026-11-20: the update was refused
        // and the meeting ended), so it says so rather than "in this call".
        ("Camera", "Video isn't available in meetings yet"),
        ("Share", "Sharing isn't available in meetings yet"),
    ] {
        let b = c.button(label);
        assert_eq!(b.accessible_enabled(), Some(false), "{label}");
        assert_eq!(b.accessible_description().unwrap(), why);
        click(&b);
    }
    // No meeting chat known for a code join: Chat says so. Here the chat is known.
    assert_eq!(c.button("Chat").accessible_enabled(), Some(true));
    assert_eq!(c.sent().len(), 2, "only join-chat and join-now were sent");
    assert_eq!(c.fake.calls().len(), 1);
}

/// The live reactions the React menu offers, as their buttons are labelled.
const REACTION_BUTTONS: [&str; 5] = [
    "Like reaction",
    "Heart reaction",
    "Laugh reaction",
    "Surprised reaction",
    "Applause reaction",
];

fn reactions_sent(c: &CallHarness) -> Vec<String> {
    c.fake
        .calls()
        .into_iter()
        .filter(|l| l.starts_with("react "))
        .collect()
}

#[test]
fn react_opens_its_menu_and_a_pick_sends_it_closes_the_menu_and_floats_it() {
    let c = CallHarness::new();
    c.connected();
    assert!(!c.shows("Heart reaction"), "the menu starts closed");
    let react = c.button("React");
    assert_eq!(react.accessible_enabled(), Some(true));
    click(&react);
    assert_eq!(cs(&c.h.app).get_menu(), "react");
    for label in REACTION_BUTTONS {
        assert!(c.shows(label), "{label}");
    }
    click(&c.button("Heart reaction"));
    assert_eq!(cs(&c.h.app).get_menu(), "", "a pick closes the menu");
    assert!(
        c.sent().iter().any(|s| s == "react heart"),
        "{:?}",
        c.sent()
    );
    assert_eq!(reactions_sent(&c), ["react heart"]);
    assert!(c.shows("You reacted Heart"), "ours floats at once");

    // One a second: a second pick right away is not sent.
    click(&c.button("React"));
    click(&c.button("Like reaction"));
    assert_eq!(reactions_sent(&c), ["react heart"], "throttled");
    c.h.engine
        .calls
        .backdate_reactions(std::time::Duration::from_secs(1));
    click(&c.button("React"));
    click(&c.button("Like reaction"));
    assert_eq!(reactions_sent(&c), ["react heart", "react like"]);
}

#[test]
fn react_waits_until_the_call_is_connected() {
    let c = CallHarness::new();
    c.open_prejoin();
    click(&c.button("Join now"));
    c.fake.emit(Event::Lobby);
    let react = c.button("React");
    assert_eq!(react.accessible_enabled(), Some(false));
    assert_eq!(
        react.accessible_description().unwrap(),
        "Reactions work once you're in the meeting"
    );
    click(&react);
    assert_eq!(cs(&c.h.app).get_menu(), "");
}

fn ada_in_the_call(c: &CallHarness) {
    let p = |mri: &str, name: &str, me| Person {
        mri: mri.into(),
        name: name.into(),
        me,
        ..Default::default()
    };
    c.fake.emit(Event::Roster(vec![
        p("8:orgid:me", "Me", true),
        p("8:orgid:ada", "Ada Lovelace", false),
    ]));
}

/// Where a floating reaction is now (its top edge).
fn float_y(c: &CallHarness, label: &str) -> f32 {
    c.with_role(label, AccessibleRole::Text)
        .absolute_position()
        .y
}

#[test]
fn an_incoming_reaction_rises_with_the_name_and_goes_once_it_expires() {
    use slint::Model;
    let c = CallHarness::new();
    c.connected();
    ada_in_the_call(&c);
    c.fake.emit(Event::Reaction {
        mri: "8:orgid:ada".into(),
        name: "applause",
    });
    let float = "Ada Lovelace reacted Applause";
    let badge = "Ada Lovelace's reaction: Applause";
    assert!(c.shows(float));
    assert!(c.shows(badge), "on her tile");
    click(&c.button("People"));
    assert!(c.all(badge).len() >= 2, "on her tile and her People row");
    assert_eq!(cs(&c.h.app).get_reactions().row_count(), 1);

    let start = float_y(&c, float);
    testing::mock_elapsed_time(std::time::Duration::from_millis(1000));
    assert!(float_y(&c, float) < start - 20., "it rises");
    // 2.5 s in, the window no longer shows it...
    testing::mock_elapsed_time(std::time::Duration::from_millis(1600));
    assert!(!c.shows(float), "faded out and gone");
    // ...and the call drops it, with the badges.
    c.h.engine
        .calls
        .backdate_reactions(std::time::Duration::from_secs(3));
    assert_eq!(cs(&c.h.app).get_reactions().row_count(), 0);
    assert!(!c.shows(badge));
}

#[test]
fn with_reduced_motion_a_reaction_stands_still_for_two_seconds() {
    let c = CallHarness::new();
    c.h.app.global::<crate::Theme>().set_reduced_motion(true);
    c.connected();
    ada_in_the_call(&c);
    c.fake.emit(Event::Reaction {
        mri: "8:orgid:ada".into(),
        name: "laugh",
    });
    let float = "Ada Lovelace reacted Laugh";
    let start = float_y(&c, float);
    testing::mock_elapsed_time(std::time::Duration::from_millis(1500));
    assert_eq!(float_y(&c, float), start, "it does not move");
    testing::mock_elapsed_time(std::time::Duration::from_millis(600));
    assert!(!c.shows(float), "gone after 2 s");
}

#[test]
fn our_own_reaction_echoed_back_floats_once() {
    let c = CallHarness::new();
    c.connected();
    ada_in_the_call(&c);
    click(&c.button("React"));
    click(&c.button("Surprised reaction"));
    c.fake.emit(Event::Reaction {
        mri: "8:orgid:me".into(),
        name: "surprised",
    });
    assert_eq!(c.all("You reacted Surprised").len(), 1);
    assert!(c.shows("Me's reaction: Surprised"), "on our tile");
}

/// Someone presents and their picture arrives: the call is on the content stage.
fn someone_presents(c: &CallHarness) {
    c.connected();
    c.fake.emit(Event::Roster(vec![
        Person {
            name: "Ada Lovelace".into(),
            ..Default::default()
        },
        Person {
            name: "Me".into(),
            me: true,
            ..Default::default()
        },
    ]));
    c.fake.emit(Event::Presenter("Ada Lovelace".into()));
    cs(&c.h.app).set_has_content(true);
}

#[test]
fn a_received_share_zooms_with_the_buttons_and_fits_again() {
    let c = CallHarness::new();
    someone_presents(&c);
    let percent = || c.button("Fit to window").accessible_description();
    assert_eq!(percent().as_deref(), Some("100%"));
    assert_eq!(c.button("Zoom out").accessible_enabled(), Some(false));
    assert_eq!(c.button("Fit to window").accessible_enabled(), Some(false));
    click(&c.button("Zoom in"));
    assert_eq!(percent().as_deref(), Some("125%"));
    click(&c.button("Zoom in"));
    assert_eq!(percent().as_deref(), Some("156%"));
    assert_eq!(c.button("Zoom out").accessible_enabled(), Some(true));
    click(&c.button("Zoom out"));
    assert_eq!(percent().as_deref(), Some("125%"));
    click(&c.button("Fit to window"));
    assert_eq!(percent().as_deref(), Some("100%"));
    assert_eq!(c.button("Fit to window").accessible_enabled(), Some(false));
}

#[test]
fn ctrl_wheel_zooms_a_received_share_and_the_plain_wheel_does_not() {
    let c = CallHarness::new();
    someone_presents(&c);
    let tools = rect(&c.button("Zoom in"));
    // Over the picture, a good way under the tools.
    let at = LogicalPosition::new(tools.0 - 200., tools.1 + 150.);
    let wheel = |dy: f32| {
        c.h.app
            .window()
            .dispatch_event(WindowEvent::PointerMoved { position: at });
        c.h.app
            .window()
            .dispatch_event(WindowEvent::PointerScrolled {
                position: at,
                delta_x: 0.,
                delta_y: dy,
            });
    };
    let percent = || c.button("Fit to window").accessible_description();
    wheel(120.);
    assert_eq!(
        percent().as_deref(),
        Some("100%"),
        "a plain wheel is not a zoom"
    );
    key(&c.h.app, Key::Control, true);
    wheel(120.);
    key(&c.h.app, Key::Control, false);
    assert_ne!(percent().as_deref(), Some("100%"), "Ctrl+wheel zooms in");
}

#[test]
fn a_received_share_pops_out_into_its_own_window_and_closes_with_the_share() {
    let c = CallHarness::new();
    someone_presents(&c);
    assert!(!crate::ui::share_window::is_open());
    click(&c.button("Pop out"));
    assert!(crate::ui::share_window::is_open());
    cs(&c.h.app).set_has_content(false);
    c.fake.emit(Event::Presenter(String::new()));
    assert!(!crate::ui::share_window::is_open(), "the share ended");
}

/// The main window minimized during a meeting: no camera is asked for and no line is drawn.
/// Restored, the tiles' cameras and every line come back.
#[test]
fn a_minimized_meeting_asks_for_no_camera_and_draws_no_line() {
    use crate::window_watch::{Mode, set_test_mode};
    let c = CallHarness::new();
    c.connected();
    c.fake.emit(Event::Roster(vec![
        Person {
            mri: "8:orgid:ada".into(),
            name: "Ada Lovelace".into(),
            ..Default::default()
        },
        Person {
            mri: "8:orgid:me".into(),
            name: "Me".into(),
            me: true,
            ..Default::default()
        },
    ]));
    let look = || {
        crate::ui::call::watch(&c.h.app);
        crate::ui::call::watch(&c.h.app);
    };
    look();
    let tiles = c
        .sent()
        .into_iter()
        .rfind(|s| s.starts_with("video-view"))
        .expect("the tiles' cameras asked for");
    assert!(tiles.contains("8:orgid:ada"), "{tiles}");
    assert!(
        !c.sent().iter().any(|s| s.starts_with("video-seen")),
        "a call starts with every line seen"
    );

    set_test_mode(Some(Mode::Minimized));
    let from = c.sent().len();
    look();
    assert_eq!(c.sent()[from..], ["video-seen", "video-view"]);

    set_test_mode(Some(Mode::Visible));
    let from = c.sent().len();
    look();
    assert_eq!(
        c.sent()[from..],
        ["video-seen remote content".to_owned(), tiles]
    );
    set_test_mode(None);
}

/// A share popped out into its own window is still seen while the main window is minimized.
#[test]
fn a_popped_out_share_is_seen_while_the_main_window_is_minimized() {
    use crate::window_watch::{Mode, set_test_mode};
    let c = CallHarness::new();
    someone_presents(&c);
    click(&c.button("Pop out"));
    assert!(crate::ui::share_window::is_open());
    set_test_mode(Some(Mode::Minimized));
    let from = c.sent().len();
    crate::ui::call::watch(&c.h.app);
    let seen: Vec<_> = c.sent()[from..]
        .iter()
        .filter(|s| s.starts_with("video-seen"))
        .cloned()
        .collect();
    assert_eq!(seen, ["video-seen content"]);
    set_test_mode(None);
}

#[test]
fn while_we_control_a_received_share_it_stays_fitted_with_no_zoom_tools() {
    let c = CallHarness::new();
    someone_presents(&c);
    click(&c.button("Zoom in"));
    assert_eq!(
        c.button("Fit to window")
            .accessible_description()
            .as_deref(),
        Some("125%")
    );
    c.fake.emit(Event::Control {
        mode: "controlling",
        name: "Ada Lovelace".into(),
    });
    assert!(
        !c.shows("Zoom in"),
        "the pointer and wheel go to the presenter"
    );
}

#[test]
fn a_narrow_window_reacts_from_the_more_panel() {
    use super::responsive::{WIDTHS, assert_fits, resize};
    let width = WIDTHS[WIDTHS.len() - 1];
    let c = CallHarness::new();
    resize(&c.h.app, width);
    c.connected();
    click(&c.button("More"));
    click(&c.button("React"));
    assert_eq!(cs(&c.h.app).get_menu(), "react");
    assert_fits(&c.h.app, width, "the React menu");
    click(&c.button("Applause reaction"));
    assert_eq!(reactions_sent(&c), ["react applause"]);
}

#[test]
fn a_share_takes_the_stage_and_names_who_presents() {
    let c = CallHarness::new();
    c.connected();
    click(&c.button("View"));
    let focus = || {
        ElementHandle::find_by_accessible_label(&c.h.app, "Focus on content")
            .next()
            .expect("the View menu lists Focus on content")
    };
    assert_eq!(focus().accessible_enabled(), Some(false));
    assert_eq!(
        focus().accessible_description().unwrap(),
        "Nobody is sharing"
    );

    c.fake.emit(Event::Presenter("Ada Lovelace".into()));
    assert_eq!(
        cs(&c.h.app).get_view_mode(),
        "content",
        "a share takes the stage"
    );
    assert!(c.shows("Ada Lovelace is presenting"));

    c.fake.emit(Event::Presenter(String::new()));
    assert_eq!(cs(&c.h.app).get_view_mode(), "gallery", "and gives it back");
}

#[test]
fn while_we_present_the_call_says_so_and_never_waits_for_a_shared_screen() {
    use super::responsive::{WIDTHS, assert_fits, resize};
    for width in WIDTHS {
        let c = CallHarness::new();
        resize(&c.h.app, width);
        c.connected();
        c.fake.emit(Event::Roster(vec![
            Person {
                name: "Ada Lovelace".into(),
                ..Default::default()
            },
            Person {
                name: "Me".into(),
                me: true,
                ..Default::default()
            },
        ]));
        // The roster names the other side as the presenter (as it did for our own share)...
        c.fake.emit(Event::Presenter("Ada Lovelace".into()));
        assert_eq!(cs(&c.h.app).get_view_mode(), "content");
        // ...then our share starts: no stage waiting for a picture, no one named presenter.
        c.fake.emit(Event::Share {
            available: true,
            sharing: true,
        });
        assert!(!c.shows("Waiting for the shared screen…"), "{width}px");
        assert!(!c.shows("Ada Lovelace is presenting"), "{width}px");
        assert!(c.shows("You're sharing your screen"), "{width}px");
        assert_eq!(
            cs(&c.h.app).get_view_mode(),
            "gallery",
            "people stay in view"
        );
        // A late roster update that still names them changes nothing.
        c.fake.emit(Event::Presenter("Ada Lovelace".into()));
        assert!(!c.shows("Waiting for the shared screen…"), "{width}px");
        assert_eq!(cs(&c.h.app).get_view_mode(), "gallery");
        assert_fits(&c.h.app, width, "the presenting call");
        // The banner stops the share like the toolbar does.
        click(&c.button("Stop presenting"));
        assert_eq!(c.sent().last().map(String::as_str), Some("share"));
    }
}

#[test]
fn the_mic_menu_lists_the_devices_by_name_and_switches_them_in_the_call() {
    let c = CallHarness::new();
    c.connected();
    click(&c.button("Audio devices"));
    assert_eq!(cs(&c.h.app).get_menu(), "devices");
    let radio = |label: &str| c.with_role(label, AccessibleRole::RadioButton);
    for label in [
        "Speaker",
        "Microphone",
        "Noise suppression",
        "More audio settings",
    ] {
        assert!(c.shows(label), "{label}");
    }
    c.with_role("Speaker volume", AccessibleRole::Slider);
    c.with_role("Microphone level", AccessibleRole::ProgressIndicator);
    assert_eq!(
        radio("Built-in Microphone").accessible_checked(),
        Some(true)
    );
    assert_eq!(
        radio("USB Headset Microphone").accessible_checked(),
        Some(false)
    );

    click(&radio("USB Headset Microphone"));
    assert_eq!(
        c.fake.calls().last().unwrap(),
        "devices mic-usb spk-builtin"
    );
    assert_eq!(
        radio("USB Headset Microphone").accessible_checked(),
        Some(true)
    );
    assert_eq!(
        radio("Built-in Microphone").accessible_checked(),
        Some(false)
    );

    // The speaker is chosen in the same menu, and the call's devices follow at once.
    click(&radio("USB Headset"));
    assert_eq!(c.fake.calls().last().unwrap(), "devices mic-usb spk-usb");
    assert_eq!(radio("USB Headset").accessible_checked(), Some(true));

    click(&c.button("More"));
    assert_eq!(cs(&c.h.app).get_panel(), "more");
    assert!(c.shows("Device settings"));
}

#[test]
fn the_mic_menu_stays_clear_of_the_more_panel_and_inside_the_window() {
    let c = CallHarness::new();
    c.connected();
    click(&c.button("More"));
    click(&c.button("Audio devices"));
    let menu = c.with_role("Audio settings", AccessibleRole::List);
    let (pos, size) = (menu.absolute_position(), menu.size());
    // The harness window is 1200x800.
    assert!(pos.x >= 0.0 && pos.y >= 0.0, "{pos:?}");
    assert!(
        pos.x + size.width <= 1200.0 - 320.0 + 0.5,
        "left of the More panel: {pos:?} {size:?}"
    );
    assert!(pos.y + size.height <= 800.0, "{pos:?} {size:?}");
}

#[test]
fn the_noise_switch_applies_to_the_running_call() {
    let c = CallHarness::new();
    c.connected();
    click(&c.button("Audio devices"));
    let calls = c.fake.calls().len();
    click(&c.with_role("Noise suppression", AccessibleRole::Switch));
    assert!(
        c.sent().iter().any(|s| s == "audio-refresh"),
        "{:?}",
        c.sent()
    );
    assert_eq!(
        &c.fake.calls()[calls..],
        ["devices mic-builtin spk-builtin"],
        "the devices open again and read the new setting"
    );
}

#[test]
fn the_mic_menu_listens_to_the_microphone_only_while_it_is_open() {
    use crate::ui::call::{MeterPoll, set_meter_source, watch};
    fn quarter(_mic: Option<&str>) -> Option<MeterPoll> {
        Some(Box::new(|| Some(0.25)))
    }
    set_meter_source(quarter);
    let c = CallHarness::new();
    c.connected();
    watch(&c.h.app);
    assert_eq!(cs(&c.h.app).get_mic_level(), 0.0, "the menu is closed");

    click(&c.button("Audio devices"));
    // The meter opens the microphone on a worker thread: its first reading comes a moment later.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        watch(&c.h.app);
        if cs(&c.h.app).get_mic_level() != 0.0 {
            break;
        }
        assert!(std::time::Instant::now() < until, "no reading in 5 s");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // Square-rooted, so quiet speech still lights bars.
    assert!((cs(&c.h.app).get_mic_level() - 0.5).abs() < 1e-4);

    click(&c.button("Audio devices"));
    assert_eq!(cs(&c.h.app).get_menu(), "");
    watch(&c.h.app);
    assert_eq!(
        cs(&c.h.app).get_mic_level(),
        0.0,
        "the microphone is let go"
    );
}

#[test]
fn leave_shows_the_call_ended_screen_and_close_dismisses_it() {
    let c = CallHarness::new();
    c.connected();
    click(&c.button("Leave"));
    assert_eq!(c.fake.calls().last().unwrap(), "leave");
    assert_eq!(c.phase(), "ended");
    assert!(c.shows("You left the meeting."));
    // The driver's own end report after we left changes nothing.
    c.fake.emit(Event::Ended("The meeting ended.".into()));
    assert!(c.shows("You left the meeting."));

    click(&c.button("Rejoin"));
    assert_eq!(c.phase(), "prejoin");
    click(&c.button("Join now"));
    c.fake.emit(Event::Ended("The meeting ended.".into()));
    assert!(c.shows("The meeting ended."));
    click(&c.button("Close"));
    assert_eq!(c.phase(), "");
}

#[test]
fn join_with_an_id_opens_the_prejoin_for_that_meeting() {
    let c = CallHarness::new();
    c.h.runner()(Cmd::Calendar(CalCmd::JoinId {
        id: "123 456 789".into(),
        passcode: " pw ".into(),
    }));
    assert_eq!(c.phase(), "prejoin");
    assert_eq!(cs(&c.h.app).get_title(), "Meeting 123456789");
    click(&c.button("Join now"));
    assert_eq!(c.fake.calls(), ["join code mic=on"]);
    // No chat is known for a code: the Chat button says why.
    c.fake.emit(Event::Connected);
    let chat = c.button("Chat");
    assert_eq!(chat.accessible_enabled(), Some(false));
    assert_eq!(
        chat.accessible_description().unwrap(),
        "This meeting's chat isn't available here"
    );
}

#[test]
fn chat_opens_the_meeting_chat_beside_the_stage_without_leaving_the_call() {
    let c = CallHarness::new();
    c.connected();
    let opened = Log::default();
    let o = opened.clone();
    c.h.app
        .on_select_chat(move |id| o.borrow_mut().push(id.to_string()));
    click(&c.button("Chat"));
    assert!(!cs(&c.h.app).get_minimized(), "the call stays full size");
    assert_eq!(cs(&c.h.app).get_panel(), "chat");
    assert!(opened.borrow().is_empty(), "the main view does not move");
    click(&c.button("Chat"));
    assert_eq!(cs(&c.h.app).get_panel(), "");
}

#[test]
fn the_rail_leaves_the_call_view_and_keeps_the_call_in_its_bar() {
    let c = CallHarness::new();
    c.connected();
    let mut rail: Vec<ElementHandle> =
        ElementHandle::find_by_element_id(&c.h.app, "AppRail::ri").collect();
    rail.sort_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
    // Chat is already the view under the call: clicking it still shows the chats.
    rail[1].mock_single_click(PointerEventButton::Left);
    assert!(cs(&c.h.app).get_minimized());
    assert_eq!(c.h.app.get_view(), "chat");
    click(&c.button("Back to call"));
    rail[0].mock_single_click(PointerEventButton::Left);
    assert!(cs(&c.h.app).get_minimized());
    assert_eq!(c.h.app.get_view(), "activity");
    assert_eq!(c.phase(), "connected", "the call keeps running");
}

#[test]
fn the_floating_call_shows_the_speaker_or_more_people() {
    use slint::Model;
    let c = CallHarness::new();
    c.connected();
    let p = |name: &str, me, spoke| Person {
        name: name.into(),
        me,
        spoke,
        speaking: spoke == 2,
        ..Default::default()
    };
    c.fake.emit(Event::Roster(vec![
        p("Ada Lovelace", false, 1),
        p("Me", true, 0),
        p("Bo Ström", false, 2),
    ]));
    cs(&c.h.app).set_minimized(true);
    let mini = cs(&c.h.app).get_mini_people();
    let names: Vec<String> = mini.iter().map(|p| p.name.to_string()).collect();
    assert_eq!(
        names,
        ["Bo Ström", "Ada Lovelace"],
        "latest speaker first, without us"
    );
    assert!(mini.row_data(0).unwrap().speaking);
    assert_eq!(cs(&c.h.app).get_mini_layout(), "speaker");
    click(&c.button("Show more people"));
    assert_eq!(cs(&c.h.app).get_mini_layout(), "gallery");
    click(&c.button("Show the speaker"));
    assert_eq!(cs(&c.h.app).get_mini_layout(), "speaker");
}

/// A roster of three, Bo Ström the latest to speak.
fn view_roster(c: &CallHarness) {
    let p = |name: &str, me, spoke| Person {
        name: name.into(),
        me,
        spoke,
        speaking: spoke == 2,
        ..Default::default()
    };
    c.fake.emit(Event::Roster(vec![
        p("Ada Lovelace", false, 1),
        p("Me", true, 0),
        p("Bo Ström", false, 2),
    ]));
}

fn view_item(c: &CallHarness, label: &str) -> ElementHandle {
    c.with_role(label, AccessibleRole::ListItem)
}

#[test]
fn the_view_menu_switches_between_gallery_and_speaker() {
    let c = CallHarness::new();
    c.connected();
    view_roster(&c);
    assert_eq!(cs(&c.h.app).get_view_mode(), "gallery");
    let view = c.button("View");
    assert_eq!(view.accessible_enabled(), Some(true));

    click(&view);
    assert_eq!(cs(&c.h.app).get_menu(), "view");
    assert_eq!(
        view_item(&c, "Gallery").accessible_item_selected(),
        Some(true)
    );
    assert_eq!(
        view_item(&c, "Speaker").accessible_item_selected(),
        Some(false)
    );
    click(&view_item(&c, "Speaker"));
    assert_eq!(cs(&c.h.app).get_view_mode(), "speaker");
    assert_eq!(cs(&c.h.app).get_menu(), "", "picking closes the menu");

    click(&c.button("View"));
    assert_eq!(
        view_item(&c, "Speaker").accessible_item_selected(),
        Some(true)
    );
    click(&view_item(&c, "Gallery"));
    assert_eq!(cs(&c.h.app).get_view_mode(), "gallery");
}

#[test]
fn focus_on_content_is_disabled_and_says_nobody_is_sharing() {
    let c = CallHarness::new();
    c.connected();
    click(&c.button("View"));
    let focus = view_item(&c, "Focus on content");
    assert_eq!(focus.accessible_enabled(), Some(false));
    assert_eq!(focus.accessible_description().unwrap(), "Nobody is sharing");
    click(&focus);
    assert_eq!(cs(&c.h.app).get_view_mode(), "gallery");
}

#[test]
fn the_speaker_view_shows_the_latest_speaker_large_and_the_others_below() {
    let c = CallHarness::new();
    c.connected();
    view_roster(&c);
    assert!(
        !c.shows("Active speaker: Bo Ström"),
        "the gallery has no large tile"
    );
    cs(&c.h.app).set_view_mode("speaker".into());
    let big = c.with_role("Active speaker: Bo Ström", AccessibleRole::Text);
    let big_bottom = big.absolute_position().y + big.size().height;
    for other in ["Ada Lovelace", "Me (You)"] {
        let y = c.all(other)[0].absolute_position().y;
        assert!(
            y >= big_bottom,
            "{other} is in the strip below the large tile"
        );
    }
    assert_eq!(c.all("Bo Ström").len(), 1, "the speaker is not shown twice");

    // Somebody else speaks: the large tile follows.
    c.fake.emit(Event::Roster(vec![
        Person {
            name: "Ada Lovelace".into(),
            spoke: 3,
            ..Default::default()
        },
        Person {
            name: "Bo Ström".into(),
            spoke: 2,
            ..Default::default()
        },
    ]));
    assert!(c.shows("Active speaker: Ada Lovelace"));
    assert!(!c.shows("Active speaker: Bo Ström"));
}

/// The gallery with fifteen people: four columns of 16:9 tiles, and the last row (three tiles)
/// centred under the others, as in Teams.
#[test]
fn the_gallery_keeps_tiles_16_by_9_and_centres_the_last_row() {
    let c = CallHarness::new();
    c.connected();
    let names: Vec<String> = (1..=15).map(|n| format!("Person {n:02}")).collect();
    c.fake.emit(Event::Roster(
        names
            .iter()
            .map(|n| Person {
                name: n.clone(),
                mri: format!("8:orgid:example-{}", n.replace(' ', "-")),
                ..Default::default()
            })
            .collect(),
    ));
    // Each tile's name sits at the same place inside it, so its position stands for the tile's.
    let mut at: Vec<(f32, f32)> = names
        .iter()
        .map(|n| {
            let p = c.with_role(n, AccessibleRole::Text).absolute_position();
            (p.x, p.y)
        })
        .collect();
    at.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.total_cmp(&b.0)));
    let rows: Vec<&[(f32, f32)]> = at.chunk_by(|a, b| (a.1 - b.1).abs() < 1.).collect();
    assert_eq!(
        rows.iter().map(|r| r.len()).collect::<Vec<_>>(),
        [4, 4, 4, 3],
        "four columns, the last row short"
    );
    let gap = 8.;
    let w = rows[0][1].0 - rows[0][0].0 - gap;
    let h = rows[1][0].1 - rows[0][0].1 - gap;
    assert!(w > 0. && h > 0., "tiles have a size: {w} x {h}");
    assert!(
        (w / h - 16. / 9.).abs() < 0.02,
        "tiles are 16:9, got {w} x {h}"
    );
    // The last row starts half a tile (and half a gap) in from the first row's start.
    let shift = rows[3][0].0 - rows[0][0].0;
    assert!(
        (shift - (w + gap) / 2.).abs() < 1.,
        "the last row is centred: shifted {shift}, tile {w}"
    );
}

/// `n` people in the call (and us last), by name `Person 01`...; their tiles' hover areas stand
/// for the tiles, so their sizes are the tiles'.
fn crowd(c: &CallHarness, n: usize) -> Vec<String> {
    let names: Vec<String> = (1..=n).map(|k| format!("Person {k:02}")).collect();
    c.fake.emit(Event::Roster(
        names
            .iter()
            .map(|n| Person {
                name: n.clone(),
                mri: format!("8:orgid:example-{}", n.replace(' ', "-")),
                ..Default::default()
            })
            .collect(),
    ));
    names
}

fn tiles(c: &CallHarness) -> Vec<ElementHandle> {
    ElementHandle::find_by_element_id(&c.h.app, "Tile::hover").collect()
}

/// Seventeen people: the gallery shows sixteen (4 x 4) and a pager "1/2"; the next page has the
/// 17th person alone in one large 16:9 tile.
#[test]
fn the_gallery_pages_sixteen_tiles_at_a_time_with_a_pager() {
    let c = CallHarness::new();
    c.connected();
    let names = crowd(&c, 17);

    assert_eq!(tiles(&c).len(), 16);
    assert!(c.shows("Person 01") && c.shows("Person 16") && !c.shows("Person 17"));
    c.with_role("1/2", AccessibleRole::Text);
    assert_eq!(c.button("Previous page").accessible_enabled(), Some(false));
    assert_eq!(c.button("Next page").accessible_enabled(), Some(true));
    let small = tiles(&c)[0].size();

    click(&c.button("Next page"));
    c.with_role("2/2", AccessibleRole::Text);
    assert_eq!(cs(&c.h.app).get_gallery_page(), 1);
    assert_eq!(tiles(&c).len(), 1, "the 17th person is alone");
    assert!(c.shows(&names[16]) && !c.shows("Person 01"));
    let big = tiles(&c)[0].size();
    assert!(
        (big.width / big.height - 16. / 9.).abs() < 0.02,
        "one 16:9 tile, got {} x {}",
        big.width,
        big.height
    );
    assert!(
        big.width > small.width * 1.5,
        "it fills the stage: {} against {}",
        big.width,
        small.width
    );
    assert_eq!(c.button("Next page").accessible_enabled(), Some(false));
    assert_eq!(c.button("Previous page").accessible_enabled(), Some(true));

    click(&c.button("Previous page"));
    c.with_role("1/2", AccessibleRole::Text);
    assert_eq!(tiles(&c).len(), 16);
    assert!(c.shows("Person 01") && !c.shows("Person 17"));
}

/// Sixteen people in the speaker view: the strip used to stop at eight with no way to reach the
/// rest. Now the ones that do not fit are out of sight until the arrows scroll them in (items
/// clipped by the strip are not in the accessibility tree).
#[test]
fn the_speaker_strip_scrolls_to_everyone_instead_of_stopping_at_eight() {
    let c = CallHarness::new();
    c.connected();
    cs(&c.h.app).set_view_mode("speaker".into());
    let names = crowd(&c, 16);
    let last = &names[15];

    assert!(
        c.shows(&names[0]) && c.shows(&names[1]),
        "the speaker and the strip's start"
    );
    assert!(!c.shows(last), "the last person does not fit the strip yet");
    assert!(
        !c.shows("Show previous people"),
        "at the start of the strip"
    );

    for _ in 0..10 {
        if !c.shows("Show more people") {
            break;
        }
        click(&c.button("Show more people"));
    }
    assert!(!c.shows("Show more people"), "scrolled to the end");
    assert!(c.shows(last), "the last person is reachable");
    assert!(c.shows("Show previous people"), "the way back is there");

    for _ in 0..10 {
        if !c.shows("Show previous people") {
            break;
        }
        click(&c.button("Show previous people"));
    }
    assert!(!c.shows("Show previous people"), "back at the start");
    assert!(c.shows(&names[1]) && !c.shows(last));
}

#[test]
fn one_page_has_no_pager_and_a_page_that_loses_its_people_gives_way() {
    let c = CallHarness::new();
    c.connected();
    crowd(&c, 16);
    assert_eq!(tiles(&c).len(), 16);
    assert!(!c.shows("Next page"), "sixteen people fit one page");

    crowd(&c, 17);
    click(&c.button("Next page"));
    assert_eq!(tiles(&c).len(), 1);
    // The 17th leaves while we look at their page: back to the last page there is.
    crowd(&c, 16);
    assert_eq!(cs(&c.h.app).get_gallery_page(), 0);
    assert_eq!(tiles(&c).len(), 16);
    assert!(!c.shows("Next page"));
}

/// Ada (speaking), Bo and us, with our role in the meeting.
fn tile_menu_roster(c: &CallHarness, my_role: &str) {
    let p = |mri: &str, name: &str, me, spoke| Person {
        mri: mri.into(),
        name: name.into(),
        me,
        spoke,
        speaking: spoke > 0,
        role: if me { my_role.into() } else { String::new() },
        ..Default::default()
    };
    c.fake.emit(Event::Roster(vec![
        p("8:orgid:ada", "Ada Lovelace", false, 9),
        p("8:orgid:bo", "Bo Ström", false, 0),
        p("8:orgid:me", "Me", true, 0),
    ]));
}

#[test]
fn an_attendees_tile_menu_offers_only_pin() {
    let c = CallHarness::new();
    c.connected();
    tile_menu_roster(&c, "attendee");
    assert!(!c.shows("Pin for me"));

    click(&c.button("More options for Bo Ström"));
    assert_eq!(c.row("Pin for me").accessible_enabled(), Some(true));
    for label in [
        "Mute participant",
        "Spotlight for everyone",
        "Remove from meeting",
    ] {
        assert!(!c.shows(label), "an attendee has no {label:?}");
    }
    assert!(!c.shows("Report"), "there is no API for it");

    // A click outside closes it; our own tile only offers Pin.
    click(&c.button("More options for Me"));
    assert!(!c.shows("Pin for me"));
    click(&c.button("More options for Me"));
    assert!(c.shows("Pin for me"));
    assert!(!c.shows("Mute participant") && !c.shows("Spotlight for everyone"));
}

#[test]
fn an_organizers_tile_menu_mutes_spotlights_changes_roles_and_removes() {
    let c = CallHarness::new();
    c.connected();
    tile_menu_roster(&c, "organizer");

    click(&c.button("More options for Bo Ström"));
    for label in [
        "Mute participant",
        "Pin for me",
        "Spotlight for everyone",
        "Make a presenter",
        "Remove from meeting",
    ] {
        assert_eq!(c.row(label).accessible_enabled(), Some(true), "{label}");
    }
    click(&c.row("Mute participant"));
    assert!(!c.shows("Pin for me"), "the menu closed");
    assert_eq!(c.fake.calls().last().unwrap(), "mute 8:orgid:bo");

    click(&c.button("More options for Bo Ström"));
    click(&c.row("Spotlight for everyone"));
    assert_eq!(c.fake.calls().last().unwrap(), "spotlight 8:orgid:bo");

    // Remove asks to be clicked again.
    click(&c.button("More options for Bo Ström"));
    click(&c.row("Remove from meeting"));
    assert_eq!(c.fake.calls().last().unwrap(), "spotlight 8:orgid:bo");
    click(&c.row("Click again to remove"));
    assert_eq!(c.fake.calls().last().unwrap(), "remove 8:orgid:bo");
}

#[test]
fn a_presenters_tile_menu_has_no_role_change() {
    let c = CallHarness::new();
    c.connected();
    tile_menu_roster(&c, "presenter");
    click(&c.button("More options for Bo Ström"));
    assert!(c.shows("Mute participant") && c.shows("Remove from meeting"));
    assert!(
        !c.shows("Make a presenter"),
        "only an organizer changes roles"
    );
}

/// What the person card shows: its person's MRI while it is open, else "".
fn card_of(c: &CallHarness) -> String {
    let ps = c.h.app.global::<crate::PeopleStore>();
    if ps.get_card_open() {
        ps.get_card().id.to_string()
    } else {
        String::new()
    }
}

/// The gallery tile that holds the pill with this name.
fn tile_of(c: &CallHarness, name: &str) -> ElementHandle {
    let pill = c.with_role(name, AccessibleRole::Text).absolute_position();
    tiles(c)
        .into_iter()
        .find(|t| {
            let (at, size) = (t.absolute_position(), t.size());
            pill.x >= at.x
                && pill.x <= at.x + size.width
                && pill.y >= at.y
                && pill.y <= at.y + size.height
        })
        .unwrap_or_else(|| panic!("no tile of {name:?}"))
}

#[test]
fn clicking_a_tile_asks_for_that_persons_card_and_shows_it_over_the_call() {
    let store = Store::open_in_memory().unwrap();
    demo::seed(&store, teams_proto::time::now_ms()).unwrap();
    store
        .upsert_user(&UserRow {
            mri: "8:orgid:bo".into(),
            display_name: "Bo Ström".into(),
            email: Some("bo@example.com".into()),
            avatar: None,
            updated_ms: 1,
        })
        .unwrap();
    let c = CallHarness::on(Harness::with_store(store));
    c.connected();
    tile_menu_roster(&c, "");
    assert_eq!(card_of(&c), "");

    let bo = tile_of(&c, "Bo Ström");
    click(&bo);
    assert_eq!(c.sent().last().unwrap(), "person-card 8:orgid:bo");
    assert_eq!(card_of(&c), "8:orgid:bo");
    let ps = c.h.app.global::<crate::PeopleStore>();
    assert_eq!(ps.get_card().name, "Bo Ström");
    assert_eq!(ps.get_card_email(), "bo@example.com");
    assert!(!ps.get_card_by_hover(), "a click opens it, so it stays");

    // It sits inside the window, level with the tile it belongs to.
    let card = ElementHandle::find_by_element_type_name(&c.h.app, "ProfileCard")
        .next()
        .expect("the card");
    let (at, size) = (card.absolute_position(), card.size());
    let window =
        c.h.app
            .window()
            .size()
            .to_logical(c.h.app.window().scale_factor());
    assert!(
        at.x >= 0.0 && at.x + size.width <= window.width,
        "card x {}",
        at.x
    );
    assert!(
        at.y >= 0.0 && at.y + size.height <= window.height,
        "card y {}",
        at.y
    );
    let tile = (
        bo.absolute_position().y,
        bo.absolute_position().y + bo.size().height,
    );
    assert!(
        at.y < tile.1 && at.y + size.height > tile.0,
        "the card at {}..{} is beside the tile at {}..{}",
        at.y,
        at.y + size.height,
        tile.0,
        tile.1
    );

    // Our own tile opens our own card (a click while a card is open only closes it).
    key(&c.h.app, Key::Escape, true);
    key(&c.h.app, Key::Escape, false);
    click(&tile_of(&c, "Me (You)"));
    assert_eq!(c.sent().last().unwrap(), "person-card 8:orgid:me");
    assert_eq!(card_of(&c), "8:orgid:me");
}

#[test]
fn the_person_card_closes_on_escape_and_on_a_click_outside_it() {
    let c = CallHarness::new();
    c.connected();
    tile_menu_roster(&c, "");
    click(&tile_of(&c, "Bo Ström"));
    assert_eq!(card_of(&c), "8:orgid:bo");
    key(&c.h.app, Key::Escape, true);
    key(&c.h.app, Key::Escape, false);
    assert_eq!(card_of(&c), "", "Escape closes it");

    click(&tile_of(&c, "Bo Ström"));
    assert_eq!(card_of(&c), "8:orgid:bo");
    // A press away from the card closes it (the layer under it takes the press): in the bottom
    // left corner, which the card, placed next to the tile, does not reach.
    let corner = slint::LogicalPosition::new(4., 790.);
    let window = c.h.app.window();
    window.dispatch_event(WindowEvent::PointerMoved { position: corner });
    window.dispatch_event(WindowEvent::PointerPressed {
        position: corner,
        button: PointerEventButton::Left,
    });
    window.dispatch_event(WindowEvent::PointerReleased {
        position: corner,
        button: PointerEventButton::Left,
    });
    assert_eq!(card_of(&c), "", "a click outside closes it");
}

#[test]
fn a_bot_or_a_tile_without_an_mri_has_no_card() {
    let c = CallHarness::new();
    c.connected();
    tile_menu_roster(&c, "");
    let run = c.h.runner();
    for mri in ["28:bot", ""] {
        run(Cmd::Call(CallCmd::PersonCard(mri.into())));
        assert_eq!(card_of(&c), "", "{mri:?}");
    }
    // The same through a tile: no MRI, nothing asked.
    c.fake.emit(Event::Roster(vec![
        Person {
            name: "Guest".into(),
            ..Default::default()
        },
        Person {
            mri: "8:orgid:me".into(),
            name: "Me".into(),
            me: true,
            ..Default::default()
        },
    ]));
    let asked = c.sent().len();
    click(&tile_of(&c, "Guest"));
    assert_eq!(c.sent().len(), asked, "nothing was asked");
    assert_eq!(card_of(&c), "");

    run(Cmd::Call(CallCmd::PersonCard("8:orgid:bo".into())));
    assert_eq!(card_of(&c), "8:orgid:bo", "a person does");
}

#[test]
fn pinning_a_person_makes_their_tile_the_large_one_until_unpinned() {
    let c = CallHarness::new();
    c.connected();
    tile_menu_roster(&c, "");
    assert!(!c.shows("Pinned: Bo Ström"));
    assert_eq!(tiles(&c).len(), 3, "the gallery");

    click(&c.button("More options for Bo Ström"));
    click(&c.row("Pin for me"));
    assert_eq!(cs(&c.h.app).get_pinned(), "8:orgid:bo");
    assert!(!c.shows("Pin for me"), "picking closes the menu");
    let big = c.with_role("Pinned: Bo Ström", AccessibleRole::Text);
    assert!(
        !c.shows("Active speaker: Ada Lovelace"),
        "Ada speaks, but Bo is pinned"
    );
    c.with_role("Pinned", AccessibleRole::Image);
    let bottom = big.absolute_position().y + big.size().height;
    for other in ["Ada Lovelace", "Me (You)"] {
        assert!(
            c.all(other)[0].absolute_position().y >= bottom,
            "{other} is in the strip"
        );
    }
    assert_eq!(c.all("Bo Ström").len(), 1, "not shown twice");

    // While pinned the menu says Unpin; it returns to the gallery.
    click(&c.button("More options for Bo Ström"));
    assert!(!c.shows("Pin for me"));
    click(&c.row("Unpin"));
    assert_eq!(cs(&c.h.app).get_pinned(), "");
    assert!(!c.shows("Pinned: Bo Ström") && !c.shows("Pinned"));
    assert_eq!(tiles(&c).len(), 3, "the gallery is back");
    assert_eq!(cs(&c.h.app).get_view_mode(), "gallery");
}

#[test]
fn a_pin_ends_when_the_person_leaves_and_when_a_view_is_picked() {
    let c = CallHarness::new();
    c.connected();
    tile_menu_roster(&c, "");
    click(&c.button("More options for Bo Ström"));
    click(&c.row("Pin for me"));
    c.with_role("Pinned: Bo Ström", AccessibleRole::Text);

    // Bo leaves.
    c.fake.emit(Event::Roster(vec![
        Person {
            mri: "8:orgid:ada".into(),
            name: "Ada Lovelace".into(),
            ..Default::default()
        },
        Person {
            mri: "8:orgid:me".into(),
            name: "Me".into(),
            me: true,
            ..Default::default()
        },
    ]));
    assert_eq!(cs(&c.h.app).get_pinned(), "");
    assert_eq!(tiles(&c).len(), 2, "the gallery");

    // Picking a view in the View menu unpins too.
    click(&c.button("More options for Ada Lovelace"));
    click(&c.row("Pin for me"));
    assert_eq!(cs(&c.h.app).get_pinned(), "8:orgid:ada");
    click(&c.button("View"));
    click(&view_item(&c, "Gallery"));
    assert_eq!(cs(&c.h.app).get_pinned(), "");
    assert_eq!(tiles(&c).len(), 2);
}
#[test]
fn photos_replace_the_initials_of_the_people_who_have_one() {
    use slint::Model;
    let c = CallHarness::new();
    c.connected();
    c.h.engine.test_set_avatar(
        "8:orgid:example-ada",
        slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(4, 4),
    );
    let p = |name: &str, mri: &str, spoke| Person {
        name: name.into(),
        mri: mri.into(),
        spoke,
        ..Default::default()
    };
    c.fake.emit(Event::Roster(vec![
        p("Ada Lovelace", "8:orgid:example-ada", 5),
        p("Bo Ström", "8:orgid:example-bo", 1),
    ]));
    let has_photo = |m: slint::ModelRc<crate::CallPerson>| -> Vec<(String, bool)> {
        m.iter()
            .map(|p| (p.name.to_string(), p.has_photo))
            .collect()
    };
    let expected = [
        ("Ada Lovelace".to_owned(), true),
        ("Bo Ström".to_owned(), false),
    ];
    assert_eq!(has_photo(cs(&c.h.app).get_people()), expected);
    assert_eq!(has_photo(cs(&c.h.app).get_speaker_people()), expected);
    assert_eq!(has_photo(cs(&c.h.app).get_mini_people()), expected);
}

#[test]
fn a_second_join_while_in_a_call_is_refused() {
    let c = CallHarness::new();
    c.connected();
    c.h.runner()(Cmd::Calendar(CalCmd::JoinId {
        id: "1".into(),
        passcode: String::new(),
    }));
    assert_eq!(c.phase(), "connected");
    assert!(c.shows(crate::backend::call::ALREADY_IN_CALL));
    click(&c.button("Dismiss"));
    assert!(!c.shows(crate::backend::call::ALREADY_IN_CALL));
}

const RECORDING_NOTICE: &str =
    "Recording has started. By attending this meeting, you consent to being included.";

#[test]
fn more_starts_and_stops_recording_and_transcription() {
    let c = CallHarness::new();
    c.connected();
    click(&c.button("More"));
    assert!(c.shows("Record and transcribe"));
    assert!(!c.shows("Recording"), "no recording dot yet");

    click(&c.button("Start recording"));
    assert_eq!(c.sent().last().unwrap(), "recording start");
    assert_eq!(c.fake.calls().last().unwrap(), "recording start");
    // The state comes from the meeting, with Teams' consent notice.
    c.fake.emit(Event::Recording(true));
    assert!(c.shows("Recording"), "the recording dot");
    assert!(c.shows(RECORDING_NOTICE));
    click(&c.button("Dismiss notice"));
    assert!(!c.shows(RECORDING_NOTICE));
    click(&c.button("Stop recording"));
    assert_eq!(c.fake.calls().last().unwrap(), "recording stop");
    c.fake.emit(Event::Recording(false));
    assert!(c.shows("Start recording"));

    click(&c.button("Start transcription"));
    assert_eq!(c.fake.calls().last().unwrap(), "transcription start");
    c.fake.emit(Event::Transcribing(true));
    assert!(c.shows(
        "Transcription has started. By attending this meeting, you consent to being included."
    ));
    click(&c.button("Stop transcription"));
    assert_eq!(c.fake.calls().last().unwrap(), "transcription stop");
}

#[test]
fn a_refused_recording_shows_the_services_reason() {
    let c = CallHarness::new();
    c.connected();
    click(&c.button("More"));
    click(&c.button("Start recording"));
    let why = "Couldn't start recording: Recording is disabled by policy (403/10501)";
    c.fake.emit(Event::Error(why.into()));
    assert!(c.shows(why));
    assert!(c.shows("Start recording"), "nothing started");
}

#[test]
fn the_audio_only_rejoin_says_so_in_a_dismissable_note() {
    use crate::backend::call::fallback::NOTE;
    let c = CallHarness::new();
    c.connected();
    c.fake.emit(Event::Notice(NOTE.into()));
    assert!(c.shows("Video isn't working in this meeting yet, so you joined with audio."));
    // A note, not an error: no red bar.
    assert_eq!(cs(&c.h.app).get_error(), "");
    click(&c.button("Dismiss notice"));
    assert!(!c.shows(NOTE));
}

#[test]
fn live_captions_show_the_speaker_and_the_text_at_the_bottom() {
    let c = CallHarness::new();
    c.connected();
    click(&c.button("More"));
    let switch = c.with_role("Show live captions", AccessibleRole::Switch);
    assert_eq!(switch.accessible_checked(), Some(false));
    click(&switch);
    assert_eq!(c.fake.calls().last().unwrap(), "captions on");
    assert_eq!(
        c.with_role("Show live captions", AccessibleRole::Switch)
            .accessible_checked(),
        Some(true)
    );
    assert!(c.shows("Waiting for someone to speak…"));

    let caption = |speaker: &str, text: &str, is_final: bool| {
        Event::Caption(crate::backend::call::Caption {
            who: speaker.into(),
            speaker: speaker.into(),
            text: text.into(),
            is_final,
        })
    };
    c.fake.emit(caption("Ada Example", "Hel", false));
    c.fake.emit(caption("Ada Example", "Hello everyone", false));
    c.fake.emit(caption("Bo Example", "Hi", true));
    assert!(c.shows("Ada Example: Hello everyone"));
    assert!(c.shows("Bo Example: Hi"));
    assert!(!c.shows("Ada Example: Hel"), "replaced in place");
    assert!(!c.shows("Waiting for someone to speak…"));

    // Turned off (or refused by the service): the strip goes away.
    c.fake.emit(Event::Captions(false));
    assert!(!c.shows("Bo Example: Hi"));
    assert_eq!(
        c.with_role("Show live captions", AccessibleRole::Switch)
            .accessible_checked(),
        Some(false)
    );
    click(&c.with_role("Show live captions", AccessibleRole::Switch));
    click(&c.with_role("Show live captions", AccessibleRole::Switch));
    assert_eq!(c.fake.calls().last().unwrap(), "captions off");
}

#[test]
fn the_captions_languages_are_picked_in_more_and_named_on_the_strip() {
    let c = CallHarness::new();
    c.connected();
    click(&c.button("More"));
    click(&c.with_role("Show live captions", AccessibleRole::Switch));
    let calls = c.fake.calls();
    // The bot hears the languages first: none chosen, so the meeting's own goes with its
    // invitation.
    assert_eq!(calls[calls.len() - 2], "caption language  (invite)");
    assert_eq!(calls.last().unwrap(), "captions on");
    // The bot says which language the meeting runs in.
    c.fake.emit(Event::CaptionLanguage("ar-sa".into()));
    assert!(c.shows("Spoken language: Arabic (Saudi Arabia)"));
    c.with_role("Translate captions to", AccessibleRole::Combobox)
        .invoke_accessible_default_action();
    // The first rows: the list box shows six at a time.
    c.with_role("Arabic", AccessibleRole::ListItem)
        .invoke_accessible_default_action();
    assert_eq!(c.fake.calls().last().unwrap(), "caption translation ar");
    assert!(c.shows("Spoken language: Arabic (Saudi Arabia) · Translated to Arabic"));
    c.with_role("Spoken language", AccessibleRole::Combobox)
        .invoke_accessible_default_action();
    c.with_role("Albanian", AccessibleRole::ListItem)
        .invoke_accessible_default_action();
    assert_eq!(c.fake.calls().last().unwrap(), "caption language sq-al");
}

#[test]
fn the_chat_button_opens_the_calls_chat_beside_the_stage_and_counts_what_came() {
    let c = CallHarness::new();
    c.connected();
    let chat = || {
        c.all("Chat")
            .into_iter()
            .find(|e| {
                e.accessible_description()
                    .is_some_and(|d| d.contains("meeting chat"))
            })
            .expect("the call's Chat button")
    };
    let store = c.h.app.global::<crate::CallChatStore>();
    store.set_unread(3);
    assert!(c.shows("3 unread"), "the badge");
    click(&chat());
    assert_eq!(cs(&c.h.app).get_panel(), "chat");
    assert_eq!(store.get_unread(), 0, "read once open");
    assert!(!c.shows("3 unread"));
    click(&chat());
    assert_eq!(cs(&c.h.app).get_panel(), "");
}

#[test]
fn a_call_chat_box_that_goes_with_the_keyboard_no_longer_counts_as_in_use() {
    let c = CallHarness::new();
    c.connected();
    let settle = || testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    let store = c.h.app.global::<crate::CallChatStore>();
    store.set_open(true);
    cs(&c.h.app).set_panel("chat".into());
    settle();
    store.set_box_focused(true);
    cs(&c.h.app).set_minimized(true);
    settle();
    assert!(store.get_open(), "only out of sight");
    assert!(!store.get_box_focused());
}

const DM: &str =
    "19:00000000-0000-0000-0000-000000000001_00000000-0000-0000-0000-000000000002@unq.gbl.spaces";
const BO: &str = "8:orgid:00000000-0000-0000-0000-000000000003";

impl CallHarness {
    /// A connected 1:1 call with Ada, as the ringing flows hand it over.
    fn direct(&self) {
        use crate::backend::call::CallKind;
        let kind = CallKind::Direct {
            peer_name: "Ada Example".into(),
            chat_id: DM.into(),
        };
        assert!(self.h.engine.calls.adopt_fake(&self.fake, kind));
        assert_eq!(self.phase(), "connected");
        assert_eq!(cs(&self.h.app).get_kind(), "direct");
    }

    /// Types into the search box labelled `label`; the search answers with Bo.
    fn search(&self, label: &str, text: &str) {
        use crate::backend::call::Found;
        self.with_role(label, AccessibleRole::TextInput)
            .set_accessible_value(text);
        self.h.engine.calls.test_found(vec![Found {
            mri: BO.into(),
            name: "Bo Example".into(),
            subtitle: "Engineer".into(),
        }]);
    }
}

#[test]
fn chat_in_a_direct_call_shows_the_one_on_one_chat_beside_the_stage() {
    let c = CallHarness::new();
    c.direct();
    let opened = Log::default();
    let o = opened.clone();
    c.h.app
        .on_select_chat(move |id| o.borrow_mut().push(id.to_string()));
    let chat = c.button("Chat");
    assert_eq!(chat.accessible_enabled(), Some(true));
    assert_eq!(
        chat.accessible_description().unwrap(),
        "Show the chat with Ada Example"
    );
    click(&chat);
    assert!(!cs(&c.h.app).get_minimized());
    assert_eq!(cs(&c.h.app).get_panel(), "chat");
    assert!(
        opened.borrow().is_empty(),
        "the 1:1 chat shows beside the stage"
    );
}

/// A 1:1 call shares through its re-offer, not a meeting's line switch: its disabled controls
/// keep saying "in this call".
#[test]
fn a_direct_calls_unavailable_video_says_in_this_call() {
    let c = CallHarness::new();
    c.direct();
    for (label, why) in [
        ("Camera", "Video isn't available in this call"),
        ("Share", "Screen sharing isn't available in this call"),
    ] {
        let b = c.button(label);
        assert_eq!(b.accessible_enabled(), Some(false), "{label}");
        assert_eq!(b.accessible_description().unwrap(), why);
    }
}

#[test]
fn hold_toggles_to_resume_and_back() {
    let c = CallHarness::new();
    c.direct();
    click(&c.button("Hold"));
    assert!(cs(&c.h.app).get_held());
    assert!(c.shows("You put the call on hold. Select Resume to continue."));
    let resume = c.button("Resume");
    assert_eq!(resume.accessible_checked(), Some(true));
    click(&resume);
    assert!(!cs(&c.h.app).get_held());
    assert!(c.shows("Hold"));
    assert_eq!(c.fake.calls(), ["hold on", "hold off"]);
    assert_eq!(c.sent(), ["hold", "hold"]);

    // A hold the service refused puts the button back.
    click(&c.button("Hold"));
    c.fake.emit(Event::Held(false));
    assert!(c.shows("Hold") && !cs(&c.h.app).get_held());
}

#[cfg(feature = "calls")]
#[test]
fn a_refused_hold_re_offer_keeps_the_call_and_hold_available() {
    use crate::backend::call::live::Reoffer;
    let c = CallHarness::new();
    c.direct();
    click(&c.button("Hold"));
    assert!(cs(&c.h.app).get_held());
    // `call/rejection` to the hold re-offer (488/3102): the call goes on with the hold undone.
    for ev in Reoffer::Hold(true).refused() {
        c.fake.emit(ev);
    }
    assert_eq!(c.phase(), "connected");
    assert!(!cs(&c.h.app).get_held());
    assert!(c.shows("Couldn't put the call on hold."));
    click(&c.button("Hold"));
    assert!(cs(&c.h.app).get_held());
    assert_eq!(c.fake.calls(), ["hold on", "hold on"]);
}

#[test]
fn the_invite_box_rings_a_person_into_the_call() {
    let c = CallHarness::new();
    c.direct();
    click(&c.button("People"));
    assert!(c.shows("Currently in this call (0)"));
    c.search("Type a name", "bo");
    assert_eq!(
        c.sent(),
        ["people-open", "find bo", "people-filter bo"],
        "the one box finds people to invite and filters the panel"
    );
    click(&c.row("Bo Example"));
    // The harness is offline, so no group chat can be made: the 1:1 call gets the plain add.
    assert_eq!(c.fake.calls(), [format!("add {BO}")]);
    assert_eq!(c.sent().last().unwrap(), &format!("invite {BO}"));
    assert!(c.shows("Calling Bo Example…"));
    assert!(
        c.all("Bo Example")
            .iter()
            .all(|e| e.accessible_role() != Some(AccessibleRole::ListItem)),
        "the results close after a pick"
    );
}

const GROUP_CHAT: &str = "19:00000000000000000000000000000009@thread.v2";
/// Ada, the other person of [`DM`] (we are its `...0001`).
const DM_PEER: &str = "8:orgid:00000000-0000-0000-0000-000000000002";
const CY: &str = "8:orgid:00000000-0000-0000-0000-000000000004";

type Made = Arc<std::sync::Mutex<Vec<Vec<String>>>>;

impl CallHarness {
    /// Group chats for an escalated call are made by a stand-in: `ok` makes [`GROUP_CHAT`], else
    /// the service refuses. Returns who each chat was asked for.
    fn group_chats(&self, ok: bool) -> Made {
        let made: Made = Arc::default();
        let m = made.clone();
        self.h.engine.calls.set_group_chats(move |members| {
            m.lock().unwrap().push(members);
            Box::pin(async move {
                if ok {
                    Ok((GROUP_CHAT.to_owned(), "Ada Example, Bo Example".to_owned()))
                } else {
                    Err(anyhow::anyhow!("refused"))
                }
            })
        });
        made
    }

    /// Picks Bo in the People panel's invite box.
    fn invite_bo(&self) {
        click(&self.button("People"));
        self.search("Type a name", "bo");
        click(&self.row("Bo Example"));
    }
}

#[test]
fn adding_a_person_to_a_one_on_one_call_makes_a_group_chat_and_moves_the_call_there() {
    let c = CallHarness::new();
    c.direct();
    let made = c.group_chats(true);
    c.invite_bo();
    assert_eq!(
        *made.lock().unwrap(),
        [vec![DM_PEER.to_owned(), BO.to_owned()]],
        "the chat holds the 1:1 chat's other person and Bo (and us)"
    );
    assert_eq!(c.fake.calls(), [format!("add {BO} in {GROUP_CHAT}")]);
    assert!(c.shows("Calling Bo Example…"));
    // The call is the group chat's now: the window's title and Chat follow it.
    assert_eq!(cs(&c.h.app).get_chat_id(), GROUP_CHAT);
    assert_eq!(cs(&c.h.app).get_title(), "Ada Example, Bo Example");
    assert!(c.h.engine.calls.roster_of(GROUP_CHAT).is_some());
    assert!(c.h.engine.calls.roster_of(DM).is_none());
    assert!(c.h.engine.calls.moved_from(DM));

    // Adding someone else names the same chat, and no other chat is made.
    c.h.engine
        .calls
        .test_found(vec![crate::backend::call::Found {
            mri: CY.into(),
            name: "Cy Example".into(),
            subtitle: String::new(),
        }]);
    c.h.runner()(Cmd::Call(CallCmd::Invite(CY.into())));
    assert_eq!(
        c.fake.calls().last().unwrap(),
        &format!("add {CY} in {GROUP_CHAT}")
    );
    assert_eq!(made.lock().unwrap().len(), 1);
}

#[test]
fn when_no_group_chat_can_be_made_the_person_is_added_to_the_one_on_one_call() {
    let c = CallHarness::new();
    c.direct();
    let made = c.group_chats(false);
    c.invite_bo();
    assert_eq!(made.lock().unwrap().len(), 1, "it was tried");
    assert_eq!(c.fake.calls(), [format!("add {BO}")]);
    assert_eq!(
        cs(&c.h.app).get_chat_id(),
        DM,
        "the call stays the 1:1 chat's"
    );
    assert!(!c.h.engine.calls.moved_from(DM));
}

#[test]
fn a_call_that_ends_while_its_group_chat_is_made_rings_nobody() {
    let c = CallHarness::new();
    c.direct();
    let made: Made = Arc::default();
    let (m, calls) = (made.clone(), c.h.engine.calls.clone());
    c.h.engine.calls.set_group_chats(move |members| {
        m.lock().unwrap().push(members);
        // The call is left while the chat service answers.
        calls.command(CallCmd::Leave);
        Box::pin(async { Ok((GROUP_CHAT.to_owned(), "Ada Example, Bo Example".to_owned())) })
    });
    c.invite_bo();
    assert_eq!(made.lock().unwrap().len(), 1);
    assert_eq!(c.fake.calls(), ["leave"]);
}

#[test]
fn transfer_holds_the_call_then_transfers_now_to_the_picked_person() {
    let c = CallHarness::new();
    c.direct();
    click(&c.button("Transfer"));
    assert!(c.shows("The call is on hold. Pick who takes it."));
    assert!(cs(&c.h.app).get_held(), "opening Transfer holds the call");
    assert_eq!(c.fake.calls(), ["hold on"]);
    assert!(c.all("Transfer now").is_empty(), "nobody picked yet");
    c.search("Transfer to", "bo");
    click(&c.row("Bo Example"));
    assert!(c.shows("To: Bo Example"));
    click(&c.button("Transfer now"));
    assert_eq!(
        c.fake.calls(),
        ["hold on", format!("transfer {BO}").as_str()]
    );
    assert_eq!(cs(&c.h.app).get_menu(), "", "the dialog closes");
    c.fake.emit(Event::Ended(
        "You transferred the call to Bo Example.".into(),
    ));
    assert_eq!(c.phase(), "ended");
}

#[test]
fn a_meeting_has_no_hold_or_transfer_and_shares_no_invite_without_a_link() {
    let c = CallHarness::new();
    c.connected();
    assert!(c.all("Hold").is_empty() && c.all("Transfer").is_empty());
    click(&c.button("People"));
    assert!(
        c.all("Invite someone or dial a number").is_empty(),
        "one box, named by what it takes"
    );
    c.with_role("Type a name", AccessibleRole::TextInput);
    assert!(c.shows("In this meeting (0)"));
    assert!(c.all("Share invite").is_empty(), "no join link is known");
    assert!(c.all("Others invited (0)").is_empty());
}

/// Joins `THREAD` by this link, so the meeting has a join link to share.
fn connected_by_link(c: &CallHarness, link: &str) {
    c.h.engine.calls.prejoin(
        "Standup".into(),
        JoinTarget::Link(link.into()),
        THREAD.into(),
    );
    click(&c.button("Join now"));
    c.fake.emit(Event::Connected);
    assert_eq!(c.phase(), "connected");
}

#[test]
fn share_invite_copies_the_join_link_and_says_so() {
    let c = CallHarness::new();
    connected_by_link(&c, "https://teams.example/j");
    click(&c.button("People"));
    assert!(c.all("Link copied").is_empty());
    click(&c.button("Share invite"));
    assert_eq!(c.sent().last().unwrap(), "share-invite");
    assert!(c.shows("Link copied"));
    assert!(
        c.all("Share invite").is_empty(),
        "the button says it for a moment"
    );
}

#[test]
fn a_one_on_one_call_has_no_invite_to_share() {
    let c = CallHarness::new();
    c.direct();
    click(&c.button("People"));
    assert!(c.all("Share invite").is_empty());
}

fn absent(mri: &str, name: &str, status: &str) -> Absent {
    Absent {
        mri: mri.into(),
        name: name.into(),
        status: status.into(),
    }
}

const ADA: &str = "8:orgid:00000000-0000-0000-0000-0000000000b1";
const DI: &str = "8:orgid:00000000-0000-0000-0000-0000000000b2";

/// A meeting with us and Ada in the call, two invitees who are not (one the chat knows), and a
/// chat member nobody invited.
fn invited_meeting(c: &CallHarness) {
    c.connected();
    let p = |mri: &str, name: &str, me| Person {
        mri: mri.into(),
        name: name.into(),
        me,
        ..Default::default()
    };
    c.fake.emit(Event::Roster(vec![
        p(ORGANIZER, "Me", true),
        p(ADA, "Ada Lovelace", false),
        p("", "Unknown Guest", false),
    ]));
    c.h.engine.calls.set_meeting_people(
        THREAD,
        MeetingPeople {
            join_link: None,
            invited: vec![
                absent(ADA, "Ada Lovelace", "Accepted"),
                absent(BO, "Bo Ström", "Declined"),
                absent("", "cy@x.example", "No response"),
            ],
            chat: vec![
                absent(ADA, "Ada Lovelace", ""),
                absent(DI, "Di Example", ""),
            ],
        },
    );
    click(&c.button("People"));
}

#[test]
fn the_people_panel_lists_who_was_invited_and_who_is_only_in_the_chat() {
    let c = CallHarness::new();
    invited_meeting(&c);
    assert!(c.shows("In this meeting (3)"));
    assert!(c.shows("Others invited (2)"), "Ada is in the call");
    assert!(
        c.shows("People added to the chat (1)"),
        "Ada is in, Bo is invited"
    );
    for (name, status) in [("Bo Ström", "Declined"), ("cy@x.example", "No response")] {
        assert_eq!(
            c.row(name).accessible_description().unwrap(),
            status,
            "{name}"
        );
    }
    assert_eq!(c.row("Di Example").accessible_description().unwrap(), "");
    assert!(
        c.sent().iter().any(|s| s == "people-open"),
        "{:?}",
        c.sent()
    );
}

#[test]
fn a_person_row_opens_their_card_when_their_mri_is_known() {
    let c = CallHarness::new();
    invited_meeting(&c);
    for (row, mri) in [("Ada Lovelace", ADA), ("Bo Ström", BO), ("Di Example", DI)] {
        click(&c.row(row));
        assert_eq!(
            c.sent().last().unwrap(),
            &format!("person-card {mri}"),
            "{row}"
        );
        assert_eq!(card_of(&c), mri, "{row}");
        // A click while a card is open only closes it.
        key(&c.h.app, Key::Escape, true);
        key(&c.h.app, Key::Escape, false);
    }
    let asked = c.sent().len();
    click(&c.row("Unknown Guest"));
    click(&c.row("cy@x.example"));
    assert_eq!(c.sent().len(), asked, "no MRI, no card");
}

#[test]
fn a_section_folds_under_its_header_and_unfolds() {
    let c = CallHarness::new();
    invited_meeting(&c);
    let listed = |name: &str| {
        c.all(name)
            .iter()
            .any(|e| e.accessible_role() == Some(AccessibleRole::ListItem))
    };
    for (header, row) in [
        ("In this meeting (3)", "Ada Lovelace"),
        ("Others invited (2)", "Bo Ström"),
        ("People added to the chat (1)", "Di Example"),
    ] {
        assert!(listed(row), "{row} is shown to start with");
        click(&c.with_role(header, AccessibleRole::Button));
        assert!(!listed(row), "{header} folded");
        assert!(c.shows(header), "the header stays");
        click(&c.with_role(header, AccessibleRole::Button));
        assert!(listed(row), "{header} unfolded");
    }
}

#[test]
fn the_search_box_filters_every_section_and_empty_shows_all() {
    let c = CallHarness::new();
    invited_meeting(&c);
    let listed = |name: &str| {
        c.all(name)
            .iter()
            .any(|e| e.accessible_role() == Some(AccessibleRole::ListItem))
    };
    c.search("Type a name", "di");
    assert_eq!(c.sent().last().unwrap(), "people-filter di");
    assert!(listed("Di Example"));
    for hidden in ["Ada Lovelace", "Bo Ström", "cy@x.example", "Unknown Guest"] {
        assert!(!listed(hidden), "{hidden} does not match");
    }
    c.search("Type a name", "BO");
    assert!(listed("Bo Ström") && !listed("Di Example"), "any case");
    c.search("Type a name", "");
    for shown in [
        "Ada Lovelace",
        "Bo Ström",
        "cy@x.example",
        "Unknown Guest",
        "Di Example",
    ] {
        assert!(listed(shown), "{shown} is back");
    }
}

const SURVEY: &str = "How was the call quality?";

#[test]
fn the_survey_shows_after_a_call_that_lasted_and_not_after_a_short_one() {
    let c = CallHarness::new();
    c.connected();
    click(&c.button("Leave"));
    assert_eq!(c.phase(), "ended");
    assert!(!c.shows(SURVEY), "a call under 30 s is not asked about");
    assert!(c.shows("You left the meeting."));

    let c = CallHarness::new();
    c.long_call_ended();
    assert!(cs(&c.h.app).get_feedback_open());
    assert!(c.shows(SURVEY));
    assert!(c.shows("Had issues") && c.shows("Good"));
    assert!(
        c.shows("Your answer is kept on this device only. IronTeams doesn't send it to Microsoft.")
    );
    assert!(!c.shows(
        "By pressing Send feedback, your feedback will be used to improve Microsoft products and services."
    ));
    assert!(
        c.all("Audio").is_empty(),
        "the categories wait for Had issues"
    );
}

#[test]
fn picking_had_issues_shows_the_categories_and_their_issues() {
    let c = CallHarness::new();
    c.long_call_ended();
    click(&c.button("Had issues"));
    for tab in ["Audio", "Video", "Screenshare"] {
        c.button(tab);
    }
    assert!(c.shows("I couldn't hear any sound"));
    assert!(c.all("Video was blurry").is_empty());

    click(&c.button("Video"));
    assert!(c.shows("Video was blurry"));
    assert!(c.all("I couldn't hear any sound").is_empty());

    click(&c.button("Screenshare"));
    for issue in [
        "I couldn't see any presented content",
        "The presentation stopped unexpectedly",
        "The image quality of the presented content was poor",
        "There was a long delay in the presented content",
        "The presenter's content kept freezing",
    ] {
        c.with_role(issue, AccessibleRole::Checkbox);
    }

    // Good has no issues to list.
    click(&c.button("Good"));
    assert!(c.all("Screenshare").is_empty());
}

#[test]
fn the_survey_card_does_not_move_when_the_tabs_switch() {
    // Audio lists six issues, Video and Screenshare five: the centred card used to jump.
    let c = CallHarness::new();
    c.long_call_ended();
    click(&c.button("Had issues"));
    let at = |c: &CallHarness| c.button("Send feedback").absolute_position();
    let audio = at(&c);
    for tab in ["Video", "Screenshare", "Audio"] {
        click(&c.button(tab));
        assert_eq!(at(&c), audio, "after {tab}");
    }
}

#[test]
fn send_feedback_waits_for_a_rating() {
    let c = CallHarness::new();
    let file = c.long_call_ended();
    let send = c.button("Send feedback");
    assert_eq!(send.accessible_enabled(), Some(false));
    click(&send);
    assert!(c.shows(SURVEY), "nothing happened");
    assert!(!c.sent().iter().any(|s| s.starts_with("feedback")));
    assert!(!file.exists());

    click(&c.button("Good"));
    assert_eq!(c.button("Send feedback").accessible_enabled(), Some(true));
}

#[test]
fn send_keeps_the_rating_thanks_the_user_and_closes_the_screen() {
    let c = CallHarness::new();
    let file = c.long_call_ended();
    click(&c.button("Had issues"));
    click(&c.with_role("The sound kept cutting out", AccessibleRole::Checkbox));
    click(&c.button("Video"));
    click(&c.with_role("Video kept freezing", AccessibleRole::Checkbox));
    // A box ticked and ticked again is off.
    click(&c.with_role("Video was blurry", AccessibleRole::Checkbox));
    click(&c.with_role("Video was blurry", AccessibleRole::Checkbox));
    click(&c.button("Send feedback"));

    assert_eq!(c.phase(), "", "the ended screen closes as Close does");
    assert!(!cs(&c.h.app).get_feedback_open());
    let sent = c.sent();
    assert!(
        sent.iter().any(|s| s.starts_with("feedback issues\n")),
        "{sent:?}"
    );
    assert!(
        !sent.iter().any(|s| s == "close"),
        "Send is one command that closes the screen too: {sent:?}"
    );

    let kept = std::fs::read_to_string(&file).unwrap();
    assert_eq!(kept.lines().count(), 1);
    let v: serde_json::Value = serde_json::from_str(kept.trim()).unwrap();
    assert_eq!(v["rating"], "issues");
    assert_eq!(v["kind"], "meeting");
    assert!(v["seconds"].as_u64().unwrap() >= 95);
    assert_eq!(v["categories"], serde_json::json!(["audio", "video"]));
    assert_eq!(
        v["issues"],
        serde_json::json!(["The sound kept cutting out", "Video kept freezing"])
    );
    assert_eq!(c.h.app.get_banner(), "Thanks for your feedback");
    assert!(c.h.app.get_banner_info());
    let _ = std::fs::remove_file(&file);
}

#[test]
fn send_keeps_the_rating_when_the_commands_run_out_of_order() {
    // Live run: Send closed the screen but nothing was kept, no thanks. The window sent `feedback`
    // and `close` as two commands and the engine runs each in its own task, so `close` could win
    // and `feedback` then found no ended screen.
    let c = CallHarness::new();
    let file = c.long_call_ended();
    click(&c.button("Had issues"));
    click(&c.button("Screenshare"));
    click(&c.with_role(
        "The presentation stopped unexpectedly",
        AccessibleRole::Checkbox,
    ));
    c.click_racing(&c.button("Send feedback"));

    assert_eq!(c.phase(), "", "the ended screen closes");
    let kept = std::fs::read_to_string(&file).expect("the rating was kept");
    let v: serde_json::Value = serde_json::from_str(kept.trim()).unwrap();
    assert_eq!(v["categories"], serde_json::json!(["screenshare"]));
    assert_eq!(
        v["issues"],
        serde_json::json!(["The presentation stopped unexpectedly"])
    );
    assert_eq!(c.h.app.get_banner(), "Thanks for your feedback");
    let _ = std::fs::remove_file(&file);
}

#[test]
fn a_good_rating_is_kept_without_issues() {
    let c = CallHarness::new();
    let file = c.long_call_ended();
    click(&c.button("Good"));
    click(&c.button("Send feedback"));
    let kept = std::fs::read_to_string(&file).unwrap();
    let v: serde_json::Value = serde_json::from_str(kept.trim()).unwrap();
    assert_eq!(v["rating"], "good");
    assert_eq!(v["issues"], serde_json::json!([]));
    let _ = std::fs::remove_file(&file);
}

#[test]
fn dismiss_closes_the_screen_and_keeps_nothing() {
    let c = CallHarness::new();
    let file = c.long_call_ended();
    click(&c.button("Dismiss"));
    assert_eq!(c.phase(), "");
    assert_eq!(c.sent().last().unwrap(), "close");
    assert!(!c.sent().iter().any(|s| s.starts_with("feedback")));
    assert!(!file.exists());
    assert_eq!(c.h.app.get_banner(), "");
}

#[test]
fn never_in_settings_hides_the_survey() {
    use crate::SettingsStore;
    let c = CallHarness::new();
    c.h.app
        .global::<SettingsStore>()
        .set_call_feedback("never".into());
    c.long_call_ended();
    assert!(!cs(&c.h.app).get_feedback_open());
    assert!(!c.shows(SURVEY));
    assert!(
        c.shows("You left the meeting."),
        "the ended screen as before"
    );
}

const ORGANIZER: &str = "8:orgid:00000000-0000-0000-0000-0000000000a1";
const GUEST: &str = "8:orgid:00000000-0000-0000-0000-0000000000a2";
const BOT: &str = "28:00000000-0000-0000-0000-0000000000a3";

/// A meeting roster of us (`role`), a guest waiting in the lobby, Ada, and the recorder bot.
fn lobby_roster(c: &CallHarness, role: &str) {
    let p = |mri: &str, name: &str, lobby, me, role: &str| Person {
        mri: mri.into(),
        name: name.into(),
        lobby,
        me,
        role: role.into(),
        ..Default::default()
    };
    c.fake.emit(Event::Roster(vec![
        p(ORGANIZER, "Me", false, true, role),
        p(GUEST, "Guest", true, false, ""),
        p(BOT, "Unknown", false, false, ""),
        p("8:orgid:ada", "Ada", false, false, "attendee"),
    ]));
}

#[test]
fn the_organizer_admits_one_or_all_from_the_lobby() {
    let c = CallHarness::new();
    c.connected();
    lobby_roster(&c, "organizer");
    click(&c.button("People"));
    assert!(c.shows("Waiting in lobby (1)"));
    click(&c.button("Admit Guest"));
    click(&c.button("Admit all"));
    assert_eq!(
        c.sent()[c.sent().len() - 2..],
        [format!("admit {GUEST}"), "admit-all".to_owned()]
    );
    assert_eq!(
        c.fake.calls()[1..],
        [format!("admit {GUEST}"), "admit all".to_owned()]
    );
    assert!(
        c.all("Admit Ada").is_empty(),
        "only the lobby has an Admit button"
    );
}

#[test]
fn people_from_outside_the_organization_carry_external_and_guest_labels() {
    use crate::backend::outsider::Outsider;
    let c = CallHarness::new();
    c.connected();
    let p = |mri: &str, name: &str, lobby, me, outsider| Person {
        mri: mri.into(),
        name: name.into(),
        lobby,
        me,
        role: if me {
            "organizer".into()
        } else {
            String::new()
        },
        outsider,
        ..Default::default()
    };
    c.fake.emit(Event::Roster(vec![
        p(ORGANIZER, "Me", false, true, None),
        p(
            "8:orgid:sara",
            "Sara Example",
            false,
            false,
            Some(Outsider::External),
        ),
        p("8:orgid:omar", "Omar Example", false, false, None),
        p(
            "8:teamsvisitor:vis",
            "Visitor",
            true,
            false,
            Some(Outsider::Guest),
        ),
    ]));
    click(&c.button("People"));
    // The People rows (and the tiles) carry the label; a colleague and we do not.
    assert_eq!(
        label(&c.row("Sara Example (External)")),
        "Sara Example (External)"
    );
    c.row("Omar Example");
    c.row("Me");
    // The lobby names who is being admitted, label included.
    c.row("Visitor (Guest)");
    click(&c.button("Admit Visitor (Guest)"));
    assert_eq!(
        c.sent().last().map(String::as_str),
        Some("admit 8:teamsvisitor:vis")
    );
}

#[test]
fn an_attendee_sees_no_admit_buttons() {
    let c = CallHarness::new();
    c.connected();
    lobby_roster(&c, "attendee");
    click(&c.button("People"));
    assert!(c.shows("Waiting in lobby (1)"));
    assert!(c.all("Admit Guest").is_empty() && c.all("Admit all").is_empty());
    for label in ["Deny Guest", "Mute all", "Lower all hands", "Lock meeting"] {
        assert!(c.all(label).is_empty(), "an attendee has no {label:?}");
    }
    assert!(c.all("Leave options").is_empty(), "nor End meeting");
}

#[test]
fn a_presenter_denies_from_the_lobby_and_mutes_everyone_but_does_not_lock() {
    let c = CallHarness::new();
    c.connected();
    lobby_roster(&c, "presenter");
    click(&c.button("People"));
    click(&c.button("Deny Guest"));
    assert_eq!(c.sent().last().unwrap(), &format!("mod-deny {GUEST}"));
    assert_eq!(c.fake.calls().last().unwrap(), &format!("deny {GUEST}"));
    click(&c.button("Mute all"));
    assert_eq!(c.fake.calls().last().unwrap(), "mute_all");
    assert!(c.all("Lock meeting").is_empty(), "only an organizer locks");
    assert!(
        c.all("Leave options").is_empty(),
        "only an organizer ends it"
    );
}

/// An organizer's Mute all asks first, as Teams does, and can keep attendees from unmuting.
/// Lower all hands shows only while a hand is up.
#[test]
fn an_organizer_mutes_everyone_and_may_keep_attendees_from_unmuting() {
    let c = CallHarness::new();
    c.connected();
    lobby_roster(&c, "organizer");
    click(&c.button("People"));
    assert!(c.all("Lower all hands").is_empty(), "no hand is up");
    click(&c.button("Mute all"));
    assert!(c.shows("Mute everyone else in the meeting?"));
    click(&c.button("Cancel"));
    assert!(!c.shows("Mute everyone else in the meeting?"));
    assert!(!c.sent().iter().any(|s| s.starts_with("mod-mute-all")));
    click(&c.button("Mute all"));
    click(&c.with_role("Don't allow attendees to unmute", AccessibleRole::Switch));
    click(&c.button("Mute everyone"));
    let sent = c.sent();
    assert_eq!(&sent[sent.len() - 2..], ["mod-mute-all", "mod-no-unmute"]);
}

#[test]
fn an_organizer_locks_the_meeting_and_ends_it_for_everyone() {
    let c = CallHarness::new();
    c.connected();
    lobby_roster(&c, "organizer");
    click(&c.button("People"));
    click(&c.button("Lock meeting"));
    assert_eq!(c.fake.calls().last().unwrap(), "lock");
    assert!(c.shows("Unlock meeting"), "the service said it is locked");
    assert!(c.shows("The meeting is locked: nobody else can join."));

    // End meeting asks once more; Cancel keeps the call.
    click(&c.button("Leave options"));
    click(&c.button("End meeting"));
    click(&c.button("Cancel"));
    assert_eq!(c.phase(), "connected");
    assert_eq!(c.fake.calls().last().unwrap(), "lock");
    click(&c.button("Leave options"));
    click(&c.button("End meeting"));
    click(&c.button("End meeting for everyone"));
    assert_eq!(c.fake.calls().last().unwrap(), "end_for_all");
    assert_eq!(c.phase(), "ended");
    assert!(c.shows("You ended the meeting for everyone."));
}

#[test]
fn recorder_bots_have_no_tile_no_row_and_no_count() {
    use slint::Model;
    let c = CallHarness::new();
    c.connected();
    lobby_roster(&c, "organizer");
    let names = |m: slint::ModelRc<crate::CallPerson>| -> Vec<String> {
        m.iter().map(|p| p.name.to_string()).collect()
    };
    assert_eq!(names(cs(&c.h.app).get_people()), ["Me", "Ada", "Guest"]);
    assert_eq!(names(cs(&c.h.app).get_speaker_people()), ["Ada", "Me"]);
    assert_eq!(names(cs(&c.h.app).get_mini_people()), ["Ada"]);
    assert_eq!(cs(&c.h.app).get_in_call(), 2);
    click(&c.button("People"));
    assert!(c.shows("In this meeting (2)"));
    assert!(!c.shows("Unknown"), "no row, no tile named Unknown");
}

#[test]
fn a_call_that_ends_while_minimized_comes_back_to_its_ended_screen() {
    let c = CallHarness::new();
    c.connected();
    // Shrunk to its floating card (a rail click does it).
    cs(&c.h.app).set_minimized(true);
    click(&c.button("Leave"));
    assert_eq!(c.phase(), "ended");
    assert!(
        !cs(&c.h.app).get_minimized(),
        "the floating card does not stay behind"
    );
    assert!(c.shows("You left the meeting."));
    click(&c.button("Close"));
    assert_eq!(c.phase(), "");

    // Ended by the meeting, not by us.
    c.connected();
    cs(&c.h.app).set_minimized(true);
    c.fake.emit(Event::Ended("The meeting ended.".into()));
    assert!(!cs(&c.h.app).get_minimized());
    assert!(c.shows("The meeting ended."));
}

#[test]
fn the_ended_screen_can_be_shrunk_and_its_floating_card_closes() {
    let c = CallHarness::new();
    c.connected();
    click(&c.button("Leave"));
    // Shrinking it again (a rail click) is kept: only the end itself expands the call.
    cs(&c.h.app).set_minimized(true);
    c.fake.emit(Event::Ended("The meeting ended.".into()));
    assert!(cs(&c.h.app).get_minimized(), "still the same ended call");
    assert!(c.all("Leave").is_empty(), "nothing left to leave");
    click(&c.button("Close call"));
    assert_eq!(c.phase(), "");
}

#[test]
fn joining_a_new_meeting_replaces_a_floating_ended_call() {
    let c = CallHarness::new();
    c.connected();
    click(&c.button("Leave"));
    cs(&c.h.app).set_minimized(true);
    assert_eq!(c.phase(), "ended");
    c.open_prejoin();
    assert!(
        !cs(&c.h.app).get_minimized(),
        "the pre-join screen is shown"
    );
    assert_eq!(
        cs(&c.h.app).get_ended(),
        "",
        "nothing of the old call stays"
    );
    click(&c.button("Join now"));
    assert_eq!(c.phase(), "connecting");
}
#[test]
fn long_names_in_the_people_panel_stay_inside_their_rows() {
    use super::overflow::{LONG, LONG_AR, assert_texts_inside};
    let c = CallHarness::new();
    c.connected();
    let p = |mri: &str, name: &str, lobby, me, role: &str| Person {
        mri: mri.into(),
        name: name.into(),
        lobby,
        me,
        role: role.into(),
        hand: true,
        ..Default::default()
    };
    c.fake.emit(Event::Roster(vec![
        p(ORGANIZER, "Me", false, true, "organizer"),
        p(GUEST, LONG, true, false, ""),
        p("8:orgid:ar", LONG_AR, false, false, "presenter"),
        p("8:orgid:en", LONG, false, false, "attendee"),
        p("8:orgid:ar2", LONG_AR, true, false, ""),
    ]));
    click(&c.button("People"));
    let rows: Vec<_> = ElementHandle::find_by_element_type_name(&c.h.app, "PersonRow").collect();
    assert_eq!(rows.len(), 5);
    for row in &rows {
        assert_texts_inside(row, "people panel row");
    }
    let panel = ElementHandle::find_by_element_type_name(&c.h.app, "PeoplePanel")
        .next()
        .expect("the people panel");
    assert_texts_inside(&panel, "people panel");
}

#[test]
fn a_long_caption_speaker_stays_inside_the_caption_strip() {
    use super::overflow::{LONG, assert_texts_inside};
    let c = CallHarness::new();
    c.connected();
    click(&c.button("More"));
    click(&c.with_role("Show live captions", AccessibleRole::Switch));
    c.fake.emit(Event::Caption(crate::backend::call::Caption {
        who: "8:orgid:00000000-0000-0000-0000-000000000001".into(),
        speaker: LONG.into(),
        text: "Hello everyone, this is what the speaker said.".into(),
        is_final: false,
    }));
    let strip = ElementHandle::find_by_element_type_name(&c.h.app, "CaptionStrip")
        .next()
        .expect("the caption strip");
    assert_texts_inside(&strip, "caption strip");
}

#[test]
fn a_long_meeting_title_stays_inside_the_stage_while_waiting_in_the_lobby() {
    use super::overflow::{LONG, assert_texts_inside};
    let c = CallHarness::new();
    c.open_prejoin();
    cs(&c.h.app).set_title(LONG.into());
    cs(&c.h.app).set_phase("lobby".into());
    let stage = ElementHandle::find_by_element_type_name(&c.h.app, "Stage")
        .next()
        .expect("the stage");
    assert_texts_inside(&stage, "lobby stage");
}
#[test]
fn a_narrow_window_keeps_the_call_toolbar_inside_and_folds_the_rest_into_more() {
    use super::responsive::{WIDTHS, assert_fits, assert_shown, resize};
    for width in WIDTHS {
        let c = CallHarness::new();
        resize(&c.h.app, width);
        c.connected();
        assert_fits(&c.h.app, width, "call toolbar");
        for label in ["Leave", "Mute", "Camera", "More", "Share"] {
            assert_shown(
                &c.h.app,
                label,
                Some(AccessibleRole::Button),
                width,
                "call toolbar",
            );
        }
        // What the toolbar has no room for is in the More panel.
        click(&c.button("More"));
        assert_eq!(cs(&c.h.app).get_panel(), "more");
        assert_fits(&c.h.app, width, "the meeting More panel");
        for label in ["People", "Raise", "View"] {
            assert_shown(
                &c.h.app,
                label,
                Some(AccessibleRole::Button),
                width,
                "call More",
            );
        }
        click(&c.button("Raise"));
        assert!(c.sent().iter().any(|s| s == "hand"), "{:?}", c.sent());
    }
}

#[test]
fn the_survey_fits_a_narrow_window() {
    use super::responsive::{WIDTHS, assert_fits, assert_shown, resize};
    for width in WIDTHS {
        let c = CallHarness::new();
        resize(&c.h.app, width);
        c.long_call_ended();
        assert!(c.shows(SURVEY));
        assert_fits(&c.h.app, width, "the call survey");
        assert_shown(&c.h.app, "Send feedback", None, width, "the call survey");
    }
}

/// The one element of a kind in the tree.
fn only(c: &CallHarness, type_name: &str) -> Option<ElementHandle> {
    ElementHandle::find_by_element_type_name(&c.h.app, type_name).next()
}

#[test]
fn a_share_shows_the_people_in_a_filmstrip_the_view_menu_moves_and_hides() {
    let c = CallHarness::new();
    c.connected();
    view_roster(&c);
    // Someone shares: the stage switches to the content view.
    c.fake.emit(Event::Presenter("Ada Lovelace".into()));
    assert_eq!(cs(&c.h.app).get_view_mode(), "content");
    assert!(c.shows("Ada Lovelace is presenting"));

    // Default (auto → right): a filmstrip of camera tiles sits to the right of the content.
    cs(&c.h.app).set_filmstrip_pos("right".into());
    let strip = only(&c, "Filmstrip").expect("the filmstrip beside the share");
    let content = only(&c, "ContentStage").expect("the content stage");
    assert!(
        strip.size().width > 1.0,
        "the strip has width: {}",
        strip.size().width
    );
    assert!(
        content.absolute_position().x + content.size().width <= strip.absolute_position().x + 1.0,
        "the content stage ({}..{}) is left of the strip ({})",
        content.absolute_position().x,
        content.absolute_position().x + content.size().width,
        strip.absolute_position().x
    );
    assert!(
        !tiles(&c).is_empty(),
        "the strip holds camera tiles, not the share"
    );

    // Bottom: the strip is under the content.
    cs(&c.h.app).set_filmstrip_pos("bottom".into());
    let strip = only(&c, "Filmstrip").expect("the filmstrip under the share");
    let content = only(&c, "ContentStage").expect("the content stage");
    assert!(strip.size().width > 1.0 && strip.size().height > 1.0);
    assert!(
        content.absolute_position().y + content.size().height <= strip.absolute_position().y + 1.0,
        "the content stage is above the bottom strip"
    );

    // Hidden: no filmstrip at all.
    cs(&c.h.app).set_filmstrip_pos("hidden".into());
    assert!(only(&c, "Filmstrip").is_none(), "the filmstrip is hidden");
}

/// The normalized point (0..1) a remote-control "move" command carries.
fn last_move(c: &CallHarness) -> (f32, f32) {
    let sent = c.sent();
    let line = sent
        .iter()
        .rev()
        .find(|l| l.starts_with("control-input move "))
        .unwrap_or_else(|| panic!("no move command in {sent:?}"));
    let rest = line.trim_start_matches("control-input move ");
    let mut it = rest.split(' ');
    (
        it.next().unwrap().parse().unwrap(),
        it.next().unwrap().parse().unwrap(),
    )
}

/// A connected call controlling Ada's shared screen, with the people in a right-hand filmstrip so
/// the content region is shrunk.
fn controlling_a_shrunk_share(c: &CallHarness) {
    c.connected();
    view_roster(c);
    let s = cs(&c.h.app);
    s.set_filmstrip_pos("right".into());
    s.set_view_mode("content".into());
    // Through the call, not the store: every command the window sends pushes the call's state
    // back, which would drop a presenter or control mode set on the store alone.
    c.fake.emit(Event::Presenter("Ada Lovelace".into()));
    c.fake.emit(Event::Control {
        mode: "controlling",
        name: "Ada Lovelace".into(),
    });
    s.set_content_video(slint::Image::from_rgb8(slint::SharedPixelBuffer::<
        slint::Rgb8Pixel,
    >::new(160, 90)));
    s.set_has_content(true);
    assert_eq!(s.get_control_mode(), "controlling");
}

#[test]
fn the_content_pointer_mapping_still_maps_after_the_stage_shrinks() {
    let c = CallHarness::new();
    controlling_a_shrunk_share(&c);
    // The letterboxed share, inside the shrunk content region.
    let shot = ElementHandle::find_by_accessible_label(&c.h.app, "Ada Lovelace's shared screen")
        .next()
        .expect("the shared screen");
    let (at, size) = (shot.absolute_position(), shot.size());
    // The centre of the drawn picture is the centre of the content region whatever its size, so
    // controlling there maps to (0.5, 0.5).
    let centre = slint::LogicalPosition::new(at.x + size.width / 2., at.y + size.height / 2.);
    c.h.app
        .window()
        .dispatch_event(WindowEvent::PointerMoved { position: centre });
    let (nx, ny) = last_move(&c);
    assert!(
        (nx - 0.5).abs() < 0.02 && (ny - 0.5).abs() < 0.02,
        "the centre maps to (0.5, 0.5), got ({nx}, {ny})"
    );
}

#[test]
fn full_screen_toggles_from_the_view_menu_and_esc_leaves_it() {
    let c = CallHarness::new();
    c.connected();
    assert!(!cs(&c.h.app).get_fullscreen());

    click(&c.button("View"));
    click(&view_item(&c, "Full screen"));
    assert!(
        cs(&c.h.app).get_fullscreen(),
        "the View menu enters full screen"
    );
    assert_eq!(cs(&c.h.app).get_menu(), "", "picking closes the menu");
    // The floating controls' Exit leaves it, and so does Esc.
    assert!(c.shows("Exit full screen"));
    key(&c.h.app, Key::Escape, true);
    key(&c.h.app, Key::Escape, false);
    assert!(!cs(&c.h.app).get_fullscreen(), "Esc leaves full screen");
}

#[test]
fn leaving_a_call_leaves_full_screen() {
    let c = CallHarness::new();
    c.connected();
    cs(&c.h.app).set_fullscreen(true);
    click(&c.button("Leave"));
    assert_eq!(c.phase(), "ended");
    assert!(
        !cs(&c.h.app).get_fullscreen(),
        "the call ended, so full screen is off"
    );
}

/// Presses a chord: the modifiers, then the key, then releases them (like the window delivers it).
fn call_chord(c: &CallHarness, mods: &[Key], text: &str) {
    for m in mods {
        key(&c.h.app, *m, true);
    }
    key(&c.h.app, text, true);
    key(&c.h.app, text, false);
    for m in mods.iter().rev() {
        key(&c.h.app, *m, false);
    }
}

#[test]
fn in_call_keyboard_shortcuts_drive_the_call() {
    let c = CallHarness::new();
    c.connected();
    c.fake.emit(Event::Camera {
        available: true,
        on: false,
    });
    c.fake.emit(Event::Share {
        available: true,
        sharing: false,
    });
    let ctrl_shift = [Key::Control, Key::Shift];

    // Ctrl+Shift+M mutes and unmutes, like the Mute button.
    call_chord(&c, &ctrl_shift, "m");
    assert!(cs(&c.h.app).get_muted());
    call_chord(&c, &ctrl_shift, "m");
    assert!(!cs(&c.h.app).get_muted());

    // Ctrl+Shift+O asks the camera on; Ctrl+Shift+K raises the hand.
    call_chord(&c, &ctrl_shift, "o");
    assert_eq!(c.fake.calls().last().unwrap(), "camera on");
    call_chord(&c, &ctrl_shift, "k");
    assert!(cs(&c.h.app).get_hand());

    // Ctrl+Shift+E asks the screen share.
    call_chord(&c, &ctrl_shift, "e");
    assert_eq!(c.fake.calls().last().unwrap(), "share on");

    // Ctrl+Shift+H leaves the call.
    call_chord(&c, &ctrl_shift, "h");
    assert_eq!(c.phase(), "ended");
}

/// The "Leave the meeting?" card's Leave or Cancel.
fn leave_card(c: &CallHarness, id: &str) -> Option<ElementHandle> {
    ElementHandle::find_by_element_id(&c.h.app, &format!("LeaveConfirm::{id}")).next()
}

/// Settings > General > Meetings "Ask me to confirm when I leave a meeting": on, a meeting's Leave
/// and Ctrl+Shift+H ask first; Cancel and Esc keep the meeting, the card's Leave leaves.
#[test]
fn with_confirm_leave_on_leaving_a_meeting_asks_first() {
    let c = CallHarness::new();
    c.connected();
    c.h.app
        .global::<crate::SettingsStore>()
        .set_confirm_leave(true);

    click(&c.button("Leave"));
    assert!(c.shows("Leave the meeting?"));
    assert_eq!(c.phase(), "connected", "nothing was left yet");
    click(&leave_card(&c, "no").expect("Cancel"));
    assert!(!c.shows("Leave the meeting?"));
    assert_eq!(c.phase(), "connected");

    let ctrl_shift = [Key::Control, Key::Shift];
    call_chord(&c, &ctrl_shift, "h");
    assert!(c.shows("Leave the meeting?"), "the chord asks too");
    key(&c.h.app, Key::Escape, true);
    key(&c.h.app, Key::Escape, false);
    assert!(!c.shows("Leave the meeting?"));
    assert_eq!(c.phase(), "connected");

    call_chord(&c, &ctrl_shift, "h");
    click(&leave_card(&c, "yes").expect("the card's Leave"));
    assert_eq!(c.fake.calls().last().unwrap(), "leave");
    assert_eq!(c.phase(), "ended");
}

/// Off (the default), Leave leaves at once; a call that is not a meeting never asks.
#[test]
fn leave_asks_only_for_a_meeting_with_the_setting_on() {
    let c = CallHarness::new();
    c.connected();
    click(&c.button("Leave"));
    assert!(leave_card(&c, "yes").is_none());
    assert_eq!(c.phase(), "ended");

    let c = CallHarness::new();
    c.connected();
    c.h.app
        .global::<crate::SettingsStore>()
        .set_confirm_leave(true);
    cs(&c.h.app).set_kind("direct".into());
    click(&c.button("Leave"));
    assert!(leave_card(&c, "yes").is_none(), "only a meeting asks");
    assert_eq!(c.phase(), "ended");
}

#[test]
fn call_chords_fire_even_while_controlling_a_shared_screen() {
    // The shared-screen FocusScope forwards keys to the presenter, but only the Ctrl+Shift chords
    // are taken for the call; a plain key still reaches the presenter.
    let c = CallHarness::new();
    controlling_a_shrunk_share(&c);

    // A plain key goes to the presenter and does not touch the call controls.
    call_chord(&c, &[], "a");
    assert!(!cs(&c.h.app).get_muted(), "a plain key does not mute");
    assert!(
        c.sent().iter().any(|l| l == "control-input key-down a"),
        "the plain key reached the presenter: {:?}",
        c.sent()
    );

    // Ctrl+Shift+M still toggles mute while the shared-screen scope has the keys.
    call_chord(&c, &[Key::Control, Key::Shift], "m");
    assert!(
        cs(&c.h.app).get_muted(),
        "the chord mutes even while controlling"
    );

    // Control ends: the shared-screen scope goes with the focus, and the chords still work.
    c.fake.emit(Event::Control {
        mode: "",
        name: String::new(),
    });
    call_chord(&c, &[Key::Control, Key::Shift], "m");
    assert!(
        !cs(&c.h.app).get_muted(),
        "the chord unmutes after control ends"
    );
}
