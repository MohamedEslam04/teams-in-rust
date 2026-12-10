//! The drafts that act on one message: delete and bring back, take a reaction off, forward, pin,
//! save, mark a chat unread, and an edit that adds pictures. Each is a preview first, nothing done
//! before `send_draft`, one recorded action after, and the refusals.

use super::*;
use teams_proto::model::{Message, Reaction};

/// Sam's question (5000) and my answer (6000) in the allowed chat.
fn chat_page() -> Vec<Message> {
    vec![
        msg(ALLOWED, OTHER, "lunch?", 5_000),
        msg(ALLOWED, ME, "see you at noon", 6_000),
    ]
}

fn set_page(h: &Harness, page: Vec<Message>) {
    *h.fake.page.lock().unwrap() = Some(page);
}

/// Sends the draft `drafted` names, and returns what the fake recorded for it.
async fn approve(h: &Harness, s: &Server, drafted: &str) -> String {
    s.send_draft(Parameters(DraftId {
        draft_id: draft_id_of(drafted),
    }))
    .await
    .unwrap();
    last_execute(h)
}

/// The write log's lines, which say what was done and how it ended.
fn writes(h: &Harness) -> Vec<serde_json::Value> {
    h.log()
        .into_iter()
        .filter(|l| l.get("outcome").is_some())
        .collect()
}

/// A channel's page with my own post (8000) next to Sam's post and my reply in its thread.
fn channel_page_with_my_post() -> Vec<Message> {
    let mut page = channel_page();
    page.push(msg(CHANNEL, ME, "my own post", 8_000));
    page
}

// --- draft_delete_message ---

fn delete(chat: &str, message_id: &str) -> DraftDeleteMessage {
    DraftDeleteMessage {
        chat_id: chat.into(),
        message_id: message_id.into(),
    }
}

#[tokio::test]
async fn deleting_my_message_shows_its_text_and_deletes_only_after_send_draft() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    set_page(&h, chat_page());
    let s = h.server();
    let drafted = s
        .draft_delete_message(Parameters(delete(ALLOWED, "6000")))
        .await
        .unwrap();
    assert!(drafted.contains("Delete your message in "), "{drafted}");
    assert!(drafted.contains(ALLOWED), "{drafted}");
    assert!(drafted.contains("(sent "), "{drafted}");
    assert!(drafted.contains("---\nsee you at noon\n---"), "{drafted}");
    assert!(drafted.contains("draft_undelete_message"), "{drafted}");
    assert!(drafted.contains("Nothing has been sent."), "{drafted}");
    assert!(!h.fake.fetched("execute"), "nothing before send_draft");
    let sent = approve(&h, &s, &drafted).await;
    assert!(sent.starts_with("execute DeleteMessage {"), "{sent}");
    assert!(sent.contains(&format!("chat_id: \"{ALLOWED}\"")), "{sent}");
    assert!(sent.contains("message_id: \"6000\""), "{sent}");
    let writes = writes(&h);
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert_eq!(writes[0]["write"], "delete_message");
    assert_eq!(writes[0]["outcome"], "sent");
}

#[tokio::test]
async fn only_my_own_recent_text_messages_can_be_deleted() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    let mut gone = msg(ALLOWED, ME, "oops", 7_000);
    gone.deleted = true;
    let mut joined = msg(ALLOWED, ME, "", 8_000);
    joined.message_type = "ThreadActivity/AddMember".into();
    let mut page = chat_page();
    page.extend([gone, joined]);
    set_page(&h, page);
    let s = h.server();
    for (id, why) in [
        ("5000", "you can only delete your own messages"),
        ("7000", "already deleted"),
        ("8000", "not a message that can be deleted"),
        ("9999", "not among the last 50"),
    ] {
        let err = s
            .draft_delete_message(Parameters(delete(ALLOWED, id)))
            .await
            .unwrap_err();
        assert!(err.contains(why), "{id}: {err}");
    }
    assert_eq!(s.drafts().count(), 0, "no draft is kept");
    assert!(!h.fake.fetched("execute"));
}

#[tokio::test]
async fn deleting_in_a_channel_goes_to_the_channel_for_a_post_and_the_thread_for_a_reply() {
    let h = harness();
    h.allow(CHANNEL, Level::ReadDraft);
    set_page(&h, channel_page_with_my_post());
    let s = h.server();
    let thread = thread_of(CHANNEL, ROOT);
    for (chat, message_id, target, what) in [
        (CHANNEL, "8000", CHANNEL, "post"),
        (CHANNEL, "7000", thread.as_str(), "reply"),
        (thread.as_str(), "7000", thread.as_str(), "reply"),
    ] {
        let drafted = s
            .draft_delete_message(Parameters(delete(chat, message_id)))
            .await
            .unwrap();
        assert!(
            drafted.contains(&format!(
                "Delete your {what} in {TEAM_NAME} › {CHANNEL_NAME} ({CHANNEL}) (sent "
            )),
            "{drafted}"
        );
        let sent = approve(&h, &s, &drafted).await;
        assert!(sent.contains(&format!("chat_id: \"{target}\"")), "{sent}");
        assert!(
            sent.contains(&format!("message_id: \"{message_id}\"")),
            "{sent}"
        );
    }
    // Sam's post is not mine.
    let err = s
        .draft_delete_message(Parameters(delete(CHANNEL, ROOT)))
        .await
        .unwrap_err();
    assert!(err.contains("your own messages"), "{err}");
}

// --- draft_undelete_message ---

fn undelete(chat: &str, message_id: &str) -> DraftUndeleteMessage {
    DraftUndeleteMessage {
        chat_id: chat.into(),
        message_id: message_id.into(),
    }
}

#[tokio::test]
async fn bringing_back_a_deleted_message_of_mine_is_a_draft_that_sends_one_undelete() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    let mut gone = msg(ALLOWED, ME, "", 7_000);
    gone.deleted = true;
    let mut page = chat_page();
    page.push(gone);
    set_page(&h, page);
    let s = h.server();
    let drafted = s
        .draft_undelete_message(Parameters(undelete(ALLOWED, "7000")))
        .await
        .unwrap();
    assert!(drafted.contains("Bring back your message in "), "{drafted}");
    assert!(drafted.contains(ALLOWED), "{drafted}");
    assert!(drafted.contains("deleted"), "{drafted}");
    assert!(!h.fake.fetched("execute"));
    let sent = approve(&h, &s, &drafted).await;
    assert!(sent.starts_with("execute UndeleteMessage {"), "{sent}");
    assert!(sent.contains("message_id: \"7000\""), "{sent}");
    assert_eq!(writes(&h)[0]["write"], "undelete_message");
}

#[tokio::test]
async fn a_message_that_is_not_deleted_or_not_mine_cannot_be_brought_back() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    let mut theirs = msg(ALLOWED, OTHER, "", 7_000);
    theirs.deleted = true;
    let mut page = chat_page();
    page.push(theirs);
    set_page(&h, page);
    let s = h.server();
    for (id, why) in [
        ("6000", "is not deleted"),
        ("7000", "only bring back your own"),
        ("9999", "not among the last 50"),
    ] {
        let err = s
            .draft_undelete_message(Parameters(undelete(ALLOWED, id)))
            .await
            .unwrap_err();
        assert!(err.contains(why), "{id}: {err}");
    }
    assert_eq!(s.drafts().count(), 0);
    assert!(!h.fake.fetched("execute"));
}

// --- draft_reaction with remove ---

fn react(chat: &str, message_id: &str, reaction: &str, remove: bool) -> DraftReaction {
    DraftReaction {
        chat_id: chat.into(),
        message_id: message_id.into(),
        reaction: reaction.into(),
        remove,
    }
}

#[tokio::test]
async fn taking_my_reaction_off_names_it_and_sends_a_removal_only_after_approval() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    let mut liked = msg(ALLOWED, OTHER, "lunch?", 5_000);
    liked.reactions = vec![
        Reaction {
            key: "like".into(),
            users: vec![ME.into(), OTHER.into()],
        },
        Reaction {
            key: "heart".into(),
            users: vec![OTHER.into()],
        },
    ];
    set_page(&h, vec![liked]);
    let s = h.server();
    let drafted = s
        .draft_reaction(Parameters(react(ALLOWED, "5000", "like", true)))
        .await
        .unwrap();
    assert!(
        drafted.contains("Remove your like reaction in "),
        "{drafted}"
    );
    assert!(drafted.contains("Sam Example's message ("), "{drafted}");
    assert!(!h.fake.fetched("execute"));
    let sent = approve(&h, &s, &drafted).await;
    assert!(sent.starts_with("execute Reaction {"), "{sent}");
    assert!(sent.contains("key: \"like\""), "{sent}");
    assert!(sent.contains("remove: true"), "{sent}");
    assert_eq!(writes(&h)[0]["write"], "remove_reaction");
    // Adding one is unchanged: a plain reaction, logged as before.
    let drafted = s
        .draft_reaction(Parameters(react(ALLOWED, "5000", "laugh", false)))
        .await
        .unwrap();
    assert!(drafted.contains("React laugh in "), "{drafted}");
    let sent = approve(&h, &s, &drafted).await;
    assert!(sent.contains("remove: false"), "{sent}");
    assert_eq!(writes(&h)[1]["write"], "reaction");
}

#[tokio::test]
async fn a_reaction_the_user_never_made_cannot_be_removed() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    let mut liked = msg(ALLOWED, OTHER, "lunch?", 5_000);
    liked.reactions = vec![Reaction {
        key: "like".into(),
        users: vec![OTHER.into()],
    }];
    set_page(&h, vec![liked]);
    let s = h.server();
    // Somebody else's like, and a reaction nobody made.
    for reaction in ["like", "heart"] {
        let err = s
            .draft_reaction(Parameters(react(ALLOWED, "5000", reaction, true)))
            .await
            .unwrap_err();
        assert!(err.contains("has not reacted"), "{reaction}: {err}");
    }
    assert_eq!(s.drafts().count(), 0);
    assert!(!h.fake.fetched("execute"));
}

// --- draft_forward ---

fn forward(from: &str, message_id: &str, to: &str, note: Option<&str>) -> DraftForward {
    DraftForward {
        chat_id: from.into(),
        message_id: message_id.into(),
        to_chat_id: to.into(),
        note: note.map(str::to_string),
        mentions: vec![],
    }
}

#[tokio::test]
async fn forwarding_names_the_message_both_places_and_the_note_and_sends_once_approved() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    h.allow(NOTES, Level::ReadDraft);
    set_page(&h, chat_page());
    let s = h.server();
    let drafted = s
        .draft_forward(Parameters(forward(
            ALLOWED,
            "5000",
            NOTES,
            Some("fyi **this**"),
        )))
        .await
        .unwrap();
    assert!(
        drafted.contains("Forward Sam Example's message ("),
        "{drafted}"
    );
    assert!(drafted.contains("lunch?"), "{drafted}");
    assert!(
        drafted.contains(&format!(
            "from the group chat \"{ALLOWED_TITLE}\" {ALLOWED}"
        )),
        "{drafted}"
    );
    assert!(drafted.contains("to your own notes."), "{drafted}");
    assert!(
        drafted.contains("With the note:\n---\nfyi **this**\n---"),
        "{drafted}"
    );
    assert!(!h.fake.fetched("execute"));
    let sent = approve(&h, &s, &drafted).await;
    assert!(sent.starts_with("execute Forward {"), "{sent}");
    assert!(sent.contains(&format!("from: \"{ALLOWED}\"")), "{sent}");
    assert!(sent.contains("message_id: \"5000\""), "{sent}");
    assert!(sent.contains(&format!("to: \"{NOTES}\"")), "{sent}");
    assert!(
        sent.contains("<b>this</b>") || sent.contains("<strong>this</strong>"),
        "the note is rendered like a draft_message text: {sent}"
    );
    let writes = writes(&h);
    assert_eq!(writes[0]["write"], "forward");
    assert_eq!(writes[0]["outcome"], "sent");
    // Without a note the forward carries none.
    let drafted = s
        .draft_forward(Parameters(forward(ALLOWED, "5000", NOTES, None)))
        .await
        .unwrap();
    assert!(!drafted.contains("With the note"), "{drafted}");
    let sent = approve(&h, &s, &drafted).await;
    assert!(sent.contains("note_html: \"\""), "{sent}");
}

#[tokio::test]
async fn forwarding_to_a_channel_says_it_is_a_new_post_and_a_thread_message_names_its_thread() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    h.allow(CHANNEL, Level::ReadDraft);
    h.allow(NOTES, Level::ReadDraft);
    let s = h.server();
    set_page(&h, chat_page());
    let drafted = s
        .draft_forward(Parameters(forward(ALLOWED, "5000", CHANNEL, None)))
        .await
        .unwrap();
    assert!(
        drafted.contains(&format!(
            "to {TEAM_NAME} › {CHANNEL_NAME} ({CHANNEL}) (a new post that reaches everyone in the channel)."
        )),
        "{drafted}"
    );
    let sent = approve(&h, &s, &drafted).await;
    assert!(sent.contains(&format!("to: \"{CHANNEL}\"")), "{sent}");
    // A reply of a channel thread goes from its thread.
    set_page(&h, channel_page());
    let thread = thread_of(CHANNEL, ROOT);
    let drafted = s
        .draft_forward(Parameters(forward(CHANNEL, "7000", NOTES, None)))
        .await
        .unwrap();
    assert!(drafted.contains("Forward Me's reply ("), "{drafted}");
    let sent = approve(&h, &s, &drafted).await;
    assert!(sent.contains(&format!("from: \"{thread}\"")), "{sent}");
}

#[tokio::test]
async fn a_forward_to_a_conversation_not_shared_for_drafting_is_refused_before_anything_is_read() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    h.allow(NOTES, Level::Read);
    h.allow(CHANNEL, Level::Read);
    let s = h.server();
    // The blocked chat, the blocked channel, and two that are only readable.
    for to in [BLOCKED, CHANNEL_BLOCKED, NOTES, CHANNEL] {
        let err = s
            .draft_forward(Parameters(forward(ALLOWED, "5000", to, None)))
            .await
            .unwrap_err();
        assert_eq!(err, REFUSAL, "to {to}");
    }
    // The same from a conversation that is only readable.
    let err = s
        .draft_forward(Parameters(forward(NOTES, "5000", ALLOWED, None)))
        .await
        .unwrap_err();
    assert_eq!(err, REFUSAL);
    assert!(!h.fake.fetched("messages"), "{:?}", h.fake.calls());
    assert!(!h.fake.fetched("execute"));
    assert_eq!(s.drafts().count(), 0);
}

#[tokio::test]
async fn a_forward_needs_the_message_a_real_target_and_a_note_for_its_mentions() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    h.allow(NOTES, Level::ReadDraft);
    h.allow(CHANNEL, Level::ReadDraft);
    let mut gone = msg(ALLOWED, OTHER, "", 7_000);
    gone.deleted = true;
    let mut page = chat_page();
    page.push(gone);
    set_page(&h, page);
    let s = h.server();
    let mut with_mention = forward(ALLOWED, "5000", NOTES, None);
    with_mention.mentions = vec![OTHER.into()];
    for (args, why) in [
        (
            forward(ALLOWED, "9999", NOTES, None),
            "not among the last 50",
        ),
        (forward(ALLOWED, "7000", NOTES, None), "cannot be forwarded"),
        (
            forward(ALLOWED, "5000", ALLOWED, None),
            "another conversation",
        ),
        (
            forward(ALLOWED, "5000", &thread_of(CHANNEL, ROOT), None),
            "not into a thread",
        ),
        (with_mention, "need a note"),
    ] {
        let err = s.draft_forward(Parameters(args)).await.unwrap_err();
        assert!(err.contains(why), "{why}: {err}");
    }
    assert_eq!(s.drafts().count(), 0);
    assert!(!h.fake.fetched("execute"));
}

#[tokio::test]
async fn a_forward_is_not_sent_once_either_conversation_is_back_to_can_read() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    h.allow(NOTES, Level::ReadDraft);
    set_page(&h, chat_page());
    let s = h.server();
    for (back, name) in [
        (ALLOWED, "the one it comes from"),
        (NOTES, "the one it goes to"),
    ] {
        let drafted = s
            .draft_forward(Parameters(forward(ALLOWED, "5000", NOTES, None)))
            .await
            .unwrap();
        h.allow(back, Level::Read);
        assert_eq!(
            s.send_draft(Parameters(DraftId {
                draft_id: draft_id_of(&drafted),
            }))
            .await,
            Err(REFUSAL.to_string()),
            "{name}"
        );
        assert!(!h.fake.fetched("execute"), "{name}: nothing was sent");
        h.allow(back, Level::ReadDraft);
    }
    assert!(writes(&h).iter().all(|w| w["outcome"] == "refused"));
}

// --- draft_pin_message ---

fn pin(chat: &str, message_id: &str, unpin: bool) -> DraftPinMessage {
    DraftPinMessage {
        chat_id: chat.into(),
        message_id: message_id.into(),
        unpin,
    }
}

#[tokio::test]
async fn pinning_and_unpinning_a_chat_message_say_so_and_wait_for_send_draft() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    set_page(&h, chat_page());
    let s = h.server();
    let drafted = s
        .draft_pin_message(Parameters(pin(ALLOWED, "5000", false)))
        .await
        .unwrap();
    assert!(
        drafted.contains("Pin this message for everyone in "),
        "{drafted}"
    );
    assert!(drafted.contains("Sam Example's message ("), "{drafted}");
    assert!(!h.fake.fetched("execute"));
    let sent = approve(&h, &s, &drafted).await;
    assert!(sent.starts_with("execute PinMessage {"), "{sent}");
    assert!(sent.contains(&format!("chat_id: \"{ALLOWED}\"")), "{sent}");
    assert!(sent.contains("pinned: true"), "{sent}");
    let drafted = s
        .draft_pin_message(Parameters(pin(ALLOWED, "5000", true)))
        .await
        .unwrap();
    assert!(
        drafted.contains("Unpin this message for everyone in "),
        "{drafted}"
    );
    let sent = approve(&h, &s, &drafted).await;
    assert!(sent.contains("pinned: false"), "{sent}");
    let writes = writes(&h);
    assert_eq!(writes[0]["write"], "pin_message");
    assert_eq!(writes[1]["write"], "unpin_message");
}

#[tokio::test]
async fn pinning_in_a_channel_is_refused_clearly_and_a_deleted_message_cannot_be_pinned() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    h.allow(CHANNEL, Level::ReadDraft);
    let mut gone = msg(ALLOWED, OTHER, "", 7_000);
    gone.deleted = true;
    let mut page = chat_page();
    page.push(gone);
    set_page(&h, page);
    let s = h.server();
    for id in [CHANNEL.to_string(), thread_of(CHANNEL, ROOT)] {
        let err = s
            .draft_pin_message(Parameters(pin(&id, ROOT, false)))
            .await
            .unwrap_err();
        assert!(err.contains("pinning is only for chats"), "{id}: {err}");
    }
    let err = s
        .draft_pin_message(Parameters(pin(ALLOWED, "7000", false)))
        .await
        .unwrap_err();
    assert!(err.contains("cannot be pinned"), "{err}");
    // A channel that is not shared gets the one refusal, not a hint that it exists.
    assert_eq!(
        s.draft_pin_message(Parameters(pin(CHANNEL_BLOCKED, ROOT, false)))
            .await,
        Err(REFUSAL.to_string())
    );
    assert_eq!(s.drafts().count(), 0);
    assert!(!h.fake.fetched("execute"));
}

// --- draft_save_message ---

fn save(chat: &str, message_id: &str, unsave: bool) -> DraftSaveMessage {
    DraftSaveMessage {
        chat_id: chat.into(),
        message_id: message_id.into(),
        unsave,
    }
}

#[tokio::test]
async fn saving_a_chat_message_uses_the_message_as_its_own_root() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    set_page(&h, chat_page());
    let s = h.server();
    let drafted = s
        .draft_save_message(Parameters(save(ALLOWED, "5000", false)))
        .await
        .unwrap();
    assert!(
        drafted.contains("Save this message for the user in "),
        "{drafted}"
    );
    assert!(drafted.contains("only the user sees"), "{drafted}");
    assert!(!h.fake.fetched("execute"));
    let sent = approve(&h, &s, &drafted).await;
    assert!(sent.starts_with("execute SaveMessage {"), "{sent}");
    assert!(sent.contains(&format!("chat_id: \"{ALLOWED}\"")), "{sent}");
    assert!(sent.contains("root_id: \"5000\""), "{sent}");
    assert!(sent.contains("saved: true"), "{sent}");
    let drafted = s
        .draft_save_message(Parameters(save(ALLOWED, "5000", true)))
        .await
        .unwrap();
    assert!(
        drafted.contains("off the user's saved messages"),
        "{drafted}"
    );
    let sent = approve(&h, &s, &drafted).await;
    assert!(sent.contains("saved: false"), "{sent}");
    let writes = writes(&h);
    assert_eq!(writes[0]["write"], "save_message");
    assert_eq!(writes[1]["write"], "unsave_message");
}

#[tokio::test]
async fn saving_a_channel_reply_names_the_channel_and_the_post_it_belongs_to() {
    let h = harness();
    h.allow(CHANNEL, Level::ReadDraft);
    set_page(&h, channel_page_with_my_post());
    let s = h.server();
    let thread = thread_of(CHANNEL, ROOT);
    for (chat, message_id, root) in [
        (CHANNEL, "7000", ROOT),
        (thread.as_str(), "7000", ROOT),
        (CHANNEL, ROOT, ROOT),
        (CHANNEL, "8000", "8000"),
    ] {
        let drafted = s
            .draft_save_message(Parameters(save(chat, message_id, false)))
            .await
            .unwrap();
        let sent = approve(&h, &s, &drafted).await;
        assert!(
            sent.contains(&format!("chat_id: \"{CHANNEL}\"")),
            "the channel, not its thread: {sent}"
        );
        assert!(sent.contains(&format!("root_id: \"{root}\"")), "{sent}");
        assert!(
            sent.contains(&format!("message_id: \"{message_id}\"")),
            "{sent}"
        );
    }
}

// --- draft_mark_unread ---

#[tokio::test]
async fn marking_a_chat_unread_starts_from_the_message_before_the_newest() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    // Out of order on purpose, with a system line that is not chat content.
    let mut joined = msg(ALLOWED, OTHER, "", 7_000);
    joined.message_type = "ThreadActivity/AddMember".into();
    set_page(
        &h,
        vec![
            msg(ALLOWED, ME, "see you at noon", 6_000),
            joined,
            msg(ALLOWED, OTHER, "lunch?", 5_000),
        ],
    );
    let s = h.server();
    let drafted = s
        .draft_mark_unread(Parameters(DraftMarkUnread {
            chat_id: ALLOWED.into(),
        }))
        .await
        .unwrap();
    assert!(
        drafted.contains("as unread, from the message of "),
        "{drafted}"
    );
    assert!(drafted.contains(ALLOWED), "{drafted}");
    assert!(!h.fake.fetched("execute"));
    let sent = approve(&h, &s, &drafted).await;
    assert!(sent.starts_with("execute MarkUnread {"), "{sent}");
    assert!(sent.contains(&format!("chat_id: \"{ALLOWED}\"")), "{sent}");
    assert!(sent.contains("previous_id: \"5000\""), "{sent}");
    assert_eq!(writes(&h)[0]["write"], "mark_unread");
    // One message only: the whole chat turns unread.
    set_page(&h, vec![msg(ALLOWED, OTHER, "lunch?", 5_000)]);
    let drafted = s
        .draft_mark_unread(Parameters(DraftMarkUnread {
            chat_id: ALLOWED.into(),
        }))
        .await
        .unwrap();
    let sent = approve(&h, &s, &drafted).await;
    assert!(sent.contains("previous_id: \"0\""), "{sent}");
}

#[tokio::test]
async fn a_channel_is_never_marked_unread_and_an_empty_chat_has_nothing_to_mark() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    h.allow(CHANNEL, Level::ReadDraft);
    set_page(&h, vec![]);
    let s = h.server();
    for id in [CHANNEL.to_string(), thread_of(CHANNEL, ROOT)] {
        assert_eq!(
            s.draft_mark_unread(Parameters(DraftMarkUnread { chat_id: id }))
                .await,
            Err(REFUSAL.to_string())
        );
    }
    let err = s
        .draft_mark_unread(Parameters(DraftMarkUnread {
            chat_id: ALLOWED.into(),
        }))
        .await
        .unwrap_err();
    assert!(err.contains("no messages"), "{err}");
    assert_eq!(s.drafts().count(), 0);
    assert!(!h.fake.fetched("execute"));
}

// --- draft_edit_message with pictures ---

#[tokio::test]
async fn an_edit_can_add_pictures_and_the_preview_lists_them() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    set_page(&h, chat_page());
    let s = h.server();
    let d = attach_dir();
    let pic = attach(&d, "after.png", &png(800, 600));
    let drafted = s
        .draft_edit_message(Parameters(DraftEditMessage {
            attachments: vec![pic],
            ..edit(ALLOWED, "6000", "see you at noon, here is the map")
        }))
        .await
        .unwrap();
    assert!(
        drafted.contains("Files from this computer (1), sent as they are now:"),
        "{drafted}"
    );
    assert!(
        drafted.contains("- after.png (") && drafted.contains("picture, shown in the message)"),
        "{drafted}"
    );
    assert!(!h.fake.fetched("execute"));
    let sent = approve(&h, &s, &drafted).await;
    assert!(sent.starts_with("execute EditMessage {"), "{sent}");
    assert!(sent.contains("name: \"after.png\""), "{sent}");
    assert!(sent.contains("inline: Some((400, 300))"), "{sent}");
    // Pictures alone are enough: the text may be empty.
    let d = attach_dir();
    let pic = attach(&d, "only.png", &png(100, 100));
    let drafted = s
        .draft_edit_message(Parameters(DraftEditMessage {
            attachments: vec![pic],
            ..edit(ALLOWED, "6000", " ")
        }))
        .await
        .unwrap();
    assert!(
        drafted.contains("(no text, only the files below)"),
        "{drafted}"
    );
}

#[tokio::test]
async fn an_edit_refuses_files_that_are_not_pictures_and_a_changed_picture_sends_nothing() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    set_page(&h, chat_page());
    let s = h.server();
    let d = attach_dir();
    let doc = attach(&d, "plan.pdf", b"%PDF not really");
    let err = s
        .draft_edit_message(Parameters(DraftEditMessage {
            attachments: vec![doc],
            ..edit(ALLOWED, "6000", "fixed")
        }))
        .await
        .unwrap_err();
    assert!(err.contains("plan.pdf"), "{err}");
    assert!(err.contains("pictures only"), "{err}");
    assert_eq!(s.drafts().count(), 0);
    // A picture that changes after the draft is never uploaded.
    let pic = attach(&d, "map.png", &png(300, 200));
    let drafted = s
        .draft_edit_message(Parameters(DraftEditMessage {
            attachments: vec![pic.clone()],
            ..edit(ALLOWED, "6000", "fixed")
        }))
        .await
        .unwrap();
    std::fs::write(&pic, png(10, 10)).unwrap();
    let err = s
        .send_draft(Parameters(DraftId {
            draft_id: draft_id_of(&drafted),
        }))
        .await
        .unwrap_err();
    assert!(err.contains("map.png changed or was moved"), "{err}");
    assert!(!h.fake.fetched("execute"), "nothing was sent");
}

#[tokio::test]
async fn an_edit_warns_that_it_removes_the_pictures_of_the_old_message() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    let mut mine = msg(ALLOWED, ME, "the map", 6_000);
    mine.content = r#"<p>the map</p><p><img src="https://eu-api.asm.skype.com/v1/objects/0-weu-d1-aaaaaaaa/views/imgo" itemtype="http://schema.skype.com/AMSImage" width="400" height="300"></p>"#.into();
    set_page(&h, vec![mine]);
    let s = h.server();
    let drafted = s
        .draft_edit_message(Parameters(edit(ALLOWED, "6000", "the new map")))
        .await
        .unwrap();
    assert!(
        drafted.contains("holds 1 picture(s): this edit removes them"),
        "{drafted}"
    );
}
