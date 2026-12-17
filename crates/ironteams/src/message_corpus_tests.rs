//! The whole trip of a message, for whatever a user types or Teams sends: the composer's source
//! is sent (`render::markdown_to_composer_html`), read back as a received message and drawn
//! (`markdown::render_blocks` and `markdown::upgrade_rich`), and opened for an edit
//! (`render::composer_source`). Every run of text must be Markdown `StyledText` takes (or the
//! bubble shows the raw markers of the whole message), and the words shown must be the words
//! typed.

use crate::markdown::{Rendered, Segment, render_blocks, upgrade_rich};

/// The bubble a chat draws for a message's HTML.
fn bubble(html: &str) -> Rendered {
    let mut rt = render::parse_teams_html(html);
    render::linkify(&mut rt);
    let mut r = render_blocks(&rt);
    upgrade_rich(&mut r, html);
    r
}

/// The strings of `key: "…"` fields in a `Debug` dump, unescaped.
fn debug_strings(dump: &str, key: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = dump;
    while let Some(at) = rest.find(key) {
        let mut chars = rest[at + key.len()..].chars();
        let mut s = String::new();
        loop {
            match chars.next() {
                None | Some('"') => break,
                Some('\\') => match chars.next() {
                    Some('n') => s.push('\n'),
                    Some('t') => s.push('\t'),
                    Some('r') => s.push('\r'),
                    Some('0') => s.push('\0'),
                    Some('u') => {
                        let hex: String =
                            chars.by_ref().skip(1).take_while(|c| *c != '}').collect();
                        s.extend(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32));
                    }
                    Some(c) => s.push(c),
                    None => break,
                },
                Some(c) => s.push(c),
            }
        }
        out.push(s);
        rest = chars.as_str();
    }
    out
}

/// What `StyledText` shows for `md`, a line per paragraph (list items with their bullet or
/// number). Panics when it refuses the Markdown. Its `Debug` form is the only view of the text
/// the crate gives.
fn shown(md: &str) -> String {
    let st = slint::StyledText::from_markdown(md).unwrap_or_else(|e| panic!("{md:?}: {e}"));
    debug_strings(&format!("{st:?}"), "text: \"").join("\n")
}

/// What the bubble shows as one text, after checking that every run of it (each text segment,
/// table cell and post block) is Markdown `StyledText` takes.
fn shown_body(r: &Rendered) -> String {
    for s in &r.segments {
        match s {
            Segment::Text { md, .. } => {
                shown(md);
            }
            Segment::Table(t) => {
                for c in t.rows.iter().flatten() {
                    shown(&c.md);
                }
            }
            Segment::Code(_) | Segment::Images(_) => {}
        }
    }
    for b in r.post.iter().filter(|b| !b.md.is_empty()) {
        shown(&b.md);
    }
    shown(&r.markdown)
}

/// Lines as a reader compares them: no-break spaces as spaces, no spaces at the end, no empty
/// lines.
fn lines(text: &str) -> Vec<String> {
    text.split('\n')
        .map(|l| l.replace('\u{a0}', " ").trim_end().to_string())
        .filter(|l| !l.trim().is_empty())
        .collect()
}

/// Typed in the composer, and what the bubble shows (`None`: exactly what was typed).
const TYPED: &[(&str, Option<&str>)] = &[
    // A `>` without a space is no quote.
    (">_<", None),
    (">:(", None),
    (">=5 users", None),
    (">>> import x", None),
    // Backslashes that escape nothing stay.
    (r"¯\_(ツ)_/¯", None),
    (r"\\server\share", None),
    (r"C:\Users\me\.ssh", None),
    (r"\d+\.\d+", None),
    ("a\\", None),
    // Stars and pluses inside words.
    ("2*3*4", None),
    ("5*x + 3*y", None),
    ("C++/C++", None),
    ("i++ and ++j", None),
    ("*", None),
    ("**", None),
    ("_", None),
    ("__init__ and snake_case_name", None),
    // Spaces, indentation and entities.
    ("a  b   c", None),
    ("    indented", None),
    ("a\u{a0}b", None),
    ("&copy; &lt;b&gt; &amp;", None),
    // Lines that read as Markdown structure on the display side.
    ("Thanks\n--\nName", None),
    ("Title\n=====", None),
    ("+ x", None),
    ("1) x", None),
    ("1.5 hours", None),
    ("#hashtag", None),
    ("~~~", None),
    ("`", None),
    ("``", None),
    ("[x](y)", None),
    ("a | b | c", None),
    ("| a | b |", None),
    ("<b>bold?</b> <script>alert(1)</script>", None),
    ("{/} {color:red}x{/}", None),
    ("javascript:alert(1)", None),
    ("https://ar.wikipedia.org/wiki/مصر", None),
    // Input that would make nothing visible is sent as its text.
    ("```", None),
    ("```x", None),
    (">", None),
    ("- ", None),
    ("1. ", None),
    ("---", None),
    // Emoji sequences, Arabic and mixed lines.
    (
        "💪🏽 👨\u{200d}👩\u{200d}👧\u{200d}👦 🇪🇬 ❤\u{fe0f}\u{200d}🔥",
        None,
    ),
    ("تمام OK بكرة", None),
    ("Hi team\nحاضر\nok تمام", None),
    ("مرحبا @everyone 👋", None),
    // Slint's own placeholder character is never handed to it.
    ("x\u{e541}y", Some("x\u{fffd}y")),
    // Formatting is drawn, its markers are not shown.
    // Sent as a link named "alt": its host follows it (`markdown::link_note`).
    ("![alt](https://x.example/a.png)", Some("!alt (x.example)")),
    ("**ملاحظة:**النص", Some("ملاحظة:النص")),
    (
        "**bold** *it* ~~gone~~ ++u++ `code` [link](https://x.example)",
        // A link whose words are not its address shows its host after it (`markdown::link_note`).
        Some("bold it gone u code link (x.example)"),
    ),
    ("``a`b`` and `` `x` ``", Some("a`b and `x`")),
    ("# Title\nbody", Some("Title\nbody")),
    ("a\n---\nb", Some("a\n──────────\nb")),
    ("3. Done", None),
    ("2024. good year", None),
    ("- a\n- b", Some("• a\n• b")),
    ("- a\n  - b", Some("• a\n    ◦ b")),
    ("- \\- not nested", Some("• - not nested")),
    // A quote that does not open the message is a barred line, not raw Markdown.
    (
        "Look:\n> old text\nmy answer",
        Some("Look:\n▎ old text\nmy answer"),
    ),
    (
        "```rust\nfn main() {\n    println!(\"hi\");\n}\n```",
        Some("fn main() {\n    println!(\"hi\");\n}"),
    ),
    // A table after a quote that does not open the message.
    (
        "intro\n> quoted\n| A | B |\n| --- | --- |\n| 1 | 2 |",
        Some("intro\n▎ quoted\nA | B\n1 | 2"),
    ),
];

#[test]
fn whatever_is_typed_is_sent_drawn_and_edited_as_typed() {
    for &(typed, expected) in TYPED {
        let src = render::lines::trimmed_for_send(typed);
        let html = render::markdown_to_composer_html(src);
        assert!(
            !render::plain_text(&render::parse_teams_html(&html))
                .trim()
                .is_empty(),
            "{typed:?} sends nothing: {html:?}"
        );
        let r = bubble(&html);
        let body = shown_body(&r);
        assert_eq!(
            lines(&body),
            lines(expected.unwrap_or(typed)),
            "{typed:?} -> {html:?} -> {:?}",
            r.markdown
        );
        // Opened for an edit and saved unchanged, it is the same message.
        let source = render::composer_source(&render::parse_rich_html(&html));
        assert_eq!(
            render::markdown_to_composer_html(&source),
            html,
            "{typed:?} edited as {source:?}"
        );
    }
}

#[test]
fn a_blank_line_between_paragraphs_is_drawn_as_an_empty_line() {
    let blank = "\u{a0}";
    for html in [
        "<p>a</p><p>&nbsp;</p><p>b</p><p>&nbsp;</p><p>&nbsp;</p><p>c</p>",
        "<p>a</p><p>&nbsp;</p><p>b</p><p>&nbsp;</p><p>&nbsp;</p><p><u>c</u></p>",
    ] {
        let drawn = shown_body(&bubble(html));
        assert_eq!(
            drawn,
            format!("a\n{blank}\nb\n{blank}\n{blank}\nc"),
            "{html}"
        );
    }
}

#[test]
fn a_quote_that_opens_a_message_is_its_card() {
    let html = render::markdown_to_composer_html("> quoted first\nanswer");
    let r = bubble(&html);
    assert_eq!(r.quotes.len(), 1);
    assert_eq!(r.quotes[0].text, "quoted first");
    assert_eq!(lines(&shown_body(&r)), ["answer"]);
}

/// Received from Teams (or another client), and what the bubble shows.
const RECEIVED: &[(&str, &str)] = &[
    ("<p>Thanks<br>--<br>Name</p>", "Thanks\n--\nName"),
    ("<p>Title<br>=====</p>", "Title\n====="),
    (
        "<p>---</p><p>- - -</p><p>* * *</p><p>___</p>",
        "---\n- - -\n* * *\n___",
    ),
    ("<p>&amp;copy; &amp;lt; &amp;#65;</p>", "&copy; &lt; &#65;"),
    (
        "<p>hello<br>&nbsp;&nbsp;&nbsp;&nbsp;مرحبا</p>",
        "hello\n    مرحبا",
    ),
    ("<p>&nbsp;&nbsp;&nbsp;&nbsp;code?</p>", "    code?"),
    ("<p>\tx<br>\ty</p>", "x\ny"),
    ("<p><b>ملاحظة:</b>النص</p>", "ملاحظة:النص"),
    (
        "<p>Look:</p><blockquote><p>old</p><p>text</p></blockquote><p>my answer</p>",
        "Look:\n▎ old\n▎ text\nmy answer",
    ),
    (
        "<codeblock class=\"\"><span>a<br>&nbsp;&nbsp;b</span></codeblock>",
        "a\n  b",
    ),
    ("<p>icon \u{e541}</p>", "icon \u{fffd}"),
    ("<p>invoice\u{202e}fdp.exe</p>", "invoicefdp.exe"),
    ("<p>1) x</p><p>+ y</p><p>2. z</p>", "1) x\n+ y\n2. z"),
    ("<p>~~~</p><p>```</p>", "~~~\n```"),
    ("<p>a\\</p><p>b\\<br>c</p>", "a\\\nb\\\nc"),
    (
        "<p>[x](y) ![i](u) &lt;b&gt; | ~ # * _ `</p>",
        "[x](y) ![i](u) <b> | ~ # * _ `",
    ),
    ("<ol start=\"3\"><li>a</li><li>b</li></ol>", "3. a\n4. b"),
    ("<ul><li>a<ul><li>b</li></ul></li></ul>", "• a\n    ◦ b"),
    ("<p><a href=\"javascript:alert(1)\">click</a></p>", "click"),
    ("<p>تمام 👍 هراجع الـ PR</p>", "تمام 👍 هراجع الـ PR"),
    (
        "<p>🇪🇬 👨\u{200d}👩\u{200d}👧\u{200d}👦 👍🏽</p>",
        "🇪🇬 👨\u{200d}👩\u{200d}👧\u{200d}👦 👍🏽",
    ),
    (
        "<p>intro</p><blockquote><p>q</p></blockquote><table><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></table>",
        "intro\n▎ q\nA | B\n1 | 2",
    ),
    (
        "<p>see https://ar.wikipedia.org/wiki/مصر now</p>",
        "see https://ar.wikipedia.org/wiki/مصر now",
    ),
];

#[test]
fn whatever_teams_sends_is_drawn_with_its_words() {
    for &(html, expected) in RECEIVED {
        let r = bubble(html);
        let body = shown_body(&r);
        assert_eq!(
            lines(&body),
            lines(expected),
            "{html:?} -> {:?}",
            r.markdown
        );
        assert!(!r.markdown.contains("javascript:"), "{:?}", r.markdown);
    }
}
