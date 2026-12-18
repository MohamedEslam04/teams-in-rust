//! `waiting_on_me`: the shared conversations whose last message waits on the user's reply. A
//! conversation that is not shared is never read and never named; a reaction or a reply of mine
//! takes one off the list.

use super::*;
use teams_proto::mentions::{Mention, MentionKind};
use teams_proto::model::{Conversation, ConversationKind, Message, Reaction};
use teams_proto::time::now_ms;

/// Six days ago: well past two working hours in any work week, and inside the seven-day lookback.
fn six_days_ago() -> i64 {
    now_ms() - 6 * 86_400_000
}

/// A conversation whose last message (from Sam) was read.
fn read_conv(
    id: &str,
    kind: ConversationKind,
    topic: Option<&str>,
    text: &str,
    at: i64,
) -> Conversation {
    Conversation {
        id: id.into(),
        kind,
        topic: topic.map(str::to_string),
        last_message: Some(msg(id, OTHER, text, at)),
        read_horizon_ms: at,
        last_activity_ms: at,
        unread_bookmark: None,
    }
}

/// Sam's last message as the full page shows it: it @mentions me by name.
fn mentioning_me(at: i64) -> Message {
    let mut m = msg(ALLOWED, OTHER, "can you review it?", at);
    m.mentions = vec![Mention {
        item_id: 0,
        mri: ME.into(),
        display_name: "Me".into(),
        kind: MentionKind::Person,
    }];
    m
}

/// The allowed group chat (mentions me), the allowed 1:1 chat with Sam, the blocked group chat
/// (would wait too) and the notes.
fn set_chats(h: &Harness, at: i64) {
    *h.fake.chats.lock().unwrap() = Some(vec![
        read_conv(
            ALLOWED,
            ConversationKind::Group,
            Some(ALLOWED_TITLE),
            "can you review it?",
            at,
        ),
        read_conv(
            ONE_SAM,
            ConversationKind::OneOnOne,
            None,
            "are you free tomorrow?",
            at,
        ),
        read_conv(
            BLOCKED,
            ConversationKind::Group,
            Some(BLOCKED_TITLE),
            BLOCKED_TEXT,
            at,
        ),
        read_conv(NOTES, ConversationKind::Notes, Some("Notes"), "my note", at),
    ]);
}

#[tokio::test]
async fn only_shared_conversations_are_listed_and_a_blocked_one_is_never_read() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    h.allow(ONE_SAM, Level::Read);
    h.allow(NOTES, Level::Read);
    let at = six_days_ago();
    set_chats(&h, at);
    *h.fake.page.lock().unwrap() = Some(vec![mentioning_me(at)]);
    let out = h.server().waiting_on_me().await.unwrap();
    assert!(
        out.starts_with("Waiting on the user's reply: 2 conversation(s)"),
        "{out}"
    );
    assert!(
        out.contains(&format!(
            "in {ALLOWED_TITLE} (mentioned the user; conversation {ALLOWED}"
        )),
        "{out}"
    );
    assert!(
        out.contains(&format!("(1:1 chat; conversation {ONE_SAM}"))
            && out.contains("are you free tomorrow?"),
        "{out}"
    );
    assert!(!out.contains("my note"), "notes never wait:\n{out}");
    assert_no_blocked_content(&out, "waiting_on_me");
    assert!(!h.fake.fetched(BLOCKED), "{:?}", h.fake.calls());
    // Only the blocked chat is not shared.
    assert!(out.ends_with(&footer(1, false)), "{out}");
}

#[tokio::test]
async fn a_group_chat_needs_a_mention_and_a_reaction_of_mine_takes_it_off() {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    let at = six_days_ago();
    set_chats(&h, at);
    // The full message mentions nobody: the group chat does not wait.
    *h.fake.page.lock().unwrap() = Some(vec![msg(ALLOWED, OTHER, "can you review it?", at)]);
    let out = h.server().waiting_on_me().await.unwrap();
    assert!(out.starts_with("Waiting on the user's reply: 0 "), "{out}");
    // It mentions me, but I reacted to it.
    let mut reacted = mentioning_me(at);
    reacted.reactions = vec![Reaction {
        key: "like".into(),
        users: vec![ME.into()],
    }];
    *h.fake.page.lock().unwrap() = Some(vec![reacted]);
    let out = h.server().waiting_on_me().await.unwrap();
    assert!(out.starts_with("Waiting on the user's reply: 0 "), "{out}");
}

#[tokio::test]
async fn unread_answered_and_old_conversations_are_not_listed() {
    let h = harness();
    h.allow(ONE_SAM, Level::Read);
    let at = six_days_ago();
    let mut unread = read_conv(ONE_SAM, ConversationKind::OneOnOne, None, "hi", at);
    unread.read_horizon_ms = at - 1;
    let mut answered = unread.clone();
    answered.read_horizon_ms = at;
    answered.last_message = Some(msg(ONE_SAM, ME, "on it", at));
    let old_at = now_ms() - 8 * 86_400_000;
    let old = read_conv(ONE_SAM, ConversationKind::OneOnOne, None, "hi", old_at);
    for (name, conv) in [("unread", unread), ("answered", answered), ("old", old)] {
        *h.fake.chats.lock().unwrap() = Some(vec![conv]);
        let out = h.server().waiting_on_me().await.unwrap();
        assert!(
            out.starts_with("Waiting on the user's reply: 0 "),
            "{name}: {out}"
        );
        assert!(
            !h.fake.fetched(&format!("messages {ONE_SAM}")),
            "{name}: nothing worth reading"
        );
    }
}

#[tokio::test]
async fn a_row_whose_message_has_no_text_says_what_it_holds() {
    let h = harness();
    h.allow(ONE_SAM, Level::Read);
    let at = six_days_ago();
    // A file and nothing else, then a card and nothing else.
    for (content, files, want) in [
        ("", true, ": [file]"),
        (r#"<attachment id="1"></attachment>"#, false, ": [card]"),
    ] {
        let mut conv = read_conv(ONE_SAM, ConversationKind::OneOnOne, None, "", at);
        let last = conv.last_message.as_mut().unwrap();
        last.content = content.into();
        if files {
            last.files = vec![teams_proto::model::FileRef {
                name: "plan.pdf".into(),
                url: "https://contoso.sharepoint.com/sites/x/plan.pdf".into(),
                file_type: "pdf".into(),
            }];
        }
        *h.fake.page.lock().unwrap() = Some(vec![last.clone()]);
        *h.fake.chats.lock().unwrap() = Some(vec![conv]);
        let out = h.server().waiting_on_me().await.unwrap();
        let row = out
            .lines()
            .find(|l| l.contains(ONE_SAM))
            .unwrap_or_else(|| panic!("no row:\n{out}"));
        assert!(row.ends_with(want), "{row}");
    }
}
