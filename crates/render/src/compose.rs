//! Composer text -> Teams HTML.

use crate::{Dir, send_direction};

pub(crate) fn escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
}

/// The ` dir="..."` attribute of a block whose text has `dir`, empty for a
/// block without a strong character or when no block of the message is
/// right-to-left (an all left-to-right message is written as before).
pub(crate) fn dir_attr(dir: Option<Dir>, mixed: bool) -> &'static str {
    match dir {
        Some(Dir::Rtl) => " dir=\"rtl\"",
        Some(Dir::Ltr) if mixed => " dir=\"ltr\"",
        _ => "",
    }
}

/// Composer plain text -> Teams HTML: every line becomes a `<p>`, empty lines
/// become `<p>&nbsp;</p>`, and `& < > " '` are escaped. When a line is
/// right-to-left every line with a strong character says its own direction
/// (`dir="rtl"` or `dir="ltr"`), so a mixed message keeps each line's side.
pub fn text_to_teams_html(text: &str) -> String {
    paragraphs_html(text, true)
}

/// [`text_to_teams_html`], with the web addresses left as text when `links` is false.
pub(crate) fn paragraphs_html(text: &str, links: bool) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let lines = || {
        text.split('\n')
            .map(|line| line.strip_suffix('\r').unwrap_or(line))
    };
    let mixed = lines().any(|line| send_direction(line) == Some(Dir::Rtl));
    for line in lines() {
        out.push_str("<p");
        out.push_str(dir_attr(send_direction(line), mixed));
        out.push('>');
        if line.trim().is_empty() {
            out.push_str("&nbsp;");
        } else if links {
            linked_line(line, &mut out);
        } else {
            escape(line, &mut out);
        }
        out.push_str("</p>");
    }
    out
}

/// One escaped line with its web addresses as `<a href>`, the way Teams web sends a typed
/// address: other clients show a bare address as text that cannot be clicked.
fn linked_line(line: &str, out: &mut String) {
    let mut at = 0;
    for (start, end) in crate::links::find_urls(line) {
        escape(&line[at..start], out);
        let url = &line[start..end];
        let href = crate::links::url_href(url);
        // What Teams web sends for a typed address: opens in a new tab there, never in Teams'.
        out.push_str("<a href=\"");
        escape(&href, out);
        out.push_str("\" rel=\"noreferrer noopener\" title=\"");
        escape(&href, out);
        out.push_str("\" target=\"_blank\">");
        escape(url, out);
        out.push_str("</a>");
        at = end;
    }
    escape(&line[at..], out);
}

/// Teams reply: a quote block of the original message followed by the reply
/// body (see [`text_to_teams_html`]). `compose_ms` is the compose time in epoch
/// milliseconds.
pub fn reply_html(
    message_id: &str,
    author_mri: &str,
    author_name: &str,
    compose_ms: i64,
    preview: &str,
    body_text: &str,
) -> String {
    let mut out = reply_quote_html(message_id, author_mri, author_name, compose_ms, preview);
    out.push_str(&text_to_teams_html(body_text));
    out
}

/// The quote block of a reply, without a body (for a body that is already HTML).
pub fn reply_quote_html(
    message_id: &str,
    author_mri: &str,
    author_name: &str,
    compose_ms: i64,
    preview: &str,
) -> String {
    let mut out = String::new();
    out.push_str(r#"<blockquote itemscope itemtype="http://schema.skype.com/Reply" itemid=""#);
    escape(message_id, &mut out);
    out.push_str(r#""><strong itemprop="mri" itemid=""#);
    escape(author_mri, &mut out);
    out.push_str("\">");
    escape(author_name, &mut out);
    out.push_str(r#"</strong><span itemprop="time" itemid=""#);
    out.push_str(&compose_ms.to_string());
    out.push_str(r#""></span><p itemprop="preview">"#);
    escape(preview, &mut out);
    out.push_str("</p></blockquote>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Block, Dir, parse_teams_html};

    #[test]
    fn single_line() {
        assert_eq!(text_to_teams_html("hello"), "<p>hello</p>");
    }

    #[test]
    fn escapes_special_chars() {
        assert_eq!(
            text_to_teams_html(r#"a & b < c > d "e" 'f'"#),
            "<p>a &amp; b &lt; c &gt; d &quot;e&quot; &#39;f&#39;</p>"
        );
    }

    #[test]
    fn multiline_and_empty_lines() {
        assert_eq!(
            text_to_teams_html("one\n\ntwo"),
            "<p>one</p><p>&nbsp;</p><p>two</p>"
        );
    }

    #[test]
    fn web_addresses_are_sent_as_links() {
        // Teams web wraps a typed address in `<a href>` when it sends; other clients show a bare
        // address as plain text that cannot be clicked.
        assert_eq!(
            text_to_teams_html("PR: https://github.com/o/r/pull/1379 ok"),
            "<p>PR: <a href=\"https://github.com/o/r/pull/1379\" rel=\"noreferrer noopener\" title=\"https://github.com/o/r/pull/1379\" target=\"_blank\">https://github.com/o/r/pull/1379</a> ok</p>"
        );
        assert_eq!(
            text_to_teams_html("see www.example.com/a?b=1&c=2"),
            "<p>see <a href=\"https://www.example.com/a?b=1&amp;c=2\" rel=\"noreferrer noopener\" title=\"https://www.example.com/a?b=1&amp;c=2\" target=\"_blank\">www.example.com/a?b=1&amp;c=2</a></p>"
        );
        assert_eq!(
            text_to_teams_html("notes.txt and a.b"),
            "<p>notes.txt and a.b</p>"
        );
    }

    #[test]
    fn crlf_lines() {
        assert_eq!(text_to_teams_html("a\r\nb"), "<p>a</p><p>b</p>");
    }

    #[test]
    fn empty_text() {
        assert_eq!(text_to_teams_html(""), "<p>&nbsp;</p>");
    }

    #[test]
    fn right_to_left_lines_carry_their_direction() {
        assert_eq!(
            text_to_teams_html("Hi team\nحاضر\nok تمام"),
            "<p dir=\"ltr\">Hi team</p><p dir=\"rtl\">حاضر</p><p dir=\"rtl\">ok تمام</p>"
        );
        assert_eq!(text_to_teams_html("حاضر"), "<p dir=\"rtl\">حاضر</p>");
        // No strong character, no direction; an escaped character is still escaped.
        assert_eq!(
            text_to_teams_html("123 <حاضر>\n\n👍"),
            "<p dir=\"rtl\">123 &lt;حاضر&gt;</p><p>&nbsp;</p><p>👍</p>"
        );
    }

    #[test]
    fn left_to_right_messages_stay_without_direction() {
        assert_eq!(text_to_teams_html("a\nb"), "<p>a</p><p>b</p>");
    }

    const ARABIC_LINE: &str = "امبارح دخلت على الموقع وشفت الحاجة";

    #[test]
    fn an_arabic_majority_message_that_starts_left_to_right_gets_no_mark() {
        let text = format!("Abdullah Fouad\nhttps://claude.ai/artifact/abc\n{ARABIC_LINE}");
        let html = text_to_teams_html(&text);
        assert!(!html.contains('\u{200F}'), "{html}");
        assert_eq!(
            html,
            format!(
                "<p dir=\"ltr\">Abdullah Fouad</p><p dir=\"ltr\"><a href=\"https://claude.ai/artifact/abc\" rel=\"noreferrer noopener\" title=\"https://claude.ai/artifact/abc\" target=\"_blank\">https://claude.ai/artifact/abc</a></p><p dir=\"rtl\">{ARABIC_LINE}</p>"
            )
        );
    }

    #[test]
    fn a_mark_from_an_older_build_does_not_flip_the_first_line_when_parsed() {
        // Older builds put a U+200F at the start of such a message.
        let mark = '\u{200F}';
        let html = format!(
            "<p dir=\"ltr\">{mark}Abdullah Fouad</p><p dir=\"ltr\">https://claude.ai/artifact/abc</p><p dir=\"rtl\">{ARABIC_LINE}</p>"
        );
        let rt = parse_teams_html(&html);
        assert!(matches!(
            rt.blocks[0],
            Block::Paragraph { dir: Dir::Ltr, .. }
        ));
        assert!(matches!(
            rt.blocks[2],
            Block::Paragraph { dir: Dir::Rtl, .. }
        ));
        let text = format!("Abdullah Fouad\nhttps://claude.ai/artifact/abc\n{ARABIC_LINE}");
        assert_eq!(crate::plain_text(&rt), text);
        // The mark of another client, on a paragraph without a `dir`, still sets its direction.
        let rt = parse_teams_html("<p>\u{200F}Hello</p>");
        assert!(matches!(
            rt.blocks[0],
            Block::Paragraph { dir: Dir::Rtl, .. }
        ));
    }

    #[test]
    fn composer_roundtrip() {
        let rt = parse_teams_html(&text_to_teams_html("a & <b>\n\nمرحبا"));
        assert_eq!(crate::plain_text(&rt), "a & <b>\nمرحبا");
    }

    #[test]
    fn reply_exact_structure() {
        assert_eq!(
            reply_html(
                "1731234567890",
                "8:orgid:abc",
                "Sara",
                1731234999000,
                "orig",
                "my reply"
            ),
            concat!(
                r#"<blockquote itemscope itemtype="http://schema.skype.com/Reply" itemid="1731234567890">"#,
                r#"<strong itemprop="mri" itemid="8:orgid:abc">Sara</strong>"#,
                r#"<span itemprop="time" itemid="1731234999000"></span>"#,
                r#"<p itemprop="preview">orig</p></blockquote><p>my reply</p>"#
            )
        );
    }

    #[test]
    fn reply_escapes_everything() {
        let html = reply_html("1\"", "8:o\"<", "A<b>&", 5, "x < y & \"z\"", "<script>");
        assert!(html.contains(r#"itemid="1&quot;""#));
        assert!(html.contains(r#"itemid="8:o&quot;&lt;""#));
        assert!(html.contains(">A&lt;b&gt;&amp;</strong>"));
        assert!(html.contains("x &lt; y &amp; &quot;z&quot;</p>"));
        assert!(html.ends_with("<p>&lt;script&gt;</p>"));
    }

    #[test]
    fn reply_roundtrip() {
        let html = reply_html(
            "1731234567890",
            "8:orgid:11111111-2222-3333-4444-555555555555",
            "سارة & Co",
            1731234999000,
            "the <original> message",
            "my reply\nline 2",
        );
        let rt = parse_teams_html(&html);
        assert_eq!(rt.blocks.len(), 3);
        assert_eq!(
            rt.blocks[0],
            Block::Quote {
                message_id: Some("1731234567890".into()),
                author_mri: Some("8:orgid:11111111-2222-3333-4444-555555555555".into()),
                author: Some("سارة & Co".into()),
                time_ms: Some(1731234999000),
                forwarded: false,
                preview: "the <original> message".into(),
                dir: Dir::Ltr,
            }
        );
        assert_eq!(
            crate::plain_text(&rt),
            "> the <original> message\nmy reply\nline 2"
        );
    }
}
