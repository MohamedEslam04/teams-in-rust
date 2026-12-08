//! Teams message HTML -> [`RichText`].

use scraper::{ElementRef, Html, Node};

use crate::{
    Block, RichText, Span, Style, base_direction, plain_text, spans_text, strip_bidi_controls,
};

/// Guards against pathologically nested markup.
pub(crate) const MAX_DEPTH: usize = 256;

/// Parse the HTML of a Teams message (`RichText/Html`) into [`RichText`].
///
/// Input without any tag is treated as plain text (`Text` messages): entities
/// are unescaped and each non-empty line becomes a paragraph. Never panics on
/// malformed input.
pub fn parse_teams_html(html: &str) -> RichText {
    if !has_markup(html) {
        return parse_plain(html);
    }
    let doc = Html::parse_fragment(html);
    let mut w = Walker::default();
    w.walk_children(doc.root_element(), &Ctx::default(), 0);
    w.finish()
}

/// True if `s` contains something that looks like a tag, comment or doctype.
pub(crate) fn has_markup(s: &str) -> bool {
    s.as_bytes()
        .windows(2)
        .any(|w| w[0] == b'<' && (w[1].is_ascii_alphabetic() || matches!(w[1], b'/' | b'!' | b'?')))
}

fn parse_plain(text: &str) -> RichText {
    let doc = Html::parse_fragment(text);
    let decoded: String = doc.root_element().text().collect();
    let blocks = strip_bidi_controls(&decoded)
        .split('\n')
        .map(|l| l.replace('\u{a0}', " "))
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())
        .map(|l| Block::Paragraph {
            dir: base_direction(&l),
            spans: vec![plain_span(l)],
        })
        .collect();
    RichText { blocks }
}

pub(crate) fn plain_span(text: String) -> Span {
    Span {
        text,
        style: Style::default(),
        link: None,
        mention: None,
    }
}

/// Inherited inline formatting.
#[derive(Clone, Default)]
struct Ctx {
    style: Style,
    link: Option<String>,
    mention: Option<String>,
}

#[derive(Default)]
struct ListFrame {
    ordered: bool,
    items: Vec<Vec<Span>>,
}

#[derive(Default)]
struct Walker {
    blocks: Vec<Block>,
    /// Inline run being built (paragraph, or list item while in a list).
    cur: Vec<Span>,
    list: Option<ListFrame>,
    /// Skip `itemprop="mri"` / `"time"` elements (reply-quote metadata).
    skip_quote_meta: bool,
}

pub(crate) fn attr<'a>(el: &ElementRef<'a>, name: &str) -> Option<&'a str> {
    el.value().attr(name)
}

pub(crate) fn attr_lower(el: &ElementRef, name: &str) -> String {
    attr(el, name).unwrap_or("").to_ascii_lowercase()
}

/// `text`, the first text of `el`, without the right-to-left mark that older builds of this app
/// put in front of a block that says `dir="ltr"`: messages already sent still carry it, and here
/// it would turn an English first line into a right-to-left paragraph.
pub(crate) fn own_mark_free<'a>(el: &ElementRef, text: &'a str) -> &'a str {
    if attr_lower(el, "dir") == "ltr" {
        text.trim_start_matches('\u{200F}')
    } else {
        text
    }
}

pub(crate) fn non_empty(s: Option<&str>) -> Option<String> {
    s.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub(crate) fn parse_dim(s: Option<&str>) -> Option<u32> {
    let s = s?.trim();
    s.strip_suffix("px").unwrap_or(s).trim().parse().ok()
}

pub(crate) fn is_emoji_img(el: &ElementRef) -> bool {
    attr_lower(el, "itemtype").ends_with("/emoji")
}

/// What a Teams emoticon shows, from its `alt` and its Teams id (`itemid` on an emoji `<img>`,
/// `id` on an `<emoji>` element): a real emoji in `alt` as sent, else the id decoded through
/// Teams' catalog (`muscle-tone1` is 💪🏻), else the shortcut in `alt` (`(oreo)`) decoded, else
/// `alt` itself. None when there is nothing to show.
pub(crate) fn emoticon_text(alt: Option<&str>, id: Option<&str>) -> Option<String> {
    let alt = alt.map(str::trim).filter(|a| !a.is_empty());
    let id = id.map(str::trim).filter(|i| !i.is_empty());
    let shortcut = |a: &str| a.starts_with('(') && a.ends_with(')');
    if let Some(a) = alt
        && !shortcut(a)
        && Some(a) != id
    {
        return Some(a.to_owned());
    }
    id.and_then(emoji::teams::glyph_of_key)
        .or_else(|| alt.and_then(emoji::teams::by_shortcut).map(|e| e.glyph(0)))
        .or_else(|| alt.map(str::to_owned))
}

/// Collapse HTML whitespace runs to single spaces (keeps a leading/trailing
/// space if present).
pub(crate) fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut pending = false;
    for c in s.chars() {
        if matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c') {
            pending = true;
        } else {
            if pending {
                out.push(' ');
                pending = false;
            }
            out.push(c);
        }
    }
    if pending {
        out.push(' ');
    }
    out
}

/// Trims the spaces and line breaks around a run of text, then makes its no-break spaces spaces.
/// They are kept until then so the trim leaves typed indentation alone (`&nbsp;&nbsp;x`, the way
/// HTML keeps it); a run of nothing but spaces is emptied.
pub(crate) fn trim_spans(spans: &mut Vec<Span>) {
    if spans
        .iter()
        .all(|s| s.text.chars().all(char::is_whitespace))
    {
        spans.clear();
        return;
    }
    let is_pad = |c: char| c == ' ' || c == '\n';
    while let Some(first) = spans.first_mut() {
        let trimmed = first.text.trim_start_matches(is_pad);
        if trimmed.len() != first.text.len() {
            first.text = trimmed.to_owned();
        }
        if first.text.is_empty() {
            spans.remove(0);
        } else {
            break;
        }
    }
    while let Some(last) = spans.last_mut() {
        let len = last.text.trim_end_matches(is_pad).len();
        last.text.truncate(len);
        if last.text.is_empty() {
            spans.pop();
        } else {
            break;
        }
    }
    for s in spans.iter_mut().filter(|s| s.text.contains('\u{a0}')) {
        s.text = s.text.replace('\u{a0}', " ");
    }
}

impl Walker {
    fn finish(mut self) -> RichText {
        self.flush_paragraph();
        // A blank line at the end of a message adds space under it, not a line.
        while matches!(self.blocks.last(), Some(Block::Paragraph { spans, .. }) if spans.is_empty())
        {
            self.blocks.pop();
        }
        RichText {
            blocks: self.blocks,
        }
    }

    fn flush_paragraph(&mut self) {
        let mut spans = std::mem::take(&mut self.cur);
        trim_spans(&mut spans);
        if spans.is_empty() {
            return;
        }
        let dir = base_direction(&spans_text(&spans));
        self.blocks.push(Block::Paragraph { dir, spans });
    }

    fn end_item(&mut self) {
        let mut spans = std::mem::take(&mut self.cur);
        trim_spans(&mut spans);
        if spans.is_empty() {
            return;
        }
        if let Some(list) = &mut self.list {
            list.items.push(spans);
        }
    }

    /// Block boundary: new paragraph, or a soft line break inside a list item.
    fn block_break(&mut self) {
        if self.list.is_some() {
            self.push_newline();
        } else {
            self.flush_paragraph();
        }
    }

    fn at_line_start_or_space(&self) -> bool {
        match self.cur.last().and_then(|s| s.text.chars().last()) {
            None => true,
            Some(c) => c == ' ' || c == '\n',
        }
    }

    fn push_span(&mut self, text: String, ctx: &Ctx) {
        if text.is_empty() {
            return;
        }
        if ctx.mention.is_none()
            && let Some(last) = self.cur.last_mut()
            && last.mention.is_none()
            && last.style == ctx.style
            && last.link == ctx.link
        {
            last.text.push_str(&text);
            return;
        }
        self.cur.push(Span {
            text,
            style: ctx.style.clone(),
            link: ctx.link.clone(),
            mention: ctx.mention.clone(),
        });
    }

    fn push_text(&mut self, raw: &str, ctx: &Ctx) {
        let mut text = collapse_ws(&strip_bidi_controls(raw));
        if text.starts_with(' ') && self.at_line_start_or_space() {
            text.remove(0);
        }
        // No-break spaces stay until the run is trimmed (`trim_spans`).
        self.push_span(text, ctx);
    }

    fn push_newline(&mut self) {
        if self.cur.is_empty() {
            return;
        }
        while let Some(last) = self.cur.last_mut() {
            let len = last.text.trim_end_matches(' ').len();
            last.text.truncate(len);
            if last.text.is_empty() {
                self.cur.pop();
            } else {
                break;
            }
        }
        if self.cur.is_empty() {
            return;
        }
        self.push_span("\n".to_owned(), &Ctx::default());
    }

    fn walk_children(&mut self, el: ElementRef, ctx: &Ctx, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for (i, child) in el.children().enumerate() {
            match child.value() {
                Node::Text(t) => {
                    self.push_text(if i == 0 { own_mark_free(&el, t) } else { t }, ctx)
                }
                Node::Element(_) => {
                    if let Some(e) = ElementRef::wrap(child) {
                        self.element(e, ctx, depth + 1);
                    }
                }
                _ => {}
            }
        }
    }

    fn element(&mut self, el: ElementRef, ctx: &Ctx, depth: usize) {
        if self.skip_quote_meta && matches!(attr(&el, "itemprop"), Some("mri" | "time")) {
            return;
        }
        let name = el.value().name();
        let styled = |f: fn(&mut Style)| {
            let mut c = ctx.clone();
            f(&mut c.style);
            c
        };
        match name {
            "script" | "style" | "head" | "title" | "template" => {}
            "br" => self.push_newline(),
            "hr" => self.block_break(),
            // A table stays a table; inside a list item it is text, as the item's other blocks are.
            "table" if self.list.is_none() => {
                self.flush_paragraph();
                let table = crate::rich::display_table(
                    el,
                    &ctx.style,
                    ctx.link.clone(),
                    ctx.mention.clone(),
                    depth,
                );
                if table.rows.iter().flatten().any(|c| !c.spans.is_empty()) {
                    self.blocks.push(Block::Table(table));
                }
            }
            "p" => {
                self.block_break();
                let before = self.blocks.len();
                self.walk_children(el, ctx, depth);
                // The composer's blank line (`<p>&nbsp;</p>`) is an empty paragraph, as the rich
                // decoder keeps it, but only after a paragraph: before a message's text, or after
                // a reply quote card, it would only push the text down.
                if self.list.is_none()
                    && self.blocks.len() == before
                    && crate::rich::is_blank_line(&el)
                    && matches!(self.blocks.last(), Some(Block::Paragraph { .. }))
                {
                    self.cur.clear();
                    self.blocks.push(Block::Paragraph {
                        dir: crate::Dir::Ltr,
                        spans: Vec::new(),
                    });
                } else {
                    self.block_break();
                }
            }
            "div" | "section" | "article" | "header" | "footer" | "center" | "figure"
            | "figcaption" | "table" | "thead" | "tbody" | "tfoot" | "tr" | "dl" | "dt" | "dd" => {
                self.block_break();
                self.walk_children(el, ctx, depth);
                self.block_break();
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.block_break();
                self.walk_children(el, &styled(|s| s.bold = true), depth);
                self.block_break();
            }
            "td" | "th" => {
                self.walk_children(el, ctx, depth);
                self.push_text(" ", ctx);
            }
            "blockquote" => {
                if self.list.is_some() {
                    self.walk_children(el, ctx, depth);
                } else {
                    self.quote(el);
                }
            }
            // `codeblock` is how Teams writes a code block in some messages.
            "pre" | "codeblock" => {
                if self.list.is_some() {
                    self.walk_children(el, &styled(|s| s.code = true), depth);
                } else {
                    self.flush_paragraph();
                    let mut text = String::new();
                    raw_text(el, &mut text, 0);
                    if !text.trim().is_empty() {
                        self.blocks.push(Block::Code { text });
                    }
                }
            }
            "ul" | "ol" => {
                if self.list.is_some() {
                    // Nested list: flatten its items into the outer list.
                    self.end_item();
                    self.walk_children(el, ctx, depth);
                    self.end_item();
                } else {
                    self.flush_paragraph();
                    self.list = Some(ListFrame {
                        ordered: name == "ol",
                        items: Vec::new(),
                    });
                    self.walk_children(el, ctx, depth);
                    self.end_item();
                    if let Some(list) = self.list.take()
                        && !list.items.is_empty()
                    {
                        self.blocks.push(Block::List {
                            ordered: list.ordered,
                            items: list.items,
                        });
                    }
                }
            }
            "li" => {
                if self.list.is_some() {
                    self.end_item();
                    self.walk_children(el, ctx, depth);
                    self.end_item();
                } else {
                    self.block_break();
                    self.walk_children(el, ctx, depth);
                    self.block_break();
                }
            }
            "img" => self.image(el, ctx),
            // Graph's form of an emoticon: `<emoji id="cool" alt="😎" title="Cool"></emoji>`.
            "emoji" => {
                if let Some(text) = emoticon_text(attr(&el, "alt"), attr(&el, "id")) {
                    self.push_span(text, ctx);
                }
                self.walk_children(el, ctx, depth);
            }
            "b" | "strong" => self.walk_children(el, &styled(|s| s.bold = true), depth),
            "i" | "em" => self.walk_children(el, &styled(|s| s.italic = true), depth),
            "u" => self.walk_children(el, &styled(|s| s.underline = true), depth),
            "s" | "strike" | "del" => self.walk_children(el, &styled(|s| s.strike = true), depth),
            "code" | "tt" => self.walk_children(el, &styled(|s| s.code = true), depth),
            "a" => {
                let mut c = ctx.clone();
                if let Some(href) = non_empty(attr(&el, "href")) {
                    c.link = Some(href);
                }
                self.walk_children(el, &c, depth);
            }
            "at" => {
                let mut c = ctx.clone();
                c.mention = Some(attr(&el, "id").unwrap_or("").to_owned());
                self.walk_children(el, &c, depth);
            }
            _ => {
                let mut c = ctx.clone();
                if name == "span" && attr_lower(&el, "itemtype").ends_with("/mention") {
                    c.mention = Some(attr(&el, "itemid").unwrap_or("").to_owned());
                }
                self.walk_children(el, &c, depth);
            }
        }
    }

    fn image(&mut self, el: ElementRef, ctx: &Ctx) {
        if is_emoji_img(&el) {
            if let Some(text) = emoticon_text(attr(&el, "alt"), attr(&el, "itemid")) {
                self.push_span(text, ctx);
            }
            return;
        }
        let Some(src) = non_empty(attr(&el, "src")) else {
            return;
        };
        let lower = src.to_ascii_lowercase();
        if self.list.is_some() || !(lower.starts_with("http://") || lower.starts_with("https://")) {
            return;
        }
        self.flush_paragraph();
        self.blocks.push(Block::Image {
            url: src,
            width: parse_dim(attr(&el, "width")),
            height: parse_dim(attr(&el, "height")),
        });
    }

    fn quote(&mut self, el: ElementRef) {
        self.flush_paragraph();
        let is_reply = attr_lower(&el, "itemtype").ends_with("/reply");
        let forwarded = attr_lower(&el, "itemtype").ends_with("/forward");
        let mut message_id = None;
        let mut author_mri = None;
        let mut author = None;
        let mut time_ms = None;
        // A forwarded picture or GIF is not quote text: it leaves the card as a block of its own
        // right after it, where a top-level image would be.
        let mut images = Vec::new();
        let preview = if is_reply {
            message_id = non_empty(attr(&el, "itemid"));
            let find = |prop: &str| {
                el.descendants()
                    .filter_map(ElementRef::wrap)
                    .find(|e| attr(e, "itemprop") == Some(prop))
            };
            if let Some(mri) = find("mri") {
                author_mri = non_empty(attr(&mri, "itemid"));
                author = Some(inline_text(mri, false)).filter(|s| !s.is_empty());
            }
            time_ms = find("time").and_then(|t| attr(&t, "itemid")?.trim().parse().ok());
            match find("preview") {
                Some(p) => quote_lines(p, false),
                None => quote_lines(el, true),
            }
        } else if forwarded {
            let (text, imgs) = quote_content(el);
            images = imgs;
            text
        } else {
            quote_lines(el, false)
        };
        // A forward of only a picture has nothing to put in a card: the picture stands alone.
        if forwarded && preview.is_empty() && !images.is_empty() {
            self.blocks.extend(images);
            return;
        }
        let dir = base_direction(&preview);
        self.blocks.push(Block::Quote {
            message_id,
            author_mri,
            author,
            time_ms,
            forwarded,
            preview,
            dir,
        });
        self.blocks.extend(images);
    }
}

/// Descendant text with emoji/mention handling, flattened to one
/// whitespace-collapsed line.
fn inline_text(el: ElementRef, skip_quote_meta: bool) -> String {
    let mut w = Walker {
        skip_quote_meta,
        ..Walker::default()
    };
    w.walk_children(el, &Ctx::default(), 0);
    let text = plain_text(&w.finish());
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Like [`inline_text`] but keeps the line breaks (`<br>`, one `<p>` per line) of a quoted
/// message as `'\n'`; empty lines are dropped.
fn quote_lines(el: ElementRef, skip_quote_meta: bool) -> String {
    let mut w = Walker {
        skip_quote_meta,
        ..Walker::default()
    };
    w.walk_children(el, &Ctx::default(), 0);
    plain_text(&w.finish())
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// [`quote_lines`] of a forwarded message, with its images taken out of the text.
fn quote_content(el: ElementRef) -> (String, Vec<Block>) {
    let mut w = Walker::default();
    w.walk_children(el, &Ctx::default(), 0);
    let (images, rest): (Vec<_>, Vec<_>) = w
        .finish()
        .blocks
        .into_iter()
        .partition(|b| matches!(b, Block::Image { .. }));
    let text = plain_text(&RichText { blocks: rest })
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    (text, images)
}

/// Verbatim descendant text (for `<pre>`), `<br>` as newline. A no-break space (how Teams keeps
/// indentation) is a space, so copied code runs; bidi controls go, as in any text.
pub(crate) fn raw_text(el: ElementRef, out: &mut String, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    for child in el.children() {
        match child.value() {
            Node::Text(t) => out.push_str(&strip_bidi_controls(t).replace('\u{a0}', " ")),
            Node::Element(e) => match e.name() {
                "br" => out.push('\n'),
                "script" | "style" => {}
                _ => {
                    if let Some(e) = ElementRef::wrap(child) {
                        raw_text(e, out, depth + 1);
                    }
                }
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Dir;

    type StyleFn = fn(&mut Style);

    fn st() -> Style {
        Style::default()
    }

    fn sp(text: &str) -> Span {
        Span {
            text: text.into(),
            style: st(),
            link: None,
            mention: None,
        }
    }

    fn para(dir: Dir, spans: Vec<Span>) -> Block {
        Block::Paragraph { dir, spans }
    }

    fn ltr(text: &str) -> Block {
        para(Dir::Ltr, vec![sp(text)])
    }

    fn parse(html: &str) -> Vec<Block> {
        parse_teams_html(html).blocks
    }

    fn styled(text: &str, f: impl Fn(&mut Style)) -> Span {
        let mut s = sp(text);
        f(&mut s.style);
        s
    }

    // ---- plain text ----

    #[test]
    fn plain_text_input() {
        assert_eq!(parse("hello world"), vec![ltr("hello world")]);
    }

    #[test]
    fn plain_text_unescapes_entities() {
        assert_eq!(
            parse("a &amp; b &lt;c&gt; &#x1F44D;"),
            vec![ltr("a & b <c> \u{1F44D}")]
        );
    }

    #[test]
    fn plain_text_lines_and_less_than() {
        assert_eq!(
            parse("1 < 2\n\n  next  \r\nlast"),
            vec![ltr("1 < 2"), ltr("next"), ltr("last")]
        );
    }

    #[test]
    fn empty_input() {
        assert!(parse("").is_empty());
        assert!(parse("   \n ").is_empty());
    }

    // ---- paragraphs / whitespace ----

    #[test]
    fn paragraphs_and_divs() {
        assert_eq!(
            parse("<p>one</p><div>two</div><p>three</p>"),
            vec![ltr("one"), ltr("two"), ltr("three")]
        );
    }

    #[test]
    fn nested_div_with_paragraphs() {
        assert_eq!(
            parse("<div>a<p>b</p>c</div>"),
            vec![ltr("a"), ltr("b"), ltr("c")]
        );
    }

    #[test]
    fn empty_paragraphs_dropped() {
        assert_eq!(
            parse("<p></p><p>&nbsp;</p><p> </p><p>x</p><p><br></p>"),
            vec![ltr("x")]
        );
    }

    fn blank() -> Block {
        para(Dir::Ltr, vec![])
    }

    #[test]
    fn a_blank_line_between_paragraphs_is_kept() {
        // What the composer sends for a blank line; one per typed blank line.
        assert_eq!(
            parse("<p>a</p><p>&nbsp;</p><p>b</p><p>&nbsp;</p><p>&nbsp;</p><p>c</p>"),
            vec![ltr("a"), blank(), ltr("b"), blank(), blank(), ltr("c")]
        );
        // Not a blank line: nothing typed, or spaces only.
        assert_eq!(
            parse("<p>a</p><p></p><p> </p><p><br></p><p>b</p>"),
            vec![ltr("a"), ltr("b")]
        );
    }

    #[test]
    fn a_blank_line_at_either_end_or_after_a_quote_adds_nothing() {
        assert_eq!(
            parse("<p>&nbsp;</p><p>a</p><p>&nbsp;</p><p>&nbsp;</p>"),
            vec![ltr("a")]
        );
        let quote = reply_html("1731234100000", "Sara Hassan", "first");
        assert_eq!(
            parse(&format!("{quote}<p>&nbsp;</p><p>my reply</p>")),
            parse(&format!("{quote}<p>my reply</p>"))
        );
    }

    #[test]
    fn a_blank_line_leaves_previews_alone() {
        let rt = parse_teams_html("<p>a</p><p>&nbsp;</p><p>b</p>");
        assert_eq!(rt.blocks.len(), 3);
        assert_eq!(plain_text(&rt), "a\nb");
    }

    #[test]
    fn whitespace_collapsing() {
        assert_eq!(
            parse("<p>  hello \n\t  world  </p>"),
            vec![ltr("hello world")]
        );
    }

    #[test]
    fn collapse_across_inline_boundaries() {
        assert_eq!(
            parse("<p>a <b> b</b> c</p>"),
            vec![para(
                Dir::Ltr,
                vec![sp("a "), styled("b", |s| s.bold = true), sp(" c")]
            )]
        );
    }

    #[test]
    fn nbsp_becomes_space() {
        assert_eq!(parse("<p>a&nbsp;b</p>"), vec![ltr("a b")]);
        assert_eq!(parse("<p>a\u{a0}b</p>"), vec![ltr("a b")]);
    }

    #[test]
    fn no_break_spaces_keep_indentation_and_runs_of_spaces() {
        assert_eq!(parse("<p>&nbsp;&nbsp;x</p>"), vec![ltr("  x")]);
        assert_eq!(parse("<p>a&nbsp;&nbsp; b</p>"), vec![ltr("a   b")]);
        assert_eq!(
            parse("<p>a<br>&nbsp;&nbsp;&nbsp;&nbsp;b</p>"),
            vec![ltr("a\n    b")]
        );
    }

    #[test]
    fn bidi_controls_are_dropped_from_message_text() {
        assert_eq!(
            parse("<p>invoice\u{202e}fdp.exe</p>"),
            vec![ltr("invoicefdp.exe")]
        );
        assert_eq!(parse("plain \u{2067}text\u{2069}"), vec![ltr("plain text")]);
        assert_eq!(
            parse("<pre>let a = \"\u{202e}x\";</pre>"),
            vec![Block::Code {
                text: "let a = \"x\";".into()
            }]
        );
    }

    #[test]
    fn br_is_newline_in_paragraph() {
        assert_eq!(parse("<p>a<br>b <br/> c</p>"), vec![ltr("a\nb\nc")]);
    }

    #[test]
    fn leading_and_trailing_br_trimmed() {
        assert_eq!(parse("<p><br>a<br></p>"), vec![ltr("a")]);
    }

    // ---- direction ----

    #[test]
    fn arabic_paragraph_is_rtl() {
        assert_eq!(
            parse("<p>تمام 👍 هراجع الـ PR</p>"),
            vec![para(Dir::Rtl, vec![sp("تمام 👍 هراجع الـ PR")])]
        );
    }

    #[test]
    fn english_first_mixed_is_ltr() {
        assert_eq!(
            parse("<p>Quick question: هل الـ endpoint</p>"),
            vec![ltr("Quick question: هل الـ endpoint")]
        );
    }

    #[test]
    fn per_paragraph_direction() {
        let blocks = parse("<p>hello</p><p>مرحبا</p>");
        assert!(matches!(blocks[0], Block::Paragraph { dir: Dir::Ltr, .. }));
        assert!(matches!(blocks[1], Block::Paragraph { dir: Dir::Rtl, .. }));
    }

    // ---- inline styles ----

    #[test]
    fn simple_styles() {
        let cases: [(&str, StyleFn); 9] = [
            ("b", |s| s.bold = true),
            ("strong", |s| s.bold = true),
            ("i", |s| s.italic = true),
            ("em", |s| s.italic = true),
            ("u", |s| s.underline = true),
            ("s", |s| s.strike = true),
            ("strike", |s| s.strike = true),
            ("del", |s| s.strike = true),
            ("code", |s| s.code = true),
        ];
        for (tag, f) in cases {
            assert_eq!(
                parse(&format!("<p><{tag}>x</{tag}></p>")),
                vec![para(Dir::Ltr, vec![styled("x", f)])],
                "tag {tag}"
            );
        }
    }

    #[test]
    fn nested_styles_combine() {
        let mut both = sp("bi");
        both.style.bold = true;
        both.style.italic = true;
        assert_eq!(
            parse("<p><b>b<i>bi</i></b><i>i</i></p>"),
            vec![para(
                Dir::Ltr,
                vec![
                    styled("b", |s| s.bold = true),
                    both,
                    styled("i", |s| s.italic = true)
                ]
            )]
        );
    }

    #[test]
    fn adjacent_same_style_spans_merge() {
        assert_eq!(
            parse("<p><b>a</b><b>b</b>c</p>"),
            vec![para(
                Dir::Ltr,
                vec![styled("ab", |s| s.bold = true), sp("c")]
            )]
        );
    }

    #[test]
    fn link() {
        let mut l = sp("site");
        l.link = Some("https://example.com/a?b=1&c=2".into());
        assert_eq!(
            parse(r#"<p>see <a href="https://example.com/a?b=1&amp;c=2">site</a></p>"#),
            vec![para(Dir::Ltr, vec![sp("see "), l])]
        );
    }

    #[test]
    fn link_with_bold_inside() {
        let mut l = styled("x", |s| s.bold = true);
        l.link = Some("https://e.com".into());
        assert_eq!(
            parse(r#"<a href="https://e.com"><b>x</b></a>"#),
            vec![para(Dir::Ltr, vec![l])]
        );
    }

    #[test]
    fn anchor_without_href_is_plain() {
        assert_eq!(parse("<a>x</a>"), vec![ltr("x")]);
    }

    // ---- code ----

    #[test]
    fn pre_block_preserves_whitespace() {
        assert_eq!(
            parse("<pre>fn main() {\n    println!(\"hi\");\n}</pre>"),
            vec![Block::Code {
                text: "fn main() {\n    println!(\"hi\");\n}".into()
            }]
        );
    }

    #[test]
    fn pre_with_inner_code_and_entities() {
        assert_eq!(
            parse("<p>before</p><pre><code>a &lt; b\n  c</code></pre><p>after</p>"),
            vec![
                ltr("before"),
                Block::Code {
                    text: "a < b\n  c".into()
                },
                ltr("after")
            ]
        );
    }

    #[test]
    fn a_teams_codeblock_is_code_and_its_no_break_spaces_are_spaces() {
        assert_eq!(
            parse(
                "<p>x</p><codeblock class=\"\"><span>if a:<br>&nbsp;&nbsp;&nbsp;&nbsp;b()</span></codeblock>"
            ),
            vec![
                ltr("x"),
                Block::Code {
                    text: "if a:\n    b()".into()
                }
            ]
        );
        assert_eq!(
            parse("<pre><code>a&nbsp;&nbsp;b</code></pre>"),
            vec![Block::Code {
                text: "a  b".into()
            }]
        );
    }

    #[test]
    fn pre_with_br_lines() {
        assert_eq!(
            parse("<pre>a<br>b</pre>"),
            vec![Block::Code {
                text: "a\nb".into()
            }]
        );
    }

    // ---- lists ----

    #[test]
    fn unordered_list() {
        assert_eq!(
            parse("<ul><li>one</li><li>two <b>x</b></li></ul>"),
            vec![Block::List {
                ordered: false,
                items: vec![
                    vec![sp("one")],
                    vec![sp("two "), styled("x", |s| s.bold = true)]
                ]
            }]
        );
    }

    #[test]
    fn ordered_list_between_paragraphs() {
        assert_eq!(
            parse("<p>intro</p>\n<ol>\n <li>a</li>\n <li>b</li>\n</ol>\n<p>outro</p>"),
            vec![
                ltr("intro"),
                Block::List {
                    ordered: true,
                    items: vec![vec![sp("a")], vec![sp("b")]]
                },
                ltr("outro")
            ]
        );
    }

    #[test]
    fn list_item_with_paragraph_and_nested_list() {
        assert_eq!(
            parse("<ul><li><p>a</p></li><li>b<ul><li>c</li></ul></li></ul>"),
            vec![Block::List {
                ordered: false,
                items: vec![vec![sp("a")], vec![sp("b")], vec![sp("c")]]
            }]
        );
    }

    #[test]
    fn empty_list_dropped() {
        assert!(parse("<ul><li></li></ul>").is_empty());
    }

    // ---- mentions ----

    #[test]
    fn mention_span() {
        let mut m = sp("Ahmed Ali");
        m.mention = Some("0".into());
        assert_eq!(
            parse(
                r#"<p><span itemscope itemtype="http://schema.skype.com/Mention" itemid="0">Ahmed Ali</span> please check</p>"#
            ),
            vec![para(Dir::Ltr, vec![m, sp(" please check")])]
        );
    }

    #[test]
    fn mention_at_tag() {
        let mut m = sp("Name");
        m.mention = Some("8:orgid:abc".into());
        assert_eq!(
            parse(r#"<p>hi <at id="8:orgid:abc">Name</at>!</p>"#),
            vec![para(Dir::Ltr, vec![sp("hi "), m, sp("!")])]
        );
    }

    #[test]
    fn two_adjacent_mentions_stay_separate() {
        let html = r#"<span itemtype="http://schema.skype.com/Mention" itemid="0">A</span><span itemtype="http://schema.skype.com/Mention" itemid="1">B</span>"#;
        let Block::Paragraph { spans, .. } = &parse(html)[0] else {
            panic!()
        };
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[1].mention.as_deref(), Some("1"));
    }

    // ---- emoji ----

    const EMOJI: &str = r#"<span class="animated-emoticon-50-cool" title="Cool" type="(cool)"><img itemscope itemtype="http://schema.skype.com/Emoji" itemid="cool" src="https://statics.teams.cdn.office.net/evergreen-assets/skype/v2/cool/50.png" title="Cool" alt="😎" style="width:20px;height:20px;"></span>"#;

    #[test]
    fn emoji_span_uses_alt_only() {
        assert_eq!(
            parse(&format!("<p>nice {EMOJI} work</p>")),
            vec![ltr("nice 😎 work")]
        );
    }

    #[test]
    fn bare_emoji_img() {
        assert_eq!(
            parse(
                r#"<p>x<img itemtype="http://schema.skype.com/Emoji" alt="👍" src="https://e/1.png">y</p>"#
            ),
            vec![ltr("x👍y")]
        );
    }

    #[test]
    fn emoji_only_message_is_not_an_image_block() {
        assert_eq!(parse(EMOJI), vec![ltr("😎")]);
    }

    #[test]
    fn emoji_inherits_style() {
        assert_eq!(
            parse(r#"<b><img itemtype="http://schema.skype.com/Emoji" alt="👍"></b>"#),
            vec![para(Dir::Ltr, vec![styled("👍", |s| s.bold = true)])]
        );
    }

    #[test]
    fn emoji_without_alt_is_decoded_from_its_teams_id() {
        assert_eq!(
            parse(
                r#"<p>go<img itemscope itemtype="http://schema.skype.com/Emoji" itemid="muscle-tone1" src="https://e/50.png"></p>"#
            ),
            vec![ltr("go💪🏻")]
        );
        // An alt that only repeats the id, or is a shortcut, is decoded too.
        assert_eq!(
            parse(
                r#"<p><img itemtype="http://schema.skype.com/Emoji" itemid="cwl" alt="cwl"></p>"#
            ),
            vec![ltr("😂")]
        );
        assert_eq!(
            parse(r#"<p><img itemtype="http://schema.skype.com/Emoji" alt="(flex)"></p>"#),
            vec![ltr("💪")]
        );
        // A Teams-only animation shows its stand-in, never the raw code.
        assert_eq!(
            parse(
                r#"<p><img itemtype="http://schema.skype.com/Emoji" itemid="oreo" alt="(oreo)"></p>"#
            ),
            vec![ltr("🍪")]
        );
    }

    #[test]
    fn graph_emoji_elements_show_their_emoji() {
        assert_eq!(
            parse(r#"<p>ok <emoji id="cool" alt="😎" title="Cool"></emoji> then</p>"#),
            vec![ltr("ok 😎 then")]
        );
        assert_eq!(
            parse(r#"<p><emoji id="yes-tone3" title="Yes"></emoji></p>"#),
            vec![ltr("👍🏽")]
        );
    }

    #[test]
    fn an_unknown_emoticon_keeps_its_alt() {
        assert_eq!(
            parse(
                r#"<p><img itemtype="http://schema.skype.com/Emoji" itemid="zzqq" alt="(zzqq)"></p>"#
            ),
            vec![ltr("(zzqq)")]
        );
    }

    #[test]
    fn numeric_entity_emoji() {
        assert_eq!(parse("<p>&#x1F44D;</p>"), vec![ltr("\u{1F44D}")]);
    }

    // ---- images ----

    #[test]
    fn ams_image() {
        assert_eq!(
            parse(
                r#"<p><img itemscope="png" itemtype="http://schema.skype.com/AMSImage" src="https://eu-api.asm.skype.com/v1/objects/0-weu-d1-abc/views/imgo" width="250" height="141" id="x-1"></p>"#
            ),
            vec![Block::Image {
                url: "https://eu-api.asm.skype.com/v1/objects/0-weu-d1-abc/views/imgo".into(),
                width: Some(250),
                height: Some(141)
            }]
        );
    }

    #[test]
    fn image_without_numeric_dims() {
        assert_eq!(
            parse(r#"<img src="http://x/y.png" width="auto" height="12px">"#),
            vec![Block::Image {
                url: "http://x/y.png".into(),
                width: None,
                height: Some(12)
            }]
        );
    }

    #[test]
    fn image_splits_paragraph() {
        assert_eq!(
            parse(r#"<p>before<img src="https://x/y.png">after</p>"#),
            vec![
                ltr("before"),
                Block::Image {
                    url: "https://x/y.png".into(),
                    width: None,
                    height: None
                },
                ltr("after")
            ]
        );
    }

    #[test]
    fn non_http_image_ignored() {
        assert!(parse(r#"<img src="data:image/png;base64,AAAA">"#).is_empty());
        assert!(parse(r#"<img>"#).is_empty());
    }

    // ---- quotes ----

    const REPLY: &str = r#"<blockquote itemscope itemtype="http://schema.skype.com/Reply" itemid="1731234567890"><strong itemprop="mri" itemid="8:orgid:11111111-2222-3333-4444-555555555555">Sara Hassan</strong><span itemprop="time" itemid="1731234567890"></span><p itemprop="preview">the original message text</p></blockquote><p>my reply</p>"#;

    #[test]
    fn reply_quote() {
        assert_eq!(
            parse(REPLY),
            vec![
                Block::Quote {
                    message_id: Some("1731234567890".into()),
                    author_mri: Some("8:orgid:11111111-2222-3333-4444-555555555555".into()),
                    author: Some("Sara Hassan".into()),
                    time_ms: Some(1731234567890),
                    forwarded: false,
                    preview: "the original message text".into(),
                    dir: Dir::Ltr
                },
                ltr("my reply")
            ]
        );
    }

    #[test]
    fn reply_quote_arabic_preview_is_rtl() {
        let html = REPLY.replace("the original message text", "الرسالة الأصلية");
        let Block::Quote { dir, preview, .. } = &parse(&html)[0] else {
            panic!()
        };
        assert_eq!(*dir, Dir::Rtl);
        assert_eq!(preview, "الرسالة الأصلية");
    }

    #[test]
    fn reply_quote_preview_with_emoji_and_entities() {
        let html = REPLY.replace("the original message text", &format!("a &amp; b {EMOJI}"));
        let Block::Quote { preview, .. } = &parse(&html)[0] else {
            panic!()
        };
        assert_eq!(preview, "a & b 😎");
    }

    #[test]
    fn reply_quote_without_preview_element_uses_text() {
        let html = r#"<blockquote itemscope itemtype="http://schema.skype.com/Reply" itemid="5"><strong itemprop="mri" itemid="8:x">Bob</strong><span itemprop="time" itemid="5"></span>hello there</blockquote>"#;
        assert_eq!(
            parse(html),
            vec![Block::Quote {
                message_id: Some("5".into()),
                author_mri: Some("8:x".into()),
                author: Some("Bob".into()),
                time_ms: Some(5),
                forwarded: false,
                preview: "hello there".into(),
                dir: Dir::Ltr
            }]
        );
    }

    fn reply_html(id: &str, name: &str, preview: &str) -> String {
        format!(
            r#"<blockquote itemscope="" itemtype="http://schema.skype.com/Reply" itemid="{id}"><strong itemprop="mri" itemid="8:orgid:{id}">{name}</strong><span itemprop="time" itemid="{id}"></span><p itemprop="preview">{preview}</p></blockquote>"#
        )
    }

    #[test]
    fn several_reply_quotes_and_the_text_after_them() {
        let html = format!(
            "{}<p>&nbsp;</p>{}{}<p>my answer</p>",
            reply_html("1731234100000", "Sara Hassan", "first line<br>second line"),
            reply_html("1731234200000", "Omar Ali", "بص انا غلطت<br>خلاص"),
            reply_html("1731234300000", "Sara Hassan", "one<br><br>two"),
        );
        let quote = |id: &str, name: &str, preview: &str, dir| Block::Quote {
            message_id: Some(id.into()),
            author_mri: Some(format!("8:orgid:{id}")),
            author: Some(name.into()),
            time_ms: id.parse().ok(),
            forwarded: false,
            preview: preview.into(),
            dir,
        };
        assert_eq!(
            parse(&html),
            vec![
                quote(
                    "1731234100000",
                    "Sara Hassan",
                    "first line\nsecond line",
                    Dir::Ltr
                ),
                quote("1731234200000", "Omar Ali", "بص انا غلطت\nخلاص", Dir::Rtl),
                quote("1731234300000", "Sara Hassan", "one\ntwo", Dir::Ltr),
                ltr("my answer"),
            ]
        );
    }

    #[test]
    fn plain_blockquote() {
        assert_eq!(
            parse("<blockquote>quoted  text</blockquote><p>x</p>"),
            vec![
                Block::Quote {
                    message_id: None,
                    author_mri: None,
                    author: None,
                    time_ms: None,
                    forwarded: false,
                    preview: "quoted text".into(),
                    dir: Dir::Ltr
                },
                ltr("x")
            ]
        );
    }

    #[test]
    fn forwarded_blockquotes_are_marked_and_keep_their_paragraphs() {
        let html = r#"<blockquote itemtype="http://schema.skype.com/Forward"><p>one</p><p>two</p></blockquote><blockquote itemtype="http://schema.skype.com/Forward"><p>مرحبا</p></blockquote>"#;
        let blocks = parse(html);
        let quote = |preview: &str, dir| Block::Quote {
            message_id: None,
            author_mri: None,
            author: None,
            time_ms: None,
            forwarded: true,
            preview: preview.into(),
            dir,
        };
        assert_eq!(
            blocks,
            vec![quote("one\ntwo", Dir::Ltr), quote("مرحبا", Dir::Rtl)]
        );
    }

    #[test]
    fn forwarded_gif_is_a_lone_image_without_an_empty_card() {
        let html = r#"<blockquote itemtype="http://schema.skype.com/Forward"><div><img src="https://media4.giphy.com/media/v1.Y2lkPWZjZGU1NDk1ZGgzaTI4cnd1N21mMWkwZHV5eDgyN3UwNGN3bDF4NnR1ZWNhbDFlaSZlcD12MV9naWZzX3NlYXJjaCZjdD1n/QtkaYLHzBgh0WUCgjC/giphy.gif" alt="Pack It Up Its Over GIF" itemscope="" itemtype="http://schema.skype.com/Giphy" style="width:480px; height:320px"></div></blockquote>"#;
        assert_eq!(
            parse(html),
            vec![
                Block::Image {
                    url: "https://media4.giphy.com/media/v1.Y2lkPWZjZGU1NDk1ZGgzaTI4cnd1N21mMWkwZHV5eDgyN3UwNGN3bDF4NnR1ZWNhbDFlaSZlcD12MV9naWZzX3NlYXJjaCZjdD1n/QtkaYLHzBgh0WUCgjC/giphy.gif".into(),
                    width: None,
                    height: None,
                },
            ]
        );
    }

    #[test]
    fn forwarded_text_with_an_image_keeps_its_text_in_the_card() {
        let html = r#"<blockquote itemtype="http://schema.skype.com/Forward"><p>look</p><img src="https://x/y.png"></blockquote>"#;
        let blocks = parse(html);
        assert!(
            matches!(&blocks[0], Block::Quote { preview, forwarded: true, .. } if preview == "look")
        );
        assert!(matches!(&blocks[1], Block::Image { url, .. } if url == "https://x/y.png"));
        assert_eq!(blocks.len(), 2);
    }

    #[test]
    fn reply_quote_image_stays_in_its_preview() {
        let html = r#"<blockquote itemscope="" itemtype="http://schema.skype.com/Reply" itemid="1"><strong itemprop="mri" itemid="8:orgid:a">Ann</strong><p itemprop="preview"><img src="https://x/y.png"></p></blockquote>"#;
        let blocks = parse(html);
        assert_eq!(blocks.len(), 1);
        assert!(matches!(&blocks[0], Block::Quote { preview, .. } if preview == "[image]"));
    }

    // ---- tables ----

    /// The table IronTeams' own composer sends for a Markdown `| a | b |` table, as stored.
    const COMPOSER_TABLE: &str = "<table>\n<thead>\n<tr>\n<th>التيكت</th>\n<th>الرابط</th>\n<th>سبب الإشكال</th>\n</tr>\n</thead>\n<tbody>\n<tr>\n<td>CPS-173</td>\n<td>فتح التيكت</td>\n<td>حساب فائدة القرض البنكي التقليدي ورسوم التمويل المرتبطة به، لو كانت زيادة على القرض مقابل الزمن.</td>\n</tr>\n</tbody>\n</table>";

    /// Each cell's text, row by row, and whether it is a header cell.
    fn table_cells(block: &Block) -> Vec<Vec<(String, bool)>> {
        let Block::Table(t) = block else {
            panic!("not a table: {block:?}");
        };
        t.rows
            .iter()
            .map(|r| r.iter().map(|c| (spans_text(&c.spans), c.header)).collect())
            .collect()
    }

    fn cell(text: &str, header: bool) -> (String, bool) {
        (text.to_owned(), header)
    }

    #[test]
    fn a_table_is_one_table_block_and_its_whitespace_nodes_are_nothing() {
        let blocks = parse(COMPOSER_TABLE);
        assert_eq!(blocks.len(), 1, "{blocks:?}");
        assert_eq!(
            table_cells(&blocks[0]),
            vec![
                vec![
                    cell("التيكت", true),
                    cell("الرابط", true),
                    cell("سبب الإشكال", true)
                ],
                vec![
                    cell("CPS-173", false),
                    cell("فتح التيكت", false),
                    cell(
                        "حساب فائدة القرض البنكي التقليدي ورسوم التمويل المرتبطة به، لو كانت زيادة على القرض مقابل الزمن.",
                        false
                    ),
                ],
            ]
        );
    }

    #[test]
    fn the_text_of_a_table_is_its_rows_with_the_cells_apart() {
        assert_eq!(
            plain_text(&parse_teams_html(&format!(
                "<p>before</p>{COMPOSER_TABLE}<p>after</p>"
            ))),
            "before\nالتيكت | الرابط | سبب الإشكال\nCPS-173 | فتح التيكت | حساب فائدة القرض البنكي التقليدي ورسوم التمويل المرتبطة به، لو كانت زيادة على القرض مقابل الزمن.\nafter"
        );
    }

    #[test]
    fn text_around_a_table_stays_paragraphs() {
        let blocks = parse("<p>before</p><table><tr><td>a</td><td>b</td></tr></table><p>after</p>");
        assert_eq!(blocks.len(), 3, "{blocks:?}");
        assert_eq!(blocks[0], ltr("before"));
        assert_eq!(
            table_cells(&blocks[1]),
            vec![vec![cell("a", false), cell("b", false)]]
        );
        assert_eq!(blocks[2], ltr("after"));
    }

    #[test]
    fn a_teams_table_keeps_paragraphs_bold_and_links_in_its_cells() {
        let html = concat!(
            r#"<table itemprop="copy-paste-table" style="width:100%; border-collapse:collapse"><tbody>"#,
            r#"<tr><td style="border:1px solid #d1d1d1; background-color:#ffffff"><p>one</p><p>two</p></td>"#,
            r#"<td><b>bold</b> <a href="https://x.example/a">link</a></td></tr>"#,
            "</tbody></table>"
        );
        let blocks = parse(html);
        assert_eq!(blocks.len(), 1, "{blocks:?}");
        let Block::Table(t) = &blocks[0] else {
            panic!("{blocks:?}");
        };
        assert_eq!(t.rows.len(), 1);
        assert_eq!(t.rows[0][0].spans, vec![sp("one\ntwo")]);
        assert_eq!(
            t.rows[0][1].spans,
            vec![
                styled("bold", |s| s.bold = true),
                sp(" "),
                Span {
                    link: Some("https://x.example/a".into()),
                    ..sp("link")
                },
            ]
        );
        // The white of the cell is its box, not a colour for its words.
        assert!(
            t.rows[0]
                .iter()
                .flat_map(|c| &c.spans)
                .all(|s| s.style.highlight.is_none() && s.style.color.is_none())
        );
    }

    #[test]
    fn a_mention_and_a_colspan_survive_in_a_cell() {
        let html = r#"<table><tr><td colspan="2"><span itemtype="http://schema.skype.com/Mention" itemid="0">Sara</span> ok</td></tr><tr><td>a</td><td>b</td></tr></table>"#;
        let Block::Table(t) = &parse(html)[0] else {
            panic!("no table");
        };
        assert_eq!(t.rows[0][0].colspan, 2);
        assert_eq!(t.rows[0][0].spans[0].mention.as_deref(), Some("0"));
        assert_eq!(spans_text(&t.rows[0][0].spans), "Sara ok");
    }

    #[test]
    fn an_empty_table_draws_nothing() {
        assert!(
            parse("<table>\n<tbody>\n<tr>\n<td> </td>\n<td>&nbsp;</td>\n</tr>\n</tbody>\n</table>")
                .is_empty()
        );
        assert!(parse("<table></table>").is_empty());
    }

    #[test]
    fn a_table_in_a_cell_becomes_lines_of_that_cell() {
        let blocks = parse(
            "<table><tr><td>a<table><tr><td>b</td><td>c</td></tr></table></td><td>d</td></tr></table>",
        );
        assert_eq!(blocks.len(), 1, "{blocks:?}");
        let rows = table_cells(&blocks[0]);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].len(), 2, "{rows:?}");
        let inner = &rows[0][0].0;
        assert!(
            inner.starts_with("a\n") && inner.contains('b') && inner.contains('c'),
            "{inner:?}"
        );
        assert_eq!(rows[0][1].0, "d");
    }

    #[test]
    fn a_table_in_a_list_item_stays_text_of_the_item() {
        let blocks = parse("<ul><li>x<table><tr><td>a</td><td>b</td></tr></table></li></ul>");
        assert_eq!(blocks.len(), 1, "{blocks:?}");
        assert!(matches!(blocks[0], Block::List { .. }), "{blocks:?}");
        let text = plain_text(&RichText { blocks });
        assert!(text.contains('a') && text.contains('b'), "{text:?}");
    }

    #[test]
    fn a_table_in_a_quote_shows_its_rows_in_the_quote_text() {
        let blocks = parse(
            "<blockquote><table><tr><td>a</td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table></blockquote>",
        );
        let Some(Block::Quote { preview, .. }) = blocks.first() else {
            panic!("{blocks:?}");
        };
        assert_eq!(preview, "a | b\nc | d");
    }

    // ---- unknown / hostile / malformed ----

    #[test]
    fn unknown_tags_keep_text() {
        assert_eq!(
            parse("<p>a <foo>b</foo> <font color=red>c</font></p>"),
            vec![ltr("a b c")]
        );
    }

    #[test]
    fn script_and_style_stripped() {
        assert_eq!(
            parse("<style>p{color:red}</style><p>a<script>alert(1)</script>b</p>"),
            vec![ltr("ab")]
        );
    }

    #[test]
    fn unclosed_tags() {
        assert_eq!(
            parse("<p>one<p>two <b>bold"),
            vec![
                ltr("one"),
                para(
                    Dir::Ltr,
                    vec![sp("two "), styled("bold", |s| s.bold = true)]
                )
            ]
        );
    }

    #[test]
    fn stray_closing_tags_and_garbage() {
        // A stray </p> makes the HTML parser open an empty paragraph.
        assert_eq!(parse("</div></b>text</p><"), vec![ltr("text"), ltr("<")]);
    }

    #[test]
    fn malformed_attributes_do_not_panic() {
        let _ = parse(r#"<a href="unterminated>text</a><img src='x"#);
        let _ = parse("<<<>>><p <b>x");
        let _ = parse("<!-- comment --><!DOCTYPE html><?php ?>x");
    }

    #[test]
    fn comment_ignored() {
        assert_eq!(parse("<!-- hi --><p>x</p>"), vec![ltr("x")]);
    }

    #[test]
    fn deeply_nested_does_not_overflow() {
        let html = format!("{}x{}", "<b>".repeat(5000), "</b>".repeat(5000));
        let _ = parse(&html);
        let html = format!("{}x", "<div>".repeat(5000));
        let _ = parse(&html);
    }

    #[test]
    fn headings_are_bold_paragraphs() {
        assert_eq!(
            parse("<h1>Title</h1><p>x</p>"),
            vec![
                para(Dir::Ltr, vec![styled("Title", |s| s.bold = true)]),
                ltr("x")
            ]
        );
    }

    #[test]
    fn mixed_message() {
        let rt = parse_teams_html(&format!(
            "{REPLY}<p><b>مرحبا</b> team</p><ul><li>x</li></ul>"
        ));
        assert_eq!(
            plain_text(&rt),
            "> the original message text\nmy reply\nمرحبا team\n- x"
        );
    }
    #[test]
    fn adjacent_mentions_keep_the_space_between_them_in_plain_text() {
        for gap in ["&nbsp;", " ", "\n", "\u{a0}", " \n "] {
            let html = format!(
                r#"<p><span itemtype="http://schema.skype.com/Mention" itemid="0">Ana Test</span>{gap}<span itemtype="http://schema.skype.com/Mention" itemid="1">Bo Test</span> hi</p>"#
            );
            assert_eq!(
                plain_text(&parse_teams_html(&html)),
                "Ana Test Bo Test hi",
                "gap {gap:?}"
            );
        }
    }
}
