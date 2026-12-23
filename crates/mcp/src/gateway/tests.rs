use super::*;
use crate::access_log::hash_id;
use crate::policy::{
    Level, Master, REFUSAL_ACCOUNT_PAUSED, REFUSAL_CALENDAR_PEOPLE, REFUSAL_MASTER_PAUSED,
    REFUSAL_MEETING, REFUSAL_NEWER, REFUSAL_UNREADABLE,
};
use crate::testing::*;
use calendar::Rsvp;
use std::sync::atomic::Ordering;

fn chat(id: &str) -> Resource {
    Resource::Chat(id.into())
}

fn decisions(h: &Harness) -> Vec<String> {
    h.log()
        .iter()
        .map(|l| l["decision"].as_str().unwrap().to_string())
        .collect()
}

// --- permits ---

#[test]
fn an_allowed_chat_gets_a_permit_and_one_log_line() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    let p = h.gw.conversation("read_chat", ALLOWED).unwrap();
    assert_eq!(p.chat_id(), Some(ALLOWED));
    assert_eq!(p.need(), Need::Read);
    let log = h.log();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0]["tool"], "read_chat");
    assert_eq!(log[0]["decision"], "allowed");
    assert_eq!(log[0]["generation"], 1);
    assert_eq!(log[0]["count"], 1);
    assert_eq!(log[0]["hashes"][0], hash_id(ALLOWED));
}

#[test]
fn a_blocked_unknown_or_malformed_id_gets_the_one_refusal() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    h.allow(CHANNEL, Level::Read);
    let blocked_thread = thread_of(CHANNEL_BLOCKED, BLOCKED_ROOT);
    for id in [
        BLOCKED,
        "19:nobody@thread.v2",
        "not an id",
        "",
        "   ",
        "48:calllogs",
        CHANNEL_BLOCKED,
        blocked_thread.as_str(),
        "../etc/passwd",
    ] {
        let err = h.gw.conversation("read_chat", id).unwrap_err();
        assert_eq!(err, REFUSAL, "{id:?}");
    }
    assert!(decisions(&h).iter().all(|d| d == "blocked"));
    assert!(!h.fake.fetched("messages"), "nothing was fetched");
}

/// Ids with a thread suffix that is not exactly `;messageid=<digits>` on a channel.
fn bad_thread_ids() -> Vec<String> {
    vec![
        format!("{CHANNEL};messageid=abc"),
        format!("{CHANNEL};messageid="),
        format!("{CHANNEL};messageid=1;messageid=2"),
        format!("{CHANNEL};messageid={ROOT};messageid={ROOT}"),
        format!("{CHANNEL};messageid=12a"),
        format!("{CHANNEL};messageid=-1"),
        format!("{CHANNEL};messageid=1 2"),
        format!("{CHANNEL};messageid=+1"),
        format!("{CHANNEL};messageid={}", "1".repeat(25)),
        format!("{CHANNEL};MESSAGEID={ROOT}"),
        format!("{CHANNEL};foo={ROOT}"),
        format!("{CHANNEL};"),
        // A thread suffix on a chat id: chats have no threads.
        format!("{ALLOWED};messageid={ROOT}"),
        format!("{NOTES};messageid={ROOT}"),
    ]
}

#[test]
fn a_thread_suffix_is_validated_strictly_and_a_bad_one_gets_the_one_refusal() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    h.allow(NOTES, Level::ReadDraft);
    h.allow(CHANNEL, Level::Read);
    for id in bad_thread_ids() {
        assert_eq!(
            h.gw.conversation("read_chat", &id).unwrap_err(),
            REFUSAL,
            "{id:?}"
        );
        let call = h.gw.begin("search_messages").unwrap();
        assert_eq!(
            h.gw.call_conversation(&call, &id).unwrap_err(),
            REFUSAL,
            "search filter {id:?}"
        );
    }
    assert!(decisions(&h).iter().all(|d| d == "blocked"));
    assert!(h.fake.calls().is_empty(), "{:?}", h.fake.calls());
}

#[tokio::test]
async fn an_allowed_channel_and_its_threads_are_read_on_the_channels_permit() {
    let h = harness();
    h.allow(CHANNEL, Level::Read);
    let p = h.gw.conversation("read_chat", CHANNEL).unwrap();
    assert_eq!(p.resource(), &Resource::Channel(CHANNEL.into()));
    assert_eq!(p.conversation_id(), Some(CHANNEL));
    assert_eq!(
        p.chat_id(),
        None,
        "a channel is no chat for the write tools"
    );
    h.gw.messages(&p, None, 5).await.unwrap();
    assert!(h.fake.fetched(&format!("messages {CHANNEL} n=5")));
    // A thread: decided on the channel's key, fetched as the thread.
    let thread = thread_of(CHANNEL, ROOT);
    let t =
        h.gw.conversation("read_chat", &format!(" {thread} "))
            .unwrap();
    assert_eq!(t.resource(), &Resource::Channel(CHANNEL.into()));
    h.gw.messages(&t, None, 7).await.unwrap();
    assert!(h.fake.fetched(&format!("messages {thread} n=7")));
    // Both access lines name the channel by its hash, never the thread and never in clear.
    let log = h.log();
    assert_eq!(decisions(&h), ["allowed", "allowed"]);
    for line in &log {
        assert_eq!(line["count"], 1);
        assert_eq!(line["hashes"][0], hash_id(CHANNEL));
    }
    assert!(!h.log_text().contains("chan@thread"));
    assert!(!h.fake.fetched(CHANNEL_BLOCKED));
}

#[tokio::test]
async fn a_thread_permit_stops_when_its_channel_is_blocked_again() {
    let h = harness();
    h.allow(CHANNEL, Level::Read);
    let t =
        h.gw.conversation("read_chat", &thread_of(CHANNEL, ROOT))
            .unwrap();
    let scope = h.scope.clone();
    h.set(|p| {
        p.scope_entry(&scope)
            .set_conversation(CHANNEL, None)
            .unwrap()
    });
    assert_eq!(h.gw.messages(&t, None, 5).await.err().unwrap(), REFUSAL);
    assert!(!h.fake.fetched("messages"));
}

#[test]
fn a_channel_gets_a_draft_permit_only_at_read_and_draft() {
    let h = harness();
    h.allow(CHANNEL, Level::Read);
    for tool in ["draft_message", "draft_reaction"] {
        for id in [CHANNEL.to_string(), thread_of(CHANNEL, ROOT)] {
            assert_eq!(
                h.gw.conversation(tool, &id).unwrap_err(),
                REFUSAL,
                "{tool} {id}"
            );
        }
    }
    assert!(h.gw.conversation("read_chat", CHANNEL).is_ok());
    assert!(
        h.gw.permit("send_draft", Resource::Channel(CHANNEL.into()))
            .is_err()
    );
    h.allow(CHANNEL, Level::ReadDraft);
    for tool in ["draft_message", "draft_reaction"] {
        let p = h.gw.conversation(tool, CHANNEL).unwrap();
        assert_eq!(p.need(), Need::Draft);
        assert_eq!(p.thread(), None);
        // A thread is decided as its channel and keeps its root for the draft.
        let t = h.gw.conversation(tool, &thread_of(CHANNEL, ROOT)).unwrap();
        assert_eq!(t.resource(), &Resource::Channel(CHANNEL.into()));
        assert_eq!(t.thread(), Some(ROOT));
    }
    let send =
        h.gw.permit("send_draft", Resource::Channel(CHANNEL.into()))
            .unwrap();
    assert_eq!(send.need(), Need::Draft);
    // Another channel stays Blocked.
    assert!(
        h.gw.permit("send_draft", Resource::Channel(CHANNEL_BLOCKED.into()))
            .is_err()
    );
}

#[test]
fn marking_read_takes_a_chat_only() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    h.allow(CHANNEL, Level::ReadDraft);
    assert!(h.gw.chat_conversation("draft_mark_read", ALLOWED).is_ok());
    for id in [
        CHANNEL.to_string(),
        thread_of(CHANNEL, ROOT),
        "48:calllogs".into(),
        "not an id".into(),
    ] {
        assert_eq!(
            h.gw.chat_conversation("draft_mark_read", &id).unwrap_err(),
            REFUSAL,
            "{id}"
        );
    }
    let log = h.log();
    assert_eq!(log.len(), 5);
    assert!(
        log[1..].iter().all(|l| l["decision"] == "blocked"),
        "every refusal is logged"
    );
    assert_eq!(log[1]["hashes"][0], hash_id(CHANNEL));
}

#[test]
fn the_refusal_log_line_holds_only_a_hash() {
    let h = harness();
    let _ = h.gw.conversation("read_chat", BLOCKED);
    let text = h.log_text();
    assert!(!text.contains("blocked@thread"));
    assert!(text.contains(&hash_id(BLOCKED)));
}

#[test]
fn a_read_level_does_not_permit_a_draft_tool() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    assert_eq!(
        h.gw.conversation("draft_message", ALLOWED).unwrap_err(),
        REFUSAL
    );
    h.allow(ALLOWED, Level::ReadDraft);
    let p = h.gw.conversation("draft_message", ALLOWED).unwrap();
    assert_eq!(p.need(), Need::Draft);
}

#[test]
fn a_tool_missing_from_the_table_or_asking_for_the_wrong_kind_is_refused() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    assert_eq!(
        h.gw.permit("no_such_tool", chat(ALLOWED)).unwrap_err(),
        REFUSAL
    );
    // read_chat is a chat tool; the calendar is not a chat.
    assert_eq!(
        h.gw.permit("read_chat", Resource::Calendar).unwrap_err(),
        REFUSAL
    );
    // send_draft takes a chat, channel, meeting or status resource, never the calendar or people.
    assert!(h.gw.permit("send_draft", Resource::Calendar).is_err());
    assert!(h.gw.permit("send_draft", Resource::Directory).is_err());
}

#[test]
fn the_pause_switches_and_a_bad_file_refuse_every_permit_with_their_own_text() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    h.set(|p| p.master = Master::Paused);
    assert_eq!(
        h.gw.conversation("read_chat", ALLOWED).unwrap_err(),
        REFUSAL_MASTER_PAUSED
    );
    assert_eq!(
        h.gw.conversation("read_chat", "garbage id").unwrap_err(),
        REFUSAL_MASTER_PAUSED
    );
    assert_eq!(h.gw.begin("list_chats").unwrap_err(), REFUSAL_MASTER_PAUSED);
    h.set(|p| p.master = Master::Active);
    let scope = h.scope.clone();
    h.set(|p| p.scope_entry(&scope).paused = true);
    assert_eq!(
        h.gw.conversation("read_chat", ALLOWED).unwrap_err(),
        REFUSAL_ACCOUNT_PAUSED
    );
    assert_eq!(h.gw.begin("catch_up").unwrap_err(), REFUSAL_ACCOUNT_PAUSED);
    std::fs::write(h.state_path(), b"{broken").unwrap();
    assert_eq!(
        h.gw.conversation("read_chat", ALLOWED).unwrap_err(),
        REFUSAL_UNREADABLE
    );
    assert_eq!(h.gw.begin("list_chats").unwrap_err(), REFUSAL_UNREADABLE);
    let d = decisions(&h);
    for want in ["master_paused", "account_paused", "settings_unreadable"] {
        assert!(d.iter().any(|x| x == want), "{want} in {d:?}");
    }
    assert!(h.fake.calls().is_empty(), "a refused call fetches nothing");
}

#[test]
fn a_settings_file_from_a_newer_app_refuses_with_its_own_text_and_log_name() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    std::fs::write(
        h.state_path(),
        br#"{"format_version":9,"generation":1,"master":"active"}"#,
    )
    .unwrap();
    assert_eq!(
        h.gw.conversation("read_chat", ALLOWED).unwrap_err(),
        REFUSAL_NEWER
    );
    assert_eq!(h.gw.begin("list_chats").unwrap_err(), REFUSAL_NEWER);
    assert_eq!(decisions(&h), ["settings_newer", "settings_newer"]);
    assert!(h.fake.calls().is_empty(), "a refused call fetches nothing");
    // The log still holds no id: only the hash of the one the caller named, if any.
    assert!(!h.log_text().contains(ALLOWED));
}

#[test]
fn a_log_that_cannot_be_written_refuses_the_call() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    std::fs::create_dir_all(h.dir.path().join("data").join(crate::audit::FILE)).unwrap();
    assert_eq!(
        h.gw.conversation("read_chat", ALLOWED).unwrap_err(),
        REFUSAL_LOG
    );
    assert_eq!(h.gw.begin("list_chats").unwrap().tool, "list_chats");
    // `begin` logs nothing when it succeeds; the call's own line is written by `finish`.
    let call = h.gw.begin("list_chats").unwrap();
    assert_eq!(h.gw.finish(call, &[]).unwrap_err(), REFUSAL_LOG);
}

// --- one conversation: checked before and after the fetch ---

#[tokio::test]
async fn a_permit_that_no_longer_holds_fetches_nothing() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    let permit = h.gw.conversation("read_chat", ALLOWED).unwrap();
    let scope = h.scope.clone();
    h.set(|p| {
        p.scope_entry(&scope)
            .set_conversation(ALLOWED, None)
            .unwrap()
    });
    assert_eq!(
        h.gw.messages(&permit, None, 30).await.err().unwrap(),
        REFUSAL
    );
    assert!(!h.fake.fetched("messages"));
    assert_eq!(
        decisions(&h).last().unwrap(),
        "blocked",
        "the refusal is logged too"
    );
}

#[tokio::test]
async fn content_fetched_while_the_setting_changed_is_dropped() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    let permit = h.gw.conversation("read_chat", ALLOWED).unwrap();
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
    let r = h.gw.messages(&permit, None, 30).await;
    assert_eq!(r.err().unwrap(), REFUSAL);
    assert!(
        h.fake.fetched("messages"),
        "the request did go out; its answer was dropped"
    );
}

#[tokio::test]
async fn a_permit_for_one_chat_cannot_fetch_another() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    let permit = h.gw.conversation("read_chat", ALLOWED).unwrap();
    h.gw.messages(&permit, None, 5).await.unwrap();
    assert!(h.fake.fetched(&format!("messages {ALLOWED}")));
    assert!(!h.fake.fetched(BLOCKED));
    // A calendar permit cannot read a chat, and a chat permit cannot read the directory.
    h.set(|p| p.scope_entry(&scope()).calendar_people = true);
    let cal = h.gw.permit("calendar_agenda", Resource::Calendar).unwrap();
    assert_eq!(h.gw.messages(&cal, None, 5).await.err().unwrap(), REFUSAL);
    assert_eq!(
        h.gw.search_people(&permit, "x").await.err().unwrap(),
        REFUSAL
    );
    assert_eq!(
        h.gw.calendar_view(&permit, 0, 1).await.err().unwrap(),
        REFUSAL
    );
}

// --- sending ---

fn note_action(chat: &str) -> Action {
    Action::Message {
        chat_id: chat.into(),
        html: "<p>hi</p>".into(),
        quote: None,
        subject: None,
        client_message_id: "1".into(),
        files: Vec::new(),
        mentions: Vec::new(),
        importance: teams_proto::delivery::Importance::Standard,
    }
}

#[tokio::test]
async fn a_channel_post_and_a_thread_reply_are_sent_under_the_channels_permit() {
    let h = harness();
    h.allow(CHANNEL, Level::ReadDraft);
    let permit =
        h.gw.permit("send_draft", Resource::Channel(CHANNEL.into()))
            .unwrap();
    let post = Action::Message {
        chat_id: CHANNEL.into(),
        html: "<p>hi</p>".into(),
        quote: None,
        subject: Some("Release".into()),
        client_message_id: "1".into(),
        files: Vec::new(),
        mentions: Vec::new(),
        importance: teams_proto::delivery::Importance::Standard,
    };
    h.gw.execute(&permit, &post).await.unwrap();
    let reply = note_action(&thread_of(CHANNEL, ROOT));
    h.gw.execute(&permit, &reply).await.unwrap();
    let sent: Vec<String> = h
        .fake
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("execute"))
        .collect();
    assert_eq!(
        sent,
        [format!("execute {post:?}"), format!("execute {reply:?}")]
    );
    // Another channel's thread is not what this permit covers.
    let elsewhere = note_action(&thread_of(CHANNEL_BLOCKED, BLOCKED_ROOT));
    assert_eq!(
        h.gw.execute(&permit, &elsewhere).await.unwrap_err(),
        REFUSAL
    );
    // The level dropped to Read: nothing more is sent.
    h.allow(CHANNEL, Level::Read);
    assert_eq!(h.gw.execute(&permit, &post).await.unwrap_err(), REFUSAL);
    assert_eq!(
        h.fake
            .calls()
            .iter()
            .filter(|c| c.starts_with("execute"))
            .count(),
        2
    );
}

#[tokio::test]
async fn a_draft_permit_sends_only_what_it_covers() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    h.allow(BLOCKED, Level::Read);
    let permit = h.gw.permit("send_draft", chat(ALLOWED)).unwrap();
    // The action touches another chat than the permit covers.
    assert_eq!(
        h.gw.execute(&permit, &note_action(BLOCKED))
            .await
            .unwrap_err(),
        REFUSAL
    );
    assert!(!h.fake.fetched("execute"));
    h.gw.execute(&permit, &note_action(ALLOWED)).await.unwrap();
    assert!(h.fake.fetched("execute"));
    // A chat at Read cannot even get a send permit.
    assert_eq!(
        h.gw.permit("send_draft", chat(BLOCKED)).unwrap_err(),
        REFUSAL
    );
}

#[tokio::test]
async fn a_send_is_refused_when_the_level_dropped_after_the_permit() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    let permit = h.gw.permit("send_draft", chat(ALLOWED)).unwrap();
    h.allow(ALLOWED, Level::Read);
    assert_eq!(
        h.gw.execute(&permit, &note_action(ALLOWED))
            .await
            .unwrap_err(),
        REFUSAL
    );
    assert!(!h.fake.fetched("execute"), "nothing was sent");
}

// --- meetings ---

fn meeting(thread: &str) -> Resource {
    Resource::Meeting(thread.into())
}

fn calendar_switch(h: &Harness, on: bool) {
    h.set(|p| p.scope_entry(&scope()).calendar_people = on);
}

#[test]
fn a_meeting_permit_needs_the_calendar_switch_and_the_chats_level() {
    let h = harness();
    h.allow(MEETING_ALLOWED, Level::Read);
    // The chat's level alone is not enough while the calendar switch is off.
    assert_eq!(
        h.gw.permit("meeting_detail", meeting(MEETING_ALLOWED))
            .unwrap_err(),
        REFUSAL_MEETING
    );
    calendar_switch(&h, true);
    let p =
        h.gw.permit("meeting_detail", meeting(MEETING_ALLOWED))
            .unwrap();
    assert_eq!(p.resource(), &meeting(MEETING_ALLOWED));
    assert_eq!(p.need(), Need::Read);
    // Read does not let the AI answer for the user; ReadDraft does.
    assert_eq!(
        h.gw.permit("draft_meeting_response", meeting(MEETING_ALLOWED))
            .unwrap_err(),
        REFUSAL_MEETING
    );
    h.allow(MEETING_ALLOWED, Level::ReadDraft);
    assert!(
        h.gw.permit("draft_meeting_response", meeting(MEETING_ALLOWED))
            .is_ok()
    );
    // A meeting whose chat has no entry stays blocked.
    assert_eq!(
        h.gw.permit("meeting_detail", meeting(MEETING_BLOCKED))
            .unwrap_err(),
        REFUSAL_MEETING
    );
    // The wrong kind of resource for a tool is never a grant.
    assert_eq!(
        h.gw.permit("meeting_detail", Resource::Calendar)
            .unwrap_err(),
        REFUSAL
    );
    assert_eq!(
        h.gw.permit("calendar_agenda", meeting(MEETING_ALLOWED))
            .unwrap_err(),
        REFUSAL
    );
}

#[tokio::test]
async fn a_meeting_is_checked_against_the_calendar_switch_before_anything_is_fetched() {
    let h = harness();
    h.allow(MEETING_ALLOWED, Level::ReadDraft);
    for tool in ["meeting_detail", "draft_meeting_response"] {
        assert_eq!(
            h.gw.meeting(tool, EV_ALLOWED).await.unwrap_err(),
            REFUSAL_CALENDAR_PEOPLE,
            "{tool}"
        );
    }
    assert!(h.fake.calls().is_empty(), "{:?}", h.fake.calls());
    assert_eq!(decisions(&h), ["blocked", "blocked"]);
}

#[tokio::test]
async fn an_allowed_meeting_returns_its_event_and_logs_the_calendar_check_then_the_meeting() {
    let h = harness();
    h.allow(MEETING_ALLOWED, Level::Read);
    calendar_switch(&h, true);
    let (permit, detail) = h.gw.meeting("meeting_detail", EV_ALLOWED).await.unwrap();
    assert_eq!(permit.resource(), &meeting(MEETING_ALLOWED));
    assert_eq!(permit.need(), Need::Read);
    assert_eq!(detail.event.subject, ALLOWED_AGENDA);
    assert_eq!(h.fake.calls(), [format!("event_detail {EV_ALLOWED}")]);
    let log = h.log();
    assert_eq!(decisions(&h), ["allowed", "allowed"]);
    assert_eq!(
        log[0]["count"], 0,
        "the calendar check names no conversation"
    );
    assert_eq!(log[1]["hashes"][0], hash_id(MEETING_ALLOWED));
    assert!(!h.log_text().contains("meeting_allowed"), "hashes only");
}

#[tokio::test]
async fn a_blocked_meeting_and_one_with_no_chat_get_the_same_refusal_and_return_nothing() {
    let h = harness();
    calendar_switch(&h, true);
    h.allow(MEETING_ALLOWED, Level::ReadDraft);
    for id in [EV_BLOCKED, EV_MEETCODE, EV_PLAIN] {
        for tool in ["meeting_detail", "draft_meeting_response"] {
            assert_eq!(
                h.gw.meeting(tool, id).await.unwrap_err(),
                REFUSAL_MEETING,
                "{tool} {id}"
            );
        }
    }
    // Every call logged the calendar check, then the refused meeting.
    assert_eq!(decisions(&h).len(), 12);
    for pair in decisions(&h).chunks(2) {
        assert_eq!(pair, ["allowed", "blocked"]);
    }
    let log = h.log_text();
    for secret in MEETING_SECRETS {
        assert!(!log.contains(secret), "{secret:?} in the access log");
    }
    // An event Teams does not know is Teams' fixed text, naming nothing.
    assert_eq!(
        h.gw.meeting("meeting_detail", "E1").await.unwrap_err(),
        ServiceError::NotFound.text()
    );
}

#[tokio::test]
async fn a_meeting_answer_is_sent_only_with_a_draft_permit_for_its_own_meeting() {
    let h = harness();
    h.allow(MEETING_ALLOWED, Level::ReadDraft);
    calendar_switch(&h, true);
    let answer = |chat: &str| Action::MeetingResponse {
        event_id: EV_ALLOWED.into(),
        meeting_chat: chat.into(),
        rsvp: Rsvp::Accept,
        comment: String::new(),
    };
    let permit = h.gw.permit("send_draft", meeting(MEETING_ALLOWED)).unwrap();
    // An answer that names another meeting than the permit covers.
    assert_eq!(
        h.gw.execute(&permit, &answer(MEETING_BLOCKED))
            .await
            .unwrap_err(),
        REFUSAL
    );
    assert!(!h.fake.fetched("execute"));
    h.gw.execute(&permit, &answer(MEETING_ALLOWED))
        .await
        .unwrap();
    assert!(h.fake.fetched("execute"));
    // The calendar switch turned off after the permit: refused at send time.
    calendar_switch(&h, false);
    assert_eq!(
        h.gw.execute(&permit, &answer(MEETING_ALLOWED))
            .await
            .unwrap_err(),
        REFUSAL_MEETING
    );
    // A chat draft permit never covers a meeting answer.
    calendar_switch(&h, true);
    h.allow(ALLOWED, Level::ReadDraft);
    let chat_permit = h.gw.permit("send_draft", chat(ALLOWED)).unwrap();
    assert_eq!(
        h.gw.execute(&chat_permit, &answer(MEETING_ALLOWED))
            .await
            .unwrap_err(),
        REFUSAL
    );
}

// --- many conversations ---

#[tokio::test]
async fn a_list_holds_only_allowed_chats_and_channels() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    let call = h.gw.begin("list_chats").unwrap();
    let ids = |got: Vec<Conversation>| got.into_iter().map(|c| c.id).collect::<Vec<_>>();
    assert_eq!(ids(h.gw.chats(&call, 0).await.unwrap()), [ALLOWED]);
    h.allow(CHANNEL, Level::Read);
    let call = h.gw.begin("list_chats").unwrap();
    assert_eq!(ids(h.gw.chats(&call, 0).await.unwrap()), [ALLOWED, CHANNEL]);
}

#[tokio::test]
async fn the_footer_counts_the_chats_and_channels_not_shared_and_nothing_else() {
    let h = harness();
    let call = h.gw.begin("list_chats").unwrap();
    // Nothing allowed: the three chats and two channels of the fake account.
    h.gw.chats(&call, 0).await.unwrap();
    assert_eq!(h.gw.footer(&call).await.unwrap(), footer(5, false));
    h.allow(ALLOWED, Level::Read);
    assert_eq!(h.gw.footer(&call).await.unwrap(), footer(4, false));
    h.allow(CHANNEL, Level::Read);
    assert_eq!(h.gw.footer(&call).await.unwrap(), footer(3, false));
    h.allow(BLOCKED, Level::Read);
    h.allow(NOTES, Level::ReadDraft);
    assert_eq!(h.gw.footer(&call).await.unwrap(), footer(1, false));
    h.allow(CHANNEL_BLOCKED, Level::Read);
    assert_eq!(h.gw.footer(&call).await.unwrap(), footer(0, false));
}

#[tokio::test]
async fn the_footer_comes_from_a_cached_list_that_is_read_again_only_when_old() {
    let h = harness();
    let call = h.gw.begin("catch_up").unwrap();
    h.gw.footer(&call).await.unwrap();
    h.gw.footer(&call).await.unwrap();
    let lists = h
        .fake
        .calls()
        .iter()
        .filter(|c| c.starts_with("conversations"))
        .count();
    assert_eq!(lists, 1, "the second footer reused the list");
}

#[tokio::test]
async fn a_failed_list_read_is_an_error_when_there_is_no_cached_list() {
    struct Down;
    #[async_trait]
    impl Backend for Down {
        async fn conversations(&self, _: i64, _: u32) -> BResult<Vec<Conversation>> {
            Err(ServiceError::Unavailable)
        }
        async fn messages(&self, _: &str, _: Option<i64>, _: u32) -> BResult<HistoryPage> {
            Err(ServiceError::Unavailable)
        }
        async fn mentions(&self, _: u32) -> BResult<Vec<ActivityItem>> {
            Err(ServiceError::Unavailable)
        }
        async fn search_messages(
            &self,
            _: &str,
            _: &str,
            _: &SearchFilters,
            _: u32,
            _: u32,
        ) -> BResult<MessagePage> {
            Err(ServiceError::Unavailable)
        }
        async fn thread_members(&self, _: &str) -> BResult<(Vec<String>, Option<String>)> {
            Err(ServiceError::Unavailable)
        }
        async fn channel_names(&self, _: &str) -> BResult<Option<(String, String)>> {
            Err(ServiceError::Unavailable)
        }
        async fn search_people(&self, _: &str, _: &str) -> BResult<Vec<Person>> {
            Err(ServiceError::Unavailable)
        }
        async fn presence(&self, _: &[String]) -> BResult<Vec<Presence>> {
            Err(ServiceError::Unavailable)
        }
        async fn display_names(&self, _: &[String]) -> BResult<Vec<(String, String)>> {
            Err(ServiceError::Unavailable)
        }
        async fn calendar_view(&self, _: i64, _: i64) -> BResult<Vec<Event>> {
            Err(ServiceError::Unavailable)
        }
        async fn event_detail(&self, _: &str) -> BResult<EventDetail> {
            Err(ServiceError::Unavailable)
        }
        async fn find_times(&self, _: &FindTimes) -> BResult<FoundTimes> {
            Err(ServiceError::Unavailable)
        }
        async fn execute(&self, _: &Action, _: &str) -> BResult<()> {
            Err(ServiceError::Unavailable)
        }
        async fn scheduled(&self) -> BResult<Vec<teams_proto::scheduled::ScheduledMessage>> {
            Err(ServiceError::Unavailable)
        }
        async fn ams_image(&self, _: &str, _: usize) -> BResult<Vec<u8>> {
            Err(ServiceError::Unavailable)
        }
        async fn voice_transcript(&self, _: &str) -> BResult<Option<Stored>> {
            Err(ServiceError::Unavailable)
        }
        async fn voice_teams_transcript(&self, _: &str) -> BResult<Option<Vec<Cue>>> {
            Err(ServiceError::Unavailable)
        }
        async fn transcribe_voice(&self, _: &str, _: &str) -> BResult<Transcription> {
            Err(ServiceError::Unavailable)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let gw = Gateway::new(
        Arc::new(Down),
        PolicyReader::new(file_path(dir.path())),
        scope(),
        Audit::new(dir.path(), "work", "1"),
        "8:orgid:oid-1".into(),
        String::new(),
    );
    let call = gw.begin("list_chats").unwrap();
    assert_eq!(
        gw.footer(&call).await.err().unwrap(),
        ServiceError::Unavailable.text()
    );
}

#[tokio::test]
async fn a_mention_of_a_blocked_chat_or_channel_or_an_unknown_id_is_dropped_whole() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    let call = h.gw.begin("catch_up").unwrap();
    let got = h.gw.mentions(&call, 30).await.unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].actor_name, "Alex Allowed");
    assert!(
        got[0].source_thread_id.starts_with(ALLOWED),
        "a thread maps to its chat"
    );
    // An allowed channel's thread mention is kept; the blocked channel's is dropped whole.
    h.allow(CHANNEL, Level::Read);
    let call = h.gw.begin("catch_up").unwrap();
    let got = h.gw.mentions(&call, 30).await.unwrap();
    let actors: Vec<_> = got.iter().map(|m| m.actor_name.as_str()).collect();
    assert_eq!(actors, ["Alex Allowed", "Chan Nel"]);
    assert_eq!(got[1].source_thread_id, thread_of(CHANNEL, ROOT));
}

#[tokio::test]
async fn search_with_nothing_allowed_asks_teams_nothing() {
    let h = harness();
    let call = h.gw.begin("search_messages").unwrap();
    let req = SearchRequest {
        query: "x",
        in_chat: None,
        from_mri: None,
        limit: 10,
    };
    assert!(h.gw.search(&call, req).await.unwrap().is_empty());
    assert!(h.fake.calls().is_empty());
}

#[tokio::test]
async fn search_in_a_few_allowed_chats_searches_each_one_and_keeps_only_their_hits() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    let call = h.gw.begin("search_messages").unwrap();
    let req = SearchRequest {
        query: "lunch",
        in_chat: None,
        from_mri: Some("8:orgid:other"),
        limit: 10,
    };
    let hits = h.gw.search(&call, req).await.unwrap();
    let calls = h.fake.calls();
    assert_eq!(calls.len(), 1);
    assert!(
        calls[0].contains(&format!("in=Some({ALLOWED:?})")),
        "{calls:?}"
    );
    assert!(calls[0].contains("from=Some(\"8:orgid:other\")"));
    assert_eq!(
        hits.len(),
        1,
        "the blocked chat's and the channel's hits are dropped"
    );
    assert_eq!(hits[0].conversation_id, ALLOWED);
    assert!(
        !h.fake.fetched(BLOCKED),
        "the blocked chat was never searched by itself"
    );
}

#[tokio::test]
async fn search_over_many_allowed_chats_reads_at_most_three_global_pages() {
    let h = harness();
    for n in 0..11 {
        h.allow(&format!("19:many{n}@thread.v2"), Level::Read);
    }
    h.fake
        .search_more
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let call = h.gw.begin("search_messages").unwrap();
    let req = SearchRequest {
        query: "x",
        in_chat: None,
        from_mri: None,
        limit: 10,
    };
    let hits = h.gw.search(&call, req).await.unwrap();
    assert!(
        hits.is_empty(),
        "the fake only has hits in chats that are not allowed"
    );
    let searches = h
        .fake
        .calls()
        .iter()
        .filter(|c| c.starts_with("search"))
        .count();
    assert_eq!(searches, 3);
}

#[tokio::test]
async fn search_in_a_few_allowed_channels_keeps_their_posts_and_replies_only() {
    let h = harness();
    h.allow(CHANNEL, Level::Read);
    let call = h.gw.begin("search_messages").unwrap();
    let req = SearchRequest {
        query: "x",
        in_chat: None,
        from_mri: None,
        limit: 10,
    };
    let hits = h.gw.search(&call, req).await.unwrap();
    let calls = h.fake.calls();
    assert_eq!(calls.len(), 1);
    assert!(
        calls[0].contains(&format!("in=Some({CHANNEL:?})")),
        "{calls:?}"
    );
    let got: Vec<_> = hits
        .iter()
        .map(|h| (h.conversation_id.as_str(), h.root_id.as_str()))
        .collect();
    assert_eq!(got, [(CHANNEL, ""), (CHANNEL, ROOT)], "a post and a reply");
    assert!(!h.fake.fetched(CHANNEL_BLOCKED));
}

#[tokio::test]
async fn global_search_keeps_allowed_channels_and_drops_blocked_ones() {
    let h = harness();
    for n in 0..11 {
        h.allow(&format!("19:many{n}@thread.v2"), Level::Read);
    }
    h.allow(CHANNEL, Level::Read);
    let call = h.gw.begin("search_messages").unwrap();
    let req = SearchRequest {
        query: "x",
        in_chat: None,
        from_mri: None,
        limit: 10,
    };
    let hits = h.gw.search(&call, req).await.unwrap();
    assert!(
        h.fake.calls().iter().all(|c| c.contains("in=None")),
        "{:?}",
        h.fake.calls()
    );
    assert_eq!(hits.len(), 2);
    assert!(
        hits.iter().all(|h| h.conversation_id == CHANNEL),
        "{hits:?}"
    );
}

#[tokio::test]
async fn search_in_one_channel_or_thread_searches_the_channel() {
    let h = harness();
    h.allow(CHANNEL, Level::Read);
    let call = h.gw.begin("search_messages").unwrap();
    assert_eq!(
        h.gw.call_conversation(&call, CHANNEL_BLOCKED).unwrap_err(),
        REFUSAL
    );
    assert!(h.fake.calls().is_empty(), "refused before any network call");
    for id in [CHANNEL.to_string(), thread_of(CHANNEL, ROOT)] {
        let p = h.gw.call_conversation(&call, &id).unwrap();
        let req = SearchRequest {
            query: "x",
            in_chat: Some(&p),
            from_mri: None,
            limit: 10,
        };
        let hits = h.gw.search(&call, req).await.unwrap();
        assert_eq!(hits.len(), 2, "{id}");
        assert!(hits.iter().all(|h| h.conversation_id == CHANNEL));
    }
    let calls = h.fake.calls();
    assert_eq!(calls.len(), 2);
    assert!(
        calls
            .iter()
            .all(|c| c.contains(&format!("in=Some({CHANNEL:?})"))),
        "the thread searches its channel: {calls:?}"
    );
}

#[tokio::test]
async fn search_in_one_chat_needs_its_permit_and_stays_in_it() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    let call = h.gw.begin("search_messages").unwrap();
    assert_eq!(h.gw.call_conversation(&call, BLOCKED).unwrap_err(), REFUSAL);
    assert!(h.fake.calls().is_empty(), "refused before any network call");
    let p = h.gw.call_conversation(&call, ALLOWED).unwrap();
    let req = SearchRequest {
        query: "x",
        in_chat: Some(&p),
        from_mri: None,
        limit: 10,
    };
    let hits = h.gw.search(&call, req).await.unwrap();
    assert!(hits.iter().all(|h| h.conversation_id == ALLOWED));
}

// --- fixed error texts ---

#[test]
fn a_service_error_becomes_one_of_a_few_fixed_texts() {
    use teams_proto::Error as E;
    let status = |s: u16| E::Status {
        context: "chat",
        status: s,
        body: "SECRET BODY 19:blocked@thread.v2".into(),
        retry_after: None,
    };
    assert_eq!(service_error(&status(429)), ServiceError::Throttled);
    assert_eq!(service_error(&status(401)), ServiceError::SignedOut);
    assert_eq!(service_error(&status(403)), ServiceError::NotAllowed);
    assert_eq!(service_error(&status(404)), ServiceError::NotFound);
    assert_eq!(service_error(&status(500)), ServiceError::Unavailable);
    assert_eq!(service_error(&E::NotSignedIn), ServiceError::SignedOut);
    assert_eq!(
        service_error(&E::NotMember { context: "x" }),
        ServiceError::NotAllowed
    );
    assert_eq!(
        service_error(&E::Protocol("19:blocked@thread.v2".into())),
        ServiceError::Unavailable
    );
    // A download over its cap (the text `Client::bytes` gives) is its own fixed text.
    assert_eq!(
        service_error(&E::Protocol(format!(
            "{} 10485760 bytes",
            teams_proto::client::DOWNLOAD_TOO_LARGE
        ))),
        ServiceError::TooLarge
    );
    for e in [
        ServiceError::SignedOut,
        ServiceError::Throttled,
        ServiceError::NotAllowed,
        ServiceError::NotFound,
        ServiceError::Unavailable,
        ServiceError::TooLarge,
    ] {
        let t = e.text();
        assert!(!t.contains("SECRET") && !t.contains("19:"), "{t}");
    }
}

#[test]
fn the_service_error_texts_are_pinned() {
    assert_eq!(
        ServiceError::SignedOut.text(),
        "Teams did not accept the saved sign-in. Ask the user to sign in again in IronTeams."
    );
    assert_eq!(
        ServiceError::Throttled.text(),
        "Teams is limiting requests. Wait a moment and try again."
    );
    assert_eq!(
        ServiceError::NotAllowed.text(),
        "Teams did not allow this request."
    );
    assert_eq!(
        ServiceError::NotFound.text(),
        "Teams does not have that item."
    );
    assert_eq!(
        ServiceError::Unavailable.text(),
        "Teams could not be reached or gave an unexpected answer. Try again later."
    );
    assert_eq!(
        REFUSAL_LOG,
        "The access log could not be written, so this call was not run. Ask the user to check the IronTeams data folder."
    );
    assert_eq!(ServiceError::TooLarge.text(), ATTACHMENT_TOO_LARGE);
}

#[test]
fn the_attachment_texts_are_pinned_and_name_nothing() {
    assert_eq!(
        ATTACHMENT_TOO_LARGE,
        "The attachment is too large for IronTeams to give to AI."
    );
    assert_eq!(ATTACHMENT_UNREADABLE, "The attachment could not be opened.");
    assert_eq!(
        ATTACHMENT_GONE,
        "Teams no longer has this attachment, or this account cannot open it (it may have been deleted, moved or unshared)."
    );
    assert_eq!(
        ATTACHMENT_OUTSIDE,
        "This attachment is on a site outside Teams and Microsoft 365, so IronTeams does not download it."
    );
    assert_eq!(AttachmentFailure::TooLarge.text(), ATTACHMENT_TOO_LARGE);
    assert_eq!(AttachmentFailure::Unreadable.text(), ATTACHMENT_UNREADABLE);
}

#[test]
fn the_video_texts_are_pinned_and_a_sound_key_names_nothing() {
    assert_eq!(
        VIDEO_TOO_LARGE,
        "This video is larger than 100 MB, the most IronTeams downloads for AI. The user can open it in Teams."
    );
    assert_eq!(
        ATTACHMENT_TOO_SLOW,
        "Opening this file took too long, so IronTeams stopped."
    );
    assert_eq!(
        SOUND_TOO_LONG,
        "The video is too long to transcribe (over 40 minutes)."
    );
    assert_eq!(
        sound_not_ready(transcribe::NotReady::Whisper),
        "Speech to text is not set up in IronTeams, so this video's sound cannot be transcribed. Ask the user to set up Whisper (Download in Settings › Speech to text) in IronTeams."
    );
    let url = "https://contoso.sharepoint.com/sites/x/clip.mp4";
    let key = sound_key(url);
    assert_eq!(key.len(), "video-".len() + 32);
    assert!(
        key.starts_with("video-") && !key.contains("contoso"),
        "{key}"
    );
    assert_eq!(key, sound_key(url));
    assert_ne!(
        key,
        sound_key("https://contoso.sharepoint.com/sites/x/other.mp4")
    );
}

// --- attachments ---

/// `id` allowed at `Read` with its attachments switch on, and the fake's message with attachments.
fn share_with_attachments(h: &Harness, id: &str) {
    h.allow(id, Level::Read);
    let scope = h.scope.clone();
    h.set(|p| assert!(p.scope_entry(&scope).set_attachments(id, true).unwrap()));
    h.fake.attachments.store(true, Ordering::SeqCst);
}

#[test]
fn the_attachments_permit_is_for_a_chat_a_channel_or_a_thread_of_one() {
    let h = harness();
    share_with_attachments(&h, ALLOWED);
    share_with_attachments(&h, CHANNEL);
    let p =
        h.gw.attachments_conversation("read_attachment", ALLOWED)
            .unwrap();
    assert_eq!(p.need(), Need::Attachments);
    assert_eq!(p.chat_id(), Some(ALLOWED));
    assert!(h.gw.attachments_shared(&chat(ALLOWED)));
    let thread = thread_of(CHANNEL, ROOT);
    for id in [CHANNEL, thread.as_str()] {
        let p =
            h.gw.attachments_conversation("read_attachment", id)
                .unwrap();
        assert_eq!(p.need(), Need::Attachments, "{id}");
        assert_eq!(p.resource(), &Resource::Channel(CHANNEL.into()), "{id}");
        assert_eq!(p.conversation_id(), Some(CHANNEL), "{id}");
    }
    assert!(h.gw.attachments_shared(&Resource::Channel(CHANNEL.into())));
    // Every decision is logged by the channel's hash, a thread as its channel.
    let log = h.log();
    assert_eq!(log.len(), 3);
    for l in &log[1..] {
        assert_eq!(l["decision"], "allowed");
        assert_eq!(l["hashes"][0], hash_id(CHANNEL));
    }
    assert!(h.fake.calls().is_empty());
}

#[test]
fn a_channel_and_its_threads_are_refused_while_the_attachments_switch_is_off() {
    let h = harness();
    h.allow(CHANNEL, Level::Read);
    let thread = thread_of(CHANNEL, ROOT);
    for id in [CHANNEL, thread.as_str()] {
        assert_eq!(
            h.gw.attachments_conversation("read_attachment", id)
                .unwrap_err(),
            REFUSAL,
            "{id}"
        );
    }
    assert!(!h.gw.attachments_shared(&Resource::Channel(CHANNEL.into())));
    // A blocked channel never opens, switch or not (the switch needs a level).
    let scope = h.scope.clone();
    h.set(|p| {
        assert!(
            !p.scope_entry(&scope)
                .set_attachments(CHANNEL_BLOCKED, true)
                .unwrap()
        )
    });
    for id in [
        CHANNEL_BLOCKED.to_string(),
        thread_of(CHANNEL_BLOCKED, BLOCKED_ROOT),
    ] {
        assert_eq!(
            h.gw.attachments_conversation("read_attachment", &id)
                .unwrap_err(),
            REFUSAL,
            "{id}"
        );
    }
    for l in h.log() {
        assert_eq!(l["decision"], "blocked");
    }
    assert!(h.fake.calls().is_empty());
}

#[test]
fn a_thread_suffix_on_a_chat_or_a_bad_one_on_a_channel_is_refused_for_attachments() {
    let h = harness();
    share_with_attachments(&h, ALLOWED);
    share_with_attachments(&h, CHANNEL);
    for id in [
        format!("{ALLOWED};messageid={ROOT}"),
        format!("{CHANNEL};messageid=abc"),
        "not an id".to_string(),
    ] {
        assert_eq!(
            h.gw.attachments_conversation("read_attachment", &id)
                .unwrap_err(),
            REFUSAL,
            "{id}"
        );
    }
    assert!(h.fake.calls().is_empty());
}

#[tokio::test]
async fn a_channel_image_and_voice_message_open_when_the_switch_is_on() {
    let h = harness();
    share_with_attachments(&h, CHANNEL);
    let p =
        h.gw.attachments_conversation("read_attachment", CHANNEL)
            .unwrap();
    let opened =
        h.gw.image(&p, ATTACHMENT_MESSAGE, 1, |b| Ok(b.len()))
            .await
            .unwrap();
    assert_eq!(opened.name.as_deref(), Some(IMAGE_NAME));
    assert_eq!(opened.sender_name, "Sam Example");
    assert!(h.fake.fetched(&format!("messages {CHANNEL} n=")));
    assert!(h.fake.fetched(IMG_OK));
    let voice = h.gw.voice(&p, ATTACHMENT_MESSAGE, 1).await.unwrap();
    assert_eq!(
        voice.content,
        VoiceText::Whisper(stored(VOICE_WHISPER, Status::Done))
    );
    // The attachment lines name the channel, never its text.
    let lines: Vec<_> = h
        .log()
        .into_iter()
        .filter(|l| l.get("attachment").is_some())
        .collect();
    assert_eq!(lines.len(), 2);
    for l in &lines {
        assert_eq!(l["outcome"], "returned");
        assert_eq!(l["chat"], hash_id(CHANNEL));
    }
}

#[tokio::test]
async fn a_thread_reply_image_is_found_in_the_thread_that_was_named() {
    let h = harness();
    share_with_attachments(&h, CHANNEL);
    let thread = thread_of(CHANNEL, ROOT);
    let p =
        h.gw.attachments_conversation("read_attachment", &thread)
            .unwrap();
    let opened =
        h.gw.image(&p, ATTACHMENT_MESSAGE, 1, |b| Ok(b.len()))
            .await
            .unwrap();
    assert_eq!(opened.name.as_deref(), Some(IMAGE_NAME));
    // The thread is fetched, not the bare channel.
    assert!(
        h.fake.fetched(&format!("messages {thread} n=")),
        "{:?}",
        h.fake.calls()
    );
    assert!(
        !h.fake.fetched(&format!("messages {CHANNEL} n=")),
        "{:?}",
        h.fake.calls()
    );
    let voice = h.gw.voice(&p, ATTACHMENT_MESSAGE, 3).await.unwrap();
    assert!(matches!(voice.content, VoiceText::Teams(_)));
}

#[tokio::test]
async fn a_channel_switch_turned_off_during_the_message_fetch_returns_nothing() {
    let h = harness();
    share_with_attachments(&h, CHANNEL);
    let p =
        h.gw.attachments_conversation("read_attachment", CHANNEL)
            .unwrap();
    let (scope, w) = (h.scope.clone(), h.writer.clone());
    *h.fake.during_messages.lock().unwrap() = Some(Box::new(move || {
        w.update(|p| {
            p.scope_entry(&scope)
                .set_attachments(CHANNEL, false)
                .unwrap();
        })
        .unwrap();
    }));
    assert_eq!(
        h.gw.image(&p, ATTACHMENT_MESSAGE, 1, |b| Ok(b.len()))
            .await
            .unwrap_err(),
        REFUSAL
    );
    assert!(!h.fake.fetched("ams_image"), "{:?}", h.fake.calls());
}

#[tokio::test]
async fn a_read_permit_does_not_open_attachments() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    h.fake.attachments.store(true, Ordering::SeqCst);
    let p = h.gw.conversation("read_chat", ALLOWED).unwrap();
    assert!(!h.gw.attachments_shared(p.resource()));
    let out =
        h.gw.file(
            &p,
            ATTACHMENT_MESSAGE,
            1,
            |_| Ok(FileWay::Bytes),
            false,
            |_, b| {
                Ok(Prepared {
                    content: b.len(),
                    sound: None,
                })
            },
        )
        .await;
    assert_eq!(out.unwrap_err(), REFUSAL);
    assert!(h.fake.calls().is_empty(), "{:?}", h.fake.calls());
}

#[tokio::test]
async fn image_takes_an_attachments_permit_only() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    h.fake.attachments.store(true, Ordering::SeqCst);
    let p = h.gw.conversation("read_chat", ALLOWED).unwrap();
    let out = h.gw.image(&p, ATTACHMENT_MESSAGE, 1, |b| Ok(b.len())).await;
    assert_eq!(out.unwrap_err(), REFUSAL);
    assert!(h.fake.calls().is_empty(), "{:?}", h.fake.calls());
}

#[test]
fn a_message_id_is_digits_only() {
    assert_eq!(message_time("1700000000000"), Some(1_700_000_000_000));
    for bad in [
        "",
        "abc",
        "12a",
        "-5",
        " 12",
        "123456789012345678901",
        "1;2",
    ] {
        assert_eq!(message_time(bad), None, "{bad:?}");
    }
}

#[test]
fn the_start_up_message_counts_enabled_conversations() {
    let h = harness();
    assert_eq!(h.gw.enabled_count(), Some(0));
    h.allow(ALLOWED, Level::Read);
    h.allow(NOTES, Level::Read);
    assert_eq!(h.gw.enabled_count(), Some(2));
    std::fs::write(h.state_path(), b"{broken").unwrap();
    assert_eq!(h.gw.enabled_count(), None);
}

// --- the notice for an account that had a legacy allow-list entry ---

#[test]
fn the_nothing_enabled_text_is_pinned() {
    assert_eq!(
        NOTHING_ENABLED,
        "AI access is active, but no conversation is enabled."
    );
}

#[test]
fn only_an_account_with_a_legacy_entry_gets_the_note_and_only_while_nothing_is_enabled() {
    let plain = harness();
    assert_eq!(plain.gw.nothing_enabled_note(), None, "no legacy entry");

    let h = harness_with_legacy_notice();
    assert_eq!(
        h.gw.nothing_enabled_note(),
        Some(NOTHING_ENABLED),
        "no state file yet"
    );
    h.allow(ALLOWED, Level::Read);
    assert_eq!(h.gw.nothing_enabled_note(), None);
    let scope = h.scope.clone();
    h.set(|p| {
        p.scope_entry(&scope)
            .set_conversation(ALLOWED, None)
            .unwrap();
    });
    assert_eq!(
        h.gw.nothing_enabled_note(),
        Some(NOTHING_ENABLED),
        "a scope with an empty list"
    );
    // The notice speaks of the account's own scope: another user's scope under the same key is
    // not it.
    let other = ScopeId::new("work", "tenant-1", "someone-else");
    h.set(|p| {
        p.scope_entry(&other)
            .set_conversation(ALLOWED, Some(Level::Read))
            .unwrap();
    });
    assert_eq!(h.gw.nothing_enabled_note(), Some(NOTHING_ENABLED));
}

#[test]
fn unreadable_settings_give_no_note_because_the_call_is_refused_anyway() {
    let h = harness_with_legacy_notice();
    // No policy was written yet, so the config directory does not exist.
    std::fs::create_dir_all(h.state_path().parent().unwrap()).unwrap();
    std::fs::write(h.state_path(), b"{broken").unwrap();
    assert_eq!(h.gw.nothing_enabled_note(), None);
}

// --- voice messages (docs/designs/speech-to-text.md, section 10) ---

/// An attachments permit for the allowed chat, with the fake's message with attachments.
fn voice_permit(h: &Harness) -> Permit {
    h.allow(ALLOWED, Level::Read);
    let scope = h.scope.clone();
    h.set(|p| {
        assert!(
            p.scope_entry(&scope)
                .set_attachments(ALLOWED, true)
                .unwrap()
        );
    });
    h.fake.attachments.store(true, Ordering::SeqCst);
    h.gw.attachments_conversation("read_attachment", ALLOWED)
        .unwrap()
}

fn voice_outcomes(h: &Harness) -> Vec<String> {
    h.log()
        .iter()
        .filter(|l| l["attachment"] == "voice")
        .map(|l| l["outcome"].as_str().unwrap().to_string())
        .collect()
}

fn transcript_reads(h: &Harness) -> Vec<String> {
    h.fake
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("voice_"))
        .collect()
}

#[tokio::test]
async fn a_voice_message_with_whispers_transcript_returns_it_and_never_asks_teams() {
    let h = harness();
    let p = voice_permit(&h);
    let opened = h.gw.voice(&p, ATTACHMENT_MESSAGE, 1).await.unwrap();
    assert_eq!(
        opened.content,
        VoiceText::Whisper(stored(VOICE_WHISPER, Status::Done))
    );
    assert_eq!(opened.sender_name, "Sam Example");
    assert_eq!(opened.sent_ms, 6_000);
    assert_eq!(
        transcript_reads(&h),
        vec![format!("voice_transcript {VOICE_WHISPER}")],
        "Whisper's text wins: Teams is not asked"
    );
    assert_eq!(voice_outcomes(&h), ["returned"]);
}

#[tokio::test]
async fn a_voice_message_with_no_speech_says_so() {
    let h = harness();
    let p = voice_permit(&h);
    let opened = h.gw.voice(&p, ATTACHMENT_MESSAGE, 2).await.unwrap();
    assert_eq!(opened.content, VoiceText::NoSpeech);
    assert_eq!(transcript_reads(&h).len(), 1);
    assert_eq!(voice_outcomes(&h), ["no_speech"]);
}

#[tokio::test]
async fn without_whispers_text_teams_transcript_is_fetched_from_the_clips_own_address() {
    let h = harness();
    let p = voice_permit(&h);
    let opened = h.gw.voice(&p, ATTACHMENT_MESSAGE, 3).await.unwrap();
    let VoiceText::Teams(cues) = &opened.content else {
        panic!("{:?}", opened.content);
    };
    assert_eq!(cues[0].text, TEAMS_SAID);
    assert_eq!(
        transcript_reads(&h),
        vec![
            format!("voice_transcript {VOICE_TEAMS}"),
            format!(
                "voice_teams_transcript https://us-api.asm.skype.com/v1/objects/{VOICE_TEAMS}/views/audio"
            ),
        ]
    );
    assert_eq!(voice_outcomes(&h), ["returned_teams"]);
}

#[tokio::test]
async fn with_neither_transcript_the_voice_message_is_not_transcribed_yet() {
    let h = harness();
    let p = voice_permit(&h);
    let opened = h.gw.voice(&p, ATTACHMENT_MESSAGE, 4).await.unwrap();
    assert_eq!(opened.content, VoiceText::NotTranscribed);
    // Teams answering "not found" (no such object or view) is the same: nothing to give.
    *h.fake.teams_transcript_error.lock().unwrap() = Some(ServiceError::NotFound);
    let opened = h.gw.voice(&p, ATTACHMENT_MESSAGE, 4).await.unwrap();
    assert_eq!(opened.content, VoiceText::NotTranscribed);
    assert_eq!(voice_outcomes(&h), ["not_transcribed", "not_transcribed"]);
}

#[tokio::test]
async fn teams_failing_to_answer_is_a_service_error_not_a_missing_transcript() {
    let h = harness();
    let p = voice_permit(&h);
    *h.fake.teams_transcript_error.lock().unwrap() = Some(ServiceError::Unavailable);
    assert_eq!(
        h.gw.voice(&p, ATTACHMENT_MESSAGE, 3).await.unwrap_err(),
        ServiceError::Unavailable.text()
    );
    assert_eq!(voice_outcomes(&h), ["failed"]);
}

#[tokio::test]
async fn a_bad_number_a_bad_message_id_and_a_deleted_message_are_missing() {
    let h = harness();
    let p = voice_permit(&h);
    // Each answer says what is wrong, and what the message does have.
    let has = "5 images, 6 files and 5 voice messages";
    for (message, index, said) in [
        (
            ATTACHMENT_MESSAGE,
            0,
            format!("Attachments are numbered from 1. Message 6000 has {has}."),
        ),
        (
            ATTACHMENT_MESSAGE,
            6,
            format!(
                "Message 6000 has no voice message 6: it has {has}. Use the kind and number read_chat printed next to it."
            ),
        ),
        ("5999", 1, no_message("5999")),
        ("not-an-id", 1, no_message("not-an-id")),
    ] {
        assert_eq!(
            h.gw.voice(&p, message, index).await.unwrap_err(),
            said,
            "{message} {index}"
        );
    }
    h.fake.attachment_deleted.store(true, Ordering::SeqCst);
    assert_eq!(
        h.gw.voice(&p, ATTACHMENT_MESSAGE, 1).await.unwrap_err(),
        no_message(ATTACHMENT_MESSAGE)
    );
    assert!(transcript_reads(&h).is_empty(), "{:?}", h.fake.calls());
    assert_eq!(voice_outcomes(&h), ["missing"; 5]);
}

#[tokio::test]
async fn a_clip_on_a_host_that_is_not_ams_is_refused_and_nothing_is_read() {
    let h = harness();
    let p = voice_permit(&h);
    assert_eq!(
        h.gw.voice(&p, ATTACHMENT_MESSAGE, 5).await.unwrap_err(),
        ATTACHMENT_OUTSIDE
    );
    assert!(transcript_reads(&h).is_empty(), "{:?}", h.fake.calls());
    assert!(!h.fake.fetched(VOICE_ELSEWHERE));
    assert_eq!(voice_outcomes(&h), ["missing"]);
}

#[tokio::test]
async fn voice_takes_an_attachments_permit_and_the_switch_off_reads_no_transcript() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    h.fake.attachments.store(true, Ordering::SeqCst);
    // A read permit is not an attachments permit.
    let read = h.gw.conversation("read_chat", ALLOWED).unwrap();
    assert_eq!(
        h.gw.voice(&read, ATTACHMENT_MESSAGE, 1).await.unwrap_err(),
        REFUSAL
    );
    // The switch off refuses before anything is fetched.
    assert_eq!(
        h.gw.attachments_conversation("read_attachment", ALLOWED)
            .unwrap_err(),
        REFUSAL
    );
    assert!(h.fake.calls().is_empty(), "{:?}", h.fake.calls());
}

#[tokio::test]
async fn a_switch_turned_off_during_the_transcript_read_returns_nothing() {
    let h = harness();
    let p = voice_permit(&h);
    let (scope, w) = (h.scope.clone(), h.writer.clone());
    *h.fake.during_transcript.lock().unwrap() = Some(Box::new(move || {
        w.update(|p| {
            p.scope_entry(&scope)
                .set_attachments(ALLOWED, false)
                .unwrap();
        })
        .unwrap();
    }));
    assert_eq!(
        h.gw.voice(&p, ATTACHMENT_MESSAGE, 3).await.unwrap_err(),
        REFUSAL
    );
    assert!(
        !h.fake.fetched("voice_teams_transcript"),
        "{:?}",
        h.fake.calls()
    );
    assert_eq!(voice_outcomes(&h), ["refused"]);
}

#[tokio::test]
async fn the_access_log_never_holds_a_transcript() {
    let h = harness();
    let p = voice_permit(&h);
    for index in 1..=4 {
        h.gw.voice(&p, ATTACHMENT_MESSAGE, index).await.unwrap();
    }
    assert_eq!(
        voice_outcomes(&h),
        ["returned", "no_speech", "returned_teams", "not_transcribed"]
    );
    let text = h.log_text();
    for no in [
        WHISPER_SAID,
        WHISPER_UNSURE,
        TEAMS_SAID,
        TEAMS_LOSES,
        "build",
        "Friday",
        VOICE_WHISPER,
        VOICE_TEAMS,
        "asm.skype.com",
        "Sam Example",
    ] {
        assert!(!text.contains(no), "the log holds {no:?}");
    }
}

#[test]
fn the_transcripts_file_is_read_read_only_and_a_missing_or_bad_one_is_no_transcript() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("transcripts-work.sqlite");
    assert_eq!(read_transcript(&path, VOICE_WHISPER), None, "missing file");
    assert!(!path.exists(), "a reader never creates the file");
    let t = stored(VOICE_WHISPER, Status::Done);
    // The app keeps its read-write connection open while the server reads.
    let app = TranscriptDb::open_rw(&path).unwrap();
    app.put(&t).unwrap();
    assert_eq!(read_transcript(&path, VOICE_WHISPER), Some(t));
    assert_eq!(read_transcript(&path, VOICE_NONE), None);
    let junk = dir.path().join("transcripts-junk.sqlite");
    std::fs::write(&junk, b"this is not a database").unwrap();
    assert_eq!(
        read_transcript(&junk, VOICE_WHISPER),
        None,
        "unreadable file"
    );
}

// --- watches ---

#[test]
fn a_watch_check_stops_a_blocked_or_paused_conversation_and_logs_it() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    for r in [
        chat(BLOCKED),
        Resource::Channel(CHANNEL_BLOCKED.into()),
        Resource::Meeting(ALLOWED.into()),
        Resource::Calendar,
    ] {
        assert!(
            matches!(h.gw.watch_check(&r, false), WatchCheck::Stop),
            "{r:?}"
        );
    }
    assert!(matches!(
        h.gw.watch_check(&chat(ALLOWED), false),
        WatchCheck::Go(_)
    ));
    h.set(|p| p.master = Master::Paused);
    assert!(matches!(
        h.gw.watch_check(&chat(ALLOWED), false),
        WatchCheck::Stop
    ));
    assert!(h.fake.calls().is_empty(), "a check fetches nothing");
    let log = h.log();
    assert!(log.iter().all(|l| l["tool"] == WATCH_TOOL));
    assert_eq!(
        decisions(&h),
        ["blocked", "blocked", "master_paused"],
        "the two refused conversations and the pause; not the resources that are no watch"
    );
}

#[test]
fn a_watch_check_logs_only_when_asked_and_skips_when_it_cannot() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    let WatchCheck::Go(p) = h.gw.watch_check(&chat(ALLOWED), false) else {
        panic!("allowed");
    };
    assert_eq!(p.conversation_id(), Some(ALLOWED));
    assert_eq!(p.need(), Need::Read);
    assert!(h.log().is_empty(), "no line unless asked");
    assert!(matches!(
        h.gw.watch_check(&chat(ALLOWED), true),
        WatchCheck::Go(_)
    ));
    let log = h.log();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0]["tool"], WATCH_TOOL);
    assert_eq!(log[0]["decision"], "allowed");
    assert_eq!(log[0]["hashes"][0], hash_id(ALLOWED));
    std::fs::remove_file(h.dir.path().join("data").join(crate::audit::FILE)).unwrap();
    std::fs::create_dir_all(h.dir.path().join("data").join(crate::audit::FILE)).unwrap();
    assert!(matches!(
        h.gw.watch_check(&chat(ALLOWED), true),
        WatchCheck::Skip
    ));
}

#[tokio::test]
async fn a_watched_conversation_is_titled_like_list_chats_titles_it() {
    let h = harness();
    h.fake.one_on_ones.store(true, Ordering::SeqCst);
    for id in [
        ALLOWED,
        CHANNEL,
        ONE_PEER,
        ONE_GHOST,
        "19:unlisted@thread.v2",
    ] {
        h.allow(id, Level::Read);
    }
    let title = |id: &str| {
        let p = h.gw.conversation(WATCH_TOOL, id).unwrap();
        let gw = h.gw.clone();
        async move { gw.conversation_title(&p).await.unwrap() }
    };
    assert_eq!(title(ALLOWED).await.as_deref(), Some(ALLOWED_TITLE));
    assert_eq!(title(CHANNEL).await.as_deref(), Some(CHANNEL_NAME));
    assert_eq!(title(ONE_PEER).await.as_deref(), Some(PEER_NAME));
    assert_eq!(title(ONE_GHOST).await, None, "nobody knows the name");
    assert_eq!(title("19:unlisted@thread.v2").await, None);
    // A permit that no longer holds gets the refusal, not a title.
    let p = h.gw.conversation(WATCH_TOOL, ALLOWED).unwrap();
    let scope = h.scope.clone();
    h.set(|pol| {
        pol.scope_entry(&scope)
            .set_conversation(ALLOWED, None)
            .unwrap()
    });
    assert_eq!(h.gw.conversation_title(&p).await, Err(REFUSAL.to_string()));
    assert!(!h.fake.fetched(BLOCKED) && !h.fake.fetched(ONE_BLOCKED));
}

// --- replies by itself ---

#[tokio::test]
async fn a_reply_permit_sends_only_a_quoted_text_reply_in_its_own_chat() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadReply);
    h.allow(NOTES, Level::ReadReply);
    let plain = Action::Message {
        chat_id: ALLOWED.into(),
        html: "<p>hi</p>".into(),
        quote: Some("[]".into()),
        subject: None,
        client_message_id: "1".into(),
        files: vec![],
        mentions: vec![],
        importance: Importance::Standard,
    };
    let change = |f: &dyn Fn(&mut Action)| {
        let mut a = plain.clone();
        f(&mut a);
        a
    };
    let p = h.gw.chat_conversation("auto_reply", ALLOWED).unwrap();
    assert_eq!(p.need(), Need::Reply);
    let shapes = [
        change(&|a| {
            if let Action::Message { quote, .. } = a {
                *quote = None;
            }
        }),
        change(&|a| {
            if let Action::Message { subject, .. } = a {
                *subject = Some("s".into());
            }
        }),
        change(&|a| {
            if let Action::Message { importance, .. } = a {
                *importance = Importance::Important;
            }
        }),
        change(&|a| {
            if let Action::Message { mentions, .. } = a {
                mentions.push(teams_proto::mentions::Mention {
                    item_id: 0,
                    mri: OTHER.into(),
                    display_name: "Sam Example".into(),
                    kind: teams_proto::mentions::MentionKind::Person,
                });
            }
        }),
        change(&|a| {
            if let Action::Message { files, .. } = a {
                files.push(Upload {
                    path: "/tmp/a.txt".into(),
                    name: "a.txt".into(),
                    size: 1,
                    sha256: String::new(),
                    inline: None,
                });
            }
        }),
        change(&|a| {
            if let Action::Message { chat_id, .. } = a {
                *chat_id = NOTES.into();
            }
        }),
        Action::Schedule {
            chat_id: ALLOWED.into(),
            html: "<p>hi</p>".into(),
            send_at_ms: 1,
        },
        Action::EditMessage {
            chat_id: ALLOWED.into(),
            message_id: "1".into(),
            html: "<p>hi</p>".into(),
            mentions: vec![],
            files: vec![],
        },
        Action::DeleteMessage {
            chat_id: ALLOWED.into(),
            message_id: "1".into(),
        },
        Action::Reaction {
            chat_id: ALLOWED.into(),
            message_id: "1".into(),
            key: "like".into(),
            remove: false,
        },
        Action::Forward {
            from: ALLOWED.into(),
            message_id: "1".into(),
            to: ALLOWED.into(),
            note_html: String::new(),
            mentions: vec![],
        },
        Action::Presence {
            availability: None,
            until_iso: None,
        },
    ];
    for a in &shapes {
        assert_eq!(h.gw.execute(&p, a).await, Err(REFUSAL.to_string()), "{a:?}");
    }
    assert!(!h.fake.fetched("execute"), "{:?}", h.fake.calls());
    h.gw.execute(&p, &plain).await.unwrap();
    // Decided once more, for the reply and not for a draft: the level below refuses it.
    h.allow(ALLOWED, Level::ReadDraft);
    assert_eq!(h.gw.execute(&p, &plain).await, Err(REFUSAL.to_string()));
    let sent = h.fake.calls();
    assert_eq!(sent.iter().filter(|c| c.starts_with("execute")).count(), 1);
}
