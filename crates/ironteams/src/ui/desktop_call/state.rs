//! The desktop call window's rules, pure and free of Slint: when it shows (`float_state`), what
//! it shows (`choose`, with the speaker `Dwell`), whether the system can have it (`capable`),
//! the off switch (`desktop_call_switch`) and where it opens (`place`, `top_right`). Components 1 and 2
//! of docs/designs/desktop-call-window.md.

use crate::backend::settings::CallWindowPlace;
use crate::desktop_cards::geometry::{MARGIN, Rect, work_area};
use crate::desktop_cards::select::Os;
use crate::window_watch::Mode;
use std::ffi::OsStr;
use std::time::{Duration, Instant};

/// How long a new speaker must lead before the window switches to them.
pub const DWELL: Duration = Duration::from_millis(2500);
/// How long "Call ended" stays after the call ends while the window was showing.
pub const ENDED_FOR: Duration = Duration::from_secs(3);
/// How long the main window goes without the keyboard focus before the window shows: a quick look
/// at another window and back opens nothing.
pub const LEFT_AFTER: Duration = Duration::from_millis(700);

/// Everything the show rule and the content choice read. The UI thread fills it from the main
/// window's mode, `CallStore` and the window's own latches.
#[derive(Debug, Clone)]
pub struct FloatInputs<'a> {
    /// The main window's state; `None` before the first read or without the watch (counts as in
    /// sight).
    pub mode: Option<Mode>,
    /// The main window has had no keyboard focus for `LEFT_AFTER`. Only the main window's focus
    /// counts, not a pop-out's nor the call window's own.
    pub left: bool,
    /// `CallStore.phase`.
    pub phase: &'a str,
    /// `CallStore.held`.
    pub held: bool,
    /// The setting, and `IRONTEAMS_DESKTOP_CALL` not turning it off.
    pub setting_on: bool,
    /// Hide (or a window-manager close) was used and the call stage has not been seen since
    /// (`stage_seen`).
    pub dismissed: bool,
    /// The window failed to open during this call.
    pub failed: bool,
    /// The main window can have a desktop window (`capable`).
    pub capable: bool,
    /// The call ended less than `ENDED_FOR` ago while the window was showing.
    pub ending: bool,
    /// Linux: the window cannot leave itself out of the user's own share.
    pub linux: bool,
    /// `CallStore.sharing`: the user shares a screen or a window.
    pub own_sharing: bool,
    /// Someone else shares (a presenter is named or a shared picture arrives).
    pub others_share: bool,
    /// The name of whoever presents.
    pub presenter: &'a str,
    /// The share pop-out window is open (it shows the share already).
    pub share_popout_open: bool,
}

/// The main window is minimized or closed to the tray.
pub fn out_of_sight(mode: Option<Mode>) -> bool {
    matches!(mode, Some(Mode::Minimized | Mode::Hidden))
}

/// Whether the user sees the call stage, which lets a window they hid come back later: the main
/// window has the focus, is in sight and shows the stage, not the floating call (`mini`).
pub fn stage_seen(mode: Option<Mode>, focused: bool, mini: bool) -> bool {
    focused && !out_of_sight(mode) && !mini
}

/// Whether the window shows: the user left the main window (it is out of sight, or lost the focus
/// for `LEFT_AFTER`), the call is in the lobby, connected or reconnecting (on hold or not), or it ended less than `ENDED_FOR` ago while the
/// window was showing; the setting is on, nothing dismissed or failed it, and the system can
/// have it. Pre-join, connecting and ringing never open it.
pub fn float_state(i: &FloatInputs) -> bool {
    let away = out_of_sight(i.mode) || i.left;
    let call_on = matches!(i.phase, "lobby" | "connected" | "reconnecting") || i.ending;
    away && call_on && i.setting_on && !i.dismissed && !i.failed && i.capable
}

/// What the window shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// "Waiting to be let in".
    Lobby,
    /// "Call ended".
    Ended,
    /// The tiles under the "On hold" bar, without a camera.
    Held,
    /// Linux, the user shares: "You are sharing", no faces and no video.
    Bar,
    /// Someone else's shared screen, labelled "<presenter> is presenting".
    Share { presenter: String },
    /// A person: their video when `video`, else their photo or initials. An empty `mri` means
    /// nobody is known (an avatar with no identity).
    Person { mri: String, video: bool },
}

/// The first rule that matches decides: lobby, ended, own share on Linux (the bar, before every
/// rule that can show a face), held, someone else's share unless it is popped out, else the
/// `person` the dwell picked (their MRI and whether their camera sends).
pub fn choose(i: &FloatInputs, person: Option<(&str, bool)>) -> Shown {
    if i.phase == "lobby" {
        Shown::Lobby
    } else if i.ending {
        Shown::Ended
    } else if i.linux && i.own_sharing {
        Shown::Bar
    } else if i.held {
        Shown::Held
    } else if i.others_share && !i.share_popout_open {
        Shown::Share {
            presenter: i.presenter.to_string(),
        }
    } else {
        let (mri, video) = person.unwrap_or(("", false));
        Shown::Person {
            mri: mri.to_string(),
            video,
        }
    }
}

/// Which person the window shows. The list is `CallStore.mini-people` (latest speaker first; the
/// user when alone). A new first entry replaces the shown person only after it has led for
/// `DWELL`, or at once when nobody is shown yet or the shown person left the call.
#[derive(Debug, Default)]
pub struct Dwell {
    shown: Option<String>,
    /// The first entry of the list and when it started leading.
    leader: Option<(String, Instant)>,
}

impl Dwell {
    /// The person to show for these people (MRIs, latest speaker first) at `now`; `None` while
    /// the list is empty.
    pub fn pick(&mut self, people: &[&str], now: Instant) -> Option<String> {
        let Some(&first) = people.first() else {
            self.shown = None;
            self.leader = None;
            return None;
        };
        let gone = self.shown.as_deref().is_none_or(|s| !people.contains(&s));
        if gone || self.shown.as_deref() == Some(first) {
            self.shown = Some(first.to_string());
            self.leader = None;
        } else {
            let since = match &self.leader {
                Some((l, t)) if l == first => *t,
                _ => now,
            };
            if now.saturating_duration_since(since) >= DWELL {
                self.shown = Some(first.to_string());
                self.leader = None;
            } else {
                self.leader = Some((first.to_string(), since));
            }
        }
        self.shown.clone()
    }
}

/// Whether the main window can have a desktop window: always on Windows and macOS; on Linux
/// only when the main window runs on X11 (an X11 session, or XWayland), because a native
/// Wayland window cannot stay on top. Other systems are not offered.
pub fn capable(os: Os, main_on_x11: bool) -> bool {
    match os {
        Os::Windows | Os::Mac => true,
        Os::Linux => main_on_x11,
        Os::Other => false,
    }
}

/// `IRONTEAMS_DESKTOP_CALL`: `off`, `0`, `false` or `no` (any case) turn the window off for the
/// run; unset or anything else leaves it on.
pub fn desktop_call_switch(v: Option<&OsStr>) -> bool {
    let off = v.and_then(OsStr::to_str).is_some_and(|v| {
        ["off", "0", "false", "no"]
            .iter()
            .any(|o| v.eq_ignore_ascii_case(o))
    });
    !off
}

/// The top-left corner of a window of `size` in the top-right corner of `area` (the work area
/// of the primary monitor), `margin` from its top and right edges. Physical pixels.
pub fn top_right(area: Rect, size: (u32, u32), margin: u32) -> (i32, i32) {
    (
        area.x + area.w as i32 - size.0 as i32 - margin as i32,
        area.y + margin as i32,
    )
}

/// A monitor: its name, its rectangle in physical pixels of the whole desktop, and its scale.
#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    pub name: String,
    pub area: Rect,
    pub scale: f64,
}

/// Where a window of `size` (logical) opens, physical pixels: where the user left it (`saved`),
/// moved in so that all of it lies on that monitor; without a saved place, or with its monitor
/// gone, the top right of `home`. `None`, with no monitor known: the window manager decides.
pub fn place(
    saved: Option<&CallWindowPlace>,
    screens: &[Screen],
    home: Option<&Screen>,
    size: (u32, u32),
    os: Os,
) -> Option<(i32, i32)> {
    let px = |l: u32, s: &Screen| (f64::from(l) * s.scale).round() as u32;
    if let Some(p) = saved
        && let Some(s) = screens.iter().find(|s| s.name == p.monitor)
    {
        let within = |at: i32, start: i32, room: u32, len: u32| {
            at.min(start + room as i32 - len as i32).max(start)
        };
        return Some((
            within(p.x, s.area.x, s.area.w, px(size.0, s)),
            within(p.y, s.area.y, s.area.h, px(size.1, s)),
        ));
    }
    let s = home?;
    Some(top_right(
        work_area(s.area, s.scale, os),
        (px(size.0, s), px(size.1, s)),
        px(MARGIN, s),
    ))
}

/// The place to save for a window that lies at `window`: its corner, on the monitor that holds
/// most of it. `None` when it is on none.
pub fn place_of(window: Rect, screens: &[Screen]) -> Option<CallWindowPlace> {
    let shared = |a: i32, a_len: u32, b: i32, b_len: u32| {
        i64::from((a + a_len as i32).min(b + b_len as i32) - a.max(b)).max(0)
    };
    screens
        .iter()
        .map(|s| {
            let w = shared(window.x, window.w, s.area.x, s.area.w);
            let h = shared(window.y, window.h, s.area.y, s.area.h);
            (w * h, s)
        })
        .filter(|(on, _)| *on > 0)
        .max_by_key(|(on, _)| *on)
        .map(|(_, s)| CallWindowPlace {
            monitor: s.name.clone(),
            x: window.x,
            y: window.y,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (360, 280);

    /// A laptop, and a monitor to its left at twice the scale.
    fn two_screens() -> [Screen; 2] {
        let area = |x, w, h| Rect { x, y: 0, w, h };
        [
            Screen {
                name: "eDP-1".into(),
                area: area(0, 1920, 1080),
                scale: 1.0,
            },
            Screen {
                name: "DP 1".into(),
                area: area(-3840, 3840, 2160),
                scale: 2.0,
            },
        ]
    }

    fn spot(monitor: &str, x: i32, y: i32) -> CallWindowPlace {
        CallWindowPlace {
            monitor: monitor.into(),
            x,
            y,
        }
    }

    fn placed(saved: Option<&CallWindowPlace>) -> Option<(i32, i32)> {
        let s = two_screens();
        place(saved, &s, Some(&s[0]), SIZE, Os::Linux)
    }

    // ---- place -------------------------------------------------------------------------

    #[test]
    fn it_opens_where_it_was_left_on_any_monitor() {
        assert_eq!(placed(Some(&spot("eDP-1", 40, 500))), Some((40, 500)));
        assert_eq!(placed(Some(&spot("DP 1", -3000, 700))), Some((-3000, 700)));
    }

    #[test]
    fn a_place_partly_off_its_monitor_is_moved_in() {
        assert_eq!(placed(Some(&spot("eDP-1", 1900, 1070))), Some((1560, 800)));
        assert_eq!(placed(Some(&spot("eDP-1", -200, -30))), Some((0, 0)));
        // At twice the scale the window is 720 x 560.
        assert_eq!(placed(Some(&spot("DP 1", -100, 2100))), Some((-720, 1600)));
    }

    #[test]
    fn without_a_place_or_with_its_monitor_gone_it_opens_top_right_of_home() {
        assert_eq!(placed(None), Some((1544, 16)));
        assert_eq!(placed(Some(&spot("HDMI-1", 40, 500))), Some((1544, 16)));
        let s = two_screens();
        assert_eq!(
            place(None, &s, Some(&s[1]), SIZE, Os::Linux),
            Some((-752, 32)),
            "at twice the scale"
        );
        assert_eq!(place(None, &[], None, SIZE, Os::Linux), None);
    }

    #[test]
    fn a_window_larger_than_its_monitor_keeps_its_corner_on_it() {
        let s = [Screen {
            name: "small".into(),
            area: Rect {
                x: 100,
                y: 0,
                w: 320,
                h: 200,
            },
            scale: 1.0,
        }];
        let p = place(Some(&spot("small", 300, 90)), &s, None, SIZE, Os::Linux);
        assert_eq!(p, Some((100, 0)));
    }

    #[test]
    fn the_saved_monitor_is_the_one_that_holds_most_of_the_window() {
        let s = two_screens();
        let window = |x, y| Rect {
            x,
            y,
            w: 360,
            h: 280,
        };
        assert_eq!(place_of(window(10, 20), &s), Some(spot("eDP-1", 10, 20)));
        assert_eq!(
            place_of(window(-100, 20), &s),
            Some(spot("eDP-1", -100, 20))
        );
        assert_eq!(place_of(window(-300, 20), &s), Some(spot("DP 1", -300, 20)));
        assert_eq!(place_of(window(5000, 20), &s), None, "on no monitor");
    }

    /// A window that shows: minimized, connected, everything allowed, nobody shares.
    fn base() -> FloatInputs<'static> {
        FloatInputs {
            mode: Some(Mode::Minimized),
            left: false,
            phase: "connected",
            held: false,
            setting_on: true,
            dismissed: false,
            failed: false,
            capable: true,
            ending: false,
            linux: true,
            own_sharing: false,
            others_share: false,
            presenter: "",
            share_popout_open: false,
        }
    }

    #[test]
    fn the_timings() {
        assert_eq!(LEFT_AFTER, Duration::from_millis(700));
        assert_eq!(DWELL, Duration::from_millis(2500));
        assert_eq!(ENDED_FOR, Duration::from_secs(3));
    }

    // ---- float_state ------------------------------------------------------------------

    #[test]
    fn show_rule_by_mode_and_phase() {
        // Modes in the order None, Visible, Minimized, Hidden.
        let table: [(&str, [bool; 4]); 7] = [
            ("", [false, false, false, false]),
            ("prejoin", [false, false, false, false]),
            ("connecting", [false, false, false, false]),
            ("lobby", [false, false, true, true]),
            ("connected", [false, false, true, true]),
            ("reconnecting", [false, false, true, true]),
            ("ended", [false, false, false, false]),
        ];
        let modes = [
            None,
            Some(Mode::Visible),
            Some(Mode::Minimized),
            Some(Mode::Hidden),
        ];
        for (phase, expected) in table {
            for (mode, want) in modes.into_iter().zip(expected) {
                let i = FloatInputs {
                    mode,
                    phase,
                    ..base()
                };
                assert_eq!(float_state(&i), want, "phase {phase:?}, mode {mode:?}");
            }
        }
    }

    #[test]
    fn show_rule_a_main_window_in_sight_without_the_focus() {
        for (phase, want) in [
            ("", false),
            ("prejoin", false),
            ("connecting", false),
            ("lobby", true),
            ("connected", true),
            ("reconnecting", true),
            ("ended", false),
        ] {
            let i = FloatInputs {
                mode: Some(Mode::Visible),
                left: true,
                phase,
                ..base()
            };
            assert_eq!(float_state(&i), want, "{phase:?}");
            assert!(!float_state(&FloatInputs { left: false, ..i }));
        }
        let hidden = FloatInputs {
            mode: Some(Mode::Visible),
            left: true,
            dismissed: true,
            ..base()
        };
        assert!(!float_state(&hidden), "Hide wins");
    }

    #[test]
    fn stage_seen_needs_the_focus_the_window_in_sight_and_the_stage() {
        let table = [
            (Some(Mode::Visible), true, false, true),
            (None, true, false, true),
            (Some(Mode::Visible), false, false, false),
            (Some(Mode::Visible), true, true, false),
            (Some(Mode::Minimized), true, false, false),
            (Some(Mode::Hidden), true, false, false),
        ];
        for (mode, focused, mini, want) in table {
            assert_eq!(
                stage_seen(mode, focused, mini),
                want,
                "{mode:?}, focused {focused}, floating call {mini}"
            );
        }
    }

    #[test]
    fn show_rule_base_case_shows() {
        assert!(float_state(&base()));
    }

    #[test]
    fn show_rule_held_does_not_matter() {
        for phase in ["lobby", "connected", "reconnecting"] {
            let i = FloatInputs {
                phase,
                held: true,
                ..base()
            };
            assert!(float_state(&i), "held in {phase}");
        }
    }

    #[test]
    fn show_rule_each_blocker_closes_it() {
        let blocked = [
            (
                "setting off",
                FloatInputs {
                    setting_on: false,
                    ..base()
                },
            ),
            (
                "dismissed",
                FloatInputs {
                    dismissed: true,
                    ..base()
                },
            ),
            (
                "failed",
                FloatInputs {
                    failed: true,
                    ..base()
                },
            ),
            (
                "not capable",
                FloatInputs {
                    capable: false,
                    ..base()
                },
            ),
        ];
        for (name, i) in blocked {
            assert!(!float_state(&i), "{name}");
        }
    }

    #[test]
    fn show_rule_other_inputs_do_not_matter() {
        let i = FloatInputs {
            linux: false,
            own_sharing: true,
            others_share: true,
            presenter: "Sara",
            share_popout_open: true,
            ..base()
        };
        assert!(float_state(&i));
    }

    #[test]
    fn show_rule_ending_keeps_it_after_the_call_ended() {
        let ended = |mode, ending| FloatInputs {
            mode,
            phase: "ended",
            ending,
            ..base()
        };
        // Within 3 s of the end, out of sight: stays (minimized and hidden alike).
        assert!(float_state(&ended(Some(Mode::Minimized), true)));
        assert!(float_state(&ended(Some(Mode::Hidden), true)));
        // Restoring the main window closes it at once; so does no mode at all.
        assert!(!float_state(&ended(Some(Mode::Visible), true)));
        assert!(!float_state(&ended(None, true)));
        // Ended and not ending (the 3 s are over, or it was not showing): closed.
        assert!(!float_state(&ended(Some(Mode::Minimized), false)));
        assert!(!float_state(&ended(Some(Mode::Hidden), false)));
    }

    #[test]
    fn show_rule_ending_still_needs_the_setting_and_a_capable_window() {
        let ending = FloatInputs {
            phase: "ended",
            ending: true,
            ..base()
        };
        assert!(float_state(&ending));
        assert!(!float_state(&FloatInputs {
            setting_on: false,
            ..ending.clone()
        }));
        assert!(!float_state(&FloatInputs {
            capable: false,
            ..ending.clone()
        }));
        assert!(!float_state(&FloatInputs {
            failed: true,
            ..ending.clone()
        }));
        assert!(!float_state(&FloatInputs {
            dismissed: true,
            ..ending
        }));
    }

    // ---- choose -----------------------------------------------------------------------

    fn person(mri: &str, video: bool) -> Shown {
        Shown::Person {
            mri: mri.to_string(),
            video,
        }
    }

    fn share(presenter: &str) -> Shown {
        Shown::Share {
            presenter: presenter.to_string(),
        }
    }

    const SARA: Option<(&str, bool)> = Some(("8:orgid:sara", true));

    #[test]
    fn content_lobby_comes_first() {
        let i = FloatInputs {
            phase: "lobby",
            ending: true,
            linux: true,
            own_sharing: true,
            held: true,
            others_share: true,
            presenter: "Omar",
            ..base()
        };
        assert_eq!(choose(&i, SARA), Shown::Lobby);
    }

    #[test]
    fn content_ended_beats_everything_but_the_lobby() {
        let i = FloatInputs {
            phase: "ended",
            ending: true,
            linux: true,
            own_sharing: true,
            held: true,
            others_share: true,
            presenter: "Omar",
            ..base()
        };
        assert_eq!(choose(&i, SARA), Shown::Ended);
    }

    #[test]
    fn content_own_share_on_linux_is_the_bar() {
        let i = FloatInputs {
            own_sharing: true,
            ..base()
        };
        assert_eq!(choose(&i, SARA), Shown::Bar);
        // Before every rule that can show a face: held, someone else's share, a person.
        let busy = FloatInputs {
            held: true,
            others_share: true,
            presenter: "Omar",
            ..i
        };
        assert_eq!(choose(&busy, SARA), Shown::Bar);
        assert_eq!(choose(&busy, None), Shown::Bar);
    }

    #[test]
    fn content_own_share_on_linux_while_held_is_the_bar() {
        let i = FloatInputs {
            own_sharing: true,
            held: true,
            ..base()
        };
        assert_eq!(choose(&i, SARA), Shown::Bar);
    }

    #[test]
    fn content_own_share_off_linux_shows_the_content_as_usual() {
        let own = FloatInputs {
            linux: false,
            own_sharing: true,
            ..base()
        };
        assert_eq!(choose(&own, SARA), person("8:orgid:sara", true));
        let held = FloatInputs {
            held: true,
            ..own.clone()
        };
        assert_eq!(choose(&held, SARA), Shown::Held);
        let theirs = FloatInputs {
            others_share: true,
            presenter: "Omar",
            ..own
        };
        assert_eq!(choose(&theirs, SARA), share("Omar"));
    }

    #[test]
    fn content_held_beats_a_share_and_a_person() {
        let i = FloatInputs {
            held: true,
            others_share: true,
            presenter: "Omar",
            ..base()
        };
        assert_eq!(choose(&i, SARA), Shown::Held);
        assert_eq!(choose(&i, None), Shown::Held);
    }

    #[test]
    fn content_someone_elses_share_with_the_popout_closed_and_open() {
        let closed = FloatInputs {
            others_share: true,
            presenter: "Omar",
            ..base()
        };
        assert_eq!(choose(&closed, SARA), share("Omar"));
        let open = FloatInputs {
            share_popout_open: true,
            ..closed
        };
        assert_eq!(
            choose(&open, SARA),
            person("8:orgid:sara", true),
            "the pop-out shows it; the window keeps the speaker"
        );
    }

    #[test]
    fn content_a_person_with_and_without_video() {
        assert_eq!(choose(&base(), SARA), person("8:orgid:sara", true));
        assert_eq!(
            choose(&base(), Some(("8:orgid:omar", false))),
            person("8:orgid:omar", false)
        );
    }

    #[test]
    fn content_nobody_known_is_an_empty_person() {
        assert_eq!(choose(&base(), None), person("", false));
    }

    #[test]
    fn content_reconnecting_keeps_the_content() {
        let i = FloatInputs {
            phase: "reconnecting",
            ..base()
        };
        assert_eq!(choose(&i, SARA), person("8:orgid:sara", true));
        let sharing = FloatInputs {
            others_share: true,
            presenter: "Omar",
            ..i
        };
        assert_eq!(choose(&sharing, SARA), share("Omar"));
    }

    // ---- Dwell ------------------------------------------------------------------------

    fn at(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    #[test]
    fn dwell_shows_the_first_person_at_once_when_nobody_is_shown() {
        let t0 = Instant::now();
        let mut d = Dwell::default();
        assert_eq!(d.pick(&["a", "b"], t0).as_deref(), Some("a"));
    }

    #[test]
    fn dwell_no_people_shows_nobody() {
        let t0 = Instant::now();
        let mut d = Dwell::default();
        assert_eq!(d.pick(&[], t0), None);
        // And the next person is shown at once, not after a dwell.
        assert_eq!(d.pick(&["a"], at(t0, 10)).as_deref(), Some("a"));
        assert_eq!(d.pick(&[], at(t0, 20)), None);
    }

    #[test]
    fn dwell_a_new_speaker_waits_for_2_5_seconds() {
        let t0 = Instant::now();
        let mut d = Dwell::default();
        d.pick(&["a", "b"], t0);
        // b leads from t0 + 100 ms.
        assert_eq!(d.pick(&["b", "a"], at(t0, 100)).as_deref(), Some("a"));
        assert_eq!(d.pick(&["b", "a"], at(t0, 1000)).as_deref(), Some("a"));
        assert_eq!(
            d.pick(&["b", "a"], at(t0, 100 + 2499)).as_deref(),
            Some("a"),
            "one millisecond short"
        );
        assert_eq!(
            d.pick(&["b", "a"], at(t0, 100 + 2500)).as_deref(),
            Some("b"),
            "exactly 2.5 s"
        );
        // And it stays on b.
        assert_eq!(d.pick(&["b", "a"], at(t0, 10_000)).as_deref(), Some("b"));
    }

    #[test]
    fn dwell_a_speaker_who_loses_the_lead_starts_over() {
        let t0 = Instant::now();
        let mut d = Dwell::default();
        d.pick(&["a", "b"], t0);
        d.pick(&["b", "a"], at(t0, 100)); // b starts leading
        d.pick(&["a", "b"], at(t0, 2000)); // a leads again: b's lead is forgotten
        // b leads again at 2100: the 2.5 s count from here, not from 100.
        assert_eq!(d.pick(&["b", "a"], at(t0, 2100)).as_deref(), Some("a"));
        assert_eq!(
            d.pick(&["b", "a"], at(t0, 2100 + 2499)).as_deref(),
            Some("a")
        );
        assert_eq!(
            d.pick(&["b", "a"], at(t0, 2100 + 2500)).as_deref(),
            Some("b")
        );
    }

    #[test]
    fn dwell_a_third_speaker_restarts_the_count() {
        let t0 = Instant::now();
        let mut d = Dwell::default();
        d.pick(&["a", "b", "c"], t0);
        d.pick(&["b", "a", "c"], at(t0, 100));
        // c takes the lead at 2000: its 2.5 s run from 2000.
        assert_eq!(d.pick(&["c", "b", "a"], at(t0, 2000)).as_deref(), Some("a"));
        assert_eq!(
            d.pick(&["c", "b", "a"], at(t0, 2000 + 2499)).as_deref(),
            Some("a")
        );
        assert_eq!(
            d.pick(&["c", "b", "a"], at(t0, 2000 + 2500)).as_deref(),
            Some("c")
        );
    }

    #[test]
    fn dwell_the_shown_person_leaving_switches_at_once() {
        let t0 = Instant::now();
        let mut d = Dwell::default();
        d.pick(&["a", "b", "c"], t0);
        assert_eq!(d.pick(&["b", "c"], at(t0, 50)).as_deref(), Some("b"));
    }

    #[test]
    fn dwell_the_shown_person_leaving_clears_a_pending_leader() {
        let t0 = Instant::now();
        let mut d = Dwell::default();
        d.pick(&["a", "b", "c"], t0);
        d.pick(&["b", "a", "c"], at(t0, 100)); // b pending
        // a leaves: b is shown at once, and c leading later has its own full dwell.
        assert_eq!(d.pick(&["b", "c"], at(t0, 200)).as_deref(), Some("b"));
        assert_eq!(d.pick(&["c", "b"], at(t0, 300)).as_deref(), Some("b"));
        assert_eq!(
            d.pick(&["c", "b"], at(t0, 300 + 2500)).as_deref(),
            Some("c")
        );
    }

    #[test]
    fn dwell_the_shown_person_stays_while_still_in_the_list() {
        let t0 = Instant::now();
        let mut d = Dwell::default();
        d.pick(&["a"], t0);
        // The user alone first, then others join: the shown person is kept.
        assert_eq!(d.pick(&["a", "b"], at(t0, 5000)).as_deref(), Some("a"));
        assert_eq!(d.pick(&["a"], at(t0, 6000)).as_deref(), Some("a"));
    }

    // ---- capable ----------------------------------------------------------------------

    #[test]
    fn capable_per_os_and_x11() {
        let table = [
            (Os::Windows, false, true),
            (Os::Windows, true, true),
            (Os::Mac, false, true),
            (Os::Mac, true, true),
            (Os::Linux, true, true),
            (Os::Linux, false, false),
            (Os::Other, true, false),
            (Os::Other, false, false),
        ];
        for (os, x11, want) in table {
            assert_eq!(capable(os, x11), want, "{os:?}, main on X11: {x11}");
        }
    }

    // ---- desktop_call_switch ----------------------------------------------------------

    #[test]
    fn switch_values() {
        let table = [
            (None, true),
            (Some(""), true),
            (Some("on"), true),
            (Some("1"), true),
            (Some("true"), true),
            (Some("yes"), true),
            (Some("static"), true),
            (Some("off"), false),
            (Some("OFF"), false),
            (Some("Off"), false),
            (Some("0"), false),
            (Some("false"), false),
            (Some("False"), false),
            (Some("no"), false),
            (Some("NO"), false),
            (Some(" off"), true),
            (Some("offf"), true),
        ];
        for (v, want) in table {
            assert_eq!(
                desktop_call_switch(v.map(OsStr::new)),
                want,
                "IRONTEAMS_DESKTOP_CALL={v:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn switch_a_value_that_is_not_text_leaves_it_on() {
        use std::os::unix::ffi::OsStrExt;
        assert!(desktop_call_switch(Some(OsStr::from_bytes(&[0xff, 0xfe]))));
    }

    // ---- top_right --------------------------------------------------------------------

    const FULL_HD: Rect = Rect {
        x: 0,
        y: 0,
        w: 1920,
        h: 1080,
    };

    #[test]
    fn top_right_of_a_plain_area() {
        assert_eq!(top_right(FULL_HD, (320, 224), 16), (1584, 16));
        assert_eq!(top_right(FULL_HD, (320, 68), 16), (1584, 16), "the bar");
    }

    #[test]
    fn top_right_follows_the_panel_insets_of_each_system() {
        // The margin counts from the work area: nothing is set aside at the top on Linux and
        // Windows, the menu bar (25 px) on macOS.
        for (os, y) in [
            (Os::Linux, 16),
            (Os::Windows, 16),
            (Os::Mac, 25 + 16),
            (Os::Other, 16),
        ] {
            let area = work_area(FULL_HD, 1.0, os);
            assert_eq!(top_right(area, (320, 224), MARGIN), (1584, y), "{os:?}");
        }
    }

    #[test]
    fn top_right_on_a_hidpi_monitor_uses_physical_pixels() {
        // 4K at scale 2: the window is 640x448 physical and the margin 32 physical.
        let monitor = Rect {
            x: 0,
            y: 0,
            w: 3840,
            h: 2160,
        };
        let area = work_area(monitor, 2.0, Os::Mac); // top 50
        assert_eq!(top_right(area, (640, 448), 32), (3840 - 640 - 32, 50 + 32));
        let area = work_area(monitor, 2.0, Os::Linux);
        assert_eq!(top_right(area, (640, 448), 32), (3168, 32));
        // Scale 1.5: 480x336, margin 24.
        let area = work_area(FULL_HD, 1.5, Os::Windows);
        assert_eq!(top_right(area, (480, 336), 24), (1920 - 480 - 24, 24));
    }

    #[test]
    fn top_right_on_a_monitor_that_is_not_at_the_origin() {
        let right = Rect {
            x: 1920,
            y: 0,
            w: 2560,
            h: 1440,
        };
        assert_eq!(top_right(right, (320, 224), 16), (1920 + 2560 - 336, 16));
        // A monitor left of and above the origin has negative coordinates.
        let left = Rect {
            x: -1920,
            y: -200,
            w: 1920,
            h: 1080,
        };
        assert_eq!(top_right(left, (320, 224), 16), (-336, -184));
    }
}
