//! Teams HTML <-> toolkit-agnostic rich text.
//!
//! [`parse_teams_html`] turns the HTML Teams sends as message content into a
//! [`RichText`] a UI can render; [`text_to_teams_html`] and [`reply_html`] go
//! the other way for the composer.

mod compose;
mod composer_source;
pub mod edit;
pub mod lines;
mod links;
mod markdown_out;
mod parse;
mod quotes;
mod rich;
mod tickets;

pub use compose::{reply_html, reply_quote_html, text_to_teams_html};
pub use composer_source::{composer_source, image_blocks};
pub use links::{
    is_loop_link, is_meeting_link, linkify, linkify_doc, linkify_spans, links, loop_title,
};
pub use markdown_out::markdown_to_teams_html;
pub use parse::parse_teams_html;
pub use quotes::{QuoteSplit, split_quote_blocks};
pub use rich::{
    ListItem, RichBlock, RichDoc, RichList, RichTable, TableCell, markdown_to_composer_html,
    markdown_to_composer_html_with_tickets, markdown_to_rich, parse_rich_html,
};
pub use tickets::{
    TicketMap, TicketParts, TicketRow, candidates as ticket_candidates, is_ticket_link_text,
    linkify_ticket_spans, linkify_tickets, linkify_tickets_doc,
};

use unicode_bidi::BidiClass;

/// Base text direction of a paragraph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Ltr,
    Rtl,
}

/// Teams composer font sizes (`xx-small` / `x-large`; normal is `None`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontSize {
    Small,
    Large,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub code: bool,
    /// Text color as lowercase `#rrggbb`. Only set by [`parse_rich_html`].
    pub color: Option<String>,
    /// Highlight (background) color as lowercase `#rrggbb`. Only set by
    /// [`parse_rich_html`].
    pub highlight: Option<String>,
    /// Only set by [`parse_rich_html`].
    pub size: Option<FontSize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    /// May contain `'\n'` for `<br>` line breaks.
    pub text: String,
    pub style: Style,
    pub link: Option<String>,
    /// `Some(itemid)` when this span is a mention (UI highlights it).
    pub mention: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Paragraph {
        dir: Dir,
        spans: Vec<Span>,
    },
    /// Teams reply quote. A message can carry several, one per quoted message.
    Quote {
        message_id: Option<String>,
        author_mri: Option<String>,
        author: Option<String>,
        /// When the quoted message was sent (epoch ms), from the `time` element.
        time_ms: Option<i64>,
        /// One message of a forward (`schema.skype.com/Forward`): it carries no id or author.
        forwarded: bool,
        /// The quoted text; a line break of the original is a `'\n'`.
        preview: String,
        dir: Dir,
    },
    List {
        ordered: bool,
        items: Vec<Vec<Span>>,
    },
    Code {
        text: String,
    },
    /// AMS (or any other http/https) image.
    Image {
        url: String,
        width: Option<u32>,
        height: Option<u32>,
    },
    /// A `<table>`, its cells as the composer model reads them (a list's table stays text).
    Table(RichTable),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RichText {
    pub blocks: Vec<Block>,
}

/// Direction of the first strong character (UAX#9 rule P2), `None` when the
/// text has none (empty, digits, spaces, punctuation, emoji).
pub fn text_direction(text: &str) -> Option<Dir> {
    text.chars()
        .find_map(|c| match unicode_bidi::bidi_class(c) {
            BidiClass::L => Some(Dir::Ltr),
            BidiClass::R | BidiClass::AL => Some(Dir::Rtl),
            _ => None,
        })
}

/// The direction a line is SENT with (`dir` of its `<p>`), which Teams then shows everywhere.
/// Like [`text_direction`], except for a line that starts with an English word but is mostly
/// Arabic: `@Mohamed Hamed ممكن تعمل retest؟` or `PR اترفع على main`. Sent left to right, Teams
/// would put the `؟` at its start and glue the English to the wrong Arabic word, so such a line
/// goes right to left when its Arabic words are at least as many as its English ones. Web
/// addresses and mention placeholders (private-use characters) do not count: a link or a name
/// does not make a sentence English. A line that starts in Arabic stays right to left.
pub fn send_direction(text: &str) -> Option<Dir> {
    let placeholder = |c: char| ('\u{E000}'..='\u{F8FF}').contains(&c);
    let first = text
        .chars()
        .filter(|c| !placeholder(*c))
        .find_map(strong_dir);
    if first != Some(Dir::Ltr) {
        return first;
    }
    let (mut ltr, mut rtl) = (0usize, 0usize);
    for word in text.split_whitespace() {
        let lower = word.to_ascii_lowercase();
        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("www.")
        {
            continue;
        }
        match word
            .chars()
            .filter(|c| !placeholder(*c))
            .find_map(strong_dir)
        {
            Some(Dir::Ltr) => ltr += 1,
            Some(Dir::Rtl) => rtl += 1,
            None => {}
        }
    }
    if rtl > 0 && rtl >= ltr {
        Some(Dir::Rtl)
    } else {
        Some(Dir::Ltr)
    }
}

fn strong_dir(c: char) -> Option<Dir> {
    match unicode_bidi::bidi_class(c) {
        BidiClass::L => Some(Dir::Ltr),
        BidiClass::R | BidiClass::AL => Some(Dir::Rtl),
        _ => None,
    }
}

/// [`text_direction`], `Ltr` when the text has no strong character.
pub fn base_direction(text: &str) -> Dir {
    text_direction(text).unwrap_or(Dir::Ltr)
}

/// The direction of every line of `text`, one entry per `'\n'`-separated line.
/// A line without a strong character takes the direction of the line before
/// it (`initial` for the first line), the way a reader sees an emoji-only
/// line between two paragraphs.
pub fn line_directions(text: &str, initial: Dir) -> Vec<Dir> {
    let mut previous = initial;
    text.split('\n')
        .map(|line| {
            previous = text_direction(line).unwrap_or(previous);
            previous
        })
        .collect()
}

fn spans_text(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

/// A bidi embedding, override or isolate control (U+202A..U+202E, U+2066..U+2069).
fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// `text` without bidi embedding, override and isolate controls. Shown as they are, they let a
/// message or a name turn the text after them around (`invoice\u{202e}fdp.exe` reads as
/// "invoiceexe.pdf"); each line already takes its direction from its first strong character.
pub fn strip_bidi_controls(text: &str) -> String {
    if text.contains(is_bidi_control) {
        text.chars().filter(|&c| !is_bidi_control(c)).collect()
    } else {
        text.to_owned()
    }
}

/// The first `max` characters of `text` as a reader counts them (grapheme clusters), so a cut
/// never splits a flag, a family or a skin tone, or a letter from its marks.
pub fn clip_graphemes(text: &str, max: usize) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    text.graphemes(true).take(max).collect()
}

/// Single string for chat-list previews and notifications: blocks joined by
/// `"\n"`, quotes as `"> preview"`, images as `"[image]"`, list items as
/// `"- item"` / `"1. item"`, a table's rows one per line (see [`RichTable::plain`]).
pub fn plain_text(rt: &RichText) -> String {
    let mut lines: Vec<String> = Vec::with_capacity(rt.blocks.len());
    for block in &rt.blocks {
        match block {
            // A blank line between paragraphs is for the bubble: a preview or notification gains
            // no empty line from it.
            Block::Paragraph { spans, .. } if spans.is_empty() => {}
            Block::Paragraph { spans, .. } => lines.push(spans_text(spans)),
            Block::Quote { preview, .. } => {
                lines.push(format!("> {}", preview.replace('\n', " ")));
            }
            Block::List { ordered, items } => {
                for (i, item) in items.iter().enumerate() {
                    let text = spans_text(item);
                    lines.push(if *ordered {
                        format!("{}. {text}", i + 1)
                    } else {
                        format!("- {text}")
                    });
                }
            }
            Block::Code { text } => lines.push(text.clone()),
            Block::Image { .. } => lines.push("[image]".to_owned()),
            Block::Table(table) => lines.push(table.plain()),
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(text: &str) -> Span {
        Span {
            text: text.into(),
            style: Style::default(),
            link: None,
            mention: None,
        }
    }

    #[test]
    fn direction_arabic_first() {
        assert_eq!(base_direction("تمام 👍 هراجع الـ PR"), Dir::Rtl);
    }

    #[test]
    fn direction_english_first() {
        assert_eq!(base_direction("Quick question: هل الـ endpoint"), Dir::Ltr);
    }

    #[test]
    fn direction_skips_neutrals_and_digits() {
        assert_eq!(base_direction("123 !? 👍 مرحبا"), Dir::Rtl);
        assert_eq!(base_direction("123 !? hello"), Dir::Ltr);
    }

    #[test]
    fn direction_no_strong_is_ltr() {
        assert_eq!(base_direction(""), Dir::Ltr);
        assert_eq!(base_direction("123 !? 👍"), Dir::Ltr);
    }

    #[test]
    fn text_direction_follows_the_first_strong_character() {
        assert_eq!(text_direction("حاضر"), Some(Dir::Rtl));
        assert_eq!(text_direction("ok حاضر"), Some(Dir::Ltr));
        assert_eq!(text_direction("123 حاضر"), Some(Dir::Rtl));
        assert_eq!(text_direction("  @Ahmed حاضر"), Some(Dir::Ltr));
        assert_eq!(text_direction("  @أحمد hello"), Some(Dir::Rtl));
    }

    #[test]
    fn a_mostly_arabic_line_that_starts_in_english_is_sent_right_to_left() {
        // The line that came out scrambled in a group (the mention is a placeholder by then).
        assert_eq!(
            send_direction("\u{E000}0\u{E001} ممكن تعمل retest؟ ولو تمام نطلع 2 و3 برودكشن"),
            Some(Dir::Rtl)
        );
        assert_eq!(send_direction("PR اترفع على main"), Some(Dir::Rtl));
        assert_eq!(send_direction("ok تمام"), Some(Dir::Rtl));
        assert_eq!(
            send_direction("PR https://github.com/o/r/pull/1395 اترفع"),
            Some(Dir::Rtl)
        );
        assert_eq!(
            send_direction("Thanks يا Ahmed, see you tomorrow"),
            Some(Dir::Ltr)
        );
        assert_eq!(
            send_direction("AGH-12162: https://linear.app/x"),
            Some(Dir::Ltr)
        );
        assert_eq!(send_direction("حاضر, PR done"), Some(Dir::Rtl));
        assert_eq!(send_direction("123 ..."), None);
    }

    #[test]
    fn text_direction_is_none_without_a_strong_character() {
        assert_eq!(text_direction(""), None);
        assert_eq!(text_direction("  \t"), None);
        assert_eq!(text_direction("123 !? 👍"), None);
        assert_eq!(text_direction("👍"), None);
    }

    #[test]
    fn each_line_has_its_own_direction() {
        assert_eq!(
            line_directions("Hi team\nحاضر\nok تمام", Dir::Ltr),
            [Dir::Ltr, Dir::Rtl, Dir::Ltr]
        );
        // A line without a strong character follows the line before it.
        assert_eq!(
            line_directions("حاضر\n👍\n\nok", Dir::Ltr),
            [Dir::Rtl, Dir::Rtl, Dir::Rtl, Dir::Ltr]
        );
        assert_eq!(line_directions("", Dir::Ltr), [Dir::Ltr]);
        assert_eq!(line_directions("👍", Dir::Rtl), [Dir::Rtl]);
    }

    #[test]
    fn direction_other_rtl_scripts() {
        assert_eq!(base_direction("שלום"), Dir::Rtl); // Hebrew
        assert_eq!(base_direction("ܫܠܡܐ"), Dir::Rtl); // Syriac
        assert_eq!(base_direction("ހަށަ"), Dir::Rtl); // Thaana
        assert_eq!(base_direction("\u{FE8D}\u{FEE3}"), Dir::Rtl); // Arabic presentation forms-B
        assert_eq!(base_direction("\u{FB50}"), Dir::Rtl); // Arabic presentation forms-A
    }

    #[test]
    fn plain_text_all_blocks() {
        let rt = RichText {
            blocks: vec![
                Block::Quote {
                    message_id: None,
                    author_mri: None,
                    author: None,
                    time_ms: None,
                    forwarded: false,
                    preview: "orig".into(),
                    dir: Dir::Ltr,
                },
                Block::Paragraph {
                    dir: Dir::Ltr,
                    spans: vec![span("hello "), span("world")],
                },
                Block::Image {
                    url: "https://x/y".into(),
                    width: None,
                    height: None,
                },
                Block::Code {
                    text: "a\nb".into(),
                },
                Block::List {
                    ordered: true,
                    items: vec![vec![span("one")], vec![span("two")]],
                },
                Block::List {
                    ordered: false,
                    items: vec![vec![span("x")]],
                },
            ],
        };
        assert_eq!(
            plain_text(&rt),
            "> orig\nhello world\n[image]\na\nb\n1. one\n2. two\n- x"
        );
    }

    #[test]
    fn plain_text_of_a_table_is_a_line_per_row_with_its_cells_apart() {
        let row = |cells: &[&str]| -> Vec<TableCell> {
            cells
                .iter()
                .map(|c| TableCell::new(vec![span(c)]))
                .collect()
        };
        let rt = RichText {
            blocks: vec![
                Block::Paragraph {
                    dir: Dir::Ltr,
                    spans: vec![span("before")],
                },
                Block::Table(RichTable {
                    rows: vec![
                        row(&["Name", "Note"]),
                        // A row with no text at all is left out.
                        row(&["", " "]),
                        // A cell's own line breaks become spaces: one row stays one line.
                        row(&["Tea", "two\n lines"]),
                        row(&["", "only the second"]),
                    ],
                }),
            ],
        };
        assert_eq!(
            plain_text(&rt),
            "before\nName | Note\nTea | two lines\n | only the second"
        );
    }

    #[test]
    fn bidi_controls_are_dropped_and_other_text_kept() {
        // An override would show `invoice\u{202e}fdp.exe` as "invoiceexe.pdf".
        assert_eq!(
            strip_bidi_controls("invoice\u{202e}fdp.exe"),
            "invoicefdp.exe"
        );
        assert_eq!(
            strip_bidi_controls(
                "a\u{202a}b\u{202b}c\u{202c}d\u{202d}e\u{2066}f\u{2067}g\u{2068}h\u{2069}"
            ),
            "abcdefgh"
        );
        // Marks are kept: they change no order of their own.
        assert_eq!(
            strip_bidi_controls("ok \u{200f}تمام\u{200e}"),
            "ok \u{200f}تمام\u{200e}"
        );
    }

    #[test]
    fn a_clip_never_cuts_an_emoji_or_a_letter_from_its_marks() {
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        assert_eq!(clip_graphemes(&format!("{family}{family}"), 1), family);
        assert_eq!(clip_graphemes("🇪🇬🇸🇦", 1), "🇪🇬");
        assert_eq!(clip_graphemes("👍🏽👍", 1), "👍🏽");
        assert_eq!(clip_graphemes("مَرحبا", 1), "مَ");
        assert_eq!(clip_graphemes("abc", 10), "abc");
    }

    #[test]
    fn plain_text_empty() {
        assert_eq!(plain_text(&RichText::default()), "");
    }
}
