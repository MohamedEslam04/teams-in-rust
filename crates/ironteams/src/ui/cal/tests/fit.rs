//! The calendar at every window width the app allows: no toolbar button is cut, the popovers open
//! inside the window, and the new event form keeps its inputs and choices inside its own edges.

use super::*;
use crate::ui_tests::responsive::{on_screen, resize};
use i_slint_backend_testing::AccessibleRole;

/// From the smallest window to a large one, with the widths where the toolbar changes.
const ALL_WIDTHS: [f32; 9] = [640., 760., 890., 960., 1100., 1300., 1400., 1600., 1920.];

fn settle() {
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
}

/// The buttons of the toolbar row (the row under the top bar), left to right.
fn toolbar_buttons(app: &AppWindow) -> Vec<ElementHandle> {
    let mut all: Vec<_> = ["FlexButton", "Pill", "IconButton"]
        .iter()
        .flat_map(|t| ElementHandle::find_by_element_type_name(app, t))
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .filter(|e| (48.0..96.0).contains(&e.absolute_position().y) && e.size().width > 0.)
        .collect();
    all.sort_by(|a, b| a.absolute_position().x.total_cmp(&b.absolute_position().x));
    all
}

#[test]
fn no_toolbar_button_is_cut_at_any_window_width() {
    for width in ALL_WIDTHS {
        let app = app(View::Week, &[ev("Standup", 0, 9.0, 9.5, json!({}))]);
        resize(&app, width);
        settle();
        let buttons = toolbar_buttons(&app);
        assert!(
            buttons.len() >= 5,
            "{width}px: only {} buttons",
            buttons.len()
        );
        for b in &buttons {
            assert!(
                on_screen(b, width),
                "{width}px: the button {:?} is cut at {:?} {:?}",
                b.accessible_label(),
                b.absolute_position(),
                b.size()
            );
        }
        // Today, the arrows and the ⋯ menu are always there; the rest fold into the menus.
        for label in ["More options", "Pick dates", "Previous", "Next"] {
            assert!(
                ElementHandle::find_by_accessible_label(&app, label).any(|e| on_screen(&e, width)),
                "{width}px: {label} is not on screen"
            );
        }
        // The title gives way last, and keeps some of its words.
        let title = app.global::<CalStore>().get_title().to_string();
        let t = ElementHandle::find_by_element_type_name(&app, "Text")
            .find(|t| t.accessible_label().is_some_and(|l| l.starts_with(&title)))
            .expect("the toolbar title");
        assert!(
            t.size().width >= 100.,
            "{width}px: title {}px",
            t.size().width
        );
    }
}

#[test]
fn the_toolbar_folds_what_does_not_fit_into_menus() {
    // Wide: every button. Medium: the view pills are one menu. Narrow: Filter and Meet now are in ⋯.
    let has = |app: &AppWindow, l: &str| {
        ElementHandle::find_by_accessible_label(app, l)
            .next()
            .is_some()
    };
    let app = app(View::Week, &[]);
    resize(&app, 1920.);
    settle();
    assert!(has(&app, "Work week") && has(&app, "Meet now menu") && has(&app, "Filter"));
    resize(&app, 1400.);
    settle();
    assert!(!has(&app, "Work week"), "the pills fold at 1400px");
    assert!(has(&app, "View: Week") && has(&app, "Meet now menu") && has(&app, "Filter"));
    resize(&app, 640.);
    settle();
    assert!(!has(&app, "Meet now menu") && !has(&app, "Filter"));
    click(&button(&app, "More options"));
    assert!(has_button(&app, "Meet now") && has_button(&app, "Filter"));
    click(&button(&app, "Filter"));
    assert_eq!(app.global::<CalStore>().get_popup(), "filters");
}

#[test]
fn popovers_open_inside_the_window() {
    for width in [640., 1000., 1400., 1920.] {
        let app = app(View::Week, &[ev("Standup", 0, 9.0, 9.5, json!({}))]);
        resize(&app, width);
        settle();
        let store = app.global::<CalStore>();
        // Filter panel: its right part ("Clear filters") is on screen.
        if has_button(&app, "Filter") {
            click(&button(&app, "Filter"));
        } else {
            click(&button(&app, "More options"));
            click(&button(&app, "Filter"));
        }
        settle();
        assert_eq!(store.get_popup(), "filters");
        assert!(
            on_screen(&button(&app, "Clear filters"), width),
            "{width}px: the filter panel is cut"
        );
        store.set_popup("".into());
        // The more menu.
        click(&button(&app, "More options"));
        settle();
        assert!(
            on_screen(&button(&app, "Print to PDF"), width),
            "{width}px: the ⋯ menu is cut"
        );
        store.set_popup("".into());
        // The date picker: its weekday letters are above the days, not over them.
        click(
            &ElementHandle::find_by_accessible_label(&app, "Pick dates")
                .find(|e| e.accessible_role() == Some(AccessibleRole::Button))
                .expect("the date picker button"),
        );
        settle();
        assert_eq!(store.get_popup(), "range");
        let cells: Vec<_> = ElementHandle::find_by_element_type_name(&app, "Rectangle")
            .filter(|e| {
                e.accessible_label()
                    .is_some_and(|l| l.starts_with("Pick 2026-"))
            })
            .collect();
        assert!(!cells.is_empty(), "the picker's days");
        let top = cells
            .iter()
            .map(|c| c.absolute_position().y)
            .fold(f32::MAX, f32::min);
        for c in &cells {
            assert!(on_screen(c, width), "{width}px: the picker's days are cut");
        }
        let first = cells
            .iter()
            .find(|c| c.absolute_position().y == top)
            .unwrap();
        let heads: Vec<_> = ElementHandle::find_by_element_type_name(&app, "Text")
            .filter(|t| {
                t.accessible_label()
                    .is_some_and(|l| l == "M" || l == "T" || l == "W" || l == "F")
                    && (t.absolute_position().x - first.absolute_position().x).abs() < 40.
                    && t.absolute_position().y < top
                    && t.absolute_position().y > top - 40.
            })
            .collect();
        assert!(
            !heads.is_empty(),
            "{width}px: the weekday letters are above the days"
        );
        for h in heads {
            assert!(
                h.absolute_position().y + h.size().height <= top + 0.5,
                "{width}px: a weekday letter at y {} runs into the days at {top}",
                h.absolute_position().y
            );
        }
        store.set_popup("".into());
    }
}

#[test]
fn the_event_peek_opens_inside_the_window() {
    for width in [1000., 1400.] {
        // Saturday: the column at the right edge.
        let app = app(View::Week, &[ev("Late", 3, 9.0, 10.0, json!({}))]);
        resize(&app, width);
        settle();
        let e = label(&app, "Late");
        e.mock_single_click(PointerEventButton::Left);
        settle();
        assert!(app.global::<CalStore>().get_peek_open());
        let peek = ElementHandle::find_by_element_type_name(&app, "EventPeek")
            .next()
            .expect("the peek");
        assert!(
            on_screen(&peek, width),
            "{width}px: the peek is cut at {:?} {:?}",
            peek.absolute_position(),
            peek.size()
        );
    }
}

#[test]
fn a_narrow_window_has_no_left_pane_and_a_wide_one_has() {
    let app = app(View::Week, &[]);
    resize(&app, 1000.);
    settle();
    assert!(
        !has_button(&app, "New event ▾"),
        "the pane folds below 1100px"
    );
    assert!(
        has_button(&app, "New event"),
        "its New event is in the toolbar"
    );
    resize(&app, 1400.);
    settle();
    assert!(has_button(&app, "New event ▾"));
}

#[test]
fn the_week_shows_all_seven_days_at_1000px() {
    let app = app(View::Week, &[]);
    resize(&app, 1000.);
    settle();
    let heads = ElementHandle::find_by_element_id(&app, "TimeGrid::today-marker").count();
    assert_eq!(heads, 7, "a day per column");
    for d in 16..=22 {
        let h = ElementHandle::find_by_accessible_label(
            &app,
            &format!(
                "Work location for {} {d}",
                ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][d - 16]
            ),
        )
        .next()
        .unwrap_or_else(|| panic!("a header for the {d}th"));
        assert!(on_screen(&h, 1000.), "the {d}th is cut");
    }
}

#[test]
fn the_new_event_form_keeps_everything_inside_its_edges() {
    for width in [700., 1000., 1400.] {
        let app = app(View::WorkWeek, &[]);
        // Tall, so the whole form is in view: the test finds only what is drawn.
        app.window().set_size(LogicalSize::new(width, 1400.));
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        wire(&app, tx);
        open_form(
            &app,
            FormOpen {
                fields: FormFields::blank(Date::new(2026, 12, 18), 600),
                heading: "New event".into(),
                editing: false,
                channel_mode: false,
                categories: [
                    "Blue category",
                    "Yellow category",
                    "Green category",
                    "Orange category",
                    "Purple category",
                ]
                .map(String::from)
                .to_vec(),
                channels: vec![],
            },
        );
        settle();
        let form = ElementHandle::find_by_element_type_name(&app, "EventForm")
            .next()
            .expect("the form");
        let (fx, fw) = (form.absolute_position().x, form.size().width);
        for t in ["FlexButton", "Check", "Field"] {
            for e in form.query_descendants().match_type_name(t).find_all() {
                let (x, w) = (e.absolute_position().x, e.size().width);
                if w == 0. {
                    continue;
                }
                assert!(
                    x + w <= fx + fw - 8.,
                    "{width}px: {t} {:?} ends at {} past the form's edge {}",
                    e.accessible_label(),
                    x + w,
                    fx + fw
                );
            }
        }
        // The choice rows wrap: "Yearly" and the last category are in the form.
        for label in ["Yearly", "Purple category"] {
            assert!(
                has_button(&app, label),
                "{width}px: no {label} choice; the buttons are {:?}",
                ElementHandle::find_by_element_type_name(&app, "FlexButton")
                    .filter_map(|e| e.accessible_label())
                    .collect::<Vec<_>>()
            );
        }
    }
}

#[test]
fn the_empty_week_card_keeps_its_button_inside() {
    for view in [View::Week, View::Day(1)] {
        for width in [760., 1400.] {
            let app = app(view, &[]);
            resize(&app, width);
            settle();
            let card = ElementHandle::find_by_element_type_name(&app, "EmptyState")
                .find(|e| e.accessible_label().as_deref() == Some("Nothing scheduled"))
                .expect("the empty card");
            let action = ElementHandle::find_by_accessible_label(&app, "New event")
                .filter(|e| e.type_name().as_deref() == Some("Button"))
                .find(|e| {
                    let (c, a) = (card.absolute_position(), e.absolute_position());
                    a.x >= c.x && a.x <= c.x + card.size().width && a.y >= c.y
                })
                .expect("the card's New event button");
            let (c, a) = (card.absolute_position(), action.absolute_position());
            // The card is 20px taller than its EmptyState (a line to spare).
            assert!(
                a.y + action.size().height <= c.y + card.size().height + 20.,
                "{width}px: the button ends at {} below the card's bottom {}",
                a.y + action.size().height,
                c.y + card.size().height
            );
        }
    }
}
