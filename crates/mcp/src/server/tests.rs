//! The gate, tested through the tools: what a refused call returns, what it fetches (nothing),
//! and what a list, a search and a catch-up leave out.

use super::Server;
use super::attachments::MAX_SIDE;
use super::auto_reply::{AutoReply, HoldReply, SourceKind};
use super::day::MyDay;
use super::read::{
    CalendarAgenda, CatchUp, FindFreeTime, FindPeople, GetPresence, ListChats, MeetingDetail,
    ReadAttachment, ReadChat, ReadMeetingTranscript, SearchMessages, TranscribeVoice,
};
use super::text::{
    VOICE_ELEVENLABS_LABEL, VOICE_NO_SPEECH, VOICE_NOT_TRANSCRIBED, VOICE_TEAMS_LABEL,
    VOICE_WHISPER_LABEL,
};
use super::watch::{UnwatchConversation, WatchConversation};
use super::write::{
    DraftCancelScheduled, DraftDeleteMessage, DraftEditMessage, DraftForward, DraftId,
    DraftMarkRead, DraftMarkUnread, DraftMeetingResponse, DraftMessage, DraftPinMessage,
    DraftPresence, DraftReaction, DraftSaveMessage, DraftStatusNote, DraftUndeleteMessage,
    ListScheduled,
};
use crate::access_log::{AUDIT_FILE, hash_id};
use crate::gateway::{
    ATTACHMENT_OUTSIDE, ATTACHMENT_TOO_LARGE, ATTACHMENT_UNREADABLE, AttachmentKind,
    MAX_IMAGE_DOWNLOAD, NOTHING_ENABLED, REFUSAL_LOG, Transcription, no_message,
    transcribe_not_ready,
};
use crate::policy::{
    Gate, Level, Master, Need, REFUSAL, REFUSAL_ACCOUNT_PAUSED, REFUSAL_CALENDAR_PEOPLE,
    REFUSAL_MASTER_PAUSED, REFUSAL_MEETING, REFUSAL_NEWER, REFUSAL_SELF_STATUS, REFUSAL_UNREADABLE,
    ResourceKind, TOOL_GATES, footer, gate_of,
};
use crate::testing::*;
use base64::Engine as _;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use std::sync::atomic::Ordering;
use stt::db::Status;

mod auto_reply;
mod meeting_transcripts;
mod message_actions;
mod my_day;
mod status_back;
mod waiting;

const ALL_TOOLS: [&str; 36] = [
    "list_chats",
    "read_chat",
    "read_meeting_transcript",
    "catch_up",
    "my_day",
    "waiting_on_me",
    "search_messages",
    "read_attachment",
    "transcribe_voice",
    "find_people",
    "get_presence",
    "calendar_agenda",
    "meeting_detail",
    "find_free_time",
    "draft_message",
    "draft_edit_message",
    "draft_delete_message",
    "draft_undelete_message",
    "draft_reaction",
    "draft_forward",
    "draft_pin_message",
    "draft_save_message",
    "draft_mark_read",
    "draft_mark_unread",
    "draft_presence",
    "draft_status_note",
    "draft_meeting_response",
    "auto_reply",
    "hold_reply",
    "send_draft",
    "discard_draft",
    "watch_conversation",
    "unwatch_conversation",
    "list_watches",
    "list_scheduled",
    "draft_cancel_scheduled",
];

/// A tool result as text: its text blocks, and `[image <type>]` for each image block.
fn result_text(r: &CallToolResult) -> String {
    r.content
        .iter()
        .map(|c| match (c.as_text(), c.as_image()) {
            (Some(t), _) => t.text.clone(),
            (None, Some(i)) => format!("[image {}]", i.mime_type),
            _ => "[other content]".to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Runs one tool with fixed arguments; `chat` is the conversation id the chat tools name.
async fn call(s: &Server, tool: &str, chat: &str) -> Result<String, String> {
    let c = || chat.to_string();
    match tool {
        "read_attachment" => open(s, chat, ATTACHMENT_MESSAGE, AttachmentKind::Image, 1)
            .await
            .map(|r| result_text(&r)),
        "transcribe_voice" => transcribe(s, chat, 4).await.map(|r| result_text(&r)),
        "list_chats" => {
            s.list_chats(Parameters(ListChats {
                unread_only: false,
                limit: None,
            }))
            .await
        }
        "read_chat" => {
            s.read_chat(Parameters(ReadChat {
                chat_id: c(),
                limit: None,
                before_ms: None,
            }))
            .await
        }
        "catch_up" => s.catch_up(Parameters(CatchUp { since_hours: None })).await,
        "my_day" => s.my_day(Parameters(MyDay { since_hours: None })).await,
        "waiting_on_me" => s.waiting_on_me().await,
        "read_meeting_transcript" => {
            s.read_meeting_transcript(Parameters(ReadMeetingTranscript {
                chat_id: c(),
                message_id: None,
                from_line: None,
            }))
            .await
        }
        "search_messages" => {
            s.search_messages(Parameters(SearchMessages {
                query: "lunch".into(),
                chat_id: None,
                from_person: None,
                limit: None,
            }))
            .await
        }
        "find_people" => {
            s.find_people(Parameters(FindPeople {
                query: "sam".into(),
            }))
            .await
        }
        "get_presence" => {
            s.get_presence(Parameters(GetPresence {
                people: vec!["8:orgid:other".into()],
            }))
            .await
        }
        "calendar_agenda" => {
            s.calendar_agenda(Parameters(CalendarAgenda {
                from_day: None,
                days: None,
            }))
            .await
        }
        "meeting_detail" => {
            s.meeting_detail(Parameters(MeetingDetail {
                event_id: "E1".into(),
            }))
            .await
        }
        "find_free_time" => {
            s.find_free_time(Parameters(FindFreeTime {
                attendees: vec![],
                duration_minutes: None,
                within_days: None,
            }))
            .await
        }
        "draft_message" => {
            s.draft_message(Parameters(DraftMessage {
                chat_id: c(),
                text: "hi".into(),
                reply_to_message_id: None,
                subject: None,
                attachments: vec![],
                mentions: vec![],
                importance: None,
                send_at: None,
            }))
            .await
        }
        "draft_edit_message" => {
            s.draft_edit_message(Parameters(DraftEditMessage {
                chat_id: c(),
                message_id: "5000".into(),
                text: "hi".into(),
                mentions: vec![],
                attachments: vec![],
            }))
            .await
        }
        "draft_delete_message" => {
            s.draft_delete_message(Parameters(DraftDeleteMessage {
                chat_id: c(),
                message_id: "5000".into(),
            }))
            .await
        }
        "draft_undelete_message" => {
            s.draft_undelete_message(Parameters(DraftUndeleteMessage {
                chat_id: c(),
                message_id: "5000".into(),
            }))
            .await
        }
        "draft_reaction" => {
            s.draft_reaction(Parameters(DraftReaction {
                chat_id: c(),
                message_id: "5000".into(),
                reaction: "like".into(),
                remove: false,
            }))
            .await
        }
        "draft_forward" => {
            s.draft_forward(Parameters(DraftForward {
                chat_id: c(),
                message_id: "5000".into(),
                // Another conversation than the one named, so only the gate can refuse it.
                to_chat_id: if chat == NOTES { ALLOWED } else { NOTES }.into(),
                note: None,
                mentions: vec![],
            }))
            .await
        }
        "draft_pin_message" => {
            s.draft_pin_message(Parameters(DraftPinMessage {
                chat_id: c(),
                message_id: "5000".into(),
                unpin: false,
            }))
            .await
        }
        "draft_save_message" => {
            s.draft_save_message(Parameters(DraftSaveMessage {
                chat_id: c(),
                message_id: "5000".into(),
                unsave: false,
            }))
            .await
        }
        "draft_mark_read" => {
            s.draft_mark_read(Parameters(DraftMarkRead { chat_id: c() }))
                .await
        }
        "draft_mark_unread" => {
            s.draft_mark_unread(Parameters(DraftMarkUnread { chat_id: c() }))
                .await
        }
        "list_scheduled" => {
            s.list_scheduled(Parameters(ListScheduled { chat_id: c() }))
                .await
        }
        "draft_cancel_scheduled" => {
            s.draft_cancel_scheduled(Parameters(DraftCancelScheduled {
                chat_id: c(),
                scheduled_id: "s1".into(),
            }))
            .await
        }
        "draft_presence" => {
            s.draft_presence(Parameters(DraftPresence {
                availability: "Busy".into(),
                minutes: None,
            }))
            .await
        }
        "draft_status_note" => {
            s.draft_status_note(Parameters(DraftStatusNote {
                text: "hi".into(),
                hours: None,
            }))
            .await
        }
        "draft_meeting_response" => {
            s.draft_meeting_response(Parameters(DraftMeetingResponse {
                event_id: "E1".into(),
                response: "accept".into(),
                comment: None,
            }))
            .await
        }
        "auto_reply" => {
            s.auto_reply(Parameters(AutoReply {
                chat_id: c(),
                answers_message_id: "5000".into(),
                text: "hi".into(),
                source_kind: SourceKind::Other,
                source: "the release notes".into(),
            }))
            .await
        }
        "hold_reply" => {
            s.hold_reply(Parameters(HoldReply {
                chat_id: c(),
                answers_message_id: "5000".into(),
                text: "hi".into(),
                reason: "not sure".into(),
            }))
            .await
        }
        "send_draft" => {
            s.send_draft(Parameters(DraftId {
                draft_id: "draft-none".into(),
            }))
            .await
        }
        "discard_draft" => {
            s.discard_draft(Parameters(DraftId {
                draft_id: "draft-none".into(),
            }))
            .await
        }
        "watch_conversation" => {
            s.watch_conversation(Parameters(WatchConversation {
                chat_id: c(),
                mentions_only: false,
                from: vec![],
                keywords: vec![],
            }))
            .await
        }
        "unwatch_conversation" => {
            s.unwatch_conversation(Parameters(UnwatchConversation { chat_id: c() }))
                .await
        }
        "list_watches" => s.list_watches().await,
        other => panic!("no test arguments for {other}"),
    }
}

/// Nothing a blocked conversation (the blocked chat, the blocked channel) holds may appear in any
/// output.
fn assert_no_blocked_content(out: &str, what: &str) {
    for secret in [
        BLOCKED,
        "blocked@thread",
        BLOCKED_TITLE,
        BLOCKED_TEXT,
        BLOCKED_SENDER,
        "hunter2",
        "abc123",
        "def456",
        &TOTAL.to_string(),
    ] {
        assert!(
            !out.contains(secret),
            "{what}: leaked {secret:?} in:\n{out}"
        );
    }
    for secret in CHANNEL_SECRETS {
        assert!(
            !out.contains(secret),
            "{what}: leaked {secret:?} in:\n{out}"
        );
    }
}

/// The ids a conversation tool may be given for the blocked channel.
fn blocked_channel_ids() -> [String; 2] {
    [
        CHANNEL_BLOCKED.to_string(),
        thread_of(CHANNEL_BLOCKED, BLOCKED_ROOT),
    ]
}

/// Whether `tool` names one conversation (and so must refuse a blocked one with `REFUSAL`).
fn names_one_conversation(tool: &str) -> bool {
    matches!(
        gate_of(tool),
        Some(Gate::Resource {
            kind: ResourceKind::Chat,
            ..
        })
    ) && !matches!(
        tool,
        "list_chats" | "catch_up" | "waiting_on_me" | "search_messages" | "my_day"
    )
}

// --- the table covers every tool ---

#[test]
fn every_registered_tool_has_a_gate_and_every_gate_a_tool() {
    let mut registered: Vec<String> = Server::read_router()
        .list_all()
        .iter()
        .chain(Server::write_router().list_all().iter())
        .chain(Server::watch_router().list_all().iter())
        .chain(Server::day_router().list_all().iter())
        .chain(Server::waiting_router().list_all().iter())
        .chain(Server::auto_reply_router().list_all().iter())
        .map(|t| t.name.to_string())
        .collect();
    registered.sort();
    let mut gated: Vec<String> = TOOL_GATES.iter().map(|t| t.tool.to_string()).collect();
    gated.sort();
    assert_eq!(registered, gated, "TOOL_GATES and the routers disagree");
    let mut mine: Vec<String> = ALL_TOOLS.iter().map(|t| t.to_string()).collect();
    mine.sort();
    assert_eq!(registered, mine, "a tool has no row in this test's matrix");
}

#[test]
fn drafts_are_asked_to_sound_like_a_person_in_the_tool_and_the_server_instructions() {
    let tools = Server::write_router().list_all();
    let draft = tools
        .iter()
        .find(|t| t.name == "draft_message")
        .expect("draft_message");
    let description = draft.description.as_deref().unwrap_or_default();
    for text in [description, super::INSTRUCTIONS] {
        for needle in [
            "not like an agent",
            "the language the user already uses in that conversation",
            "English with people the user writes to in English",
            "Egyptian colloquial",
            "never formal MSA",
            "تيم not فريق",
            "service not خدمة",
            "reprocess not إعادة معالجة",
            "AGH-",
            "PRO-",
            "a line of their own",
            "الـ judge service بترجع 503",
        ] {
            assert!(text.contains(needle), "missing {needle:?} in {text}");
        }
    }
}

// --- the matrix: every tool under every condition ---

#[tokio::test]
async fn a_paused_or_unreadable_session_refuses_every_tool_and_fetches_nothing() {
    for (name, text) in [
        ("master", REFUSAL_MASTER_PAUSED),
        ("account", REFUSAL_ACCOUNT_PAUSED),
        ("unreadable", REFUSAL_UNREADABLE),
    ] {
        let h = harness();
        h.allow(ALLOWED, Level::ReadDraft);
        h.allow(CHANNEL, Level::Read);
        let scope = h.scope.clone();
        h.set(|p| p.scope_entry(&scope).calendar_people = true);
        match name {
            "master" => h.set(|p| p.master = Master::Paused),
            "account" => h.set(|p| p.scope_entry(&scope).paused = true),
            _ => std::fs::write(h.state_path(), b"{broken").unwrap(),
        }
        let s = h.server();
        let ids = [
            ALLOWED.to_string(),
            BLOCKED.to_string(),
            CHANNEL.to_string(),
            thread_of(CHANNEL, ROOT),
            CHANNEL_BLOCKED.to_string(),
            thread_of(CHANNEL_BLOCKED, BLOCKED_ROOT),
            format!("{CHANNEL};messageid=abc"),
        ];
        for tool in ALL_TOOLS {
            for chat in &ids {
                assert_eq!(
                    call(&s, tool, chat).await,
                    Err(text.to_string()),
                    "{name}: {tool} on {chat}"
                );
            }
        }
        assert!(h.fake.calls().is_empty(), "{name}: {:?}", h.fake.calls());
    }
}

#[tokio::test]
async fn a_blocked_chat_is_never_fetched_by_any_tool_at_any_level() {
    for level in [
        None,
        Some(Level::Read),
        Some(Level::ReadDraft),
        Some(Level::ReadReply),
    ] {
        let h = harness();
        // The allowed chat gets `level`; BLOCKED never gets an entry.
        if let Some(l) = level {
            h.allow(ALLOWED, l);
        }
        let scope = h.scope.clone();
        h.set(|p| p.scope_entry(&scope).calendar_people = true);
        let s = h.server();
        for tool in ALL_TOOLS {
            let out = call(&s, tool, BLOCKED).await;
            let text = out.clone().unwrap_or_else(|e| e);
            assert_no_blocked_content(&text, &format!("{tool} at {level:?}"));
            if names_one_conversation(tool) {
                assert_eq!(
                    out,
                    Err(REFUSAL.to_string()),
                    "{tool} named the blocked chat"
                );
            }
        }
        assert!(!h.fake.fetched(BLOCKED), "{level:?}: {:?}", h.fake.calls());
        assert!(!h.fake.fetched("execute"), "{level:?}: nothing was sent");
    }
}

#[tokio::test]
async fn a_blocked_channel_is_never_fetched_by_any_tool_at_any_level() {
    // The chat and the allowed channel get `level`; the blocked channel never gets an entry.
    for level in [
        None,
        Some(Level::Read),
        Some(Level::ReadDraft),
        Some(Level::ReadReply),
    ] {
        let h = harness();
        if let Some(l) = level {
            h.allow(ALLOWED, l);
            h.allow(CHANNEL, l);
        }
        let scope = h.scope.clone();
        h.set(|p| p.scope_entry(&scope).calendar_people = true);
        let s = h.server();
        for tool in ALL_TOOLS {
            for id in blocked_channel_ids() {
                let out = call(&s, tool, &id).await;
                let text = out.clone().unwrap_or_else(|e| e);
                assert_no_blocked_content(&text, &format!("{tool} on {id} at {level:?}"));
                if names_one_conversation(tool) {
                    assert_eq!(out, Err(REFUSAL.to_string()), "{tool} named {id}");
                }
            }
        }
        assert!(
            !h.fake.fetched(CHANNEL_BLOCKED) && !h.fake.fetched("hidden@thread"),
            "{level:?}: {:?}",
            h.fake.calls()
        );
        assert!(!h.fake.fetched("execute"), "{level:?}: nothing was sent");
    }
}

#[tokio::test]
async fn an_allowed_channel_is_read_listed_searched_and_caught_up_on() {
    let h = harness();
    h.allow(CHANNEL, Level::Read);
    let s = h.server();
    let read = call(&s, "read_chat", CHANNEL).await.unwrap();
    assert!(read.contains(&format!("body of {CHANNEL}")), "{read}");
    let thread = thread_of(CHANNEL, ROOT);
    let read = call(&s, "read_chat", &thread).await.unwrap();
    assert!(
        read.contains(&format!("body of {thread}")),
        "the thread: {read}"
    );
    let list = call(&s, "list_chats", CHANNEL).await.unwrap();
    assert!(
        list.contains(&format!("{CHANNEL} | channel | {CHANNEL_NAME} | ")),
        "{list}"
    );
    let search = call(&s, "search_messages", CHANNEL).await.unwrap();
    assert!(search.contains("channel post text"), "{search}");
    assert!(search.contains("channel reply text"), "{search}");
    assert!(
        search.contains(&thread),
        "a reply names its thread, which read_chat reads: {search}"
    );
    let caught = call(&s, "catch_up", CHANNEL).await.unwrap();
    assert!(caught.contains("Chan Nel"), "{caught}");
    assert!(caught.contains("channel mention text"), "{caught}");
    assert!(caught.contains(&format!("{CHANNEL} | channel | {CHANNEL_NAME} | ")));
    for (tool, out) in [
        ("read_chat", &read),
        ("list_chats", &list),
        ("search_messages", &search),
        ("catch_up", &caught),
    ] {
        assert_no_blocked_content(out, tool);
        assert!(
            !out.contains(ALLOWED_TITLE),
            "{tool}: the chat is not shared"
        );
    }
    assert!(!h.fake.fetched(CHANNEL_BLOCKED), "{:?}", h.fake.calls());
    // Every access line names the channel by its hash; the thread read too.
    let text = h.log_text();
    assert!(!text.contains("chan@thread"), "hashes only");
    let reads: Vec<_> = h
        .log()
        .into_iter()
        .filter(|l| l["tool"] == "read_chat")
        .collect();
    assert_eq!(reads.len(), 2);
    for l in reads {
        assert_eq!(l["decision"], "allowed");
        assert_eq!(l["hashes"][0], hash_id(CHANNEL));
    }
}

#[tokio::test]
async fn a_channel_at_can_read_drafts_nothing_and_never_marks_read() {
    let h = harness();
    h.allow(CHANNEL, Level::Read);
    let s = h.server();
    for tool in [
        "draft_message",
        "draft_edit_message",
        "draft_delete_message",
        "draft_undelete_message",
        "draft_reaction",
        "draft_forward",
        "draft_pin_message",
        "draft_save_message",
        "draft_mark_read",
        "draft_mark_unread",
    ] {
        for id in [CHANNEL.to_string(), thread_of(CHANNEL, ROOT)] {
            assert_eq!(
                call(&s, tool, &id).await,
                Err(REFUSAL.to_string()),
                "{tool} {id}"
            );
        }
    }
    assert!(h.fake.calls().is_empty(), "{:?}", h.fake.calls());
    assert!(call(&s, "read_chat", CHANNEL).await.is_ok());
    // Can read and draft opens posts, replies and reactions, never marking a channel read.
    h.allow(CHANNEL, Level::ReadDraft);
    let before = h.fake.calls().len();
    for id in [CHANNEL.to_string(), thread_of(CHANNEL, ROOT)] {
        for tool in ["draft_mark_read", "draft_mark_unread"] {
            assert_eq!(
                call(&s, tool, &id).await,
                Err(REFUSAL.to_string()),
                "{tool} {id}"
            );
        }
    }
    assert_eq!(h.fake.calls().len(), before, "nothing fetched");
}

/// The id a draft tool's answer names.
fn draft_id_of(answer: &str) -> String {
    answer
        .split_whitespace()
        .nth(1)
        .unwrap()
        .trim_end_matches('.')
        .to_string()
}

fn channel_message(text: &str, reply_to: Option<&str>, subject: Option<&str>) -> DraftMessage {
    DraftMessage {
        chat_id: CHANNEL.into(),
        text: text.into(),
        reply_to_message_id: reply_to.map(str::to_string),
        subject: subject.map(str::to_string),
        attachments: vec![],
        mentions: vec![],
        importance: None,
        send_at: None,
    }
}

/// A channel's page: a post by Sam (`ROOT`) and a reply in its thread (`7000`).
fn channel_page() -> Vec<teams_proto::model::Message> {
    let mut post = msg(CHANNEL, OTHER, "Release plan for Friday", 1_700_000_000_000);
    post.id = ROOT.into();
    let mut reply = msg(CHANNEL, ME, "Sounds good", 7_000);
    reply.parent_id = Some(ROOT.into());
    vec![post, reply]
}

#[tokio::test]
async fn a_new_channel_post_is_drafted_with_its_subject_and_sent_to_the_channel() {
    let h = harness();
    h.allow(CHANNEL, Level::ReadDraft);
    let s = h.server();
    let drafted = s
        .draft_message(Parameters(channel_message(
            "Deploy is at 5.",
            None,
            Some(" Release "),
        )))
        .await
        .unwrap();
    assert!(
        drafted.contains(&format!(
            "New post in {TEAM_NAME} › {CHANNEL_NAME} ({CHANNEL}) (reaches everyone in the channel):\nSubject: Release\n---\nDeploy is at 5.\n---"
        )),
        "{drafted}"
    );
    assert!(drafted.contains("Nothing has been sent."));
    assert!(!h.fake.fetched("execute"));
    // No thread was looked up for a new post.
    assert!(!h.fake.fetched("messages"));
    let done = s
        .send_draft(Parameters(DraftId {
            draft_id: draft_id_of(&drafted),
        }))
        .await
        .unwrap();
    assert!(done.starts_with("Done.\nNew post in"));
    let sent = h
        .fake
        .calls()
        .into_iter()
        .find(|c| c.starts_with("execute"))
        .unwrap();
    assert!(sent.contains(&format!("chat_id: \"{CHANNEL}\"")), "{sent}");
    assert!(sent.contains("subject: Some(\"Release\")"), "{sent}");
    assert!(sent.contains("quote: None"), "{sent}");
    let writes: Vec<_> = h
        .log()
        .into_iter()
        .filter(|l| l.get("outcome").is_some())
        .collect();
    assert_eq!(writes[0]["write"], "post");
    assert_eq!(writes[0]["outcome"], "sent");
}

#[tokio::test]
async fn reading_a_channel_names_the_thread_of_each_reply() {
    let h = harness();
    h.allow(CHANNEL, Level::Read);
    *h.fake.page.lock().unwrap() = Some(channel_page());
    let s = h.server();
    let read = |chat_id: String| {
        s.read_chat(Parameters(ReadChat {
            chat_id,
            limit: None,
            before_ms: None,
        }))
    };
    let text = read(CHANNEL.to_string()).await.unwrap();
    let marker = format!(" (reply in thread {CHANNEL};messageid={ROOT})");
    let post = text
        .lines()
        .find(|l| l.contains(&format!("(message {ROOT},")))
        .unwrap();
    assert!(!post.contains("reply in thread"), "{post}");
    let reply = text.lines().find(|l| l.contains("(message 7000,")).unwrap();
    assert!(reply.contains(&marker), "{reply}");
    // Inside the thread every message is of it: no marker.
    let thread = read(thread_of(CHANNEL, ROOT)).await.unwrap();
    assert!(!thread.contains("reply in thread"), "{thread}");
}

#[tokio::test]
async fn a_thread_reply_is_drafted_by_thread_id_or_by_the_post_it_answers() {
    let h = harness();
    h.allow(CHANNEL, Level::ReadDraft);
    *h.fake.page.lock().unwrap() = Some(channel_page());
    let s = h.server();
    let by_thread = DraftMessage {
        chat_id: thread_of(CHANNEL, ROOT),
        ..channel_message("On it.", None, None)
    };
    let by_post = channel_message("On it.", Some(ROOT), None);
    // A reply in the thread names its post's thread too.
    let by_reply = channel_message("On it.", Some("7000"), None);
    for (case, p) in [
        ("thread", by_thread),
        ("post", by_post),
        ("reply", by_reply),
    ] {
        let drafted = s.draft_message(Parameters(p)).await.unwrap();
        assert!(
            drafted.contains(&format!(
                "Reply in {TEAM_NAME} › {CHANNEL_NAME} ({CHANNEL}), in "
            )),
            "{case}: {drafted}"
        );
        assert!(
            drafted.contains("(everyone in the channel can see it)\n---\nOn it.\n---"),
            "{case}: {drafted}"
        );
        if case == "reply" {
            assert!(
                drafted.contains("in the same thread as Me's reply"),
                "{drafted}"
            );
        } else {
            assert!(
                drafted.contains("in the thread of Sam Example's post (")
                    && drafted.contains("Release plan for Friday"),
                "{case}: {drafted}"
            );
        }
        s.send_draft(Parameters(DraftId {
            draft_id: draft_id_of(&drafted),
        }))
        .await
        .unwrap();
    }
    let sent: Vec<String> = h
        .fake
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("execute"))
        .collect();
    assert_eq!(sent.len(), 3);
    let thread = thread_of(CHANNEL, ROOT);
    for c in &sent {
        assert!(c.contains(&format!("chat_id: \"{thread}\"")), "{c}");
        assert!(
            c.contains("subject: None") && c.contains("quote: None"),
            "{c}"
        );
    }
    let writes: Vec<_> = h
        .log()
        .into_iter()
        .filter(|l| l.get("outcome").is_some())
        .collect();
    assert!(writes.iter().all(|w| w["write"] == "thread_reply"));
}

#[tokio::test]
async fn a_channel_draft_refuses_a_subject_on_a_reply_and_an_unknown_post() {
    let h = harness();
    h.allow(CHANNEL, Level::ReadDraft);
    h.allow(ALLOWED, Level::ReadDraft);
    *h.fake.page.lock().unwrap() = Some(channel_page());
    let s = h.server();
    let subject_on_reply = channel_message("x", Some(ROOT), Some("Hi"));
    assert!(
        s.draft_message(Parameters(subject_on_reply))
            .await
            .unwrap_err()
            .contains("only for a new post")
    );
    let unknown = channel_message("x", Some("123"), None);
    assert!(
        s.draft_message(Parameters(unknown))
            .await
            .unwrap_err()
            .contains("not among the last 50")
    );
    let two_lines = channel_message("x", None, Some("a\nb"));
    assert!(s.draft_message(Parameters(two_lines)).await.is_err());
    // A chat has no subject line.
    let in_chat = DraftMessage {
        chat_id: ALLOWED.into(),
        ..channel_message("x", None, Some("Hi"))
    };
    assert!(
        s.draft_message(Parameters(in_chat))
            .await
            .unwrap_err()
            .contains("only for a new post in a channel")
    );
    assert!(!h.fake.fetched("execute"));
}

#[tokio::test]
async fn a_reaction_goes_to_the_channel_for_a_post_and_to_the_thread_for_a_reply() {
    let h = harness();
    h.allow(CHANNEL, Level::ReadDraft);
    *h.fake.page.lock().unwrap() = Some(channel_page());
    let s = h.server();
    for (message_id, target, what) in [
        (ROOT, CHANNEL.to_string(), "Sam Example's post"),
        ("7000", thread_of(CHANNEL, ROOT), "Me's reply"),
    ] {
        let drafted = s
            .draft_reaction(Parameters(DraftReaction {
                chat_id: CHANNEL.into(),
                message_id: message_id.into(),
                reaction: "like".into(),
                remove: false,
            }))
            .await
            .unwrap();
        assert!(
            drafted.contains(&format!(
                "React like in {TEAM_NAME} › {CHANNEL_NAME} ({CHANNEL}) to {what} ("
            )),
            "{drafted}"
        );
        s.send_draft(Parameters(DraftId {
            draft_id: draft_id_of(&drafted),
        }))
        .await
        .unwrap();
        let sent = h
            .fake
            .calls()
            .into_iter()
            .rfind(|c| c.starts_with("execute"))
            .unwrap();
        assert!(sent.contains(&format!("chat_id: \"{target}\"")), "{sent}");
        assert!(
            sent.contains(&format!("message_id: \"{message_id}\"")),
            "{sent}"
        );
    }
}

#[tokio::test]
async fn a_channel_draft_is_not_sent_once_the_channel_is_back_to_can_read() {
    let h = harness();
    h.allow(CHANNEL, Level::ReadDraft);
    let s = h.server();
    let drafted = s
        .draft_message(Parameters(channel_message("hi all", None, None)))
        .await
        .unwrap();
    h.allow(CHANNEL, Level::Read);
    assert_eq!(
        s.send_draft(Parameters(DraftId {
            draft_id: draft_id_of(&drafted),
        }))
        .await,
        Err(REFUSAL.to_string())
    );
    assert!(!h.fake.fetched("execute"), "nothing was sent");
}

#[tokio::test]
async fn a_bad_thread_suffix_gets_the_one_refusal_and_fetches_nothing() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    h.allow(CHANNEL, Level::Read);
    let s = h.server();
    for id in [
        format!("{CHANNEL};messageid=abc"),
        format!("{CHANNEL};messageid="),
        format!("{CHANNEL};messageid={ROOT};messageid={ROOT}"),
        format!("{ALLOWED};messageid={ROOT}"),
    ] {
        for tool in [
            "read_chat",
            "draft_message",
            "draft_edit_message",
            "draft_delete_message",
            "draft_undelete_message",
            "draft_reaction",
            "draft_forward",
            "draft_pin_message",
            "draft_save_message",
            "draft_mark_read",
            "draft_mark_unread",
        ] {
            assert_eq!(
                call(&s, tool, &id).await,
                Err(REFUSAL.to_string()),
                "{tool} {id:?}"
            );
        }
        let out = s
            .search_messages(Parameters(SearchMessages {
                query: "x".into(),
                chat_id: Some(id.clone()),
                from_person: None,
                limit: None,
            }))
            .await;
        assert_eq!(out, Err(REFUSAL.to_string()), "search in {id:?}");
    }
    assert!(h.fake.calls().is_empty(), "{:?}", h.fake.calls());
}

#[tokio::test]
async fn search_refuses_a_blocked_channel_filter_before_any_network_call() {
    let h = harness();
    h.allow(CHANNEL, Level::Read);
    for id in blocked_channel_ids() {
        let out = h
            .server()
            .search_messages(Parameters(SearchMessages {
                query: "x".into(),
                chat_id: Some(id.clone()),
                from_person: None,
                limit: None,
            }))
            .await;
        assert_eq!(out, Err(REFUSAL.to_string()), "{id}");
    }
    assert!(h.fake.calls().is_empty());
}

#[tokio::test]
async fn read_level_opens_read_tools_and_read_draft_level_opens_draft_tools() {
    let draft_tools = ["draft_message", "draft_reaction", "draft_mark_read"];
    for (level, drafts_ok) in [(Level::Read, false), (Level::ReadDraft, true)] {
        let h = harness();
        h.allow(ALLOWED, level);
        h.allow(CHANNEL, level);
        let s = h.server();
        // A channel reads at either level and drafts posts, replies and reactions only at Can
        // read and draft; it is never marked read.
        for id in [CHANNEL.to_string(), thread_of(CHANNEL, ROOT)] {
            assert!(
                call(&s, "read_chat", &id).await.is_ok(),
                "{id} at {level:?}"
            );
            for tool in draft_tools {
                let out = call(&s, tool, &id).await;
                if drafts_ok && tool != "draft_mark_read" {
                    let text = out.unwrap_or_else(|e| e);
                    assert!(
                        text.starts_with("Draft draft-"),
                        "{tool} on {id} at {level:?}: {text}"
                    );
                } else {
                    assert_eq!(out, Err(REFUSAL.to_string()), "{tool} on {id} at {level:?}");
                }
            }
        }
        for tool in [
            "read_chat",
            "draft_message",
            "draft_edit_message",
            "draft_reaction",
            "draft_mark_read",
        ] {
            let out = call(&s, tool, ALLOWED).await;
            let is_draft = draft_tools.contains(&tool) || tool == "draft_edit_message";
            if is_draft && !drafts_ok {
                assert_eq!(out, Err(REFUSAL.to_string()), "{tool} at {level:?}");
            } else {
                let text = out.clone().unwrap_or_else(|e| e);
                assert!(
                    !text.starts_with("Conversation not available"),
                    "{tool} at {level:?}: {text}"
                );
            }
        }
    }
}

#[tokio::test]
async fn calendar_people_and_self_status_follow_their_switch() {
    let h = harness();
    let s = h.server();
    for tool in [
        "find_people",
        "get_presence",
        "calendar_agenda",
        "meeting_detail",
        "find_free_time",
        "draft_meeting_response",
    ] {
        let out = call(&s, tool, ALLOWED).await;
        assert_eq!(out, Err(REFUSAL_CALENDAR_PEOPLE.to_string()), "{tool}");
    }
    for tool in ["draft_presence", "draft_status_note"] {
        assert_eq!(
            call(&s, tool, ALLOWED).await,
            Err(REFUSAL_SELF_STATUS.to_string()),
            "{tool}"
        );
    }
    assert!(h.fake.calls().is_empty());
    let scope = h.scope.clone();
    h.set(|p| p.scope_entry(&scope).calendar_people = true);
    for tool in [
        "find_people",
        "get_presence",
        "calendar_agenda",
        "find_free_time",
    ] {
        let out = call(&s, tool, ALLOWED).await;
        let text = out.unwrap_or_else(|e| e);
        assert!(
            !text.starts_with("The user has not allowed"),
            "{tool}: {text}"
        );
    }
    // Self status stays refused in this version even with the switch on.
    for tool in ["draft_presence", "draft_status_note"] {
        assert_eq!(
            call(&s, tool, ALLOWED).await,
            Err(REFUSAL_SELF_STATUS.to_string()),
            "{tool}"
        );
    }
}

#[tokio::test]
async fn every_kind_of_unusable_id_gets_the_same_refusal_text() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    let s = h.server();
    for id in [
        BLOCKED,
        "19:nobody@thread.v2",
        "not an id",
        "",
        CHANNEL,
        "19:chan@thread.tacv2;messageid=17",
        CHANNEL_BLOCKED,
        "19:chan@thread.tacv2;messageid=x",
        "48:calllogs",
    ] {
        for tool in [
            "read_chat",
            "draft_message",
            "draft_edit_message",
            "draft_delete_message",
            "draft_undelete_message",
            "draft_reaction",
            "draft_forward",
            "draft_pin_message",
            "draft_save_message",
            "draft_mark_read",
            "draft_mark_unread",
        ] {
            assert_eq!(
                call(&s, tool, id).await,
                Err(REFUSAL.to_string()),
                "{tool} {id:?}"
            );
        }
    }
}

#[tokio::test]
async fn settings_from_a_newer_app_say_so_in_every_refusal() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    std::fs::write(h.state_path(), br#"{"format_version":9,"generation":1}"#).unwrap();
    let s = h.server();
    for tool in ["read_chat", "list_chats", "catch_up", "calendar_agenda"] {
        assert_eq!(
            call(&s, tool, ALLOWED).await,
            Err(REFUSAL_NEWER.to_string()),
            "{tool}"
        );
    }
    assert!(h.fake.calls().is_empty());
}

#[tokio::test]
async fn settings_that_cannot_be_read_fail_closed_without_a_crash() {
    for bytes in [&b"{broken"[..], &b""[..]] {
        let h = harness();
        h.allow(ALLOWED, Level::ReadDraft);
        std::fs::write(h.state_path(), bytes).unwrap();
        let s = h.server();
        assert_eq!(
            call(&s, "read_chat", ALLOWED).await,
            Err(REFUSAL_UNREADABLE.to_string())
        );
        assert_eq!(
            call(&s, "list_chats", ALLOWED).await,
            Err(REFUSAL_UNREADABLE.to_string())
        );
    }
    // A deleted file is the default policy: everything Blocked, not an error.
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    std::fs::remove_file(h.state_path()).unwrap();
    assert_eq!(
        call(&h.server(), "read_chat", ALLOWED).await,
        Err(REFUSAL.to_string())
    );
}

// --- the journeys of the design ---

#[tokio::test]
async fn cuj1_share_one_chat_and_keep_the_rest_private() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    let s = h.server();
    let read = call(&s, "read_chat", ALLOWED).await.unwrap();
    assert!(read.contains(&format!("body of {ALLOWED}")));
    let list = call(&s, "list_chats", ALLOWED).await.unwrap();
    assert!(list.contains(ALLOWED) && list.contains(ALLOWED_TITLE));
    assert!(list.ends_with(&footer(4, false)), "{list}");
    assert_no_blocked_content(&list, "list_chats");
    assert_eq!(
        call(&s, "read_chat", BLOCKED).await,
        Err(REFUSAL.to_string())
    );
    let log = h.log();
    let lines: Vec<(&str, &str)> = log
        .iter()
        .map(|l| (l["tool"].as_str().unwrap(), l["decision"].as_str().unwrap()))
        .collect();
    assert_eq!(
        lines,
        [
            ("read_chat", "allowed"),
            ("list_chats", "allowed"),
            ("read_chat", "blocked")
        ]
    );
    let text = h.log_text();
    for no in [
        "body of",
        ALLOWED_TITLE,
        "lunch",
        "noon",
        BLOCKED_TEXT,
        "blocked@thread",
        "allowed@thread",
    ] {
        assert!(!text.contains(no), "the access log holds {no:?}");
    }
}

#[tokio::test]
async fn cuj2_pause_everything_then_resume_without_re_enabling() {
    let h = harness();
    for id in [ALLOWED, BLOCKED, NOTES] {
        h.allow(id, Level::Read);
    }
    let s = h.server();
    assert!(call(&s, "read_chat", ALLOWED).await.is_ok());
    h.set(|p| p.master = Master::Paused);
    for tool in ALL_TOOLS {
        assert_eq!(
            call(&s, tool, ALLOWED).await,
            Err(REFUSAL_MASTER_PAUSED.to_string()),
            "{tool}"
        );
    }
    h.set(|p| p.master = Master::Active);
    for id in [ALLOWED, BLOCKED, NOTES] {
        assert!(call(&s, "read_chat", id).await.is_ok(), "{id} came back");
    }
}

#[tokio::test]
async fn cuj3_a_draft_does_not_outlive_its_permission() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    let s = h.server();
    let drafted = call(&s, "draft_message", ALLOWED).await.unwrap();
    let id = drafted
        .split_whitespace()
        .nth(1)
        .unwrap()
        .trim_end_matches('.')
        .to_string();
    assert!(id.starts_with("draft-"), "{drafted}");
    h.allow(ALLOWED, Level::Read);
    let sent = s
        .send_draft(Parameters(DraftId {
            draft_id: id.clone(),
        }))
        .await;
    assert_eq!(sent, Err(REFUSAL.to_string()));
    assert!(!h.fake.fetched("execute"), "nothing was sent");
    let log = h.log();
    let access: Vec<_> = log.iter().filter(|l| l.get("tool").is_some()).collect();
    assert_eq!(access.last().unwrap()["tool"], "send_draft");
    assert_eq!(access.last().unwrap()["decision"], "blocked");
    // The refused draft is used up.
    h.allow(ALLOWED, Level::ReadDraft);
    let again = s.send_draft(Parameters(DraftId { draft_id: id })).await;
    assert!(again.unwrap_err().contains("no such draft"));
}

#[tokio::test]
async fn an_approved_draft_in_a_chat_that_still_allows_drafting_is_sent_once() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    let s = h.server();
    let drafted = call(&s, "draft_message", ALLOWED).await.unwrap();
    let id = drafted
        .split_whitespace()
        .nth(1)
        .unwrap()
        .trim_end_matches('.')
        .to_string();
    let done = s
        .send_draft(Parameters(DraftId {
            draft_id: id.clone(),
        }))
        .await
        .unwrap();
    assert!(done.starts_with("Done."));
    assert_eq!(
        h.fake
            .calls()
            .iter()
            .filter(|c| c.starts_with("execute"))
            .count(),
        1
    );
    let write_lines: Vec<_> = h
        .log()
        .into_iter()
        .filter(|l| l.get("outcome").is_some())
        .collect();
    assert_eq!(write_lines.len(), 1);
    assert_eq!(write_lines[0]["outcome"], "sent");
    assert!(
        s.send_draft(Parameters(DraftId { draft_id: id }))
            .await
            .is_err(),
        "once only"
    );
    assert_eq!(
        h.fake
            .calls()
            .iter()
            .filter(|c| c.starts_with("execute"))
            .count(),
        1
    );
}

#[tokio::test]
async fn a_change_while_a_read_is_in_flight_applies() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    let (writer, scope) = (h.writer.clone(), h.scope.clone());
    *h.fake.during_messages.lock().unwrap() = Some(Box::new(move || {
        writer
            .update(|p| {
                p.scope_entry(&scope)
                    .set_conversation(ALLOWED, None)
                    .unwrap()
            })
            .unwrap();
    }));
    let out = call(&h.server(), "read_chat", ALLOWED).await;
    assert_eq!(out, Err(REFUSAL.to_string()), "the answer was dropped");
}

// --- what lists, searches and catch-ups leave out ---

#[tokio::test]
async fn list_chats_differs_between_accounts_only_in_the_footer_number() {
    let with = harness();
    with.allow(ALLOWED, Level::Read);
    let without = harness();
    without.allow(ALLOWED, Level::Read);
    without
        .fake
        .no_blocked_chat
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let a = call(&with.server(), "list_chats", ALLOWED).await.unwrap();
    let b = call(&without.server(), "list_chats", ALLOWED)
        .await
        .unwrap();
    assert_ne!(a, b);
    // Everything before the footer is the same; the footers differ only in the count (the
    // account's chats and channels that are not shared).
    let (fa, fb) = (footer(4, false), footer(3, false));
    assert_eq!(a.strip_suffix(&fa), b.strip_suffix(&fb));
    assert!(a.strip_suffix(&fa).is_some());
    assert!(a.ends_with(&footer(4, false)) && b.ends_with(&footer(3, false)));
}

#[tokio::test]
async fn the_footer_is_the_same_for_every_list_tool() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    let s = h.server();
    for tool in ["list_chats", "catch_up", "search_messages"] {
        let out = call(&s, tool, ALLOWED).await.unwrap();
        assert!(out.ends_with(&footer(4, false)), "{tool}:\n{out}");
    }
}

#[tokio::test]
async fn the_list_tools_say_nothing_is_enabled_before_the_footer_for_a_legacy_account() {
    let h = harness_with_legacy_notice();
    let s = h.server();
    for tool in ["list_chats", "catch_up", "search_messages"] {
        let out = call(&s, tool, ALLOWED).await.unwrap();
        let tail = format!("{NOTHING_ENABLED}\n\n{}", footer(5, false));
        assert!(out.ends_with(&tail), "{tool}:\n{out}");
        assert_eq!(out.matches(NOTHING_ENABLED).count(), 1, "{tool}");
        assert_no_blocked_content(&out, tool);
    }
}

#[tokio::test]
async fn the_note_goes_away_once_a_conversation_is_enabled_or_without_a_legacy_entry() {
    let h = harness_with_legacy_notice();
    h.allow(ALLOWED, Level::Read);
    let plain = harness();
    for (name, h) in [("enabled", &h), ("no legacy entry", &plain)] {
        let s = h.server();
        for tool in ["list_chats", "catch_up", "search_messages"] {
            let out = call(&s, tool, ALLOWED).await.unwrap();
            assert!(!out.contains(NOTHING_ENABLED), "{name} {tool}:\n{out}");
        }
    }
    let out = call(&h.server(), "read_chat", BLOCKED).await;
    assert_eq!(
        out,
        Err(REFUSAL.to_string()),
        "a refusal stays the one text"
    );
}

#[tokio::test]
async fn search_prints_no_totals_and_no_blocked_hit() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    let out = call(&h.server(), "search_messages", ALLOWED).await.unwrap();
    assert!(out.contains("lunch at noon"));
    assert_no_blocked_content(&out, "search_messages");
    for total in ["hits in chats", "in all of Teams", "of "] {
        assert!(!out.contains(total), "{total:?} in:\n{out}");
    }
    // With nothing allowed the answer is the same sentence and one footer, and Teams is not asked.
    let none = harness();
    let out = call(&none.server(), "search_messages", ALLOWED)
        .await
        .unwrap();
    assert!(out.starts_with("No matching messages."));
    assert!(none.fake.calls().iter().all(|c| !c.starts_with("search")));
}

#[tokio::test]
async fn search_refuses_a_blocked_chat_filter_before_any_network_call() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    let out = h
        .server()
        .search_messages(Parameters(SearchMessages {
            query: "x".into(),
            chat_id: Some(BLOCKED.into()),
            from_person: None,
            limit: None,
        }))
        .await;
    assert_eq!(out, Err(REFUSAL.to_string()));
    assert!(h.fake.calls().is_empty());
}

/// The id of a conversation as `list_chats` and the others print it, then ` | ` or ` (`.
fn line_of<'a>(out: &'a str, id: &str) -> &'a str {
    out.lines()
        .find(|l| l.contains(id))
        .unwrap_or_else(|| panic!("no line for {id}:\n{out}"))
}

/// A chat or channel the account's list gives no title is titled as the app's list titles it, and
/// a channel whose last message is a card (no text in the list entry) is previewed as `[card]`.
#[tokio::test]
async fn untitled_group_chats_and_channels_are_titled_like_the_app_and_a_card_has_a_preview() {
    use teams_proto::model::{Conversation, ConversationKind};
    let h = harness();
    for id in [GROUP_NO_TOPIC, CHANNEL] {
        h.allow(id, Level::Read);
    }
    let mut card = msg(CHANNEL, OTHER, "", 5_000);
    // Its own sender, so the name does not replace Sam's.
    card.sender_mri = "28:workflows".into();
    card.sender_name = "Workflows".into();
    card.content = r#"<attachment id="1"></attachment>"#.into();
    let conv = |id: &str, kind, last| Conversation {
        id: id.into(),
        kind,
        topic: None,
        last_message: Some(last),
        read_horizon_ms: 0,
        last_activity_ms: 5_000,
        unread_bookmark: None,
    };
    *h.fake.chats.lock().unwrap() = Some(vec![
        conv(
            GROUP_NO_TOPIC,
            ConversationKind::Group,
            msg(GROUP_NO_TOPIC, OTHER, "hello", 4_000),
        ),
        conv(CHANNEL, ConversationKind::Channel, card),
    ]);
    let s = h.server();
    let out = call(&s, "list_chats", ALLOWED).await.unwrap();
    // The members as the app names them: Sam (a sender here), Pat (Teams' profile); you and the
    // app are left out.
    assert!(
        line_of(&out, GROUP_NO_TOPIC).contains("| group chat | Sam Example, Pat Peer |"),
        "{out}"
    );
    assert!(
        line_of(&out, CHANNEL).contains(&format!("| channel | {TEAM_NAME} > {CHANNEL_NAME} |")),
        "{out}"
    );
    assert!(
        line_of(&out, CHANNEL).ends_with("Workflows: [card]"),
        "{out}"
    );
    assert!(!out.contains("(no title)"), "{out}");
}

#[tokio::test]
async fn a_one_to_one_chat_with_no_topic_is_titled_with_the_other_person() {
    let h = harness();
    h.fake.one_on_ones.store(true, Ordering::SeqCst);
    for id in [ONE_PEER, ONE_SAM, ONE_GHOST] {
        h.allow(id, Level::Read);
    }
    let s = h.server();
    let out = call(&s, "list_chats", ALLOWED).await.unwrap();
    // Named by Teams' profile, by the other person's own last message, and by the kind when
    // nobody knows the name.
    assert!(
        line_of(&out, ONE_PEER).contains(&format!("| 1:1 chat | {PEER_NAME} |")),
        "{out}"
    );
    assert!(
        line_of(&out, ONE_SAM).contains("| 1:1 chat | Sam Example |"),
        "{out}"
    );
    assert!(
        line_of(&out, ONE_GHOST).contains("| 1:1 chat | 1:1 chat |"),
        "{out}"
    );
    assert!(!out.contains("(no title)"), "{out}");
    // Only the chats the user allowed were asked about, in one request, and the one whose name
    // the last message gave was not asked.
    let asked: Vec<String> = h
        .fake
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("display_names"))
        .collect();
    assert_eq!(
        asked,
        [format!("display_names 8:orgid:ghost,{PEER_MRI}")],
        "{asked:?}"
    );
    assert!(!h.fake.fetched("hidden"), "{:?}", h.fake.calls());
    // A known name is not asked for again.
    h.fake.names_fail.store(true, Ordering::SeqCst);
    let again = call(&s, "list_chats", ALLOWED).await.unwrap();
    assert!(line_of(&again, ONE_PEER).contains(PEER_NAME), "{again}");
}

#[tokio::test]
async fn a_failed_name_lookup_falls_back_without_an_error() {
    let h = harness();
    h.fake.one_on_ones.store(true, Ordering::SeqCst);
    h.fake.names_fail.store(true, Ordering::SeqCst);
    h.allow(ONE_PEER, Level::Read);
    let out = call(&h.server(), "list_chats", ALLOWED).await.unwrap();
    assert!(
        line_of(&out, ONE_PEER).contains("| 1:1 chat | 1:1 chat |"),
        "{out}"
    );
}

#[tokio::test]
async fn a_blocked_one_to_one_chat_is_never_named_or_looked_up() {
    let h = harness();
    h.fake.one_on_ones.store(true, Ordering::SeqCst);
    h.allow(ONE_PEER, Level::Read);
    let s = h.server();
    for tool in ["list_chats", "search_messages", "catch_up"] {
        let out = call(&s, tool, ALLOWED).await.unwrap();
        for secret in [ONE_BLOCKED, "hidden", "token yyy888", "token zzz999"] {
            assert!(!out.contains(secret), "{tool}: {secret}\n{out}");
        }
    }
    assert!(!h.fake.fetched("hidden"), "{:?}", h.fake.calls());
}

#[tokio::test]
async fn a_search_hit_and_a_mention_in_a_one_to_one_chat_name_the_other_person() {
    let h = harness();
    h.fake.one_on_ones.store(true, Ordering::SeqCst);
    h.allow(ONE_PEER, Level::Read);
    h.allow(ALLOWED, Level::Read);
    let s = h.server();
    let found = call(&s, "search_messages", ALLOWED).await.unwrap();
    assert!(
        line_of(&found, "peer lunch").contains(&format!("in {PEER_NAME} (conversation {ONE_PEER}")),
        "{found}"
    );
    let caught = call(&s, "catch_up", ALLOWED).await.unwrap();
    assert!(
        line_of(&caught, "ping from the peer")
            .contains(&format!("in {PEER_NAME} (unread, conversation {ONE_PEER}")),
        "{caught}"
    );
}

#[tokio::test]
async fn catch_up_leaves_out_every_mention_of_a_blocked_chat() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    let out = call(&h.server(), "catch_up", ALLOWED).await.unwrap();
    assert_no_blocked_content(&out, "catch_up");
    assert!(
        out.contains("Alex Allowed"),
        "the allowed mention stays:\n{out}"
    );
    for gone in [
        "Chan Nel",
        "channel mention text",
        "Cal Ler",
        "call log text",
    ] {
        assert!(!out.contains(gone), "{gone:?}");
    }
    assert!(!out.contains("Unread chats:"), "no unread count:\n{out}");
    assert!(out.contains("Mentions: 1"), "{out}");
}

// --- meetings: the setting of a meeting is its chat's, and the calendar switch comes first ---

async fn meeting_call(s: &Server, tool: &str, event: &str) -> Result<String, String> {
    match tool {
        "meeting_detail" => {
            s.meeting_detail(Parameters(MeetingDetail {
                event_id: event.into(),
            }))
            .await
        }
        "draft_meeting_response" => {
            s.draft_meeting_response(Parameters(DraftMeetingResponse {
                event_id: event.into(),
                response: "accept".into(),
                comment: None,
            }))
            .await
        }
        other => panic!("not a meeting tool: {other}"),
    }
}

const MEETING_TOOLS: [&str; 2] = ["meeting_detail", "draft_meeting_response"];

/// Nothing a blocked meeting holds besides its title and time may appear in any output.
fn assert_no_meeting_secrets(out: &str, what: &str) {
    for secret in MEETING_SECRETS {
        assert!(
            !out.contains(secret),
            "{what}: leaked {secret:?} in:\n{out}"
        );
    }
}

/// The calendar switch and the level of the allowed meeting's chat (`None`: no entry).
fn meeting_setup(h: &Harness, calendar: bool, level: Option<Level>) {
    let scope = h.scope.clone();
    h.set(|p| p.scope_entry(&scope).calendar_people = calendar);
    if let Some(l) = level {
        h.allow(MEETING_ALLOWED, l);
    }
}

#[tokio::test]
async fn the_meeting_matrix_composes_the_calendar_switch_with_the_chats_level() {
    for calendar in [false, true] {
        for level in [None, Some(Level::Read), Some(Level::ReadDraft)] {
            for tool in MEETING_TOOLS {
                let h = harness();
                meeting_setup(&h, calendar, level);
                let out = meeting_call(&h.server(), tool, EV_ALLOWED).await;
                let want_ok = calendar
                    && matches!(
                        (tool, level),
                        ("meeting_detail", Some(_))
                            | ("draft_meeting_response", Some(Level::ReadDraft))
                    );
                let what = format!("{tool}, calendar {calendar}, level {level:?}");
                if want_ok {
                    assert!(out.is_ok(), "{what}: {out:?}");
                } else if calendar {
                    assert_eq!(out, Err(REFUSAL_MEETING.to_string()), "{what}");
                } else {
                    assert_eq!(out, Err(REFUSAL_CALENDAR_PEOPLE.to_string()), "{what}");
                    assert!(h.fake.calls().is_empty(), "{what}: nothing is fetched");
                }
                assert!(!h.fake.fetched("execute"), "{what}: nothing is sent");
            }
        }
    }
}

#[tokio::test]
async fn an_allowed_meeting_shows_its_detail() {
    let h = harness();
    meeting_setup(&h, true, Some(Level::Read));
    let out = meeting_call(&h.server(), "meeting_detail", EV_ALLOWED)
        .await
        .unwrap();
    for part in [
        ALLOWED_AGENDA,
        "Olivia Organizer",
        "Alex Attendee",
        "Agenda: roadmap and budget",
    ] {
        assert!(out.contains(part), "{part:?} in:\n{out}");
    }
}

#[tokio::test]
async fn a_blocked_meeting_and_one_with_no_chat_say_the_same_one_thing_and_show_nothing() {
    for calendar_level in [None, Some(Level::Read), Some(Level::ReadDraft)] {
        let h = harness();
        // The allowed meeting's chat gets the level; the others never get an entry or have no chat.
        meeting_setup(&h, true, calendar_level);
        let s = h.server();
        for tool in MEETING_TOOLS {
            for event in [EV_BLOCKED, EV_MEETCODE, EV_PLAIN] {
                let out = meeting_call(&s, tool, event).await;
                assert_eq!(
                    out,
                    Err(REFUSAL_MEETING.to_string()),
                    "{tool} {event} at {calendar_level:?}"
                );
                assert_no_meeting_secrets(&out.unwrap_err(), tool);
            }
        }
        assert!(!h.fake.fetched("execute"));
        assert_no_meeting_secrets(&h.log_text(), "the access log");
    }
}

#[tokio::test]
async fn the_agenda_shows_every_event_as_title_and_time_only() {
    let h = harness();
    meeting_setup(&h, true, None);
    let out = call(&h.server(), "calendar_agenda", ALLOWED).await.unwrap();
    for title in [
        ALLOWED_AGENDA,
        BLOCKED_AGENDA,
        MEETCODE_AGENDA,
        PLAIN_AGENDA,
    ] {
        assert!(out.contains(title), "{title:?} in:\n{out}");
    }
    assert!(out.contains("2026-11-18T09:00Z-2026-11-18T10:00Z"), "{out}");
    // Neither the invitation text, the attendees nor a join link or chat id is in it.
    assert_no_meeting_secrets(&out, "calendar_agenda");
    assert!(
        !out.contains("Alex Attendee") && !out.contains("roadmap"),
        "{out}"
    );
}

#[tokio::test]
async fn a_meeting_draft_needs_drafting_in_the_chat_and_is_checked_again_when_sent() {
    let h = harness();
    meeting_setup(&h, true, Some(Level::ReadDraft));
    let s = h.server();
    let drafted = meeting_call(&s, "draft_meeting_response", EV_ALLOWED)
        .await
        .unwrap();
    assert!(drafted.contains(ALLOWED_AGENDA), "{drafted}");
    let id = drafted
        .split_whitespace()
        .nth(1)
        .unwrap()
        .trim_end_matches('.')
        .to_string();
    // The chat drops to Read: the draft is refused as a meeting, nothing is sent.
    h.allow(MEETING_ALLOWED, Level::Read);
    let sent = s
        .send_draft(Parameters(DraftId {
            draft_id: id.clone(),
        }))
        .await;
    assert_eq!(sent, Err(REFUSAL_MEETING.to_string()));
    assert!(!h.fake.fetched("execute"), "nothing was sent");
    // A second draft, then the calendar switch is turned off before it is sent.
    h.allow(MEETING_ALLOWED, Level::ReadDraft);
    let drafted = meeting_call(&s, "draft_meeting_response", EV_ALLOWED)
        .await
        .unwrap();
    let id = drafted
        .split_whitespace()
        .nth(1)
        .unwrap()
        .trim_end_matches('.')
        .to_string();
    meeting_setup(&h, false, None);
    let sent = s.send_draft(Parameters(DraftId { draft_id: id })).await;
    assert_eq!(sent, Err(REFUSAL_MEETING.to_string()));
    assert!(!h.fake.fetched("execute"), "nothing was sent");
}

#[tokio::test]
async fn an_approved_meeting_answer_is_sent_once_to_the_event_it_names() {
    let h = harness();
    meeting_setup(&h, true, Some(Level::ReadDraft));
    let s = h.server();
    let drafted = meeting_call(&s, "draft_meeting_response", EV_ALLOWED)
        .await
        .unwrap();
    let id = drafted
        .split_whitespace()
        .nth(1)
        .unwrap()
        .trim_end_matches('.')
        .to_string();
    let done = s
        .send_draft(Parameters(DraftId { draft_id: id }))
        .await
        .unwrap();
    assert!(done.starts_with("Done."), "{done}");
    let executed: Vec<_> = h
        .fake
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("execute"))
        .collect();
    assert_eq!(executed.len(), 1);
    assert!(executed[0].contains(EV_ALLOWED), "{}", executed[0]);
}

#[tokio::test]
async fn the_notices_inside_a_meeting_chat_follow_the_chats_level_not_the_calendar_switch() {
    // The recording and transcript notices are messages of the meeting chat, so reading them is
    // `read_chat` of that chat: its own level decides, and the calendar switch is not involved.
    let h = harness();
    meeting_setup(&h, false, Some(Level::Read));
    let s = h.server();
    let out = call(&s, "read_chat", MEETING_ALLOWED).await.unwrap();
    assert!(out.contains(&format!("body of {MEETING_ALLOWED}")), "{out}");
    let blocked = call(&s, "read_chat", MEETING_BLOCKED).await;
    assert_eq!(blocked, Err(REFUSAL.to_string()));
    assert!(!h.fake.fetched(MEETING_BLOCKED), "{:?}", h.fake.calls());
    // Taking the chat's level away blocks its notices at once.
    h.set(|p| {
        p.scope_entry(&h.scope)
            .set_conversation(MEETING_ALLOWED, None)
            .unwrap()
    });
    assert_eq!(
        call(&s, "read_chat", MEETING_ALLOWED).await,
        Err(REFUSAL.to_string())
    );
}

// --- the tool table agrees with the gate rows ---

#[test]
fn draft_tools_need_a_draft_level_and_read_tools_only_read() {
    for t in TOOL_GATES {
        let is_draft = t.tool.starts_with("draft_");
        match t.gate {
            Gate::Resource { need, .. } => {
                assert_eq!(need == Need::Draft, is_draft, "{}", t.tool);
                let by_itself = matches!(t.tool, "auto_reply" | "hold_reply");
                assert_eq!(need == Need::Reply, by_itself, "{}", t.tool);
            }
            Gate::FromDraft | Gate::Session => assert!(!is_draft, "{}", t.tool),
        }
    }
}

// --- attachments (docs/designs/mcp-attachments-and-transcripts.md, slice A2) ---

async fn open(
    s: &Server,
    chat: &str,
    message: &str,
    kind: AttachmentKind,
    index: u32,
) -> Result<CallToolResult, String> {
    s.read_attachment(Parameters(ReadAttachment {
        chat_id: chat.to_string(),
        message_id: message.to_string(),
        kind,
        index,
        page: None,
        transcribe: None,
    }))
    .await
}

async fn open_image(s: &Server, chat: &str, index: u32) -> Result<CallToolResult, String> {
    open(s, chat, ATTACHMENT_MESSAGE, AttachmentKind::Image, index).await
}

/// `id` at `level`, with its attachments switch as given, and the fake's message with attachments
/// in every page.
fn share(h: &Harness, id: &str, level: Level, switch: bool) {
    h.allow(id, level);
    let (scope, key) = (h.scope.clone(), id.to_string());
    h.set(|p| {
        assert!(p.scope_entry(&scope).set_attachments(&key, switch).unwrap());
    });
    h.fake.attachments.store(true, Ordering::SeqCst);
}

/// The attachment lines of the log.
fn attachment_lines(h: &Harness) -> Vec<serde_json::Value> {
    h.log()
        .into_iter()
        .filter(|l| l.get("attachment").is_some())
        .collect()
}

fn image_fetches(h: &Harness) -> Vec<String> {
    h.fake
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("ams_image"))
        .collect()
}

#[tokio::test]
async fn an_allowed_image_comes_back_labelled_and_scaled_down() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    let r = open_image(&h.server(), ALLOWED, 1).await.unwrap();
    assert_eq!(r.is_error, Some(false));
    assert_eq!(r.content.len(), 2, "a header line, then the picture");
    assert_eq!(
        r.content[0].as_text().unwrap().text,
        format!(
            "attachment: {IMAGE_NAME} (image 1) from Sam Example, 1970-01-01T00:00Z (image/png, 1600x800, scaled to {MAX_SIDE}x784)"
        )
    );
    let img = r.content[1].as_image().unwrap();
    assert_eq!(img.mime_type, "image/png");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&img.data)
        .unwrap();
    let back = image::load_from_memory(&bytes).unwrap();
    assert_eq!((back.width(), back.height()), (MAX_SIDE, 784));
    // The message was fetched from the chat the caller named, the picture from its AMS host.
    assert!(
        h.fake.fetched(&format!("messages {ALLOWED}")),
        "{:?}",
        h.fake.calls()
    );
    let fetches = image_fetches(&h);
    assert_eq!(fetches.len(), 1, "{fetches:?}");
    assert!(
        fetches[0]
            .starts_with("ams_image https://eu-api.asm.skype.com/v1/objects/0-weu-d1-aaaaaaaa/")
    );
    assert!(fetches[0].ends_with(&format!("max={MAX_IMAGE_DOWNLOAD}")));
    assert!(!h.fake.fetched(EXTERNAL_HOST));
}

#[tokio::test]
async fn an_attachment_line_is_written_without_any_content() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    let r = open_image(&h.server(), ALLOWED, 1).await.unwrap();
    let data = r.content[1].as_image().unwrap().data.clone();
    let access: Vec<_> = h
        .log()
        .into_iter()
        .filter(|l| l["tool"] == "read_attachment")
        .collect();
    assert_eq!(access.len(), 1);
    assert_eq!(access[0]["decision"], "allowed");
    assert_eq!(access[0]["hashes"][0], hash_id(ALLOWED));
    let lines = attachment_lines(&h);
    assert_eq!(lines.len(), 1);
    let l = &lines[0];
    assert_eq!(l["attachment"], "image");
    assert_eq!(l["outcome"], "returned");
    assert_eq!(l["chat"], hash_id(ALLOWED));
    assert_eq!(l["message"], hash_id(ATTACHMENT_MESSAGE));
    assert_eq!(l["size"], png(IMG_OK_SIZE.0, IMG_OK_SIZE.1).len());
    let text = h.log_text();
    for no in [
        ALLOWED,
        "allowed@thread",
        IMAGE_NAME,
        "whiteboard",
        "Sam Example",
        "asm.skype.com",
        IMG_OK,
        &data[..40],
    ] {
        assert!(!text.contains(no), "the log holds {no:?}");
    }
}

#[tokio::test]
async fn with_the_switch_off_the_refusal_is_the_text_of_a_blocked_chat() {
    let h = harness();
    share(&h, ALLOWED, Level::ReadDraft, false);
    let s = h.server();
    let off = open_image(&s, ALLOWED, 1).await.unwrap_err();
    assert_eq!(off, REFUSAL);
    assert!(
        h.fake.calls().is_empty(),
        "nothing fetched: {:?}",
        h.fake.calls()
    );
    // The switch on, a message that does not exist: the conversation is allowed, so the answer
    // says what is wrong instead of the words of a blocked one.
    let (scope, w) = (h.scope.clone(), h.writer.clone());
    w.update(|p| {
        p.scope_entry(&scope)
            .set_attachments(ALLOWED, true)
            .unwrap();
    })
    .unwrap();
    let missing = open(&s, ALLOWED, "9999", AttachmentKind::Image, 1)
        .await
        .unwrap_err();
    assert_eq!(missing, no_message("9999"));
    assert_ne!(missing, off);
    assert!(image_fetches(&h).is_empty());
}

#[tokio::test]
async fn without_a_level_attachments_are_blocked_whatever_the_switch() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    // Blocking the chat also turns its switch off; a switch for a chat with no level opens
    // nothing.
    h.set(|p| {
        p.scope_entry(&h.scope)
            .set_conversation(ALLOWED, None)
            .unwrap()
    });
    let s = h.server();
    assert_eq!(open_image(&s, ALLOWED, 1).await.unwrap_err(), REFUSAL);
    assert_eq!(open_image(&s, BLOCKED, 1).await.unwrap_err(), REFUSAL);
    assert!(h.fake.calls().is_empty(), "{:?}", h.fake.calls());
    assert!(
        h.log()
            .iter()
            .all(|l| l["tool"] == "read_attachment" && l["decision"] == "blocked")
    );
}

#[tokio::test]
async fn a_pause_beats_the_switch() {
    for (pause, text) in [
        ("master", REFUSAL_MASTER_PAUSED),
        ("account", REFUSAL_ACCOUNT_PAUSED),
        ("unreadable", REFUSAL_UNREADABLE),
    ] {
        let h = harness();
        share(&h, ALLOWED, Level::ReadDraft, true);
        let scope = h.scope.clone();
        match pause {
            "master" => h.set(|p| p.master = Master::Paused),
            "account" => h.set(|p| p.scope_entry(&scope).paused = true),
            _ => std::fs::write(h.state_path(), b"{broken").unwrap(),
        }
        let s = h.server();
        for kind in [
            AttachmentKind::Image,
            AttachmentKind::File,
            AttachmentKind::Voice,
        ] {
            assert_eq!(
                open(&s, ALLOWED, ATTACHMENT_MESSAGE, kind, 1)
                    .await
                    .unwrap_err(),
                text,
                "{pause} {kind:?}"
            );
        }
        assert!(h.fake.calls().is_empty(), "{pause}: {:?}", h.fake.calls());
        assert!(attachment_lines(&h).is_empty(), "{pause}");
    }
}

#[tokio::test]
async fn a_number_out_of_range_or_a_bad_message_id_says_what_is_wrong() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    let s = h.server();
    for (message, index) in [
        (ATTACHMENT_MESSAGE, 0),
        (ATTACHMENT_MESSAGE, 6),
        (ATTACHMENT_MESSAGE, u32::MAX),
        // A message with no image at all.
        ("5000", 1),
        ("9999", 1),
        ("abc", 1),
        ("", 1),
        ("123456789012345678901", 1),
        ("6000;messageid=1", 1),
    ] {
        let said = open(&s, ALLOWED, message, AttachmentKind::Image, index)
            .await
            .unwrap_err();
        let expected = if message == ATTACHMENT_MESSAGE || message == "5000" {
            // The message is there: what it does have.
            let has = if message == "5000" {
                "no images, no files and no voice messages"
            } else {
                "5 images, 6 files and 5 voice messages"
            };
            if index == 0 {
                format!("Attachments are numbered from 1. Message {message} has {has}.")
            } else {
                format!(
                    "Message {message} has no image {index}: it has {has}. Use the kind and number read_chat printed next to it."
                )
            }
        } else {
            no_message(message)
        };
        assert_eq!(said, expected, "{message:?} {index}");
    }
    assert!(image_fetches(&h).is_empty(), "{:?}", h.fake.calls());
    let lines = attachment_lines(&h);
    assert_eq!(lines.len(), 9);
    assert!(
        lines
            .iter()
            .all(|l| l["outcome"] == "missing" && l["size"] == 0)
    );
}

#[tokio::test]
async fn an_image_on_a_host_that_is_not_ams_is_never_fetched() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    assert_eq!(
        open_image(&h.server(), ALLOWED, 2).await.unwrap_err(),
        ATTACHMENT_OUTSIDE
    );
    assert!(!h.fake.fetched(EXTERNAL_HOST), "{:?}", h.fake.calls());
    assert!(image_fetches(&h).is_empty());
    assert_eq!(attachment_lines(&h)[0]["outcome"], "not_ams");
}

#[tokio::test]
async fn a_screenshot_sent_as_a_file_opens_as_an_image() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    let r = open_image(&h.server(), ALLOWED, 5).await.unwrap();
    assert_eq!(r.is_error, Some(false));
    assert_eq!(
        r.content[0].as_text().unwrap().text,
        format!(
            "attachment: {SHOT_NAME} (image 5) from Sam Example, 1970-01-01T00:00Z (image/png, {}x{})",
            SHOT_SIZE.0, SHOT_SIZE.1
        )
    );
    assert!(r.content[1].as_image().is_some());
    // Read through Graph on SharePoint only, never as an AMS object.
    assert!(image_fetches(&h).is_empty(), "{:?}", h.fake.calls());
    assert!(h.fake.fetched(&format!(
        "shared_image https://contoso.sharepoint.com/sites/x/{SHOT_OK}.png"
    )));
    assert_eq!(attachment_lines(&h)[0]["outcome"], "returned");
}

#[tokio::test]
async fn a_picture_file_on_another_host_stays_a_file_and_is_never_fetched() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    let s = h.server();
    // Five images: the fifth is the SharePoint screenshot; diagram.png (file 3) is no image.
    assert!(
        open_image(&s, ALLOWED, 6)
            .await
            .unwrap_err()
            .starts_with("Message 6000 has no image 6")
    );
    assert_eq!(
        open(&s, ALLOWED, ATTACHMENT_MESSAGE, AttachmentKind::File, 3)
            .await
            .unwrap_err(),
        ATTACHMENT_OUTSIDE
    );
    assert!(!h.fake.fetched("diagram.png"), "{:?}", h.fake.calls());
}

#[tokio::test]
async fn a_switch_turned_off_while_the_image_downloads_drops_it() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    let (writer, scope) = (h.writer.clone(), h.scope.clone());
    *h.fake.during_image.lock().unwrap() = Some(Box::new(move || {
        writer
            .update(|p| {
                p.scope_entry(&scope)
                    .set_attachments(ALLOWED, false)
                    .unwrap();
            })
            .unwrap();
    }));
    assert_eq!(
        open_image(&h.server(), ALLOWED, 1).await.unwrap_err(),
        REFUSAL
    );
    assert_eq!(image_fetches(&h).len(), 1, "it was fetched, and dropped");
    let decisions: Vec<_> = h
        .log()
        .into_iter()
        .filter_map(|l| l["decision"].as_str().map(str::to_string))
        .collect();
    assert_eq!(decisions, ["allowed", "blocked"]);
    assert_eq!(attachment_lines(&h)[0]["outcome"], "refused");
}

#[tokio::test]
async fn a_chat_blocked_while_its_message_is_fetched_is_never_downloaded_from() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    let (writer, scope) = (h.writer.clone(), h.scope.clone());
    *h.fake.during_messages.lock().unwrap() = Some(Box::new(move || {
        writer
            .update(|p| {
                p.scope_entry(&scope)
                    .set_conversation(ALLOWED, None)
                    .unwrap()
            })
            .unwrap();
    }));
    assert_eq!(
        open_image(&h.server(), ALLOWED, 1).await.unwrap_err(),
        REFUSAL
    );
    assert!(image_fetches(&h).is_empty(), "{:?}", h.fake.calls());
    assert_eq!(attachment_lines(&h)[0]["outcome"], "refused");
}

#[tokio::test]
async fn the_caps_are_enforced_whatever_the_backend_hands_back() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    let s = h.server();
    // The fake ignores the cap it is given and returns one byte too many.
    assert_eq!(
        open_image(&s, ALLOWED, 3).await.unwrap_err(),
        ATTACHMENT_TOO_LARGE
    );
    assert_eq!(
        open_image(&s, ALLOWED, 4).await.unwrap_err(),
        ATTACHMENT_UNREADABLE
    );
    let lines = attachment_lines(&h);
    assert_eq!(lines[0]["outcome"], "too_large");
    assert_eq!(lines[0]["size"], MAX_IMAGE_DOWNLOAD + 1);
    assert_eq!(lines[1]["outcome"], "unreadable");
}

#[tokio::test]
async fn an_attachment_line_that_cannot_be_written_refuses_the_image() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    let log = h.dir.path().join("data").join(AUDIT_FILE);
    *h.fake.during_image.lock().unwrap() = Some(Box::new(move || {
        // The access line is written by now; the attachment line will not be.
        std::fs::remove_file(&log).unwrap();
        std::fs::create_dir(&log).unwrap();
    }));
    assert_eq!(
        open_image(&h.server(), ALLOWED, 1).await.unwrap_err(),
        REFUSAL_LOG
    );
}

async fn open_file(s: &Server, index: u32, page: Option<u32>) -> Result<CallToolResult, String> {
    s.read_attachment(Parameters(ReadAttachment {
        chat_id: ALLOWED.to_string(),
        message_id: ATTACHMENT_MESSAGE.to_string(),
        kind: AttachmentKind::File,
        index,
        page,
        transcribe: None,
    }))
    .await
}

#[tokio::test]
async fn files_pass_the_same_gate() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    share(&h, NOTES, Level::Read, false);
    let s = h.server();
    let kind = AttachmentKind::File;
    for id in [NOTES, BLOCKED, CHANNEL] {
        assert_eq!(
            open(&s, id, ATTACHMENT_MESSAGE, kind, 1).await.unwrap_err(),
            REFUSAL,
            "{id}"
        );
    }
    assert!(h.fake.calls().is_empty(), "{:?}", h.fake.calls());
    assert!(attachment_lines(&h).is_empty());
}

#[tokio::test]
async fn a_pdf_opens_as_its_pages_four_at_a_time() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    let s = h.server();
    let r = open_file(&s, 1, None).await.unwrap();
    assert_eq!(
        r.content[0].as_text().unwrap().text,
        "attachment: plan.pdf (file 1) from Sam Example, 1970-01-01T00:00Z (pages 1 to 4 of 6, as pictures; pass page=5 for the next pages)"
    );
    assert_eq!(r.content.len(), 5);
    assert!(r.content[1..].iter().all(|c| c.as_image().is_some()));
    let rest = open_file(&s, 1, Some(5)).await.unwrap();
    assert_eq!(rest.content.len(), 3);
    assert!(
        rest.content[0]
            .as_text()
            .unwrap()
            .text
            .ends_with("(pages 5 to 6 of 6, as pictures)")
    );
    assert_eq!(
        open_file(&s, 1, Some(9)).await.unwrap_err(),
        "This document has 6 pages; there is no page 9."
    );
    assert!(
        h.fake
            .fetched("shared_file https://contoso.sharepoint.com/sites/x/plan.pdf")
    );
}

#[tokio::test]
async fn a_screenshot_a_text_file_and_a_document_open_by_their_file_number() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    let s = h.server();
    // The screenshot is file 2 and image 5: either way it is the picture.
    let shot = open_file(&s, 2, None).await.unwrap();
    assert!(
        shot.content[0]
            .as_text()
            .unwrap()
            .text
            .starts_with(&format!(
                "attachment: {SHOT_NAME} (file 2) from Sam Example"
            ))
    );
    assert!(shot.content[1].as_image().is_some());
    let notes = open_file(&s, 4, None).await.unwrap();
    assert!(notes.content[0].as_text().unwrap().text.ends_with("(text)"));
    assert_eq!(notes.content[1].as_text().unwrap().text, NOTES_TEXT);
    // A Word document is read as the PDF Graph converts it to.
    let spec = open_file(&s, 5, None).await.unwrap();
    assert!(
        spec.content[0]
            .as_text()
            .unwrap()
            .text
            .ends_with("(pages 1 to 1 of 1, as pictures)")
    );
    assert!(h.fake.fetched(
        "shared_file https://contoso.sharepoint.com/sites/x/spec.docx max=26214400 pdf=true"
    ));
    // An archive is refused before anything is downloaded.
    assert!(
        open_file(&s, 6, None)
            .await
            .unwrap_err()
            .starts_with("IronTeams does not open archives (.zip)")
    );
    assert!(!h.fake.fetched("logs.zip"));
    let outcomes: Vec<String> = attachment_lines(&h)
        .iter()
        .map(|l| l["outcome"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        outcomes,
        ["returned", "returned", "returned", "unsupported"]
    );
}

#[test]
fn a_kind_can_be_named_the_way_people_say_it() {
    for (said, kind) in [
        ("image", AttachmentKind::Image),
        ("screenshot", AttachmentKind::Image),
        ("png", AttachmentKind::Image),
        ("picture", AttachmentKind::Image),
        ("file", AttachmentKind::File),
        ("document", AttachmentKind::File),
        ("pdf", AttachmentKind::File),
        ("voice", AttachmentKind::Voice),
        ("audio", AttachmentKind::Voice),
    ] {
        let k: AttachmentKind = serde_json::from_value(serde_json::json!(said)).unwrap();
        assert_eq!(k, kind, "{said}");
    }
}

// --- voice messages (docs/designs/speech-to-text.md, section 10; CUJ 5) ---

async fn open_voice(s: &Server, chat: &str, index: u32) -> Result<String, String> {
    let r = open(s, chat, ATTACHMENT_MESSAGE, AttachmentKind::Voice, index).await?;
    assert_eq!(r.is_error, Some(false));
    assert!(
        r.content.iter().all(|c| c.as_text().is_some()),
        "a voice message is text only"
    );
    Ok(result_text(&r))
}

/// A client joins the text blocks of one answer without a separator, so a voice message's header
/// and its transcript must be one block: two blocks read `...2026-12-17T11:58ZAutomatic transcript`.
#[tokio::test]
async fn a_voice_message_is_one_text_block_so_the_header_and_the_label_do_not_run_together() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    let s = h.server();
    let want = format!(
        "attachment: voice message 1 from Sam Example, 1970-01-01T00:00Z\n{VOICE_WHISPER_LABEL}\n"
    );
    let opened = open(&s, ALLOWED, ATTACHMENT_MESSAGE, AttachmentKind::Voice, 1)
        .await
        .unwrap();
    assert_eq!(opened.content.len(), 1, "{:?}", opened.content);
    assert!(
        opened.content[0].as_text().unwrap().text.starts_with(&want),
        "{:?}",
        opened.content
    );
    let transcribed = transcribe(&s, ALLOWED, 1).await.unwrap();
    assert_eq!(transcribed.content.len(), 1, "{:?}", transcribed.content);
    assert!(
        transcribed.content[0]
            .as_text()
            .unwrap()
            .text
            .starts_with(&want),
        "{:?}",
        transcribed.content
    );
}

#[tokio::test]
async fn voice_messages_open_as_whispers_text_teams_text_or_not_transcribed_yet() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    let s = h.server();
    let header =
        |n: u32| format!("attachment: voice message {n} from Sam Example, 1970-01-01T00:00Z");
    assert_eq!(
        open_voice(&s, ALLOWED, 1).await.unwrap(),
        format!(
            "{}\n{VOICE_WHISPER_LABEL}\n{WHISPER_SAID} [unsure: {WHISPER_UNSURE}]",
            header(1)
        )
    );
    assert_eq!(
        open_voice(&s, ALLOWED, 2).await.unwrap(),
        format!("{}\n{VOICE_NO_SPEECH}", header(2))
    );
    assert_eq!(
        open_voice(&s, ALLOWED, 3).await.unwrap(),
        format!("{}\n{VOICE_TEAMS_LABEL}\n{TEAMS_SAID}", header(3))
    );
    assert_eq!(
        open_voice(&s, ALLOWED, 4).await.unwrap(),
        format!("{}\n{VOICE_NOT_TRANSCRIBED}", header(4))
    );
    // Not AMS, and a number out of range: each says why.
    assert_eq!(
        open_voice(&s, ALLOWED, 5).await.unwrap_err(),
        ATTACHMENT_OUTSIDE
    );
    assert!(
        open_voice(&s, ALLOWED, 9)
            .await
            .unwrap_err()
            .starts_with("Message 6000 has no voice message 9")
    );
    let lines = attachment_lines(&h);
    let outcomes: Vec<&str> = lines
        .iter()
        .map(|l| l["outcome"].as_str().unwrap())
        .collect();
    assert_eq!(
        outcomes,
        [
            "returned",
            "no_speech",
            "returned_teams",
            "not_transcribed",
            "missing",
            "missing"
        ]
    );
    assert!(lines.iter().all(|l| l["attachment"] == "voice"));
    let log = h.log_text();
    for no in [WHISPER_SAID, WHISPER_UNSURE, TEAMS_SAID, VOICE_WHISPER] {
        assert!(!log.contains(no), "the log holds {no:?}");
    }
    // The MCP server never fetches the audio itself.
    assert!(!h.fake.fetched("ams_image"), "{:?}", h.fake.calls());
}

#[tokio::test]
async fn a_voice_message_in_a_chat_without_the_switch_or_level_is_refused_and_read_nowhere() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, false);
    let s = h.server();
    for id in [ALLOWED, BLOCKED, CHANNEL, NOTES] {
        for index in 1..=4 {
            assert_eq!(
                open_voice(&s, id, index).await.unwrap_err(),
                REFUSAL,
                "{id} {index}"
            );
        }
    }
    assert!(h.fake.calls().is_empty(), "{:?}", h.fake.calls());
    assert!(attachment_lines(&h).is_empty());
}

#[tokio::test]
async fn a_channel_and_a_thread_reply_open_images_and_voice_messages_when_the_switch_is_on() {
    let h = harness();
    share(&h, CHANNEL, Level::Read, true);
    let s = h.server();
    let thread = thread_of(CHANNEL, ROOT);
    for id in [CHANNEL.to_string(), thread.clone()] {
        let r = open_image(&s, &id, 1).await.unwrap();
        assert_eq!(r.is_error, Some(false), "{id}");
        assert_eq!(r.content.len(), 2, "{id}: a header line, then the picture");
        assert!(r.content[1].as_image().is_some(), "{id}");
        let voice = open_voice(&s, &id, 1).await.unwrap();
        assert!(voice.contains(WHISPER_SAID), "{id}: {voice}");
    }
    // The thread was fetched as a thread, the channel as the channel.
    assert!(
        h.fake.fetched(&format!("messages {thread} n=")),
        "{:?}",
        h.fake.calls()
    );
    assert!(
        h.fake.fetched(&format!("messages {CHANNEL} n=")),
        "{:?}",
        h.fake.calls()
    );
    assert_eq!(image_fetches(&h).len(), 2);
    // Every attachment line names the channel by its hash, a thread as its channel.
    let lines = attachment_lines(&h);
    assert_eq!(lines.len(), 4);
    for l in &lines {
        assert_eq!(l["outcome"], "returned");
        assert_eq!(l["chat"], hash_id(CHANNEL));
    }
    // read_chat of the channel and of the thread lists the attachments without the warning.
    for id in [CHANNEL, thread.as_str()] {
        let read = call(&s, "read_chat", id).await.unwrap();
        let line = message_text(&read, ATTACHMENT_MESSAGE);
        assert!(
            line.ends_with(&format!("  {ATTACHMENTS_LISTED}")),
            "{id}: {line}"
        );
    }
}

#[tokio::test]
async fn a_channel_with_the_switch_off_opens_nothing_and_fetches_nothing() {
    let h = harness();
    share(&h, CHANNEL, Level::Read, false);
    let s = h.server();
    for id in [CHANNEL.to_string(), thread_of(CHANNEL, ROOT)] {
        assert_eq!(open_image(&s, &id, 1).await.unwrap_err(), REFUSAL, "{id}");
        assert_eq!(open_voice(&s, &id, 1).await.unwrap_err(), REFUSAL, "{id}");
    }
    assert!(h.fake.calls().is_empty(), "{:?}", h.fake.calls());
    assert!(attachment_lines(&h).is_empty());
    // read_chat still reads the channel, and says its attachments cannot be opened.
    let read = call(&s, "read_chat", CHANNEL).await.unwrap();
    assert!(
        read.contains(&format!(
            "{ATTACHMENTS_LISTED} (attachments not shared with AI)"
        )),
        "{read}"
    );
    // The switch of one channel does not open another channel's attachments.
    h.allow(CHANNEL_BLOCKED, Level::Read);
    assert_eq!(
        open_image(&s, CHANNEL_BLOCKED, 1).await.unwrap_err(),
        REFUSAL
    );
}

/// The whole text of one message in `read_chat`'s output: from its line to the next message's,
/// which starts with `[<time>` (a body can span several lines, and holds `[image]` lines).
fn message_text<'a>(out: &'a str, message_id: &str) -> &'a str {
    let at = out
        .find(&format!("(message {message_id},"))
        .expect("the message is listed");
    let rest = &out[at..];
    let end = rest
        .match_indices("\n[")
        .map(|(i, _)| i)
        .find(|&i| rest[i + 2..].starts_with(|c: char| c.is_ascii_digit()))
        .unwrap_or(rest.len());
    &rest[..end]
}

#[tokio::test]
async fn read_chat_numbers_the_attachments_and_says_when_they_are_not_shared() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, false);
    let s = h.server();
    let off = call(&s, "read_chat", ALLOWED).await.unwrap();
    let line = message_text(&off, ATTACHMENT_MESSAGE);
    assert!(
        line.ends_with(&format!(
            "  {ATTACHMENTS_LISTED} (attachments not shared with AI)"
        )),
        "{line}"
    );
    let (scope, w) = (h.scope.clone(), h.writer.clone());
    w.update(|p| {
        p.scope_entry(&scope)
            .set_attachments(ALLOWED, true)
            .unwrap();
    })
    .unwrap();
    let on = call(&s, "read_chat", ALLOWED).await.unwrap();
    let line = message_text(&on, ATTACHMENT_MESSAGE);
    assert!(line.ends_with(&format!("  {ATTACHMENTS_LISTED}")), "{line}");
    // A message without attachments lists none, and reading opened nothing.
    assert!(!on.contains("body of 19:allowed@thread.v2  "), "{on}");
    assert!(image_fetches(&h).is_empty());
    // catch_up says the same of the same message.
    let caught = call(&s, "catch_up", ALLOWED).await.unwrap();
    assert!(caught.contains(ATTACHMENTS_LISTED), "{caught}");
}

// --- transcribe_voice (docs/mcp.md, "Voice messages") ---

async fn transcribe(s: &Server, chat: &str, index: u32) -> Result<CallToolResult, String> {
    s.transcribe_voice(Parameters(TranscribeVoice {
        chat_id: chat.to_string(),
        message_id: ATTACHMENT_MESSAGE.to_string(),
        index,
    }))
    .await
}

async fn transcribe_text(s: &Server, chat: &str, index: u32) -> Result<String, String> {
    let r = transcribe(s, chat, index).await?;
    assert_eq!(r.is_error, Some(false));
    assert!(r.content.iter().all(|c| c.as_text().is_some()));
    Ok(result_text(&r))
}

fn voice_header(n: u32) -> String {
    format!("attachment: voice message {n} from Sam Example, 1970-01-01T00:00Z")
}

fn ran(h: &Harness) -> bool {
    h.fake.fetched("transcribe_voice ")
}

#[tokio::test]
async fn transcribe_voice_returns_a_stored_transcript_without_running_an_engine() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    let s = h.server();
    assert_eq!(
        transcribe_text(&s, ALLOWED, 1).await.unwrap(),
        format!(
            "{}\n{VOICE_WHISPER_LABEL}\n{WHISPER_SAID} [unsure: {WHISPER_UNSURE}]",
            voice_header(1)
        )
    );
    assert_eq!(
        transcribe_text(&s, ALLOWED, 2).await.unwrap(),
        format!("{}\n{VOICE_NO_SPEECH}", voice_header(2))
    );
    assert!(!ran(&h), "{:?}", h.fake.calls());
    let outcomes: Vec<String> = attachment_lines(&h)
        .iter()
        .map(|l| l["outcome"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(outcomes, ["returned", "no_speech"]);
}

#[tokio::test]
async fn transcribe_voice_runs_the_engine_when_nothing_is_stored_and_returns_its_text() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    let s = h.server();
    // Neither a stored transcript nor Teams' (4), and Teams' only (3): both run the engine, which
    // stores the text for the app (the live backend; the fake only answers).
    for index in [4, 3] {
        assert_eq!(
            transcribe_text(&s, ALLOWED, index).await.unwrap(),
            format!(
                "{}\n{VOICE_WHISPER_LABEL}\n{WHISPER_SAID} [unsure: {WHISPER_UNSURE}]",
                voice_header(index)
            )
        );
    }
    assert!(h.fake.fetched(&format!("transcribe_voice {VOICE_NONE}")));
    assert!(h.fake.fetched(&format!("transcribe_voice {VOICE_TEAMS}")));
    assert!(
        !h.fake.fetched("voice_teams_transcript"),
        "IronTeams' own transcript was asked for"
    );
    let lines = attachment_lines(&h);
    assert!(lines.iter().all(|l| l["outcome"] == "transcribed"));
    assert!(
        h.log()
            .iter()
            .filter(|l| l.get("tool").is_some())
            .all(|l| l["tool"] == "transcribe_voice" && l["decision"] == "allowed")
    );
    let log = h.log_text();
    for no in [WHISPER_SAID, WHISPER_UNSURE, VOICE_NONE] {
        assert!(!log.contains(no), "the log holds {no:?}");
    }
}

#[tokio::test]
async fn transcribe_voice_with_elevenlabs_chosen_gets_the_elevenlabs_label() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    let mut cloud = stored(VOICE_NONE, Status::Done);
    cloud.engine = stt::db::ENGINE_ELEVENLABS.into();
    *h.fake.transcription.lock().unwrap() = Some(Transcription::Done(cloud));
    assert_eq!(
        transcribe_text(&h.server(), ALLOWED, 4).await.unwrap(),
        // No `[unsure: …]` marks: ElevenLabs has no Whisper confidence.
        format!(
            "{}\n{VOICE_ELEVENLABS_LABEL}\n{WHISPER_SAID} {WHISPER_UNSURE}",
            voice_header(4)
        )
    );
}

#[tokio::test]
async fn transcribe_voice_without_an_engine_set_up_says_what_to_set_up() {
    for n in [
        transcribe::NotReady::Whisper,
        transcribe::NotReady::ElevenLabsKey,
    ] {
        let h = harness();
        share(&h, ALLOWED, Level::Read, true);
        *h.fake.transcription.lock().unwrap() = Some(Transcription::NotReady(n));
        let err = transcribe(&h.server(), ALLOWED, 4).await.unwrap_err();
        assert_eq!(err, transcribe_not_ready(n));
        assert!(err.contains(n.what()), "{err}");
        assert_eq!(attachment_lines(&h)[0]["outcome"], "not_ready");
    }
    assert_eq!(
        transcribe_not_ready(transcribe::NotReady::Whisper),
        "Speech to text is not set up in IronTeams, so this voice message cannot be transcribed. Ask the user to set up Whisper (Download in Settings › Speech to text) in IronTeams."
    );
}

#[tokio::test]
async fn a_failed_transcription_is_a_fixed_text() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    *h.fake.transcription.lock().unwrap() =
        Some(Transcription::Failed(transcribe::JobError::Failed.text()));
    assert_eq!(
        transcribe(&h.server(), ALLOWED, 4).await.unwrap_err(),
        "Transcription failed."
    );
    assert_eq!(attachment_lines(&h)[0]["outcome"], "failed");
}

#[tokio::test]
async fn transcribe_voice_needs_the_attachments_switch_and_a_level() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, false);
    h.allow(CHANNEL, Level::Read);
    let s = h.server();
    for id in [ALLOWED, BLOCKED, CHANNEL] {
        assert_eq!(transcribe(&s, id, 4).await.unwrap_err(), REFUSAL, "{id}");
    }
    assert!(h.fake.calls().is_empty(), "{:?}", h.fake.calls());
    assert!(attachment_lines(&h).is_empty());
}

#[tokio::test]
async fn transcribe_voice_works_in_a_channel_and_a_thread_when_the_switch_is_on() {
    let h = harness();
    share(&h, CHANNEL, Level::Read, true);
    let s = h.server();
    let thread = thread_of(CHANNEL, ROOT);
    for id in [CHANNEL, thread.as_str()] {
        // Stored text is returned; with none the engine runs.
        assert_eq!(
            transcribe_text(&s, id, 1).await.unwrap(),
            format!(
                "{}\n{VOICE_WHISPER_LABEL}\n{WHISPER_SAID} [unsure: {WHISPER_UNSURE}]",
                voice_header(1)
            ),
            "{id}"
        );
        assert!(
            transcribe_text(&s, id, 4)
                .await
                .unwrap()
                .contains(WHISPER_SAID),
            "{id}"
        );
    }
    assert!(ran(&h));
    assert!(
        h.fake.fetched(&format!("messages {thread} n=")),
        "{:?}",
        h.fake.calls()
    );
    let lines = attachment_lines(&h);
    assert_eq!(lines.len(), 4);
    for l in &lines {
        assert_eq!(l["chat"], hash_id(CHANNEL));
    }
    // The switch off, in the same channel, refuses before anything runs.
    let (writer, scope) = (h.writer.clone(), h.scope.clone());
    writer
        .update(|p| {
            p.scope_entry(&scope)
                .set_attachments(CHANNEL, false)
                .unwrap();
        })
        .unwrap();
    let before = h.fake.calls().len();
    for id in [CHANNEL.to_string(), thread] {
        assert_eq!(transcribe(&s, &id, 4).await.unwrap_err(), REFUSAL, "{id}");
    }
    assert_eq!(h.fake.calls().len(), before);
}

#[tokio::test]
async fn a_switch_turned_off_while_the_engine_runs_returns_nothing() {
    let h = harness();
    share(&h, ALLOWED, Level::Read, true);
    let (writer, scope) = (h.writer.clone(), h.scope.clone());
    *h.fake.during_transcribe.lock().unwrap() = Some(Box::new(move || {
        writer
            .update(|p| {
                p.scope_entry(&scope)
                    .set_attachments(ALLOWED, false)
                    .unwrap();
            })
            .unwrap();
    }));
    let err = transcribe(&h.server(), ALLOWED, 4).await.unwrap_err();
    assert_eq!(err, REFUSAL);
    assert!(ran(&h), "the engine ran");
    assert!(!err.contains(WHISPER_SAID));
    assert_eq!(attachment_lines(&h)[0]["outcome"], "refused");
}

// --- files from this computer ---

/// A folder for files to attach, with no hidden part (see `uploads`' tests). Not the system temp
/// folder on Windows and macOS: it lies under AppData there, and under /var (a system folder
/// `uploads` refuses) on macOS.
fn attach_dir() -> tempfile::TempDir {
    let mut b = tempfile::Builder::new();
    b.prefix("ironteams-attach-test");
    #[cfg(any(windows, target_os = "macos"))]
    return b.tempdir_in(std::env::current_dir().unwrap()).unwrap();
    #[cfg(not(any(windows, target_os = "macos")))]
    b.tempdir().unwrap()
}

fn attach(dir: &tempfile::TempDir, name: &str, data: &[u8]) -> String {
    let p = dir.path().join(name);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&p, data).unwrap();
    p.to_string_lossy().into_owned()
}

fn with_files(chat_id: &str, text: &str, files: Vec<String>) -> DraftMessage {
    DraftMessage {
        chat_id: chat_id.into(),
        text: text.into(),
        reply_to_message_id: None,
        subject: None,
        attachments: files,
        mentions: vec![],
        importance: None,
        send_at: None,
    }
}

#[tokio::test]
async fn a_message_with_a_picture_and_a_file_lists_both_and_sends_them_as_drafted() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    let s = h.server();
    let d = attach_dir();
    let pic = attach(&d, "shot.png", &png(800, 600));
    let doc = attach(&d, "clip.mp4", b"not really a video");
    let drafted = s
        .draft_message(Parameters(with_files(
            ALLOWED,
            "Here it is",
            vec![pic, doc],
        )))
        .await
        .unwrap();
    assert!(drafted.contains("---\nHere it is\n---"), "{drafted}");
    assert!(
        drafted.contains("Files from this computer (2), sent as they are now:"),
        "{drafted}"
    );
    assert!(
        drafted.contains("- shot.png (") && drafted.contains("picture, shown in the message)"),
        "{drafted}"
    );
    assert!(
        drafted.contains("- clip.mp4 (18 bytes, file) from "),
        "{drafted}"
    );
    assert!(!h.fake.fetched("execute"));
    s.send_draft(Parameters(DraftId {
        draft_id: draft_id_of(&drafted),
    }))
    .await
    .unwrap();
    let sent = h
        .fake
        .calls()
        .into_iter()
        .find(|c| c.starts_with("execute"))
        .unwrap();
    assert!(sent.contains("name: \"shot.png\""), "{sent}");
    assert!(sent.contains("inline: Some((400, 300))"), "{sent}");
    assert!(sent.contains("name: \"clip.mp4\""), "{sent}");
    assert!(sent.contains("inline: None"), "{sent}");
}

#[tokio::test]
async fn files_alone_need_no_text_but_a_subject_or_a_quote_does() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    h.allow(CHANNEL, Level::ReadDraft);
    let s = h.server();
    let d = attach_dir();
    let doc = attach(&d, "notes.txt", b"hello");
    let drafted = s
        .draft_message(Parameters(with_files(ALLOWED, " ", vec![doc.clone()])))
        .await
        .unwrap();
    assert!(
        drafted.contains("(no text, only the files below)"),
        "{drafted}"
    );
    assert_eq!(
        s.draft_message(Parameters(with_files(ALLOWED, " ", vec![])))
            .await,
        Err("empty message".into())
    );
    let mut quoted = with_files(ALLOWED, "", vec![doc.clone()]);
    quoted.reply_to_message_id = Some("5000".into());
    assert!(
        s.draft_message(Parameters(quoted))
            .await
            .unwrap_err()
            .contains("needs text")
    );
    let mut post = with_files(CHANNEL, "", vec![doc]);
    post.subject = Some("Release".into());
    assert!(
        s.draft_message(Parameters(post))
            .await
            .unwrap_err()
            .contains("needs a message text")
    );
}

#[tokio::test]
async fn a_file_changed_after_the_draft_is_not_sent_and_nothing_else_is() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    let s = h.server();
    let d = attach_dir();
    let doc = attach(&d, "plan.txt", b"v1");
    let drafted = s
        .draft_message(Parameters(with_files(ALLOWED, "plan", vec![doc.clone()])))
        .await
        .unwrap();
    std::fs::write(&doc, b"v2 with a secret").unwrap();
    let e = s
        .send_draft(Parameters(DraftId {
            draft_id: draft_id_of(&drafted),
        }))
        .await
        .unwrap_err();
    assert!(e.contains("plan.txt changed or was moved"), "{e}");
    assert!(!h.fake.fetched("execute"), "nothing was sent");
}

#[tokio::test]
async fn hidden_and_key_files_are_refused_and_no_draft_is_kept() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    let s = h.server();
    let d = attach_dir();
    for (path, why) in [
        (attach(&d, ".config/app/token.json", b"x"), "hidden"),
        (attach(&d, "certs/server.key", b"x"), "key, certificate"),
        ("relative.txt".to_string(), "full path"),
    ] {
        let e = s
            .draft_message(Parameters(with_files(ALLOWED, "x", vec![path.clone()])))
            .await
            .unwrap_err();
        assert!(e.contains(why), "{path}: {e}");
    }
    assert_eq!(s.drafts().count(), 0);
}

#[tokio::test]
async fn files_are_not_looked_at_where_drafting_is_not_allowed() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    let s = h.server();
    // The path does not exist: a refusal by the gate says nothing about it.
    let e = s
        .draft_message(Parameters(with_files(
            ALLOWED,
            "x",
            vec!["/nowhere/at/all.txt".into()],
        )))
        .await
        .unwrap_err();
    assert_eq!(e, REFUSAL);
}

#[tokio::test]
async fn a_web_address_in_a_channel_post_is_sent_as_a_link_that_opens_in_a_new_tab() {
    let h = harness();
    h.allow(CHANNEL, Level::ReadDraft);
    let s = h.server();
    let drafted = s
        .draft_message(Parameters(channel_message(
            "PR: https://github.com/o/r/pull/1387",
            None,
            None,
        )))
        .await
        .unwrap();
    s.send_draft(Parameters(DraftId {
        draft_id: draft_id_of(&drafted),
    }))
    .await
    .unwrap();
    let sent = h
        .fake
        .calls()
        .into_iter()
        .find(|c| c.starts_with("execute"))
        .unwrap();
    assert!(
        sent.contains(
            r#"<a href=\"https://github.com/o/r/pull/1387\" rel=\"noreferrer noopener\""#
        ),
        "{sent}"
    );
    assert!(
        sent.contains(r#"target=\"_blank\">https://github.com/o/r/pull/1387</a>"#),
        "{sent}"
    );
}

/// Drafts `text` as a new channel post, sends it and gives the preview and the sent request.
async fn post_and_send(text: &str) -> (String, String) {
    let h = harness();
    h.allow(CHANNEL, Level::ReadDraft);
    let s = h.server();
    let drafted = s
        .draft_message(Parameters(channel_message(text, None, None)))
        .await
        .unwrap();
    s.send_draft(Parameters(DraftId {
        draft_id: draft_id_of(&drafted),
    }))
    .await
    .unwrap();
    let sent = h
        .fake
        .calls()
        .into_iter()
        .find(|c| c.starts_with("execute"))
        .unwrap();
    (drafted, sent)
}

#[tokio::test]
async fn a_ticket_id_can_carry_its_link_and_the_preview_says_where_it_goes() {
    let (drafted, sent) =
        post_and_send("[AGH-12326](https://linear.app/velents/issue/AGH-12326) is ready").await;
    assert!(
        sent.contains(r#"<a href=\"https://linear.app/velents/issue/AGH-12326\""#),
        "{sent}"
    );
    assert!(
        sent.contains(r#"target=\"_blank\">AGH-12326</a>"#),
        "{sent}"
    );
    assert!(!sent.contains("[AGH-12326]"), "{sent}");
    assert!(
        drafted.contains("Links: AGH-12326 -> https://linear.app/velents/issue/AGH-12326"),
        "{drafted}"
    );
}

#[tokio::test]
async fn only_web_and_mail_addresses_become_links_on_words() {
    let (drafted, sent) = post_and_send("[click](javascript:alert(1)) <b>raw</b>").await;
    assert!(!sent.contains("href=\\\"javascript"), "{sent}");
    assert!(sent.contains("&lt;b&gt;raw&lt;/b&gt;"), "{sent}");
    assert!(!drafted.contains("Links:"), "{drafted}");
}

#[tokio::test]
async fn markdown_formats_the_message_like_the_app_message_box_does() {
    let (drafted, sent) = post_and_send(
        "**Done**\n- backend: https://github.com/o/r/pull/1\n- `tenants:migrate` needed\n- بعد الـ deploy اعمل reprocess",
    )
    .await;
    assert!(sent.contains("<strong>Done</strong>"), "{sent}");
    assert!(
        sent.contains("<ul>") && sent.matches("<li").count() == 3,
        "{sent}"
    );
    assert!(sent.contains("<code>tenants:migrate</code>"), "{sent}");
    assert!(sent.contains(r#"dir=\"rtl\""#), "{sent}");
    // A bare address reads as itself: the preview has nothing to add.
    assert!(!drafted.contains("Links:"), "{drafted}");
}

#[test]
fn identifiers_with_underscores_and_stars_stay_as_typed() {
    let html = super::write::text_html_for_tests("support_ticket_fields and 2*3*4");
    assert!(html.contains("support_ticket_fields and 2*3*4"), "{html}");
}

// --- @mentions ---

fn mentioning(chat_id: &str, text: &str, ids: &[&str]) -> DraftMessage {
    DraftMessage {
        chat_id: chat_id.into(),
        text: text.into(),
        reply_to_message_id: None,
        subject: None,
        attachments: vec![],
        mentions: ids.iter().map(|i| i.to_string()).collect(),
        importance: None,
        send_at: None,
    }
}

#[tokio::test]
async fn a_chat_member_is_mentioned_by_id_and_the_send_carries_the_mention() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    let s = h.server();
    let drafted = s
        .draft_message(Parameters(mentioning(
            ALLOWED,
            "@Sam please look at this",
            &[OTHER],
        )))
        .await
        .unwrap();
    assert!(
        drafted.contains("---\n@Sam please look at this\n---"),
        "{drafted}"
    );
    assert!(
        drafted.contains("Mentions (Teams notifies them): Sam Example"),
        "{drafted}"
    );
    s.send_draft(Parameters(DraftId {
        draft_id: draft_id_of(&drafted),
    }))
    .await
    .unwrap();
    let sent = h
        .fake
        .calls()
        .into_iter()
        .find(|c| c.starts_with("execute"))
        .unwrap();
    assert!(sent.contains(&format!("mri: \"{OTHER}\"")), "{sent}");
    assert!(sent.contains("display_name: \"Sam\""), "{sent}");
    assert!(sent.contains("kind: Person"), "{sent}");
    assert!(
        sent.contains(r#"itemid=\"0\">Sam</span>"#),
        "the HTML holds the span: {sent}"
    );
}

#[tokio::test]
async fn a_mention_must_be_a_member_a_person_and_written_in_the_text() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    let s = h.server();
    for (p, want) in [
        (
            mentioning(ALLOWED, "@Pat hi", &[PEER_MRI]),
            "is not a member of this chat",
        ),
        (
            mentioning(ALLOWED, "hi team", &[OTHER]),
            "write @Sam Example in the text",
        ),
        (mentioning(ALLOWED, "@x", &["Zed"]), "nobody named Zed"),
        (
            mentioning(ALLOWED, "@General", &["channel"]),
            "this is a chat",
        ),
    ] {
        let e = s.draft_message(Parameters(p)).await.unwrap_err();
        assert!(e.contains(want), "{e}");
    }
    assert_eq!(s.drafts().count(), 0);
    assert!(!h.fake.fetched("execute"));
}

#[tokio::test]
async fn a_channel_post_can_mention_the_channel() {
    let h = harness();
    h.allow(CHANNEL, Level::ReadDraft);
    let s = h.server();
    let drafted = s
        .draft_message(Parameters(mentioning(
            CHANNEL,
            &format!("@{CHANNEL_NAME} deploy at 5"),
            &["channel"],
        )))
        .await
        .unwrap();
    assert!(
        drafted.contains(&format!(
            "Mentions (Teams notifies them): everyone in the channel ({CHANNEL_NAME})"
        )),
        "{drafted}"
    );
    s.send_draft(Parameters(DraftId {
        draft_id: draft_id_of(&drafted),
    }))
    .await
    .unwrap();
    let sent = h
        .fake
        .calls()
        .into_iter()
        .find(|c| c.starts_with("execute"))
        .unwrap();
    assert!(sent.contains(&format!("mri: \"{CHANNEL}\"")), "{sent}");
    assert!(sent.contains("kind: Channel"), "{sent}");
}

#[tokio::test]
async fn a_person_is_mentioned_by_name_in_a_chat_and_in_a_channel() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    h.allow(CHANNEL, Level::ReadDraft);
    let s = h.server();
    for chat in [ALLOWED, CHANNEL] {
        let drafted = s
            .draft_message(Parameters(mentioning(
                chat,
                "@Sam Example over to you",
                &["Sam Example"],
            )))
            .await
            .unwrap();
        assert!(
            drafted.contains("Mentions (Teams notifies them): Sam Example"),
            "{chat}: {drafted}"
        );
        let first = s
            .draft_message(Parameters(mentioning(chat, "thanks @Sam", &["sam"])))
            .await
            .unwrap();
        assert!(
            first.contains("Mentions (Teams notifies them): Sam Example"),
            "{first}"
        );
    }
}

// --- draft_edit_message ---

/// An edit of `message_id` in `chat`, with `text` and no mentions.
fn edit(chat: &str, message_id: &str, text: &str) -> DraftEditMessage {
    DraftEditMessage {
        chat_id: chat.into(),
        message_id: message_id.into(),
        text: text.into(),
        mentions: vec![],
        attachments: vec![],
    }
}

/// The last `execute` call the fake recorded.
fn last_execute(h: &Harness) -> String {
    h.fake
        .calls()
        .into_iter()
        .rfind(|c| c.starts_with("execute"))
        .expect("an execute call")
}

#[tokio::test]
async fn editing_a_quoted_reply_keeps_its_quote_and_changes_only_my_text() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    let quote = r#"<blockquote itemscope itemtype="http://schema.skype.com/Reply" itemid="5000"><strong itemprop="mri" itemid="8:orgid:other">Sam</strong><p itemprop="preview">lunch?</p></blockquote>"#;
    let mut mine = msg(ALLOWED, ME, "yes, at noon", 6_000);
    mine.content = format!("{quote}<p>yes, at noon</p>");
    *h.fake.page.lock().unwrap() = Some(vec![msg(ALLOWED, OTHER, "lunch?", 5_000), mine]);
    let s = h.server();
    let drafted = s
        .draft_edit_message(Parameters(edit(ALLOWED, "6000", "yes, at one")))
        .await
        .unwrap();
    s.send_draft(Parameters(DraftId {
        draft_id: draft_id_of(&drafted),
    }))
    .await
    .unwrap();
    let sent = last_execute(&h);
    assert!(
        sent.contains("schema.skype.com/Reply"),
        "the quote stays: {sent}"
    );
    assert!(sent.contains("yes, at one"), "{sent}");
    assert!(!sent.contains("yes, at noon"), "{sent}");
}

#[tokio::test]
async fn editing_my_own_chat_message_shows_old_and_new_and_sends_an_edit_on_approval() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    *h.fake.page.lock().unwrap() = Some(vec![
        msg(ALLOWED, OTHER, "lunch?", 5_000),
        msg(ALLOWED, ME, "see you at noon, teh door", 6_000),
    ]);
    let s = h.server();
    let drafted = s
        .draft_edit_message(Parameters(edit(
            ALLOWED,
            "6000",
            "see you at noon, **the** door",
        )))
        .await
        .unwrap();
    assert!(drafted.contains("Edit your message in "), "{drafted}");
    assert!(drafted.contains(ALLOWED), "{drafted}");
    assert!(
        drafted.contains("see you at noon, teh door\n---\nsee you at noon, **the** door\n---"),
        "old text, then the new one: {drafted}"
    );
    assert!(drafted.contains("(sent "), "{drafted}");
    assert!(drafted.contains("Nothing has been sent."), "{drafted}");
    assert!(
        !h.fake.fetched("execute"),
        "nothing happens before send_draft"
    );
    s.send_draft(Parameters(DraftId {
        draft_id: draft_id_of(&drafted),
    }))
    .await
    .unwrap();
    let sent = last_execute(&h);
    assert!(sent.starts_with("execute EditMessage {"), "{sent}");
    assert!(sent.contains(&format!("chat_id: \"{ALLOWED}\"")), "{sent}");
    assert!(sent.contains("message_id: \"6000\""), "{sent}");
    assert!(
        sent.contains("<b>the</b> door") || sent.contains("<strong>the</strong> door"),
        "the new text is rendered like a draft_message text: {sent}"
    );
    assert!(sent.contains("mentions: []"), "{sent}");
    let writes: Vec<_> = h
        .log()
        .into_iter()
        .filter(|l| l.get("outcome").is_some())
        .collect();
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert_eq!(writes[0]["write"], "edit_message");
    assert_eq!(writes[0]["outcome"], "sent");
}

#[tokio::test]
async fn editing_somebody_elses_message_is_refused_and_no_draft_is_kept() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    *h.fake.page.lock().unwrap() = Some(vec![
        msg(ALLOWED, OTHER, "lunch?", 5_000),
        msg(ALLOWED, ME, "sure", 6_000),
    ]);
    let s = h.server();
    let err = s
        .draft_edit_message(Parameters(edit(ALLOWED, "5000", "lunch at one")))
        .await
        .unwrap_err();
    assert!(err.contains("you can only edit your own messages"), "{err}");
    let err = s
        .draft_edit_message(Parameters(edit(ALLOWED, "9999", "x")))
        .await
        .unwrap_err();
    assert!(err.contains("not among the last 50"), "{err}");
    let err = s
        .draft_edit_message(Parameters(edit(ALLOWED, "6000", "  ")))
        .await
        .unwrap_err();
    assert!(err.contains("empty message"), "{err}");
    assert_eq!(s.drafts().count(), 0, "no draft is kept");
    assert!(!h.fake.fetched("execute"));
}

#[tokio::test]
async fn a_deleted_message_cannot_be_edited() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    let mut gone = msg(ALLOWED, ME, "oops", 6_000);
    gone.deleted = true;
    *h.fake.page.lock().unwrap() = Some(vec![gone]);
    let s = h.server();
    assert!(
        s.draft_edit_message(Parameters(edit(ALLOWED, "6000", "fixed")))
            .await
            .is_err()
    );
    assert_eq!(s.drafts().count(), 0);
}

#[tokio::test]
async fn editing_in_a_channel_thread_goes_to_the_thread_whichever_id_names_the_chat() {
    let h = harness();
    h.allow(CHANNEL, Level::ReadDraft);
    // The page: Sam's post (ROOT), my reply in its thread (7000), and my own post (8000).
    let mut page = channel_page();
    page.push(msg(CHANNEL, ME, "my own post", 8_000));
    *h.fake.page.lock().unwrap() = Some(page);
    let s = h.server();
    let thread = thread_of(CHANNEL, ROOT);
    for (chat, message_id, target) in [
        (thread.as_str(), "7000", thread.as_str()),
        (CHANNEL, "7000", thread.as_str()),
        (CHANNEL, "8000", CHANNEL),
    ] {
        let drafted = s
            .draft_edit_message(Parameters(edit(chat, message_id, "Sounds great")))
            .await
            .unwrap();
        assert!(
            drafted.contains(&format!(
                "Edit your message in {TEAM_NAME} › {CHANNEL_NAME} ({CHANNEL}) (sent "
            )),
            "{drafted}"
        );
        s.send_draft(Parameters(DraftId {
            draft_id: draft_id_of(&drafted),
        }))
        .await
        .unwrap();
        let sent = last_execute(&h);
        assert!(sent.contains(&format!("chat_id: \"{target}\"")), "{sent}");
        assert!(
            sent.contains(&format!("message_id: \"{message_id}\"")),
            "{sent}"
        );
    }
    // Sam's post is not mine, in a thread or not.
    let err = s
        .draft_edit_message(Parameters(edit(&thread, ROOT, "x")))
        .await
        .unwrap_err();
    assert!(err.contains("you can only edit your own messages"), "{err}");
}

#[tokio::test]
async fn an_edit_can_mention_people_and_warns_that_old_mentions_not_repeated_are_removed() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    let mut mine = msg(ALLOWED, ME, "@Sam look", 6_000);
    mine.mentions = vec![teams_proto::mentions::Mention {
        item_id: 0,
        mri: OTHER.into(),
        display_name: "Sam".into(),
        kind: teams_proto::mentions::MentionKind::Person,
    }];
    *h.fake.page.lock().unwrap() = Some(vec![msg(ALLOWED, OTHER, "hi", 5_000), mine]);
    let s = h.server();
    // No mentions sent again: the preview says the old one goes away.
    let drafted = s
        .draft_edit_message(Parameters(edit(ALLOWED, "6000", "look at this")))
        .await
        .unwrap();
    assert!(drafted.contains("are removed"), "{drafted}");
    // Sam named again: kept, and Teams is told.
    let drafted = s
        .draft_edit_message(Parameters(DraftEditMessage {
            mentions: vec![OTHER.into()],
            ..edit(ALLOWED, "6000", "@Sam please look")
        }))
        .await
        .unwrap();
    assert!(
        drafted.contains("Mentions (Teams notifies them): Sam Example"),
        "{drafted}"
    );
    s.send_draft(Parameters(DraftId {
        draft_id: draft_id_of(&drafted),
    }))
    .await
    .unwrap();
    let sent = last_execute(&h);
    assert!(sent.contains(&format!("mri: \"{OTHER}\"")), "{sent}");
    assert!(sent.contains("kind: Person"), "{sent}");
}

#[tokio::test]
async fn a_chat_or_channel_at_can_read_refuses_edit_drafts_and_fetches_nothing() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    h.allow(CHANNEL, Level::Read);
    let s = h.server();
    for id in [
        ALLOWED.to_string(),
        BLOCKED.to_string(),
        CHANNEL.to_string(),
        thread_of(CHANNEL, ROOT),
        CHANNEL_BLOCKED.to_string(),
    ] {
        assert_eq!(
            call(&s, "draft_edit_message", &id).await,
            Err(REFUSAL.to_string()),
            "{id}"
        );
    }
    assert!(h.fake.calls().is_empty(), "{:?}", h.fake.calls());
    assert_eq!(s.drafts().count(), 0);
}

// --- delivery options and scheduled messages ---

fn chat_text(text: &str) -> DraftMessage {
    mentioning(ALLOWED, text, &[])
}

#[tokio::test]
async fn an_important_message_says_so_in_the_preview_and_is_sent_as_important() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    let s = h.server();
    let drafted = s
        .draft_message(Parameters(DraftMessage {
            importance: Some("important".into()),
            ..chat_text("deploy at 5")
        }))
        .await
        .unwrap();
    assert!(drafted.contains("Delivered as Important"), "{drafted}");
    s.send_draft(Parameters(DraftId {
        draft_id: draft_id_of(&drafted),
    }))
    .await
    .unwrap();
    let sent = h
        .fake
        .calls()
        .into_iter()
        .find(|c| c.starts_with("execute"))
        .unwrap();
    assert!(sent.contains("importance: Important"), "{sent}");
}

#[tokio::test]
async fn urgent_warns_about_repeated_notifications_and_is_refused_in_a_channel() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    h.allow(CHANNEL, Level::ReadDraft);
    let s = h.server();
    let drafted = s
        .draft_message(Parameters(DraftMessage {
            importance: Some("urgent".into()),
            ..chat_text("prod is down")
        }))
        .await
        .unwrap();
    assert!(drafted.contains("Delivered as Urgent"), "{drafted}");
    let e = s
        .draft_message(Parameters(DraftMessage {
            importance: Some("urgent".into()),
            ..channel_message("prod is down", None, None)
        }))
        .await
        .unwrap_err();
    assert!(e.contains("urgent is for chats"), "{e}");
    let e = s
        .draft_message(Parameters(DraftMessage {
            importance: Some("loud".into()),
            ..chat_text("x")
        }))
        .await
        .unwrap_err();
    assert!(e.contains("normal, important or urgent"), "{e}");
}

#[tokio::test]
async fn a_message_can_be_scheduled_in_a_chat_for_later() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    let s = h.server();
    let at = teams_proto::time::now_ms() + 3_600_000;
    let drafted = s
        .draft_message(Parameters(DraftMessage {
            send_at: Some(calendar::format_iso_ms(at)),
            ..chat_text("good morning")
        }))
        .await
        .unwrap();
    assert!(drafted.contains("Schedule for"), "{drafted}");
    assert!(!h.fake.fetched("execute"), "nothing before send_draft");
    s.send_draft(Parameters(DraftId {
        draft_id: draft_id_of(&drafted),
    }))
    .await
    .unwrap();
    let sent = h
        .fake
        .calls()
        .into_iter()
        .find(|c| c.starts_with("execute"))
        .unwrap();
    assert!(sent.starts_with("execute Schedule {"), "{sent}");
    assert!(
        sent.contains(&format!("send_at_ms: {}", at / 1000 * 1000))
            || sent.contains(&format!("send_at_ms: {at}")),
        "{sent}"
    );
}

#[tokio::test]
async fn a_scheduled_message_is_text_only_in_a_chat_and_in_the_future() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    h.allow(CHANNEL, Level::ReadDraft);
    let s = h.server();
    let later = calendar::format_iso_ms(teams_proto::time::now_ms() + 3_600_000);
    let refused = |e: Result<String, String>| e.unwrap_err();
    let e = refused(
        s.draft_message(Parameters(DraftMessage {
            send_at: Some("2020-01-01T09:00:00Z".into()),
            ..chat_text("x")
        }))
        .await,
    );
    assert!(e.contains("at least 2 minutes"), "{e}");
    let e = refused(
        s.draft_message(Parameters(DraftMessage {
            send_at: Some("2030-01-01T09:00:00".into()),
            ..chat_text("x")
        }))
        .await,
    );
    assert!(e.contains("with its offset"), "{e}");
    let e = refused(
        s.draft_message(Parameters(DraftMessage {
            send_at: Some(later.clone()),
            importance: Some("important".into()),
            ..chat_text("x")
        }))
        .await,
    );
    assert!(e.contains("text only"), "{e}");
    let e = refused(
        s.draft_message(Parameters(DraftMessage {
            send_at: Some(later),
            ..channel_message("x", None, None)
        }))
        .await,
    );
    assert!(e.contains("not in a channel"), "{e}");
    assert!(!h.fake.fetched("execute"));
}

fn scheduled(
    id: &str,
    chat: &str,
    at: i64,
    text: &str,
) -> teams_proto::scheduled::ScheduledMessage {
    teams_proto::scheduled::ScheduledMessage {
        id: id.into(),
        conversation_id: chat.into(),
        send_at_ms: at,
        html: format!("<p>{text}</p>"),
        client_message_id: "1".into(),
    }
}

#[tokio::test]
async fn list_scheduled_shows_only_the_chat_asked_for_and_a_cancel_needs_approval() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    *h.fake.scheduled.lock().unwrap() = vec![
        scheduled("s2", ALLOWED, 2_000_000_000_000, "second"),
        scheduled("s1", ALLOWED, 1_900_000_000_000, "first"),
        scheduled("s9", NOTES, 1_900_000_000_000, "elsewhere"),
    ];
    let s = h.server();
    let list = s
        .list_scheduled(Parameters(ListScheduled {
            chat_id: ALLOWED.into(),
        }))
        .await
        .unwrap();
    assert!(list.starts_with("s1 | "), "soonest first: {list}");
    assert!(
        list.contains("second") && !list.contains("elsewhere"),
        "{list}"
    );
    let drafted = s
        .draft_cancel_scheduled(Parameters(DraftCancelScheduled {
            chat_id: ALLOWED.into(),
            scheduled_id: "s2".into(),
        }))
        .await
        .unwrap();
    assert!(
        drafted.contains("Cancel the message scheduled"),
        "{drafted}"
    );
    assert!(drafted.contains("second"), "{drafted}");
    assert!(!h.fake.fetched("execute"));
    s.send_draft(Parameters(DraftId {
        draft_id: draft_id_of(&drafted),
    }))
    .await
    .unwrap();
    let sent = h
        .fake
        .calls()
        .into_iter()
        .find(|c| c.starts_with("execute"))
        .unwrap();
    assert!(
        sent.contains("CancelScheduled") && sent.contains("\"s2\""),
        "{sent}"
    );
    let e = s
        .draft_cancel_scheduled(Parameters(DraftCancelScheduled {
            chat_id: ALLOWED.into(),
            scheduled_id: "s9".into(),
        }))
        .await
        .unwrap_err();
    assert!(e.contains("no message with that id"), "{e}");
}
