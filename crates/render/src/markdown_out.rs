//! Markdown-style composer source -> Teams HTML.
//!
//! Block syntax (line based): fenced code, `> ` quotes (or `>` alone), `- `/`* `
//! and `1. ` lists (2-space indentation nests, an ordered list keeps its first
//! number), `#`..`###` headings, `---` rules and GFM pipe tables; everything
//! else is a paragraph, one `<p>` per line like [`crate::text_to_teams_html`].
//! Inline: `**bold**`, `*italic*`/`_italic_`, `++underline++`, `~~strike~~`,
//! `` `code` `` (or ``` ``co`de`` ```), `[text](http|https|mailto url)` and
//! `{color:#rrggbb}`/`{bg:#rrggbb}`/`{size:large|small}` ... `{/}` spans. A
//! single `*`, `_` or `++` formats only at the edge of a word (`2*3*4`, `C++`
//! stay text), and a backslash goes only where it keeps markup from happening.
//! Runs of spaces, tabs and indentation are kept as no-break spaces. All text
//! is escaped; raw HTML in the source is never passed through.

use crate::compose::escape;

/// Nesting limit for inline constructs; deeper ones are emitted as text.
const MAX_INLINE_DEPTH: usize = 16;

/// Convert Markdown-style composer source into the HTML Teams expects.
pub fn markdown_to_teams_html(src: &str) -> String {
    markdown_html(src, false)
}

/// [`markdown_to_teams_html`]; `code_language` also keeps the language after
/// an opening fence as `<pre class="language-xyz">`.
pub(crate) fn markdown_html(src: &str, code_language: bool) -> String {
    let lines: Vec<&str> = src
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let mut out = String::with_capacity(src.len() + 32);
    // Blank lines only become `<p>&nbsp;</p>` between paragraphs.
    let mut after_paragraph = true;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if after_paragraph {
                out.push_str("<p>&nbsp;</p>");
            }
            i += 1;
            continue;
        }
        after_paragraph = false;
        if trimmed.starts_with("```") {
            i = fenced_code(&lines, i, code_language, &mut out);
        } else if is_rule(trimmed) {
            out.push_str("<hr>");
            i += 1;
        } else if let Some((level, text)) = heading(trimmed) {
            out.push_str(&format!("<h{level}>"));
            inline(text, &mut out);
            out.push_str(&format!("</h{level}>"));
            i += 1;
        } else if quote_line(line).is_some() {
            i = quote(&lines, i, &mut out);
        } else if list_item(line).is_some() {
            i = list(&lines, i, &mut out);
        } else if is_table_start(&lines, i) {
            i = table(&lines, i, &mut out);
        } else {
            out.push_str("<p>");
            inline(line, &mut out);
            out.push_str("</p>");
            after_paragraph = true;
            i += 1;
        }
    }
    out
}

/// Fence at `start` up to the closing fence (or the end); returns the next line.
fn fenced_code(lines: &[&str], start: usize, code_language: bool, out: &mut String) -> usize {
    let mut i = start + 1;
    let mut code = String::new();
    while i < lines.len() && lines[i].trim() != "```" {
        if i > start + 1 {
            code.push('\n');
        }
        code.push_str(lines[i]);
        i += 1;
    }
    // A newline right after `<pre>` is dropped by HTML parsers; keep ours.
    let lead = if code.starts_with('\n') { "\n" } else { "" };
    let language = lines[start].trim().trim_start_matches('`').trim();
    let language_ok = !language.is_empty()
        && language
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '#' | '-' | '_'));
    if code_language && language_ok {
        out.push_str(&format!(
            "<pre class=\"language-{}\"><code>",
            language.to_ascii_lowercase()
        ));
    } else {
        out.push_str("<pre><code>");
    }
    out.push_str(lead);
    escape(&code, out);
    out.push_str("</code></pre>");
    i + 1
}

fn is_rule(trimmed: &str) -> bool {
    trimmed.len() >= 3 && trimmed.chars().all(|c| c == '-')
}

fn heading(trimmed: &str) -> Option<(usize, &str)> {
    let level = trimmed.chars().take_while(|&c| c == '#').count();
    let rest = trimmed[level..].strip_prefix(' ')?;
    ((1..=3).contains(&level) && !rest.trim().is_empty()).then_some((level, rest.trim()))
}

/// The text of a quote line: `> text`, or a `>` alone. `>_<`, `>=5` and `>>> x` are text.
fn quote_line(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix('>')?;
    if rest.trim().is_empty() {
        return Some("");
    }
    rest.strip_prefix(' ')
}

fn quote(lines: &[&str], start: usize, out: &mut String) -> usize {
    out.push_str("<blockquote>");
    let mut i = start;
    while let Some(body) = lines.get(i).and_then(|l| quote_line(l)) {
        if body.trim().is_empty() {
            out.push_str("<p>&nbsp;</p>");
        } else {
            out.push_str("<p>");
            inline(body, out);
            out.push_str("</p>");
        }
        i += 1;
    }
    out.push_str("</blockquote>");
    i
}

/// One list item line: its indent columns, its number (`None`: a bullet) and its text.
struct Item<'a> {
    indent: usize,
    number: Option<u32>,
    text: &'a str,
}

fn list_item(line: &str) -> Option<Item<'_>> {
    let body = line.trim_start_matches([' ', '\t']);
    let indent: usize = line[..line.len() - body.len()]
        .chars()
        .map(|c| if c == '\t' { 2 } else { 1 })
        .sum();
    if let Some(rest) = body.strip_prefix("- ").or_else(|| body.strip_prefix("* ")) {
        return Some(Item {
            indent,
            number: None,
            text: rest.trim(),
        });
    }
    let digits = body.chars().take_while(char::is_ascii_digit).count();
    if digits > 0
        && let Some(rest) = body[digits..].strip_prefix(". ")
    {
        return Some(Item {
            indent,
            // A number too long for `start` counts from one.
            number: Some(body[..digits].parse().unwrap_or(1)),
            text: rest.trim(),
        });
    }
    None
}

/// The opening tag of a list whose first item is `item`: an ordered list that does not start at
/// one says where it starts (`3. Done` is item 3, not 1).
fn list_open(item: &Item) -> String {
    match item.number {
        None => "<ul>".to_owned(),
        Some(n) if n != 1 => format!("<ol start=\"{n}\">"),
        Some(_) => "<ol>".to_owned(),
    }
}

fn list_tag(ordered: bool) -> &'static str {
    if ordered { "ol" } else { "ul" }
}

fn list(lines: &[&str], start: usize, out: &mut String) -> usize {
    // `open[d]` = ordered flag of the open list at depth d; an `<li>` is open
    // at every level.
    let mut open: Vec<bool> = Vec::new();
    let mut i = start;
    while i < lines.len() {
        let Some(item) = list_item(lines[i]) else {
            break;
        };
        let ordered = item.number.is_some();
        let depth = (item.indent / 2).min(open.len());
        while open.len() > depth + 1 {
            let t = list_tag(open.pop().unwrap_or(false));
            out.push_str(&format!("</li></{t}>"));
        }
        if open.len() == depth + 1 {
            if open[depth] == ordered {
                out.push_str("</li>");
            } else {
                out.push_str(&format!("</li></{}>", list_tag(open[depth])));
                out.push_str(&list_open(&item));
                open[depth] = ordered;
            }
        } else {
            out.push_str(&list_open(&item));
            open.push(ordered);
        }
        out.push_str("<li>");
        inline(item.text, out);
        i += 1;
    }
    while let Some(ordered) = open.pop() {
        out.push_str(&format!("</li></{}>", list_tag(ordered)));
    }
    i
}

/// Split a table row into trimmed cell sources (an unescaped `|` separates).
fn split_row(line: &str) -> Vec<String> {
    let line = line.trim();
    let mut cells = vec![String::new()];
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        let cell = cells.last_mut().expect("cells is never empty");
        match c {
            // An escaped bar is the cell's text, not a column break.
            '\\' if chars.peek() == Some(&'|') => {
                cell.push('|');
                chars.next();
            }
            '|' => cells.push(String::new()),
            c => cell.push(c),
        }
    }
    if line.starts_with('|') {
        cells.remove(0);
    }
    if line.ends_with('|') && !line.ends_with("\\|") {
        cells.pop();
    }
    cells.iter().map(|c| c.trim().to_owned()).collect()
}

fn is_separator_row(line: &str) -> bool {
    let cells = split_row(line);
    line.contains('|')
        && !cells.is_empty()
        && cells.iter().all(|c| {
            let c = c.strip_prefix(':').unwrap_or(c);
            let c = c.strip_suffix(':').unwrap_or(c);
            !c.is_empty() && c.chars().all(|ch| ch == '-')
        })
}

fn is_table_start(lines: &[&str], i: usize) -> bool {
    lines[i].contains('|') && lines.get(i + 1).is_some_and(|l| is_separator_row(l))
}

fn table(lines: &[&str], start: usize, out: &mut String) -> usize {
    fn row(line: &str, tag: &str, out: &mut String) {
        out.push_str("<tr>");
        for cell in split_row(line) {
            out.push_str(&format!("<{tag}>"));
            inline(&cell, out);
            out.push_str(&format!("</{tag}>"));
        }
        out.push_str("</tr>");
    }
    out.push_str("<table><tbody>");
    row(lines[start], "th", out);
    let mut i = start + 2;
    while i < lines.len() && !lines[i].trim().is_empty() && lines[i].contains('|') {
        row(lines[i], "td", out);
        i += 1;
    }
    out.push_str("</tbody></table>");
    i
}

// ---- inline ----

fn inline(src: &str, out: &mut String) {
    let chars: Vec<char> = src.chars().collect();
    render(&chars, 0, chars.len(), 0, true, out);
}

fn lit(ch: char, out: &mut String) {
    escape(ch.encode_utf8(&mut [0; 4]), out);
}

/// `text` with the spaces HTML would fold kept as no-break spaces: a space after a space (or a
/// tab, or at the start: `after_space`) and every tab (four of them). The decoders turn them back.
fn spaces_kept(text: &[char], mut after_space: bool, out: &mut String) {
    for &ch in text {
        match ch {
            '\t' => out.push_str("\u{a0}\u{a0}\u{a0}\u{a0}"),
            ' ' if after_space => out.push('\u{a0}'),
            ch => lit(ch, out),
        }
        after_space = matches!(ch, ' ' | '\t');
    }
}

/// How many `ch` start at `i` (up to `end`).
fn run_of(c: &[char], i: usize, end: usize, ch: char) -> usize {
    c[i..end].iter().take_while(|&&x| x == ch).count()
}

/// The code span whose run of backticks starts at `i`: `(content start, content end, index after
/// the closing run)`. It closes at the next run of exactly as many backticks, so a span opened
/// with two can hold one (``` ``a`b`` ```); no such run, or nothing between: not a code span.
fn code_span(c: &[char], i: usize, end: usize) -> Option<(usize, usize, usize)> {
    let n = run_of(c, i, end, '`');
    let mut k = i + n;
    while k < end {
        if c[k] == '`' {
            let run = run_of(c, k, end, '`');
            if run == n {
                return (k > i + n).then_some((i + n, k, k + n));
            }
            k += run;
        } else {
            k += 1;
        }
    }
    None
}

/// The index after the code span at `i`, or after its run of backticks when it is none (the
/// backticks are then text).
fn past_code(c: &[char], i: usize, end: usize) -> usize {
    code_span(c, i, end).map_or(i + run_of(c, i, end, '`'), |(_, _, next)| next)
}

fn alnum(c: Option<&char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric())
}

/// `_` emphasis opens right before a word and closes right after one: `snake_case`, `__init__`
/// and `¯\_(ツ)_/¯` stay text.
fn underscore_opens(prev: Option<&char>, next: Option<&char>) -> bool {
    !alnum(prev) && alnum(next)
}

fn underscore_closes(prev: Option<&char>, next: Option<&char>) -> bool {
    alnum(prev) && !alnum(next)
}

/// Whether the backslash at `i` escapes the character after it (and goes). Only where that
/// character would otherwise be markup, so typed paths and faces (`C:\Users\me\.ssh`,
/// `\\server\share`, `¯\_(ツ)_/¯`) keep their backslashes. `crate::composer_source` writes
/// exactly these escapes.
fn escapes(c: &[char], i: usize, end: usize) -> bool {
    if i + 1 >= end {
        return false;
    }
    // The start of the line, where a heading, a list, a quote or a rule would begin.
    let line_start = c[..i].iter().all(|ch| ch.is_whitespace());
    let doubled = |ch: char| {
        c.get(i + 2) == Some(&ch)
            || (c.get(i + 2) == Some(&'\\') && c.get(i + 3) == Some(&ch))
            || (i > 0 && c[i - 1] == ch)
    };
    match c[i + 1] {
        '*' | '`' | '[' | ']' => true,
        // `\\` is one backslash only before what a backslash would escape.
        '\\' => c
            .get(i + 2)
            .is_some_and(|n| i + 2 < end && n.is_ascii_punctuation()),
        ch @ ('~' | '+') => doubled(ch),
        '_' => {
            let (prev, next) = (i.checked_sub(1).map(|k| &c[k]), c.get(i + 2));
            underscore_opens(prev, next) || underscore_closes(prev, next)
        }
        '{' => span_open(c, i + 1, end).is_some() || c[i + 1..end].starts_with(&['{', '/', '}']),
        '>' | '#' | '-' => line_start,
        // `1\. x`: a number at the start of a line that is not a list.
        '.' => {
            let before: Vec<&char> = c[..i].iter().skip_while(|ch| ch.is_whitespace()).collect();
            !before.is_empty() && before.iter().all(|ch| ch.is_ascii_digit())
        }
        _ => false,
    }
}

/// Closing delimiter (`ch` repeated `len` times) for an opener at `i`. A single `*` or `_` and
/// `++` format only at the edge of a word (`2*3*4`, `5*x + 3*y` and `C++/C++` are text), and
/// `_` only around one (`_(ツ)_` is text).
fn find_close(c: &[char], i: usize, ch: char, len: usize, end: usize) -> Option<usize> {
    let first = i + len;
    if first >= end || c[first].is_whitespace() {
        return None;
    }
    let edge = len == 1 || ch == '+';
    let prev = i.checked_sub(1).map(|k| &c[k]);
    if edge && alnum(prev) {
        return None;
    }
    if ch == '_' && !underscore_opens(prev, c.get(first)) {
        return None;
    }
    let mut k = first;
    while k < end {
        if c[k] == '\\' {
            k += 2;
        } else if c[k] == '`' {
            k = past_code(c, k, end);
        } else if c[k] == ch {
            let run = run_of(c, k, end, ch);
            let closes = if len == 2 { run >= 2 } else { run == 1 };
            // `**a *b***`: the last two of a longer run close the bold.
            let at = if len == 2 { k + run - 2 } else { k };
            let before = at.checked_sub(1).map(|b| &c[b]);
            let after_ok = !edge || !alnum(c.get(at + len));
            let word_ok = ch != '_' || underscore_closes(before, c.get(at + len));
            if closes && k > first && !c[k - 1].is_whitespace() && after_ok && word_ok {
                return Some(at);
            }
            k += run;
        } else {
            k += 1;
        }
    }
    None
}

fn render(c: &[char], mut i: usize, end: usize, depth: usize, links: bool, out: &mut String) {
    while i < end {
        let ch = c[i];
        let doubled = i + 1 < end && c[i + 1] == ch;
        match ch {
            '\\' if escapes(c, i, end) => {
                lit(c[i + 1], out);
                i += 2;
                continue;
            }
            '`' => {
                let next = past_code(c, i, end);
                match code_span(c, i, end) {
                    Some((from, to, _)) => {
                        // One space each side is padding (`` `x` `` holds `x`).
                        let (from, to) = if to - from > 2
                            && c[from] == ' '
                            && c[to - 1] == ' '
                            && c[from..to].iter().any(|&x| x != ' ')
                        {
                            (from + 1, to - 1)
                        } else {
                            (from, to)
                        };
                        out.push_str("<code>");
                        spaces_kept(&c[from..to], false, out);
                        out.push_str("</code>");
                    }
                    None => (i..next).for_each(|_| lit('`', out)),
                }
                i = next;
                continue;
            }
            // HTML folds runs of spaces and drops them at the start of a line: the typed ones
            // are kept.
            ' ' | '\t' => {
                spaces_kept(&[ch], i == 0 || matches!(c[i - 1], ' ' | '\t'), out);
                i += 1;
                continue;
            }
            // `__init__` stays literal; underline is `++`.
            '_' if doubled => {
                out.push_str("__");
                i += 2;
                continue;
            }
            '*' | '~' | '+' | '_' => {
                let (tag, len) = match (ch, doubled) {
                    ('*', true) => ("b", 2),
                    ('*', false) | ('_', false) => ("i", 1),
                    ('+', true) => ("u", 2),
                    ('~', true) => ("s", 2),
                    _ => ("", 1),
                };
                if !tag.is_empty()
                    && depth < MAX_INLINE_DEPTH
                    && let Some(j) = find_close(c, i, ch, len, end)
                {
                    out.push_str(&format!("<{tag}>"));
                    render(c, i + len, j, depth + 1, links, out);
                    out.push_str(&format!("</{tag}>"));
                    i = j + len;
                    continue;
                }
                // Unmatched: literal; a doubled `**` is consumed whole.
                for _ in 0..if tag.is_empty() { 1 } else { len } {
                    lit(ch, out);
                }
                i += if tag.is_empty() { 1 } else { len };
                continue;
            }
            '[' if links && depth < MAX_INLINE_DEPTH => {
                if let Some((text_end, url, next)) = parse_link(c, i, end) {
                    out.push_str("<a href=\"");
                    escape(&url, out);
                    out.push_str("\">");
                    render(c, i + 1, text_end, depth + 1, false, out);
                    out.push_str("</a>");
                    i = next;
                    continue;
                }
            }
            '{' if depth < MAX_INLINE_DEPTH => {
                if let Some((style, open_len)) = span_open(c, i, end)
                    && let Some(close) = span_close(c, i + open_len, end)
                {
                    out.push_str(&format!("<span style=\"{style}\">"));
                    render(c, i + open_len, close, depth + 1, links, out);
                    out.push_str("</span>");
                    i = close + 3;
                    continue;
                }
            }
            _ => {}
        }
        lit(ch, out);
        i += 1;
    }
}

/// `[text](url)` at `i`: `(index of ']', url, index after ')')`. Only
/// http/https/mailto URLs qualify.
fn parse_link(c: &[char], i: usize, end: usize) -> Option<(usize, String, usize)> {
    let mut depth = 0usize;
    let mut k = i;
    let text_end = loop {
        if k >= end {
            return None;
        }
        match c[k] {
            '\\' => k += 1,
            '`' => {
                k = past_code(c, k, end);
                continue;
            }
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    break k;
                }
            }
            _ => {}
        }
        k += 1;
    };
    if text_end == i + 1 || text_end + 1 >= end || c[text_end + 1] != '(' {
        return None;
    }
    let mut parens = 1usize;
    let mut k = text_end + 2;
    while k < end {
        match c[k] {
            '(' => parens += 1,
            ')' => {
                parens -= 1;
                if parens == 0 {
                    break;
                }
            }
            ch if ch.is_whitespace() || ch.is_control() => return None,
            _ => {}
        }
        k += 1;
    }
    if k >= end {
        return None;
    }
    let url: String = c[text_end + 2..k].iter().collect();
    let lower = url.to_ascii_lowercase();
    let ok = ["http://", "https://", "mailto:"]
        .iter()
        .any(|p| lower.starts_with(p) && lower.len() > p.len());
    ok.then_some((text_end, url, k + 1))
}

/// A valid `{color:#rrggbb}` / `{bg:#rrggbb}` / `{size:large|small}` opener at
/// `i`: `(CSS declaration, opener length)`.
pub(crate) fn span_open(c: &[char], i: usize, end: usize) -> Option<(String, usize)> {
    let close = (i..end.min(i + 16)).find(|&k| c[k] == '}')?;
    let body: String = c[i + 1..close].iter().collect();
    let hex = |v: &str| {
        let h = v.strip_prefix('#')?;
        (h.len() == 6 && h.chars().all(|x| x.is_ascii_hexdigit()))
            .then(|| format!("#{}", h.to_ascii_lowercase()))
    };
    let style = match body.split_once(':')? {
        ("color", v) => format!("color:{}", hex(v)?),
        ("bg", v) => format!("background-color:{}", hex(v)?),
        ("size", v @ ("large" | "small")) => format!("font-size:{v}"),
        _ => return None,
    };
    Some((style, close + 1 - i))
}

/// Index of the `{/}` closing a span whose content starts at `from`, skipping
/// nested spans.
fn span_close(c: &[char], from: usize, end: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut k = from;
    while k < end {
        if c[k] == '\\' {
            k += 2;
            continue;
        }
        if c[k] == '{' {
            if c[k..end].starts_with(&['{', '/', '}']) {
                depth -= 1;
                if depth == 0 {
                    return Some(k);
                }
                k += 3;
                continue;
            }
            if let Some((_, len)) = span_open(c, k, end) {
                depth += 1;
                k += len;
                continue;
            }
        }
        k += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Block, Dir, Span, Style, parse_teams_html, plain_text};

    fn md(s: &str) -> String {
        markdown_to_teams_html(s)
    }

    fn style(f: impl Fn(&mut Style)) -> Style {
        let mut s = Style::default();
        f(&mut s);
        s
    }

    fn span(text: &str, style: Style) -> Span {
        Span {
            text: text.into(),
            style,
            link: None,
            mention: None,
        }
    }

    fn para(spans: Vec<Span>) -> Block {
        Block::Paragraph {
            dir: Dir::Ltr,
            spans,
        }
    }

    fn blocks(s: &str) -> Vec<Block> {
        parse_teams_html(&md(s)).blocks
    }

    // ---- inline HTML ----

    #[test]
    fn plain_matches_text_path() {
        assert_eq!(md("hello"), "<p>hello</p>");
        assert_eq!(md("one\n\ntwo"), "<p>one</p><p>&nbsp;</p><p>two</p>");
        assert_eq!(md(""), "<p>&nbsp;</p>");
        assert_eq!(md("a\r\nb"), "<p>a</p><p>b</p>");
    }

    #[test]
    fn bold_italic_underline_strike_code() {
        assert_eq!(md("**b**"), "<p><b>b</b></p>");
        assert_eq!(md("*i*"), "<p><i>i</i></p>");
        assert_eq!(md("_i_"), "<p><i>i</i></p>");
        assert_eq!(md("++u++"), "<p><u>u</u></p>");
        assert_eq!(md("~~s~~"), "<p><s>s</s></p>");
        assert_eq!(md("`c`"), "<p><code>c</code></p>");
    }

    #[test]
    fn nested_and_adjacent_inline() {
        assert_eq!(
            md("**bold *and italic* text** and ~~gone~~"),
            "<p><b>bold <i>and italic</i> text</b> and <s>gone</s></p>"
        );
    }

    #[test]
    fn code_span_is_verbatim_and_escaped() {
        assert_eq!(md("`a **b** <i>`"), "<p><code>a **b** &lt;i&gt;</code></p>");
    }

    #[test]
    fn unmatched_and_spaced_delimiters_stay_text() {
        assert_eq!(md("**oops"), "<p>**oops</p>");
        assert_eq!(md("2 * 3 * 4"), "<p>2 * 3 * 4</p>");
        assert_eq!(md("snake_case_name"), "<p>snake_case_name</p>");
        assert_eq!(md("__init__"), "<p>__init__</p>");
        assert_eq!(md("a ~ b"), "<p>a ~ b</p>");
        assert_eq!(md("`open"), "<p>`open</p>");
    }

    #[test]
    fn backslash_escapes() {
        assert_eq!(md(r"\*not italic\*"), "<p>*not italic*</p>");
        assert_eq!(md(r"a\b"), r"<p>a\b</p>");
    }

    #[test]
    fn raw_html_is_escaped() {
        assert_eq!(
            md(r#"<script>alert("x")</script> & 'q'"#),
            "<p>&lt;script&gt;alert(&quot;x&quot;)&lt;/script&gt; &amp; &#39;q&#39;</p>"
        );
        assert_eq!(
            md("**<img src=x onerror=1>**"),
            "<p><b>&lt;img src=x onerror=1&gt;</b></p>"
        );
    }

    // ---- links ----

    #[test]
    fn links() {
        assert_eq!(
            md("[Rust](https://rust-lang.org/a?b=1&c=2)"),
            r#"<p><a href="https://rust-lang.org/a?b=1&amp;c=2">Rust</a></p>"#
        );
        assert_eq!(
            md("[mail](mailto:a@b.c) and [web](HTTP://x.y)"),
            r#"<p><a href="mailto:a@b.c">mail</a> and <a href="HTTP://x.y">web</a></p>"#
        );
        assert_eq!(
            md("[**b**](https://x.y)"),
            r#"<p><a href="https://x.y"><b>b</b></a></p>"#
        );
    }

    #[test]
    fn unsafe_or_malformed_links_stay_text() {
        assert_eq!(
            md("[x](javascript:alert(1))"),
            "<p>[x](javascript:alert(1))</p>"
        );
        assert_eq!(md("[x](ftp://h)"), "<p>[x](ftp://h)</p>");
        assert_eq!(md("[x](https://a b)"), "<p>[x](https://a b)</p>");
        assert_eq!(md("[x](https://a"), "<p>[x](https://a</p>");
        assert_eq!(md("[](https://a)"), "<p>[](https://a)</p>");
        assert_eq!(md("[x]"), "<p>[x]</p>");
        assert_eq!(
            md(r#"[x](https://a"onmouseover="1)"#),
            r#"<p><a href="https://a&quot;onmouseover=&quot;1">x</a></p>"#
        );
    }

    // ---- span styles ----

    #[test]
    fn span_styles() {
        assert_eq!(
            md("{color:#FF0000}red{/} {bg:#00ff00}hl{/} {size:large}big{/} {size:small}sm{/}"),
            concat!(
                r#"<p><span style="color:#ff0000">red</span> "#,
                r#"<span style="background-color:#00ff00">hl</span> "#,
                r#"<span style="font-size:large">big</span> "#,
                r#"<span style="font-size:small">sm</span></p>"#
            )
        );
        assert_eq!(
            md("{color:#112233}a **b** {bg:#445566}c{/}{/}"),
            concat!(
                r#"<p><span style="color:#112233">a <b>b</b> "#,
                r#"<span style="background-color:#445566">c</span></span></p>"#
            )
        );
    }

    #[test]
    fn invalid_span_styles_stay_text() {
        for bad in [
            "{color:red}x{/}",
            "{color:#12345}x{/}",
            "{color:#12345g}x{/}",
            "{color:#ff0000;position:fixed}x{/}",
            "{size:huge}x{/}",
            "{size:20px}x{/}",
            "{bg:url(x)}x{/}",
            "{color:#ff0000}unclosed",
            "{/}",
        ] {
            let html = md(bad);
            assert!(!html.contains("<span"), "{bad} -> {html}");
        }
        assert_eq!(md("{color:red}x{/}"), "<p>{color:red}x{/}</p>");
    }

    // ---- blocks HTML ----

    #[test]
    fn headings_and_rule() {
        assert_eq!(
            md("# One\n## Two **b**\n### Three\n#### Four\n#nospace"),
            "<h1>One</h1><h2>Two <b>b</b></h2><h3>Three</h3><p>#### Four</p><p>#nospace</p>"
        );
        assert_eq!(md("a\n---\nb"), "<p>a</p><hr><p>b</p>");
    }

    #[test]
    fn quote_block() {
        assert_eq!(
            md("> one\n> two **b**\n>\nafter"),
            "<blockquote><p>one</p><p>two <b>b</b></p><p>&nbsp;</p></blockquote><p>after</p>"
        );
    }

    #[test]
    fn fenced_code_block() {
        assert_eq!(
            md("```rust\nfn a() { <b>&</b> }\n  **x**\n```\nafter"),
            "<pre><code>fn a() { &lt;b&gt;&amp;&lt;/b&gt; }\n  **x**</code></pre><p>after</p>"
        );
        // Unclosed fence runs to the end; blank first line is preserved.
        assert_eq!(md("```\n\nx"), "<pre><code>\n\nx</code></pre>");
    }

    #[test]
    fn lists() {
        assert_eq!(
            md("- a\n* b **c**\n\ntext"),
            "<ul><li>a</li><li>b <b>c</b></li></ul><p>text</p>"
        );
        assert_eq!(md("1. one\n2. two"), "<ol><li>one</li><li>two</li></ol>");
    }

    #[test]
    fn nested_lists() {
        assert_eq!(
            md("- a\n  - b\n    1. c\n  - d\n- e"),
            concat!(
                "<ul><li>a<ul><li>b<ol><li>c</li></ol></li><li>d</li></ul></li>",
                "<li>e</li></ul>"
            )
        );
        // Over-indented first item and a marker switch at the same level.
        assert_eq!(md("    - a"), "<ul><li>a</li></ul>");
        assert_eq!(md("- a\n1. b"), "<ul><li>a</li></ul><ol><li>b</li></ol>");
    }

    #[test]
    fn tables() {
        assert_eq!(
            md("| A | B |\n|---|:-:|\n| 1 | **2** |\n| x \\| y | `z` |\nafter"),
            concat!(
                "<table><tbody><tr><th>A</th><th>B</th></tr>",
                "<tr><td>1</td><td><b>2</b></td></tr>",
                "<tr><td>x | y</td><td><code>z</code></td></tr></tbody></table><p>after</p>"
            )
        );
        // Without the separator row it is plain text.
        assert_eq!(md("| a | b |"), "<p>| a | b |</p>");
    }

    // ---- round trip through parse_teams_html ----

    #[test]
    fn roundtrip_inline_styles() {
        assert_eq!(
            blocks("**b** *i* ++u++ ~~s~~ `c` plain"),
            vec![para(vec![
                span("b", style(|s| s.bold = true)),
                span(" ", Style::default()),
                span("i", style(|s| s.italic = true)),
                span(" ", Style::default()),
                span("u", style(|s| s.underline = true)),
                span(" ", Style::default()),
                span("s", style(|s| s.strike = true)),
                span(" ", Style::default()),
                span("c", style(|s| s.code = true)),
                span(" plain", Style::default()),
            ])]
        );
    }

    #[test]
    fn roundtrip_nested_style() {
        assert_eq!(
            blocks("**a *b***"),
            vec![para(vec![
                span("a ", style(|s| s.bold = true)),
                span(
                    "b",
                    style(|s| {
                        s.bold = true;
                        s.italic = true;
                    })
                ),
            ])]
        );
    }

    #[test]
    fn roundtrip_link() {
        assert_eq!(
            blocks("see [docs](https://x.y/a?b=1&c=2)"),
            vec![para(vec![
                span("see ", Style::default()),
                Span {
                    link: Some("https://x.y/a?b=1&c=2".into()),
                    ..span("docs", Style::default())
                },
            ])]
        );
    }

    #[test]
    fn roundtrip_span_styles_keep_text() {
        assert_eq!(
            blocks("{color:#ff0000}red{/} and {bg:#00ff00}hl{/}"),
            vec![para(vec![span("red and hl", Style::default())])]
        );
    }

    #[test]
    fn roundtrip_headings_are_bold_paragraphs() {
        assert_eq!(
            blocks("# Title\nbody"),
            vec![
                para(vec![span("Title", style(|s| s.bold = true))]),
                para(vec![span("body", Style::default())]),
            ]
        );
    }

    #[test]
    fn roundtrip_code_block_and_hr() {
        assert_eq!(
            blocks("a\n---\n```\nlet x = 1 < 2;\n  y\n```\nb"),
            vec![
                para(vec![span("a", Style::default())]),
                Block::Code {
                    text: "let x = 1 < 2;\n  y".into()
                },
                para(vec![span("b", Style::default())]),
            ]
        );
    }

    #[test]
    fn roundtrip_quote() {
        let b = blocks("> hello **world**\n> line 2\nafter");
        assert_eq!(
            b,
            vec![
                Block::Quote {
                    message_id: None,
                    author_mri: None,
                    author: None,
                    time_ms: None,
                    forwarded: false,
                    preview: "hello world\nline 2".into(),
                    dir: Dir::Ltr,
                },
                para(vec![span("after", Style::default())]),
            ]
        );
    }

    #[test]
    fn roundtrip_lists() {
        assert_eq!(
            blocks("- a\n  - b\n- c"),
            vec![Block::List {
                ordered: false,
                items: vec![
                    vec![span("a", Style::default())],
                    vec![span("b", Style::default())],
                    vec![span("c", Style::default())],
                ],
            }]
        );
        assert_eq!(
            blocks("1. **x**\n2. y"),
            vec![Block::List {
                ordered: true,
                items: vec![
                    vec![span("x", style(|s| s.bold = true))],
                    vec![span("y", Style::default())],
                ],
            }]
        );
    }

    #[test]
    fn roundtrip_table_rows_become_lines() {
        let rt = parse_teams_html(&md("| A | B |\n|---|---|\n| 1 | 2 |\nafter"));
        // Each row on its line, its cells apart (Copy, previews and notifications read this).
        assert_eq!(plain_text(&rt), "A | B\n1 | 2\nafter");
    }

    #[test]
    fn roundtrip_blank_line_and_rtl() {
        let rt = parse_teams_html(&md("مرحبا **بالعالم**\n\nhello"));
        // The two lines and the blank line between them.
        assert_eq!(rt.blocks.len(), 3);
        assert!(matches!(
            rt.blocks[0],
            Block::Paragraph { dir: Dir::Rtl, .. }
        ));
        assert_eq!(plain_text(&rt), "مرحبا بالعالم\nhello");
    }

    #[test]
    fn roundtrip_hostile_text_survives_verbatim() {
        let src = r#"<b onclick="x">hi</b> & <script>1</script>"#;
        assert_eq!(plain_text(&parse_teams_html(&md(src))), src);
    }

    // ---- what the user typed stays as typed ----

    #[test]
    fn a_greater_than_sign_without_a_space_is_text() {
        for typed in [">_<", ">:(", ">=5 users", ">>> import x", ">.<"] {
            let html = md(typed);
            assert!(!html.contains("blockquote"), "{typed} -> {html}");
            assert_eq!(plain_text(&parse_teams_html(&html)), typed);
        }
        // A quote is `> ` or a `>` alone on its line.
        assert_eq!(md("> q"), "<blockquote><p>q</p></blockquote>");
        assert_eq!(
            md("> q\n>\n> r"),
            "<blockquote><p>q</p><p>&nbsp;</p><p>r</p></blockquote>"
        );
    }

    #[test]
    fn a_backslash_stays_unless_it_keeps_markup_from_happening() {
        for typed in [
            r"¯\_(ツ)_/¯",
            r"\\server\share",
            r"C:\Users\me\.ssh",
            r"\d+\.\d+",
            r"a\b \( \! \: \.",
            r"path\to\{file}",
        ] {
            assert_eq!(plain_text(&parse_teams_html(&md(typed))), typed, "{typed}");
        }
        // Before markup, the backslash is what keeps it text, and goes.
        assert_eq!(md(r"\*not italic\*"), "<p>*not italic*</p>");
        assert_eq!(md(r"a \_b\_"), "<p>a _b_</p>");
        assert_eq!(md(r"\`x\`"), "<p>`x`</p>");
        assert_eq!(md(r"\[x\](https://a.b)"), "<p>[x](https://a.b)</p>");
        assert_eq!(md(r"\~\~x\~\~"), "<p>~~x~~</p>");
        assert_eq!(md(r"\{color:#ff0000}x"), "<p>{color:#ff0000}x</p>");
        // At the start of a line, before what would be a heading, a list or a quote.
        assert_eq!(md(r"\# x"), "<p># x</p>");
        assert_eq!(md(r"\- x"), "<p>- x</p>");
        assert_eq!(md(r"\> x"), "<p>&gt; x</p>");
        assert_eq!(md(r"1\. x"), "<p>1. x</p>");
        // Elsewhere those are text with their backslash.
        assert_eq!(md(r"a \# \- \> 1\."), r"<p>a \# \- \&gt; 1\.</p>");
        // A doubled backslash only shrinks before what it escapes.
        assert_eq!(md(r"a\\*b"), r"<p>a\*b</p>");
    }

    #[test]
    fn single_stars_and_pluses_inside_words_are_text() {
        for typed in [
            "2*3*4",
            "5*x + 3*y",
            "C++/C++",
            "a*b*c and x++y++z",
            "i++ and ++j",
        ] {
            assert_eq!(md(typed), format!("<p>{typed}</p>"), "{typed}");
        }
        // Around words they still format.
        assert_eq!(md("*it* and ++u++"), "<p><i>it</i> and <u>u</u></p>");
        assert_eq!(md("(*it*)"), "<p>(<i>it</i>)</p>");
    }

    #[test]
    fn an_ordered_list_keeps_its_first_number() {
        assert_eq!(md("3. Done"), r#"<ol start="3"><li>Done</li></ol>"#);
        assert_eq!(
            md("2024. good year"),
            r#"<ol start="2024"><li>good year</li></ol>"#
        );
        assert_eq!(md("1. a\n2. b"), "<ol><li>a</li><li>b</li></ol>");
        assert_eq!(
            md("- a\n  5. b\n  6. c"),
            r#"<ul><li>a<ol start="5"><li>b</li><li>c</li></ol></li></ul>"#
        );
    }

    #[test]
    fn runs_of_spaces_tabs_and_indentation_are_kept() {
        assert_eq!(md("a  b"), "<p>a \u{a0}b</p>");
        assert_eq!(md("    x"), "<p>\u{a0}\u{a0}\u{a0}\u{a0}x</p>");
        assert_eq!(md("a\tb"), "<p>a\u{a0}\u{a0}\u{a0}\u{a0}b</p>");
        assert_eq!(md("`a  b`"), "<p><code>a \u{a0}b</code></p>");
        for typed in ["a  b", "    indented", "x   y   z"] {
            let html = crate::markdown_to_composer_html(typed);
            assert_eq!(plain_text(&parse_teams_html(&html)), typed, "{html}");
        }
    }

    #[test]
    fn a_code_span_can_hold_backticks() {
        assert_eq!(md("``a`b``"), "<p><code>a`b</code></p>");
        assert_eq!(md("`` `x` ``"), "<p><code>`x`</code></p>");
        assert_eq!(md("x ```a``"), "<p>x ```a``</p>");
    }

    #[test]
    fn input_that_makes_nothing_visible_is_sent_as_its_text() {
        for typed in ["```", "> ", ">", "- ", "1. ", "---", "```\n```", "- \n- "] {
            let html = crate::markdown_to_composer_html(typed);
            let shown = plain_text(&parse_teams_html(&html));
            assert!(!shown.trim().is_empty(), "{typed:?} -> {html:?}");
        }
        // Something visible keeps its markup.
        assert_eq!(crate::markdown_to_composer_html("a\n---"), "<p>a</p><hr>");
    }

    #[test]
    fn pathological_input_does_not_panic() {
        for s in [
            "[[[[[[[[",
            "]]]]((((",
            "**".repeat(500).as_str(),
            "{color:#ffffff}".repeat(100).as_str(),
            "[a](https://x)".repeat(50).as_str(),
            "- ".repeat(50).as_str(),
            "|\n|-|\n|",
            "\\",
            "{",
            "```",
        ] {
            let _ = md(s);
        }
        let deep = format!("{}x{}", "*a ".repeat(40), " a*".repeat(40));
        let _ = md(&deep);
    }
}
