//! `my_day`: only shared conversations count, a call or meeting only when its chat is shared, the
//! window follows `since_hours`, and an empty day says so.

use super::*;
use teams_proto::calllog::{CallOutcome, CallRecord};
use teams_proto::model::Message;
use teams_proto::time::now_ms;

const HOUR: i64 = 3_600_000;

fn set_page(h: &Harness, page: Vec<Message>) {
    *h.fake.page.lock().unwrap() = Some(page);
}

fn set_calls(h: &Harness, calls: Vec<CallRecord>) {
    *h.fake.call_log.lock().unwrap() = calls;
}

async fn day(s: &Server, since_hours: Option<u32>) -> Result<String, String> {
    s.my_day(Parameters(MyDay { since_hours })).await
}

fn ago(hours: i64) -> i64 {
    now_ms() - hours * HOUR
}

#[tokio::test]
async fn an_empty_day_says_so_and_ends_with_the_footer() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    set_page(&h, vec![]);
    let out = day(&h.server(), None).await.unwrap();
    assert!(
        out.contains("Nothing since then in the shared conversations."),
        "{out}"
    );
    assert!(out.contains("not shared with AI"), "{out}");
    assert!(!out.contains("Messages"), "{out}");
    assert!(!out.contains("Calls"), "{out}");
}

#[tokio::test]
async fn nothing_shared_gives_an_empty_day_and_no_call_line() {
    let h = harness();
    set_page(&h, vec![msg(ALLOWED, ME, "my work", ago(1))]);
    set_calls(
        &h,
        vec![call_record(
            "c1",
            Some(MEETING_ALLOWED),
            None,
            true,
            CallOutcome::Accepted,
            ago(2),
        )],
    );
    let out = day(&h.server(), None).await.unwrap();
    assert!(
        out.contains("Nothing since then in the shared conversations."),
        "{out}"
    );
    assert!(!out.contains("my work"), "{out}");
    assert!(!h.fake.fetched("messages"), "{:?}", h.fake.calls());
}

#[tokio::test]
async fn the_window_follows_since_hours() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    set_page(
        &h,
        vec![
            msg(ALLOWED, ME, "work from two days ago", ago(30)),
            msg(ALLOWED, ME, "fixed the build", ago(1)),
            msg(ALLOWED, OTHER, "thanks for the fix", ago(2)),
        ],
    );
    let s = h.server();
    let out = day(&s, None).await.unwrap();
    assert!(out.contains("fixed the build"), "{out}");
    assert!(out.contains("You sent 1:"), "{out}");
    assert!(
        !out.contains("work from two days ago"),
        "outside the default 24 hours: {out}"
    );
    assert!(out.contains("(24 h)"), "{out}");
    let wider = day(&s, Some(48)).await.unwrap();
    assert!(wider.contains("work from two days ago"), "{wider}");
    assert!(wider.contains("You sent 2:"), "{wider}");
    assert!(wider.contains("(48 h)"), "{wider}");
}

#[tokio::test]
async fn received_text_is_a_count_in_a_group_and_in_full_in_a_one_to_one_chat() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    set_page(&h, vec![msg(ALLOWED, OTHER, "group secret words", ago(1))]);
    let out = day(&h.server(), None).await.unwrap();
    assert!(
        out.contains("You received 1 message(s) from Sam Example"),
        "{out}"
    );
    assert!(!out.contains("group secret words"), "{out}");

    let h = harness();
    h.fake
        .one_on_ones
        .store(true, std::sync::atomic::Ordering::SeqCst);
    h.allow(ONE_SAM, Level::Read);
    set_page(&h, vec![msg(ONE_SAM, OTHER, "lunch at one?", ago(1))]);
    let out = day(&h.server(), None).await.unwrap();
    assert!(out.contains("You received 1:"), "{out}");
    assert!(out.contains("Sam Example: lunch at one?"), "{out}");
}

#[tokio::test]
async fn a_chat_that_is_not_shared_is_never_read_or_named() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    set_page(&h, vec![msg(ALLOWED, ME, "shared work", ago(1))]);
    let out = day(&h.server(), None).await.unwrap();
    assert!(out.contains("shared work"), "{out}");
    assert_no_blocked_content(&out, "my_day");
    assert!(!h.fake.fetched(BLOCKED), "{:?}", h.fake.calls());
}

#[tokio::test]
async fn a_call_or_meeting_is_listed_only_when_its_chat_is_shared() {
    let h = harness();
    h.fake
        .one_on_ones
        .store(true, std::sync::atomic::Ordering::SeqCst);
    h.allow(MEETING_ALLOWED, Level::Read);
    h.allow(ONE_PEER, Level::Read);
    h.allow(ALLOWED, Level::Read);
    set_page(&h, vec![]);
    set_calls(
        &h,
        vec![
            // Shared: a meeting joined, a 1:1 call, a group call.
            call_record(
                "meeting-shared",
                Some(MEETING_ALLOWED),
                None,
                true,
                CallOutcome::Accepted,
                ago(3),
            ),
            call_record(
                "one-shared",
                None,
                Some(PEER_MRI),
                false,
                CallOutcome::Accepted,
                ago(4),
            ),
            call_record(
                "group-shared",
                Some(ALLOWED),
                None,
                true,
                CallOutcome::Missed,
                ago(5),
            ),
            // Not shared: a meeting, a group chat, a 1:1 chat.
            call_record(
                "meeting-blocked",
                Some(MEETING_BLOCKED),
                None,
                true,
                CallOutcome::Accepted,
                ago(6),
            ),
            call_record(
                "group-blocked",
                Some(BLOCKED),
                None,
                true,
                CallOutcome::Accepted,
                ago(7),
            ),
            call_record(
                "one-blocked",
                None,
                Some("8:orgid:hidden"),
                false,
                CallOutcome::Accepted,
                ago(8),
            ),
            // No chat at all: an outgoing group call, a call to a stranger, a voicemail.
            call_record("no-thread", None, None, true, CallOutcome::Accepted, ago(9)),
            call_record(
                "stranger",
                None,
                Some("8:orgid:stranger"),
                false,
                CallOutcome::Accepted,
                ago(10),
            ),
            call_record(
                "voicemail",
                Some(ALLOWED),
                None,
                true,
                CallOutcome::Voicemail,
                ago(11),
            ),
        ],
    );
    let out = day(&h.server(), None).await.unwrap();
    assert!(out.contains("Meetings attended (1)"), "{out}");
    assert!(
        out.contains(&format!("(meeting chat {MEETING_ALLOWED})")),
        "{out}"
    );
    assert!(out.contains("Calls (2)"), "{out}");
    assert!(out.contains("1:1 call with Pat Peer, 1 min"), "{out}");
    assert!(
        out.contains(&format!("group call in {ALLOWED_TITLE}, missed")),
        "{out}"
    );
    for hidden in [
        MEETING_BLOCKED,
        "meeting_blocked",
        BLOCKED,
        BLOCKED_TITLE,
        "hidden",
        ONE_BLOCKED,
        "stranger",
    ] {
        assert!(!out.contains(hidden), "leaked {hidden:?}: {out}");
    }
    // The access line names only the chats whose content was returned, by hash.
    let line = h
        .log()
        .into_iter()
        .rfind(|l| l["tool"] == "my_day")
        .expect("an access line");
    assert_eq!(line["decision"], "allowed");
    let hashes: Vec<String> = line["hashes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert!(hashes.contains(&hash_id(MEETING_ALLOWED)), "{hashes:?}");
    for hidden in [MEETING_BLOCKED, BLOCKED, ONE_BLOCKED] {
        assert!(!hashes.contains(&hash_id(hidden)), "{hidden}");
    }
}

#[tokio::test]
async fn a_call_outside_the_window_is_left_out() {
    let h = harness();
    h.allow(MEETING_ALLOWED, Level::Read);
    set_page(&h, vec![]);
    set_calls(
        &h,
        vec![
            call_record(
                "recent",
                Some(MEETING_ALLOWED),
                None,
                true,
                CallOutcome::Accepted,
                ago(2),
            ),
            call_record(
                "old",
                Some(MEETING_ALLOWED),
                None,
                true,
                CallOutcome::Accepted,
                ago(40),
            ),
        ],
    );
    let s = h.server();
    let out = day(&s, None).await.unwrap();
    assert!(out.contains("Meetings attended (1)"), "{out}");
    let wider = day(&s, Some(48)).await.unwrap();
    assert!(wider.contains("Meetings attended (2)"), "{wider}");
}

#[tokio::test]
async fn a_chat_unshared_while_its_messages_are_read_is_left_out() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    set_page(&h, vec![msg(ALLOWED, ME, "mid-call secret", ago(1))]);
    let scope = h.scope.clone();
    *h.fake.during_messages.lock().unwrap() = Some(Box::new({
        let writer = h.writer.clone();
        move || {
            writer
                .update(|p| {
                    p.scope_entry(&scope)
                        .set_conversation(ALLOWED, None)
                        .unwrap()
                })
                .unwrap();
        }
    }));
    let out = day(&h.server(), None).await.unwrap();
    assert!(!out.contains("mid-call secret"), "{out}");
}
