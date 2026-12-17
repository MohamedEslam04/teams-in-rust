//! The link under the pointer (`LinkStore`), from the `link-hovered` and `link-right-clicked`
//! callbacks of the patched `StyledText` (`third_party/i-slint-core-1.19.0-patched`): the pointer
//! on a link of a message puts its address in `hovered-url`, plain text or leaving the words
//! clears it, a right click on a link puts it in `context-url`. A mention is a `kelma-person:`
//! link that opens the person's card next to the click.

use super::*;
use crate::{LinkStore, MsgSelect, PeopleStore};
use std::time::Duration;

const PLAN: &str = "https://example.com/plan";

fn settle() {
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
