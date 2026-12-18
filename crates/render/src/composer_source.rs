//! A message's rich content back to the composer's Markdown-style source: the inverse of
//! [`crate::markdown_to_composer_html`]. Editing a sent message puts this text in the editor, so
//! the bold, the lists and the links of the message are still there to change, and sending the
//! edit converts it back.
//!
//! Text that would read as markup when it is converted back (`*`, a line that starts with `# `)
//! gets a backslash, which the converter takes off again.

use crate::compose::escape as escape_html;
use crate::{FontSize, RichBlock, RichDoc, RichList, Span};
use scraper::{ElementRef, Html};

/// The composer source of `doc`: one line per paragraph, `**bold**`, `*italic*`, `++underline++`,
/// `~~strike~~`, `` `code` ``, `[text](url)`, `{color:#rrggbb}`..`{/}`, `# ` headings, `> ` quotes,
/// `- ` and `1. ` lists (two spaces per level), fenced code and pipe tables. A picture is a line
/// `[image N]` (N counts from 1): sending the edit puts the message's own picture N back where
/// that line is (see [`image_blocks`]), and deleting the line removes it.
pub fn composer_source(doc: &RichDoc) -> String {
    let mut lines = Vec::new();
    let mut images = 0;
    for block in &doc.blocks {
        if let RichBlock::Image { .. } = block {
            images += 1;
            lines.push(format!("[image {images}]"));
        } else {
            block_lines(block, &mut lines);
        }
    }
    lines.join("\n")
}

/// The pictures of a message's HTML as the blocks to send them in (`<p><img …></p>`, each `<img>`
/// as the message has it, so a Teams picture keeps its attributes), in the order
/// [`composer_source`] numbers them.
pub fn image_blocks(html: &str) -> Vec<String> {
    let fragment = Html::parse_fragment(html);
    let mut imgs: Vec<(String, String)> = fragment
        .root_element()
        .descendants()
        .filter_map(ElementRef::wrap)
        .filter(|e| e.value().name() == "img")
        .filter_map(|e| Some((e.value().attr("src")?.trim().to_owned(), e.html())))
        .collect();
    crate::parse_rich_html(html)
        .blocks
        .iter()
        .filter_map(|b| match b {
            RichBlock::Image { url, .. } => Some(url),
            _ => None,
        })
        .map(|url| match imgs.iter().position(|(src, _)| src == url) {
            Some(at) => format!("<p>{}</p>", imgs.remove(at).1),
            None => {
                let mut src = String::new();
                escape_html(url, &mut src);
                format!("<p><img src=\"{src}\"></p>")
            }
        })
        .collect()
}

fn block_lines(block: &RichBlock, out: &mut Vec<String>) {
    match block {
        RichBlock::Paragraph(spans) => {
            for line in inline(spans).split('\n') {
                out.push(guard_line_start(line));
            }
        }
        RichBlock::Heading { level, spans } => {
            let level = usize::from((*level).clamp(1, 3));
            out.push(format!("{} {}", "#".repeat(level), inline(spans)));
        }
        RichBlock::Quote(spans) => {
            for line in inline(spans).split('\n') {
                out.push(format!("> {line}"));
            }
        }
        RichBlock::List(list) => list_lines(list, 0, out),
        RichBlock::Code { language, text } => {
            out.push(format!("```{}", language.as_deref().unwrap_or("")));
            out.extend(text.split('\n').map(str::to_string));
            out.push("```".to_string());
        }
        RichBlock::Table(table) => {
            for (i, row) in table.rows.iter().enumerate() {
                let cells: Vec<String> = row
                    .iter()
                    .map(|c| inline(&c.spans).replace('\n', " ").replace('|', "\\|"))
                    .collect();
                out.push(format!("| {} |", cells.join(" | ")));
                if i == 0 {
                    out.push(format!("|{}", " --- |".repeat(cells.len())));
                }
            }
        }
        RichBlock::Rule => out.push("---".to_string()),
        // Numbered by `composer_source`.
        RichBlock::Image { .. } => {}
    }
}

fn list_lines(list: &RichList, depth: usize, out: &mut Vec<String>) {
    let first = list.start.unwrap_or(1);
    for (i, item) in list.items.iter().enumerate() {
        let marker = if list.ordered {
            format!("{}.", first + i as u32)
        } else {
            "-".to_string()
        };
        out.push(format!(
            "{}{marker} {}",
            "  ".repeat(depth),
            inline(&item.spans).replace('\n', " ")
        ));
        for child in &item.children {
            list_lines(child, depth + 1, out);
        }
    }
}

/// The spans of a paragraph; a `'\n'` (a line break) starts a new line of the source.
fn inline(spans: &[Span]) -> String {
    let mut out = String::new();
    for span in spans {
        for (i, piece) in span.text.split('\n').enumerate() {
            if i > 0 {
                out.push('\n');
            }
            styled(span, piece, &mut out);
        }
    }
    out
}

/// One line of a span. The markers go around the words, not the spaces next to them (`** a**`
/// is not bold).
fn styled(span: &Span, piece: &str, out: &mut String) {
    let core = piece.trim();
    if core.is_empty() {
        out.push_str(piece);
        return;
    }
    let lead = &piece[..piece.len() - piece.trim_start().len()];
    let trail = &piece[piece.trim_end().len()..];
    let st = &span.style;
    let mut body = if st.code {
        code_source(core)
    } else {
        let mut b = escape(core);
        if st.strike {
            b = format!("~~{b}~~");
        }
        if st.underline {
            b = format!("++{b}++");
        }
        if st.italic {
            b = format!("*{b}*");
        }
        if st.bold {
            b = format!("**{b}**");
        }
        b
    };
    if let Some(url) = &span.link
        && is_linkable(url)
    {
        body = if ((core == url || crate::links::url_href(core) == *url)
            && body == escape(core)
            && !url.contains(['_', '~', '+', ' ', '(', ')']))
            // A ticket id sent as a link is typed as the id again; sending links it anew.
            || (body == escape(core) && crate::tickets::is_bare_ticket_link(core, url))
        {
            // A pasted address stays the address, not `[a](a)`.
            core.to_string()
        } else {
            format!("[{body}]({})", link_target(url))
        };
    }
    if let Some(c) = &st.highlight {
        body = format!("{{bg:{c}}}{body}{{/}}");
    }
    if let Some(c) = &st.color {
        body = format!("{{color:{c}}}{body}{{/}}");
    }
    if let Some(size) = st.size {
        let name = match size {
            FontSize::Large => "large",
            FontSize::Small => "small",
        };
        body = format!("{{size:{name}}}{body}{{/}}");
    }
    out.push_str(lead);
    out.push_str(&body);
    out.push_str(trail);
}

/// The converter only makes links of these.
fn is_linkable(url: &str) -> bool {
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|p| url.starts_with(p))
}

/// `url` as the converter reads a link target to its end: a space would end it early, and so
/// would a `)` it never opened, so those are written percent-encoded (the same address). Balanced
/// brackets (`…/Rust_(language)`) stay as they are.
fn link_target(url: &str) -> String {
    let mut depth = 0i32;
    let balanced = url.chars().all(|c| {
        depth += match c {
            '(' => 1,
            ')' => -1,
            _ => 0,
        };
        depth >= 0
    }) && depth == 0;
    let url = url.replace(' ', "%20");
    if balanced {
        url
    } else {
        url.replace('(', "%28").replace(')', "%29")
    }
}

/// `code` as a code span: fenced with one backtick more than its longest run of them, and padded
/// with a space when it starts or ends with one (which the converter takes off again).
fn code_source(code: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in code.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let fence = "`".repeat(longest + 1);
    let pad = if code.starts_with('`') || code.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{code}{pad}{fence}")
}

/// Plain text, with a backslash before what the converter would take for markup.
fn escape(s: &str) -> String {
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let mut out = String::with_capacity(s.len());
    for (i, &(at, c)) in chars.iter().enumerate() {
        let prev = i.checked_sub(1).map(|k| chars[k].1);
        let next = chars.get(i + 1).map(|&(_, n)| n);
        let alnum = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        // Exactly where the converter would read markup (`markdown_out::escapes`).
        let escaped = match c {
            '*' | '`' | '[' | ']' => true,
            '~' | '+' => prev == Some(c) || next == Some(c),
            // `_` emphasis opens right before a word and closes right after one.
            '_' => (!alnum(prev) && alnum(next)) || (alnum(prev) && !alnum(next)),
            '{' => {
                let rest: Vec<char> = s[at..].chars().take(16).collect();
                s[at..].starts_with("{/}")
                    || crate::markdown_out::span_open(&rest, 0, rest.len()).is_some()
            }
            '\\' => next.is_some_and(|n| n.is_ascii_punctuation()),
            _ => false,
        };
        if escaped {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A paragraph line that starts like a heading, a list, a quote or a rule would turn into one.
fn guard_line_start(line: &str) -> String {
    let indent = line.len() - line.trim_start().len();
    let t = &line[indent..];
    let hashes = t.chars().take_while(|&c| c == '#').count();
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    let at = if t.starts_with('>')
        || t.starts_with("- ")
        || t.starts_with("---")
        || (hashes > 0 && t[hashes..].starts_with(' '))
    {
        Some(0)
    } else if digits > 0 && t[digits..].starts_with(". ") {
        Some(digits)
    } else {
        None
    };
    match at {
        Some(k) => format!("{}{}\\{}", &line[..indent], &t[..k], &t[k..]),
        None => line.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Style, markdown_to_composer_html, markdown_to_rich, parse_rich_html};

    fn plain(text: &str) -> Span {
        Span {
            text: text.into(),
            style: Style::default(),
            link: None,
            mention: None,
        }
    }

    fn with(text: &str, style: Style) -> Span {
        Span {
            style,
            ..plain(text)
        }
    }

    fn source_of(html: &str) -> String {
        composer_source(&parse_rich_html(html))
    }

    #[test]
    fn plain_paragraphs_are_one_line_each() {
        assert_eq!(source_of("<p>one</p><p>two</p>"), "one\ntwo");
        assert_eq!(source_of("just text"), "just text");
    }

    #[test]
    fn inline_styles_keep_their_markers_around_the_words() {
        let bold = Style {
            bold: true,
            ..Default::default()
        };
        let both = Style {
            bold: true,
            italic: true,
            ..Default::default()
        };
        let doc = RichDoc {
            blocks: vec![RichBlock::Paragraph(vec![
                plain("a "),
                with(" bold ", bold),
                with("both", both),
                with(
                    "x",
                    Style {
                        underline: true,
                        ..Default::default()
                    },
                ),
                with(
                    "y",
                    Style {
                        strike: true,
                        ..Default::default()
                    },
                ),
                with(
                    "z",
                    Style {
                        code: true,
                        ..Default::default()
                    },
                ),
            ])],
        };
        assert_eq!(composer_source(&doc), "a  **bold** ***both***++x++~~y~~`z`");
    }

    #[test]
    fn a_ticket_link_is_edited_as_its_id_and_a_linear_link_with_a_title_keeps_its_form() {
        let link = |text: &str, url: &str| Span {
            link: Some(url.into()),
            ..plain(text)
        };
        let doc = RichDoc {
            blocks: vec![RichBlock::Paragraph(vec![
                link("agh-1", "https://linear.app/acme/issue/AGH-1"),
                plain(" "),
                link("AGH-2", "https://linear.app/acme/issue/AGH-2/fix-it"),
                plain(" "),
                link("AGH-3", "https://example.com/issue/AGH-3"),
            ])],
        };
        assert_eq!(
            composer_source(&doc),
            "agh-1 [AGH-2](https://linear.app/acme/issue/AGH-2/fix-it) \
             [AGH-3](https://example.com/issue/AGH-3)"
        );
    }

    #[test]
    fn a_link_keeps_its_text_and_a_pasted_address_stays_an_address() {
        let link = |text: &str, url: &str| Span {
            link: Some(url.into()),
            ..plain(text)
        };
        let doc = RichDoc {
            blocks: vec![RichBlock::Paragraph(vec![
                link("the docs", "https://example.com/a"),
                plain(" "),
                link("https://example.com/b", "https://example.com/b"),
            ])],
        };
        assert_eq!(
            composer_source(&doc),
            "[the docs](https://example.com/a) https://example.com/b"
        );
    }

    #[test]
    fn colour_and_size_spans_use_the_composer_braces() {
        let st = Style {
            color: Some("#ff0000".into()),
            highlight: Some("#ffff00".into()),
            size: Some(FontSize::Large),
            ..Default::default()
        };
        let doc = RichDoc {
            blocks: vec![RichBlock::Paragraph(vec![with("hot", st)])],
        };
        assert_eq!(
            composer_source(&doc),
            "{size:large}{color:#ff0000}{bg:#ffff00}hot{/}{/}{/}"
        );
    }

    #[test]
    fn text_that_looks_like_markup_is_escaped() {
        let doc = |t: &str| RichDoc {
            blocks: vec![RichBlock::Paragraph(vec![plain(t)])],
        };
        assert_eq!(
            composer_source(&doc("2*3*4 and [x]")),
            "2\\*3\\*4 and \\[x\\]"
        );
        assert_eq!(
            composer_source(&doc("snake_case and _it_")),
            "snake_case and \\_it\\_"
        );
        assert_eq!(
            composer_source(&doc("# not a heading")),
            "\\# not a heading"
        );
        assert_eq!(composer_source(&doc("- not a list")), "\\- not a list");
        assert_eq!(composer_source(&doc("1. not a list")), "1\\. not a list");
        assert_eq!(composer_source(&doc("> not a quote")), "\\> not a quote");
        assert_eq!(
            composer_source(&doc("C:\\temp and a\\*")),
            "C:\\temp and a\\\\\\*"
        );
    }

    #[test]
    fn blocks_come_back_as_their_markdown() {
        for src in [
            "# Title",
            "## Sub",
            "- a\n- b",
            "1. a\n2. b",
            "- a\n  - nested\n- b",
            "> quoted",
            "```rust\nfn main() {}\n```",
            "---",
            "**bold** and *it* and ++u++ and ~~s~~ and `c`",
            "[docs](https://example.com)",
        ] {
            assert_eq!(composer_source(&markdown_to_rich(src)), src, "{src}");
        }
    }

    #[test]
    fn pictures_come_back_as_numbered_lines_and_their_html_is_kept() {
        let html = concat!(
            "<p>a</p>",
            r#"<p><img itemtype="http://schema.skype.com/AMSImage" src="https://eu-api.asm.skype.com/v1/objects/0-a/views/imgo" width="250" height="141" itemscope=""></p>"#,
            "<p>b</p>",
            r#"<p><img src="https://pics.invalid/2.png"></p>"#
        );
        assert_eq!(source_of(html), "a\n[image 1]\nb\n[image 2]");
        let blocks = image_blocks(html);
        assert_eq!(blocks.len(), 2, "{blocks:?}");
        assert!(
            blocks[0].starts_with("<p><img")
                && blocks[0].contains("AMSImage")
                && blocks[0].contains("width=\"250\"")
                && blocks[0].ends_with("</p>"),
            "{}",
            blocks[0]
        );
        assert!(
            blocks[1].contains("https://pics.invalid/2.png"),
            "{}",
            blocks[1]
        );
        // The same words typed as text are text.
        let doc = RichDoc {
            blocks: vec![RichBlock::Paragraph(vec![plain("[image 1]")])],
        };
        assert_eq!(composer_source(&doc), "\\[image 1\\]");
    }

    #[test]
    fn a_link_with_brackets_or_spaces_and_code_with_backticks_keep_their_form() {
        let link = |text: &str, url: &str| Span {
            link: Some(url.into()),
            ..plain(text)
        };
        let code = |text: &str| {
            with(
                text,
                Style {
                    code: true,
                    ..Default::default()
                },
            )
        };
        let doc = RichDoc {
            blocks: vec![RichBlock::Paragraph(vec![
                link("Rust", "https://en.wikipedia.org/wiki/Rust_(language)"),
                plain(" "),
                link("spaced", "https://x.example/a b"),
                plain(" "),
                link("odd", "https://x.example/a)b"),
                plain(" "),
                code("a`b"),
                plain(" "),
                code("`x`"),
            ])],
        };
        let src = composer_source(&doc);
        assert_eq!(
            src,
            "[Rust](https://en.wikipedia.org/wiki/Rust_(language)) [spaced](https://x.example/a%20b) [odd](https://x.example/a%29b) ``a`b`` `` `x` ``"
        );
        let RichBlock::Paragraph(spans) = &markdown_to_rich(&src).blocks[0] else {
            panic!("a paragraph");
        };
        let links: Vec<Option<&str>> = spans.iter().map(|s| s.link.as_deref()).collect();
        assert!(links.contains(&Some("https://en.wikipedia.org/wiki/Rust_(language)")));
        assert!(links.contains(&Some("https://x.example/a%20b")));
        assert!(links.contains(&Some("https://x.example/a%29b")));
        let codes: Vec<&str> = spans
            .iter()
            .filter(|s| s.style.code)
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(codes, ["a`b", "`x`"]);
    }

    #[test]
    fn typed_text_comes_back_as_typed_after_an_edit() {
        for typed in [
            r"¯\_(ツ)_/¯",
            r"\\server\share",
            r"C:\Users\me\.ssh",
            r"\d+\.\d+",
            "2*3*4",
            "5*x + 3*y",
            "C++/C++",
            ">_<",
            ">=5 users",
            ">>> import x",
            "a  b",
            "    indented",
            "3. Done",
            "2024. good year",
            "x_1 and _y_ and __init__",
            "a+b and a~b",
            "[x](not a link)",
            "`code` and ``a`b``",
            "&copy; & &lt;",
            "تمام **OK** بكرة",
        ] {
            let html = markdown_to_composer_html(typed);
            let again = markdown_to_composer_html(&source_of(&html));
            assert_eq!(again, html, "{typed}");
        }
    }

    #[test]
    fn sending_what_the_editor_showed_gives_the_same_message() {
        for src in [
            "plain",
            "**bold** and *it*",
            "2\\*3\\*4",
            "\\# not a heading",
            "a\n\nb",
        ] {
            let html = markdown_to_composer_html(src);
            let again = markdown_to_composer_html(&source_of(&html));
            assert_eq!(again, html, "{src}");
        }
    }
}
