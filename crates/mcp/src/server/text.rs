//! Compact plain text for the model: one line per chat, message, person or event, with the ids
//! the other tools take. Times are UTC.

use crate::gateway::{MeetingTranscript, VoiceText, images_of};
use std::collections::HashSet;
use teams_proto::cards::split_voice;
use teams_proto::images::ImageHost;
use teams_proto::meeting_events::{MeetingEvent, RecordingState, parse_meeting_event};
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
    // The gateway puts the other person's name in a 1:1 chat's topic; when none is known the
    // kind says what it is.
    let title = c
        .topic
        .as_deref()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or(if c.kind == ConversationKind::OneOnOne {
            "1:1 chat"
        } else {
            "(no title)"
        });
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
            format!("{who}: {}", clip(&preview_text(m).replace('\n', " "), 120))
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
    let pictures = images_of(m);
    let files = m
        .files
        .iter()
        .map(|f| {
            let name = one_line(&f.name, 120);
            let kind = one_line(&f.file_type, 20);
            let mut item = if kind.is_empty() {
                name
            } else {
                format!("{name} ({kind})")
            };
            // A picture sent as a file opens as either; say which image it is.
            if let Some(i) = pictures.iter().position(|p| p.url == f.url) {
                item.push_str(&format!(" = image {}", i + 1));
            }
            item
        })
        .collect();
    let images = pictures
        .iter()
        .map(|i| match (i.size(), &i.host) {
            (Some((w, h)), _) => format!("{w}x{h}"),
            // A picture sent as a file is known by its name.
            (None, ImageHost::SharePoint(_)) => i
                .name
                .as_deref()
                .map(|n| one_line(n, 120))
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "image".to_string()),
            (None, _) => "image".to_string(),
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
/// attachments as [`attachments_text`] numbers them. Read from a channel (`channel` is its id), a
/// reply in a thread names its thread after the ids: `(reply in thread <channel id>;messageid=<root>)`.
pub fn message_line(
    m: &Message,
    self_mri: &str,
    attachments_shared: bool,
    channel: Option<&str>,
) -> String {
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
    if let (Some(channel), Some(root)) = (channel, m.parent_id.as_deref())
        && !root.is_empty()
        && root != m.id
    {
        flags.push_str(&format!(" (reply in thread {channel};messageid={root})"));
    }
    let mut out = format!(
        "[{}] {} (message {}, sender {}){}: {}",
        iso_minute(m.compose_ms),
        who,
        m.id,
        m.sender_mri,
        flags,
        body_text(m)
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

/// What a message says, as the tools print it: a meeting recording or transcript notice in plain
/// words ([`meeting_notice`]), else the text of its HTML, cut to [`MAX_BODY`].
pub fn body_text(m: &Message) -> String {
    meeting_notice(m).unwrap_or_else(|| clip(&plain(&m.content), MAX_BODY))
}

/// What a one-line preview (a chat list row, a waiting row) says of a message: its text
/// ([`body_text`]), or when it has none what it holds: `[image]`, `[file]` or `[card]` (a bot's or
/// a Workflows card whose text this list entry does not carry). Empty for anything else.
pub fn preview_text(m: &Message) -> String {
    let text = body_text(m);
    if !text.trim().is_empty() {
        return text;
    }
    if !images_of(m).is_empty() {
        "[image]".into()
    } else if !m.files.is_empty() {
        "[file]".into()
    } else if m.card.is_some() || m.content.contains("<attachment") || m.content.contains("<Swift")
    {
        "[card]".into()
    } else {
        String::new()
    }
}

/// A meeting recording (`RichText/Media_CallRecording`) or transcript
/// (`RichText/Media_CallTranscript`) message in plain words, instead of the "Play" link or the
/// JSON Teams sends. `None` for other messages. Read by `teams_proto::meeting_events`, as the
/// app's chat view draws them.
pub fn meeting_notice(m: &Message) -> Option<String> {
    match parse_meeting_event(&m.message_type, &m.content)? {
        MeetingEvent::Recording(r) => Some(match r.state {
            RecordingState::Ready => {
                let mut s = "Meeting recording ready".to_string();
                let title = one_line(&r.title, 200);
                if !title.is_empty() {
                    s.push_str(&format!(": {title}"));
                }
                if let Some(ms) = r.duration_ms {
                    s.push_str(&format!(" ({})", clock(ms)));
                }
                s.push('.');
                if r.transcript {
                    s.push_str(" It has a transcript: read_meeting_transcript reads it.");
                }
                if let Some(url) = r.url {
                    s.push_str(&format!(" Recording: {url}"));
                }
                s
            }
            RecordingState::InProgress => {
                "Meeting recording started, or Teams is still saving it.".to_string()
            }
            RecordingState::Failed => "Meeting recording failed.".to_string(),
        }),
        MeetingEvent::Transcript { .. } => Some(
            "Meeting transcription started. When Teams has saved the transcript (a few minutes after the meeting ends), read_meeting_transcript reads it."
                .to_string(),
        ),
        MeetingEvent::Call(_) => None,
    }
}

/// The meeting notices of `messages` that a later message of the same recording or transcript
/// says again: Teams sends one message per state of a recording (started, saving, ready), and
/// `read_chat` shows only the last one it has, as the app's chat view does.
pub fn superseded_notices(messages: &[Message]) -> HashSet<String> {
    let mut last: std::collections::HashMap<String, (&str, i64)> = Default::default();
    let mut notices: Vec<(&Message, String)> = Vec::new();
    for m in messages {
        let key = match parse_meeting_event(&m.message_type, &m.content) {
            Some(MeetingEvent::Recording(r)) => format!("recording {}", r.key()),
            Some(MeetingEvent::Transcript { call_id }) => format!("transcript {call_id}"),
            _ => continue,
        };
        let newer = last.get(&key).is_none_or(|(_, at)| m.compose_ms >= *at);
        if newer {
            last.insert(key.clone(), (m.id.as_str(), m.compose_ms));
        }
        notices.push((m, key));
    }
    notices
        .into_iter()
        .filter(|(m, key)| last.get(key).is_some_and(|(id, _)| *id != m.id))
        .map(|(m, _)| m.id.clone())
        .collect()
}

/// `1:03:12` (or `19:02` under an hour).
fn clock(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// The most characters of a meeting transcript one `read_meeting_transcript` call returns.
pub const MAX_MEETING_TRANSCRIPT: usize = 40_000;

/// A meeting transcript as `read_meeting_transcript` returns it: a header line, then from line
/// `from_line` (1 is the first) one line per speaker turn, `[0:01:05] Name: text`, until
/// [`MAX_MEETING_TRANSCRIPT`] characters; then where the next call starts when something is left.
pub fn meeting_transcript_text(t: &MeetingTranscript, from_line: usize) -> String {
    let mut head = "Meeting transcript made by Teams (may contain errors)".to_string();
    let title = one_line(&t.title, 200);
    if !title.is_empty() {
        head.push_str(&format!(": {title}"));
    }
    head.push_str(&format!(
        ". Recording message {}, posted {}",
        t.message_id,
        iso_minute(t.posted_ms)
    ));
    if let Some(start) = t.started_ms {
        head.push_str(&format!(", recording started {}", iso_minute(start)));
    }
    if let Some(ms) = t.duration_ms {
        head.push_str(&format!(", length {}", clock(ms)));
    }
    head.push_str(&format!(
        ". {} lines. Times are from the start of the recording.",
        t.cues.len()
    ));
    let from = from_line.max(1);
    let mut out = vec![head];
    let mut used = 0;
    let mut next = None;
    for (i, c) in t.cues.iter().enumerate().skip(from - 1) {
        let s = c.start_ms.max(0) / 1000;
        let at = format!("{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60);
        let text = one_line(&c.text, MAX_MEETING_TRANSCRIPT);
        let line = match one_line(&c.speaker, 120) {
            who if who.is_empty() => format!("[{at}] {text}"),
            who => format!("[{at}] {who}: {text}"),
        };
        if used > 0 && used + line.len() > MAX_MEETING_TRANSCRIPT {
            next = Some(i + 1);
            break;
        }
        used += line.len() + 1;
        out.push(line);
    }
    if from > t.cues.len() && !t.cues.is_empty() {
        out.push(format!(
            "(no line {from}: the transcript has {} lines)",
            t.cues.len()
        ));
    }
    if let Some(n) = next {
        out.push(format!("(more lines: from_line={n})"));
    }
    out.join("\n")
}

/// The longest voice transcript a tool returns, in characters (about 40 minutes of speech).
pub const MAX_TRANSCRIPT: usize = 20_000;

/// Before Whisper's text: the label the app shows under it (docs/designs/speech-to-text.md).
pub const VOICE_WHISPER_LABEL: &str =
    "Automatic transcript, made on this device, may contain errors.";
/// Before an ElevenLabs transcript's text: the audio was sent to ElevenLabs (cloud).
pub const VOICE_ELEVENLABS_LABEL: &str =
    "Automatic transcript by ElevenLabs (cloud), may contain errors.";
/// Before the text of a transcript whose engine this build does not know by name.
pub const VOICE_OTHER_LABEL: &str = "Automatic transcript, may contain errors.";
/// After Whisper's text when it was unsure about the whole message (`stt::warn`).
pub const VOICE_WARNING: &str =
    "Whisper was unsure about this message. Check it against the audio.";
/// Whisper found no speech.
pub const VOICE_NO_SPEECH: &str = "No speech found in this voice message.";
/// Before Teams' own transcript.
pub const VOICE_TEAMS_LABEL: &str = "Teams' own transcript, not made by IronTeams. English words inside Arabic speech may be missing.";
/// Neither a stored transcript nor Teams' text exists.
pub const VOICE_NOT_TRANSCRIBED: &str = "This voice message has not been transcribed yet. Call transcribe_voice with the same chat_id, message_id and index to transcribe it now, or the user can click Transcribe under it in IronTeams.";

/// The text `read_attachment` gives for a voice message: its label, then the text on one line.
/// The label names the transcript's engine. Whisper's marked segments read `[unsure: …]` and its
/// unsure messages end with the warning; both are Whisper's confidence rules, so they apply only
/// when `stt::db::whisper_rules(engine)` holds. Nothing is left out (a marked segment can hold
/// real speech). The text is other people's speech: the tool description says it is data.
pub fn voice_text(v: &VoiceText) -> String {
    fn joined<'a>(parts: impl Iterator<Item = (&'a str, bool)>) -> String {
        let words: Vec<String> = parts
            .map(|(text, low)| (one_line(text, MAX_TRANSCRIPT), low))
            .filter(|(text, _)| !text.is_empty())
            .map(|(text, low)| {
                if low {
                    format!("[unsure: {text}]")
                } else {
                    text
                }
            })
            .collect();
        clip(&words.join(" "), MAX_TRANSCRIPT)
    }
    match v {
        VoiceText::Whisper(t) => {
            let rules = stt::db::whisper_rules(&t.engine);
            let text = joined(t.segments.iter().map(|s| (s.text.as_str(), rules && s.low)));
            let label = match t.engine.as_str() {
                stt::db::ENGINE_WHISPER => VOICE_WHISPER_LABEL,
                stt::db::ENGINE_ELEVENLABS => VOICE_ELEVENLABS_LABEL,
                _ => VOICE_OTHER_LABEL,
            };
            let mut out = format!("{label}\n{text}");
            if rules && stt::warn(t.mean_p) {
                out.push('\n');
                out.push_str(VOICE_WARNING);
            }
            out
        }
        VoiceText::NoSpeech => VOICE_NO_SPEECH.to_string(),
        VoiceText::Teams(cues) => {
            let text = joined(cues.iter().map(|c| (c.text.as_str(), false)));
            format!("{VOICE_TEAMS_LABEL}\n{text}")
        }
        VoiceText::NotTranscribed => VOICE_NOT_TRANSCRIBED.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stt::db::{Status, Stored, StoredSegment};
    use teams_proto::recaps::Cue;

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
            acknowledged_by: Vec::new(),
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
        let line = message_line(&m, "8:orgid:me", false, None);
        assert_eq!(
            line,
            "[1970-01-01T00:00Z] Sam Example (message 1700000000000, sender 8:orgid:other): Ship it today"
        );
        let mine = message_line(
            &msg("8:orgid:me", "<p>ok</p>", 0),
            "8:orgid:me",
            false,
            None,
        );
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
        let line = message_line(&m, "8:orgid:me", true, None);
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
        assert!(!message_line(&m, "8:orgid:me", false, None).contains("not shared"));
    }

    fn seg(idx: u32, text: &str, low: bool) -> StoredSegment {
        StoredSegment {
            idx,
            t0_ms: i64::from(idx) * 2_000,
            t1_ms: i64::from(idx) * 2_000 + 1_900,
            text: text.into(),
            p: 0.9,
            no_speech: 0.01,
            low,
        }
    }

    fn whisper(mean_p: f32, segments: Vec<StoredSegment>) -> VoiceText {
        VoiceText::Whisper(Stored {
            object_id: "0-weu-d2-11111111".into(),
            status: Status::Done,
            model: "large-v3-turbo-q8_0".into(),
            helper_version: "1.9.6-1".into(),
            created_ms: 1_000,
            audio_ms: 6_000,
            speech_ms: 5_500,
            mean_p,
            wall_ms: 900,
            engine: stt::db::ENGINE_WHISPER.into(),
            segments,
        })
    }

    fn with_engine(v: VoiceText, engine: &str) -> VoiceText {
        match v {
            VoiceText::Whisper(mut t) => {
                t.engine = engine.into();
                VoiceText::Whisper(t)
            }
            other => other,
        }
    }

    #[test]
    fn the_voice_texts_are_pinned() {
        assert_eq!(
            VOICE_WHISPER_LABEL,
            "Automatic transcript, made on this device, may contain errors."
        );
        assert_eq!(
            VOICE_WARNING,
            "Whisper was unsure about this message. Check it against the audio."
        );
        assert_eq!(
            VOICE_ELEVENLABS_LABEL,
            "Automatic transcript by ElevenLabs (cloud), may contain errors."
        );
        assert_eq!(VOICE_NO_SPEECH, "No speech found in this voice message.");
        assert_eq!(
            VOICE_TEAMS_LABEL,
            "Teams' own transcript, not made by IronTeams. English words inside Arabic speech may be missing."
        );
        assert_eq!(
            VOICE_NOT_TRANSCRIBED,
            "This voice message has not been transcribed yet. Call transcribe_voice with the same chat_id, message_id and index to transcribe it now, or the user can click Transcribe under it in IronTeams."
        );
        assert_eq!(voice_text(&VoiceText::NoSpeech), VOICE_NO_SPEECH);
        assert_eq!(
            voice_text(&VoiceText::NotTranscribed),
            VOICE_NOT_TRANSCRIBED
        );
    }

    #[test]
    fn whispers_text_has_its_label_and_marks_unsure_segments_without_hiding_them() {
        let v = whisper(
            1.0,
            vec![
                seg(0, " The build is green.", false),
                seg(1, "Please check\nthe logs", true),
                seg(2, "   ", false),
                seg(3, "Thanks.", false),
            ],
        );
        assert_eq!(
            voice_text(&v),
            format!(
                "{VOICE_WHISPER_LABEL}\nThe build is green. [unsure: Please check the logs] Thanks."
            )
        );
    }

    #[test]
    fn an_unsure_message_ends_with_the_warning() {
        let v = whisper(stt::MEAN_P_WARN - 0.1, vec![seg(0, "Meet at noon.", false)]);
        assert_eq!(
            voice_text(&v),
            format!("{VOICE_WHISPER_LABEL}\nMeet at noon.\n{VOICE_WARNING}")
        );
    }

    #[test]
    fn an_elevenlabs_text_has_its_label_and_neither_marks_nor_the_warning() {
        // Even with a mark and a mean below the threshold: ElevenLabs has no Whisper confidence.
        let v = with_engine(
            whisper(
                stt::MEAN_P_WARN - 0.1,
                vec![seg(0, "Meet at noon.", true), seg(1, "Thanks.", false)],
            ),
            stt::db::ENGINE_ELEVENLABS,
        );
        assert_eq!(
            voice_text(&v),
            format!("{VOICE_ELEVENLABS_LABEL}\nMeet at noon. Thanks.")
        );
    }

    #[test]
    fn an_engine_this_build_does_not_know_gets_a_plain_label_and_no_whisper_rules() {
        let v = with_engine(
            whisper(stt::MEAN_P_WARN - 0.1, vec![seg(0, "Meet at noon.", true)]),
            "future-engine",
        );
        assert_eq!(
            voice_text(&v),
            format!("{VOICE_OTHER_LABEL}\nMeet at noon.")
        );
    }

    #[test]
    fn teams_text_has_its_own_label_and_one_line() {
        let cues = vec![
            Cue {
                start_ms: 0,
                speaker: String::new(),
                text: "The build is green again.".into(),
            },
            Cue {
                start_ms: 2_400,
                speaker: String::new(),
                text: "Please review\nthe pull request.".into(),
            },
        ];
        assert_eq!(
            voice_text(&VoiceText::Teams(cues)),
            format!(
                "{VOICE_TEAMS_LABEL}\nThe build is green again. Please review the pull request."
            )
        );
    }

    #[test]
    fn a_long_transcript_is_clipped() {
        let long = "word ".repeat(MAX_TRANSCRIPT);
        let out = voice_text(&whisper(1.0, vec![seg(0, &long, false)]));
        let text = out.lines().nth(1).unwrap();
        assert_eq!(
            text.chars().count(),
            MAX_TRANSCRIPT + 1,
            "the text and the …"
        );
        assert!(text.ends_with('…'));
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

    #[test]
    fn a_message_with_no_text_is_previewed_by_what_it_holds() {
        assert_eq!(preview_text(&msg("8:orgid:other", "<p>hi</p>", 0)), "hi");
        let mut file = msg("8:orgid:other", "", 0);
        file.files = vec![teams_proto::model::FileRef {
            name: "plan.pdf".into(),
            url: "https://contoso.sharepoint.com/sites/x/plan.pdf".into(),
            file_type: "pdf".into(),
        }];
        assert_eq!(preview_text(&file), "[file]");
        // A picture sent as a file is a picture.
        file.files[0].name = "shot.png".into();
        file.files[0].file_type = "png".into();
        assert_eq!(preview_text(&file), "[image]");
        // A card the list entry carries no text of.
        let card = msg("8:orgid:other", r#"<attachment id="1"></attachment>"#, 0);
        assert_eq!(preview_text(&card), "[card]");
        let line = chat_line(&chat(Some(card), 0), "8:orgid:me");
        assert!(line.ends_with(" | Sam Example: [card]"), "{line}");
    }

    #[test]
    fn a_chat_with_no_topic_says_what_it_is() {
        let mut c = chat(None, 0);
        c.topic = None;
        c.kind = ConversationKind::OneOnOne;
        assert!(chat_line(&c, "8:orgid:me").contains(" | 1:1 chat | "));
        // A blank topic is no topic. Other kinds keep the old words.
        c.topic = Some("  ".into());
        assert!(chat_line(&c, "8:orgid:me").contains(" | 1:1 chat | "));
        c.kind = ConversationKind::Group;
        assert!(chat_line(&c, "8:orgid:me").contains(" | (no title) | "));
    }
}
