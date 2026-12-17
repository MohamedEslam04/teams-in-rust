//! The link under the pointer (`LinkStore`), from the `link-hovered` and `link-right-clicked`
//! callbacks of the patched `StyledText` (`third_party/i-slint-core-1.19.0-patched`): the pointer
//! on a link of a message puts its address in `hovered-url`, plain text or leaving the words
//! clears it, a right click on a link puts it in `context-url`. A mention is a `kelma-person:`
//! link that opens the person's card next to the click. Then what the window does with them: the
//! right click opens that link's menu, and the address pill shows in the corner.

use super::*;
use crate::{
    BodyPart, CardRow, LinkStore, MsgSelect, PeopleStore, TableCellItem, TableRowItem, Theme,
};
use std::time::Duration;

const PLAN: &str = "https://example.com/plan";

pub(super) fn settle() {
    for _ in 0..4 {
        testing::mock_elapsed_time(Duration::from_millis(16));
    }
}

/// A message from someone else whose words are `md` (Markdown, as `markdown.rs` writes it).
fn said(id: &str, md: &str, plain: &str) -> Msg {
    Msg {
        sender: "Omar".into(),
        body: slint::StyledText::from_markdown(md).unwrap(),
        ..msg(id, plain, false)
    }
}

/// The words of the only message on screen.
fn words(app: &AppWindow) -> ElementHandle {
    ElementHandle::find_by_element_type_name(app, "MessageText")
        .next()
        .expect("the message's words")
}

fn move_to(app: &AppWindow, at: LogicalPosition) {
    app.window()
        .dispatch_event(WindowEvent::PointerMoved { position: at });
    settle();
}

fn press(app: &AppWindow, at: LogicalPosition, button: PointerEventButton) {
    move_to(app, at);
    app.window().dispatch_event(WindowEvent::PointerPressed {
        position: at,
        button,
    });
    app.window().dispatch_event(WindowEvent::PointerReleased {
        position: at,
        button,
    });
    settle();
}

/// A point inside the words, `dx` from their start edge, on their first line.
fn at(e: &ElementHandle, dx: f32) -> LogicalPosition {
    let (p, s) = (e.absolute_position(), e.size());
    LogicalPosition::new(p.x + dx, p.y + s.height.min(16.) / 2.)
}

#[test]
fn the_pointer_on_a_link_shows_its_address_and_plain_text_or_leaving_clears_it() {
    let app = app_with_messages(vec![said(
        "m1",
        &format!("[plan]({PLAN}) and then a good many plain words after the link"),
        "plan and then a good many plain words after the link",
    )]);
    let links = app.global::<LinkStore>();
    let t = words(&app);
    assert_eq!(links.get_hovered_url(), "");

    move_to(&app, at(&t, 6.));
    assert_eq!(links.get_hovered_url(), PLAN, "on the link");

    move_to(&app, at(&t, t.size().width - 6.));
    assert_eq!(links.get_hovered_url(), "", "on the plain words");

    move_to(&app, at(&t, 6.));
    assert_eq!(links.get_hovered_url(), PLAN, "back on the link");

    move_to(&app, LogicalPosition::new(2., 2.));
    assert_eq!(links.get_hovered_url(), "", "off the words");
}

#[test]
fn a_right_click_on_a_link_tells_which_one_and_on_plain_text_none() {
    let app = app_with_messages(vec![said(
        "m1",
        &format!("[plan]({PLAN}) and then a good many plain words after the link"),
        "plan and then a good many plain words after the link",
    )]);
    let links = app.global::<LinkStore>();
    let t = words(&app);

    press(&app, at(&t, 6.), PointerEventButton::Right);
    assert_eq!(links.get_context_url(), PLAN);

    app.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Escape.into(),
    });
    settle();
    press(&app, at(&t, t.size().width - 6.), PointerEventButton::Right);
    assert_eq!(links.get_context_url(), "", "on the plain words");

    links.set_context_url(PLAN.into());
    links.invoke_clear_context();
    assert_eq!(links.get_context_url(), "");
}

#[test]
fn a_click_on_a_mention_opens_the_persons_card_where_the_click_was() {
    let app = app_with_messages(vec![said(
        "m1",
        "[**Sara Ali**](kelma-person:8:orgid:00000000-0000-0000-0000-000000000001) can you look",
        "Sara Ali can you look",
    )]);
    let sent = Log::default();
    let s = sent.clone();
    app.global::<PeopleStore>()
        .on_command(move |n, a| s.borrow_mut().push(format!("{n} {a}")));
    let opened = Log::default();
    let o = opened.clone();
    app.on_open_url(move |u| o.borrow_mut().push(u.to_string()));
    let t = words(&app);
    let on_name = at(&t, 10.);
    // The window's press hook puts the pointer in `MsgSelect` (`msg_select::Pointer`).
    let sel = app.global::<MsgSelect>();
    sel.set_px(on_name.x);
    sel.set_py(on_name.y);

    move_to(&app, on_name);
    assert_eq!(
        app.global::<LinkStore>().get_hovered_url(),
        "kelma-person:8:orgid:00000000-0000-0000-0000-000000000001"
    );
    press(&app, on_name, PointerEventButton::Left);
    // The click goes out as any link does (`backend::open_url`, `Kind::Person`)...
    assert_eq!(
        *opened.borrow(),
        ["kelma-person:8:orgid:00000000-0000-0000-0000-000000000001"]
    );

    // ...which opens the card next to the press, as a click on a photo does.
    UiHandle::new(app.as_weak())
        .card_at_pointer("8:orgid:00000000-0000-0000-0000-000000000001".into());
    assert_eq!(
        *sent.borrow(),
        ["profile 8:orgid:00000000-0000-0000-0000-000000000001"]
    );
    let people = app.global::<PeopleStore>();
    assert_eq!(people.get_anchor_x(), on_name.x);
    assert!(!people.get_card_by_hover());
}

// ---- the link's menu ----------------------------------------------------------------------

/// A right click as the real window delivers it: `main.rs` sees the press before the window does
/// (`pointer_pressed`) and counts the release (`right_click_released`).
pub(super) fn right_click(app: &AppWindow, at: LogicalPosition) {
    let button = PointerEventButton::Right;
    move_to(app, at);
    crate::pointer_pressed(app, at);
    app.window().dispatch_event(WindowEvent::PointerPressed {
        position: at,
        button,
    });
    settle();
    app.window().dispatch_event(WindowEvent::PointerReleased {
        position: at,
        button,
    });
    crate::right_click_released(app);
    settle();
}

pub(super) fn press_key(app: &AppWindow, k: Key) {
    key(app, k, true);
    key(app, k, false);
    settle();
}

fn plan_and_docs(id: &str) -> Msg {
    said(
        id,
        &format!(
            "[plan]({PLAN}) and then a good many plain words before [the docs](https://docs.example.com/)"
        ),
        "plan and then a good many plain words before the docs",
    )
}

const LINK_ROWS: [&str; 4] = [
    "Open link",
    "Copy link address",
    "Copy link text",
    "Message actions",
];

#[test]
fn a_right_click_on_a_link_opens_that_links_menu_only() {
    let app = app_with_messages(vec![plan_and_docs("m1")]);
    let t = words(&app);

    right_click(&app, at(&t, 6.));
    assert!(app.get_menu_open());
    assert_eq!(app.get_menu_msg().id, "m1");
    assert_eq!(app.get_menu_link_url(), PLAN);
    assert_eq!(app.get_menu_link_host(), "example.com");
    assert_eq!(app.get_menu_link_text(), "plan");
    assert!(!app.get_menu_keyboard(), "the mouse opened it");
    assert_eq!(menu_labels(&app), LINK_ROWS);

    // The other link of the message has its own.
    press_key(&app, Key::Escape);
    assert!(!app.get_menu_open());
    right_click(&app, at(&t, t.size().width - 6.));
    assert_eq!(app.get_menu_link_url(), "https://docs.example.com/");
    assert_eq!(app.get_menu_link_text(), "the docs");
    assert_eq!(menu_labels(&app), LINK_ROWS);
}

/// Anywhere else on the message opens the message menu, also right after a right click on a link:
/// the plain words report no link, and a press outside the words (which reports nothing) has had
/// the older link cleared.
#[test]
fn a_right_click_beside_the_link_opens_the_message_menu() {
    let app = app_with_messages(vec![plan_and_docs("m1")]);
    let t = words(&app);
    let row = &rows(&app)[0];
    let (p, s) = (row.absolute_position(), row.size());
    let beside = LogicalPosition::new(p.x + s.width - 40., p.y + s.height / 2.);
    for (what, spot) in [
        ("plain words", at(&t, t.size().width / 2.)),
        ("outside the words", beside),
    ] {
        right_click(&app, at(&t, 6.));
        assert_eq!(app.get_menu_link_url(), PLAN);
        press_key(&app, Key::Escape);

        right_click(&app, spot);
        assert!(app.get_menu_open(), "{what}");
        assert_eq!(app.get_menu_link_url(), "", "{what}");
        assert_eq!(app.get_menu_link_text(), "", "{what}");
        let labels = menu_labels(&app);
        assert!(
            labels.contains(&"Reply with quote".to_string())
                && !labels.contains(&"Open link".to_string()),
            "{what}: {labels:?}"
        );
        press_key(&app, Key::Escape);
    }
}

#[test]
fn a_right_click_on_a_mention_opens_the_message_menu() {
    let app = app_with_messages(vec![said(
        "m1",
        "[**Sara Ali**](kelma-person:8:orgid:00000000-0000-0000-0000-000000000001) can you look",
        "Sara Ali can you look",
    )]);
    right_click(&app, at(&words(&app), 10.));
    assert!(app.get_menu_open());
    assert_eq!(app.get_menu_link_url(), "");
    assert!(menu_labels(&app).contains(&"Reply with quote".to_string()));
}

/// The links of a table's cells and of a card are links of the message too.
#[test]
fn a_link_in_a_table_or_a_card_has_its_menu() {
    let link = || slint::StyledText::from_markdown(&format!("[plan]({PLAN})")).unwrap();
    let mut table = msg("m1", "plan", false);
    table.parts = ModelRc::new(VecModel::from(vec![BodyPart {
        is_table: true,
        table_chars: 20,
        rows: ModelRc::new(VecModel::from(vec![TableRowItem {
            cells: ModelRc::new(VecModel::from(vec![TableCellItem {
                body: link(),
                text: "plan".into(),
                share: 1.,
                ..Default::default()
            }])),
        }])),
        ..Default::default()
    }]));
    let mut card = msg("m1", "", false);
    card.card = ModelRc::new(VecModel::from(vec![CardRow {
        kind: "text".into(),
        text: link(),
        plain: "plan".into(),
        size: 14.,
        ..Default::default()
    }]));
    for (what, m) in [("a table", table), ("a card", card)] {
        let app = app_with_messages(vec![m]);
        right_click(&app, at(&words(&app), 6.));
        assert!(app.get_menu_open(), "{what}");
        assert_eq!(app.get_menu_link_url(), PLAN, "{what}");
        assert_eq!(menu_labels(&app), LINK_ROWS, "{what}");
    }
}

/// The Menu key asks for the message's menu, with the focus on its first row, whatever the
/// pointer is on; the mouse's next menu has no row focused.
#[test]
fn the_menu_key_opens_the_message_menu_with_its_first_row_focused() {
    let app = app_with_messages(vec![plan_and_docs("m1")]);
    let t = words(&app);
    right_click(&app, at(&t, 6.));
    press_key(&app, Key::Escape);

    app.set_msg_focus_tick(app.get_msg_focus_tick() + 1);
    settle();
    press_key(&app, Key::Menu);
    assert!(app.get_menu_open());
    assert!(app.get_menu_keyboard());
    assert_eq!(app.get_menu_link_url(), "", "not the link's");
    let ring = ElementHandle::find_by_element_id(&app, "MenuItem::ring")
        .next()
        .expect("a focused row");
    let first = menu_item(&app, "Reply with quote");
    let (l, t2, r, b) = rect(&ring);
    let (fl, ft, fr, fb) = rect(&first);
    assert!(
        l >= fl - 0.5 && r <= fr + 0.5 && t2 >= ft - 0.5 && b <= fb + 0.5,
        "on the first row"
    );
    press_key(&app, Key::Escape);

    open_menu(&app, &rows(&app)[0]);
    settle();
    assert!(
        !app.get_menu_keyboard(),
        "the \u{2026} button is the mouse's"
    );
    assert_eq!(
        ElementHandle::find_by_element_id(&app, "MenuItem::ring").count(),
        0
    );
}

// ---- the address pill ---------------------------------------------------------------------

/// The drawn pill: its left, top, right and bottom edge.
fn pill(app: &AppWindow) -> Option<(f32, f32, f32, f32)> {
    ElementHandle::find_by_element_id(app, "LinkPill::card")
        .next()
        .map(|e| rect(&e))
}

#[test]
fn the_links_address_shows_in_the_bottom_start_corner_while_the_pointer_is_on_it() {
    let app = app_with_messages(vec![plan_and_docs("m1")]);
    let t = words(&app);
    assert!(pill(&app).is_none());

    move_to(&app, at(&t, 6.));
    let (l, top, r, b) = pill(&app).expect("the address");
    assert!((l - 8.).abs() < 0.5, "at the left edge: {l}");
    assert!((b - 792.).abs() < 0.5, "at the bottom edge: {b}");
    assert!(r - l < 400. && b - top < 40., "as small as the address");
    // It stays while the pointer rests on the link.
    for _ in 0..40 {
        testing::mock_elapsed_time(Duration::from_millis(50));
    }
    assert!(pill(&app).is_some(), "two seconds later");

    move_to(&app, at(&t, t.size().width / 2.));
    assert!(pill(&app).is_none(), "on the plain words");

    app.global::<Theme>().set_rtl(true);
    let t = words(&app);
    move_to(&app, at(&t, 6.));
    let (_, _, r, _) = pill(&app).expect("the address");
    assert!((r - 1192.).abs() < 0.5, "at the right edge in Arabic: {r}");
}

#[test]
fn a_long_address_is_cut_to_the_pill_and_a_mention_has_none() {
    let long = format!("https://example.com/{}", "a-long-path/".repeat(40));
    let app = app_with_messages(vec![said("m1", &format!("[plan]({long})"), "plan")]);
    move_to(&app, at(&words(&app), 6.));
    let (l, _, r, _) = pill(&app).expect("the address");
    assert!((r - l - 640.).abs() < 0.5, "as wide as it gets: {}", r - l);

    let app = app_with_messages(vec![said(
        "m1",
        "[**Sara Ali**](kelma-person:8:orgid:00000000-0000-0000-0000-000000000001) can you look",
        "Sara Ali can you look",
    )]);
    move_to(&app, at(&words(&app), 10.));
    assert!(pill(&app).is_none());
}

#[test]
fn the_address_goes_when_a_menu_opens_and_when_its_message_goes() {
    let app = app_with_messages(vec![plan_and_docs("m1")]);
    right_click(&app, at(&words(&app), 6.));
    assert!(app.get_menu_open());
    assert!(pill(&app).is_none(), "under an open menu");
    press_key(&app, Key::Escape);

    move_to(&app, LogicalPosition::new(2., 2.));
    move_to(&app, at(&words(&app), 6.));
    assert!(pill(&app).is_some());
    // Another chat under a pointer that stays still: the words go without reporting a leave.
    app.set_messages(ModelRc::default());
    for _ in 0..40 {
        testing::mock_elapsed_time(Duration::from_millis(50));
    }
    assert!(pill(&app).is_none());
}

#[test]
fn the_address_goes_when_the_list_scrolls() {
    let mut v: Vec<Msg> = (0..40)
        .map(|i| msg(&format!("m{i}"), "some plain words", false))
        .collect();
    v.push(plan_and_docs("last"));
    let app = app_with_messages(v);
    settle();
    let t = ElementHandle::find_by_element_type_name(&app, "MessageText")
        .max_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y))
        .expect("the newest message");
    let on_link = at(&t, 6.);
    move_to(&app, on_link);
    assert!(pill(&app).is_some());

    app.window().dispatch_event(WindowEvent::PointerScrolled {
        position: on_link,
        delta_x: 0.,
        delta_y: 400.,
    });
    for _ in 0..60 {
        testing::mock_elapsed_time(Duration::from_millis(16));
        if app.global::<crate::Motion>().get_scrolling() {
            assert!(pill(&app).is_none(), "while it scrolls");
        }
    }
    assert!(pill(&app).is_none(), "and after it");

    // The list is at rest again: a link it scrolled back to has its address.
    app.window().dispatch_event(WindowEvent::PointerScrolled {
        position: on_link,
        delta_x: 0.,
        delta_y: -400.,
    });
    settle();
    for _ in 0..20 {
        testing::mock_elapsed_time(Duration::from_millis(50));
    }
    assert!(!app.global::<crate::Motion>().get_scrolling());
    move_to(&app, LogicalPosition::new(2., 2.));
    move_to(&app, on_link);
    assert!(pill(&app).is_some(), "once the list stopped");
}
