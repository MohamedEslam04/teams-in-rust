//! Rust side of the composer's formatting toolbar (plan chat 5.4): the `FormatApi` global. The
//! composer's text is Markdown-style source; `render::edit` rewrites it for each toolbar action or
//! shortcut, and the preview strip shows the source as the message will look once sent.

use crate::markdown::Rendered;
use crate::{AppWindow, BodyPart, FormatApi, FormatEdit};
use render::edit::{self, History, Snapshot};
use slint::{ComponentHandle, ModelRc, SharedString, StyledText, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

/// `src` as it will be sent (the same HTML the send path builds), read back the way a message
/// bubble reads it. Only the links the HTML really has are links: a bare address Teams would show
/// as text stays text here too.
fn preview_rendered(src: &str) -> Rendered {
    let src = render::lines::trimmed_for_send(src);
    let html = render::markdown_to_composer_html(src);
    let mut r = crate::markdown::render_blocks(&render::parse_teams_html(&html));
    crate::markdown::upgrade_rich_as(&mut r, &html, false);
    r
}

/// The Markdown dialect `StyledText` parses for `src`: the sent HTML's structure, drawn the way
/// an incoming message is drawn.
pub fn preview_markdown(src: &str) -> String {
    preview_rendered(src).markdown
}

/// The preview as the bubble draws the sent message: runs of text (each on its own side), code
/// boxes and tables, in order.
pub fn preview_parts(src: &str) -> Vec<BodyPart> {
    let r = preview_rendered(src);
    if r.segments.is_empty() {
        return vec![BodyPart {
            body: styled(&r.markdown),
            rtl: r.rtl,
            ..BodyPart::default()
        }];
    }
    let mut no_grids = std::iter::empty::<(Vec<crate::data::ImgData>, f32, f32)>();
    r.segments
        .iter()
        .map(|s| crate::ui::body_part(s, &mut no_grids))
        .collect()
}

/// The preview's words, for a screen reader.
pub fn preview_plain(src: &str) -> String {
    preview_rendered(src).plain
}

fn styled(markdown: &str) -> StyledText {
    StyledText::from_markdown(markdown).unwrap_or_else(|_| StyledText::from_plain_text(markdown))
}

fn offset(v: i32) -> usize {
    usize::try_from(v).unwrap_or(0)
}

fn refused() -> FormatEdit {
    FormatEdit {
        ok: false,
        text: SharedString::default(),
        anchor: 0,
        cursor: 0,
    }
}

fn shown(e: edit::Edit) -> FormatEdit {
    FormatEdit {
        ok: true,
        text: e.text.into(),
        anchor: e.anchor as i32,
        cursor: e.cursor as i32,
    }
}

fn snapshot(text: &str, anchor: i32, cursor: i32) -> Snapshot {
    Snapshot {
        text: text.to_string(),
        anchor: offset(anchor),
        cursor: offset(cursor),
    }
}

fn restored(s: Snapshot) -> FormatEdit {
    shown(edit::Edit {
        text: s.text,
        anchor: s.anchor,
        cursor: s.cursor,
    })
}

/// Attaches the formatting functions to a window.
pub fn wire(window: &AppWindow) {
    let api = window.global::<FormatApi>();
    let history = Rc::new(RefCell::new(History::default()));

    let h = history.clone();
    api.on_apply(move |action, text: SharedString, anchor, cursor| {
        match edit::apply(&action, &text, offset(anchor), offset(cursor)) {
            Some(e) => {
                h.borrow_mut()
                    .record(snapshot(&text, anchor, cursor), &e.text);
                shown(e)
            }
            None => refused(),
        }
    });
    let h = history.clone();
    api.on_undo(move |text: SharedString, anchor, cursor| {
        h.borrow_mut()
            .undo(snapshot(&text, anchor, cursor))
            .map_or_else(refused, restored)
    });
    let h = history;
    api.on_redo(move |text: SharedString, anchor, cursor| {
        h.borrow_mut()
            .redo(snapshot(&text, anchor, cursor))
            .map_or_else(refused, restored)
    });
    api.on_shortcut(|key: SharedString, ctrl, alt, shift| {
        edit::shortcut(&key, ctrl, alt, shift).unwrap_or("").into()
    });
    api.on_preview(|text: SharedString| styled(&preview_markdown(&text)));
    api.on_preview_parts(|text: SharedString| ModelRc::new(VecModel::from(preview_parts(&text))));
    api.on_preview_plain(|text: SharedString| preview_plain(&text).into());
    api.on_has_format(|text: SharedString| edit::has_formatting(&text));
    api.on_in_open_fence(|text: SharedString, cursor| {
        render::lines::in_open_fence(&text, offset(cursor))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview_draws_headings_colors_and_tables() {
        let md = preview_markdown(
            "# Title\n\n{color:#ff0000}red{/}\n\n| a | b |\n| --- | --- |\n| 1 | 2 |",
        );
        assert!(md.starts_with("**Title**"), "{md:?}");
        assert!(md.contains("<font color=\"#ff0000\">red</font>"), "{md:?}");
        // The table's rows as lines with their cells apart; never inline code, which `StyledText`
        // boxed word by word (the bubble draws the table itself).
        assert!(md.contains("**a** \\| **b**\\\n1 \\| 2"), "{md:?}");
        assert!(!md.contains('`'), "{md:?}");
        StyledText::from_markdown(&md).expect("Slint parses the preview");
    }

    #[test]
    fn a_plain_draft_previews_as_itself() {
        assert_eq!(preview_markdown("hello"), "hello");
    }

    #[test]
    fn a_typed_address_previews_as_the_link_it_is_sent_as() {
        assert_eq!(
            preview_markdown("PR: https://a.io/p/1"),
            "PR: [https://a.io/p/1](https://a.io/p/1)"
        );
        // Inside code it is sent as text, and the preview does not make a link of it.
        assert!(!preview_markdown("`https://a.io/p/1`").contains("]("));
        assert_eq!(
            preview_plain("PR: https://a.io/p/1"),
            "PR: https://a.io/p/1"
        );
    }

    #[test]
    fn the_preview_parts_are_the_bubble_parts() {
        let parts =
            preview_parts("intro\n```\nlet x = 1;\n```\n| a | b |\n| --- | --- |\n| 1 | 2 |");
        assert!(parts.iter().any(|p| p.is_code), "a code box");
        assert!(parts.iter().any(|p| p.is_table), "a table");
        let one = preview_parts("مرحبا https://a.io");
        assert_eq!(one.len(), 1);
        assert!(one[0].rtl, "a right-to-left line keeps its side");
    }
}
