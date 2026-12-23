//! The write tools. `draft_*` tools change nothing in Teams: they freeze what would happen and
//! return a preview. `send_draft` does one approved draft, once.

use super::Server;
use super::drafts::{Action, DraftError, LIFETIME_MS, client_message_id};
use super::mentions::{self, Who};
use super::read::chat_kind_name;
use super::text::{clip, iso_minute, plain};
use super::uploads::{self, Upload};
use crate::gateway::Permit;
use crate::policy::{REFUSAL, REFUSAL_MEETING, Resource};
use calendar::Rsvp;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use teams_proto::chatsvc::quoted_messages_property;
use teams_proto::delivery::Importance;
use teams_proto::mentions::MentionKind;
use teams_proto::model::{ConversationKind, Message, conversation_kind};
use teams_proto::presence::Availability;
use teams_proto::time::now_ms;

/// The longest message a draft may hold, in characters.
const MAX_MESSAGE: usize = 20_000;
const MAX_NOTE: usize = 280;
/// The longest subject line of a new channel post, in characters.
const MAX_SUBJECT: usize = 200;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftMessage {
    /// The chat or channel id, from list_chats or catch_up. In a channel, the channel id starts a
    /// new post; a thread id `<channel id>;messageid=<root message id>` (as read_chat and
    /// search_messages name it) replies in that thread.
    pub chat_id: String,
    /// The message, in Markdown as the IronTeams message box takes it: each line stays a line;
    /// **bold**, *italic*, `code`, ``` code blocks, `- ` and `1. ` lists, `> ` quotes, tables;
    /// `[text](https://...)` puts a link on words (a ticket id: `[AGH-12326](https://...)`), and
    /// a bare web address becomes a link. Raw HTML is shown as text.
    pub text: String,
    /// In a chat: to reply with a quote, the id of the message you answer (one of the chat's last
    /// 50). In a channel: the id of a post or reply among the last 50 messages of the channel
    /// (or of the thread named by chat_id), to reply in its thread.
    #[serde(default)]
    pub reply_to_message_id: Option<String>,
    /// Only for a new channel post: its subject line (one line, optional).
    #[serde(default)]
    pub subject: Option<String>,
    /// Files from this computer to send with the message, by full path (at most 10, each at most
    /// 100 MB): pictures (PNG, JPEG, GIF, WebP) are shown inside the message, any other file
    /// (video, PDF, document, archive...) follows it as a file. Hidden files, files in hidden or
    /// app settings folders, system files and key files are refused. The text may be empty when
    /// files are given.
    #[serde(default)]
    pub attachments: Vec<String>,
    /// People to @mention, by person id (the sender id read_chat prints, or the person id of
    /// find_people) or by name (a chat's member, or someone who wrote in the channel lately; a
    /// name two people share is refused with their ids); in a chat they must be its members. Write `@` and the person's name (or
    /// first name) in the text where each one goes: it becomes a real mention that Teams shows
    /// and notifies. In a channel, `channel` mentions the whole channel (write `@` and the
    /// channel's name). At most 20.
    #[serde(default)]
    pub mentions: Vec<String>,
    /// How it is delivered: "normal" (the default), "important" (a red IMPORTANT! label) or
    /// "urgent" (Teams notifies the people again and again until they read it; chats only).
    #[serde(default)]
    pub importance: Option<String>,
    /// To send it later instead of now (a chat only, text only: no files, mentions, quote or
    /// importance): when, as ISO 8601 with its offset, for example `2026-12-11T09:00:00+02:00`
    /// or `2026-12-11T07:00:00Z`; between 2 minutes and 30 days from now. list_scheduled shows
    /// what waits, draft_cancel_scheduled takes one back.
    #[serde(default)]
    pub send_at: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftEditMessage {
    /// The chat or channel id, from list_chats or catch_up; for a reply in a channel thread, the
    /// thread id `<channel id>;messageid=<root message id>`.
    pub chat_id: String,
    /// The user's own message to fix (one of the last 50 of the chat, channel or thread, as
    /// read_chat names it). A message of somebody else is refused.
    pub message_id: String,
    /// The whole new text of the message, in Markdown, exactly as `draft_message` takes it. It
    /// replaces the old text.
    pub text: String,
    /// People to @mention in the new text, as in `draft_message`. An edit drops every @mention of
    /// the old message that is not named here again.
    #[serde(default)]
    pub mentions: Vec<String>,
    /// Pictures from this computer to show in the edited message, by full path (PNG, JPEG, GIF,
    /// WebP; at most 10): they are added at the end of the message. Only pictures: any other
    /// file is refused (send it as a new message with draft_message). An edit removes the
    /// pictures the old message held (the preview says so); only the pictures named here are
    /// in the new message. The text may be empty when pictures are given.
    #[serde(default)]
    pub attachments: Vec<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftDeleteMessage {
    /// The chat or channel id; for a reply in a channel thread, the thread id
    /// `<channel id>;messageid=<root message id>`.
    pub chat_id: String,
    /// The user's own message to delete (one of the last 50 there, as read_chat names it). A
    /// message of somebody else is refused.
    pub message_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftUndeleteMessage {
    /// The chat or channel id; for a reply in a channel thread, the thread id
    /// `<channel id>;messageid=<root message id>`.
    pub chat_id: String,
    /// The user's own message that was deleted a moment ago (one of the last 50 there, shown as
    /// deleted).
    pub message_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftForward {
    /// The chat or channel the message is in; for a reply in a channel thread, the thread id
    /// `<channel id>;messageid=<root message id>`.
    pub chat_id: String,
    /// The message to forward: one of the last 50 of that chat, channel or thread.
    pub message_id: String,
    /// The chat or channel to forward it to. A channel gets it as a new post for everyone in
    /// it; a thread id is refused.
    pub to_chat_id: String,
    /// A note to send with it, in Markdown as in draft_message (optional).
    #[serde(default)]
    pub note: Option<String>,
    /// People to @mention in the note, as in draft_message. Needs a note.
    #[serde(default)]
    pub mentions: Vec<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftPinMessage {
    /// The chat id (not a channel).
    pub chat_id: String,
    /// The message to pin (one of the last 50 of the chat).
    pub message_id: String,
    /// True to unpin a pinned message instead (default false).
    #[serde(default)]
    pub unpin: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftSaveMessage {
    /// The chat or channel id; for a reply in a channel thread, the thread id
    /// `<channel id>;messageid=<root message id>`.
    pub chat_id: String,
    /// The message to save for the user (one of the last 50 there).
    pub message_id: String,
    /// True to take it off the user's saved messages instead (default false).
    #[serde(default)]
    pub unsave: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListScheduled {
    /// The chat id (not a channel).
    pub chat_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftCancelScheduled {
    /// The chat id (not a channel).
    pub chat_id: String,
    /// The scheduled message's id, as list_scheduled shows it.
    pub scheduled_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftMarkUnread {
    /// The chat id (not a channel).
    pub chat_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftReaction {
    /// The chat or channel id; for a reply in a channel thread, the thread id
    /// `<channel id>;messageid=<root message id>`.
    pub chat_id: String,
    /// The message to react to (one of the last 50 of the chat, channel or thread).
    pub message_id: String,
    /// `like`, `heart`, `laugh`, `surprised`, `sad` or `angry`.
    pub reaction: String,
    /// True to take the user's own reaction off the message instead (default false). Refused
    /// when the user has not reacted that way.
    #[serde(default)]
    pub remove: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftMarkRead {
    pub chat_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftPresence {
    /// `Available`, `Busy`, `DoNotDisturb`, `BeRightBack`, `Away`, `Offline`, or `Reset` to go
    /// back to the automatic status.
    pub availability: String,
    /// For how many minutes (default 60, at most 1440). Not used with `Reset`.
    #[serde(default)]
    pub minutes: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftStatusNote {
    /// The status message (at most 280 characters); empty clears it.
    pub text: String,
    /// Clear it after this many hours (default 8, at most 168).
    #[serde(default)]
    pub hours: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftMeetingResponse {
    /// The event id, from calendar_agenda.
    pub event_id: String,
    /// `accept`, `tentative` or `decline`.
    pub response: String,
    /// A note for the organizer.
    #[serde(default)]
    pub comment: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DraftId {
    /// The id a draft_* tool returned.
    pub draft_id: String,
}

/// The reaction keys a draft accepts.
const REACTIONS: [&str; 6] = ["like", "heart", "laugh", "surprised", "sad", "angry"];

fn parse_availability(s: &str) -> Result<Option<Availability>, String> {
    match s.trim() {
        "Reset" | "reset" | "Automatic" | "automatic" => Ok(None),
        other => Availability::from_wire(other)
            .filter(|a| a.as_str() == other)
            .map(Some)
            .ok_or_else(|| {
                format!(
                    "unknown availability {other:?}: use Available, Busy, DoNotDisturb, BeRightBack, Away, Offline or Reset"
                )
            }),
    }
}

fn parse_rsvp(s: &str) -> Result<Rsvp, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "accept" => Ok(Rsvp::Accept),
        "tentative" => Ok(Rsvp::Tentative),
        "decline" => Ok(Rsvp::Decline),
        other => Err(format!(
            "unknown response {other:?}: use accept, tentative or decline"
        )),
    }
}

/// What a draft tool returns.
fn draft_reply(id: &str, preview: &str) -> String {
    format!(
        "Draft {id}. Nothing has been sent.\n\n{preview}\n\nShow this draft to the user. Only if they approve it, call send_draft with draft_id \"{id}\". It expires in {} minutes.",
        LIFETIME_MS / 60_000
    )
}

impl Server {
    /// Keeps a draft, with the resource it was made for, and returns what the tool answers.
    fn keep(&self, action: Action, resource: Resource, preview: String) -> String {
        let kind = action.kind();
        let id = self
            .drafts()
            .add(action, resource, preview.clone(), now_ms());
        tracing::debug!(kind, "mcp: draft kept");
        self.with_update_note(draft_reply(&id, &preview))
    }

    /// `the group chat "Topic" (5 members)`, as well as the service tells. Only for a chat the
    /// permit covers.
    async fn describe_chat(&self, permit: &Permit) -> String {
        let chat_id = permit.chat_id().unwrap_or_default();
        let kind = chat_kind_name(chat_id);
        if conversation_kind(chat_id, None) == ConversationKind::Notes {
            return kind.to_string();
        }
        match self.gw.thread_members(permit).await {
            Ok((members, topic)) => {
                let topic = topic
                    .filter(|t| !t.trim().is_empty())
                    .map(|t| format!(" \"{t}\""))
                    .unwrap_or_default();
                format!("the {kind}{topic} {chat_id} ({} members)", members.len())
            }
            Err(_) => format!("the {kind} {chat_id}"),
        }
    }

    /// One of the last 50 messages of the permit's chat, channel or channel thread.
    async fn recent_message(&self, permit: &Permit, message_id: &str) -> Result<Message, String> {
        let page = self.gw.messages(permit, None, 50).await?;
        page.messages
            .into_iter()
            .find(|m| m.id == message_id)
            .ok_or_else(|| NOT_RECENT.to_string())
    }

    /// Where Teams addresses a message and how a preview says it: its chat id (a post is in its
    /// channel, a reply in its thread `<channel>;messageid=<root>`, as the app addresses them),
    /// what it is called (`post`, `reply` or `message`) and its place (`describe_chat` or
    /// `describe_channel`). Only for a message of the permit's chat or channel.
    async fn message_address(
        &self,
        permit: &Permit,
        m: &Message,
    ) -> Result<(String, &'static str, String), String> {
        match permit.resource() {
            Resource::Channel(channel) => {
                let root = permit
                    .thread()
                    .map(str::to_string)
                    .or_else(|| m.parent_id.clone());
                let (chat_id, what) = match root {
                    Some(root) if root != m.id => (format!("{channel};messageid={root}"), "reply"),
                    _ => (channel.clone(), "post"),
                };
                Ok((chat_id, what, self.describe_channel(permit).await?))
            }
            _ => Ok((
                permit.chat_id().unwrap_or_default().to_string(),
                "message",
                self.describe_chat(permit).await,
            )),
        }
    }

    /// `Team › Channel (<id>)`, or `the channel <id>` when Teams' list of teams does not name
    /// it. Only for a channel the permit covers.
    async fn describe_channel(&self, permit: &Permit) -> Result<String, String> {
        let key = permit.conversation_id().unwrap_or_default();
        Ok(match self.gw.channel_names(permit).await? {
            Some((team, channel)) => format!("{team} › {channel} ({key})"),
            None => format!("the channel {key}"),
        })
    }

    /// The people (and, in a channel, the channel) a draft mentions, checked and named, with the
    /// text's mention tokens swapped for placeholders. In a chat every person must be a member;
    /// a name IronTeams cannot find is refused, so the preview always names who is notified.
    async fn draft_mentions(
        &self,
        permit: &Permit,
        text: &str,
        ids: &[String],
    ) -> Result<(mentions::Placed, Vec<Who>), String> {
        let ids: Vec<String> = ids
            .iter()
            .map(|i| i.trim().to_string())
            .filter(|i| !i.is_empty())
            .collect();
        if ids.is_empty() {
            let placed = mentions::Placed {
                text: text.to_string(),
                mentions: Vec::new(),
            };
            return Ok((placed, Vec::new()));
        }
        if ids.len() > mentions::MAX_MENTIONS {
            return Err(format!(
                "a message mentions at most {} people",
                mentions::MAX_MENTIONS
            ));
        }
        let channel = match permit.resource() {
            Resource::Channel(key) => Some(key.clone()),
            _ => None,
        };
        let chat_id = permit.chat_id().unwrap_or_default();
        if channel.is_none() && conversation_kind(chat_id, None) == ConversationKind::Notes {
            return Err("nobody can be mentioned in your own notes".into());
        }
        // A name instead of an id: the one person of this chat (its members) or channel (who
        // wrote among its last 50 messages) it fits.
        let named: Vec<&String> = ids
            .iter()
            .filter(|i| !i.eq_ignore_ascii_case("channel") && !i.starts_with("8:"))
            .collect();
        let mut by_name: std::collections::HashMap<String, String> = Default::default();
        if !named.is_empty() {
            let mut known: Vec<(String, String)> = Vec::new();
            let mut members_only: Option<Vec<String>> = None;
            if channel.is_none() {
                let (members, _) = self.gw.thread_members(permit).await?;
                let names = self.gw.mention_names(permit, &members).await?;
                known.extend(names);
                members_only = Some(members);
            }
            let page = self.gw.messages(permit, None, 50).await?;
            for m in page.messages {
                let member = members_only
                    .as_ref()
                    .is_none_or(|ms| ms.contains(&m.sender_mri));
                if member && m.sender_mri.starts_with("8:") && !m.sender_name.trim().is_empty() {
                    known.push((m.sender_mri, m.sender_name));
                }
            }
            let place = if channel.is_some() {
                "who wrote in this channel lately"
            } else {
                "this chat's members"
            };
            for n in named {
                by_name.insert(n.clone(), mentions::resolve_name(n, &known, place)?);
            }
        }
        let ids: Vec<String> = ids
            .iter()
            .map(|i| by_name.get(i).cloned().unwrap_or_else(|| i.clone()))
            .collect();
        let people: Vec<String> = ids
            .iter()
            .filter(|i| !i.eq_ignore_ascii_case("channel"))
            .cloned()
            .collect();
        if channel.is_none() {
            if people.len() < ids.len() {
                return Err("`channel` mentions a channel; this is a chat".into());
            }
            let (members, _) = self.gw.thread_members(permit).await?;
            if let Some(out) = people.iter().find(|i| !members.contains(*i)) {
                return Err(format!(
                    "{out} is not a member of this chat, so they cannot be mentioned here"
                ));
            }
        }
        let mut names = self.gw.mention_names(permit, &people).await?;
        // Someone Teams' profiles do not name: the name they write under in this conversation.
        if people.iter().any(|i| !names.contains_key(i)) {
            let page = self.gw.messages(permit, None, 50).await?;
            for m in page.messages {
                if people.contains(&m.sender_mri) && !m.sender_name.trim().is_empty() {
                    names.entry(m.sender_mri).or_insert(m.sender_name);
                }
            }
        }
        let mut who = Vec::with_capacity(ids.len());
        for id in &ids {
            if id.eq_ignore_ascii_case("channel") {
                let key = channel.clone().unwrap_or_default();
                let name = match self.gw.channel_names(permit).await? {
                    Some((_, name)) => name,
                    None => {
                        return Err(
                            "IronTeams does not know this channel's name, so it cannot be mentioned".into(),
                        );
                    }
                };
                who.push(Who {
                    mri: key,
                    name,
                    kind: MentionKind::Channel,
                });
                continue;
            }
            let Some(name) = names.get(id) else {
                return Err(format!(
                    "IronTeams does not know who {id} is: use a sender id from read_chat or a person id from find_people"
                ));
            };
            who.push(Who {
                mri: id.clone(),
                name: name.clone(),
                kind: MentionKind::Person,
            });
        }
        let placed = mentions::place(text, &who)?;
        Ok((placed, who))
    }

    /// The thread a channel draft goes to, as its root message id and the message the caller
    /// named (`None` when that is the root and it is older than the thread's last 50 messages).
    /// The thread is the one the permit names, or the thread of `reply_to`: a post, or a reply in
    /// a thread, among the channel's last 50 messages. `None` for a new post.
    async fn channel_thread(
        &self,
        permit: &Permit,
        reply_to: Option<&str>,
    ) -> Result<Option<(String, Option<Message>)>, String> {
        let Some(want) = reply_to.or(permit.thread()) else {
            return Ok(None);
        };
        let page = self.gw.messages(permit, None, 50).await?;
        let found = page.messages.iter().find(|m| m.id == want).cloned();
        match (permit.thread(), found) {
            (Some(root), Some(m)) => Ok(Some((root.to_string(), Some(m)))),
            // A long thread: its root is older than the page, but the thread is there.
            (Some(root), None) if want == root && !page.messages.is_empty() => {
                Ok(Some((root.to_string(), None)))
            }
            (None, Some(m)) => {
                let root = m.parent_id.clone().unwrap_or_else(|| m.id.clone());
                Ok(Some((root, Some(m))))
            }
            _ => Err(NOT_RECENT.to_string()),
        }
    }

    /// `draft_message` in a channel: a new post (with an optional subject line) or a reply in a
    /// thread. The preview says which, and where.
    #[allow(clippy::too_many_arguments)]
    async fn draft_in_channel(
        &self,
        permit: &Permit,
        text: &str,
        reply_to: Option<&str>,
        subject: Option<String>,
        files: Vec<Upload>,
        mention_ids: &[String],
        importance: Importance,
    ) -> Result<String, String> {
        if importance == Importance::Urgent {
            return Err("urgent is for chats; in a channel a message can be important".into());
        }
        let channel = permit.conversation_id().unwrap_or_default().to_string();
        if subject.is_some() && (permit.thread().is_some() || reply_to.is_some()) {
            return Err(
                "a subject line is only for a new post; a reply in a thread has none".into(),
            );
        }
        let thread = self.channel_thread(permit, reply_to).await?;
        let place = self.describe_channel(permit).await?;
        let (placed, who) = self.draft_mentions(permit, text, mention_ids).await?;
        let (chat_id, preview) = match thread {
            None => {
                let subject_line = subject
                    .as_deref()
                    .map(|s| format!("\nSubject: {s}"))
                    .unwrap_or_default();
                (
                    channel,
                    format!(
                        "New post in {place} (reaches everyone in the channel):{subject_line}\n---\n{}\n---{}{}",
                        shown_text(text),
                        extras(text, &files, &who),
                        importance_line(importance)
                    ),
                )
            }
            Some((root, m)) => {
                let under = match m {
                    Some(m) if m.id == root => {
                        format!("in the thread of {}", about(&m, "post"))
                    }
                    Some(m) => format!("in the same thread as {}", about(&m, "reply")),
                    None => format!("in the thread of the post {root}"),
                };
                (
                    format!("{channel};messageid={root}"),
                    format!(
                        "Reply in {place}, {under}\n(everyone in the channel can see it)\n---\n{}\n---{}{}",
                        shown_text(text),
                        extras(text, &files, &who),
                        importance_line(importance)
                    ),
                )
            }
        };
        let action = Action::Message {
            chat_id,
            html: mentions::finish(&text_html(&placed.text), &placed.mentions),
            quote: None,
            subject,
            client_message_id: client_message_id(now_ms()),
            files,
            mentions: placed.mentions,
            importance,
        };
        Ok(self.keep(action, permit.resource().clone(), preview))
    }
}

/// The importance a draft asked for: "normal" (or nothing), "important" or "urgent".
fn parse_importance(s: Option<&str>) -> Result<Importance, String> {
    match s.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        None | Some("" | "normal" | "standard") => Ok(Importance::Standard),
        Some("important" | "high") => Ok(Importance::Important),
        Some("urgent") => Ok(Importance::Urgent),
        Some(other) => Err(format!(
            "importance is normal, important or urgent, not {other:?}"
        )),
    }
}

/// The preview line of a delivery option; empty for a normal message.
fn importance_line(importance: Importance) -> &'static str {
    match importance {
        Importance::Standard => "",
        Importance::Important => "\nDelivered as Important (a red IMPORTANT! label).",
        Importance::Urgent => {
            "\nDelivered as Urgent: Teams notifies them again every 2 minutes for 20 minutes until they read it."
        }
    }
}

/// The earliest and latest a scheduled message may go: 2 minutes and 30 days from now.
const SCHEDULE_MIN_MS: i64 = 2 * 60 * 1000;
const SCHEDULE_MAX_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// When a scheduled message goes, from its ISO 8601 time with an offset, checked against `now`.
fn parse_send_at(s: &str, now: i64) -> Result<i64, String> {
    let s = s.trim();
    let has_offset = s.ends_with(['Z', 'z']) || s.get(19..).is_some_and(|t| t.contains(['+', '-']));
    let at = teams_proto::time::parse_iso_ms(s)
        .filter(|_| has_offset)
        .ok_or_else(|| {
            format!(
                "send_at {s:?} is not a time with its offset, such as 2026-12-11T09:00:00+02:00"
            )
        })?;
    if at < now + SCHEDULE_MIN_MS {
        return Err("send_at must be at least 2 minutes from now".into());
    }
    if at > now + SCHEDULE_MAX_MS {
        return Err("send_at can be at most 30 days from now".into());
    }
    Ok(at)
}

/// The preview lines after the text: the files, then who is mentioned.
fn extras(text: &str, files: &[Upload], who: &[Who]) -> String {
    format!(
        "{}{}{}",
        links_preview(text),
        uploads::preview(files),
        mentions::preview(who)
    )
}

/// The start of a reply that quotes `orig`: the quote's HTML, which the text follows, and the
/// `qtdMsgs` property that links it to the original.
pub(super) fn quoted_reply(orig: &Message) -> (String, String) {
    let html = render::reply_quote_html(
        &orig.id,
        &orig.sender_mri,
        &orig.sender_name,
        orig.compose_ms,
        &plain(&orig.content),
    );
    let qtd = quoted_messages_property(&orig.id, &orig.sender_mri, orig.compose_ms);
    (html, qtd)
}

/// The message's HTML; empty when only files are sent. The text is Markdown, sent the way the
/// app's own message box sends it (`render::markdown_to_composer_html`): **bold**, *italic*,
/// `code`, code blocks, `- ` and `1. ` lists, `> ` quotes, tables, `[text](https://...)` links
/// and bare web addresses as links; every line keeps its own direction, so Arabic and English
/// lines sit on their own sides. Raw HTML is shown as text, never passed through.
pub(super) fn text_html(text: &str) -> String {
    if text.trim().is_empty() {
        String::new()
    } else {
        render::markdown_to_composer_html(text)
    }
}

#[cfg(test)]
pub(super) fn text_html_for_tests(text: &str) -> String {
    text_html(text)
}

/// The preview's list of words that link somewhere else than they read (`[AGH-1](https://...)`),
/// so the user sees where each one goes before approving: `\nLinks: AGH-1 -> https://...`.
fn links_preview(text: &str) -> String {
    let linked = linked_words(&text_html(text));
    if linked.is_empty() {
        return String::new();
    }
    let shown: Vec<String> = linked
        .iter()
        .map(|(words, url)| format!("{words} -> {url}"))
        .collect();
    format!("\nLinks: {}", shown.join(", "))
}

/// The links of `html` whose text is not their own address, as (text, address), in order.
fn linked_words(html: &str) -> Vec<(String, String)> {
    let doc = render::parse_teams_html(html);
    let mut out: Vec<(String, String)> = Vec::new();
    let mut take = |spans: &[render::Span]| {
        let mut last: Option<(String, String)> = None;
        for s in spans {
            match (&s.link, &mut last) {
                (Some(url), Some((words, at))) if at == url => words.push_str(&s.text),
                (Some(url), _) => {
                    out.extend(last.take());
                    last = Some((s.text.clone(), url.clone()));
                }
                (None, _) => out.extend(last.take()),
            }
        }
        out.extend(last);
    };
    for b in &doc.blocks {
        match b {
            render::Block::Paragraph { spans, .. } => take(spans),
            render::Block::List { items, .. } => items.iter().for_each(|i| take(i)),
            render::Block::Table(t) => t.rows.iter().flatten().for_each(|c| take(&c.spans)),
            _ => {}
        }
    }
    out.retain(|(words, url)| {
        let words = words.trim();
        // A bare `www.` address links to its `https://` form: it reads as its address.
        words != url && format!("https://{words}") != *url
    });
    out.iter_mut().for_each(|(w, _)| *w = w.trim().to_string());
    out
}

/// The text as the preview shows it.
fn shown_text(text: &str) -> &str {
    if text.trim().is_empty() {
        "(no text, only the files below)"
    } else {
        text
    }
}

/// The user's home folder, for `uploads`' rules.
#[allow(deprecated)]
fn home_folder() -> Option<std::path::PathBuf> {
    std::env::home_dir().and_then(|h| std::fs::canonicalize(h).ok())
}

/// What `draft_pin_message` answers for a channel: Teams' pin bar API is for chats.
const PIN_NOT_IN_CHANNELS: &str =
    "pinning is only for chats in IronTeams; the user can pin a channel post in Teams itself";

/// What a draft tool answers when the message named is not on the page it fetched.
const NOT_RECENT: &str = "that message is not among the last 50 messages there";

/// `Sam Example's post (2026-12-08 09:00): the text…`, for a preview.
fn about(m: &Message, what: &str) -> String {
    format!(
        "{}'s {what} ({}): {}",
        m.sender_name,
        iso_minute(m.compose_ms),
        clip(&plain(&m.content).replace('\n', " "), 200)
    )
}

/// The subject line of a new channel post: trimmed, `None` when empty; one line of at most
/// [`MAX_SUBJECT`] characters.
fn parse_subject(s: Option<&str>) -> Result<Option<String>, String> {
    let Some(s) = s.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if s.contains(['\n', '\r']) {
        return Err("a subject line has no line breaks".into());
    }
    if s.chars().count() > MAX_SUBJECT {
        return Err(format!(
            "a subject line has at most {MAX_SUBJECT} characters"
        ));
    }
    Ok(Some(s.to_string()))
}

impl Server {
    /// `draft_message` with `send_at`: a chat message Teams sends later. Text only: the
    /// scheduled-message service carries no files, mentions, quote or delivery option.
    async fn draft_scheduled(
        &self,
        permit: &Permit,
        text: &str,
        when: &str,
        p: &DraftMessage,
        importance: Importance,
    ) -> Result<String, String> {
        if matches!(permit.resource(), Resource::Channel(_)) {
            return Err("a message can be scheduled in a chat, not in a channel".into());
        }
        if !p.attachments.is_empty()
            || !p.mentions.is_empty()
            || p.reply_to_message_id.is_some()
            || p.subject.as_deref().is_some_and(|s| !s.trim().is_empty())
            || importance != Importance::Standard
        {
            return Err(
                "a scheduled message is text only: no files, mentions, quote, subject or importance"
                    .into(),
            );
        }
        if text.trim().is_empty() {
            return Err("empty message".into());
        }
        let send_at_ms = parse_send_at(when, now_ms())?;
        let chat_id = permit.chat_id().unwrap_or_default().to_string();
        let to = self.describe_chat(permit).await;
        let preview = format!(
            "Schedule for {to}, sent by Teams at {} (UTC):\n---\n{}\n---{}",
            iso_minute(send_at_ms),
            shown_text(text),
            links_preview(text)
        );
        let action = Action::Schedule {
            chat_id,
            html: text_html(text),
            send_at_ms,
        };
        Ok(self.keep(action, permit.resource().clone(), preview))
    }
}

#[tool_router(router = write_router, vis = "pub(super)")]
impl Server {
    #[tool(
        description = "Draft a message in a chat or team channel the user has shared with AI for reading and drafting. In a chat: a message, or a quoted reply with reply_to_message_id. In a channel: the channel id starts a new post that reaches everyone in the channel (optional subject line); a thread id `<channel id>;messageid=<root message id>`, or reply_to_message_id naming a post, replies in that thread. mentions @mentions people by person id or name (write @Name in the text where each goes); they are notified. attachments sends files from this computer with it, by full path: pictures inside the message, other files (video, PDF, documents...) after it; the preview lists each file with its size and path, and a file that changes before send_draft is not sent. Nothing is sent: returns a draft id and a preview for the user to approve; then send_draft sends it. The text is Markdown, sent the way the IronTeams message box sends it: **bold**, *italic*, `code`, ``` code blocks for logs and commands, `- ` and `1. ` lists for several points, `> ` quotes, tables; [text](https://...) puts a link on words, so a ticket id can carry its link: [AGH-12326](https://linear.app/...). Bare web addresses become links. Each line keeps its own direction, so Arabic and English lines sit on their own sides. The preview lists every word that links elsewhere and where it goes. Write a draft the way the user would type it in chat, not like an agent: short and direct, like a colleague replying. Use the language the user already uses in that conversation (read it first): English with people the user writes to in English, such as colleagues abroad, Arabic only where the user writes Arabic there; when unsure, ask the user. Arabic is Egyptian colloquial, the way Egyptian engineers talk, never formal MSA and never jargon translated into Arabic: tech terms stay in English (تيم not فريق, service not خدمة, reprocess not إعادة معالجة; fail, retry, deploy, fix, call, load and the like stay English). Put ticket ids (AGH-…, PRO-…) and links each on a line of their own: Teams scrambles a line that mixes them with Arabic. Example of the tone: \"لقيت المشكلة. الـ judge service بترجع 503 والسيستم بيعمل mark للـ call إنها failed من غير retry.\"",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    pub(super) async fn draft_message(
        &self,
        Parameters(p): Parameters<DraftMessage>,
    ) -> Result<String, String> {
        let permit = self.gw.conversation("draft_message", &p.chat_id)?;
        let text = p.text.trim_end();
        if text.trim().is_empty() && p.attachments.is_empty() {
            return Err("empty message".into());
        }
        if text.chars().count() > MAX_MESSAGE {
            return Err(format!(
                "the message is longer than {MAX_MESSAGE} characters"
            ));
        }
        let subject = parse_subject(p.subject.as_deref())?;
        if text.trim().is_empty() && subject.is_some() {
            return Err("a subject line needs a message text".into());
        }
        let importance = parse_importance(p.importance.as_deref())?;
        if let Some(when) = p.send_at.as_deref() {
            return self
                .draft_scheduled(&permit, text, when, &p, importance)
                .await;
        }
        if text.trim().is_empty()
            && p.reply_to_message_id.is_some()
            && !matches!(permit.resource(), Resource::Channel(_))
        {
            return Err("a quoted reply needs text".into());
        }
        let files = if p.attachments.is_empty() {
            Vec::new()
        } else {
            let paths = p.attachments.clone();
            // Hashing up to 10 files of 100 MB reads the disk: off the async threads.
            tokio::task::spawn_blocking(move || uploads::prepare(&paths, home_folder().as_deref()))
                .await
                .map_err(|_| "the files could not be checked".to_string())??
        };
        if matches!(permit.resource(), Resource::Channel(_)) {
            let reply_to = p.reply_to_message_id.as_deref();
            return self
                .draft_in_channel(
                    &permit,
                    text,
                    reply_to,
                    subject,
                    files,
                    &p.mentions,
                    importance,
                )
                .await;
        }
        if subject.is_some() {
            return Err("a subject line is only for a new post in a channel".into());
        }
        let chat_id = permit.chat_id().unwrap_or_default().to_string();
        let (placed, who) = self.draft_mentions(&permit, text, &p.mentions).await?;
        let (html, quote, answering) = match &p.reply_to_message_id {
            None => (text_html(&placed.text), None, String::new()),
            Some(id) => {
                let orig = self.recent_message(&permit, id).await?;
                let (mut html, qtd) = quoted_reply(&orig);
                html.push_str(&text_html(&placed.text));
                let answering = format!(
                    "\nIn reply to {} ({}): {}",
                    orig.sender_name,
                    iso_minute(orig.compose_ms),
                    clip(&plain(&orig.content).replace('\n', " "), 200)
                );
                (html, Some(qtd), answering)
            }
        };
        let html = mentions::finish(&html, &placed.mentions);
        let to = self.describe_chat(&permit).await;
        let preview = format!(
            "Send to {to}:{answering}\n---\n{}\n---{}{}",
            shown_text(text),
            extras(text, &files, &who),
            importance_line(importance)
        );
        let action = Action::Message {
            chat_id,
            html,
            quote,
            subject: None,
            client_message_id: client_message_id(now_ms()),
            files,
            mentions: placed.mentions,
            importance,
        };
        Ok(self.keep(action, permit.resource().clone(), preview))
    }

    #[tool(
        description = "Draft the fix of a message the user already sent, in a chat or team channel they have shared with AI for reading and drafting. message_id must be one of the user's own messages among the last 50 there (read_chat shows the ids); somebody else's message is refused. For a reply in a channel thread, name the thread id `<channel id>;messageid=<root message id>` as chat_id. text is the whole new message and replaces the old one; it is Markdown, written like a draft_message text. mentions @mentions people as in draft_message; an edit drops every @mention of the old message that is not named again. attachments adds pictures from this computer (full paths; PNG, JPEG, GIF, WebP) at the end of the message; any other file is refused, and an edit removes the pictures the old message held (the preview says so). The preview shows the old text and the new one. Nothing changes until send_draft.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    pub(super) async fn draft_edit_message(
        &self,
        Parameters(p): Parameters<DraftEditMessage>,
    ) -> Result<String, String> {
        let permit = self.gw.conversation("draft_edit_message", &p.chat_id)?;
        let text = p.text.trim_end();
        if text.trim().is_empty() && p.attachments.is_empty() {
            return Err("empty message".into());
        }
        if text.chars().count() > MAX_MESSAGE {
            return Err(format!(
                "the message is longer than {MAX_MESSAGE} characters"
            ));
        }
        let old = self.recent_message(&permit, &p.message_id).await?;
        if old.sender_mri != self.gw.self_mri() {
            return Err("you can only edit your own messages".into());
        }
        if old.deleted || !old.is_chat_content() {
            return Err("that message is not a text message that can be edited".into());
        }
        let files = if p.attachments.is_empty() {
            Vec::new()
        } else {
            let paths = p.attachments.clone();
            let files = tokio::task::spawn_blocking(move || {
                uploads::prepare(&paths, home_folder().as_deref())
            })
            .await
            .map_err(|_| "the files could not be checked".to_string())??;
            // An edit carries pictures inside the message, nothing else.
            if let Some(f) = files.iter().find(|f| f.inline.is_none()) {
                return Err(format!(
                    "{}: an edit can add pictures only; send other files as a new message with draft_message",
                    f.name
                ));
            }
            files
        };
        let (placed, who) = self.draft_mentions(&permit, text, &p.mentions).await?;
        // An edit replaces the whole body: the quote blocks of a reply (`schema.skype.com/Reply`)
        // and of a forward are kept byte for byte, and only the user's own text changes.
        let quotes = render::split_quote_blocks(&old.content);
        let html = format!(
            "{}{}{}",
            quotes.before,
            mentions::finish(&text_html(&placed.text), &placed.mentions),
            quotes.after
        );
        // A post is edited in its channel, a reply in its thread, as the app does.
        let (chat_id, _, place) = self.message_address(&permit, &old).await?;
        let dropped = if old.mentions.is_empty() {
            ""
        } else {
            "\nThe old message @mentions people: the ones not named again in mentions are removed."
        };
        let lost = match render::image_blocks(&quotes.body).len() {
            0 => String::new(),
            n => format!(
                "\nThe old message holds {n} picture(s): this edit removes them; only pictures named in attachments are in the new message."
            ),
        };
        let preview = format!(
            "Edit your message in {place} (sent {}):\n{}\n---\n{}\n---{}{dropped}{lost}",
            iso_minute(old.compose_ms),
            clip(&plain(&old.content).replace('\n', " "), 200),
            shown_text(text),
            extras(text, &files, &who)
        );
        let action = Action::EditMessage {
            chat_id,
            message_id: old.id,
            html,
            mentions: placed.mentions,
            files,
        };
        Ok(self.keep(action, permit.resource().clone(), preview))
    }

    #[tool(
        description = "Draft deleting one of the user's own recent messages (one of the last 50 of the chat, channel or thread; a post or a reply) in a chat or team channel shared with AI for reading and drafting. Somebody else's message is refused. For a reply in a channel thread, name the thread id `<channel id>;messageid=<root message id>` as chat_id. The preview shows the text being deleted. Everyone in the conversation sees it removed; draft_undelete_message can bring it back only right after. Nothing is deleted until send_draft.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    pub(super) async fn draft_delete_message(
        &self,
        Parameters(p): Parameters<DraftDeleteMessage>,
    ) -> Result<String, String> {
        let permit = self.gw.conversation("draft_delete_message", &p.chat_id)?;
        let m = self.recent_message(&permit, &p.message_id).await?;
        if m.sender_mri != self.gw.self_mri() {
            return Err("you can only delete your own messages".into());
        }
        if m.deleted {
            return Err("that message is already deleted".into());
        }
        if !m.is_chat_content() {
            return Err("that is not a message that can be deleted".into());
        }
        let (chat_id, what, place) = self.message_address(&permit, &m).await?;
        let text = plain(&m.content).replace('\n', " ");
        let shown = if text.is_empty() {
            "(no text: a picture, a file or a voice message)".to_string()
        } else {
            clip(&text, 200)
        };
        let preview = format!(
            "Delete your {what} in {place} (sent {}); everyone there sees it removed:\n---\n{shown}\n---\nIt can only be brought back right after, with draft_undelete_message.",
            iso_minute(m.compose_ms)
        );
        let action = Action::DeleteMessage {
            chat_id,
            message_id: m.id,
        };
        Ok(self.keep(action, permit.resource().clone(), preview))
    }

    #[tool(
        description = "Draft bringing back one of the user's own messages that was deleted a moment ago (it must still show as deleted among the last 50 messages of the chat, channel or thread, and Teams only allows it for a short time). For a reply in a channel thread, name the thread id `<channel id>;messageid=<root message id>` as chat_id. Nothing changes until send_draft.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    pub(super) async fn draft_undelete_message(
        &self,
        Parameters(p): Parameters<DraftUndeleteMessage>,
    ) -> Result<String, String> {
        let permit = self.gw.conversation("draft_undelete_message", &p.chat_id)?;
        let m = self.recent_message(&permit, &p.message_id).await?;
        // A deleted message may come back without its sender: Teams only restores the user's own.
        if !m.sender_mri.is_empty() && m.sender_mri != self.gw.self_mri() {
            return Err("you can only bring back your own messages".into());
        }
        if !m.deleted {
            return Err("that message is not deleted".into());
        }
        let (chat_id, what, place) = self.message_address(&permit, &m).await?;
        let preview = format!(
            "Bring back your {what} in {place} that was sent {} and deleted; everyone there sees it again.",
            iso_minute(m.compose_ms)
        );
        let action = Action::UndeleteMessage {
            chat_id,
            message_id: m.id,
        };
        Ok(self.keep(action, permit.resource().clone(), preview))
    }

    #[tool(
        description = "Draft forwarding one recent message (one of the last 50) of a chat, channel or channel thread to another chat or channel, with an optional note. Both conversations must be shared with AI for reading and drafting. A channel gets it as a new post that reaches everyone in the channel; forwarding into a thread is refused. For a message in a channel thread, name the thread id `<channel id>;messageid=<root message id>` as chat_id. The note is Markdown like a draft_message text; mentions @mentions people in it as in draft_message. The preview names the message, where it comes from and where it goes. Nothing is sent until send_draft.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    pub(super) async fn draft_forward(
        &self,
        Parameters(p): Parameters<DraftForward>,
    ) -> Result<String, String> {
        // Both ends are decided and logged before anything is fetched.
        let from = self.gw.conversation("draft_forward", &p.chat_id)?;
        let to = self.gw.conversation("draft_forward", &p.to_chat_id)?;
        if to.thread().is_some() {
            return Err("forward to a chat or to a channel itself, not into a thread".into());
        }
        if from.resource() == to.resource() {
            return Err("forward it to another conversation than the one it is in".into());
        }
        let note = p.note.as_deref().map(str::trim).unwrap_or_default();
        if note.chars().count() > MAX_MESSAGE {
            return Err(format!("the note is longer than {MAX_MESSAGE} characters"));
        }
        if note.is_empty() && p.mentions.iter().any(|m| !m.trim().is_empty()) {
            return Err("mentions need a note to carry them".into());
        }
        let m = self.recent_message(&from, &p.message_id).await?;
        if m.deleted || !m.is_chat_content() {
            return Err("that message cannot be forwarded".into());
        }
        let (from_id, what, from_place) = self.message_address(&from, &m).await?;
        let (placed, who) = self.draft_mentions(&to, note, &p.mentions).await?;
        let (to_place, reach) = match to.resource() {
            Resource::Channel(_) => (
                self.describe_channel(&to).await?,
                " (a new post that reaches everyone in the channel)",
            ),
            _ => (self.describe_chat(&to).await, ""),
        };
        let with_note = if note.is_empty() {
            String::new()
        } else {
            format!(
                "\nWith the note:\n---\n{note}\n---{}",
                extras(note, &[], &who)
            )
        };
        let preview = format!(
            "Forward {} from {from_place} to {to_place}{reach}.{with_note}",
            about(&m, what)
        );
        let action = Action::Forward {
            from: from_id,
            message_id: m.id,
            to: to.conversation_id().unwrap_or_default().to_string(),
            note_html: if note.is_empty() {
                String::new()
            } else {
                mentions::finish(&text_html(&placed.text), &placed.mentions)
            },
            mentions: placed.mentions,
        };
        Ok(self.keep(action, to.resource().clone(), preview))
    }

    #[tool(
        description = "Draft pinning a recent message (one of the last 50) of a chat shared with AI for reading and drafting, for everyone in the chat, or with unpin=true unpinning it. Chats only: pinning in a team channel is not supported by IronTeams, so a channel is refused. Nothing changes until send_draft.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    pub(super) async fn draft_pin_message(
        &self,
        Parameters(p): Parameters<DraftPinMessage>,
    ) -> Result<String, String> {
        let permit = self.gw.conversation("draft_pin_message", &p.chat_id)?;
        if matches!(permit.resource(), Resource::Channel(_)) {
            return Err(PIN_NOT_IN_CHANNELS.into());
        }
        let m = self.recent_message(&permit, &p.message_id).await?;
        if m.deleted || !m.is_chat_content() {
            return Err("that message cannot be pinned".into());
        }
        let to = self.describe_chat(&permit).await;
        let verb = if p.unpin { "Unpin" } else { "Pin" };
        let preview = format!(
            "{verb} this message for everyone in {to}: {}",
            about(&m, "message")
        );
        let action = Action::PinMessage {
            chat_id: permit.chat_id().unwrap_or_default().to_string(),
            message_id: m.id,
            pinned: !p.unpin,
        };
        Ok(self.keep(action, permit.resource().clone(), preview))
    }

    #[tool(
        description = "Draft saving a recent message (one of the last 50) of a chat or team channel shared with AI for reading and drafting, to the user's saved messages in Teams (only the user sees that), or with unsave=true taking it off again. For a reply in a channel thread, name the thread id `<channel id>;messageid=<root message id>` as chat_id. Nothing changes until send_draft.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    pub(super) async fn draft_save_message(
        &self,
        Parameters(p): Parameters<DraftSaveMessage>,
    ) -> Result<String, String> {
        let permit = self.gw.conversation("draft_save_message", &p.chat_id)?;
        let m = self.recent_message(&permit, &p.message_id).await?;
        if m.deleted || !m.is_chat_content() {
            return Err("that message cannot be saved".into());
        }
        let (_, what, place) = self.message_address(&permit, &m).await?;
        // Teams keys a saved message by its conversation and by the post it belongs to.
        let root_id = permit
            .thread()
            .map(str::to_string)
            .or_else(|| m.parent_id.clone())
            .unwrap_or_else(|| m.id.clone());
        let preview = if p.unsave {
            format!(
                "Take this message off the user's saved messages in {place}: {} (only the user sees their saved messages)",
                about(&m, what)
            )
        } else {
            format!(
                "Save this message for the user in {place}: {} (it shows in their saved messages; only the user sees that)",
                about(&m, what)
            )
        };
        let action = Action::SaveMessage {
            chat_id: permit.conversation_id().unwrap_or_default().to_string(),
            root_id,
            message_id: m.id,
            saved: !p.unsave,
        };
        Ok(self.keep(action, permit.resource().clone(), preview))
    }

    #[tool(
        description = "List the messages the user scheduled in a chat shared with AI (draft_message with send_at makes them): id | sends at (UTC) | text. draft_cancel_scheduled takes one back.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    pub(super) async fn list_scheduled(
        &self,
        Parameters(p): Parameters<ListScheduled>,
    ) -> Result<String, String> {
        let permit = self.gw.chat_conversation("list_scheduled", &p.chat_id)?;
        let waiting = self.gw.scheduled(&permit).await?;
        if waiting.is_empty() {
            return Ok("No scheduled messages in this chat.".into());
        }
        Ok(waiting
            .iter()
            .map(|m| {
                format!(
                    "{} | {} | {}",
                    m.id,
                    iso_minute(m.send_at_ms),
                    clip(&plain(&m.html).replace('\n', " "), 200)
                )
            })
            .collect::<Vec<_>>()
            .join("\n"))
    }

    #[tool(
        description = "Draft cancelling a message the user scheduled in a chat shared with AI for reading and drafting (scheduled_id from list_scheduled). The preview shows the message and when it would have gone. Nothing changes until send_draft.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    pub(super) async fn draft_cancel_scheduled(
        &self,
        Parameters(p): Parameters<DraftCancelScheduled>,
    ) -> Result<String, String> {
        let permit = self
            .gw
            .chat_conversation("draft_cancel_scheduled", &p.chat_id)?;
        let waiting = self.gw.scheduled(&permit).await?;
        let id = p.scheduled_id.trim();
        let Some(m) = waiting.iter().find(|m| m.id == id) else {
            return Err("no message with that id is scheduled in this chat".into());
        };
        let to = self.describe_chat(&permit).await;
        let preview = format!(
            "Cancel the message scheduled for {to} at {} (UTC); it will not be sent:\n---\n{}\n---",
            iso_minute(m.send_at_ms),
            clip(&plain(&m.html), 2000)
        );
        let action = Action::CancelScheduled {
            chat_id: permit.chat_id().unwrap_or_default().to_string(),
            id: m.id.clone(),
        };
        Ok(self.keep(action, permit.resource().clone(), preview))
    }

    #[tool(
        description = "Draft marking a chat (shared with AI for reading and drafting; not a channel) as unread again, from its newest message on, so it shows as unread for the user. Nothing changes until send_draft.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    pub(super) async fn draft_mark_unread(
        &self,
        Parameters(p): Parameters<DraftMarkUnread>,
    ) -> Result<String, String> {
        let permit = self.gw.chat_conversation("draft_mark_unread", &p.chat_id)?;
        let page = self.gw.messages(&permit, None, 20).await?;
        let mut shown: Vec<Message> = page
            .messages
            .into_iter()
            .filter(Message::is_chat_content)
            .collect();
        shown.sort_by_key(|m| m.compose_ms);
        let newest = shown.last().ok_or("the chat has no messages")?;
        // The chat turns unread from the newest message: the one before it is the bookmark, and
        // a chat with a single message is marked from its very start.
        let previous_id = match shown.len().checked_sub(2).and_then(|i| shown.get(i)) {
            Some(prev) => prev.id.clone(),
            None => "0".to_string(),
        };
        let to = self.describe_chat(&permit).await;
        let preview = format!(
            "Mark {to} as unread, from the message of {} on.",
            iso_minute(newest.compose_ms)
        );
        let action = Action::MarkUnread {
            chat_id: permit.chat_id().unwrap_or_default().to_string(),
            previous_id,
        };
        Ok(self.keep(action, permit.resource().clone(), preview))
    }

    #[tool(
        description = "Draft a reaction to a message in a chat or team channel the user has shared with AI for reading and drafting, or with remove=true the removal of the user's own reaction (refused when the user has not reacted that way). For a reply in a channel thread, name the thread id `<channel id>;messageid=<root message id>` as chat_id. Nothing is sent until send_draft.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    pub(super) async fn draft_reaction(
        &self,
        Parameters(p): Parameters<DraftReaction>,
    ) -> Result<String, String> {
        let permit = self.gw.conversation("draft_reaction", &p.chat_id)?;
        if !REACTIONS.contains(&p.reaction.as_str()) {
            return Err(format!(
                "unknown reaction: use one of {}",
                REACTIONS.join(", ")
            ));
        }
        let m = self.recent_message(&permit, &p.message_id).await?;
        // A post is reacted to in its channel, a reply in its thread, as the app does.
        let (chat_id, what, place) = self.message_address(&permit, &m).await?;
        let preview = if p.remove {
            let mine = m
                .reactions
                .iter()
                .any(|r| r.key == p.reaction && r.users.iter().any(|u| u == self.gw.self_mri()));
            if !mine {
                return Err(format!(
                    "the user has not reacted {} to that message, so there is nothing to remove",
                    p.reaction
                ));
            }
            format!(
                "Remove your {} reaction in {place} from {}",
                p.reaction,
                about(&m, what)
            )
        } else {
            format!("React {} in {place} to {}", p.reaction, about(&m, what))
        };
        let action = Action::Reaction {
            chat_id,
            message_id: p.message_id,
            key: p.reaction,
            remove: p.remove,
        };
        Ok(self.keep(action, permit.resource().clone(), preview))
    }

    #[tool(
        description = "Draft marking a chat (shared with AI for reading and drafting; not a channel) as read, up to its newest message. Nothing changes until send_draft.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    pub(super) async fn draft_mark_read(
        &self,
        Parameters(p): Parameters<DraftMarkRead>,
    ) -> Result<String, String> {
        let permit = self.gw.chat_conversation("draft_mark_read", &p.chat_id)?;
        let page = self.gw.messages(&permit, None, 5).await?;
        let newest = page
            .messages
            .into_iter()
            .max_by_key(|m| m.compose_ms)
            .ok_or("the chat has no messages")?;
        let to = self.describe_chat(&permit).await;
        let preview = format!(
            "Mark {to} as read, up to the message of {}.",
            iso_minute(newest.compose_ms)
        );
        let action = Action::MarkRead {
            chat_id: permit.chat_id().unwrap_or_default().to_string(),
            message: Box::new(newest),
        };
        Ok(self.keep(action, permit.resource().clone(), preview))
    }

    #[tool(
        description = "Draft setting the user's Teams status (Available, Busy, DoNotDisturb, BeRightBack, Away, Offline) for some minutes, or Reset to the automatic status. Refused in this version of IronTeams. Nothing changes until send_draft.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    pub(super) async fn draft_presence(
        &self,
        Parameters(p): Parameters<DraftPresence>,
    ) -> Result<String, String> {
        let permit = self.gw.permit("draft_presence", Resource::SelfStatus)?;
        let availability = parse_availability(&p.availability)?;
        let (until_iso, preview) = match availability {
            None => (None, "Reset your status to automatic.".to_string()),
            Some(a) => {
                let minutes = p.minutes.unwrap_or(60).clamp(5, 1440);
                let until = now_ms() + i64::from(minutes) * 60_000;
                (
                    Some(calendar::format_iso_ms(until)),
                    format!(
                        "Set your status to {} until {} (UTC).",
                        a.as_str(),
                        iso_minute(until)
                    ),
                )
            }
        };
        Ok(self.keep(
            Action::Presence {
                availability,
                until_iso,
            },
            permit.resource().clone(),
            preview,
        ))
    }

    #[tool(
        description = "Draft the user's Teams status message (empty text clears it). Refused in this version of IronTeams. Nothing changes until send_draft.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    pub(super) async fn draft_status_note(
        &self,
        Parameters(p): Parameters<DraftStatusNote>,
    ) -> Result<String, String> {
        let permit = self.gw.permit("draft_status_note", Resource::SelfStatus)?;
        let text = p.text.trim().to_string();
        if text.chars().count() > MAX_NOTE {
            return Err(format!(
                "a status message has at most {MAX_NOTE} characters"
            ));
        }
        let (until_iso, preview) = if text.is_empty() {
            (None, "Clear your status message.".to_string())
        } else {
            let until = now_ms() + i64::from(p.hours.unwrap_or(8).clamp(1, 168)) * 3_600_000;
            (
                Some(calendar::format_iso_ms(until)),
                format!(
                    "Set your status message until {} (UTC):\n---\n{text}\n---",
                    iso_minute(until)
                ),
            )
        };
        Ok(self.keep(
            Action::StatusNote { text, until_iso },
            permit.resource().clone(),
            preview,
        ))
    }

    #[tool(
        description = "Draft an answer (accept, tentative or decline) to a Teams meeting invitation, if the user allowed calendar and people and allowed drafting in the meeting's chat; the organizer gets it. Nothing is sent until send_draft.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    pub(super) async fn draft_meeting_response(
        &self,
        Parameters(p): Parameters<DraftMeetingResponse>,
    ) -> Result<String, String> {
        // The calendar switch, then the meeting chat's setting (it must allow drafting).
        let (permit, d) = self
            .gw
            .meeting("draft_meeting_response", &p.event_id)
            .await?;
        let rsvp = parse_rsvp(&p.response)?;
        let meeting_chat = permit
            .meeting_chat()
            .ok_or_else(|| REFUSAL_MEETING.to_string())?
            .to_string();
        if d.is_organizer {
            return Err("you organize this meeting; there is nothing to answer".into());
        }
        let comment = p.comment.unwrap_or_default().trim().to_string();
        let e = &d.event;
        let mut preview = format!(
            "Answer {:?} to \"{}\" ({} - {} UTC) from {}; the organizer gets your answer.",
            rsvp,
            e.subject,
            iso_minute(e.start_ms),
            iso_minute(e.end_ms),
            e.organizer_name
        );
        if !comment.is_empty() {
            preview.push_str(&format!("\nNote:\n---\n{comment}\n---"));
        }
        let action = Action::MeetingResponse {
            event_id: p.event_id,
            meeting_chat,
            rsvp,
            comment,
        };
        Ok(self.keep(action, permit.resource().clone(), preview))
    }

    #[tool(
        description = "Send (do) a draft the user has approved in this conversation. Never call it without that approval. Refused when the user no longer allows drafting for what the draft touches.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
    pub(super) async fn send_draft(
        &self,
        Parameters(p): Parameters<DraftId>,
    ) -> Result<String, String> {
        // A paused session refuses before the draft is touched.
        let call = self.gw.begin("send_draft")?;
        let now = now_ms();
        let taken = self.drafts().take(&p.draft_id, now);
        let draft = match taken {
            Ok(d) => d,
            Err(e) => {
                let outcome = match e {
                    DraftError::Unknown => "unknown_draft",
                    DraftError::Expired => "expired",
                };
                self.gw.audit().record(now, "-", None, &p.draft_id, outcome);
                tracing::info!(outcome, "mcp: send_draft did not run");
                self.gw.finish(call, &[])?;
                return Err(e.to_string());
            }
        };
        let (kind, target) = (
            draft.action.kind(),
            draft.action.target().map(str::to_string),
        );
        // The same resource the draft froze, with the level it needs now, checked again.
        // A forward needs the conversation it comes from as well as the one it goes to.
        let checked = self
            .gw
            .permit("send_draft", draft.resource.clone())
            .and_then(|permit| match draft.action.source() {
                None => Ok(permit),
                Some(Ok(from)) => self.gw.permit("send_draft", from).map(|_| permit),
                Some(Err(_)) => Err(REFUSAL.to_string()),
            });
        let permit = match checked {
            Ok(permit) => permit,
            Err(refusal) => {
                self.gw
                    .audit()
                    .record(now, kind, target.as_deref(), &p.draft_id, "refused");
                tracing::info!(kind, outcome = "refused", "mcp: draft not sent");
                return Err(refusal);
            }
        };
        let sent_at = std::time::Instant::now();
        let result = self.gw.execute(&permit, &draft.action).await;
        tracing::info!(
            kind,
            outcome = if result.is_ok() { "sent" } else { "failed" },
            elapsed_ms = sent_at.elapsed().as_millis() as u64,
            "mcp: draft sent"
        );
        self.gw.audit().record(
            now_ms(),
            kind,
            target.as_deref(),
            &p.draft_id,
            if result.is_ok() { "sent" } else { "failed" },
        );
        match result {
            Ok(()) => {
                let mut answer = format!("Done.\n{}", draft.preview);
                // A message sent for the user brings them back from a hand-set Be right back or
                // Appear away: their status goes back to automatic, and the model may say so.
                if matches!(draft.action, Action::Message { .. })
                    && let Some(was) = self.gw.reset_status_after_message().await
                {
                    answer.push_str(&format!(
                        "\n\nThe user's status was reset from {} to automatic because a message was sent for them.",
                        was.label()
                    ));
                }
                Ok(self.with_update_note(answer))
            }
            Err(e) => Err(format!(
                "{e} The draft is used up; check the chat before you draft it again."
            )),
        }
    }

    #[tool(
        description = "Throw a draft away.",
        annotations(read_only_hint = true, idempotent_hint = true)
    )]
    pub(super) async fn discard_draft(
        &self,
        Parameters(p): Parameters<DraftId>,
    ) -> Result<String, String> {
        let call = self.gw.begin("discard_draft")?;
        let done = self.drafts().discard(&p.draft_id);
        self.gw.finish(call, &[])?;
        let answer = if done { "Discarded." } else { "No such draft." };
        Ok(answer.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn availability_names_are_exact() {
        assert_eq!(parse_availability("Busy"), Ok(Some(Availability::Busy)));
        assert_eq!(
            parse_availability("DoNotDisturb"),
            Ok(Some(Availability::DoNotDisturb))
        );
        assert_eq!(parse_availability("Reset"), Ok(None));
        assert!(
            parse_availability("BusyIdle").is_err(),
            "a reported value, not a choice"
        );
        assert!(parse_availability("busy").is_err());
        assert!(parse_availability("").is_err());
    }

    #[test]
    fn meeting_answers_are_three() {
        assert_eq!(parse_rsvp("accept"), Ok(Rsvp::Accept));
        assert_eq!(parse_rsvp(" Tentative "), Ok(Rsvp::Tentative));
        assert_eq!(parse_rsvp("DECLINE"), Ok(Rsvp::Decline));
        assert!(parse_rsvp("maybe").is_err());
    }

    #[test]
    fn a_draft_reply_says_nothing_was_sent_and_how_to_send() {
        let r = draft_reply("draft-1-1", "Send to your own notes:\n---\nhi\n---");
        assert!(r.starts_with("Draft draft-1-1. Nothing has been sent."));
        assert!(r.contains("send_draft with draft_id \"draft-1-1\""));
        assert!(r.contains("10 minutes"));
    }
}
