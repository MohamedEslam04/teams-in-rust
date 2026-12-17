//! A right click on a picture of a message opens that picture's own menu (Open, Copy image,
//! Download, Open in browser), never a list of the message's pictures; the rest of the message
//! keeps the message menu. `message_menu.rs` covers the menu's keys and placement, `channels.rs`
//! the pictures of posts and threads.

use super::link_hover::{press_key, right_click, settle};
use super::*;
use crate::{BodyPart, ImageItem, LinkStore, MediaStore};

const ROWS: [&str; 4] = ["Open", "Copy image", "Download", "Open in browser"];

/// Pictures `names` side by side, 120 by 90 each.
fn pictures(names: &[&str], loaded: bool) -> ModelRc<ImageItem> {
    ModelRc::new(VecModel::from(
        names
            .iter()
            .enumerate()
            .map(|(i, n)| ImageItem {
                url: address(n),
                loaded,
                x: i as f32 * 124.,
                w: 120.,
                h: 90.,
                ..Default::default()
            })
            .collect::<Vec<_>>(),
    ))
}

fn address(name: &str) -> SharedString {
    format!("https://pics.invalid/{name}.png?x=1|2").into()
}

fn with_pictures(id: &str, text: &str, names: &[&str], loaded: bool) -> Msg {
    Msg {
        images: pictures(names, loaded),
        grid_w: names.len() as f32 * 124. - 4.,
        grid_h: 90.,
        ..msg(id, text, false)
    }
}

fn center(e: &ElementHandle) -> LogicalPosition {
    let (l, t, r, b) = rect(e);
    LogicalPosition::new((l + r) / 2., (t + b) / 2.)
}

/// The middle of picture `n` (from 1) of the message `row`.
fn picture(row: &ElementHandle, n: usize) -> LogicalPosition {
    center(
        &row.query_descendants()
            .match_accessible_label(&format!("Open image {n}"))
            .find_first()
            .unwrap_or_else(|| panic!("picture {n}")),
    )
}

/// The start of the message's words (the hover bar is at the bubble's other end).
fn words(row: &ElementHandle) -> LogicalPosition {
    let e = row
        .query_descendants()
        .match_type_name("MessageText")
        .find_first()
        .expect("the message's words");
    let (l, t, _, b) = rect(&e);
    LogicalPosition::new(l + 6., (t + b) / 2.)
}

fn media_log(app: &AppWindow) -> Log {
    let log = Log::default();
    let l = log.clone();
    app.global::<MediaStore>().on_command(move |n, a| {
        l.borrow_mut()
            .push(format!("{n} {}", a.replace('\u{1f}', " ")))
    });
    log
}

fn assert_message_menu(app: &AppWindow, what: &str) {
    assert!(app.get_menu_open(), "{what}");
    assert_eq!(app.get_menu_image_url(), "", "{what}");
    assert_eq!(app.get_menu_link_url(), "", "{what}");
    let labels = menu_labels(app);
    assert!(
        labels.contains(&"Reply with quote".to_string())
            && !labels.contains(&"Copy image".to_string()),
        "{what}: {labels:?}"
    );
}

#[test]
fn each_action_is_for_the_picture_that_was_clicked() {
    let app = app_with_messages(vec![
        with_pictures("m1", "three pictures", &["a", "b", "c"], true),
        with_pictures("m2", "one picture", &["d"], true),
    ]);
    let log = media_log(&app);
    for (row, n, id, name) in [
        (0, 1, "m1", "a"),
        (0, 2, "m1", "b"),
        (0, 3, "m1", "c"),
        (1, 1, "m2", "d"),
    ] {
        let url = address(name);
        for (action, command) in [
            ("Open", format!("image {id}|{url}")),
            ("Copy image", format!("image-do copy {id} {url}")),
            ("Download", format!("image-do download {id} {url}")),
            ("Open in browser", format!("image-do browser {id} {url}")),
        ] {
            right_click(&app, picture(&rows(&app)[row], n));
            assert!(app.get_menu_open(), "{name}");
            assert_eq!(app.get_menu_msg().id, id);
            assert_eq!(menu_labels(&app), ROWS, "{name}");
            click(&menu_item(&app, action));
            assert!(!app.get_menu_open(), "{name}: {action}");
            assert_eq!(log.take(), [command], "{name}: {action}");
        }
    }
}

#[test]
fn a_picture_between_the_lines_has_its_menu() {
    let app = app_with_messages(vec![Msg {
        parts: ModelRc::new(VecModel::from(vec![
            BodyPart {
                body: slint::StyledText::from_plain_text("before"),
                ..Default::default()
            },
            BodyPart {
                is_images: true,
                images: pictures(&["a", "b"], true),
                grid_w: 244.,
                grid_h: 90.,
                ..Default::default()
            },
        ])),
        ..msg("m1", "before", false)
    }]);
    right_click(&app, picture(&rows(&app)[0], 2));
    assert_eq!(app.get_menu_image_url(), address("b"));
    assert_eq!(menu_labels(&app), ROWS);
}

/// The words and the room beside the bubble keep the message menu, also straight after a picture
/// menu (the same press closes it), and so does the Menu key.
#[test]
fn the_rest_of_a_picture_message_keeps_the_message_menu() {
    let app = app_with_messages(vec![with_pictures(
        "m1",
        "look at this",
        &["a", "b", "c"],
        true,
    )]);
    let row = rows(&app).remove(0);
    let (_, t, r, b) = rect(&row);
    right_click(&app, words(&row));
    assert_message_menu(&app, "the words");
    for (what, spot) in [
        ("the words, after a picture", words(&row)),
        (
            "beside the bubble, after a picture",
            LogicalPosition::new(r - 40., (t + b) / 2.),
        ),
    ] {
        app.set_menu_open(false);
        right_click(&app, picture(&row, 1));
        assert_eq!(menu_labels(&app), ROWS);
        right_click(&app, spot);
        assert_message_menu(&app, what);
    }

    app.set_menu_open(false);
    right_click(&app, picture(&row, 1));
    app.set_menu_open(false);
    app.set_msg_focus_tick(app.get_msg_focus_tick() + 1);
    settle();
    press_key(&app, Key::Menu);
    assert_message_menu(&app, "the Menu key");
}

/// A picture that is not shown (still loading, or it could not be read): only Open, whose viewer
/// reads it again, the same as a left click.
#[test]
fn a_picture_that_is_not_loaded_offers_only_open() {
    let app = app_with_messages(vec![with_pictures("m1", "look", &["a", "b"], false)]);
    let log = media_log(&app);
    right_click(&app, picture(&rows(&app)[0], 2));
    assert_eq!(menu_labels(&app), ["Open"]);
    click(&menu_item(&app, "Open"));
    assert_eq!(*log.borrow(), [format!("image m1|{}", address("b"))]);
}

/// The button went down on a picture of m1 and up over m2: m2's menu is not for m1's picture.
#[test]
fn a_press_on_a_picture_that_ends_on_another_message_is_not_for_that_picture() {
    let app = app_with_messages(vec![with_pictures("m1", "look", &["a"], true)]);
    right_click(&app, picture(&rows(&app)[0], 1));
    let links = app.global::<LinkStore>();
    links.invoke_menu_for(true, false, "m1".into());
    assert_eq!(app.get_menu_image_url(), address("a"));
    links.invoke_menu_for(true, false, "m2".into());
    assert_eq!(app.get_menu_image_url(), "");
}
