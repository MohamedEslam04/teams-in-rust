//! The `Shell` global (ui/stores/shell.slint) places the app bar, the chat list, the conversation,
//! the split pane, their dividers and the overlays of the main window. With its Classic defaults
//! every rectangle is where it was before `Shell`: the app bar wide (68 px) or icons only (52 px),
//! the list beside it, the conversation keeping 480 px, one pane below 800 px, and the menus a
//! fixed distance from the window's right edge. In Arabic every one of them is the English one
//! mirrored (`x' = width - x - w`), and the dividers drag the same way toward the conversation.

use super::*;
use crate::backend::MediaCmd;
use crate::{AppsStore, MediaStore, SettingsStore, Shell, SplitStore, TopBarStore};
use i_slint_backend_testing::AccessibleRole;

const HEIGHT: f32 = 800.;
const TOP: f32 = 48.;
const DIVIDER: f32 = 5.;

/// Lets the `changed` handlers of the window run.
fn settle() {
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
}

/// The window `width` wide, the app bar wide or icons only; returns the app bar's width.
fn sized(app: &AppWindow, width: f32, icons: bool) -> f32 {
    app.global::<AppsStore>().set_rail_collapsed(icons);
    app.window().set_size(LogicalSize::new(width, HEIGHT));
    settle();
    let bar = app.global::<AppsStore>().get_rail_width();
    assert_eq!(bar, if icons { 52. } else { 68. });
    bar
}

/// x, y, width and height in window coordinates.
fn rect(e: &ElementHandle) -> [f32; 4] {
    let (p, s) = (e.absolute_position(), e.size());
    [p.x, p.y, s.width, s.height]
}

fn assert_rect(what: &str, got: [f32; 4], want: [f32; 4]) {
    assert!(
        got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.5),
        "{what}: at {got:?}, want {want:?}"
    );
}

fn one(app: &AppWindow, type_name: &str) -> Option<ElementHandle> {
    ElementHandle::find_by_element_type_name(app, type_name).find(|e| e.size().width > 0.)
}

fn labelled(app: &AppWindow, label: &str, role: AccessibleRole) -> Option<ElementHandle> {
    ElementHandle::find_by_accessible_label(app, label).find(|e| e.accessible_role() == Some(role))
}

/// The list width of today's rule: the user's width, narrowed so the conversation keeps 480 px.
fn classic_list(width: f32, bar: f32, user: f32) -> f32 {
    user.min((width - bar - DIVIDER - 480.).max(220.))
}

#[test]
fn the_app_bar_the_list_and_the_conversation_share_the_window() {
    for width in [800., 1280.] {
        for icons in [false, true] {
            let h = Harness::new();
            h.select(BACKEND);
            let bar = sized(&h.app, width, icons);
            let what = format!("{width}px, icons only {icons}");
            let list = classic_list(width, bar, 320.);
            let body = HEIGHT - TOP;
            assert_rect(
                &format!("app bar, {what}"),
                rect(&one(&h.app, "AppRail").expect("the app bar")),
                [0., TOP, bar, body],
            );
            assert_rect(
                &format!("chat list, {what}"),
                rect(&one(&h.app, "Sidebar").expect("the chat list")),
                [bar, TOP, list, body],
            );
            assert_rect(
                &format!("list divider, {what}"),
                rect(
                    &labelled(&h.app, "Chat list width", AccessibleRole::Slider)
                        .expect("the divider"),
                ),
                [bar + list, TOP, DIVIDER, body],
            );
            let conv = one(&h.app, "ChatPaneHeader").expect("the conversation");
            let [x, y, w, _] = rect(&conv);
            assert_rect(
                &format!("conversation, {what}"),
                [x, y, w, 0.],
                [bar + list + DIVIDER, TOP, width - bar - list - DIVIDER, 0.],
            );
            assert!(w >= 480. - 0.5, "{what}: the conversation is {w}px wide");
        }
    }
}

#[test]
fn below_800px_one_pane_shows_and_fills_the_content_area() {
    for width in [640., 799.] {
        for icons in [false, true] {
            let h = Harness::new();
            let bar = sized(&h.app, width, icons);
            let what = format!("{width}px, icons only {icons}");
            let body = HEIGHT - TOP;
            // No chat open: the list has the area alone, with no divider.
            assert_rect(
                &format!("chat list, {what}"),
                rect(&one(&h.app, "Sidebar").expect("the chat list")),
                [bar, TOP, width - bar, body],
            );
            assert!(labelled(&h.app, "Chat list width", AccessibleRole::Slider).is_none());
            // An open chat takes the area.
            h.select(BACKEND);
            let [x, y, w, _] = rect(&one(&h.app, "ChatPaneHeader").expect("the conversation"));
            assert_rect(
                &format!("conversation, {what}"),
                [x, y, w, 0.],
                [bar, TOP, width - bar, 0.],
            );
            assert!(
                one(&h.app, "Sidebar").is_none(),
                "{what}: the list shows beside the chat"
            );
        }
    }
}

#[test]
fn the_conversation_keeps_480px_for_every_list_width() {
    // (default, min, max) of the list width, and the width the user dragged it to (0: never).
    let values = [(320., 220., 600.), (260., 220., 360.), (400., 280., 600.)];
    for width in [800., 1024.] {
        for (default, min, max) in values {
            for user in [0., min, max] {
                let h = Harness::new();
                h.select(BACKEND);
                let shell = h.app.global::<Shell>();
                shell.set_list_default(default);
                shell.set_list_min(min);
                shell.set_list_max(max);
                h.app.set_sidebar_width(user);
                let bar = sized(&h.app, width, false);
                let what = format!("{width}px, list {default}/{min}/{max}, dragged to {user}");
                let want = if user > 0. {
                    user.clamp(min, max)
                } else {
                    default
                };
                let list = rect(&one(&h.app, "Sidebar").expect("the chat list"))[2];
                assert!(
                    (list - want.min((width - bar - DIVIDER - 480.).max(220.))).abs() < 0.5,
                    "{what}: the list is {list}px wide"
                );
                let conv = rect(&one(&h.app, "ChatPaneHeader").expect("the conversation"))[2];
                assert!(
                    conv >= 480. - 0.5,
                    "{what}: the conversation is {conv}px wide"
                );
            }
        }
    }
}

#[test]
fn the_split_pane_shows_only_when_it_fits_and_sits_at_the_end() {
    for (width, fits) in [(960., false), (1280., true)] {
        let h = Harness::new();
        let run = h.runner();
        h.app.global::<MediaStore>().on_command(move |n, a| {
            if let Some(c) = MediaCmd::parse(&n, &a) {
                run(Cmd::Media(c));
            }
        });
        h.select(NOTES);
        let bar = sized(&h.app, width, false);
        h.app
            .global::<MediaStore>()
            .invoke_command("split".into(), BACKEND.into());
        settle();
        let list = classic_list(width, bar, 320.);
        let room = width - bar - list - DIVIDER;
        assert_eq!(h.app.get_split_fits(), fits, "{width}px");
        assert_eq!(room >= 360. + DIVIDER + 300., fits, "{width}px");
        let pane = one(&h.app, "ChatColumn");
        if !fits {
            assert!(pane.is_none(), "{width}px: the split pane shows");
            continue;
        }
        let saved = h.app.global::<SplitStore>().get_width();
        let split = 300f32.max(
            (if saved > 0. {
                saved
            } else {
                (room - DIVIDER) / 2.
            })
            .min(room - DIVIDER - 360.),
        );
        let body = HEIGHT - TOP;
        assert_rect(
            "split pane",
            rect(&pane.expect("the split pane")),
            [width - split, TOP, split, body],
        );
        assert_rect(
            "split divider",
            rect(
                &labelled(&h.app, "Split view width", AccessibleRole::Slider).expect("the divider"),
            ),
            [width - split - DIVIDER, TOP, DIVIDER, body],
        );
        let conv = rect(&one(&h.app, "ChatPaneHeader").expect("the conversation"));
        assert_rect(
            "conversation beside the split pane",
            [conv[0], conv[1], conv[2], 0.],
            [bar + list + DIVIDER, TOP, room - DIVIDER - split, 0.],
        );
    }
}

#[test]
fn settings_and_the_menus_sit_where_classic_had_them() {
    for width in [800., 1280.] {
        for icons in [false, true] {
            let app = app_with_messages(vec![]);
            let bar = sized(&app, width, icons);
            let what = format!("{width}px, icons only {icons}");

            app.global::<SettingsStore>().set_open(true);
            settle();
            assert_rect(
                &format!("Settings, {what}"),
                rect(&one(&app, "SettingsPage").expect("Settings")),
                [bar, TOP, width - bar, HEIGHT - TOP],
            );
            app.global::<SettingsStore>().set_open(false);

            app.global::<TopBarStore>().set_more_open(true);
            settle();
            let [x, y, w, _] = rect(
                &labelled(&app, "Settings and more", AccessibleRole::Groupbox).expect("the … menu"),
            );
            assert_rect(
                &format!("… menu, {what}"),
                [x, y, w, 0.],
                [width - 52. - 260., 46., 260., 0.],
            );
            app.global::<TopBarStore>().set_more_open(false);

            app.global::<SettingsStore>().set_profile_open(true);
            settle();
            let [x, y, w, _] = rect(
                &labelled(&app, "Your profile", AccessibleRole::Groupbox)
                    .expect("the profile menu"),
            );
            assert_rect(
                &format!("profile menu, {what}"),
                [x, y, w, 0.],
                [width - 8. - 230., 46., 230., 0.],
            );
            app.global::<SettingsStore>().set_profile_open(false);

            // The app bar's right click menu opens beside the bar.
            app.global::<AppsStore>().set_menu_fixed("chat".into());
            settle();
            assert!(
                ElementHandle::find_by_element_type_name(&app, "MenuColumn").any(|m| (m
                    .absolute_position()
                    .x
                    - (bar + 4.))
                    .abs()
                    < 0.5),
                "{what}: no app bar menu {}px from the window's left edge",
                bar + 4.
            );
        }
    }
}

#[test]
fn a_press_outside_a_menu_closes_it_and_one_inside_does_not() {
    let app = app_with_messages(vec![]);
    sized(&app, 1280., false);
    let more = || app.global::<TopBarStore>().get_more_open();
    let profile = || app.global::<SettingsStore>().get_profile_open();
    let center = |r: [f32; 4]| LogicalPosition::new(r[0] + r[2] / 2., r[1] + r[3] / 2.);

    app.global::<TopBarStore>().set_more_open(true);
    settle();
    let panel =
        rect(&labelled(&app, "Settings and more", AccessibleRole::Groupbox).expect("the … menu"));
    crate::pointer_pressed(&app, center(panel));
    assert!(more(), "a press inside the … menu closed it");
    crate::pointer_pressed(&app, LogicalPosition::new(panel[0] - 2., panel[1] + 10.));
    assert!(!more(), "a press left of the … menu kept it open");
    app.global::<TopBarStore>().set_more_open(true);
    settle();
    crate::pointer_pressed(
        &app,
        LogicalPosition::new(panel[0] + panel[2] + 2., panel[1] + 10.),
    );
    assert!(!more(), "a press right of the … menu kept it open");

    app.global::<SettingsStore>().set_profile_open(true);
    settle();
    let panel =
        rect(&labelled(&app, "Your profile", AccessibleRole::Groupbox).expect("the profile menu"));
    crate::pointer_pressed(&app, center(panel));
    assert!(profile(), "a press inside the profile menu closed it");
    crate::pointer_pressed(&app, LogicalPosition::new(panel[0] - 2., panel[1] + 10.));
    assert!(!profile(), "a press left of the profile menu kept it open");
    app.global::<SettingsStore>().set_profile_open(true);
    settle();
    crate::pointer_pressed(
        &app,
        LogicalPosition::new(panel[0] + panel[2] + 2., panel[1] + 10.),
    );
    assert!(!profile(), "a press right of the profile menu kept it open");
}

// ---- Arabic: the shell mirrored -----------------------------------------------------------

/// The rectangle `r` mirrored in a window `width` wide.
fn mirrored(r: [f32; 4], width: f32) -> [f32; 4] {
    [width - r[0] - r[2], r[1], r[2], r[3]]
}

fn set_arabic(app: &AppWindow, on: bool) {
    app.global::<crate::Theme>().set_rtl(on);
    settle();
}

/// The panes, the dividers and the top bar's items: what mirrors in Arabic.
fn shell_rects(app: &AppWindow) -> Vec<(&'static str, [f32; 4])> {
    let button = |label: &str| {
        rect(&labelled(app, label, AccessibleRole::Button).unwrap_or_else(|| panic!("{label}")))
    };
    let [x, y, w, _] = rect(&one(app, "ChatPaneHeader").expect("the conversation"));
    vec![
        ("app bar", rect(&one(app, "AppRail").expect("the app bar"))),
        (
            "chat list",
            rect(&one(app, "Sidebar").expect("the chat list")),
        ),
        (
            "list divider",
            rect(&labelled(app, "Chat list width", AccessibleRole::Slider).expect("the divider")),
        ),
        // Its header: the conversation's x and width (its height follows its content).
        ("conversation", [x, y, w, 0.]),
        (
            "Back and Forward",
            rect(&one(app, "NavButtons").expect("Back and Forward")),
        ),
        (
            "search box",
            rect(&one(app, "TopSearch").expect("the search box")),
        ),
        (
            "… button",
            rect(&one(app, "MoreButton").expect("the … button")),
        ),
        ("my photo", button("Profile menu")),
    ]
}

#[test]
fn in_arabic_every_pane_and_the_top_bar_are_the_english_ones_mirrored() {
    for width in [800., 1280.] {
        for icons in [false, true] {
            let h = Harness::new();
            h.select(BACKEND);
            sized(&h.app, width, icons);
            let english = shell_rects(&h.app);
            set_arabic(&h.app, true);
            let arabic = shell_rects(&h.app);
            for ((what, en), (_, ar)) in english.iter().zip(arabic) {
                assert_rect(
                    &format!("{what}, {width}px, icons only {icons}"),
                    ar,
                    mirrored(*en, width),
                );
            }
            // Back and Forward swap inside their box, so Back is the mirror of Back.
            let back = || rect(&labelled(&h.app, "Go back", AccessibleRole::Button).expect("Back"));
            let back_ar = back();
            set_arabic(&h.app, false);
            assert_rect("Back", back_ar, mirrored(back(), width));
        }
    }
}

/// The top bar's items in the order they show: by x, from the left.
fn top_bar_order(app: &AppWindow) -> Vec<&'static str> {
    let mut items: Vec<(f32, &'static str)> = shell_rects(app)
        .into_iter()
        .filter(|(_, r)| r[1] < TOP)
        .map(|(what, r)| (r[0], what))
        .collect();
    items.sort_by(|a, b| a.0.total_cmp(&b.0));
    items.into_iter().map(|(_, what)| what).collect()
}

#[test]
fn in_arabic_the_top_bar_runs_from_the_right() {
    let h = Harness::new();
    h.select(BACKEND);
    sized(&h.app, 1280., false);
    let english = top_bar_order(&h.app);
    assert_eq!(
        english,
        ["Back and Forward", "search box", "… button", "my photo"]
    );
    set_arabic(&h.app, true);
    let mut reversed = english.clone();
    reversed.reverse();
    assert_eq!(top_bar_order(&h.app), reversed);
    // The dropdown opens under the box where it now is.
    let search = rect(&one(&h.app, "TopSearch").expect("the search box"));
    assert!(
        (h.app.global::<TopBarStore>().get_box_x() - search[0]).abs() < 0.5,
        "the dropdown's x {} is not the box's {}",
        h.app.global::<TopBarStore>().get_box_x(),
        search[0]
    );
}

#[test]
fn in_arabic_the_split_pane_and_its_divider_are_the_english_ones_mirrored() {
    let width = 1280.;
    let h = Harness::new();
    let run = h.runner();
    h.app.global::<MediaStore>().on_command(move |n, a| {
        if let Some(c) = MediaCmd::parse(&n, &a) {
            run(Cmd::Media(c));
        }
    });
    h.select(NOTES);
    sized(&h.app, width, false);
    h.app
        .global::<MediaStore>()
        .invoke_command("split".into(), BACKEND.into());
    settle();
    let split = |app: &AppWindow| {
        [
            rect(&one(app, "ChatColumn").expect("the split pane")),
            rect(
                &labelled(app, "Split view width", AccessibleRole::Slider)
                    .expect("the split divider"),
            ),
        ]
    };
    let english = split(&h.app);
    set_arabic(&h.app, true);
    for (what, ar, en) in [
        ("split pane", split(&h.app)[0], english[0]),
        ("split divider", split(&h.app)[1], english[1]),
    ] {
        assert_rect(what, ar, mirrored(en, width));
    }
}

/// Presses the middle of `e`, moves the pointer `dx` across and lets go.
fn drag(app: &AppWindow, e: &ElementHandle, dx: f32) {
    let [x, y, w, hgt] = rect(e);
    let at = LogicalPosition::new(x + w / 2., y + hgt / 2.);
    let to = LogicalPosition::new(at.x + dx, at.y);
    let window = app.window();
    window.dispatch_event(WindowEvent::PointerMoved { position: at });
    window.dispatch_event(WindowEvent::PointerPressed {
        position: at,
        button: PointerEventButton::Left,
    });
    window.dispatch_event(WindowEvent::PointerMoved { position: to });
    window.dispatch_event(WindowEvent::PointerReleased {
        position: to,
        button: PointerEventButton::Left,
    });
    settle();
}

#[test]
fn dragging_the_list_divider_toward_the_conversation_widens_the_list_in_both_directions() {
    for rtl in [false, true] {
        let h = Harness::new();
        h.select(BACKEND);
        sized(&h.app, 1280., false);
        set_arabic(&h.app, rtl);
        let list = || rect(&one(&h.app, "Sidebar").expect("the chat list"))[2];
        let before = list();
        let divider =
            labelled(&h.app, "Chat list width", AccessibleRole::Slider).expect("the divider");
        // The conversation is right of the divider in English, left of it in Arabic.
        drag(&h.app, &divider, if rtl { -40. } else { 40. });
        let after = list();
        assert!(
            (after - (before + 40.)).abs() < 1.,
            "right to left {rtl}: the list went from {before} to {after}px"
        );
    }
}

#[test]
fn dragging_the_split_divider_toward_the_conversation_widens_the_pane_in_both_directions() {
    for rtl in [false, true] {
        let h = Harness::new();
        let run = h.runner();
        h.app.global::<MediaStore>().on_command(move |n, a| {
            if let Some(c) = MediaCmd::parse(&n, &a) {
                run(Cmd::Media(c));
            }
        });
        h.select(NOTES);
        sized(&h.app, 1280., false);
        h.app
            .global::<MediaStore>()
            .invoke_command("split".into(), BACKEND.into());
        settle();
        set_arabic(&h.app, rtl);
        let pane = || rect(&one(&h.app, "ChatColumn").expect("the split pane"))[2];
        let before = pane();
        let divider =
            labelled(&h.app, "Split view width", AccessibleRole::Slider).expect("the divider");
        // The conversation is left of the divider in English, right of it in Arabic.
        drag(&h.app, &divider, if rtl { 30. } else { -30. });
        let after = pane();
        assert!(
            (after - (before + 30.)).abs() < 1.,
            "right to left {rtl}: the split pane went from {before} to {after}px"
        );
    }
}

#[test]
fn in_arabic_settings_and_the_menus_are_the_english_ones_mirrored() {
    for width in [800., 1280.] {
        for icons in [false, true] {
            let app = app_with_messages(vec![]);
            let bar = sized(&app, width, icons);
            let what = format!("{width}px, icons only {icons}");
            // Each overlay, opened and measured in English then in Arabic.
            let both = |open: &dyn Fn(bool), find: &dyn Fn() -> [f32; 4]| {
                let mut r = Vec::new();
                for rtl in [false, true] {
                    set_arabic(&app, rtl);
                    open(true);
                    settle();
                    r.push(find());
                    open(false);
                }
                (r[0], r[1])
            };
            let (en, ar) = both(
                &|on: bool| app.global::<SettingsStore>().set_open(on),
                &|| rect(&one(&app, "SettingsPage").expect("Settings")),
            );
            assert_rect(&format!("Settings, {what}"), ar, mirrored(en, width));
            let (en, ar) = both(
                &|on: bool| app.global::<TopBarStore>().set_more_open(on),
                &|| {
                    let [x, y, w, _] = rect(
                        &labelled(&app, "Settings and more", AccessibleRole::Groupbox)
                            .expect("the … menu"),
                    );
                    [x, y, w, 0.]
                },
            );
            assert_rect(&format!("… menu, {what}"), ar, mirrored(en, width));
            let (en, ar) = both(
                &|on: bool| app.global::<SettingsStore>().set_profile_open(on),
                &|| {
                    let [x, y, w, _] = rect(
                        &labelled(&app, "Your profile", AccessibleRole::Groupbox)
                            .expect("the profile menu"),
                    );
                    [x, y, w, 0.]
                },
            );
            assert_rect(&format!("profile menu, {what}"), ar, mirrored(en, width));

            // The app bar's right click menu opens beside the bar, left of it in Arabic.
            set_arabic(&app, true);
            app.global::<AppsStore>().set_menu_fixed("chat".into());
            settle();
            assert!(
                ElementHandle::find_by_element_type_name(&app, "MenuColumn").any(|m| (m
                    .absolute_position()
                    .x
                    + m.size().width
                    - (width - bar - 4.))
                    .abs()
                    < 0.5),
                "{what}: no app bar menu ending {}px from the window's right edge",
                bar + 4.
            );
            app.global::<AppsStore>().set_menu_fixed("".into());
            set_arabic(&app, false);
        }
    }
}

#[test]
fn in_arabic_a_press_outside_a_menu_closes_it_and_one_inside_does_not() {
    let app = app_with_messages(vec![]);
    sized(&app, 1280., false);
    set_arabic(&app, true);
    let center = |r: [f32; 4]| LogicalPosition::new(r[0] + r[2] / 2., r[1] + r[3] / 2.);
    let check = |name: &str, open: &dyn Fn(), is_open: &dyn Fn() -> bool| {
        open();
        settle();
        let panel = rect(&labelled(&app, name, AccessibleRole::Groupbox).expect(name));
        assert!(panel[0] < 640., "{name}: at {panel:?}, not on the left");
        crate::pointer_pressed(&app, center(panel));
        assert!(is_open(), "{name}: a press inside closed it");
        crate::pointer_pressed(
            &app,
            LogicalPosition::new(panel[0] + panel[2] + 2., panel[1] + 10.),
        );
        assert!(!is_open(), "{name}: a press right of it kept it open");
        open();
        settle();
        crate::pointer_pressed(&app, LogicalPosition::new(panel[0] - 2., panel[1] + 10.));
        assert!(!is_open(), "{name}: a press left of it kept it open");
    };
    check(
        "Settings and more",
        &|| app.global::<TopBarStore>().set_more_open(true),
        &|| app.global::<TopBarStore>().get_more_open(),
    );
    check(
        "Your profile",
        &|| app.global::<SettingsStore>().set_profile_open(true),
        &|| app.global::<SettingsStore>().get_profile_open(),
    );
}

// -- The app bar across the top (the style's App bar: Top, PR L1) ---------------------------------

/// The app bar across the top, in a window `width` wide.
fn top_bar(app: &AppWindow, width: f32) {
    app.global::<Shell>().set_bar_top(true);
    app.window().set_size(LogicalSize::new(width, HEIGHT));
    settle();
}

/// The entry of the app bar across the top named `label`.
fn top_entry(app: &AppWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(app, label)
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .find(|e| {
            let r = rect(e);
            r[1] < TOP && r[2] > 0.
        })
        .unwrap_or_else(|| panic!("no {label} in the top bar"))
}

/// The top bar's items, from the logical start.
fn top_items(app: &AppWindow) -> Vec<(&'static str, [f32; 4])> {
    vec![
        (
            "app bar",
            rect(&one(app, "AppBarTop").expect("the app bar across the top")),
        ),
        (
            "Back and Forward",
            rect(&one(app, "NavButtons").expect("Back and Forward")),
        ),
        (
            "search box",
            rect(&one(app, "TopSearch").expect("the search box")),
        ),
        (
            "… button",
            rect(&one(app, "MoreButton").expect("the … button")),
        ),
        (
            "my photo",
            rect(&labelled(app, "Profile menu", AccessibleRole::Button).expect("my photo")),
        ),
    ]
}

#[test]
fn under_top_the_app_bar_sits_in_the_top_bar_in_both_directions() {
    for width in [800., 1280.] {
        let h = Harness::new();
        h.select(BACKEND);
        top_bar(&h.app, width);
        assert!(one(&h.app, "AppRail").is_none(), "{width}px: no side bar");
        let english = top_items(&h.app);
        // In the top band, from the left, none over another, all inside the window.
        let mut end = 0.;
        for (what, r) in &english {
            assert!(
                r[1] >= 0. && r[1] + r[3] <= TOP,
                "{width}px: {what} at {r:?}"
            );
            assert!(
                r[0] >= end,
                "{width}px: {what} at {r:?} overlaps the item before it"
            );
            end = r[0] + r[2];
        }
        assert!(end <= width, "{width}px: the top bar ends at {end}");
        // Activity first, "More apps" last.
        let bar = english[0].1;
        let activity = rect(&top_entry(&h.app, "Activity"));
        assert_rect("Activity", activity, [bar[0], bar[1], 40., 40.]);
        let more = rect(&top_entry(&h.app, "More apps"));
        assert_rect("More apps", more, [bar[0] + bar[2] - 40., bar[1], 40., 40.]);
        // The panes and Settings take the whole width under the top bar.
        let list = classic_list(width, 0., 320.);
        let body = HEIGHT - TOP;
        let sidebar = rect(&one(&h.app, "Sidebar").expect("the chat list"));
        assert_rect(
            &format!("chat list, {width}px"),
            sidebar,
            [0., TOP, list, body],
        );
        h.app.global::<SettingsStore>().set_open(true);
        settle();
        assert_rect(
            &format!("Settings, {width}px"),
            rect(&one(&h.app, "SettingsPage").expect("Settings")),
            [0., TOP, width, body],
        );
        h.app.global::<SettingsStore>().set_open(false);
        settle();

        set_arabic(&h.app, true);
        for ((what, en), (_, ar)) in english.iter().zip(top_items(&h.app)) {
            assert_rect(
                &format!("{what}, {width}px, Arabic"),
                ar,
                mirrored(*en, width),
            );
        }
        assert_rect(
            "Activity, Arabic",
            rect(&top_entry(&h.app, "Activity")),
            mirrored(activity, width),
        );
        assert_rect(
            "More apps, Arabic",
            rect(&top_entry(&h.app, "More apps")),
            mirrored(more, width),
        );
        assert_rect(
            "chat list, Arabic",
            rect(&one(&h.app, "Sidebar").expect("the chat list")),
            mirrored(sidebar, width),
        );
    }
}

#[test]
fn under_top_below_800px_one_pane_fills_the_window() {
    for width in [640., 799.] {
        let h = Harness::new();
        top_bar(&h.app, width);
        let body = HEIGHT - TOP;
        assert_rect(
            &format!("chat list, {width}px"),
            rect(&one(&h.app, "Sidebar").expect("the chat list")),
            [0., TOP, width, body],
        );
        h.select(BACKEND);
        let [x, y, w, _] = rect(&one(&h.app, "ChatPaneHeader").expect("the conversation"));
        assert_rect(
            &format!("conversation, {width}px"),
            [x, y, w, 0.],
            [0., TOP, width, 0.],
        );
    }
}

#[test]
fn under_top_the_entries_that_do_not_fit_open_from_more_apps() {
    let h = Harness::new();
    top_bar(&h.app, 640.);
    // At most 40% of the window and 440 px left for the rest of the top bar: 200 px, four
    // entries and "More apps".
    let bar = rect(&one(&h.app, "AppBarTop").expect("the app bar across the top"));
    assert_eq!(bar[2], 200.);
    let more = rect(&top_entry(&h.app, "More apps"));
    // An entry with no room is not drawn (and not offered to a screen reader) on the bar.
    let in_view = |label: &str| {
        ElementHandle::find_by_accessible_label(&h.app, label)
            .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
            .map(|e| rect(&e))
            .any(|r| r[1] < TOP && r[2] > 0. && r[0] >= bar[0] && r[0] + r[2] <= more[0] + 0.5)
    };
    for label in ["Activity", "Chat", "Teams", "Calendar"] {
        assert!(in_view(label), "{label} is on the bar");
    }
    assert!(!in_view("OneDrive"), "OneDrive has no room");

    top_entry(&h.app, "More apps").invoke_accessible_default_action();
    settle();
    assert!(h.app.global::<AppsStore>().get_flyout_open());
    let rest = rect(&one(&h.app, "TopOverflow").expect("the entries with no room"));
    assert!(rest[1] > TOP, "the panel opens under the top bar");
    let row = |label: &str| {
        ElementHandle::find_by_accessible_label(&h.app, label)
            .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
            .find(|e| rect(e)[1] > TOP && rect(e)[2] > 0.)
    };
    let inside = |r: [f32; 4]| r[1] >= rest[1] - 0.5 && r[1] + r[3] <= rest[1] + rest[3] + 0.5;
    let onedrive = row("OneDrive").expect("OneDrive in More apps");
    assert!(inside(rect(&onedrive)), "OneDrive at {:?}", rect(&onedrive));
    assert!(
        row("Calendar").is_none_or(|e| !inside(rect(&e))),
        "Calendar is on the bar, not in the list"
    );
    onedrive.invoke_accessible_default_action();
    settle();
    assert_eq!(h.app.get_view(), "onedrive");
    assert!(!h.app.global::<AppsStore>().get_flyout_open());
}
