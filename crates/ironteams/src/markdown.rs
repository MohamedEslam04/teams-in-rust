//! Converts the `render` rich-text model into the Markdown dialect Slint's `StyledText` parses,
//! and pulls out the parts the bubble draws separately (reply quote, images).

use render::{Block, Dir, RichBlock, RichDoc, RichList, RichTable, RichText, Span};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use teams_proto::mentions::MentionKind;

/// A run of a message body: text drawn as `StyledText`, a code block drawn as a box of its own, or
/// pictures placed between the text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Segment {
    /// Markdown for `StyledText`, and whether its lines run right to left.
    Text { md: String, rtl: bool },
    /// The code as written, without the trailing line break.
    Code(String),
    /// Pictures with no text between them (their indexes in `Rendered::images`), drawn as a grid
    /// of their own where they stand, as Teams draws them.
    Images(Vec<usize>),
    /// A table, drawn as one where it stands (`StyledText` has no tables).
    Table(TableSeg),
}

/// A table of a body: its rows, each covering every column, and how wide each column wants to be.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TableSeg {
    pub rows: Vec<Vec<TableCellSeg>>,
    /// Per column, the characters of its longest line (from [`MIN_COLUMN_CHARS`] to
    /// [`MAX_COLUMN_CHARS`]): its share of the table's width, and the width the table asks for.
    pub widths: Vec<u32>,
}

/// One cell of a [`TableSeg`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TableCellSeg {
    /// Markdown for `StyledText`; a header cell's words are bold.
    pub md: String,
    /// The words alone, for a screen reader.
    pub text: String,
    /// Aligned right to left: its first strong character is Arabic or Hebrew (the direction
    /// before the table when it has none).
    pub rtl: bool,
    /// A `<th>`: drawn on the header background.
    pub header: bool,
    /// How many columns it covers (its `colspan`, at most [`MAX_COLSPAN`]).
    pub span: usize,
}

/// A column narrower than this still gets room for a short word.
const MIN_COLUMN_CHARS: u32 = 3;
/// A column of long sentences asks for no more than this: its words wrap in it instead.
const MAX_COLUMN_CHARS: u32 = 40;
/// A `colspan` is trusted up to this many columns.
const MAX_COLSPAN: usize = 30;

/// One block of a body as a channel post lays it out (`Rendered::post`): a heading that stands
/// out, a list item that hangs beside its marker. `StyledText` can do neither.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PostBlock {
    pub kind: PostKind,
    /// Markdown for `StyledText` (empty for code).
    pub md: String,
    pub rtl: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PostKind {
    Text,
    /// A heading, level 1 to 3.
    Heading(u8),
    /// A list item: its marker ("•", "◦", "▪" or "3.") and how deep its list is nested (0: top).
    Item {
        marker: String,
        depth: usize,
    },
    /// A code block, the code as written.
    Code(String),
    /// A table (`md` is empty).
    Table(TableSeg),
}

/// One message a reply quotes, drawn as a card above the text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QuoteCard {
    pub author: String,
    /// Who wrote the quoted message (MRI, `""`: not given), for a quote without a real name.
    pub author_mri: String,
    /// The quoted text; a line break of the original is a `'\n'`.
    pub text: String,
    /// The quoted message (`""`: none), for the jump to it.
    pub id: String,
    /// When the quoted message was sent, epoch ms.
    pub time_ms: Option<i64>,
    pub rtl: bool,
}

/// What a message bubble needs to draw its content.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rendered {
    /// The messages this one quotes, in order (a message can quote several).
    pub quotes: Vec<QuoteCard>,
    /// The whole body as Markdown; a code block is flattened to inline code here.
    pub markdown: String,
    /// The body as text, code blocks and pictures, in order. Empty when it has no code block, no
    /// lines of the other direction and no picture with text after it (then `markdown` is the
    /// whole body, and the pictures are one grid under it).
    pub segments: Vec<Segment>,
    pub plain: String,
    pub rtl: bool,
    /// Every picture of the body, in order. The ones in a `Segment::Images` are drawn there.
    pub images: Vec<(String, Option<u32>, Option<u32>)>,
    /// The body as a channel post lays it out, block by block. Empty when it has no heading and
    /// no list (then the post draws `markdown` or `segments` as a chat bubble does).
    pub post: Vec<PostBlock>,
}

/// The character `StyledText` reads as the place of an argument: in a text without arguments it
/// refuses the whole text.
const SLINT_PLACEHOLDER: char = '\u{e541}';

/// Escapes Markdown control characters in plain text. An `&` is escaped too (`&copy;` typed is
/// not ©), Slint's placeholder character becomes U+FFFD, and bidi controls go.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in render::strip_bidi_controls(text).chars() {
        match c {
            SLINT_PLACEHOLDER => out.push('\u{fffd}'),
            '\\' | '*' | '_' | '`' | '[' | ']' | '(' | ')' | '#' | '<' | '>' | '~' | '|' | '!'
            | '&' => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

fn link_target(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('&', "\\&")
        .replace(SLINT_PLACEHOLDER, "%EE%95%81")
}

/// Links a bubble opens: the web, mail, phone numbers and SIP addresses (`tel:` and `sip:`, which
/// `backend::open_url` copies and opens as a chat), the app's own `kelma-media:` play link
/// (`teams_proto::cards` writes it for a voice message or a video, and playing it only fetches
/// from Teams' media servers) and the `kelma-person:` link of a mention ([`link_mentions`]), which
/// opens the person's profile card. Any other scheme a message carries (`javascript:`, `file:`,
/// the app's `kelma-file:`) stays text.
fn openable(url: &str) -> bool {
    let url = url.trim_start().to_ascii_lowercase();
    [
        "http://",
        "https://",
        "mailto:",
        "tel:",
        "sip:",
        "kelma-media:",
        PERSON_LINK,
    ]
    .iter()
    .any(|scheme| url.starts_with(scheme))
}

/// The scheme of a mention's link: `kelma-person:<mri>` opens the person's profile card
/// (`atoms/message_text.slint`, `backend::open_url`).
pub const PERSON_LINK: &str = "kelma-person:";

/// Who each mention of a message is: its `itemid` and the person's MRI.
pub type MentionPeople = HashMap<String, String>;

/// The people a message mentions, from its stored properties (`props["m"]`,
/// `backend/mentions.rs`). A channel, a tag, everyone or a bot has no profile card: left out.
pub fn mention_people(props: &serde_json::Value) -> MentionPeople {
    let Some(m) = props.get("m") else {
        return MentionPeople::new();
    };
    teams_proto::mentions::parse_mentions(Some(&serde_json::json!({ "mentions": m })))
        .into_iter()
        .filter(|x| x.kind == MentionKind::Person && x.mri.starts_with("8:"))
        .map(|x| (x.item_id.to_string(), x.mri))
        .collect()
}

/// Makes every mention of a person a `kelma-person:<mri>` link, so a click opens their profile
/// card, as in Teams. The `itemid` of a mention is looked up in `people`; an older `<at>` mention
/// carries the MRI itself. A mention already inside a link keeps that link.
pub fn link_mentions(rt: &mut RichText, people: &MentionPeople) {
    for b in &mut rt.blocks {
        match b {
            Block::Paragraph { spans, .. } => link_people(spans, people),
            Block::List { items, .. } => items.iter_mut().for_each(|i| link_people(i, people)),
            Block::Table(t) => link_table(t, people),
            _ => {}
        }
    }
}

/// [`link_mentions`] for the richer model [`upgrade_rich_people`] draws.
fn link_mentions_doc(doc: &mut RichDoc, people: &MentionPeople) {
    fn list(l: &mut RichList, people: &MentionPeople) {
        for item in &mut l.items {
            link_people(&mut item.spans, people);
            item.children.iter_mut().for_each(|c| list(c, people));
        }
    }
    for b in &mut doc.blocks {
        match b {
            RichBlock::Paragraph(spans) | RichBlock::Quote(spans) => link_people(spans, people),
            RichBlock::Heading { spans, .. } => link_people(spans, people),
            RichBlock::List(l) => list(l, people),
            RichBlock::Table(t) => link_table(t, people),
            _ => {}
        }
    }
}

fn link_table(t: &mut RichTable, people: &MentionPeople) {
    for cell in t.rows.iter_mut().flatten() {
        link_people(&mut cell.spans, people);
    }
}

fn link_people(spans: &mut [Span], people: &MentionPeople) {
    for s in spans.iter_mut().filter(|s| s.link.is_none()) {
        let mri = s.mention.as_deref().and_then(|id| {
            people
                .get(id)
                .map(String::as_str)
                .or_else(|| id.starts_with("8:").then_some(id))
        });
        if let Some(mri) = mri {
            s.link = Some(format!("{PERSON_LINK}{mri}"));
        }
    }
}

/// What a message shows after a link whose words are not its address.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LinkNote {
    /// Where the link goes: the host of a web link, the address of a mail or SIP link, the
    /// number of a phone link. Shown muted, in brackets.
    Address(String),
    /// The words look like another address than the real one (`https://bank.com` that goes to
    /// `evil.example`): the real host, shown as a warning.
    LookAlike(String),
}

/// The note after a link with the words `text` that goes to `url`: none when the words are the
/// address (a bare URL, with or without its scheme, `www.` or a last `/`), for a Teams link (it
/// opens in IronTeams) and for the app's own links (a mention, a voice message).
fn link_note(text: &str, url: &str) -> Option<LinkNote> {
    let (text, url) = (text.trim(), url.trim());
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        if crate::teams_link::parse(url).is_some() {
            return None;
        }
        // A ticket id that links to its Linear issue: the words say where it goes.
        if render::is_ticket_link_text(text, url) {
            return None;
        }
        let host = web_host(url)?;
        if bare_address(text) == bare_address(url) {
            return None;
        }
        return match host_in_words(text) {
            Some(shown) if related_hosts(&shown, &host) => None,
            Some(_) => Some(LinkNote::LookAlike(host)),
            None => Some(LinkNote::Address(host)),
        };
    }
    if lower.starts_with("mailto:") {
        let address = url["mailto:".len()..].split('?').next().unwrap_or("");
        if address.is_empty() {
            return None;
        }
        return address_note(text, address);
    }
    if let Some(number) = crate::teams_link::tel_number(url) {
        let digits = |s: &str| -> String { s.chars().filter(char::is_ascii_digit).collect() };
        return (digits(text) != digits(&number)).then_some(LinkNote::Address(number));
    }
    if let Some(address) = crate::teams_link::sip_address(url) {
        return address_note(text, &address);
    }
    None
}

/// The note of a mail or SIP link: none when the words are the address, a warning when they are
/// another address.
fn address_note(text: &str, address: &str) -> Option<LinkNote> {
    let lower = text.to_lowercase();
    let words = ["mailto:", "sip:"]
        .iter()
        .find_map(|p| lower.strip_prefix(*p))
        .unwrap_or(&lower);
    if words.eq_ignore_ascii_case(address) {
        None
    } else if words.contains('@') && !words.chars().any(char::is_whitespace) {
        Some(LinkNote::LookAlike(address.to_owned()))
    } else {
        Some(LinkNote::Address(address.to_owned()))
    }
}

/// The host of a web address, lowercase, without `www.`; an international name in its ASCII
/// form (`xn--`), so a look-alike letter from another alphabet shows.
fn web_host(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    Some(host.strip_prefix("www.").unwrap_or(host).to_owned())
}

/// An address as people write it: lowercase, without the scheme, `www.` or a last `/`.
fn bare_address(s: &str) -> String {
    let lower = s.trim().to_lowercase();
    let rest = ["https://", "http://"]
        .iter()
        .find_map(|p| lower.strip_prefix(*p))
        .unwrap_or(&lower);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    rest.trim_end_matches('/').to_owned()
}

/// The endings of a name that people read as a web address. Endings that are also file
/// extensions (`.md`, `.rs`, `.py`, `.ai`) are left out, so a link named after a file is no
/// look-alike.
const ADDRESS_ENDINGS: [&str; 22] = [
    "com", "net", "org", "gov", "edu", "io", "co", "app", "dev", "info", "biz", "me", "us", "uk",
    "eu", "eg", "sa", "ae", "de", "fr", "ca", "au",
];

/// The host the words of a link name, when they look like a web address: a URL, `www.` or a name
/// with a usual ending (`bank.com`). `None` for words.
fn host_in_words(text: &str) -> Option<String> {
    let t = text.trim().trim_end_matches(['.', ',', ';', ':', '!', '?']);
    if t.is_empty() || t.chars().any(char::is_whitespace) {
        return None;
    }
    let lower = t.to_lowercase();
    let schemed = lower.starts_with("http://") || lower.starts_with("https://");
    let host = web_host(&if schemed {
        lower.clone()
    } else {
        format!("https://{lower}")
    })?;
    let ending = host.rsplit('.').next().unwrap_or("");
    let named = schemed
        || lower.starts_with("www.")
        || (host.contains('.') && ADDRESS_ENDINGS.contains(&ending));
    named.then_some(host)
}

/// The same host, or one inside the other (`contoso.com` and `docs.contoso.com`).
fn related_hosts(a: &str, b: &str) -> bool {
    a == b || a.ends_with(&format!(".{b}")) || b.ends_with(&format!(".{a}"))
}

/// For each span, the note to write after it when it is the last span of a link: a link with
/// bold or coloured parts is several spans with the same address, and its words are all of
/// theirs.
fn link_notes(spans: &[Span]) -> Vec<Option<LinkNote>> {
    fn link_of(s: &Span) -> Option<&str> {
        s.link.as_deref().filter(|u| openable(u))
    }
    let mut notes = vec![None; spans.len()];
    let mut words = String::new();
    for (i, s) in spans.iter().enumerate() {
        let Some(url) = link_of(s) else {
            words.clear();
            continue;
        };
        words.push_str(&s.text);
        let next = spans[i + 1..].iter().find(|n| !n.text.is_empty());
        if next.and_then(link_of) != Some(url) {
            notes[i] = link_note(&words, url);
            words.clear();
        }
    }
    notes
}

/// A note as Markdown, after a space: in brackets, in the note colour (the warning colour for a
/// look-alike) when the theme set one.
fn note_md(note: &LinkNote, tints: Tints) -> String {
    let (words, color) = match note {
        LinkNote::Address(a) => (format!("({a})"), tints.note),
        LinkNote::LookAlike(host) => (format!("(\u{26a0} {host})"), tints.warn),
    };
    let words = escape(&words);
    match color {
        Some(c) => format!(" <font color=\"#{c:06x}\">{words}</font>"),
        None => format!(" {words}"),
    }
}

/// `text` as an inline code span: fenced with one backtick more than its longest run of them,
/// and padded with a space where it starts or ends with a backtick, or with spaces (Markdown takes
/// one space off each side).
fn code_md(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let text = render::strip_bidi_controls(text).replace(SLINT_PLACEHOLDER, "\u{fffd}");
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let fence = "`".repeat(longest + 1);
    let spaced = text.starts_with(' ') && text.ends_with(' ') && !text.trim().is_empty();
    let pad = if text.starts_with('`') || text.ends_with('`') || spaced {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{text}{pad}{fence}")
}

/// Spaces and tabs as no-break spaces: at the start of a line Markdown reads indentation as a
/// code block, which `StyledText` refuses.
fn kept_spaces(text: &str) -> String {
    text.replace('\t', "    ").replace(' ', "\u{a0}")
}

/// Punctuation that may stand at the edge of a bold or italic run.
fn is_edge(c: char) -> bool {
    c.is_whitespace()
        || c.is_ascii_punctuation()
        || matches!(
            c,
            '«' | '»'
                | '،'
                | '؛'
                | '؟'
                | '…'
                | '“'
                | '”'
                | '‘'
                | '’'
                | '„'
                | '¿'
                | '¡'
                | '–'
                | '—'
        )
}

/// `text` as the punctuation at its start, its words, and the punctuation at its end.
fn edges(text: &str) -> (&str, &str, &str) {
    let start = text.find(|c: char| !is_edge(c)).unwrap_or(text.len());
    let end = text.rfind(|c: char| !is_edge(c)).map_or(start, |i| {
        i + text[i..].chars().next().map_or(0, char::len_utf8)
    });
    (&text[..start], &text[start..end], &text[end..])
}

/// `0xrrggbb` of the mention colour (`Theme.mention`), or [`NO_COLOR`] until the look is applied.
static MENTION_COLOR: AtomicU32 = AtomicU32::new(NO_COLOR);
/// `0xrrggbb` of the note after a link (`fg-muted`) and of the warning for a look-alike link.
static NOTE_COLOR: AtomicU32 = AtomicU32::new(NO_COLOR);
static WARN_COLOR: AtomicU32 = AtomicU32::new(NO_COLOR);
const NO_COLOR: u32 = u32::MAX;

/// The colours of the look that a message's Markdown has baked in.
#[derive(Debug, Clone, Copy, Default)]
struct Tints {
    mention: Option<u32>,
    note: Option<u32>,
    warn: Option<u32>,
}

impl Tints {
    fn now() -> Self {
        let get = |a: &AtomicU32| Some(a.load(Ordering::Relaxed)).filter(|c| *c != NO_COLOR);
        Tints {
            mention: get(&MENTION_COLOR),
            note: get(&NOTE_COLOR),
            warn: get(&WARN_COLOR),
        }
    }
}

/// Sets the colours of the note after a link whose words are not its address (the theme's
/// `fg-muted`) and of the warning when the words look like another address.
pub fn set_link_note_colors(note: u32, warn: u32) {
    NOTE_COLOR.store(note & 0xff_ffff, Ordering::Relaxed);
    WARN_COLOR.store(warn & 0xff_ffff, Ordering::Relaxed);
}

/// A number that changes with every colour the Markdown bakes in, for the version of a parsed row
/// (`backend/render.rs`): a new look parses the rows again.
pub fn look_version() -> u64 {
    let get = |a: &AtomicU32| u64::from(a.load(Ordering::Relaxed));
    get(&MENTION_COLOR) ^ get(&NOTE_COLOR).rotate_left(21) ^ get(&WARN_COLOR).rotate_left(42)
}

/// Sets the colour mentions are drawn in (the theme's `mention`). `StyledText` has no
/// background, so a mention is bold text in this colour.
pub fn set_mention_color(rgb: u32) {
    MENTION_COLOR.store(rgb & 0xff_ffff, Ordering::Relaxed);
}

fn spans_md(spans: &[Span]) -> String {
    spans_md_with(spans, Tints::now())
}

/// `spans` as Markdown, mentions in the `mention` colour (`0xrrggbb`) when there is one.
#[cfg(test)]
fn spans_md_in(spans: &[Span], mention: Option<u32>) -> String {
    spans_md_with(
        spans,
        Tints {
            mention,
            ..Tints::default()
        },
    )
}

/// `spans` as Markdown in the colours `tints`. A link whose words are not its address is
/// followed by where it goes ([`link_note`]).
fn spans_md_with(spans: &[Span], tints: Tints) -> String {
    let mention = tints.mention;
    let notes = link_notes(spans);
    let mut out = String::new();
    for (k, s) in spans.iter().enumerate() {
        if s.text.is_empty() {
            continue;
        }
        // Keep line breaks as hard breaks; style each line separately so markers never span lines.
        let lines: Vec<&str> = s.text.split('\n').collect();
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                out.push_str("\\\n");
            }
            // At the start of a line Markdown would read indentation as a code block, and `- `,
            // `+`, `2.`, `---` or `===` as a list, a rule or a heading: `StyledText` refuses the
            // last two and the bubble showed the whole message raw. They stay text.
            let line_start = out.is_empty() || out.ends_with('\n');
            if line.trim().is_empty() {
                out.push_str(&if line_start {
                    kept_spaces(line)
                } else {
                    (*line).to_owned()
                });
                continue;
            }
            let lead = line.len() - line.trim_start().len();
            let trail = line.len() - line.trim_end().len();
            let core = line.trim();
            let emphasis = !s.style.code
                && (s.mention.is_some() || s.style.bold || s.style.italic || s.style.strike);
            // Bold and italic close only after a word or before a space: punctuation at their
            // edges goes outside them (`**ملاحظة:**النص` showed its stars).
            let (head, word, tail) = if emphasis {
                edges(core)
            } else {
                ("", core, "")
            };
            let mut t = if s.style.code {
                code_md(core)
            } else {
                escape(word)
            };
            if !word.is_empty() {
                if s.mention.is_some() || s.style.bold {
                    t = format!("**{t}**");
                }
                if s.style.italic {
                    t = format!("*{t}*");
                }
                if s.style.strike {
                    t = format!("~~{t}~~");
                }
            }
            if emphasis {
                t = format!("{}{t}{}", escape(head), escape(tail));
            }
            if s.style.underline {
                t = format!("<u>{t}</u>");
            }
            // A highlight has no background in `StyledText`: it shows as a text color instead.
            // A mention without a color of its own takes the theme's mention color.
            let tint = s
                .style
                .color
                .clone()
                .or_else(|| s.style.highlight.clone())
                .or_else(|| {
                    mention
                        .filter(|_| s.mention.is_some())
                        .map(|c| format!("#{c:06x}"))
                });
            if let Some(c) = tint {
                t = format!("<font color=\"{c}\">{t}</font>");
            }
            if let Some(url) = s.link.as_deref().filter(|u| openable(u)) {
                t = format!("[{t}]({})", link_target(url));
            }
            if line_start {
                out.push_str(&kept_spaces(&line[..lead]));
                t = literal_start(t);
            } else {
                out.push_str(&line[..lead]);
            }
            out.push_str(&t);
            out.push_str(&line[line.len() - trail..]);
        }
        if let Some(note) = &notes[k] {
            let md = note_md(note, tints);
            out.push_str(if out.ends_with(' ') { &md[1..] } else { &md });
        }
    }
    out
}

fn spans_plain(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

/// The Markdown of a blank line between paragraphs. `StyledText` ends a paragraph with its line and
/// adds no gap, so a typed blank line is a paragraph of its own: one no-break space, which draws as
/// an empty line. It is an entity, not the character, so it is not "empty" to the `trim` checks that
/// leave out empty pieces.
const BLANK_LINE: &str = "&nbsp;";

/// One block of a body: its Markdown, and for a code block also its code.
struct Piece {
    md: String,
    code: Option<String>,
    /// The text runs right to left (its first strong character is Arabic or Hebrew).
    rtl: bool,
    /// How a post lays the piece out when that is not as one block of text (or code): a heading,
    /// or the items of a list.
    post: Vec<PostBlock>,
    /// A picture (its index in `Rendered::images`): the piece has no text of its own.
    image: Option<usize>,
    /// A table, drawn as one; `md` is its rows as lines of text for the one-run `markdown`.
    table: Option<TableSeg>,
}

impl Piece {
    fn text(md: String) -> Self {
        Piece {
            md,
            code: None,
            rtl: false,
            post: Vec::new(),
            image: None,
            table: None,
        }
    }

    fn image(index: usize) -> Self {
        Piece {
            image: Some(index),
            ..Piece::text(String::new())
        }
    }

    fn rtl(mut self, dir: Dir) -> Self {
        self.rtl = dir == Dir::Rtl;
        self
    }

    fn post(mut self, blocks: Vec<PostBlock>) -> Self {
        self.post = blocks;
        self
    }

    /// The piece as post blocks: its own `post`, or one block of text or code.
    fn post_blocks(&self) -> Vec<PostBlock> {
        if !self.post.is_empty() {
            return self.post.clone();
        }
        if let Some(table) = &self.table {
            return vec![PostBlock {
                kind: PostKind::Table(table.clone()),
                md: String::new(),
                rtl: self.rtl,
            }];
        }
        match &self.code {
            Some(code) => vec![PostBlock {
                kind: PostKind::Code(code.clone()),
                md: String::new(),
                rtl: false,
            }],
            None if self.md.trim().is_empty() => vec![],
            None => vec![PostBlock {
                kind: PostKind::Text,
                md: self.md.clone(),
                rtl: self.rtl,
            }],
        }
    }

    /// A code block. `StyledText` has no blocks, so its Markdown is one inline-code run per line
    /// (what [`Rendered::markdown`] keeps); the bubble draws `code` in a box instead.
    fn code(text: &str) -> Self {
        let md = text.lines().map(code_md).collect::<Vec<_>>().join("\\\n");
        let code = text.trim_end_matches(['\n', '\r']);
        Piece {
            md,
            code: (!code.trim().is_empty()).then(|| code.to_string()),
            rtl: false,
            post: Vec::new(),
            image: None,
            table: None,
        }
    }

    /// A table: drawn as one in `segments` and in a post, its rows as lines of text (cells apart)
    /// in `markdown`. `None` when it has no words. A cell without a strong character is aligned
    /// by `dir`.
    fn table(table: &RichTable, dir: Dir) -> Option<Self> {
        let seg = table_seg(table, dir)?;
        let md = seg
            .rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|c| c.md.replace("\\\n", " "))
                    .collect::<Vec<_>>()
                    .join(" \\| ")
            })
            .collect::<Vec<_>>()
            .join("\\\n");
        let rtl = seg.rows.iter().flatten().find(|c| !c.text.is_empty())?.rtl;
        Some(Piece {
            table: Some(seg),
            rtl,
            ..Piece::text(md)
        })
    }
}

/// Splits a paragraph into runs of lines that share a direction (each line has its own, from its
/// first strong character; a line without one follows the line before it, `*dir` at the start).
/// `*dir` is left at the direction of the last line. A paragraph whose lines agree stays whole.
fn direction_runs(spans: &[Span], dir: &mut Dir) -> Vec<(Vec<Span>, Dir)> {
    let dirs = render::line_directions(&spans_plain(spans), *dir);
    *dir = dirs.last().copied().unwrap_or(*dir);
    if dirs.windows(2).all(|w| w[0] == w[1]) {
        return vec![(spans.to_vec(), dirs[0])];
    }
    let mut lines: Vec<Vec<Span>> = vec![Vec::new()];
    for span in spans {
        for (i, part) in span.text.split('\n').enumerate() {
            if i > 0 {
                lines.push(Vec::new());
            }
            if let Some(line) = lines.last_mut() {
                line.push(Span {
                    text: part.to_string(),
                    ..span.clone()
                });
            }
        }
    }
    let mut runs: Vec<(Vec<Span>, Dir)> = Vec::new();
    for (line, line_dir) in lines.into_iter().zip(dirs) {
        match runs.last_mut() {
            Some((run, run_dir)) if *run_dir == line_dir => {
                run.push(Span {
                    text: "\n".into(),
                    style: Default::default(),
                    link: None,
                    mention: None,
                });
                run.extend(line);
            }
            _ => runs.push((line, line_dir)),
        }
    }
    runs
}

/// Sets `r.markdown`, `r.segments` and `r.rtl` from the blocks of a body. A body that has code
/// blocks, lines of both directions or a picture with text after it is cut into segments, each
/// text segment aligned by its own direction; any other body is one run of text aligned by
/// `r.rtl`, its pictures one grid under it.
fn set_body(r: &mut Rendered, pieces: Vec<Piece>) {
    r.post = if pieces.iter().any(|p| !p.post.is_empty()) {
        pieces.iter().flat_map(Piece::post_blocks).collect()
    } else {
        Vec::new()
    };
    r.markdown = pieces
        .iter()
        .map(|p| p.md.as_str())
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    r.segments = Vec::new();
    let mut texts = pieces
        .iter()
        .filter(|p| p.code.is_none() && p.table.is_none() && !p.md.trim().is_empty());
    r.rtl = texts.clone().next().is_some_and(|p| p.rtl);
    let mixed = texts.any(|p| p.rtl != r.rtl);
    // A picture placed between lines of text (the composer's image lines, a picture pasted in
    // Teams) stays there: drawn under all the text, it lost its place. Pictures that only end the
    // body keep the one grid under the text. A post laid out block by block (`r.post`) draws its
    // blocks without pictures, so there they stay under the text too.
    let placed = r.post.is_empty()
        && pieces
            .iter()
            .skip_while(|p| p.image.is_none())
            .any(|p| p.code.is_some() || !p.md.trim().is_empty());
    if !mixed && !placed && pieces.iter().all(|p| p.code.is_none() && p.table.is_none()) {
        return;
    }
    let mut text: Vec<&str> = Vec::new();
    let mut text_rtl = false;
    for p in &pieces {
        if let Some(index) = p.image {
            if placed && index < r.images.len() {
                flush_text(&mut text, text_rtl, &mut r.segments);
                match r.segments.last_mut() {
                    Some(Segment::Images(run)) => run.push(index),
                    _ => r.segments.push(Segment::Images(vec![index])),
                }
            }
            continue;
        }
        if let Some(table) = &p.table {
            flush_text(&mut text, text_rtl, &mut r.segments);
            r.segments.push(Segment::Table(table.clone()));
            continue;
        }
        match &p.code {
            Some(code) => {
                flush_text(&mut text, text_rtl, &mut r.segments);
                r.segments.push(Segment::Code(code.clone()));
            }
            None if !p.md.trim().is_empty() => {
                if p.rtl != text_rtl {
                    flush_text(&mut text, text_rtl, &mut r.segments);
                }
                text_rtl = p.rtl;
                text.push(&p.md);
            }
            None => {}
        }
    }
    flush_text(&mut text, text_rtl, &mut r.segments);
}

/// Closes the run of text blocks collected so far as one segment.
fn flush_text(text: &mut Vec<&str>, rtl: bool, out: &mut Vec<Segment>) {
    if !text.is_empty() {
        out.push(Segment::Text {
            md: text.join("\n\n"),
            rtl,
        });
        text.clear();
    }
}

/// Converts a parsed message into bubble parts.
pub fn render_blocks(rt: &RichText) -> Rendered {
    let mut r = Rendered::default();
    let mut md: Vec<Piece> = vec![];
    let mut plain: Vec<String> = vec![];
    let mut dir = Dir::Ltr;
    for b in &rt.blocks {
        match b {
            // A Teams reply quote and each message of a forward is a card wherever it stands; a
            // plain blockquote only when it opens the message (a picture before it does not count).
            Block::Quote {
                message_id,
                author_mri,
                author,
                time_ms,
                forwarded,
                preview,
                dir,
                ..
            } if message_id.is_some()
                || author.is_some()
                || *forwarded
                || (r.quotes.is_empty() && md.iter().all(|p| p.image.is_some())) =>
            {
                r.quotes.push(QuoteCard {
                    author: author.clone().unwrap_or_default(),
                    author_mri: author_mri.clone().unwrap_or_default(),
                    text: preview.clone(),
                    id: message_id.clone().unwrap_or_default(),
                    time_ms: *time_ms,
                    rtl: *dir == Dir::Rtl,
                });
            }
            Block::Quote { preview, .. } => {
                dir = render::text_direction(preview).unwrap_or(dir);
                md.push(Piece::text(quote_md(&escape(preview))).rtl(dir));
                plain.push(preview.clone());
            }
            // The composer's blank line; the parser keeps one only between paragraphs.
            Block::Paragraph { spans, .. } if spans.is_empty() => {
                md.push(Piece::text(BLANK_LINE.into()).rtl(dir));
                plain.push(String::new());
            }
            Block::Paragraph { spans, .. } => {
                for (run, run_dir) in direction_runs(spans, &mut dir) {
                    md.push(Piece::text(spans_md(&run)).rtl(run_dir));
                }
                plain.push(spans_plain(spans));
            }
            Block::List { ordered, items } => {
                let mut lines = vec![];
                let mut post = vec![];
                // A list is one run of text: it takes the direction of its first item. In a post
                // each item takes its own.
                let list_dir = items
                    .first()
                    .and_then(|it| render::text_direction(&spans_plain(it)))
                    .unwrap_or(dir);
                for (i, it) in items.iter().enumerate() {
                    let bullet = if *ordered {
                        format!("{}.", i + 1)
                    } else {
                        "-".to_string()
                    };
                    lines.push(format!("{bullet} {}", spans_md(it)));
                    // Copied, an item keeps its bullet or number, as the bubble shows it.
                    let marker = if *ordered { bullet.as_str() } else { "•" };
                    plain.push(format!("{marker} {}", spans_plain(it)));
                    post.push(item_block(
                        it,
                        if *ordered { bullet } else { "•".into() },
                        0,
                        list_dir,
                    ));
                }
                dir = list_dir;
                md.push(Piece::text(lines.join("\n")).rtl(dir).post(post));
            }
            Block::Code { text } => {
                md.push(Piece::code(text));
                plain.push(text.clone());
            }
            Block::Image { url, width, height } => {
                md.push(Piece::image(r.images.len()));
                r.images.push((url.clone(), *width, *height));
            }
            Block::Table(t) => {
                md.extend(Piece::table(t, dir));
                plain.push(t.plain());
            }
        }
    }
    set_body(&mut r, md);
    r.plain = plain.join("\n").trim().to_string();
    r
}

/// True when `doc` has something the plain model of [`render_blocks`] cannot show: headings,
/// tables, rules, colors, highlights, underline, a code language, a nested list or a numbered
/// list that does not start at one.
fn needs_rich(doc: &RichDoc) -> bool {
    let styled = |spans: &[Span]| {
        spans
            .iter()
            .any(|s| s.style.color.is_some() || s.style.highlight.is_some() || s.style.underline)
    };
    let list_styled = |l: &RichList| -> bool {
        fn walk(l: &RichList, styled: &dyn Fn(&[Span]) -> bool) -> bool {
            l.items
                .iter()
                .any(|i| styled(&i.spans) || i.children.iter().any(|c| walk(c, styled)))
        }
        walk(l, &styled)
    };
    doc.blocks.iter().any(|b| match b {
        RichBlock::Heading { .. } | RichBlock::Table(_) | RichBlock::Rule => true,
        RichBlock::Paragraph(spans) | RichBlock::Quote(spans) => styled(spans),
        RichBlock::List(l) => {
            list_styled(l)
                || l.start.is_some_and(|n| n != 1)
                || l.items.iter().any(|i| !i.children.is_empty())
        }
        RichBlock::Code { .. } | RichBlock::Image { .. } => false,
    })
}

/// The lines of `list` (nested lists `indent` spaces in) and its items as post blocks.
fn list_md(
    list: &RichList,
    depth: usize,
    indent: usize,
    dir: Dir,
    out: &mut Vec<String>,
    post: &mut Vec<PostBlock>,
) {
    for (i, item) in list.items.iter().enumerate() {
        let number = format!("{}.", list.start.unwrap_or(1) as usize + i);
        let bullet = if list.ordered {
            number.clone()
        } else {
            "-".to_string()
        };
        out.push(format!(
            "{}{bullet} {}",
            " ".repeat(indent),
            spans_md(&item.spans)
        ));
        // Markdown's bullets for each depth, as `StyledText` draws them.
        let marker = if list.ordered {
            number
        } else {
            ["•", "◦", "▪"][depth % 3].to_string()
        };
        post.push(item_block(&item.spans, marker, depth, dir));
        // A nested list starts where its item's text does (three spaces in under "1."): two
        // spaces under a number made Markdown read it as a list of its own, not nested.
        for child in &item.children {
            list_md(child, depth + 1, indent + bullet.len() + 1, dir, out, post);
        }
    }
}

/// A list item as a post block: aligned by its own direction (`dir` when it has no strong
/// character), its text never read as the start of another list.
fn item_block(spans: &[Span], marker: String, depth: usize, dir: Dir) -> PostBlock {
    let dir = render::text_direction(&spans_plain(spans)).unwrap_or(dir);
    PostBlock {
        kind: PostKind::Item { marker, depth },
        md: literal_start(spans_md(spans)),
        rtl: dir == Dir::Rtl,
    }
}

/// `md` with what would start a block at the start of a line escaped: a list marker ("- ",
/// "+ ", "2. ", "3) "), a rule or a heading underline ("---", "- - -", "==="). A line drawn on its
/// own, or after a line break, keeps it as text.
fn literal_start(md: String) -> String {
    if md.starts_with(['-', '+', '=']) {
        return format!("\\{md}");
    }
    let digits = md.len() - md.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits > 0 && matches!(md[digits..].chars().next(), Some('.' | ')')) {
        return format!("{}\\{}", &md[..digits], &md[digits..]);
    }
    md
}

/// `md` (a quote's text as Markdown, a line break as `'\n'`) with a bar before each line, the way
/// a quote is set off in a run of text. `StyledText` has no block quotes: handed a `> ` line it
/// refuses the whole text, and the bubble showed the raw Markdown of the message.
fn quote_md(md: &str) -> String {
    md.split('\n')
        .map(|l| format!("▎ {}", l.trim()))
        .collect::<Vec<_>>()
        .join("\\\n")
}

/// The characters of the longest line of `text`.
fn longest_line(text: &str) -> u32 {
    text.split('\n')
        .map(|l| l.trim().chars().count() as u32)
        .max()
        .unwrap_or(0)
}

/// A table as the bubble draws it: every row covering every column (a short row is filled with
/// empty cells, a row with no words left out), each cell aligned by its own direction, and each
/// column as wide as its longest line asks. `None` when no cell has words.
fn table_seg(table: &RichTable, dir: Dir) -> Option<TableSeg> {
    let span_of = |c: &render::TableCell| (c.colspan as usize).clamp(1, MAX_COLSPAN);
    let cols = table
        .rows
        .iter()
        .map(|r| r.iter().map(span_of).sum::<usize>())
        .max()
        .unwrap_or(0);
    let mut widths = vec![MIN_COLUMN_CHARS; cols];
    let mut rows = Vec::new();
    for row in &table.rows {
        let mut cells = Vec::new();
        let mut col = 0;
        for c in row {
            let span = span_of(c);
            let text = spans_plain(&c.spans).trim().to_string();
            // A cell over several columns asks each of them for its share of its width.
            let want = (longest_line(&text) / span as u32).min(MAX_COLUMN_CHARS);
            for w in &mut widths[col..col + span] {
                *w = (*w).max(want);
            }
            col += span;
            let spans: Vec<Span> = c
                .spans
                .iter()
                .map(|s| {
                    let mut s = s.clone();
                    s.style.bold |= c.header;
                    s
                })
                .collect();
            cells.push(TableCellSeg {
                md: literal_start(spans_md(&spans)),
                rtl: render::text_direction(&text).unwrap_or(dir) == Dir::Rtl,
                text: text.split_whitespace().collect::<Vec<_>>().join(" "),
                header: c.header,
                span,
            });
        }
        if cells.iter().all(|c| c.text.is_empty()) {
            continue;
        }
        cells.extend((col..cols).map(|_| TableCellSeg {
            md: String::new(),
            text: String::new(),
            rtl: dir == Dir::Rtl,
            header: false,
            span: 1,
        }));
        rows.push(cells);
    }
    (!rows.is_empty()).then_some(TableSeg { rows, widths })
}

/// Replaces the markdown of a message that has headings, tables, colors or underline with one
/// built from the richer [`RichDoc`] (a heading becomes a bold line, a table a segment of its own,
/// a color a `<font>` span). `r.markdown` is left alone for a plain message.
#[cfg(test)]
pub fn upgrade_rich(r: &mut Rendered, html: &str) {
    upgrade_rich_people(
        r,
        html,
        &MentionPeople::new(),
        &render::TicketMap::default(),
    );
}

/// [`upgrade_rich`], with the mentions of `people` as links to their profile card
/// ([`link_mentions`]) and the ticket ids `tickets` knows as links to their Linear issue.
pub fn upgrade_rich_people(
    r: &mut Rendered,
    html: &str,
    people: &MentionPeople,
    tickets: &render::TicketMap,
) {
    upgrade(r, html, true, people, tickets);
}

/// [`upgrade_rich`]; `linkify` false leaves a bare address as text, as Teams draws it (the
/// composer's preview shows only the links the message really has).
pub fn upgrade_rich_as(r: &mut Rendered, html: &str, linkify: bool) {
    upgrade(
        r,
        html,
        linkify,
        &MentionPeople::new(),
        &render::TicketMap::default(),
    );
}

fn upgrade(
    r: &mut Rendered,
    html: &str,
    linkify: bool,
    people: &MentionPeople,
    tickets: &render::TicketMap,
) {
    let mut doc = render::parse_rich_html(html);
    if !needs_rich(&doc) {
        return;
    }
    link_mentions_doc(&mut doc, people);
    if linkify {
        render::linkify_doc(&mut doc);
    }
    render::linkify_tickets_doc(&mut doc, tickets);
    let mut md: Vec<Piece> = Vec::new();
    // The reply quotes are drawn as cards: leave out as many quote blocks as there are cards.
    let mut cards = r.quotes.len();
    let mut dir = Dir::Ltr;
    // The pictures are the ones the plain parse found (`r.images`), in the same order.
    let mut next_image = 0;
    for (i, b) in doc.blocks.iter().enumerate() {
        match b {
            RichBlock::Quote(_) if cards > 0 => cards -= 1,
            // A blank line counts only after a paragraph, as in the plain parse: not before the
            // text, nor after a quote drawn as a card.
            RichBlock::Paragraph(spans) if spans.is_empty() => {
                if i > 0 && matches!(doc.blocks[i - 1], RichBlock::Paragraph(_)) {
                    md.push(Piece::text(BLANK_LINE.into()).rtl(dir));
                }
            }
            RichBlock::Paragraph(spans) => {
                for (run, run_dir) in direction_runs(spans, &mut dir) {
                    md.push(Piece::text(spans_md(&run)).rtl(run_dir));
                }
            }
            RichBlock::Heading { level, spans } => {
                dir = render::text_direction(&spans_plain(spans)).unwrap_or(dir);
                let bold: Vec<Span> = spans
                    .iter()
                    .map(|s| {
                        let mut s = s.clone();
                        s.style.bold = true;
                        s
                    })
                    .collect();
                let text = spans_md(&bold);
                let heading = PostBlock {
                    kind: PostKind::Heading(*level),
                    md: text.clone(),
                    rtl: dir == Dir::Rtl,
                };
                md.push(Piece::text(text).rtl(dir).post(vec![heading]));
            }
            RichBlock::Quote(spans) => {
                dir = render::text_direction(&spans_plain(spans)).unwrap_or(dir);
                // `spans_md` writes a line break as a hard break: one barred line for each.
                md.push(Piece::text(quote_md(&spans_md(spans).replace("\\\n", "\n"))).rtl(dir));
            }
            RichBlock::List(l) => {
                if let Some(first) = l.items.first() {
                    dir = render::text_direction(&spans_plain(&first.spans)).unwrap_or(dir);
                }
                let (mut lines, mut post) = (Vec::new(), Vec::new());
                list_md(l, 0, 0, dir, &mut lines, &mut post);
                md.push(Piece::text(lines.join("\n")).rtl(dir).post(post));
            }
            RichBlock::Code { text, .. } => md.push(Piece::code(text)),
            RichBlock::Table(t) => md.extend(Piece::table(t, dir)),
            RichBlock::Rule => md.push(Piece::text("──────────".into()).rtl(dir)),
            RichBlock::Image { url, .. } => {
                if let Some(at) = r.images[next_image..].iter().position(|(u, ..)| u == url) {
                    md.push(Piece::image(next_image + at));
                    next_image += at + 1;
                }
            }
        }
    }
    // A blank line at the end of a message adds space under it, not a line.
    while md.last().is_some_and(|p| p.md == BLANK_LINE) {
        md.pop();
    }
    set_body(r, md);
}

/// Emoji for a Teams reaction key: an id of Teams' emoticon catalog, with or without its skin
/// tone (`like`, `cwl`, `muscle-tone1`), or a codepoint key (`1f525_fire`). An unknown key shows
/// its words without the tone suffix, never `-tone1`.
pub fn reaction_emoji(key: &str) -> String {
    if let Some(glyph) = emoji::teams::glyph_of_key(key) {
        return glyph;
    }
    let (base, tone) = emoji::teams::split_tone(key);
    codepoint_key(base)
        .or_else(|| named_reaction(base))
        .map(|g| emoji::teams::apply_tone(&g, tone))
        .unwrap_or_else(|| base.to_string())
}

/// The emoji spelled by a codepoint key: `1f525_fire`, `2764-fe0f_heart`,
/// `1f468_200d_1f9b0_redhair` (every `_` or `-` part before the name is a hex codepoint).
fn codepoint_key(key: &str) -> Option<String> {
    let parts: Vec<&str> = key.split('_').collect();
    // A bare codepoint needs five digits, so a word like `face` or `cafe` is not read as hex.
    let (hex, min) = match parts.len() {
        1 => (&parts[..], 5),
        n => (&parts[..n - 1], 4),
    };
    if hex.first()?.split('-').next()?.len() < min {
        return None;
    }
    let glyph: Option<String> = hex
        .iter()
        .flat_map(|p| p.split('-'))
        .map(|h| u32::from_str_radix(h, 16).ok().and_then(char::from_u32))
        .collect();
    glyph.filter(|g| !g.is_empty())
}

/// A key the Teams catalog lacks: the emoji with that short name ("thumbs_up"), then the emoji
/// whose name starts with it once spaces are dropped (`loudlycrying` is "loudly crying face").
fn named_reaction(key: &str) -> Option<String> {
    let key = key.to_lowercase();
    if let Some(e) = emoji::by_shortcode(&key) {
        return Some(e.ch.to_string());
    }
    if key.len() < 4 {
        return None;
    }
    let squash = |n: &str| -> String { n.chars().filter(|c| c.is_alphanumeric()).collect() };
    let all = emoji::all();
    all.iter()
        .find(|e| squash(e.name) == key || squash(e.name) == format!("{key}face"))
        .or_else(|| all.iter().find(|e| squash(e.name).starts_with(&key)))
        .map(|e| e.ch.to_string())
}

/// A theme sent as a share line (`ironteams-theme:1:<name>:<8 colours>`), drawn as a chip under
/// the message: the name, the nav, content and accent colours, and the line for "Preview".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeChip {
    pub name: String,
    pub nav: appearance::Rgb,
    pub content: appearance::Rgb,
    pub accent: appearance::Rgb,
    pub line: String,
}

/// The chip for a message whose whole text (formatting removed, trimmed) is a well-formed share
/// line. `None` for anything else, with no error: a longer text is not parsed at all, and a line
/// inside a sentence is just text.
pub fn theme_chip(plain: &str) -> Option<ThemeChip> {
    use appearance::share::{MAX_BYTES, MAX_LEN};
    let line = plain.trim();
    if line.len() > MAX_BYTES || line.chars().count() > MAX_LEN {
        return None;
    }
    let (name, base) = appearance::share::parse(line).ok()?;
    Some(ThemeChip {
        name,
        nav: base.0[0],
        content: base.0[3],
        accent: base.0[5],
        line: line.to_string(),
    })
}

/// A look sent as a share line (`ironteams-style:1:<name>:<key=value;…>`), drawn as a chip under
/// the message: the name, and the line for "Preview".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleChip {
    pub name: String,
    pub line: String,
}

/// The chip for a message whose whole text (formatting removed, trimmed) is a well-formed look
/// line, with the same rules as [`theme_chip`].
pub fn style_chip(plain: &str) -> Option<StyleChip> {
    use appearance::share::{STYLE_MAX_BYTES, STYLE_MAX_LEN};
    let line = plain.trim();
    if line.len() > STYLE_MAX_BYTES || line.chars().count() > STYLE_MAX_LEN {
        return None;
    }
    let parsed = appearance::share::parse_style(line).ok()?;
    Some(StyleChip {
        name: parsed.name,
        line: line.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const THEME_LINE: &str = "ironteams-theme:1:Night shift:#1d2b45,#e6ecf5,#2f4a75,#ffffff,#1c2430,#2f6fd6,#1f57b8,#d93f3f";

    #[test]
    fn a_share_line_gives_a_chip() {
        let chip = theme_chip(&format!("  {THEME_LINE}\n")).expect("a chip");
        assert_eq!(chip.name, "Night shift");
        assert_eq!(chip.nav, appearance::Rgb::new(0x1d, 0x2b, 0x45));
        assert_eq!(chip.content, appearance::Rgb::new(0xff, 0xff, 0xff));
        assert_eq!(chip.accent, appearance::Rgb::new(0x2f, 0x6f, 0xd6));
        assert_eq!(chip.line, THEME_LINE);
    }

    #[test]
    fn a_line_inside_a_sentence_a_bad_line_and_a_long_message_give_no_chip() {
        assert_eq!(theme_chip(&format!("try this: {THEME_LINE}")), None);
        assert_eq!(theme_chip("ironteams-theme:1:Night shift:#1d2b45"), None);
        assert_eq!(
            theme_chip(&format!("{THEME_LINE} {}", "x".repeat(5_000))),
            None
        );
        assert_eq!(theme_chip("hello"), None);
    }

    const STYLE_LINE: &str =
        "ironteams-style:1:My calm:sh=3;sp=2;ed=lines;mo=0;nz=1;hd=slim;ms=flat;th=moss";

    #[test]
    fn a_look_line_gives_a_look_chip_and_no_theme_chip() {
        let chip = style_chip(&format!("  {STYLE_LINE}\n")).expect("a chip");
        assert_eq!(chip.name, "My calm");
        assert_eq!(chip.line, STYLE_LINE);
        assert_eq!(theme_chip(STYLE_LINE), None);
        assert_eq!(style_chip(THEME_LINE), None);
        // Unknown keys still give a chip: the preview lists them.
        assert!(style_chip("ironteams-style:1:Later:sh=1;zz=9").is_some());
    }

    #[test]
    fn a_look_line_inside_a_sentence_a_damaged_line_and_a_long_message_give_no_chip() {
        assert_eq!(style_chip(&format!("try this: {STYLE_LINE}")), None);
        assert_eq!(style_chip("ironteams-style:1:My calm:sh"), None);
        assert_eq!(style_chip("ironteams-style:2:My calm:sh=1"), None);
        assert_eq!(
            style_chip(&format!("{STYLE_LINE};{}", "x=1;".repeat(100))),
            None,
            "over the cap"
        );
        assert_eq!(style_chip("hello"), None);
    }

    fn r(html: &str) -> Rendered {
        render_blocks(&render::parse_teams_html(html))
    }

    #[test]
    fn a_plain_text_url_becomes_a_markdown_link() {
        let mut rich = render::parse_teams_html("<p>see https://a.example/x, ok</p>");
        render::linkify(&mut rich);
        let x = render_blocks(&rich);
        assert_eq!(
            x.markdown,
            "see [https://a.example/x](https://a.example/x), ok"
        );
        assert_eq!(x.plain, "see https://a.example/x, ok");
    }

    #[test]
    fn a_plain_text_url_in_a_rich_message_becomes_a_markdown_link() {
        let html = "<h1>Notes</h1><p>https://a.example/x</p>";
        let mut x = render_blocks(&render::parse_teams_html(html));
        upgrade_rich(&mut x, html);
        assert!(
            x.markdown
                .contains("[https://a.example/x](https://a.example/x)"),
            "{}",
            x.markdown
        );
    }

    #[test]
    fn named_teams_reactions_become_emoji() {
        assert_eq!(reaction_emoji("loudlycrying"), "😭");
        assert_eq!(reaction_emoji("cwl"), "😂");
        assert_eq!(reaction_emoji("yes"), "👍");
        assert_eq!(reaction_emoji("pensive"), "😔");
        assert_eq!(reaction_emoji("1f525_fire"), "🔥");
        // Unknown names stay as they are.
        assert_eq!(reaction_emoji("zzqq"), "zzqq");
    }

    #[test]
    fn teams_emoticon_ids_decode_with_their_skin_tone() {
        assert_eq!(reaction_emoji("muscle"), "💪");
        assert_eq!(reaction_emoji("muscle-tone1"), "💪🏻");
        assert_eq!(reaction_emoji("yes-tone5"), "👍🏿");
        assert_eq!(
            reaction_emoji("manfacepalming-tone2"),
            "\u{1F926}\u{1F3FC}\u{200D}\u{2642}\u{FE0F}"
        );
        // Teams' ids, not look-alike names: `hug` is the teddy bear, `punch` the boxing glove.
        assert_eq!(reaction_emoji("hug"), "🧸");
        assert_eq!(reaction_emoji("punch"), "🥊");
        // A Teams-only animation shows a stand-in emoji.
        assert_eq!(reaction_emoji("oreo"), "🍪");
    }

    #[test]
    fn codepoint_keys_decode_every_codepoint_and_a_tone() {
        assert_eq!(reaction_emoji("1f468_200d_1f9b0_zzredhair"), "👨‍🦰");
        assert_eq!(reaction_emoji("1f44b_zzwave-tone3"), "👋🏽");
        // A tone suffix on an unknown key is dropped, never shown raw.
        assert_eq!(reaction_emoji("zzqq-tone1"), "zzqq");
        // A word that happens to be hex is not a codepoint.
        assert_eq!(reaction_emoji("cafe"), "cafe");
    }

    #[test]
    fn styles_become_markdown() {
        let x = r("<p>Hello <b>bold</b> and <i>it</i> <a href=\"https://x.com/a b\">link</a></p>");
        // The link's words are not its address: its host follows, in the note colour of the look,
        // which is process-wide (other tests may set it).
        assert!(
            x.markdown
                .starts_with("Hello **bold** and *it* [link](https://x.com/a%20b) "),
            "{}",
            x.markdown
        );
        assert!(x.markdown.ends_with("\\(x.com\\)") || x.markdown.ends_with("\\(x.com\\)</font>"));
        assert_eq!(x.plain, "Hello bold and it link");
        assert!(!x.rtl);
    }

    #[test]
    fn escapes_markdown_chars() {
        let x = r("<p>a*b_c [x](y) # not a heading</p>");
        assert_eq!(x.markdown, "a\\*b\\_c \\[x\\]\\(y\\) \\# not a heading");
    }

    fn text_segment(md: &str, rtl: bool) -> Segment {
        Segment::Text { md: md.into(), rtl }
    }

    #[test]
    fn every_paragraph_of_a_mixed_message_has_its_own_direction() {
        let x = r("<p>Hi team</p><p>حاضر</p><p>ok تمام</p>");
        assert_eq!(
            x.segments,
            vec![
                text_segment("Hi team", false),
                text_segment("حاضر", true),
                text_segment("ok تمام", false),
            ]
        );
        assert!(!x.rtl);
    }

    #[test]
    fn every_line_break_of_a_mixed_paragraph_has_its_own_direction() {
        let x = r("<p>Hi team<br>حاضر<br>ok تمام</p>");
        assert_eq!(
            x.segments,
            vec![
                text_segment("Hi team", false),
                text_segment("حاضر", true),
                text_segment("ok تمام", false),
            ]
        );
        // Lines that agree stay one run with their line breaks.
        let x = r("<p>one<br>two</p><p>حاضر<br>تمام</p>");
        assert_eq!(
            x.segments,
            vec![
                text_segment("one\\\ntwo", false),
                text_segment("حاضر\\\nتمام", true)
            ]
        );
    }

    #[test]
    fn a_paragraph_without_a_strong_character_follows_the_one_before() {
        let x = r("<p>حاضر</p><p>👍</p><p>123</p>");
        assert!(x.segments.is_empty());
        assert!(x.rtl);
    }

    #[test]
    fn a_rich_message_keeps_the_direction_of_every_line() {
        let x = rich("<h1>Title</h1><p>حاضر</p><p><u>ok</u></p>");
        assert_eq!(
            x.segments,
            vec![
                text_segment("**Title**", false),
                text_segment("حاضر", true),
                text_segment("<u>ok</u>", false),
            ]
        );
    }

    #[test]
    fn arabic_is_rtl() {
        let x = r("<p>تمام 👍 هراجع الـ PR</p>");
        assert!(x.rtl);
        assert_eq!(x.markdown, "تمام 👍 هراجع الـ PR");
    }

    #[test]
    fn reply_quote_is_extracted() {
        let html = render::reply_html("1", "8:orgid:a", "Sara", 1, "original text", "my reply");
        let x = r(&html);
        assert_eq!(
            x.quotes,
            vec![QuoteCard {
                author: "Sara".into(),
                author_mri: "8:orgid:a".into(),
                text: "original text".into(),
                id: "1".into(),
                time_ms: Some(1),
                rtl: false,
            }],
            "id is the quoted message, for the jump to it"
        );
        assert_eq!(x.markdown, "my reply");
    }

    const FWD: &str = r#"<blockquote itemtype="http://schema.skype.com/Forward">"#;

    #[test]
    fn a_forwarded_gif_is_an_image_without_a_card() {
        let html = format!(
            "{FWD}<div><img src=\"https://media4.giphy.com/x/giphy.gif\" alt=\"GIF\" \
             itemtype=\"http://schema.skype.com/Giphy\" style=\"width:480px; height:320px\"></div></blockquote>"
        );
        let x = r(&html);
        assert!(x.quotes.is_empty(), "no empty card");
        assert_eq!(x.images.len(), 1);
        assert_eq!(x.images[0].0, "https://media4.giphy.com/x/giphy.gif");
        assert_eq!(x.plain, "");
    }

    #[test]
    fn every_forwarded_message_is_a_quote_card() {
        let html = format!(
            "{FWD}<p>سطر واحد</p><p>سطر اثنان</p></blockquote>\
             {FWD}<p>first</p><p>second</p></blockquote>\
             {FWD}<h1><span style=\"font-size:x-large\"><strong>Something went wrong</strong></span></h1></blockquote>"
        );
        let x = r(&html);
        let cards: Vec<(&str, bool)> = x.quotes.iter().map(|q| (q.text.as_str(), q.rtl)).collect();
        assert_eq!(
            cards,
            vec![
                ("سطر واحد\nسطر اثنان", true),
                ("first\nsecond", false),
                ("Something went wrong", false),
            ]
        );
        assert!(
            x.quotes
                .iter()
                .all(|q| q.author.is_empty() && q.id.is_empty())
        );
        assert_eq!(x.markdown, "", "no quote is left as '> ' text");
        assert!(x.segments.is_empty());
    }

    #[test]
    fn a_forward_after_text_is_still_a_card() {
        let x = r(&format!("<p>look</p>{FWD}<p>fwd</p></blockquote>"));
        assert_eq!(x.quotes.len(), 1);
        assert_eq!(x.quotes[0].text, "fwd");
        assert_eq!(x.markdown, "look");
    }

    #[test]
    fn a_plain_blockquote_after_the_first_stays_a_text_line() {
        let x = r(
            "<blockquote>one</blockquote><blockquote>two</blockquote><blockquote>three</blockquote>",
        );
        assert_eq!(x.quotes.len(), 1, "only the one that opens the message");
        assert_eq!(x.quotes[0].text, "one");
        // Set off by a bar: `StyledText` refuses a `> ` block quote, and the whole bubble then
        // showed its raw Markdown.
        assert_eq!(x.markdown, "▎ two\n\n▎ three");
        parses(&x.markdown);
    }

    #[test]
    fn a_quote_in_the_middle_of_a_rich_message_keeps_its_lines_and_parses() {
        let x =
            rich("<h2>Title</h2><p>a</p><blockquote><p>one <b>b</b></p><p>two</p></blockquote>");
        parses(&x.markdown);
        assert!(
            x.markdown.ends_with("▎ one **b**\\\n▎ two"),
            "{:?}",
            x.markdown
        );
    }

    #[test]
    fn mentions_are_bold_and_lists_kept() {
        let x = r(
            r#"<p>hi <span itemscope itemtype="http://schema.skype.com/Mention" itemid="0">Ahmed</span></p><ul><li>one</li><li>two</li></ul>"#,
        );
        // The mention color is process-wide (the look sets it, other tests may too): only the
        // bold is checked here, the color is covered by `spans_md_in` below.
        let md = &x.markdown;
        assert!(md.starts_with("hi "), "{md:?}");
        assert!(md.contains("**Ahmed**"), "{md:?}");
        assert!(md.ends_with("\n\n- one\n- two"), "{md:?}");
    }

    #[test]
    fn images_are_separate() {
        let x = r(
            r#"<p><img itemtype="http://schema.skype.com/AMSImage" src="https://eu-api.asm.skype.com/v1/objects/0-a/views/imgo" width="250" height="141"></p>"#,
        );
        assert_eq!(
            x.images,
            vec![(
                "https://eu-api.asm.skype.com/v1/objects/0-a/views/imgo".into(),
                Some(250),
                Some(141)
            )]
        );
        assert_eq!(x.markdown, "");
    }

    fn pic(n: u32) -> String {
        format!(r#"<p><img src="https://pics.invalid/{n}.png" width="40" height="30"></p>"#)
    }

    #[test]
    fn a_picture_between_paragraphs_stays_between_them() {
        // What IronTeams sends for a draft with an image line in the middle, and what Teams
        // sends for a picture pasted between two lines.
        let x = r(&format!(
            "<p><a href=\"https://a.example/x\">https://a.example/x</a></p><p>one</p><p>two</p>{}<p>after</p>",
            pic(1)
        ));
        assert_eq!(x.images.len(), 1);
        assert_eq!(
            x.segments,
            vec![
                text_segment(
                    "[https://a.example/x](https://a.example/x)\n\none\n\ntwo",
                    false
                ),
                Segment::Images(vec![0]),
                text_segment("after", false),
            ]
        );
    }

    #[test]
    fn pictures_side_by_side_between_text_are_one_run() {
        let x = r(&format!(
            "{}<p>a</p>{}{}<p>b</p>{}",
            pic(1),
            pic(2),
            pic(3),
            pic(4)
        ));
        assert_eq!(
            x.segments,
            vec![
                Segment::Images(vec![0]),
                text_segment("a", false),
                Segment::Images(vec![1, 2]),
                text_segment("b", false),
                Segment::Images(vec![3]),
            ]
        );
    }

    #[test]
    fn pictures_that_only_follow_the_text_stay_one_grid_under_it() {
        let x = r(&format!("<p>a</p><p>b</p>{}{}", pic(1), pic(2)));
        assert!(x.segments.is_empty(), "{:?}", x.segments);
        assert_eq!(x.images.len(), 2);
        assert!(r(&pic(1)).segments.is_empty(), "a picture alone");
    }

    #[test]
    fn a_rich_message_keeps_its_pictures_in_place() {
        let x = rich(&format!("<p><u>a</u></p>{}<p>b</p>", pic(1)));
        assert_eq!(
            x.segments,
            vec![
                text_segment("<u>a</u>", false),
                Segment::Images(vec![0]),
                text_segment("b", false),
            ]
        );
    }

    #[test]
    fn line_breaks_are_hard_breaks() {
        assert_eq!(r("<p>a<br>b</p>").markdown, "a\\\nb");
    }

    fn rich(html: &str) -> Rendered {
        let mut x = r(html);
        upgrade_rich(&mut x, html);
        x
    }

    /// Slint must accept what we hand it, or the bubble shows the raw markers.
    fn parses(md: &str) {
        slint::StyledText::from_markdown(md).unwrap_or_else(|e| panic!("{md:?}: {e}"));
    }

    #[test]
    fn plain_messages_keep_the_plain_markdown() {
        let html = "<p>Hello <b>bold</b></p><ul><li>a</li></ul>";
        assert_eq!(rich(html).markdown, r(html).markdown);
    }

    #[test]
    fn a_typed_blank_line_between_paragraphs_is_a_line_of_its_own() {
        // A stored message: Teams writes each blank line as `<p>&nbsp;</p>`.
        let html = "<p>PRO-1592: https://x.example/1</p><p>test: https://x.example/2</p><p>&nbsp;</p><p>PRO-1591: https://x.example/3</p><p>&nbsp;</p><p>&nbsp;</p><p>done</p>";
        let x = r(html);
        // `StyledText` ends a paragraph with its line, so each blank line is a paragraph.
        assert_eq!(
            x.markdown,
            "PRO-1592: https://x.example/1\n\ntest: https://x.example/2\n\n&nbsp;\n\nPRO-1591: https://x.example/3\n\n&nbsp;\n\n&nbsp;\n\ndone"
        );
        parses(&x.markdown);
        // Copied, the blank lines stay.
        assert_eq!(
            x.plain,
            "PRO-1592: https://x.example/1\ntest: https://x.example/2\n\nPRO-1591: https://x.example/3\n\n\ndone"
        );
    }

    #[test]
    fn a_blank_line_at_either_end_is_not_drawn() {
        for html in [
            "<p>&nbsp;</p><p>a</p>",
            "<p>a</p><p>&nbsp;</p>",
            "<p>&nbsp;</p><p>a</p><p>&nbsp;</p>",
        ] {
            assert_eq!(r(html).markdown, "a", "{html}");
        }
    }

    #[test]
    fn a_typed_blank_line_shows_in_a_message_with_colors_or_underline() {
        let x = rich("<p>a</p><p>&nbsp;</p><p><u>b</u></p>");
        assert_eq!(x.markdown, "a\n\n&nbsp;\n\n<u>b</u>");
        parses(&x.markdown);
        // Not before the text, not after it.
        let x = rich("<p>&nbsp;</p><p><u>b</u></p><p>&nbsp;</p>");
        assert_eq!(x.markdown, "<u>b</u>");
    }

    #[test]
    fn headings_show_as_bold_lines() {
        let x = rich("<h1>Release notes</h1><p>text</p><h3>Fixes</h3>");
        assert_eq!(x.markdown, "**Release notes**\n\ntext\n\n**Fixes**");
        parses(&x.markdown);
    }

    #[test]
    fn colors_and_underline_become_font_and_u_tags() {
        let x = rich(
            r##"<p>a <span style="color:#ff0000">red</span> <u>under</u> <span style="background-color:#fdd472">hl</span></p>"##,
        );
        assert_eq!(
            x.markdown,
            "a <font color=\"#ff0000\">red</font> <u>under</u> <font color=\"#fdd472\">hl</font>"
        );
        parses(&x.markdown);
    }

    #[test]
    fn a_color_nests_inside_bold_and_links() {
        let x = rich(
            r##"<p><a href="https://x.io"><b><span style="color:#00ff00">go</span></b></a></p>"##,
        );
        parses(&x.markdown);
        assert!(
            x.markdown.contains("<font color=\"#00ff00\">**go**</font>"),
            "{:?}",
            x.markdown
        );
    }

    /// The table IronTeams' own composer sent for a Markdown `| a | b |` table, as stored: the
    /// message the user saw drawn as loose boxed words.
    const COMPOSER_TABLE: &str = "<table>\n<thead>\n<tr>\n<th>التيكت</th>\n<th>الرابط</th>\n<th>سبب الإشكال</th>\n</tr>\n</thead>\n<tbody>\n<tr>\n<td>CPS-173</td>\n<td>فتح التيكت</td>\n<td>حساب فائدة القرض البنكي التقليدي ورسوم التمويل المرتبطة به، لو كانت زيادة على القرض مقابل الزمن.</td>\n</tr>\n</tbody>\n</table>";

    fn the_table(x: &Rendered) -> &TableSeg {
        x.segments
            .iter()
            .find_map(|s| match s {
                Segment::Table(t) => Some(t),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no table in {:?}", x.segments))
    }

    #[test]
    fn a_table_is_a_segment_of_its_own_with_bold_headers_and_each_cell_aligned_by_its_own_words() {
        for x in [r(COMPOSER_TABLE), rich(COMPOSER_TABLE)] {
            assert_eq!(x.segments.len(), 1, "{:?}", x.segments);
            let t = the_table(&x);
            let cells: Vec<Vec<(&str, bool, bool)>> = t
                .rows
                .iter()
                .map(|r| r.iter().map(|c| (c.md.as_str(), c.rtl, c.header)).collect())
                .collect();
            assert_eq!(
                cells,
                vec![
                    vec![
                        ("**التيكت**", true, true),
                        ("**الرابط**", true, true),
                        ("**سبب الإشكال**", true, true),
                    ],
                    vec![
                        ("CPS-173", false, false),
                        ("فتح التيكت", true, false),
                        (
                            "حساب فائدة القرض البنكي التقليدي ورسوم التمويل المرتبطة به، لو كانت زيادة على القرض مقابل الزمن.",
                            true,
                            false
                        ),
                    ],
                ]
            );
            for c in t.rows.iter().flatten() {
                parses(&c.md);
                assert_eq!(c.span, 1);
            }
            // The short columns ask for their longest word, the sentence for no more than the cap:
            // it wraps inside its cell.
            assert_eq!(t.widths, vec![7, 10, MAX_COLUMN_CHARS]);
            // Copy and previews: a row per line, the cells apart.
            assert_eq!(
                x.plain,
                "التيكت | الرابط | سبب الإشكال\nCPS-173 | فتح التيكت | حساب فائدة القرض البنكي التقليدي ورسوم التمويل المرتبطة به، لو كانت زيادة على القرض مقابل الزمن."
            );
            // The one-run Markdown (the composer's preview strip) is lines of words: no inline
            // code, which `StyledText` boxed word by word.
            parses(&x.markdown);
            assert!(!x.markdown.contains('`'), "{:?}", x.markdown);
            assert!(
                x.markdown
                    .starts_with("**التيكت** \\| **الرابط** \\| **سبب الإشكال**\\\nCPS-173 \\| "),
                "{:?}",
                x.markdown
            );
        }
    }

    #[test]
    fn text_around_a_table_stays_in_place() {
        let x = rich("<p>before</p><table><tr><td>a</td><td>b</td></tr></table><p>after</p>");
        assert_eq!(x.segments.len(), 3, "{:?}", x.segments);
        assert_eq!(x.segments[0], text_segment("before", false));
        assert!(matches!(x.segments[1], Segment::Table(_)));
        assert_eq!(x.segments[2], text_segment("after", false));
        assert_eq!(x.plain, "before\na | b\nafter");
    }

    #[test]
    fn a_teams_table_keeps_bold_links_and_lines_in_its_cells() {
        let x = rich(concat!(
            r#"<table itemprop="copy-paste-table"><tbody><tr>"#,
            r#"<td style="background-color:#ffffff"><p>one</p><p>two</p></td>"#,
            r#"<td><b>bold</b> <a href="https://x.example/a">link</a></td>"#,
            r#"<td>- not a list</td></tr></tbody></table>"#
        ));
        let t = the_table(&x);
        let md: Vec<&str> = t.rows[0].iter().map(|c| c.md.as_str()).collect();
        assert_eq!([md[0], md[2]], ["one\\\ntwo", "\\- not a list"]);
        // The link's host follows it (`link_note`).
        assert!(
            md[1].starts_with("**bold** [link](https://x.example/a) ")
                && md[1].contains("\\(x.example\\)"),
            "{}",
            md[1]
        );
        assert!(!md[0].contains("font"), "a white cell is not white words");
        assert_eq!(t.rows[0][0].text, "one two");
        assert_eq!(t.widths, vec![3, 9, 12]);
        for m in md {
            parses(m);
        }
    }

    #[test]
    fn short_rows_are_filled_and_a_spanning_cell_covers_its_columns() {
        let x = rich(concat!(
            "<table><tr><th colspan=\"2\">Both</th><th>C</th></tr>",
            "<tr><td>a</td><td>b</td><td>c</td></tr>",
            "<tr><td>only</td></tr>",
            "<tr><td></td><td> </td></tr></table>"
        ));
        let t = the_table(&x);
        let shape: Vec<Vec<(&str, usize)>> = t
            .rows
            .iter()
            .map(|r| r.iter().map(|c| (c.text.as_str(), c.span)).collect())
            .collect();
        assert_eq!(
            shape,
            vec![
                vec![("Both", 2), ("C", 1)],
                vec![("a", 1), ("b", 1), ("c", 1)],
                // Filled up to every column; the row with no words is left out.
                vec![("only", 1), ("", 1), ("", 1)],
            ]
        );
        assert_eq!(t.widths.len(), 3);
    }

    #[test]
    fn a_table_without_words_draws_nothing() {
        let x = rich("<p>x</p><table><tr><td> </td><td>&nbsp;</td></tr></table>");
        assert!(x.segments.is_empty(), "{:?}", x.segments);
        assert_eq!(x.markdown, "x");
    }

    #[test]
    fn a_post_lays_out_a_table_among_its_headings() {
        let x = rich("<h2>Plan</h2><table><tr><td>a</td><td>b</td></tr></table>");
        let kinds: Vec<&PostKind> = x.post.iter().map(|b| &b.kind).collect();
        assert!(
            matches!(kinds[..], [PostKind::Heading(2), PostKind::Table(_)]),
            "{kinds:?}"
        );
    }

    /// Every construct the composer's Markdown makes, sent and drawn back: each run of text (and
    /// each cell) must be Markdown `StyledText` takes, or the bubble shows raw markers.
    #[test]
    fn every_construct_of_the_composer_markdown_draws() {
        let src = concat!(
            "# Heading one\n",
            "## Heading two\n",
            "intro with **bold**, *italic*, ~~gone~~ and a [link](https://x.example/a)\n",
            "- one\n",
            "  - nested\n",
            "1. first\n",
            "   - under a number\n",
            "> a quote **in** the middle\n",
            "```\nlet a = 1;\n```\n",
            "---\n",
            "| A | B |\n",
            "| --- | --- |\n",
            "| x | `y` |\n",
            "after"
        );
        let html = render::markdown_to_composer_html(src);
        let x = rich(&html);
        parses(&x.markdown);
        for s in &x.segments {
            match s {
                Segment::Text { md, .. } => parses(md),
                Segment::Table(t) => t.rows.iter().flatten().for_each(|c| parses(&c.md)),
                Segment::Code(code) => assert_eq!(code, "let a = 1;"),
                Segment::Images(_) => panic!("no pictures here"),
            }
        }
        assert!(x.segments.iter().any(|s| matches!(s, Segment::Table(_))));
        assert!(x.markdown.contains("**Heading one**"), "{:?}", x.markdown);
        assert!(x.markdown.contains("~~gone~~"), "{:?}", x.markdown);
        assert!(
            x.markdown.contains("▎ a quote **in** the middle"),
            "{:?}",
            x.markdown
        );
        assert!(x.markdown.contains("──"), "{:?}", x.markdown);
        // Nested under a number, a list starts where the number's text does.
        assert!(
            x.markdown.contains("1. first\n   - under a number"),
            "{:?}",
            x.markdown
        );
        for b in &x.post {
            if !b.md.is_empty() {
                parses(&b.md);
            }
        }
    }

    #[test]
    fn a_reply_quote_is_not_drawn_twice_and_images_stay_separate() {
        let html = format!(
            "{}<h2>Title</h2>",
            render::reply_quote_html("1", "8:orgid:a", "Sara", 1, "original")
        );
        let x = rich(&html);
        assert_eq!(x.quotes.len(), 1);
        assert_eq!(x.quotes[0].text, "original");
        assert_eq!(x.markdown, "**Title**");
    }

    #[test]
    fn every_reply_quote_is_a_card_and_none_leaks_into_the_text() {
        let quote = |id: &str, name: &str, text: &str| {
            render::reply_quote_html(id, &format!("8:orgid:{id}"), name, 1731234000000, text)
        };
        let html = format!(
            "{}{}{}<p>my answer</p>",
            quote("11", "Sara", "one\ntwo"),
            quote("22", "Omar", "بص انا غلطت"),
            quote("33", "Sara", "three"),
        );
        let x = r(&html);
        let cards: Vec<_> = x
            .quotes
            .iter()
            .map(|q| (q.author.as_str(), q.text.as_str(), q.id.as_str(), q.rtl))
            .collect();
        assert_eq!(
            cards,
            vec![
                ("Sara", "one two", "11", false),
                ("Omar", "بص انا غلطت", "22", true),
                ("Sara", "three", "33", false),
            ]
        );
        assert_eq!(x.markdown, "my answer");
        assert!(!x.markdown.contains('>') && !x.markdown.contains('<'));
        // A message with a heading takes the rich path: still three cards and no quote text.
        let y = rich(&format!("{html}<h2>Title</h2>"));
        assert_eq!(y.quotes.len(), 3);
        assert_eq!(y.markdown, "my answer\n\n**Title**");
    }

    #[test]
    fn nested_lists_and_rules_parse() {
        let x = rich("<h2>x</h2><ul><li>a<ul><li>b</li></ul></li></ul><hr>");
        parses(&x.markdown);
        assert!(x.markdown.contains("- a\n  - b"), "{:?}", x.markdown);
    }

    #[test]
    fn a_post_lays_out_headings_and_list_items_block_by_block() {
        let x = rich(
            "<h2>What is new</h2><p>intro</p><ul><li>one</li><li>two<ul><li>deep</li></ul></li></ul><ol><li>first</li><li>2. second</li></ol><pre>code</pre>",
        );
        let item = |marker: &str, depth| PostKind::Item {
            marker: marker.into(),
            depth,
        };
        let blocks: Vec<(PostKind, &str)> = x
            .post
            .iter()
            .map(|b| (b.kind.clone(), b.md.as_str()))
            .collect();
        assert_eq!(
            blocks,
            vec![
                (PostKind::Heading(2), "**What is new**"),
                (PostKind::Text, "intro"),
                (item("•", 0), "one"),
                (item("•", 0), "two"),
                (item("◦", 1), "deep"),
                (item("1.", 0), "first"),
                // Drawn on its own, the item's text must not become a list of its own.
                (item("2.", 0), "2\\. second"),
                (PostKind::Code("code".into()), ""),
            ]
        );
        for b in &x.post {
            parses(&b.md);
        }
        // The chat bubble's markdown is what it was.
        assert!(x.markdown.contains("- two\n  - deep"), "{:?}", x.markdown);
    }

    #[test]
    fn each_list_item_of_a_post_is_aligned_by_its_own_direction() {
        let x = r("<p>intro</p><ul><li>نقطة أولى</li><li>second</li></ul>");
        let blocks: Vec<(&str, bool)> = x.post.iter().map(|b| (b.md.as_str(), b.rtl)).collect();
        assert_eq!(
            blocks,
            vec![("intro", false), ("نقطة أولى", true), ("second", false)]
        );
        // A body with no heading and no list is drawn as a bubble draws it.
        assert!(r("<p>hello</p><p>there</p>").post.is_empty());
    }

    #[test]
    fn a_code_block_is_its_own_segment_between_runs_of_text() {
        let x = r(
            "<p>before</p><p>more</p><pre><code>let a = 1;\n    let b = 2;\n</code></pre><p>after</p>",
        );
        assert_eq!(
            x.segments,
            vec![
                Segment::Text {
                    md: "before\n\nmore".into(),
                    rtl: false
                },
                Segment::Code("let a = 1;\n    let b = 2;".into()),
                Segment::Text {
                    md: "after".into(),
                    rtl: false
                },
            ]
        );
        // The flat markdown stays: one inline-code run per line.
        assert!(x.markdown.contains("`let a = 1;`"), "{:?}", x.markdown);
        assert!(x.plain.contains("let b = 2;"));
    }

    #[test]
    fn a_message_without_code_has_no_segments() {
        assert!(
            r("<p>hello <b>there</b></p><ul><li>a</li></ul>")
                .segments
                .is_empty()
        );
    }

    #[test]
    fn a_message_that_is_only_code_is_one_code_segment() {
        let x = r("<pre>fn main() {}</pre>");
        assert_eq!(x.segments, vec![Segment::Code("fn main() {}".into())]);
    }

    #[test]
    fn an_empty_code_block_adds_no_segment() {
        let x = r("<p>text</p><pre>\n</pre>");
        assert!(x.segments.is_empty(), "{:?}", x.segments);
    }

    #[test]
    fn a_code_block_in_a_rich_message_is_a_segment_too() {
        let x = rich("<h1>Title</h1><pre><code>x = 1</code></pre><p>end</p>");
        assert_eq!(
            x.segments,
            vec![
                Segment::Text {
                    md: "**Title**".into(),
                    rtl: false
                },
                Segment::Code("x = 1".into()),
                Segment::Text {
                    md: "end".into(),
                    rtl: false
                },
            ]
        );
    }

    #[test]
    fn each_segment_of_text_is_markdown_slint_accepts() {
        let x = r("<p>a <b>b</b></p><pre>1\n2</pre><ul><li>x</li></ul>");
        for s in &x.segments {
            if let Segment::Text { md, .. } = s {
                parses(md);
            }
        }
        assert_eq!(x.segments.len(), 3);
    }

    fn mention_span(text: &str) -> Span {
        let mut s = render::parse_teams_html(
            r#"<p><span itemscope itemtype="http://schema.skype.com/Mention" itemid="0">x</span></p>"#,
        );
        let Some(Block::Paragraph { spans, .. }) = s.blocks.pop() else {
            panic!("a paragraph")
        };
        let mut span = spans.into_iter().next().expect("the mention span");
        span.text = text.into();
        span
    }

    #[test]
    fn a_mention_takes_the_mention_color_and_stays_bold() {
        let md = spans_md_in(&[mention_span("Ahmed")], Some(0xb4b8ff));
        assert_eq!(md, "<font color=\"#b4b8ff\">**Ahmed**</font>");
        parses(&md);
    }

    #[test]
    fn a_mention_is_only_bold_without_a_mention_color() {
        assert_eq!(spans_md_in(&[mention_span("Ahmed")], None), "**Ahmed**");
    }

    #[test]
    fn a_color_set_in_the_message_wins_over_the_mention_color() {
        let mut s = mention_span("Ahmed");
        s.style.color = Some("#ff0000".into());
        let md = spans_md_in(&[s], Some(0xb4b8ff));
        assert_eq!(md, "<font color=\"#ff0000\">**Ahmed**</font>");
    }

    #[test]
    fn plain_text_never_takes_the_mention_color() {
        let plain = render::parse_teams_html("<p>hello</p>");
        let Some(Block::Paragraph { spans, .. }) = plain.blocks.first() else {
            panic!("a paragraph")
        };
        assert_eq!(spans_md_in(spans, Some(0xb4b8ff)), "hello");
    }

    /// Every run of text of `x` is Markdown `StyledText` takes.
    fn all_parse(x: &Rendered) {
        parses(&x.markdown);
        for s in &x.segments {
            if let Segment::Text { md, .. } = s {
                parses(md);
            }
        }
        for b in x.post.iter().filter(|b| !b.md.is_empty()) {
            parses(&b.md);
        }
    }

    #[test]
    fn received_text_that_reads_as_markdown_structure_stays_text() {
        for (html, md) in [
            ("<p>Thanks<br>--<br>Name</p>", "Thanks\\\n\\--\\\nName"),
            ("<p>Title<br>=====</p>", "Title\\\n\\====="),
            ("<p>---</p>", "\\---"),
            ("<p>- - -</p>", "\\- - -"),
            ("<p>+ x</p>", "\\+ x"),
            ("<p>2024. good year</p>", "2024\\. good year"),
            ("<p>1) x</p>", "1\\) x"),
            (
                "<p>&amp;copy; &amp;lt;b&amp;gt;</p>",
                "\\&copy; \\&lt;b\\&gt;",
            ),
        ] {
            let x = r(html);
            assert_eq!(x.markdown, md, "{html}");
            all_parse(&x);
        }
    }

    #[test]
    fn indentation_at_the_start_of_a_run_is_no_code_block() {
        let x = r("<p>hello<br>&nbsp;&nbsp;&nbsp;&nbsp;مرحبا</p>");
        all_parse(&x);
        assert_eq!(
            x.segments[1],
            text_segment("\u{a0}\u{a0}\u{a0}\u{a0}مرحبا", true)
        );
        let x = r("<p>&nbsp;&nbsp;&nbsp;&nbsp;x</p>");
        assert_eq!(x.markdown, "\u{a0}\u{a0}\u{a0}\u{a0}x");
        all_parse(&x);
    }

    #[test]
    fn bold_that_ends_in_punctuation_before_a_word_still_closes() {
        let x = r("<p><b>ملاحظة:</b>النص</p>");
        assert_eq!(x.markdown, "**ملاحظة**:النص");
        all_parse(&x);
        let x = r("<p>a<b>(x)</b>b <i>«quoted»</i>c</p>");
        assert_eq!(x.markdown, "a\\(**x**\\)b «*quoted*»c");
        all_parse(&x);
    }

    #[test]
    fn only_web_mail_phone_sip_and_the_apps_own_play_links_are_links() {
        let x = r(concat!(
            r#"<p><a href="javascript:alert(1)">js</a> <a href="kelma-file:exe:https://e.example/x.exe">file</a> "#,
            r#"<a href="file:///etc/passwd">local</a> <a href="mailto:a@b.c">mail</a> "#,
            r#"<a href="https://x.example/a&amp;b">web</a> <a href="tel:+20100">phone</a> "#,
            r#"<a href="sip:ann@x.example">sip</a></p>"#,
            r#"<p><a href="kelma-media:https://us-api.asm.skype.com/v1/objects/0-x/views/audio">▶ Play</a></p>"#
        ));
        all_parse(&x);
        for gone in ["javascript", "kelma-file", "file://"] {
            assert!(!x.markdown.contains(gone), "{}", x.markdown);
        }
        assert!(
            x.markdown.contains("[mail](mailto:a@b.c)"),
            "{}",
            x.markdown
        );
        assert!(x.markdown.contains("[phone](tel:+20100)"), "{}", x.markdown);
        assert!(
            x.markdown.contains("[sip](sip:ann@x.example)"),
            "{}",
            x.markdown
        );
        assert!(
            x.markdown.contains("[web](https://x.example/a\\&b)"),
            "{}",
            x.markdown
        );
        assert!(
            x.markdown.contains("](kelma-media:https://"),
            "{}",
            x.markdown
        );
    }

    #[test]
    fn slints_placeholder_character_in_a_message_does_not_break_it() {
        all_parse(&r("<p>icon \u{e541} here <code>\u{e541}</code></p>"));
        all_parse(&r("<p><a href=\"https://x.example/\u{e541}\">x</a></p>"));
    }

    #[test]
    fn code_with_backticks_keeps_them() {
        assert_eq!(r("<p><code>a`b</code></p>").markdown, "``a`b``");
        assert_eq!(r("<p><code>`x`</code></p>").markdown, "`` `x` ``");
        all_parse(&r("<pre>a `b`\n\nc\n  d  </pre>"));
    }

    #[test]
    fn a_list_that_starts_past_one_or_nests_keeps_its_numbers_and_levels() {
        let x = rich("<ol start=\"3\"><li>Done</li><li>Next</li></ol>");
        assert_eq!(x.markdown, "3. Done\n4. Next");
        all_parse(&x);
        let x = rich("<ul><li>a<ul><li>b</li></ul></li></ul>");
        assert_eq!(x.markdown, "- a\n  - b");
        all_parse(&x);
    }

    #[test]
    fn the_copied_text_keeps_list_bullets_and_numbers() {
        let x = r("<p>intro</p><ul><li>a</li><li>b</li></ul><ol><li>one</li></ol>");
        assert_eq!(x.plain, "intro\n• a\n• b\n1. one");
    }

    #[test]
    fn reaction_keys() {
        assert_eq!(reaction_emoji("like"), "👍");
        assert_eq!(reaction_emoji("1f525_fire"), "🔥");
        assert_eq!(reaction_emoji("weird"), "weird");
    }

    /// The spans of a message of one paragraph.
    fn spans_of(html: &str) -> Vec<Span> {
        let mut rt = render::parse_teams_html(html);
        let Some(Block::Paragraph { spans, .. }) = rt.blocks.pop() else {
            panic!("a paragraph: {html}")
        };
        spans
    }

    const TINTS: Tints = Tints {
        mention: None,
        note: Some(0x8a8a8a),
        warn: Some(0xff8a8d),
    };

    /// A paragraph's Markdown in [`TINTS`], checked to be Markdown `StyledText` takes.
    fn md_of(html: &str) -> String {
        let md = spans_md_with(&spans_of(html), TINTS);
        parses(&md);
        md
    }

    fn address(a: &str) -> Option<LinkNote> {
        Some(LinkNote::Address(a.into()))
    }

    fn look_alike(a: &str) -> Option<LinkNote> {
        Some(LinkNote::LookAlike(a.into()))
    }

    #[test]
    fn a_link_whose_words_are_not_its_address_shows_its_host_muted_after_it() {
        let md = md_of(
            r#"<p>Read <a href="https://contoso.sharepoint.com/sites/x/plan.docx">the plan</a> today</p>"#,
        );
        assert_eq!(
            md,
            "Read [the plan](https://contoso.sharepoint.com/sites/x/plan.docx) \
             <font color=\"#8a8a8a\">\\(contoso.sharepoint.com\\)</font> today"
        );
    }

    #[test]
    fn a_bare_address_or_the_same_address_written_shorter_shows_nothing() {
        for (words, url) in [
            ("https://example.com/a", "https://example.com/a"),
            ("example.com/a/", "https://www.example.com/a"),
            ("HTTPS://Example.com", "https://example.com/"),
            ("example.com", "https://example.com/deep/path"),
            ("contoso.com", "https://docs.contoso.com/a"),
        ] {
            assert_eq!(link_note(words, url), None, "{words} -> {url}");
        }
        let md = md_of(r#"<p>see <a href="https://a.example/x">https://a.example/x</a></p>"#);
        assert_eq!(md, "see [https://a.example/x](https://a.example/x)");
    }

    #[test]
    fn words_that_look_like_another_address_warn_with_the_real_host() {
        assert_eq!(
            link_note("https://bank.com", "https://evil.example/login"),
            look_alike("evil.example")
        );
        assert_eq!(
            link_note("bank.com", "https://bank.com.evil.example/"),
            look_alike("bank.com.evil.example")
        );
        assert_eq!(
            link_note("www.paypal.com", "http://paypal.com@evil.example/"),
            look_alike("evil.example"),
            "the part before @ is no host"
        );
        // A name in another alphabet shows in its ASCII form.
        assert_eq!(
            link_note("apple.com", "https://\u{0430}pple.com/"),
            look_alike("xn--pple-43d.com")
        );
        let md = md_of(r#"<p><a href="https://evil.example/login">https://bank.com</a></p>"#);
        assert_eq!(
            md,
            "[https://bank.com](https://evil.example/login) \
             <font color=\"#ff8a8d\">\\(\u{26a0} evil.example\\)</font>"
        );
    }

    #[test]
    fn a_link_named_after_a_file_is_no_look_alike() {
        for name in ["report.docx", "main.rs", "setup.py", "notes.md", "logo.ai"] {
            assert_eq!(
                link_note(name, "https://github.com/x/y/blob/main/f"),
                address("github.com"),
                "{name}"
            );
        }
    }

    #[test]
    fn teams_links_and_the_apps_own_links_have_no_note() {
        for (words, url) in [
            (
                "the chat",
                "https://teams.microsoft.com/l/chat/19%3Aabc%40thread.v2/0",
            ),
            (
                "Sara",
                "kelma-person:8:orgid:00000000-0000-0000-0000-000000000001",
            ),
            ("\u{25b6} Play", "kelma-media:https://x.example/y"),
            ("click", "javascript:alert(1)"),
        ] {
            assert_eq!(link_note(words, url), None, "{url}");
        }
    }

    #[test]
    fn mail_phone_and_sip_links_show_the_address_when_the_words_are_not_it() {
        assert_eq!(link_note("ann@example.com", "mailto:ann@example.com"), None);
        assert_eq!(
            link_note("mailto:Ann@Example.com", "mailto:ann@example.com"),
            None
        );
        assert_eq!(
            link_note("Mail Ann", "mailto:ann@example.com?subject=hi"),
            address("ann@example.com")
        );
        assert_eq!(
            link_note("boss@bank.com", "mailto:ann@evil.example"),
            look_alike("ann@evil.example")
        );
        assert_eq!(link_note("+20 100 123 4567", "tel:+201001234567"), None);
        assert_eq!(
            link_note("Call me", "tel:+20-100-123-4567"),
            address("+201001234567")
        );
        assert_eq!(link_note("sip:ann@x.example", "sip:ann@x.example"), None);
        assert_eq!(
            link_note("Ann", "sip:ann@x.example"),
            address("ann@x.example")
        );
    }

    #[test]
    fn a_link_in_several_styled_parts_gets_one_note_after_its_last_part() {
        let md = md_of(r#"<p><a href="https://example.com/x"><b>the</b> plan</a> and more</p>"#);
        assert_eq!(md.matches("example.com\\)").count(), 1, "{md}");
        let (last_part, note) = (md.find("plan](").unwrap(), md.find("\\(example").unwrap());
        assert!(last_part < note, "{md}");
        assert!(md.ends_with("</font> and more"), "{md}");
    }

    #[test]
    fn without_the_looks_colours_the_note_is_plain_words() {
        let md = spans_md_with(
            &spans_of(r#"<p><a href="https://x.example/a">docs</a></p>"#),
            Tints::default(),
        );
        assert_eq!(md, "[docs](https://x.example/a) \\(x.example\\)");
        parses(&md);
    }

    #[test]
    fn a_new_note_colour_is_a_new_look_version() {
        // The colours are process-wide: only the change is checked.
        let before = look_version();
        let (note, warn) = (
            NOTE_COLOR.load(Ordering::Relaxed),
            WARN_COLOR.load(Ordering::Relaxed),
        );
        set_link_note_colors(note.wrapping_add(1), warn);
        let after = look_version();
        NOTE_COLOR.store(note, Ordering::Relaxed);
        WARN_COLOR.store(warn, Ordering::Relaxed);
        assert_ne!(after, before);
    }

    #[test]
    fn a_mention_of_a_person_is_a_link_to_their_card() {
        let mut rt = render::parse_teams_html(concat!(
            r#"<p><span itemscope itemtype="http://schema.skype.com/Mention" itemid="0">Sara</span>, "#,
            r#"<at id="8:orgid:00000000-0000-0000-0000-000000000002">Omar</at> and "#,
            r#"<span itemscope itemtype="http://schema.skype.com/Mention" itemid="1">Leads</span></p>"#
        ));
        let people = MentionPeople::from([(
            "0".to_string(),
            "8:orgid:00000000-0000-0000-0000-000000000001".to_string(),
        )]);
        link_mentions(&mut rt, &people);
        let Some(Block::Paragraph { spans, .. }) = rt.blocks.first() else {
            panic!("a paragraph")
        };
        let md = spans_md_with(spans, Tints::default());
        parses(&md);
        assert!(
            md.starts_with(
                "[**Sara**](kelma-person:8:orgid:00000000-0000-0000-0000-000000000001), \
                 [**Omar**](kelma-person:8:orgid:00000000-0000-0000-0000-000000000002) and "
            ),
            "{md}"
        );
        assert!(md.ends_with(" and **Leads**"), "a tag has no card: {md}");
    }

    #[test]
    fn a_mention_in_a_heading_is_a_link_too() {
        let mut x = r("<h2>For x</h2>");
        let people = MentionPeople::from([(
            "0".to_string(),
            "8:orgid:00000000-0000-0000-0000-000000000001".to_string(),
        )]);
        upgrade_rich_people(
            &mut x,
            r#"<h2>For <span itemscope itemtype="http://schema.skype.com/Mention" itemid="0">Sara</span></h2>"#,
            &people,
            &render::TicketMap::default(),
        );
        assert!(
            x.markdown
                .contains("](kelma-person:8:orgid:00000000-0000-0000-0000-000000000001)"),
            "{}",
            x.markdown
        );
    }

    fn learned(prefix: &str, workspace: &str) -> render::TicketMap {
        let mut m = render::TicketMap::default();
        m.learn(prefix, workspace);
        m
    }

    #[test]
    fn a_ticket_id_is_a_link_with_no_note_after_it() {
        let tickets = learned("AGH", "acme");
        let mut rich = render::parse_teams_html("<p>خلصت AGH-340 ومستني review</p>");
        render::linkify(&mut rich);
        render::linkify_tickets(&mut rich, &tickets);
        let x = render_blocks(&rich);
        assert!(
            x.markdown
                .contains("[AGH-340](https://linear.app/acme/issue/AGH-340)"),
            "{}",
            x.markdown
        );
        assert!(
            !x.markdown.contains("linear.app\\)"),
            "the words are the ticket: {}",
            x.markdown
        );
        assert_eq!(x.plain, "خلصت AGH-340 ومستني review");
        assert!(x.rtl);
    }

    #[test]
    fn a_ticket_id_in_a_message_with_a_table_is_a_link_in_the_richer_body_too() {
        let tickets = learned("AGH", "acme");
        let html = "<p>done AGH-5</p><table><tr><td>AGH-6</td><td>x</td></tr></table>";
        let mut x = render_blocks(&render::parse_teams_html(html));
        upgrade_rich_people(&mut x, html, &MentionPeople::new(), &tickets);
        let cells = x
            .segments
            .iter()
            .filter_map(|s| match s {
                Segment::Table(t) => Some(t),
                _ => None,
            })
            .flat_map(|t| t.rows.iter().flatten())
            .map(|c| c.md.clone())
            .collect::<Vec<_>>();
        assert!(
            cells
                .iter()
                .any(|c| c.contains("[AGH-6](https://linear.app/acme/issue/AGH-6)")),
            "{cells:?}"
        );
    }

    #[test]
    fn a_link_to_a_ticket_with_other_words_still_gets_its_note() {
        let md = spans_md_with(
            &[Span {
                text: "the bug".into(),
                style: Default::default(),
                link: Some("https://linear.app/acme/issue/AGH-12".into()),
                mention: None,
            }],
            Tints::default(),
        );
        assert!(md.contains("linear.app\\)"), "{md}");
    }

    #[test]
    fn only_people_have_a_card() {
        let props = serde_json::json!({ "m": [
            {"itemid": 0, "mri": "8:orgid:00000000-0000-0000-0000-000000000001", "mentionType": "person"},
            {"itemid": 1, "mri": "19:abc@thread.tacv2", "mentionType": "channel"},
            {"itemid": 2, "mri": "tag:t1", "mentionType": "tag"},
            {"itemid": 3, "mri": "28:bot-id", "mentionType": "person"}
        ]});
        assert_eq!(
            mention_people(&props),
            MentionPeople::from([(
                "0".to_string(),
                "8:orgid:00000000-0000-0000-0000-000000000001".to_string()
            )])
        );
        assert!(mention_people(&serde_json::json!({})).is_empty());
    }
}
