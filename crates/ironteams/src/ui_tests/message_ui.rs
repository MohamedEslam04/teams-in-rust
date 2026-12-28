//! What a message shows and offers beyond its words: code in a box with a Copy button, the
//! message menu's "Copy text", and the drop zone over a chat while a file is dragged in.
//! (Mentions in the message's color are `markdown::tests`: `StyledText` has no element to find.)

use super::*;
use crate::{BodyPart, MediaStore, QuoteItem};

/// Records the `MediaStore` commands as `"media <name> <argument>"`.
fn media_log(app: &AppWindow) -> Log {
    let log = Log::default();
    let l = log.clone();
    app.global::<MediaStore>()
        .on_command(move |n, a| l.borrow_mut().push(format!("media {n} {a}")));
    log
}

fn text_part(text: &str) -> BodyPart {
    BodyPart {
        body: slint::StyledText::from_plain_text(text),
        ..Default::default()
    }
}

fn code_part(code: &str) -> BodyPart {
    BodyPart {
        code: code.into(),
        is_code: true,
        ..Default::default()
    }
}

/// One picture of `w` by `h` placed between the lines of a message.
fn picture_part(w: f32, h: f32) -> BodyPart {
    BodyPart {
        is_images: true,
        images: ModelRc::new(VecModel::from(vec![crate::ImageItem {
            url: "https://pics.invalid/1.png".into(),
            w,
            h,
            ..Default::default()
        }])),
        grid_w: w,
        grid_h: h,
        ..Default::default()
    }
}

/// A row whose text is `before`, a block of `code` and `after`.
fn with_code(id: &str, code: &str) -> Msg {
    let mut m = msg(id, &format!("before\n{code}\nafter"), false);
    m.parts = ModelRc::new(VecModel::from(vec![
        text_part("before"),
        code_part(code),
        text_part("after"),
    ]));
    m
}

fn code_blocks(app: &AppWindow) -> Vec<ElementHandle> {
    let mut v: Vec<_> = ElementHandle::find_by_element_type_name(app, "CodeBlock").collect();
    v.sort_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
    v
}

fn bottom(e: &ElementHandle) -> f32 {
    e.absolute_position().y + e.size().height
}

#[test]
fn code_is_drawn_in_a_block_that_the_row_makes_room_for() {
    let app = app_with_messages(vec![
        with_code("m1", "let a = 1;\nlet b = 2;"),
        msg("m2", "plain", false),
    ]);
    let blocks = code_blocks(&app);
    assert_eq!(blocks.len(), 1, "one block, and none for the plain row");
    let rows = rows(&app);
    let block = &blocks[0];
    assert!(block.size().height > 30., "the block has a body");
    assert!(
        block.absolute_position().y >= rows[0].absolute_position().y,
        "the block starts inside its row"
    );
    assert!(
        bottom(block) <= bottom(&rows[0]) + 0.5,
        "the row ends below the block: block {}, row {}",
        bottom(block),
        bottom(&rows[0])
    );
    assert!(
        rows[1].absolute_position().y >= bottom(block) - 0.5,
        "the next row starts below the block"
    );
}

/// A picture wider than the bubble's room shrinks to it, keeping its shape: at its own size it
/// pushed the bubble past `max-bubble` (in a channel thread's narrow panel, past the panel's edge).
#[test]
fn a_picture_wider_than_the_bubble_shrinks_to_fit_it() {
    let mut m = msg("m1", "a wide picture", false);
    m.images = ModelRc::new(VecModel::from(vec![crate::ImageItem {
        url: "https://pics.invalid/wide.png".into(),
        w: 2000.,
        h: 1000.,
        ..Default::default()
    }]));
    m.grid_w = 2000.;
    m.grid_h = 1000.;
    let app = app_with_messages(vec![m]);
    let grids: Vec<_> = ElementHandle::find_by_element_type_name(&app, "ImageGrid").collect();
    assert_eq!(grids.len(), 1);
    let bubble = bubble_of(&app, &rows(&app)[0]);
    let (g, b) = (&grids[0], &bubble);
    let (gx, bx) = (g.absolute_position().x, b.absolute_position().x);
    assert!(
        g.size().width < 2000. && gx + g.size().width <= bx + b.size().width + 0.5,
        "the grid ({gx}, {}) fits the bubble ({bx}, {})",
        g.size().width,
        b.size().width
    );
    assert!((g.size().height - g.size().width / 2.).abs() < 1.);
}

/// A picture put between two lines of a message is drawn between them. It was always drawn under
/// all of the text, wherever it was placed.
#[test]
fn a_picture_between_the_lines_is_drawn_between_them() {
    let mut m = msg("m1", "above\n🖼\nbelow", false);
    // Code blocks above and below: the text runs have no element to measure.
    m.parts = ModelRc::new(VecModel::from(vec![
        code_part("above"),
        picture_part(120., 80.),
        code_part("below"),
    ]));
    let app = app_with_messages(vec![m, msg("m2", "plain", false)]);
    let log = media_log(&app);
    let grids: Vec<_> = ElementHandle::find_by_element_type_name(&app, "ImageGrid").collect();
    assert_eq!(grids.len(), 1, "one grid, in the text, and none under it");
    let grid = &grids[0];
    assert!(
        (grid.size().height - 80.).abs() < 0.5,
        "the grid keeps its size: {}",
        grid.size().height
    );
    let blocks = code_blocks(&app);
    assert_eq!(blocks.len(), 2);
    assert!(
        grid.absolute_position().y >= bottom(&blocks[0]) - 0.5,
        "the picture is below the first line: picture {}, line {}",
        grid.absolute_position().y,
        bottom(&blocks[0])
    );
    assert!(
        bottom(grid) <= blocks[1].absolute_position().y + 0.5,
        "the picture is above the last line: picture {}, line {}",
        bottom(grid),
        blocks[1].absolute_position().y
    );
    let rows = rows(&app);
    assert!(
        rows[1].absolute_position().y >= bottom(&blocks[1]) - 0.5,
        "the row makes room for all of it"
    );
    // The placed picture opens the viewer as a picture of the grid under the text does.
    find_label(&app, "Open image 1")
        .into_iter()
        .find(|e| e.accessible_role() == Some(testing::AccessibleRole::Button))
        .expect("the picture's button")
        .invoke_accessible_default_action();
    assert_eq!(*log.borrow(), ["media image m1|https://pics.invalid/1.png"]);
}

#[test]
fn a_longer_code_block_is_taller() {
    let one = app_with_messages(vec![with_code("m1", "a")]);
    let three = app_with_messages(vec![with_code("m1", "a\nb\nc")]);
    let (h1, h3) = (
        code_blocks(&one)[0].size().height,
        code_blocks(&three)[0].size().height,
    );
    assert!(h3 > h1 + 10., "three lines {h3}px, one line {h1}px");
}

#[test]
fn a_message_without_code_has_no_block() {
    let app = app_with_messages(vec![msg("m1", "just words", false)]);
    assert!(code_blocks(&app).is_empty());
}

#[test]
fn the_copy_button_of_a_block_copies_exactly_its_code() {
    let code = "fn main() {\n    println!(\"hi\");\n}";
    let app = app_with_messages(vec![with_code("m1", code)]);
    let log = media_log(&app);
    let button = ElementHandle::find_by_element_id(&app, "CodeBlock::copy-button")
        .next()
        .expect("the block's copy button");
    assert_eq!(label(&button), "Copy code");
    button.invoke_accessible_default_action();
    assert_eq!(*log.borrow(), [format!("media text-copy {code}")]);
}

#[test]
fn the_message_menu_copies_the_text_of_the_message() {
    let app = app_with_messages(vec![msg("m1", "hello there", false)]);
    let log = media_log(&app);
    open_menu(&app, &rows(&app)[0]);
    click(&menu_item(&app, "Copy text"));
    assert_eq!(*log.borrow(), ["media text-copy hello there"]);
    assert!(!app.get_menu_open(), "the menu closes");
}

#[test]
fn copy_text_is_not_offered_without_text_nor_for_system_and_deleted_rows() {
    let app = app_with_messages(vec![msg("m1", "", false)]);
    open_menu(&app, &rows(&app)[0]);
    let labels = menu_labels(&app);
    assert!(!labels.contains(&"Copy text".to_string()), "{labels:?}");
    assert!(
        labels.contains(&"Copy message link".to_string()),
        "{labels:?}"
    );

    for (what, m) in [
        (
            "system",
            Msg {
                system: true,
                ..msg("s1", "Alex was added", false)
            },
        ),
        (
            "deleted",
            Msg {
                deleted: true,
                ..msg("d1", "was said", false)
            },
        ),
    ] {
        app.set_menu_open(false);
        app.set_menu_msg(m);
        app.set_menu_open(true);
        let labels = menu_labels(&app);
        assert!(
            !labels.contains(&"Copy text".to_string()),
            "{what}: {labels:?}"
        );
    }
}

fn drop_zone_shown(app: &AppWindow) -> bool {
    !find_label(app, "Drop to attach").is_empty()
}

#[test]
fn the_drop_zone_shows_over_a_chat_only_while_a_file_is_dragged_over_the_window() {
    let app = app_with_messages(vec![msg("m1", "hi", false)]);
    assert!(!drop_zone_shown(&app), "nothing is dragged");
    app.set_file_hover(true);
    assert!(drop_zone_shown(&app), "a file is over the window");
    let frame = ElementHandle::find_by_element_id(&app, "DropZone::frame")
        .next()
        .expect("the dashed frame");
    assert!(frame.size().width > 200. && frame.size().height > 200.);
    app.set_file_hover(false);
    assert!(!drop_zone_shown(&app), "the file left or was dropped");
}

#[test]
fn the_drop_zone_stays_hidden_where_a_drop_is_not_an_attachment() {
    let app = app_with_messages(vec![msg("m1", "hi", false)]);
    app.set_file_hover(true);
    assert!(drop_zone_shown(&app));

    app.set_view("activity".into());
    assert!(!drop_zone_shown(&app), "not a chat page");

    app.set_view("chat".into());
    assert!(drop_zone_shown(&app), "back on the chat");
    app.set_current_id("".into());
    assert!(!drop_zone_shown(&app), "no chat is open");
}

fn quote_item(author: &str, text: &str, time: &str, rtl: bool) -> QuoteItem {
    QuoteItem {
        author: author.into(),
        text: text.into(),
        id: "1731234100000".into(),
        time: time.into(),
        rtl,
    }
}

#[test]
fn a_message_that_quotes_three_messages_draws_three_cards() {
    let mut m = msg("m1", "my answer", false);
    m.quotes = ModelRc::new(VecModel::from(vec![
        quote_item(
            "Sara Hassan",
            "first line\nsecond line",
            "11/23/2026 11:50 AM",
            false,
        ),
        quote_item("Omar Ali", "بص انا غلطت\nخلاص", "11/23/2026 11:52 AM", true),
        quote_item("Sara Hassan", "third", "11/23/2026 11:54 AM", false),
    ]));
    let app = app_with_messages(vec![m]);
    let row = rows(&app).remove(0);
    let all = super::overflow::texts(&row);
    let find = |text: &str| -> ElementHandle {
        let mut hits = all.iter().filter(|t| label(t) == text);
        let hit = hits.next().unwrap_or_else(|| panic!("no text {text:?}"));
        assert!(hits.next().is_none(), "{text:?} drawn once");
        hit.clone()
    };
    let bodies = [
        find("first line\nsecond line"),
        find("بص انا غلطت\nخلاص"),
        find("third"),
    ];
    // Each card has its author and its time.
    find("Omar Ali");
    find("11/23/2026 11:52 AM");
    find("11/23/2026 11:54 AM");
    // The cards stack in order.
    let tops: Vec<f32> = bodies.iter().map(|b| b.absolute_position().y).collect();
    assert!(tops[0] < tops[1] && tops[1] < tops[2], "{tops:?}");
    // The quoted lines keep their break: two lines are taller than one.
    assert!(bodies[0].size().height > bodies[2].size().height + 5.);
    super::overflow::assert_texts_inside(&row, "row with three quote cards");
    // No raw markup or quote marks leak as text.
    assert!(all.iter().all(|t| !label(t).contains(['<', '>'])));
}

/// One 222-character run with no space, as a token, a long URL or a file path is.
const UNBROKEN: &str = "blobq7f3a9c1e5d2b8046fa1c3d5e7b9a2c4e6f8013579bdf02468ace13579bdf02468ace97531eca86420fdb97531eca86420fdb2468ace13579bdf02468ace13579bdf97531eca86420fdb97531eca86420fdb13579bdf02468ace13579bdf02468acef0e1d2c3b4a59687a0b1c2";

/// A bubble stays inside its row and inside the widest a bubble may be: a word longer than the
/// bubble wraps in it (Teams breaks such a word), it does not push the bubble off the pane.
fn assert_bubble_fits(app: &AppWindow, what: &str) {
    let rows = rows(app);
    let (row, bubble) = (&rows[0], bubble_of(app, &rows[0]));
    let (row_edge, bubble_edge) = (span(row).1, span(&bubble).1);
    assert!(
        bubble_edge <= row_edge + 0.5,
        "{what}: the bubble ends at {bubble_edge}, past its row at {row_edge}"
    );
    assert!(
        bubble.size().width <= 721.,
        "{what}: the bubble is {} wide",
        bubble.size().width
    );
}

#[test]
fn a_word_longer_than_the_bubble_wraps_inside_it() {
    assert_eq!(UNBROKEN.len(), 222, "the token is as long as the real one");
    let app = app_with_messages(vec![msg("m1", UNBROKEN, false)]);
    assert_bubble_fits(&app, "a plain message");

    let mut coded = with_code("m2", "let a = 1;");
    coded.parts = ModelRc::new(VecModel::from(vec![
        text_part(UNBROKEN),
        code_part("let a = 1;"),
    ]));
    let app = app_with_messages(vec![coded]);
    assert_bubble_fits(&app, "a message with a code block");
}

// ---- Tables ----

/// The table IronTeams' own composer sent for a Markdown `| a | b |` table: drawn as loose boxed
/// words before tables were drawn as tables.
const COMPOSER_TABLE: &str = "<table>\n<thead>\n<tr>\n<th>التيكت</th>\n<th>الرابط</th>\n<th>سبب الإشكال</th>\n</tr>\n</thead>\n<tbody>\n<tr>\n<td>CPS-173</td>\n<td>فتح التيكت</td>\n<td>حساب فائدة القرض البنكي التقليدي ورسوم التمويل المرتبطة به، لو كانت زيادة على القرض مقابل الزمن.</td>\n</tr>\n</tbody>\n</table>";

/// A row whose body is `html`, its parts made the way the app makes them (`msg_memo::parse`, then
/// `ui::body_part`).
fn from_html(id: &str, html: &str) -> Msg {
    let mut r = crate::markdown::render_blocks(&render::parse_teams_html(html));
    crate::markdown::upgrade_rich(&mut r, html);
    let mut m = msg(id, &r.plain, false);
    m.rtl = r.rtl;
    let mut no_grids = std::iter::empty::<(Vec<crate::data::ImgData>, f32, f32)>();
    m.parts = ModelRc::new(VecModel::from(
        r.segments
            .iter()
            .map(|s| crate::ui::body_part(s, &mut no_grids))
            .collect::<Vec<_>>(),
    ));
    m
}

fn tables(app: &AppWindow) -> Vec<ElementHandle> {
    ElementHandle::find_by_element_type_name(app, "MessageTable").collect()
}

/// The cell that shows `text`: a text element of its own, labelled with its words.
fn table_cell(app: &AppWindow, text: &str) -> ElementHandle {
    let mut hits = find_label(app, text)
        .into_iter()
        .filter(|e| e.accessible_role() == Some(testing::AccessibleRole::Text));
    let hit = hits.next().unwrap_or_else(|| panic!("no cell {text:?}"));
    assert!(hits.next().is_none(), "{text:?} is one cell");
    hit
}

fn inside(inner: &ElementHandle, outer: &ElementHandle) -> bool {
    let (i, o) = (inner.absolute_position(), outer.absolute_position());
    i.x >= o.x - 0.5
        && i.y >= o.y - 0.5
        && i.x + inner.size().width <= o.x + outer.size().width + 0.5
        && i.y + inner.size().height <= o.y + outer.size().height + 0.5
}

#[test]
fn a_table_message_draws_its_cells_as_a_table_in_its_bubble() {
    let app = app_with_messages(vec![
        from_html("m1", COMPOSER_TABLE),
        msg("m2", "after", false),
    ]);
    let found = tables(&app);
    assert_eq!(found.len(), 1, "one table, and none for the plain row");
    let table = &found[0];
    assert_eq!(
        table.accessible_role(),
        Some(testing::AccessibleRole::Table)
    );
    let rows = rows(&app);
    let bubble = bubble_of(&app, &rows[0]);
    assert!(inside(table, &bubble), "the table stays in its bubble");
    assert!(
        rows[1].absolute_position().y >= table.absolute_position().y + table.size().height - 0.5,
        "the next row starts below the table"
    );

    let head = [
        table_cell(&app, "التيكت"),
        table_cell(&app, "الرابط"),
        table_cell(&app, "سبب الإشكال"),
    ];
    let body = [
        table_cell(&app, "CPS-173"),
        table_cell(&app, "فتح التيكت"),
        table_cell(
            &app,
            "حساب فائدة القرض البنكي التقليدي ورسوم التمويل المرتبطة به، لو كانت زيادة على القرض مقابل الزمن.",
        ),
    ];
    for cell in head.iter().chain(&body) {
        assert!(inside(cell, table), "every cell is inside the table");
    }
    // The header row is above the body row, and each column lines up from row to row.
    for (h, b) in head.iter().zip(&body) {
        assert!(h.absolute_position().y < b.absolute_position().y);
        assert!(
            (h.absolute_position().x - b.absolute_position().x).abs() < 1.,
            "a column starts at one place"
        );
        assert!(
            (h.size().width - b.size().width).abs() < 1.,
            "a column is one width"
        );
    }
    // The columns run left to right, the sentence's the widest; its words wrap in its cell.
    assert!(head[0].absolute_position().x < head[1].absolute_position().x);
    assert!(head[1].absolute_position().x < head[2].absolute_position().x);
    assert!(body[2].size().width > body[0].size().width);
    assert!(
        body[2].size().height > head[2].size().height + 5.,
        "the sentence takes more than one line"
    );
}

#[test]
fn a_table_wider_than_the_bubble_narrows_its_columns_and_stays_inside() {
    let long = "a sentence long enough to need more than a line in any cell of a narrow column";
    let cells = (1..=6)
        .map(|i| format!("<td>{i} {long}</td>"))
        .collect::<Vec<_>>()
        .concat();
    let heads = (1..=6)
        .map(|i| format!("<th>Column {i}</th>"))
        .collect::<Vec<_>>()
        .concat();
    let html = format!("<p>before</p><table><tr>{heads}</tr><tr>{cells}</tr></table><p>after</p>");
    for width in [1200., 700.] {
        let app = app_with_messages(vec![from_html("m1", &html)]);
        app.window().set_size(LogicalSize::new(width, 800.));
        let found = tables(&app);
        let table = &found[0];
        let rows = rows(&app);
        let bubble = bubble_of(&app, &rows[0]);
        assert!(
            inside(table, &bubble),
            "{width}: the table stays in its bubble"
        );
        assert!(
            span(&bubble).1 <= span(&rows[0]).1 + 0.5,
            "{width}: the bubble stays in its row"
        );
        for i in 1..=6 {
            let cell = table_cell(&app, &format!("{i} {long}"));
            assert!(
                inside(&cell, table),
                "{width}: cell {i} is inside the table"
            );
            let head = table_cell(&app, &format!("Column {i}"));
            assert!(
                inside(&head, table),
                "{width}: header {i} is inside the table"
            );
        }
    }
}

/// The bubble and the first picture grid (if any) of the only message `m`, as (left, width).
fn bubble_and_grid(m: Msg) -> ((f32, f32), Option<(f32, f32)>) {
    let app = app_with_messages(vec![m]);
    let at = |e: ElementHandle| (e.absolute_position().x, e.size().width);
    let bubble = ElementHandle::find_by_element_id(&app, "MessageRow::bubble")
        .next()
        .expect("the bubble");
    let grid = ElementHandle::find_by_element_type_name(&app, "ImageGrid").next();
    (at(bubble), grid.map(at))
}

/// A picture and a video clip have a fixed width. It must not become the widest the bubble can
/// be: the words under or over them were wrapped to the picture's width.
#[test]
fn a_picture_or_a_clip_does_not_narrow_the_words_of_its_message() {
    let words = "the note is on the test server now, under the agent instructions";
    let alone = bubble_and_grid(msg("m1", words, true)).0.1;
    // Wider than the clip's card (260px and the padding), or the clip case proves nothing.
    assert!(alone > 300., "the words alone: {alone}");

    let mut under = msg("m1", words, true);
    let part = picture_part(160., 110.);
    under.images = part.images.clone();
    under.grid_w = 160.;
    under.grid_h = 110.;
    let ((left, width), grid) = bubble_and_grid(under.clone());
    assert_eq!(width, alone, "a picture under the words");
    let (x, w) = grid.expect("the picture");
    assert_eq!(w, 160., "the picture keeps its size");
    assert!(
        x - left < 30.,
        "under left-to-right words it is on the left"
    );

    under.rtl = true;
    let ((left, width), grid) = bubble_and_grid(under.clone());
    let (x, w) = grid.expect("the picture");
    assert!(
        left + width - (x + w) < 30.,
        "under right-to-left words it is on the right"
    );

    let mut between = msg("m1", words, true);
    between.parts = ModelRc::new(VecModel::from(vec![text_part(words), part]));
    assert_eq!(
        bubble_and_grid(between).0.1,
        alone,
        "a picture between the lines"
    );

    let mut clip = msg("m1", words, true);
    clip.videos = ModelRc::new(VecModel::from(vec![crate::VideoClipItem::default()]));
    assert!(
        bubble_and_grid(clip).0.1 >= alone,
        "a video clip under the words"
    );

    under.rtl = false;
    under.plain = "".into();
    under.body = Default::default();
    let width = bubble_and_grid(under).0.1;
    assert!(width < 220., "a picture alone keeps its own width: {width}");
}
