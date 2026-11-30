//! Compact plain text for the model: one line per chat, message, person or event, with the ids
//! the other tools take. Times are UTC.

use crate::gateway::images_of;
use teams_proto::cards::split_voice;
use teams_proto::model::{Conversation, ConversationKind, Message};

/// The longest message body a tool returns, in characters.
pub const MAX_BODY: usize = 4_000;

/// Said after the attachments of a message in a conversation whose attachments the AI may not
/// open, so it does not try.
pub const ATTACHMENTS_NOT_SHARED: &str = "(attachments not shared with AI)";

/// A short name for a kind of conversation, as the tools print it. Informational: access never
/// depends on the kind.
pub fn kind_name(k: ConversationKind) -> &'static str {
    match k {
        ConversationKind::OneOnOne => "1:1 chat",
        ConversationKind::Group => "group chat",
        ConversationKind::Meeting => "meeting chat",
        ConversationKind::Notes => "your own notes",
        ConversationKind::Channel => "channel",
        ConversationKind::Other => "other",
    }
}

/// `2026-11-21T09:30Z`.
pub fn iso_minute(ms: i64) -> String {
    let full = calendar::format_iso_ms(ms);
    // `YYYY-MM-DDTHH:MM:SS.mmmZ` -> `YYYY-MM-DDTHH:MMZ`
    match full.get(..16) {
        Some(head) => format!("{head}Z"),
        None => full,
    }
}

/// `s` cut to `max` characters, with `…` when something was cut.
pub fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>())
    }
}

/// `s` on one line (control characters, line breaks too, become spaces), trimmed and cut to
/// `max` characters: for names written by other people that go into a label.
pub fn one_line(s: &str, max: usize) -> String {
    let flat: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    clip(flat.trim(), max)
}

/// The text of a Teams HTML body.
pub fn plain(html: &str) -> String {
    render::plain_text(&render::parse_teams_html(html))
        .trim()
        .to_string()
}

/// True when the chat has messages from others after the read horizon, or was marked unread.
pub fn is_unread(c: &Conversation, self_mri: &str) -> bool {
    if c.unread_bookmark.is_some() {
        return true;
    }
    c.last_message.as_ref().is_some_and(|m| {
        m.sender_mri != self_mri && m.is_chat_content() && m.compose_ms > c.read_horizon_ms
    })
}

/// `id | kind | title | unread | last activity | last message`.
pub fn chat_line(c: &Conversation, self_mri: &str) -> String {
    let title = c
        .topic
        .as_deref()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or("(no title)");
    let last = c
        .last_message
        .as_ref()
        .filter(|m| m.is_chat_content())
        .map(|m| {
            let who = if m.sender_mri == self_mri {
                "you"
            } else {
                m.sender_name.as_str()
            };
            format!(
                "{who}: {}",
                clip(&plain(&m.content).replace('\n', " "), 120)
            )
        })
        .unwrap_or_default();
    format!(
        "{} | {} | {} | {} | {} | {}",
        c.id,
        kind_name(c.kind),
        title,
        if is_unread(c, self_mri) {
            "unread"
        } else {
            "read"
        },
        iso_minute(c.last_activity_ms),
        last
    )
}

/// The attachments of a message, numbered from 1 per kind as `read_attachment` takes them:
/// `files: 1) plan.pdf (pdf)  images: 1) 800x600 2) image  voice: 1) 0:23`. When `shared` is
/// false (the conversation's attachments switch is off, or it is a channel) the same list ends
/// with [`ATTACHMENTS_NOT_SHARED`]. `None` for a message with no attachment.
pub fn attachments_text(m: &Message, shared: bool) -> Option<String> {
    fn numbered(label: &str, items: Vec<String>) -> Option<String> {
        if items.is_empty() {
            return None;
        }
        let list: Vec<String> = items
            .iter()
            .enumerate()
            .map(|(i, s)| format!("{}) {s}", i + 1))
            .collect();
        Some(format!("{label}: {}", list.join(" ")))
    }
    let files = m
        .files
        .iter()
        .map(|f| {
            let name = one_line(&f.name, 120);
            let kind = one_line(&f.file_type, 20);
            if kind.is_empty() {
                name
            } else {
                format!("{name} ({kind})")
            }
        })
        .collect();
    let images = images_of(m)
        .iter()
        .map(|i| match i.size() {
            Some((w, h)) => format!("{w}x{h}"),
            None => "image".to_string(),
        })
        .collect();
    let voice = split_voice(&m.content)
        .map(|(_, clips)| clips)
        .unwrap_or_default()
        .iter()
        .map(|c| match c.duration_ms / 1000 {
            0 => "voice message".to_string(),
            s => format!("{}:{:02}", s / 60, s % 60),
        })
        .collect();
    let parts: Vec<String> = [
        numbered("files", files),
        numbered("images", images),
        numbered("voice", voice),
    ]
    .into_iter()
    .flatten()
    .collect();
    if parts.is_empty() {
        return None;
    }
    let mut out = parts.join("  ");
    if !shared {
        out.push(' ');
        out.push_str(ATTACHMENTS_NOT_SHARED);
    }
    Some(out)
}

/// `[time] Sender (message id, sender id) [edited] [deleted]: text  reactions  attachments`, the
/// attachments as [`attachments_text`] numbers them.
pub fn message_line(m: &Message, self_mri: &str, attachments_shared: bool) -> String {
    let who = if m.sender_mri == self_mri {
        "You".to_string()
    } else {
        m.sender_name.clone()
    };
    let mut flags = String::new();
    if m.edited_ms.is_some() {
        flags.push_str(" [edited]");
    }
    if m.deleted {
        flags.push_str(" [deleted]");
    }
    let mut out = format!(
        "[{}] {} (message {}, sender {}){}: {}",
        iso_minute(m.compose_ms),
        who,
        m.id,
        m.sender_mri,
        flags,
        clip(&plain(&m.content), MAX_BODY)
    );
    if !m.reactions.is_empty() {
        let r: Vec<String> = m
            .reactions
            .iter()
            .map(|r| format!("{}×{}", r.key, r.users.len()))
            .collect();
        out.push_str(&format!("  reactions: {}", r.join(" ")));
    }
    if let Some(a) = attachments_text(m, attachments_shared) {
        out.push_str("  ");
        out.push_str(&a);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(sender: &str, html: &str, at: i64) -> Message {
        Message {
            id: "1700000000000".into(),
            conversation_id: "19:abc@thread.v2".into(),
            parent_id: None,
            sender_mri: sender.into(),
            sender_name: "Sam Example".into(),
            compose_ms: at,
            edited_ms: None,
            deleted: false,
            message_type: "RichText/Html".into(),
            content: html.into(),
            client_message_id: None,
            reactions: vec![],
            files: vec![],
            subject: None,
            mentions: vec![],
            card: None,
            importance: Default::default(),
            announcement: None,
            language_stamp: None,
            links: vec![],
        }
    }

    fn chat(last: Option<Message>, horizon: i64) -> Conversation {
        Conversation {
            id: "19:abc@thread.v2".into(),
            kind: ConversationKind::Group,
            topic: Some("Release".into()),
            last_message: last,
            read_horizon_ms: horizon,
            last_activity_ms: 60_000,
            unread_bookmark: None,
        }
    }

    #[test]
    fn times_are_utc_to_the_minute() {
        assert_eq!(iso_minute(0), "1970-01-01T00:00Z");
        assert_eq!(iso_minute(90_061_000), "1970-01-02T01:01Z");
    }

    #[test]
    fn long_text_is_clipped_by_characters() {
        assert_eq!(clip("abc", 3), "abc");
        assert_eq!(clip("مرحبا بكم", 5), "مرحبا…");
    }

    #[test]
    fn a_message_reads_as_one_line_with_its_ids() {
        let m = msg("8:orgid:other", "<p>Ship it <b>today</b></p>", 0);
        let line = message_line(&m, "8:orgid:me", false);
        assert_eq!(
            line,
            "[1970-01-01T00:00Z] Sam Example (message 1700000000000, sender 8:orgid:other): Ship it today"
        );
        let mine = message_line(&msg("8:orgid:me", "<p>ok</p>", 0), "8:orgid:me", false);
        assert!(mine.contains("] You (message"));
    }

    /// A message with two files, three images (one not on AMS) and a voice message.
    fn with_attachments() -> Message {
        let mut m = msg(
            "8:orgid:other",
            concat!(
                r#"<p>look</p><img src="https://eu-api.asm.skype.com/v1/objects/0-weu-d1-aaaaaaaa/views/imgo" width="800" height="600">"#,
                r#"<img src="https://example.com/x.png">"#,
                r#"<img src="https://eu-api.asm.skype.com/v1/objects/0-weu-d1-bbbbbbbb/views/imgo" width="40" height="30" title="chart">"#,
                "<p><b>🎤 Voice message · 0:23</b></p><p><a href=\"kelma-media:https://us-api.asm.skype.com/v1/objects/0-x/views/audio\">▶ Play</a></p>",
            ),
            0,
        );
        m.files = vec![
            teams_proto::model::FileRef {
                name: "plan.pdf".into(),
                url: "https://contoso.sharepoint.com/plan.pdf".into(),
                file_type: "pdf".into(),
            },
            teams_proto::model::FileRef {
                name: "notes\nsecond line".into(),
                url: "https://contoso.sharepoint.com/notes".into(),
                file_type: String::new(),
            },
        ];
        m
    }

    #[test]
    fn attachments_are_numbered_per_kind_in_order() {
        let m = with_attachments();
        assert_eq!(
            attachments_text(&m, true).unwrap(),
            "files: 1) plan.pdf (pdf) 2) notes second line  images: 1) 800x600 2) image 3) 40x30  voice: 1) 0:23"
        );
        let line = message_line(&m, "8:orgid:me", true);
        assert!(
            line.ends_with("  files: 1) plan.pdf (pdf) 2) notes second line  images: 1) 800x600 2) image 3) 40x30  voice: 1) 0:23"),
            "{line}"
        );
    }

    #[test]
    fn without_the_switch_the_same_list_says_it_is_not_shared() {
        let m = with_attachments();
        let shared = attachments_text(&m, true).unwrap();
        assert_eq!(
            attachments_text(&m, false).unwrap(),
            format!("{shared} (attachments not shared with AI)")
        );
    }

    #[test]
    fn a_message_without_attachments_lists_none_whatever_the_switch() {
        let m = msg("8:orgid:other", "<p>plain text</p>", 0);
        assert_eq!(attachments_text(&m, true), None);
        assert_eq!(attachments_text(&m, false), None);
        assert!(!message_line(&m, "8:orgid:me", false).contains("not shared"));
    }

    #[test]
    fn a_voice_message_without_a_length_is_still_listed() {
        let m = msg(
            "8:orgid:other",
            "<p><b>🎤 Voice message</b></p><p><a href=\"kelma-media:https://us-api.asm.skype.com/v1/objects/0-x/views/audio\">▶ Play</a></p>",
            0,
        );
        assert_eq!(
            attachments_text(&m, true).unwrap(),
            "voice: 1) voice message"
        );
    }

    #[test]
    fn a_label_is_one_line_and_clipped() {
        assert_eq!(one_line("  a\nb\tc\u{7}d  ", 20), "a b c d");
        assert_eq!(one_line("abcdef", 3), "abc…");
    }

    #[test]
    fn unread_means_someone_else_wrote_after_the_horizon() {
        let other = msg("8:orgid:other", "<p>hi</p>", 50_000);
        assert!(is_unread(&chat(Some(other.clone()), 10_000), "8:orgid:me"));
        assert!(!is_unread(&chat(Some(other), 60_000), "8:orgid:me"));
        let mine = msg("8:orgid:me", "<p>hi</p>", 50_000);
        assert!(!is_unread(&chat(Some(mine), 10_000), "8:orgid:me"));
        let mut marked = chat(None, 0);
        marked.unread_bookmark = Some(1);
        assert!(is_unread(&marked, "8:orgid:me"));
    }

    #[test]
    fn a_chat_line_has_id_kind_title_and_state() {
        let line = chat_line(
            &chat(Some(msg("8:orgid:other", "<p>hi</p>", 50_000)), 0),
            "8:orgid:me",
        );
        assert_eq!(
            line,
            "19:abc@thread.v2 | group chat | Release | unread | 1970-01-01T00:01Z | Sam Example: hi"
        );
    }
}
