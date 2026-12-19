//! Ticket ids (`AGH-123`) in message text as links to the Linear issue. The workspace of a prefix
//! is not typed anywhere: it is learned from full Linear links (`https://linear.app/<workspace>/
//! issue/<PREFIX>-<number>`) that people sent ([`candidates`]) and kept in a [`TicketMap`]. An id
//! whose prefix the map knows ([`TicketMap::resolve`]) becomes a link ([`linkify_tickets`],
//! [`linkify_tickets_doc`]); the text on screen stays as typed.
//!
//! Pure: no I/O and no global state. Who may teach, where the map is kept and when it changes is
//! the app's business (`ironteams::backend::tickets`).

use crate::{Block, RichBlock, RichDoc, RichList, RichText, Span};
use std::collections::{BTreeMap, BTreeSet};

/// Most prefixes the map keeps.
pub const MAX_PREFIXES: usize = 200;
/// Most workspaces kept for one prefix (a conflict needs two, five is generous).
pub const MAX_WORKSPACES: usize = 5;
/// Longest prefix, in characters (a letter and up to nine letters or digits).
const MAX_PREFIX: usize = 10;
/// Most digits in the number of an id.
const MAX_DIGITS: usize = 7;
/// Longest workspace slug.
const MAX_WORKSPACE: usize = 64;

/// Whether `prefix` is a valid ticket prefix: an upper-case letter followed by up to nine upper-case
/// letters or digits.
fn valid_prefix(prefix: &str) -> bool {
    let mut chars = prefix.chars();
    chars.next().is_some_and(|c| c.is_ascii_uppercase())
        && prefix.len() <= MAX_PREFIX
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

/// Whether `workspace` is a valid Linear workspace slug.
fn valid_workspace(workspace: &str) -> bool {
    !workspace.is_empty()
        && workspace.len() <= MAX_WORKSPACE
        && workspace
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// `PREFIX-number` split into the upper-case prefix and the digits, when `id` is exactly one id.
fn split_id(id: &str) -> Option<(String, &str)> {
    let (prefix, digits) = id.split_once('-')?;
    let ok = prefix
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic())
        && prefix.len() <= MAX_PREFIX
        && prefix.chars().all(|c| c.is_ascii_alphanumeric())
        && !digits.is_empty()
        && digits.len() <= MAX_DIGITS
        && digits.chars().all(|c| c.is_ascii_digit());
    ok.then(|| (prefix.to_ascii_uppercase(), digits))
}

/// The `(PREFIX, workspace)` a link teaches, when it is exactly
/// `https://linear.app/<workspace>/issue/<PREFIX>-<number>[/<title>]`. The host is `linear.app`
/// itself (no subdomain, no port, no user name), a query or fragment is ignored.
fn teaching_link(url: &str) -> Option<(String, String)> {
    let rest = url
        .get(..8)
        .filter(|s| s.eq_ignore_ascii_case("https://"))?;
    let rest = &url[rest.len()..];
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let (host, path) = rest.split_once('/')?;
    if !host.eq_ignore_ascii_case("linear.app") {
        return None;
    }
    let mut parts = path.split('/');
    let workspace = parts.next()?.to_ascii_lowercase();
    if parts.next()? != "issue" {
        return None;
    }
    let (prefix, _) = split_id(parts.next()?)?;
    // An optional title, and a last slash; nothing else.
    let title = parts.next();
    let tail = parts.next();
    let ok = match (title, tail) {
        (None, None) | (Some(_), None) => true,
        (Some(t), Some("")) => !t.is_empty() && parts.next().is_none(),
        _ => false,
    };
    (ok && valid_workspace(&workspace)).then_some((prefix, workspace))
}

fn push_candidates(spans: &[Span], out: &mut Vec<(String, String)>) {
    for s in spans {
        if let Some(pair) = s.link.as_deref().and_then(teaching_link)
            && !out.contains(&pair)
        {
            out.push(pair);
        }
    }
}

/// The `(PREFIX, workspace)` pairs the Linear links of a message body teach, in reading order,
/// each once. Links that are not exactly an issue link on `linear.app` (another host, a
/// subdomain, `http`, another path, a link-protection address) teach nothing.
pub fn candidates(rt: &RichText) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for b in &rt.blocks {
        match b {
            Block::Paragraph { spans, .. } => push_candidates(spans, &mut out),
            Block::List { items, .. } => items.iter().for_each(|i| push_candidates(i, &mut out)),
            Block::Table(t) => t
                .rows
                .iter()
                .flatten()
                .for_each(|c| push_candidates(&c.spans, &mut out)),
            _ => {}
        }
    }
    out
}

/// One workspace a prefix was seen with, and how often.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    workspace: String,
    count: u32,
}

/// What the map holds, as plain values for saving (the crate has no serialization of its own).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TicketParts {
    /// `(prefix, workspace, times seen)`.
    pub pairs: Vec<(String, String, u32)>,
    /// Pairs the user removed: never learned again.
    pub removed: Vec<(String, String)>,
}

/// One line of Settings › Chats › Ticket links.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketRow {
    pub prefix: String,
    pub workspace: String,
    pub seen: u32,
    /// The prefix has two or more workspaces: its ids are plain text until one is removed.
    pub conflict: bool,
}

/// The learned prefix-to-workspace pairs of one account.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TicketMap {
    pairs: BTreeMap<String, Vec<Seen>>,
    removed: BTreeSet<(String, String)>,
    revision: u64,
}

impl TicketMap {
    /// The map `parts` describe. Entries that are not a valid prefix, workspace or count, and
    /// anything past the caps, are left out, so a damaged file cannot make a bad link.
    pub fn from_parts(parts: TicketParts) -> Self {
        let mut map = TicketMap::default();
        for (prefix, workspace, count) in parts.pairs {
            if !valid_prefix(&prefix) || !valid_workspace(&workspace) {
                continue;
            }
            if !map.pairs.contains_key(&prefix) && map.pairs.len() >= MAX_PREFIXES {
                continue;
            }
            let seen = map.pairs.entry(prefix).or_default();
            if seen.len() >= MAX_WORKSPACES || seen.iter().any(|s| s.workspace == workspace) {
                continue;
            }
            seen.push(Seen {
                workspace,
                count: count.max(1),
            });
        }
        map.removed = parts
            .removed
            .into_iter()
            .filter(|(p, w)| valid_prefix(p) && valid_workspace(w))
            .collect();
        // A map that has links is not the empty map a view was drawn with.
        map.revision = u64::from(!map.pairs.is_empty());
        map
    }

    /// What the map holds, for saving.
    pub fn to_parts(&self) -> TicketParts {
        TicketParts {
            pairs: self
                .pairs
                .iter()
                .flat_map(|(p, seen)| {
                    seen.iter()
                        .map(move |s| (p.clone(), s.workspace.clone(), s.count))
                })
                .collect(),
            removed: self.removed.iter().cloned().collect(),
        }
    }

    /// Counts one sighting of `workspace` for `prefix` (an upper-case prefix, a lower-case slug).
    /// Nothing happens for a pair the user removed, a bad prefix or slug, or past the caps.
    /// Returns whether anything changed (the map is to be saved); [`TicketMap::revision`] says
    /// whether an answer of [`TicketMap::resolve`] changed.
    pub fn learn(&mut self, prefix: &str, workspace: &str) -> bool {
        if !valid_prefix(prefix)
            || !valid_workspace(workspace)
            || self
                .removed
                .contains(&(prefix.to_string(), workspace.to_string()))
        {
            return false;
        }
        let before = self.resolve(prefix).map(str::to_owned);
        if !self.pairs.contains_key(prefix) && self.pairs.len() >= MAX_PREFIXES {
            return false;
        }
        let seen = self.pairs.entry(prefix.to_string()).or_default();
        if let Some(s) = seen.iter_mut().find(|s| s.workspace == workspace) {
            s.count = s.count.saturating_add(1);
            return true;
        }
        if seen.len() >= MAX_WORKSPACES {
            return false;
        }
        seen.push(Seen {
            workspace: workspace.to_string(),
            count: 1,
        });
        if self.resolve(prefix).map(str::to_owned) != before {
            self.revision += 1;
        }
        true
    }

    /// The workspace ids of `prefix` (upper case) link to: the one workspace seen with it, or
    /// `None` when none or two or more were (a conflict stays plain text).
    pub fn resolve(&self, prefix: &str) -> Option<&str> {
        match self.pairs.get(prefix)?.as_slice() {
            [only] => Some(only.workspace.as_str()),
            _ => None,
        }
    }

    /// Drops the pair and remembers it as removed, so the same link never teaches it again.
    /// Returns whether it was there.
    pub fn remove(&mut self, prefix: &str, workspace: &str) -> bool {
        let before = self.resolve(prefix).map(str::to_owned);
        let Some(seen) = self.pairs.get_mut(prefix) else {
            return false;
        };
        let Some(at) = seen.iter().position(|s| s.workspace == workspace) else {
            return false;
        };
        seen.remove(at);
        if seen.is_empty() {
            self.pairs.remove(prefix);
        }
        self.removed
            .insert((prefix.to_string(), workspace.to_string()));
        if self.resolve(prefix).map(str::to_owned) != before {
            self.revision += 1;
        }
        true
    }

    /// A number that changes whenever the answer of [`TicketMap::resolve`] changes for some prefix
    /// (a count going up does not change it), so a parsed message can tell it is out of date.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Whether no prefix resolves to a workspace: the id pass has nothing to do.
    pub fn is_empty(&self) -> bool {
        self.pairs.values().all(|seen| seen.len() != 1)
    }

    /// The pairs for the Settings list: by prefix, then workspace.
    pub fn rows(&self) -> Vec<TicketRow> {
        self.pairs
            .iter()
            .flat_map(|(prefix, seen)| {
                let conflict = seen.len() > 1;
                let mut seen: Vec<&Seen> = seen.iter().collect();
                seen.sort_by(|a, b| a.workspace.cmp(&b.workspace));
                seen.into_iter().map(move |s| TicketRow {
                    prefix: prefix.clone(),
                    workspace: s.workspace.clone(),
                    seen: s.count,
                    conflict,
                })
            })
            .collect()
    }
}

/// A character that stands against an id: part of a word, a path or a version number.
fn word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '/')
}

/// Whether an id starting after `before` (the text in front of it, nearest character last) is cut
/// from a longer word, path or version number: `XAGH-1`, `a/AGH-1`, `v1.AGH-1`.
fn blocked_before(before: &str) -> bool {
    let mut back = before.chars().rev();
    match back.next() {
        Some('.') => back.next().is_some_and(|c| c.is_ascii_alphanumeric()),
        Some(c) => word_char(c) || c == '@',
        None => false,
    }
}

/// [`blocked_before`] for what follows the id: `AGH-1abc`, `AGH-1/x`, `AGH-1.5`, `AGH-1.txt`. A
/// full stop that ends a sentence does not count.
fn blocked_after(after: &str) -> bool {
    let mut next = after.chars();
    match next.next() {
        Some('.') => next.next().is_some_and(|c| c.is_ascii_alphanumeric()),
        Some(c) => word_char(c),
        None => false,
    }
}

/// The byte ranges of the ids in `text` that stand on their own: `PREFIX-number` in any case,
/// left alone inside longer words and paths. `before` and `after` are the text next to `text` in
/// the message (other spans), so a bold `X` right before `AGH-1` still cuts it.
fn find_ids(before: &str, text: &str, after: &str) -> Vec<(usize, usize)> {
    let hay = format!("{before}{text}{after}");
    let bytes = hay.as_bytes();
    let (lo, hi) = (before.len(), before.len() + text.len());
    let mut out = Vec::new();
    let mut i = lo;
    while i < hi {
        let starts = bytes[i].is_ascii_alphabetic()
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
            && hay.is_char_boundary(i);
        if !starts {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < bytes.len() && bytes[j].is_ascii_alphanumeric() {
            j += 1;
        }
        let prefix_len = j - i;
        if prefix_len > MAX_PREFIX || bytes.get(j) != Some(&b'-') {
            i = j.max(i + 1);
            continue;
        }
        let digits_from = j + 1;
        let mut k = digits_from;
        while k < bytes.len() && bytes[k].is_ascii_digit() {
            k += 1;
        }
        let digits = k - digits_from;
        if digits == 0
            || digits > MAX_DIGITS
            || k > hi
            || blocked_before(&hay[..i])
            || blocked_after(&hay[k..])
        {
            i = k.max(i + 1);
            continue;
        }
        out.push((i - lo, k - lo));
        i = k;
    }
    out
}

/// The URL an id of `workspace` links to.
fn ticket_url(workspace: &str, prefix: &str, digits: &str) -> String {
    format!("https://linear.app/{workspace}/issue/{prefix}-{digits}")
}

/// The last two characters of the text before `spans[at]` and the first two after it.
fn neighbours(spans: &[Span], at: usize) -> (String, String) {
    let mut before: Vec<char> = Vec::new();
    for s in spans[..at].iter().rev() {
        before.extend(s.text.chars().rev().take(2 - before.len()));
        if before.len() >= 2 {
            break;
        }
    }
    before.reverse();
    let mut after = String::new();
    for s in &spans[at + 1..] {
        after.extend(s.text.chars().take(2 - after.chars().count()));
        if after.chars().count() >= 2 {
            break;
        }
    }
    (before.into_iter().collect(), after)
}

/// [`linkify_tickets`] for one run of spans: the ids of known prefixes in plain runs become link
/// spans. Runs that are links, mentions or code are left alone.
pub fn linkify_ticket_spans(spans: Vec<Span>, map: &TicketMap) -> Vec<Span> {
    let mut out = Vec::with_capacity(spans.len());
    for (at, span) in spans.iter().enumerate() {
        if span.link.is_some() || span.mention.is_some() || span.style.code {
            out.push(span.clone());
            continue;
        }
        let (before, after) = neighbours(&spans, at);
        let ids = find_ids(&before, &span.text, &after);
        let mut hits = Vec::new();
        for (start, end) in ids {
            let id = &span.text[start..end];
            if let Some((prefix, digits)) = split_id(id)
                && let Some(workspace) = map.resolve(&prefix)
            {
                hits.push((start, end, ticket_url(workspace, &prefix, digits)));
            }
        }
        if hits.is_empty() {
            out.push(span.clone());
            continue;
        }
        let piece = |text: &str, link: Option<String>| Span {
            text: text.to_owned(),
            style: span.style.clone(),
            link,
            mention: None,
        };
        let mut from = 0;
        for (start, end, url) in hits {
            if start > from {
                out.push(piece(&span.text[from..start], None));
            }
            out.push(piece(&span.text[start..end], Some(url)));
            from = end;
        }
        if from < span.text.len() {
            out.push(piece(&span.text[from..], None));
        }
    }
    out
}

/// Turns the ids of learned prefixes in a message body into links to their Linear issue. Run it
/// after [`crate::linkify`]: a typed address is a link by then and is left alone.
pub fn linkify_tickets(rt: &mut RichText, map: &TicketMap) {
    if map.is_empty() {
        return;
    }
    for b in &mut rt.blocks {
        match b {
            Block::Paragraph { spans, .. } => {
                *spans = linkify_ticket_spans(std::mem::take(spans), map)
            }
            Block::List { items, .. } => {
                for item in items {
                    *item = linkify_ticket_spans(std::mem::take(item), map);
                }
            }
            Block::Table(t) => {
                for cell in t.rows.iter_mut().flatten() {
                    cell.spans = linkify_ticket_spans(std::mem::take(&mut cell.spans), map);
                }
            }
            _ => {}
        }
    }
}

fn linkify_list(list: &mut RichList, map: &TicketMap) {
    for item in &mut list.items {
        item.spans = linkify_ticket_spans(std::mem::take(&mut item.spans), map);
        item.children.iter_mut().for_each(|c| linkify_list(c, map));
    }
}

/// [`linkify_tickets`] over a rich document (headings, quotes, lists, table cells).
pub fn linkify_tickets_doc(doc: &mut RichDoc, map: &TicketMap) {
    if map.is_empty() {
        return;
    }
    for b in &mut doc.blocks {
        match b {
            RichBlock::Paragraph(spans)
            | RichBlock::Quote(spans)
            | RichBlock::Heading { spans, .. } => {
                *spans = linkify_ticket_spans(std::mem::take(spans), map);
            }
            RichBlock::List(l) => linkify_list(l, map),
            RichBlock::Table(t) => {
                for cell in t.rows.iter_mut().flatten() {
                    cell.spans = linkify_ticket_spans(std::mem::take(&mut cell.spans), map);
                }
            }
            RichBlock::Code { .. } | RichBlock::Rule | RichBlock::Image { .. } => {}
        }
    }
}

/// Whether `text` is the id of a Linear `url` (`AGH-12` on `https://linear.app/x/issue/AGH-12/…`,
/// in any case): a link whose words are the ticket need no note after it saying where it goes.
pub fn is_ticket_link_text(text: &str, url: &str) -> bool {
    let Some(rest) = url.get(..8).filter(|s| s.eq_ignore_ascii_case("https://")) else {
        return false;
    };
    let rest = &url[rest.len()..];
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let mut parts = rest.split('/');
    let linear = parts
        .next()
        .is_some_and(|h| h.eq_ignore_ascii_case("linear.app"));
    let (_, issue, id) = (parts.next(), parts.next(), parts.next());
    linear && issue == Some("issue") && id.is_some_and(|id| id.eq_ignore_ascii_case(text.trim()))
}

/// Whether `text` is the id of a Linear issue link that is only that: `AGH-12` on
/// `https://linear.app/x/issue/AGH-12` (no title after the id, no query). Sending turns such an
/// id into this link again, so editing a sent message can show the id alone.
pub(crate) fn is_bare_ticket_link(text: &str, url: &str) -> bool {
    teaching_link(url).is_some()
        && url
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .is_some_and(|id| id.eq_ignore_ascii_case(text.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{linkify, links, parse_rich_html, parse_teams_html, plain_text};

    fn map(pairs: &[(&str, &str)]) -> TicketMap {
        let mut m = TicketMap::default();
        for (p, w) in pairs {
            assert!(m.learn(p, w));
        }
        m
    }

    fn body(html: &str, m: &TicketMap) -> RichText {
        let mut rt = parse_teams_html(html);
        linkify(&mut rt);
        linkify_tickets(&mut rt, m);
        rt
    }

    /// The `(text, link)` pairs of the first paragraph.
    fn spans(rt: &RichText) -> Vec<(String, Option<String>)> {
        match &rt.blocks[0] {
            Block::Paragraph { spans, .. } => spans
                .iter()
                .map(|s| (s.text.clone(), s.link.clone()))
                .collect(),
            other => panic!("not a paragraph: {other:?}"),
        }
    }

    fn url(ws: &str, id: &str) -> Option<String> {
        Some(format!("https://linear.app/{ws}/issue/{id}"))
    }

    // ---- teaching links ----

    fn taught(url: &str) -> Vec<(String, String)> {
        candidates(&parse_teams_html(&format!(
            "<p><a href=\"{url}\">x</a></p>"
        )))
    }

    fn pair(p: &str, w: &str) -> Vec<(String, String)> {
        vec![(p.to_string(), w.to_string())]
    }

    #[test]
    fn a_linear_issue_link_teaches_its_prefix_and_workspace() {
        let with_title = "https://linear.app/acme/issue/AGH-12/fix-login";
        assert_eq!(taught(with_title), pair("AGH", "acme"));
        assert_eq!(
            taught("https://linear.app/acme/issue/AGH-12"),
            pair("AGH", "acme")
        );
        assert_eq!(
            taught("https://linear.app/acme/issue/AGH-12/"),
            pair("AGH", "acme")
        );
        assert_eq!(
            taught("https://linear.app/acme/issue/agh-12/fix-login/"),
            pair("AGH", "acme")
        );
        assert_eq!(
            taught("https://linear.app/acme-labs/issue/P2P-7?x=1#c"),
            pair("P2P", "acme-labs")
        );
        assert_eq!(
            teaching_link("HTTPS://LINEAR.APP/acme/issue/AGH-1"),
            Some(("AGH".to_string(), "acme".to_string()))
        );
    }

    #[test]
    fn other_addresses_teach_nothing() {
        for bad in [
            "http://linear.app/acme/issue/AGH-12",
            "https://www.linear.app/acme/issue/AGH-12",
            "https://acme.linear.app/acme/issue/AGH-12",
            "https://linear.app.evil.example/acme/issue/AGH-12",
            "https://evil.example/linear.app/acme/issue/AGH-12",
            "https://linear.app@evil.example/acme/issue/AGH-12",
            "https://linear.app:8443/acme/issue/AGH-12",
            "https://linear.app/acme/project/AGH-12",
            "https://linear.app/acme/issue/AGH-12/title/more",
            "https://linear.app/acme/issue/AGH-",
            "https://linear.app/acme/issue/12",
            "https://linear.app/acme/issue/AGH-12345678",
            "https://linear.app/acme/issue/ABCDEFGHIJK-1",
            "https://linear.app/acme/issue/1AGH-1",
            "https://linear.app/ac%6De/issue/AGH-1",
            "https://linear.app/ac_me/issue/AGH-1",
            "https://linear.app//issue/AGH-1",
            "https://linear.app/issue/AGH-1",
            "https://linear.app/",
            "https://example.com/",
            "mailto:a@linear.app",
        ] {
            assert!(taught(bad).is_empty(), "{bad} must not teach");
        }
    }

    #[test]
    fn a_workspace_slug_is_at_most_64_characters() {
        let long = "a".repeat(64);
        assert_eq!(
            taught(&format!("https://linear.app/{long}/issue/AGH-1")),
            pair("AGH", &long)
        );
        assert!(taught(&format!("https://linear.app/{long}a/issue/AGH-1")).is_empty());
    }

    #[test]
    fn candidates_come_in_order_once_and_a_typed_link_teaches_too() {
        let mut rt = parse_teams_html(
            "<p>see https://linear.app/acme/issue/AGH-1 and <a href=\"https://linear.app/acme/issue/AGH-2\">x</a> \
             and <a href=\"https://linear.app/other/issue/PRO-3/t\">y</a></p>",
        );
        linkify(&mut rt);
        assert_eq!(
            candidates(&rt),
            vec![
                ("AGH".to_string(), "acme".to_string()),
                ("PRO".to_string(), "other".to_string())
            ]
        );
    }

    // ---- the map ----

    #[test]
    fn a_learned_prefix_resolves_and_an_unknown_one_does_not() {
        let m = map(&[("AGH", "acme")]);
        assert_eq!(m.resolve("AGH"), Some("acme"));
        assert_eq!(m.resolve("PRO"), None);
        assert!(!m.is_empty());
        assert!(TicketMap::default().is_empty());
    }

    #[test]
    fn two_workspaces_for_one_prefix_are_a_conflict_and_resolve_to_nothing() {
        let mut m = map(&[("AGH", "acme")]);
        assert!(m.learn("AGH", "acme-labs"));
        assert_eq!(m.resolve("AGH"), None);
        let rows = m.rows();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.conflict));
        // Removing one ends the conflict.
        assert!(m.remove("AGH", "acme-labs"));
        assert_eq!(m.resolve("AGH"), Some("acme"));
        assert!(m.rows().iter().all(|r| !r.conflict));
    }

    #[test]
    fn a_removed_pair_is_never_learned_again() {
        let mut m = map(&[("AGH", "acme")]);
        assert!(m.remove("AGH", "acme"));
        assert_eq!(m.resolve("AGH"), None);
        assert!(!m.learn("AGH", "acme"), "the same link teaches nothing");
        assert_eq!(m.resolve("AGH"), None);
        // Another workspace for the prefix is a new pair.
        assert!(m.learn("AGH", "other"));
        assert_eq!(m.resolve("AGH"), Some("other"));
        assert!(!m.remove("AGH", "acme"), "nothing left to remove");
    }

    #[test]
    fn the_revision_changes_only_when_an_answer_changes() {
        let mut m = TicketMap::default();
        assert_eq!(m.revision(), 0);
        m.learn("AGH", "acme");
        let first = m.revision();
        assert_ne!(first, 0, "a new link is a change");
        m.learn("AGH", "acme");
        m.learn("AGH", "acme");
        assert_eq!(m.revision(), first, "a count going up is not");
        m.learn("AGH", "acme-labs");
        assert_ne!(m.revision(), first, "a conflict starting is");
        let conflict = m.revision();
        m.learn("AGH", "third");
        assert_eq!(m.revision(), conflict, "a conflict getting bigger is not");
        m.remove("AGH", "third");
        m.remove("AGH", "acme-labs");
        assert_ne!(m.revision(), conflict, "a conflict ending is");
    }

    #[test]
    fn the_counts_show_in_the_rows() {
        let mut m = map(&[("AGH", "acme"), ("CPS", "acme")]);
        m.learn("AGH", "acme");
        m.learn("AGH", "acme");
        let rows = m.rows();
        assert_eq!(
            rows,
            vec![
                TicketRow {
                    prefix: "AGH".into(),
                    workspace: "acme".into(),
                    seen: 3,
                    conflict: false
                },
                TicketRow {
                    prefix: "CPS".into(),
                    workspace: "acme".into(),
                    seen: 1,
                    conflict: false
                },
            ]
        );
    }

    #[test]
    fn bad_prefixes_and_slugs_are_not_learned() {
        let mut m = TicketMap::default();
        assert!(!m.learn("agh", "acme"), "the prefix is upper case");
        assert!(!m.learn("AGH", "Acme"));
        assert!(!m.learn("AGH", ""));
        assert!(!m.learn("1AGH", "acme"));
        assert!(!m.learn("ABCDEFGHIJK", "acme"));
        assert!(m.is_empty());
    }

    #[test]
    fn the_map_is_capped() {
        let mut m = TicketMap::default();
        for i in 0..MAX_PREFIXES {
            assert!(m.learn(&format!("A{i}"), "acme"));
        }
        assert!(!m.learn("NEWONE", "acme"), "past 200 prefixes");
        assert_eq!(m.rows().len(), MAX_PREFIXES);
        // A known prefix still counts.
        assert!(m.learn("A0", "acme"));
        let mut m = TicketMap::default();
        for i in 0..MAX_WORKSPACES {
            assert!(m.learn("AGH", &format!("w{i}")));
        }
        assert!(!m.learn("AGH", "w9"), "past five workspaces");
    }

    #[test]
    fn the_map_survives_its_parts() {
        let mut m = map(&[("AGH", "acme"), ("OPS", "acme")]);
        m.learn("OPS", "acme-labs");
        m.learn("AGH", "acme");
        m.remove("OPS", "acme-labs");
        let again = TicketMap::from_parts(m.to_parts());
        assert_eq!(again.to_parts(), m.to_parts());
        assert_eq!(again.rows(), m.rows());
        assert_eq!(again.resolve("AGH"), Some("acme"));
        assert_eq!(again.resolve("OPS"), Some("acme"));
        // The removal is remembered.
        let mut again = again;
        assert!(!again.learn("OPS", "acme-labs"));
        assert_ne!(again.revision(), 0, "a loaded map is not the empty one");
    }

    #[test]
    fn damaged_parts_are_cleaned() {
        let m = TicketMap::from_parts(TicketParts {
            pairs: vec![
                ("AGH".into(), "acme".into(), 4),
                ("agh".into(), "acme".into(), 1),
                ("PRO".into(), "Bad Slug".into(), 1),
                ("AGH".into(), "acme".into(), 9),
                ("OPS".into(), "acme".into(), 0),
            ],
            removed: vec![("AGH".into(), "evil".into()), ("x".into(), "y".into())],
        });
        assert_eq!(m.rows().len(), 2);
        assert_eq!(m.rows()[0].seen, 4);
        assert_eq!(m.rows()[1].seen, 1, "a zero count counts once");
        assert_eq!(
            m.to_parts().removed,
            vec![("AGH".to_string(), "evil".to_string())]
        );
    }

    // ---- the id pass ----

    #[test]
    fn a_learned_id_becomes_a_link_and_keeps_its_text() {
        let m = map(&[("AGH", "acme")]);
        let rt = body("<p>خلصت AGH-340 ومستني review</p>", &m);
        assert_eq!(
            spans(&rt),
            vec![
                ("خلصت ".to_string(), None),
                ("AGH-340".to_string(), url("acme", "AGH-340")),
                (" ومستني review".to_string(), None),
            ]
        );
        assert_eq!(plain_text(&rt), "خلصت AGH-340 ومستني review");
        assert_eq!(links(&rt), vec!["https://linear.app/acme/issue/AGH-340"]);
    }

    #[test]
    fn an_unknown_prefix_stays_plain() {
        let m = map(&[("AGH", "acme")]);
        for html in [
            "<p>PRO-9 is blocked</p>",
            "<p>UTF-8 and SHA-256, ISO-27001, COVID-19</p>",
        ] {
            let rt = body(html, &m);
            assert_eq!(spans(&rt).len(), 1, "{html}");
            assert!(links(&rt).is_empty(), "{html}");
        }
    }

    #[test]
    fn a_conflicting_prefix_stays_plain() {
        let mut m = map(&[("AGH", "acme")]);
        m.learn("AGH", "acme-labs");
        let rt = body("<p>AGH-5</p>", &m);
        assert!(links(&rt).is_empty());
    }

    #[test]
    fn any_case_matches_and_the_link_is_upper_case() {
        let m = map(&[("AGH", "acme")]);
        let rt = body("<p>agh-12 still failing, Agh-13 too</p>", &m);
        assert_eq!(
            links(&rt),
            vec![
                "https://linear.app/acme/issue/AGH-12",
                "https://linear.app/acme/issue/AGH-13"
            ]
        );
        assert_eq!(spans(&rt)[0].0, "agh-12", "the text stays as typed");
    }

    #[test]
    fn ids_in_the_middle_of_words_paths_and_numbers_stay_plain() {
        let m = map(&[("AGH", "acme")]);
        for text in [
            "XAGH-1",
            "AGH-1abc",
            "AGH-12345678",
            "v1.AGH-1",
            "AGH-1.5",
            "AGH-1.txt",
            "a/AGH-1",
            "AGH-1/x",
            "AGH-1-2",
            "AGH-1_x",
            "_AGH-1",
            "-AGH-1",
            "me@AGH-1",
            "ABCDEFGHIJKAGH-1",
            "ABCDEFGHIJK-1",
            "AGH--1",
            "AGH-",
            "AGH 1",
        ] {
            let rt = body(&format!("<p>{text}</p>"), &m);
            assert!(links(&rt).is_empty(), "{text} must stay plain");
        }
    }

    #[test]
    fn punctuation_and_other_scripts_are_boundaries() {
        let m = map(&[("AGH", "acme")]);
        for text in [
            "(AGH-1)",
            "AGH-1.",
            "AGH-1,",
            "AGH-1!",
            "\"AGH-1\"",
            "#AGH-1",
            "[AGH-1]",
            "AGH-1:",
            "ticket:AGH-1",
            "خلصتAGH-1",
            "AGH-1ده",
            "(AGH-1)،",
            "AGH-1؟",
        ] {
            let rt = body(&format!("<p>{text}</p>"), &m);
            assert_eq!(links(&rt).len(), 1, "{text} is a link");
        }
    }

    #[test]
    fn several_ids_in_one_line_each_become_a_link() {
        let m = map(&[("AGH", "acme"), ("CPS", "acme")]);
        let rt = body("<p>AGH-1, CPS-2 and AGH-3.</p>", &m);
        assert_eq!(
            links(&rt),
            vec![
                "https://linear.app/acme/issue/AGH-1",
                "https://linear.app/acme/issue/CPS-2",
                "https://linear.app/acme/issue/AGH-3"
            ]
        );
    }

    #[test]
    fn code_links_mentions_and_urls_are_left_alone() {
        let m = map(&[("AGH", "acme")]);
        let rt = body("<p>see <code>AGH-5</code></p>", &m);
        assert!(links(&rt).is_empty(), "inline code");
        let rt = body("<pre>AGH-5</pre>", &m);
        assert!(links(&rt).is_empty(), "a code block");
        let rt = body("<p><a href=\"https://example.com/x\">AGH-5</a></p>", &m);
        assert_eq!(
            links(&rt),
            vec!["https://example.com/x"],
            "a link keeps its target"
        );
        let rt = body(
            "<p>https://github.com/x/y/pull/AGH-5 and https://github.com/x/AGH-6</p>",
            &m,
        );
        assert_eq!(
            links(&rt),
            vec![
                "https://github.com/x/y/pull/AGH-5",
                "https://github.com/x/AGH-6"
            ],
            "an id inside an address stays part of it"
        );
        let rt = body(
            "<p><span itemtype=\"http://schema.skype.com/Mention\" itemid=\"0\">AGH-5</span></p>",
            &m,
        );
        assert!(links(&rt).is_empty(), "a mention");
    }

    #[test]
    fn a_word_in_a_neighbouring_span_cuts_the_id_too() {
        let m = map(&[("AGH", "acme")]);
        let rt = body("<p><b>X</b>AGH-1 and <i>AGH-2</i>y</p>", &m);
        assert!(links(&rt).is_empty());
        let rt = body("<p><b>AGH-1</b> and <i>AGH-2</i>.</p>", &m);
        assert_eq!(links(&rt).len(), 2, "a styled id keeps its style and links");
        match &rt.blocks[0] {
            Block::Paragraph { spans, .. } => {
                assert!(spans[0].style.bold && spans[0].link.is_some());
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_link_sent_with_the_id_as_its_words_is_left_as_it_is() {
        // What an AI draft writes: [AGH-12](https://…).
        let m = map(&[("AGH", "other")]);
        let rt = body(
            "<p><a href=\"https://linear.app/acme/issue/AGH-12\">AGH-12</a></p>",
            &m,
        );
        assert_eq!(links(&rt), vec!["https://linear.app/acme/issue/AGH-12"]);
    }

    #[test]
    fn lists_and_table_cells_and_the_rich_document_get_links_too() {
        let m = map(&[("AGH", "acme")]);
        let rt = body("<ul><li>AGH-1</li><li>none</li></ul>", &m);
        assert_eq!(links(&rt).len(), 1);
        let rt = body("<table><tr><td>AGH-2</td><td>x</td></tr></table>", &m);
        assert_eq!(links(&rt).len(), 1);
        let mut doc = parse_rich_html(
            "<h2>AGH-3</h2><ul><li>x<ul><li>AGH-5</li></ul></li></ul><pre>AGH-6</pre><p>AGH-7</p>",
        );
        linkify_tickets_doc(&mut doc, &m);
        fn collect(spans: &[Span], found: &mut Vec<String>) {
            found.extend(spans.iter().filter_map(|s| s.link.clone()));
        }
        fn walk(l: &RichList, found: &mut Vec<String>) {
            for i in &l.items {
                collect(&i.spans, found);
                for c in &i.children {
                    walk(c, found);
                }
            }
        }
        let mut found = Vec::new();
        for b in &doc.blocks {
            match b {
                RichBlock::Paragraph(s) | RichBlock::Heading { spans: s, .. } => {
                    collect(s, &mut found);
                }
                RichBlock::List(l) => walk(l, &mut found),
                _ => {}
            }
        }
        assert_eq!(
            found,
            vec![
                "https://linear.app/acme/issue/AGH-3",
                "https://linear.app/acme/issue/AGH-5",
                "https://linear.app/acme/issue/AGH-7"
            ]
        );
    }

    /// The id is one left-to-right run inside a right-to-left line (`123-AGH` would be a
    /// reversed id): a number after letters takes their direction (UAX #9, rule W7), and the
    /// hyphen between them with it.
    #[test]
    fn an_id_in_an_arabic_line_keeps_its_left_to_right_order() {
        use unicode_bidi::{BidiInfo, Level};
        for (text, id) in [
            ("خلصت AGH-340 ومستني review", "AGH-340"),
            ("ممكن تبص على agh-12", "agh-12"),
            ("AGH-7 اتقفلت", "AGH-7"),
            ("(AGH-7) اتقفلت، وكمان CPS-12.", "CPS-12"),
        ] {
            let info = BidiInfo::new(text, Some(Level::rtl()));
            let para = &info.paragraphs[0];
            let shown = info.reorder_line(para, para.range.clone());
            assert!(shown.contains(id), "{text} is drawn as {shown}");
        }
    }

    #[test]
    fn an_empty_map_changes_nothing() {
        let rt = body("<p>AGH-1</p>", &TicketMap::default());
        assert!(links(&rt).is_empty());
    }

    #[test]
    fn the_words_of_a_ticket_link_are_known() {
        let u = "https://linear.app/acme/issue/AGH-12/fix-login";
        assert!(is_ticket_link_text("AGH-12", u));
        assert!(is_ticket_link_text("agh-12", u));
        assert!(!is_ticket_link_text("AGH-13", u));
        assert!(!is_ticket_link_text(
            "AGH-12",
            "https://example.com/acme/issue/AGH-12"
        ));
        assert!(!is_ticket_link_text(
            "AGH-12",
            "https://linear.app/acme/project/AGH-12"
        ));
    }
}
