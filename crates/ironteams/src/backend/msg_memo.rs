//! A bounded memo of the costly, pure part of building a message row (`Engine::build_msgs`): the
//! JSON of its properties, the HTML parse, linkify, the Markdown body and the voice and video
//! clips split out of it. A chat view is rebuilt on every dirty mark (a new message, a reaction,
//! an avatar or an image that arrived): the rows that did not change come from here.
//!
//! Only what depends on the row's own text is kept. Pictures (avatars, inline images, link
//! thumbnails), names, presence, translations' state, pins and the marks of the view are read
//! again on every build, so their arrival shows without parsing anything.

use crate::data::LoopData;
use crate::markdown::{Rendered, render_blocks};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use store::MessageRow;
use teams_proto::cards::VoiceClip;
use teams_proto::video_clip::VideoClip;

/// Rows kept: several chats' worth of pages.
pub(super) const CAPACITY: usize = 2000;

/// What a row's text parses into.
pub(super) struct Parsed {
    /// The stored properties (`reactions_json`): reactions, files, cards, mentions.
    pub props: Value,
    /// The voice messages split out of the HTML.
    pub voices: Vec<VoiceClip>,
    /// The video clips split out of the HTML.
    pub videos: Vec<VideoClip>,
    /// Every link in the text, typed ones included.
    pub urls: Vec<String>,
    pub joins: Vec<String>,
    pub loops: Vec<LoopData>,
    /// The body as the bubble draws it.
    pub body: Rendered,
}

/// The version of a row as parsed: a hash of everything `parse` reads (the HTML shown, which is
/// the translation while one is shown, and the properties) and of the edit and delete marks.
pub(super) fn version(r: &MessageRow, html: &str) -> u64 {
    let mut h = DefaultHasher::new();
    html.hash(&mut h);
    r.reactions_json.hash(&mut h);
    r.edited_ms.hash(&mut h);
    r.deleted.hash(&mut h);
    h.finish()
}

/// Whether a row's HTML holds a voice message or a video clip. Teams lets neither be edited: what
/// the editor would show is only the fallback text of the card.
pub(super) fn has_clip(html: &str) -> bool {
    teams_proto::cards::split_voice(html).is_some()
        || teams_proto::video_clip::split_video(html).is_some()
}

/// What a row's version takes from the learned ticket map: a number that changes whenever the
/// answer for some prefix does (`TicketMap::revision`), so every row is parsed again once.
pub(super) fn tickets_version(tickets: &render::TicketMap) -> u64 {
    tickets.revision().wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

/// Parses a row's text: `html` (the shown HTML), `props_json` (its properties) and the ticket
/// ids `tickets` knows, which become links to their Linear issue.
pub(super) fn parse(html: &str, props_json: &str, tickets: &render::TicketMap) -> Parsed {
    let props: Value = serde_json::from_str(props_json).unwrap_or_else(|_| json!({}));
    // Voice messages are drawn as players: their "▶ Play" link leaves the text.
    let split = teams_proto::cards::split_voice(html);
    let (html, voices) = match split {
        Some((rest, clips)) => (rest, clips),
        None => (html.to_string(), Vec::new()),
    };
    // Video clips are drawn as clip cards: their tags and "▶ Play" links leave the text.
    let (html, videos) = match teams_proto::video_clip::split_video(&html) {
        Some((rest, clips)) => (rest, clips),
        None => (html, Vec::new()),
    };
    let mut rich = render::parse_teams_html(&html);
    // A URL typed or pasted as plain text is a link too.
    render::linkify(&mut rich);
    // A ticket id of a learned prefix is a link too, to its issue in Linear (after the URLs, so
    // an id inside an address stays part of it).
    render::linkify_tickets(&mut rich, tickets);
    let urls = render::links(&rich);
    let joins: Vec<String> = urls
        .iter()
        .filter(|u| render::is_meeting_link(u))
        .cloned()
        .collect();
    let loops: Vec<LoopData> = urls
        .iter()
        .filter(|u| render::is_loop_link(u))
        .map(|u| LoopData {
            url: u.clone(),
            title: render::loop_title(u),
        })
        .collect();
    // A mention of a person is a link to their profile card (after `urls`: it is no web link).
    let people = crate::markdown::mention_people(&props);
    crate::markdown::link_mentions(&mut rich, &people);
    let mut body = render_blocks(&rich);
    // Headings, tables and colors (the plan's 5.4): the richer model draws the body.
    crate::markdown::upgrade_rich_people(&mut body, &html, &people, tickets);
    Parsed {
        props,
        voices,
        videos,
        urls,
        joins,
        loops,
        body,
    }
}

/// The parsed rows by message id, each with the version it was parsed at. When full, the row
/// parsed first is dropped.
pub(super) struct MsgMemo {
    rows: HashMap<String, (u64, Arc<Parsed>)>,
    order: VecDeque<String>,
    capacity: usize,
}

impl Default for MsgMemo {
    fn default() -> Self {
        Self::with_capacity(CAPACITY)
    }
}

impl MsgMemo {
    pub(super) fn with_capacity(capacity: usize) -> Self {
        Self {
            rows: HashMap::new(),
            order: VecDeque::new(),
            capacity,
        }
    }

    /// The row `id` as parsed at `version`; `None` when it was not, or at another version.
    pub(super) fn get(&self, id: &str, version: u64) -> Option<Arc<Parsed>> {
        self.rows
            .get(id)
            .filter(|(v, _)| *v == version)
            .map(|(_, p)| p.clone())
    }

    /// Keeps `parsed` as the row `id` at `version`, in place of an older version.
    pub(super) fn insert(&mut self, id: &str, version: u64, parsed: Arc<Parsed>) {
        if let Some(slot) = self.rows.get_mut(id) {
            *slot = (version, parsed);
            return;
        }
        self.rows.insert(id.to_string(), (version, parsed));
        self.order.push_back(id.to_string());
        while self.order.len() > self.capacity {
            if let Some(old) = self.order.pop_front() {
                self.rows.remove(&old);
            }
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.rows.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, html: &str) -> MessageRow {
        MessageRow {
            id: id.into(),
            conversation_id: "19:a@thread.v2".into(),
            parent_id: None,
            sender_mri: "8:orgid:x".into(),
            sender_name: "X".into(),
            compose_ms: 1,
            edited_ms: None,
            deleted: false,
            message_type: "RichText/Html".into(),
            content_html: html.into(),
            client_message_id: None,
            reactions_json: "{}".into(),
        }
    }

    /// The memo's view of a build: the kept parse when the version matches, else a new one.
    fn lookup(memo: &mut MsgMemo, r: &MessageRow, parses: &mut usize) -> Arc<Parsed> {
        let v = version(r, &r.content_html);
        if let Some(p) = memo.get(&r.id, v) {
            return p;
        }
        *parses += 1;
        let p = Arc::new(parse(
            &r.content_html,
            &r.reactions_json,
            &render::TicketMap::default(),
        ));
        memo.insert(&r.id, v, p.clone());
        p
    }

    #[test]
    fn an_unchanged_row_is_parsed_once() {
        let mut memo = MsgMemo::default();
        let mut parses = 0;
        let r = row("1", "<p>hello <b>there</b></p>");
        let a = lookup(&mut memo, &r, &mut parses);
        let b = lookup(&mut memo, &r.clone(), &mut parses);
        assert_eq!(parses, 1);
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(a.body.plain, "hello there");
    }

    #[test]
    fn an_edit_in_place_is_parsed_again() {
        let mut memo = MsgMemo::default();
        let mut parses = 0;
        let mut r = row("1", "<p>before</p>");
        lookup(&mut memo, &r, &mut parses);
        r.content_html = "<p>after https://example.com</p>".into();
        r.edited_ms = Some(2);
        let p = lookup(&mut memo, &r, &mut parses);
        assert_eq!(parses, 2);
        assert_eq!(p.body.plain, "after https://example.com");
        assert_eq!(p.urls, ["https://example.com"]);
        // The new version replaced the old one.
        assert_eq!(memo.len(), 1);
    }

    #[test]
    fn a_reaction_is_parsed_again() {
        let mut memo = MsgMemo::default();
        let mut parses = 0;
        let mut r = row("1", "<p>hi</p>");
        assert!(lookup(&mut memo, &r, &mut parses).props.get("r").is_none());
        r.reactions_json = r#"{"r":[{"key":"like","users":["8:orgid:y"]}]}"#.into();
        let p = lookup(&mut memo, &r, &mut parses);
        assert_eq!(parses, 2);
        assert_eq!(p.props["r"][0]["key"], "like");
    }

    #[test]
    fn a_mention_of_a_person_links_to_their_card_and_is_no_web_link() {
        let p = parse(
            r#"<p><span itemscope itemtype="http://schema.skype.com/Mention" itemid="0">Sara</span> and the <span itemscope itemtype="http://schema.skype.com/Mention" itemid="1">General</span> channel</p>"#,
            r#"{"m":[{"itemid":0,"mri":"8:orgid:00000000-0000-0000-0000-000000000001","mentionType":"person"},{"itemid":1,"mri":"19:abc@thread.tacv2","mentionType":"channel"}]}"#,
            &render::TicketMap::default(),
        );
        let md = &p.body.markdown;
        assert!(
            md.contains("](kelma-person:8:orgid:00000000-0000-0000-0000-000000000001)"),
            "{md}"
        );
        assert_eq!(md.matches("](").count(), 1, "a channel has no card: {md}");
        assert!(p.urls.is_empty(), "{:?}", p.urls);
    }

    fn acme() -> render::TicketMap {
        let mut m = render::TicketMap::default();
        m.learn("AGH", "acme");
        m
    }

    #[test]
    fn a_learned_ticket_id_is_a_link_and_shows_in_the_urls() {
        let p = parse("<p>خلصت AGH-340 ومستني</p>", "{}", &acme());
        assert_eq!(p.urls, ["https://linear.app/acme/issue/AGH-340"]);
        assert!(
            p.body
                .markdown
                .contains("[AGH-340](https://linear.app/acme/issue/AGH-340)"),
            "{}",
            p.body.markdown
        );
        assert_eq!(
            p.body.plain, "خلصت AGH-340 ومستني",
            "the words stay as typed"
        );
        assert!(p.joins.is_empty() && p.loops.is_empty());
    }

    #[test]
    fn ticket_ids_in_code_or_of_unknown_prefixes_stay_plain() {
        let p = parse(
            "<p>UTF-8, PRO-9 and <code>AGH-5</code> and https://example.com/AGH-6</p>",
            "{}",
            &acme(),
        );
        assert_eq!(p.urls, ["https://example.com/AGH-6"]);
    }

    #[test]
    fn a_new_ticket_map_is_a_new_version_of_every_row() {
        let empty = render::TicketMap::default();
        assert_eq!(tickets_version(&empty), 0, "no map changes no version");
        assert_ne!(tickets_version(&acme()), tickets_version(&empty));
        let mut more = acme();
        more.learn("AGH", "acme");
        assert_eq!(
            tickets_version(&more),
            tickets_version(&acme()),
            "a count going up does not"
        );
    }

    #[test]
    fn a_delete_is_parsed_again() {
        let mut memo = MsgMemo::default();
        let mut parses = 0;
        let mut r = row("1", "<p>gone soon</p>");
        lookup(&mut memo, &r, &mut parses);
        // A delete that kept the text still counts as a new version.
        r.deleted = true;
        lookup(&mut memo, &r, &mut parses);
        assert_eq!(parses, 2);
        r.content_html.clear();
        let p = lookup(&mut memo, &r, &mut parses);
        assert_eq!(parses, 3);
        assert_eq!(p.body.plain, "");
    }

    #[test]
    fn a_shown_translation_is_a_version_of_its_own() {
        let r = row("1", "<p>hola</p>");
        assert_ne!(version(&r, &r.content_html), version(&r, "<p>hello</p>"));
        assert_eq!(
            version(&r, "<p>hello</p>"),
            version(&r.clone(), "<p>hello</p>")
        );
    }

    #[test]
    fn the_row_parsed_first_leaves_when_full() {
        let mut memo = MsgMemo::with_capacity(2);
        let mut parses = 0;
        let (a, b, c) = (row("a", "a"), row("b", "b"), row("c", "c"));
        lookup(&mut memo, &a, &mut parses);
        lookup(&mut memo, &b, &mut parses);
        // A new version of `a` keeps its place: it is still the oldest.
        let mut a2 = a.clone();
        a2.content_html = "a2".into();
        lookup(&mut memo, &a2, &mut parses);
        lookup(&mut memo, &c, &mut parses);
        assert_eq!(memo.len(), 2);
        assert!(memo.get("a", version(&a2, "a2")).is_none());
        assert!(memo.get("b", version(&b, "b")).is_some());
        assert!(memo.get("c", version(&c, "c")).is_some());
    }

    #[test]
    fn voice_and_video_parts_leave_the_text() {
        let html = r#"<p>clip</p><video src="https://x.example/v.mp4"></video>"#;
        let direct = parse(html, "{}", &render::TicketMap::default());
        // Whatever the splitters take out, the memo keeps the same as a fresh parse would give.
        let mut memo = MsgMemo::default();
        let mut parses = 0;
        let r = row("1", html);
        let kept = lookup(&mut memo, &r, &mut parses);
        assert_eq!(kept.body, direct.body);
        assert_eq!(kept.videos, direct.videos);
        assert_eq!(kept.voices, direct.voices);
    }

    #[test]
    fn a_voice_message_or_a_video_clip_is_a_clip_and_text_is_not() {
        let voice = r#"<p><b>🎤 Voice message · 0:13</b></p><p><a href="kelma-media:https://x.example/v1/objects/0-a/views/audio">▶ Play</a></p>"#;
        let clip = r#"<p><b>🎬 Video · 0:05</b></p><p><a href="kelma-media:https://x.example/v1/objects/0-b/views/video">▶ Play</a></p>"#;
        assert!(has_clip(voice));
        assert!(has_clip(clip));
        assert!(!has_clip("<p>just words</p>"));
    }
}
