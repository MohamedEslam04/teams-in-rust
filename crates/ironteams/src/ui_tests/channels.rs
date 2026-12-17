//! Channel posts like Teams (plan 8.4), files attached from the cloud (8.7) and Adaptive Cards
//! (8.8), driven through the real window. The `ChannelStore` and `DriveStore` commands are wired to
//! the engine the way `main.rs` wires them; the engine has no network.

use super::*;
use crate::backend::{ChannelCmd, DriveCmd, ScheduledCmd};
use crate::{ChannelStore, ComposeStore, DriveStore, Replier, SendStore};
use serde_json::json;
use store::{MessageRow, OutboxKind};

const TECH: &str = "19:tech@thread.tacv2";
const TECH_TITLE: &str = "Contoso Ltd. › tech only";

fn row(
    id: &str,
    parent: Option<&str>,
    from: &str,
    name: &str,
    text: &str,
    props: serde_json::Value,
) -> MessageRow {
    let now = teams_proto::time::now_ms();
    let n: i64 = id.parse().unwrap();
    MessageRow {
        id: id.into(),
        conversation_id: TECH.into(),
        parent_id: parent.map(str::to_owned),
        sender_mri: from.into(),
        sender_name: name.into(),
        compose_ms: now - 600_000 + n,
        edited_ms: None,
        deleted: false,
        message_type: "RichText/Html".into(),
        content_html: format!("<p>{text}</p>"),
        client_message_id: None,
        reactions_json: props.to_string(),
    }
}

/// The tech channel with a post that has `replies` replies, and a second post without any.
fn channel_harness(replies: usize) -> Harness {
    channel_harness_with(replies, |_| ())
}

/// [`channel_harness`] with more rows stored before the channel opens.
fn channel_harness_with(replies: usize, more: impl FnOnce(&Store)) -> Harness {
    let store = Store::open_in_memory().unwrap();
    demo::seed(&store, teams_proto::time::now_ms()).unwrap();
    let other = "8:orgid:00000000-0000-0000-0000-000000000003";
    store
        .upsert_message(&row(
            "1000",
            None,
            other,
            "Sara Hassan",
            "Postgres plan",
            json!({"s": "Upgrade plan"}),
        ))
        .unwrap();
    for i in 0..replies {
        store
            .upsert_message(&row(
                &format!("{}", 1001 + i),
                Some("1000"),
                if i % 2 == 0 { demo::ME } else { other },
                if i % 2 == 0 { "Me" } else { "Sara Hassan" },
                &format!("reply number {}", i + 1),
                json!({}),
            ))
            .unwrap();
    }
    store
        .upsert_message(&row(
            "2000",
            None,
            other,
            "Sara Hassan",
            "A quiet post",
            json!({}),
        ))
        .unwrap();
    more(&store);
    let h = Harness::with_store(store);
    h.runner()(Cmd::SelectChannel(TECH.into(), TECH_TITLE.into()));
    h
}

fn wire(h: &Harness) -> Log {
    let log = Log::default();
    let run = h.runner();
    let l = log.clone();
    h.app.global::<ChannelStore>().on_command(move |name, arg| {
        l.borrow_mut()
            .push(format!("{name} {}", arg.replace('\t', " | ")));
        if let Some(c) = ChannelCmd::parse(&name, &arg) {
            run(Cmd::Channels(c));
        }
    });
    log
}

fn cs(app: &AppWindow) -> ChannelStore<'_> {
    app.global::<ChannelStore>()
}

fn post_ids(app: &AppWindow) -> Vec<String> {
    cs(app)
        .get_posts()
        .iter()
        .map(|p| p.post.id.to_string())
        .collect()
}

/// The texts of the replies in the thread panel.
fn thread_texts(app: &AppWindow) -> Vec<String> {
    cs(app)
        .get_thread_replies()
        .iter()
        .map(|m| m.plain.to_string())
        .collect()
}

/// The Reply field under each post card, top to bottom.
fn reply_fields(app: &AppWindow) -> Vec<ElementHandle> {
    let mut v: Vec<_> = ElementHandle::find_by_element_id(app, "PostCard::reply-field").collect();
    v.sort_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
    v
}

fn thread_panel(app: &AppWindow) -> Option<ElementHandle> {
    ElementHandle::find_by_element_type_name(app, "ThreadPanel").next()
}

/// The text box of the thread panel's composer (the chat's `Composer` in its `thread-box` mode).
fn thread_input(app: &AppWindow) -> Option<ElementHandle> {
    let panel = thread_panel(app)?;
    let (left, right) = (
        panel.absolute_position().x,
        panel.absolute_position().x + panel.size().width,
    );
    ElementHandle::find_by_element_id(app, "Composer::composer-input").find(|e| {
        let x = e.absolute_position().x;
        x >= left && x < right
    })
}

/// Left, top, right and bottom edges of an element.
fn edges(e: &ElementHandle) -> (f32, f32, f32, f32) {
    let (p, s) = (e.absolute_position(), e.size());
    (p.x, p.y, p.x + s.width, p.y + s.height)
}

fn rows_in(e: &ElementHandle) -> usize {
    e.query_descendants()
        .match_type_name("MessageRow")
        .find_all()
        .len()
}

/// Lets the thread panel slide in.
fn settle() {
    for ms in [16, 16, 250, 16] {
        testing::mock_elapsed_time(std::time::Duration::from_millis(ms));
    }
}
fn first(app: &AppWindow, label: &str) -> ElementHandle {
    find_label(app, label)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("an element labelled {label:?}"))
}

// ---- the Teams page and opening a channel --------------------------------------------------

/// The Teams page never shows a chat: with a chat open it asks for a channel, and once a
/// channel was open it opens that channel again.
#[test]
fn the_teams_page_opens_the_last_channel_or_asks_for_one_never_a_chat() {
    let h = Harness::new();
    let opened = Log::default();
    {
        let (l, run) = (opened.clone(), h.runner());
        h.app.on_select_channel(move |id, title| {
            l.borrow_mut().push(format!("{id} {title}"));
            run(Cmd::SelectChannel(id.into(), title.into()));
        });
    }
    let composer_shown = |app: &AppWindow| {
        ElementHandle::find_by_element_id(app, "Composer::composer-input")
            .next()
            .is_some()
    };
    h.select(NOTES);
    assert!(composer_shown(&h.app));
    h.app.invoke_navigate("teams".into());
    assert!(
        !find_label(&h.app, "Pick a channel").is_empty(),
        "no channel was open yet: the pane asks for one"
    );
    assert!(
        !composer_shown(&h.app),
        "the chat is not shown on the Teams page"
    );
    assert!(opened.borrow().is_empty());

    // A channel opened from the Teams list...
    h.runner()(Cmd::SelectChannel(TECH.into(), TECH_TITLE.into()));
    assert!(find_label(&h.app, "Pick a channel").is_empty());
    // ...opens again when Teams is picked after a chat.
    h.app.invoke_navigate("chat".into());
    h.select(NOTES);
    assert!(composer_shown(&h.app), "the Chat page shows the chat");
    h.app.invoke_navigate("teams".into());
    assert_eq!(*opened.borrow(), vec![format!("{TECH} {TECH_TITLE}")]);
    assert_eq!(h.app.get_current_id(), TECH);
    assert!(find_label(&h.app, "Pick a channel").is_empty());
}

/// A channel's header reads "Team › Channel" however it was opened: with the plain name (the
/// restored last channel has no title), with no title (the chat list) or while it is already open.
#[test]
fn a_channel_header_always_reads_team_then_channel() {
    let h = Harness::new();
    h.runner()(Cmd::SelectChannel(TECH.into(), "tech only".into()));
    assert_eq!(h.app.get_current_title(), TECH_TITLE);
    assert_eq!(h.app.get_last_channel_title(), TECH_TITLE);
    h.select(NOTES);
    h.select(TECH);
    assert_eq!(h.app.get_current_title(), TECH_TITLE);
    h.select(NOTES);
    h.runner()(Cmd::SelectChannel(TECH.into(), String::new()));
    assert_eq!(h.app.get_current_title(), TECH_TITLE);
    // Already open as a plain chat row, then picked from the Teams page.
    h.select(NOTES);
    h.select(TECH);
    h.runner()(Cmd::SelectChannel(TECH.into(), TECH_TITLE.into()));
    assert_eq!(h.app.get_current_title(), TECH_TITLE);
}

/// A channel opened on the Teams page does not replace the chat of the Chat page: Chat goes back
/// to the last chat, Teams to the last channel.
#[test]
fn chat_and_teams_each_return_to_their_own_last_conversation() {
    let h = Harness::new();
    {
        let run = h.runner();
        h.app
            .on_select_channel(move |id, title| run(Cmd::SelectChannel(id.into(), title.into())));
    }
    h.select(NOTES);
    assert_eq!(h.app.get_last_chat_id(), NOTES);
    h.app.invoke_navigate("teams".into());
    h.runner()(Cmd::SelectChannel(TECH.into(), TECH_TITLE.into()));
    assert_eq!(h.app.get_current_id(), TECH);
    assert_eq!(h.app.get_last_channel_id(), TECH);
    assert_eq!(
        h.app.get_last_chat_id(),
        NOTES,
        "a channel opened on the Teams page is not the last chat"
    );

    h.app.invoke_navigate("chat".into());
    assert_eq!(h.app.get_current_id(), NOTES, "Chat shows the last chat");
    h.app.invoke_navigate("teams".into());
    assert_eq!(h.app.get_current_id(), TECH, "Teams shows the last channel");
    // The window state remembers the chat, not the channel, as the open chat.
    let mut s = session::window_state::WindowState::default();
    crate::window_state::remember_open_chat(&h.app, &mut s);
    assert_eq!(s.active_view().last_chat.as_deref(), Some(NOTES));
    assert_eq!(s.active_view().last_channel.as_deref(), Some(TECH));

    // A channel opened from the chat list on the Chat page is that page's last chat.
    h.app.invoke_navigate("chat".into());
    h.runner()(Cmd::SelectChannel(TECH.into(), TECH_TITLE.into()));
    assert_eq!(h.app.get_last_chat_id(), TECH);
    h.app.invoke_navigate("teams".into());
    h.app.invoke_navigate("chat".into());
    assert_eq!(h.app.get_current_id(), TECH);
}

/// Opening a channel shows its header and the posts the store has at once, with a loading line
/// while the newest page is read; the line goes when the read ends (here it fails: no network).
#[test]
fn a_channel_shows_its_cached_posts_at_once_and_a_loading_line_while_it_reads() {
    let h = channel_harness(0);
    assert_eq!(h.app.get_current_id(), TECH);
    assert!(h.app.get_current_is_channel());
    assert_eq!(post_ids(&h.app), ["1000", "2000"]);
    assert!(
        !h.app.get_loading_latest(),
        "the line is gone once the read ended"
    );
    h.app.set_loading_latest(true);
    testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    assert!(!find_label(&h.app, "Loading new posts…").is_empty());
}

// ---- 8.4 posts ---------------------------------------------------------------------------

/// A channel opens at its newest post at the bottom, as in Teams (and as a chat opens), not at
/// the oldest one.
#[test]
fn a_channel_opens_at_its_newest_post() {
    let store = Store::open_in_memory().unwrap();
    demo::seed(&store, teams_proto::time::now_ms()).unwrap();
    for i in 0..30 {
        store
            .upsert_message(&row(
                &format!("{}", 3000 + i),
                None,
                &format!("8:orgid:00000000-0000-0000-0000-0000000001{i:02}"),
                &format!("Poster {i}"),
                &format!("post number {i}"),
                json!({}),
            ))
            .unwrap();
    }
    let h = Harness::with_store(store);
    h.runner()(Cmd::SelectChannel(TECH.into(), TECH_TITLE.into()));
    for ms in [16, 16, 200, 16] {
        testing::mock_elapsed_time(std::time::Duration::from_millis(ms));
    }
    let posts = ElementHandle::find_by_element_type_name(&h.app, "ChannelPosts")
        .next()
        .expect("the Posts tab");
    let (top, bottom) = (
        posts.absolute_position().y,
        posts.absolute_position().y + posts.size().height,
    );
    let on_screen = |name: &str| {
        posts
            .query_descendants()
            .match_accessible_label(format!("Open profile of {name}"))
            .find_all()
            .iter()
            .any(|e| {
                let y = e.absolute_position().y;
                y >= top && y < bottom
            })
    };
    assert!(on_screen("Poster 29"), "the newest post shows");
    assert!(!on_screen("Poster 0"), "the oldest is scrolled away above");
}

const SARA: &str = "8:orgid:00000000-0000-0000-0000-000000000003";
const OMAR: &str = "8:orgid:00000000-0000-0000-0000-000000000004";

/// A post with two replies, the first from Sara and the second from `second`. When that is Sara
/// too, the second is a grouped message (`show_header` is false before the card sets it).
fn grouped_replies_harness(second: (&str, &str)) -> Harness {
    let store = Store::open_in_memory().unwrap();
    demo::seed(&store, teams_proto::time::now_ms()).unwrap();
    let rows = [
        ("1000", None, SARA, "Sara Hassan", "A post"),
        ("1001", Some("1000"), SARA, "Sara Hassan", "first reply"),
        ("1002", Some("1000"), second.0, second.1, "second reply"),
    ];
    for (id, parent, from, name, text) in rows {
        store
            .upsert_message(&row(id, parent, from, name, text, json!({})))
            .unwrap();
    }
    Harness::with_store(store)
}

/// Whether each reply in the thread panel carries its sender's photo (the panel opens on post
/// 1000, the replies' post: replies are no longer drawn on the card).
fn reply_has_avatar(h: &Harness) -> Vec<bool> {
    h.runner()(Cmd::Channels(ChannelCmd::Thread("1000".into())));
    cs(&h.app)
        .get_thread_replies()
        .iter()
        .map(|m| m.has_avatar)
        .collect()
}

#[test]
fn a_second_reply_in_a_row_from_the_same_person_shows_their_photo_on_the_card() {
    let h = grouped_replies_harness((SARA, "Sara Hassan"));
    h.engine
        .test_set_avatar(SARA, crate::data::Pixels::new(4, 4));
    h.runner()(Cmd::SelectChannel(TECH.into(), TECH_TITLE.into()));
    assert_eq!(
        reply_has_avatar(&h),
        vec![true, true],
        "both of Sara's replies in a row carry her photo"
    );
}

#[test]
fn people_the_service_sends_the_same_picture_for_show_initials_not_that_picture() {
    let h = grouped_replies_harness((OMAR, "Omar Aziz"));
    h.engine
        .test_set_avatar(SARA, crate::data::Pixels::new(4, 4));
    h.engine
        .test_set_avatar(OMAR, crate::data::Pixels::new(4, 4));
    h.runner()(Cmd::SelectChannel(TECH.into(), TECH_TITLE.into()));
    assert_eq!(reply_has_avatar(&h), vec![true, true]);

    // The same bytes arrive for two different people: that is the "no photo" picture.
    let silhouette = b"the generic grey person";
    assert!(
        h.engine.is_photo(SARA, silhouette),
        "one sighting is a photo"
    );
    assert!(
        !h.engine.is_photo(OMAR, silhouette),
        "the second makes it the placeholder"
    );
    h.runner()(Cmd::SelectChannel(TECH.into(), TECH_TITLE.into()));
    assert_eq!(
        reply_has_avatar(&h),
        vec![false, false],
        "both show their initials"
    );

    // A picture of its own is still a photo.
    assert!(h.engine.is_photo(SARA, b"a real photo of her"));
}

#[test]
fn a_post_card_folds_its_replies_into_a_summary_with_no_reply_rows() {
    let h = channel_harness(3);
    assert!(h.app.get_current_is_channel());
    assert_eq!(
        post_ids(&h.app),
        vec!["1000", "2000"],
        "two posts, oldest first"
    );
    let p = cs(&h.app).get_posts().row_data(0).unwrap();
    assert_eq!(p.post.subject, "Upgrade plan");
    assert_eq!(p.reply_count, 3);
    // The newest reply's writer first, each once.
    let names: Vec<String> = p.repliers.iter().map(|r| r.name.to_string()).collect();
    assert_eq!(names, ["Me", "Sara Hassan"]);
    assert!(!find_label(&h.app, "3 replies from Me and Sara Hassan").is_empty());
    assert_eq!(
        rows(&h.app).len(),
        2,
        "the two posts, and none of the replies"
    );
    let quiet = cs(&h.app).get_posts().row_data(1).unwrap();
    assert_eq!(quiet.reply_count, 0);
    // Every card has the Reply field under it.
    assert_eq!(reply_fields(&h.app).len(), 2);
}

#[test]
fn the_replies_summary_names_two_people_then_others() {
    let h = channel_harness(0);
    let people = |names: &[&str]| -> ModelRc<Replier> {
        ModelRc::new(VecModel::from(
            names
                .iter()
                .map(|n| Replier {
                    name: (*n).into(),
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
        ))
    };
    let s = cs(&h.app);
    assert_eq!(
        s.invoke_replies_summary(1, people(&["A"])),
        "1 reply from A"
    );
    assert_eq!(
        s.invoke_replies_summary(4, people(&["A"])),
        "4 replies from A"
    );
    assert_eq!(
        s.invoke_replies_summary(2, people(&["A", "B"])),
        "2 replies from A and B"
    );
    assert_eq!(
        s.invoke_replies_summary(5, people(&["A", "B", "C"])),
        "5 replies from A, B and others"
    );
}

#[test]
fn the_summary_opens_the_thread_panel_with_the_post_and_its_replies() {
    let h = channel_harness(3);
    let log = wire(&h);
    click(&first(&h.app, "3 replies from Me and Sara Hassan"));
    assert_eq!(*log.borrow(), vec!["thread 1000"]);
    let s = cs(&h.app);
    assert_eq!(s.get_thread_id(), "1000");
    assert_eq!(s.get_thread_post().id, "1000");
    assert_eq!(
        thread_texts(&h.app),
        ["reply number 1", "reply number 2", "reply number 3"]
    );
    settle();
    let panel = thread_panel(&h.app).expect("the thread panel");
    let posts = ElementHandle::find_by_element_type_name(&h.app, "ChannelPosts")
        .next()
        .expect("the Posts tab");
    let right = posts.absolute_position().x + posts.size().width;
    let (x, w) = (panel.absolute_position().x, panel.size().width);
    assert!(
        (x + w - right).abs() < 2.0 && (w == posts.size().width || (400.0..=480.0).contains(&w)),
        "slid in at the right edge: x {x}, width {w}, posts end at {right}"
    );
    // The post at the top, then its replies as rows.
    assert_eq!(rows_in(&panel), 4, "the post and three replies");
    assert!(
        !panel
            .query_descendants()
            .match_accessible_label("3 replies")
            .find_all()
            .is_empty(),
        "the divider counts the replies"
    );
    // The posts stay on screen beside it.
    assert_eq!(post_ids(&h.app), ["1000", "2000"]);
}

#[test]
fn escape_and_the_close_button_close_the_thread_panel() {
    let h = channel_harness(2);
    let log = wire(&h);
    click(&reply_fields(&h.app)[0]);
    settle();
    assert!(thread_panel(&h.app).is_some());
    key(&h.app, Key::Escape, true);
    key(&h.app, Key::Escape, false);
    assert_eq!(cs(&h.app).get_thread_id(), "");
    assert!(thread_panel(&h.app).is_none());
    assert_eq!(*log.borrow(), vec!["thread 1000", "close-thread "]);

    click(&first(&h.app, "2 replies from Sara Hassan and Me"));
    settle();
    click(&first(&h.app, "Close thread"));
    assert_eq!(cs(&h.app).get_thread_id(), "");
    assert_eq!(log.borrow().last().unwrap(), "close-thread ");
}

#[test]
fn a_reply_from_the_panel_goes_into_the_thread_and_updates_the_summary() {
    let h = channel_harness(1);
    let log = wire(&h);
    // The Reply field under the first post opens its thread with the cursor in the composer: the
    // chat's composer, keeping its own draft (the channel's composer draft is not touched).
    h.app.set_draft("my post draft".into());
    click(&reply_fields(&h.app)[0]);
    assert_eq!(cs(&h.app).get_thread_id(), "1000");
    assert!(thread_input(&h.app).is_some(), "the panel's composer");
    settle();
    type_text(&h.app, "ship it");
    assert_eq!(cs(&h.app).get_thread_text(), "ship it");
    assert_eq!(h.app.get_draft(), "my post draft");
    // Shift+Enter starts a new line, Enter sends.
    key(&h.app, Key::Shift, true);
    enter(&h.app);
    key(&h.app, Key::Shift, false);
    assert_eq!(cs(&h.app).get_thread_text(), "ship it\n");
    key(&h.app, Key::Backspace, true);
    key(&h.app, Key::Backspace, false);
    enter(&h.app);
    assert_eq!(
        *log.borrow(),
        vec!["thread 1000", "reply 1000 |  | ship it"]
    );
    assert_eq!(cs(&h.app).get_thread_text(), "", "the composer empties");
    assert_eq!(
        h.app.get_draft(),
        "my post draft",
        "the channel's draft stays"
    );
    // The reply waits in the outbox: it shows in the panel and counts in the summary.
    let texts = thread_texts(&h.app);
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert!(texts[1].contains("ship it"));
    assert!(cs(&h.app).get_thread_replies().row_data(1).unwrap().pending);
    assert_eq!(cs(&h.app).get_posts().row_data(0).unwrap().reply_count, 2);
}

/// A mention picked in the thread panel's composer (its own mention box) goes into the reply as a
/// mention span and property; the open channel's composer never sends it.
#[test]
fn a_mention_picked_in_the_thread_box_goes_into_the_reply() {
    use crate::backend::PeopleCmd;
    use teams_proto::mentions::parse_mentions;
    let sara = "8:orgid:00000000-0000-0000-0000-000000000003";
    let h = channel_harness(0);
    let _log = wire(&h);
    let run = h.runner();
    run(Cmd::People(PeopleCmd::MentionQuery(format!(
        "thread\t{TECH}\tsa"
    ))));
    // A channel's people come from the directory search, which needs the network.
    h.engine.test_offer_mention(sara, "Sara Hassan");
    run(Cmd::People(PeopleCmd::MentionPick(format!(
        "thread\t{sara}"
    ))));
    let (composer, thread) = h.engine.test_picked("thread");
    assert!(
        composer.is_empty(),
        "the channel's composer got {composer:?}"
    );
    assert_eq!(thread, vec!["Sara Hassan"]);
    run(Cmd::Channels(ChannelCmd::Reply(
        "1000".into(),
        String::new(),
        "@Sara Hassan have a look".into(),
    )));
    // A thread reply is queued for the post's thread (`<channel>;messageid=<root>`).
    let thread = format!("{TECH};messageid=1000");
    let queued = h.engine.test_store(|s| s.outbox_for(&thread).unwrap());
    assert_eq!(queued.len(), 1);
    let item = &queued[0];
    assert!(item.html.contains(">Sara Hassan</span>"), "{}", item.html);
    assert!(item.html.contains("have a look"));
    let ms = parse_mentions(Some(&json!({"mentions": item.mentions.clone().unwrap()})));
    assert_eq!(ms.len(), 1);
    assert_eq!(ms[0].mri, sara);
    assert_eq!(
        h.engine.test_take_box_mentions("thread"),
        0,
        "used up by the reply"
    );
}

/// The open thread panel is a column of its own beside the posts, as in Teams: the posts list
/// ends where the panel starts (nothing of it is under the panel), its cards re-flow to the
/// narrower width, and closing the panel gives the width back.
#[test]
fn the_thread_panel_sits_beside_the_posts_and_closing_it_gives_the_width_back() {
    let h = channel_harness(3);
    // Wide enough for the side by side layout (below 760 px the panel takes the whole tab).
    h.app.window().set_size(LogicalSize::new(1600., 900.));
    let _log = wire(&h);
    let full = posts_list(&h.app).size().width;
    click(&first(&h.app, "3 replies from Me and Sara Hassan"));
    settle();
    let panel = thread_panel(&h.app).expect("the thread panel");
    let (panel_left, ..) = edges(&panel);
    let (_, _, list_right, _) = edges(&posts_list(&h.app));
    assert!(
        list_right <= panel_left + 0.5,
        "the posts end at the panel: posts end at {list_right}, panel starts at {panel_left}"
    );
    assert!(posts_list(&h.app).size().width < full - 300.);
    let cards = post_cards(&h.app);
    assert_eq!(cards.len(), 2);
    for card in &cards {
        let (_, _, right, _) = edges(card);
        assert!(
            right <= panel_left + 0.5,
            "a card under the panel: ends at {right}"
        );
    }
    // The panel's own composer fits it.
    let (l, _, r, _) = edges(&thread_input(&h.app).expect("the panel's composer"));
    assert!(l >= panel_left && r <= panel_left + panel.size().width + 0.5);

    click(&first(&h.app, "Close thread"));
    settle();
    assert!(thread_panel(&h.app).is_none());
    assert!(
        (posts_list(&h.app).size().width - full).abs() < 0.5,
        "the posts take the whole tab again"
    );
}

/// "@sa" in the thread panel's composer suggests the channel's people in a picker that opens
/// above the box, inside the panel; Enter picks Sara and the next Enter queues the reply in the
/// post's thread (`<channel>;messageid=<root>`) with her mention.
#[test]
fn a_mention_typed_in_the_thread_composer_is_picked_and_sent_into_the_thread() {
    use crate::PeopleStore;
    use crate::backend::PeopleCmd;
    use teams_proto::mentions::parse_mentions;
    let h = channel_harness(0);
    let log = wire(&h);
    let people = Log::default();
    {
        let run = h.runner();
        let l = people.clone();
        h.app.global::<PeopleStore>().on_command(move |name, arg| {
            l.borrow_mut()
                .push(format!("{name} {}", arg.replace('\t', " | ")));
            if let Some(c) = PeopleCmd::parse(&name, &arg) {
                run(Cmd::People(c));
            }
        });
    }
    click(&reply_fields(&h.app)[0]);
    settle();
    let input = thread_input(&h.app).expect("the panel's composer");
    click(&input);
    type_text(&h.app, "@sa");
    // The box asks in its own mention box, for the channel's people.
    assert_eq!(
        people.borrow().last().unwrap(),
        &format!("mention-query thread | {TECH} | sa")
    );
    // A channel's people come from the directory search, which needs the network: Sara is
    // offered as its answer would offer her.
    h.engine.test_offer_mention(SARA, "Sara Hassan");
    h.app
        .global::<PeopleStore>()
        .set_mention_items(ModelRc::new(VecModel::from(vec![crate::PersonItem {
            id: SARA.into(),
            name: "Sara Hassan".into(),
            ..Default::default()
        }])));
    let names: Vec<String> = h
        .app
        .global::<PeopleStore>()
        .get_mention_items()
        .iter()
        .map(|p| p.name.to_string())
        .collect();
    assert_eq!(names, ["Sara Hassan"]);
    let panel = thread_panel(&h.app).unwrap();
    let pickers = panel
        .query_descendants()
        .match_accessible_label("Mention")
        .find_all();
    assert_eq!(pickers.len(), 1, "the picker is the panel's");
    let (pl, pt, pr, pb) = edges(&panel);
    let (l, t, r, b) = edges(&pickers[0]);
    let (_, input_top, ..) = edges(&input);
    assert!(
        l >= pl && r <= pr + 0.5 && t >= pt && b <= input_top,
        "the picker {:?} sits above the box (top {input_top}) inside the panel {:?}",
        (l, t, r, b),
        (pl, pt, pr, pb)
    );

    enter(&h.app);
    assert_eq!(cs(&h.app).get_thread_text(), "@Sara Hassan ");
    type_text(&h.app, "have a look");
    enter(&h.app);
    assert_eq!(
        log.borrow().last().unwrap(),
        "reply 1000 |  | @Sara Hassan have a look"
    );
    let thread = format!("{TECH};messageid=1000");
    let queued = h.engine.test_store(|s| s.outbox_for(&thread).unwrap());
    assert_eq!(queued.len(), 1, "queued for the post's thread");
    let item = &queued[0];
    assert!(item.html.contains(">Sara Hassan</span>"), "{}", item.html);
    let ms = parse_mentions(Some(&json!({"mentions": item.mentions.clone().unwrap()})));
    assert_eq!(ms.len(), 1);
    assert_eq!(ms[0].mri, SARA);
    // Nothing went to the channel itself.
    assert!(
        h.engine
            .test_store(|s| s.outbox_for(TECH).unwrap())
            .is_empty()
    );
}

// ---- the thread panel's composer: everything the chat's box has, for the thread ------------

/// The chat of the thread panel's box for the first post: its thread.
const THREAD: &str = "19:tech@thread.tacv2;messageid=1000";

/// `ComposeStore.choose` goes to the engine, as `ui::popout::install` wires it.
fn wire_compose(h: &Harness) {
    let run = h.runner();
    h.app
        .global::<ComposeStore>()
        .on_choose(move |which, conv| {
            let to = (which != "main" && !conv.is_empty()).then(|| conv.to_string());
            run(Cmd::ComposeTo(to));
        });
}

/// `SendStore` commands (Schedule) go to the engine, as `main.rs` wires them.
fn wire_send(h: &Harness) {
    let run = h.runner();
    h.app.global::<SendStore>().on_command(move |name, arg| {
        if let Some(c) = ScheduledCmd::parse(&name, &arg) {
            run(Cmd::Scheduled(c));
        }
    });
}

/// The first post's thread open, with its box used (the box in use).
fn use_thread_box(h: &Harness) {
    click(&reply_fields(&h.app)[0]);
    settle();
    click(&thread_input(&h.app).expect("the panel's composer"));
    settle();
}

fn queued(h: &Harness, conv: &str) -> Vec<store::OutboxItem> {
    h.engine.test_store(|s| s.outbox_for(conv).unwrap())
}

/// Descendants of the thread panel of a type.
fn in_panel(app: &AppWindow, type_name: &str) -> usize {
    thread_panel(app)
        .expect("the thread panel")
        .query_descendants()
        .match_type_name(type_name)
        .find_all()
        .len()
}

/// The panel's pending replies go (their files sit in the cache).
fn discard_thread_pending(h: &Harness) {
    let run = h.runner();
    let ids: Vec<String> = cs(&h.app)
        .get_thread_replies()
        .iter()
        .filter(|m| m.pending || m.failed)
        .map(|m| m.id.to_string())
        .collect();
    for id in ids {
        run(Cmd::DiscardSend(id));
    }
}

/// The panel's box has the chat box's whole toolbar, inside the panel (GIF and Loop fold into
/// "…" at its width); used, it is the box in use and the engine writes to the thread; closing
/// the panel gives the keys back to the open chat's box.
#[test]
fn the_thread_box_has_the_full_toolbar_and_is_the_box_in_use_while_used() {
    let h = channel_harness(1);
    let _log = wire(&h);
    wire_compose(&h);
    use_thread_box(&h);
    assert_eq!(h.app.global::<ComposeStore>().get_in_use(), "thread");
    assert_eq!(h.engine.compose_to_for_test().as_deref(), Some(THREAD));

    let (pl, _, pr, _) = edges(&thread_panel(&h.app).unwrap());
    for name in [
        "Show formatting options",
        "Attach file",
        "Record a voice message (Ctrl+Shift+R)",
        "Send",
        "Send options",
    ] {
        let b = ElementHandle::find_by_accessible_label(&h.app, name)
            .find(|e| edges(e).0 >= pl)
            .unwrap_or_else(|| panic!("{name:?} in the thread panel"));
        let (l, _, r, _) = edges(&b);
        assert!(
            l >= pl && r <= pr + 0.5,
            "{name:?} at {l}..{r} is inside the panel {pl}..{pr}"
        );
    }
    assert!(
        ElementHandle::find_by_accessible_label(&h.app, "GIF").all(|e| edges(&e).0 < pl),
        "GIF is in the panel's \"…\" menu"
    );

    click(&first(&h.app, "Close thread"));
    assert_eq!(h.app.global::<ComposeStore>().get_in_use(), "main");
    assert_eq!(h.engine.compose_to_for_test(), None);
}

/// A file attached in the panel's box is its chip (in the panel), and Send queues it in the
/// thread's outbox before the reply. The channel's own box keeps its chip and draft.
#[test]
fn a_file_attached_in_the_thread_box_is_queued_in_the_thread_with_the_reply() {
    let h = channel_harness(0);
    let log = wire(&h);
    wire_compose(&h);
    // The channel's box ("Post in channel") has a draft and a chip of its own.
    h.app.set_draft("my post draft".into());
    h.rt.block_on(h.engine.add_attachment("post.txt".into(), b"post".to_vec()))
        .unwrap();
    use_thread_box(&h);
    h.rt.block_on(
        h.engine
            .add_attachment("report.txt".into(), b"numbers".to_vec()),
    )
    .unwrap();
    assert_eq!(h.engine.test_chips(THREAD), ["report.txt"]);
    assert_eq!(in_panel(&h.app, "ComposerAttachments"), 1, "its chip shows");

    type_text(&h.app, "numbers attached");
    enter(&h.app);
    assert_eq!(
        log.borrow().last().unwrap(),
        "reply 1000 |  | numbers attached"
    );
    let q = queued(&h, THREAD);
    assert_eq!(q.len(), 2, "the file, then the reply");
    let file = q
        .iter()
        .find(|i| i.kind == OutboxKind::File)
        .expect("a file");
    assert!(
        file.payload_path
            .as_deref()
            .is_some_and(|p| p.ends_with("report.txt")),
        "{:?}",
        file.payload_path
    );
    let text = q
        .iter()
        .find(|i| i.kind == OutboxKind::Text)
        .expect("a text");
    assert!(text.html.contains("numbers attached"), "{}", text.html);
    assert!(h.engine.test_chips(THREAD).is_empty(), "used up");
    assert_eq!(in_panel(&h.app, "ComposerAttachments"), 0);

    assert_eq!(h.engine.test_chips(TECH), ["post.txt"]);
    assert_eq!(h.app.get_draft(), "my post draft");
    assert!(queued(&h, TECH).is_empty(), "nothing went to the channel");
    discard_thread_pending(&h);
}

/// An image added while the panel's box is in use goes into its text at the cursor, and Send
/// puts it in the thread's reply, with the typed text.
#[test]
fn an_image_added_in_the_thread_box_goes_into_the_thread_reply() {
    let h = channel_harness(0);
    let _log = wire(&h);
    wire_compose(&h);
    h.app.set_draft("my post draft".into());
    use_thread_box(&h);
    type_text(&h.app, "look");
    settle();
    let (png, _) = sample_files("thread");
    h.runner()(Cmd::AddFile(png));
    settle();
    let shown = crate::support::inline_images::readable(&cs(&h.app).get_thread_text());
    assert!(
        shown.starts_with("look\n🖼"),
        "in the panel's text: {shown:?}"
    );
    assert_eq!(inline_images(&h.app), 1);
    assert_eq!(h.app.get_draft(), "my post draft");

    enter(&h.app);
    let q = queued(&h, THREAD);
    assert_eq!(q.len(), 1, "one reply holds the text and the image");
    assert_eq!(q[0].kind, OutboxKind::Images);
    assert!(q[0].html.contains("look"), "{}", q[0].html);
    assert_eq!(cs(&h.app).get_thread_text(), "");
    assert!(h.engine.test_chips(THREAD).is_empty());
    assert_eq!(h.app.get_draft(), "my post draft");
    assert!(queued(&h, TECH).is_empty());
    discard_thread_pending(&h);
}

/// Urgent chosen in the panel's box goes with the thread reply and is used up by it.
#[test]
fn the_importance_chosen_in_the_thread_box_goes_with_the_reply() {
    let h = channel_harness(0);
    let log = wire(&h);
    use_thread_box(&h);
    cs(&h.app).set_thread_urgent(true);
    assert_eq!(in_panel(&h.app, "ImportanceTag"), 1);
    type_text(&h.app, "now please");
    enter(&h.app);
    assert_eq!(
        log.borrow().last().unwrap(),
        "reply 1000 | urgent | now please"
    );
    let q = queued(&h, THREAD);
    assert_eq!(q.len(), 1);
    assert_eq!(q[0].importance, "urgent");
    assert!(!cs(&h.app).get_thread_urgent(), "used up by the send");

    cs(&h.app).set_thread_important(true);
    type_text(&h.app, "soon");
    enter(&h.app);
    let q = queued(&h, THREAD);
    assert_eq!(q.len(), 2);
    let soon = q.iter().find(|i| i.html.contains("soon")).expect("soon");
    assert_eq!(soon.importance, "high");
}

/// A send time chosen in the panel's box schedules the reply for the thread (its draft is the
/// thread's `<channel>;messageid=<root>`); nothing is queued and the channel's box is untouched.
#[test]
fn a_scheduled_thread_reply_keeps_the_thread_as_its_target() {
    let h = channel_harness(0);
    let _log = wire(&h);
    wire_compose(&h);
    wire_send(&h);
    h.app.set_draft("my post draft".into());
    use_thread_box(&h);
    let at = teams_proto::time::now_ms() + 3_600_000;
    let send = h.app.global::<SendStore>();
    send.set_schedule_at(at.to_string().into());
    send.set_schedule_label("Tomorrow".into());
    assert_eq!(in_panel(&h.app, "ScheduleBanner"), 1);
    type_text(&h.app, "later then");
    enter(&h.app);
    let scheduled = h.engine.test_scheduled();
    assert_eq!(scheduled.len(), 1);
    assert_eq!(scheduled[0].conversation_id, THREAD);
    assert_eq!(scheduled[0].send_at_ms, at);
    assert!(scheduled[0].html.contains("later then"));
    assert_eq!(cs(&h.app).get_thread_text(), "");
    assert!(queued(&h, THREAD).is_empty(), "scheduled, not sent");
    assert_eq!(h.app.get_draft(), "my post draft");

    // A time chosen for one box is never the other's: the box in use changing drops it.
    send.set_schedule_at(at.to_string().into());
    h.runner()(Cmd::ComposeTo(None));
    assert_eq!(send.get_schedule_at(), "");
}

/// A voice message recorded in the panel's box is queued in the thread. A reply chosen in the
/// channel's own box stays there: the recording does not take it.
#[test]
fn a_voice_message_recorded_in_the_thread_box_is_queued_in_the_thread() {
    let h = channel_harness(0);
    let _log = wire(&h);
    wire_compose(&h);
    h.runner()(Cmd::Reply("2000".into()));
    use_thread_box(&h);
    h.rt.block_on(async { h.engine.test_send_recording(b"not really m4a") })
        .unwrap();
    let q = queued(&h, THREAD);
    assert_eq!(q.len(), 1);
    assert_eq!(q[0].kind, OutboxKind::Voice);
    assert_eq!(q[0].reply_to, None, "no quote of the channel box's reply");
    assert_eq!(h.engine.reply_target_id().as_deref(), Some("2000"));
    assert!(queued(&h, TECH).is_empty());
    discard_thread_pending(&h);
}

/// The panel's box's chips belong to its thread: closing the panel drops them (as it drops its
/// text) and leaves the channel's box's chips alone.
#[test]
fn closing_the_thread_drops_its_chips_and_keeps_the_channel_boxs() {
    let h = channel_harness(0);
    let _log = wire(&h);
    wire_compose(&h);
    h.rt.block_on(h.engine.add_attachment("post.txt".into(), b"post".to_vec()))
        .unwrap();
    use_thread_box(&h);
    h.rt.block_on(
        h.engine
            .add_attachment("reply.txt".into(), b"reply".to_vec()),
    )
    .unwrap();
    click(&first(&h.app, "Close thread"));
    assert!(h.engine.test_chips(THREAD).is_empty());
    assert_eq!(h.engine.test_chips(TECH), ["post.txt"]);
    assert_eq!(h.engine.compose_to_for_test(), None);
}

/// Every reply in the thread panel fits the panel: a long unbroken address wraps, a long right to
/// left text wraps, and a file card with a long name shrinks to it. One wide reply used to make
/// every row wider than the panel, cut off at its right edge.
#[test]
fn long_replies_and_files_stay_inside_the_thread_panel() {
    let url = format!("https://example.com/{}", "averylongpathsegment".repeat(20));
    let arabic = "مرحبا بكم جميعا في هذه القناة ".repeat(12);
    let file = format!("{}.xlsx", "Quarterly numbers for the whole team ".repeat(4));
    let store = Store::open_in_memory().unwrap();
    demo::seed(&store, teams_proto::time::now_ms()).unwrap();
    let attached = json!({"f": [{
        "name": file,
        "type": "xlsx",
        "url": "https://contoso.sharepoint.com/f.xlsx",
    }]});
    let rows = [
        ("1000", None, "A post", json!({})),
        ("1001", Some("1000"), url.as_str(), json!({})),
        ("1002", Some("1000"), arabic.as_str(), json!({})),
        ("1003", Some("1000"), "the file", attached),
    ];
    for (id, parent, text, props) in rows {
        store
            .upsert_message(&row(id, parent, SARA, "Sara Hassan", text, props))
            .unwrap();
    }
    let h = Harness::with_store(store);
    // Side by side: the posts' own bubbles are left of the panel.
    h.app.window().set_size(LogicalSize::new(1600., 900.));
    h.runner()(Cmd::SelectChannel(TECH.into(), TECH_TITLE.into()));
    let _log = wire(&h);
    cs(&h.app).invoke_open_thread("1000".into(), false);
    assert_eq!(thread_texts(&h.app).len(), 3);
    settle();

    let panel = thread_panel(&h.app).expect("the thread panel");
    let (left, _, right, _) = edges(&panel);
    assert_eq!(rows_in(&panel), 4, "the post and three replies");
    let inside = |what: &str, e: &ElementHandle| {
        let (l, _, r, _) = edges(e);
        assert!(
            l >= left - 0.5 && r <= right + 0.5,
            "{what} runs from {l} to {r}, the panel from {left} to {right}"
        );
    };
    let bubbles: Vec<_> = ElementHandle::find_by_element_id(&h.app, "MessageRow::bubble")
        .filter(|b| b.absolute_position().x >= left - 0.5)
        .collect();
    assert_eq!(bubbles.len(), 4);
    for b in &bubbles {
        inside("a bubble", b);
    }
    let texts = panel
        .query_descendants()
        .match_type_name("MessageText")
        .find_all();
    assert!(
        texts.len() >= 3,
        "the words of the post and the replies: {}",
        texts.len()
    );
    for e in &texts {
        inside("a text", e);
    }
    // The file card (its touch area covers it).
    inside("the file card", &first(&h.app, &format!("Open {file}")));
}
#[test]
fn posts_of_different_days_have_a_day_divider_and_a_dated_time() {
    let store = Store::open_in_memory().unwrap();
    demo::seed(&store, teams_proto::time::now_ms()).unwrap();
    let other = "8:orgid:00000000-0000-0000-0000-000000000003";
    let mut old = row("900", None, other, "Poster", "an older post", json!({}));
    old.compose_ms -= 10 * 86_400_000;
    store.upsert_message(&old).unwrap();
    let mut today = row("1000", None, other, "Poster", "a post of today", json!({}));
    today.compose_ms = teams_proto::time::now_ms() - 1000;
    store.upsert_message(&today).unwrap();
    let h = Harness::with_store(store);
    h.runner()(Cmd::SelectChannel(TECH.into(), TECH_TITLE.into()));
    let posts = cs(&h.app).get_posts();
    let (old, today) = (posts.row_data(0).unwrap(), posts.row_data(1).unwrap());
    assert_eq!(today.day, "Today");
    assert!(
        !old.day.is_empty() && old.day != "Today",
        "the older post's day: {:?}",
        old.day
    );
    // The card itself carries no divider: the post row draws none.
    assert_eq!(old.post.day, "");
    let words = |t: &str| t.split(' ').count();
    assert!(
        words(&old.post.time) > words(&today.post.time),
        "an older post names its day: {:?} / {:?}",
        old.post.time,
        today.post.time
    );
    let list = ElementHandle::find_by_element_type_name(&h.app, "ChannelPosts")
        .next()
        .expect("the Posts tab");
    assert!(
        !list
            .query_descendants()
            .match_accessible_label("Today")
            .find_all()
            .is_empty(),
        "the divider is drawn"
    );
}

#[test]
fn scrolling_to_the_oldest_post_asks_for_an_older_page_and_keeps_the_first_card() {
    let store = Store::open_in_memory().unwrap();
    demo::seed(&store, teams_proto::time::now_ms()).unwrap();
    for i in 0..30 {
        store
            .upsert_message(&row(
                &format!("{}", 3000 + i),
                None,
                &format!("8:orgid:00000000-0000-0000-0000-0000000001{i:02}"),
                &format!("Poster {i}"),
                &format!("post number {i}"),
                json!({}),
            ))
            .unwrap();
    }
    let h = Harness::with_store(store);
    h.runner()(Cmd::SelectChannel(TECH.into(), TECH_TITLE.into()));
    let loads = Rc::new(RefCell::new(0));
    {
        let l = loads.clone();
        h.app.on_load_older(move || *l.borrow_mut() += 1);
    }
    for ms in [16, 16, 200, 16] {
        testing::mock_elapsed_time(std::time::Duration::from_millis(ms));
    }
    assert_eq!(*loads.borrow(), 0, "at the newest post nothing is asked");
    let posts = ElementHandle::find_by_element_type_name(&h.app, "ChannelPosts")
        .next()
        .expect("the Posts tab");
    let (p, s) = (posts.absolute_position(), posts.size());
    let at = LogicalPosition::new(p.x + s.width / 2., p.y + s.height / 2.);
    // Wheel up to the top: one older page is asked for, not one per wheel step.
    for _ in 0..40 {
        h.app.window().dispatch_event(WindowEvent::PointerScrolled {
            position: at,
            delta_x: 0.,
            delta_y: 400.,
        });
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
    assert_eq!(*loads.borrow(), 1, "one older page asked for");

    // The engine reads it (no network here) and shows more: the card that was first stays.
    let tick = cs(&h.app).get_anchor_tick();
    h.runner()(Cmd::LoadOlder);
    assert_eq!(cs(&h.app).get_anchor_tick(), tick + 1);
    let first_card = cs(&h.app).get_anchor_index();
    assert_eq!(
        cs(&h.app)
            .get_posts()
            .row_data(first_card as usize)
            .unwrap()
            .post
            .id,
        "3000"
    );
}

/// A channel with `count` posts, opened on its Posts tab.
fn many_posts(count: i64) -> Harness {
    let store = Store::open_in_memory().unwrap();
    demo::seed(&store, teams_proto::time::now_ms()).unwrap();
    for i in 0..count {
        store
            .upsert_message(&row(
                &format!("{}", 3000 + i),
                None,
                &format!("8:orgid:00000000-0000-0000-0000-0000000001{i:02}"),
                &format!("Poster {i}"),
                &format!("post number {i}"),
                json!({}),
            ))
            .unwrap();
    }
    let h = Harness::with_store(store);
    h.runner()(Cmd::SelectChannel(TECH.into(), TECH_TITLE.into()));
    for ms in [16, 16, 200, 16] {
        testing::mock_elapsed_time(std::time::Duration::from_millis(ms));
    }
    h
}

/// Whether the card of the post by `name` (`many_posts`) is on screen in the Posts tab.
fn post_on_screen(app: &AppWindow, name: &str) -> bool {
    let posts = ElementHandle::find_by_element_type_name(app, "ChannelPosts")
        .next()
        .expect("the Posts tab");
    let (top, bottom) = (
        posts.absolute_position().y,
        posts.absolute_position().y + posts.size().height,
    );
    posts
        .query_descendants()
        .match_accessible_label(format!("Open profile of {name}"))
        .find_all()
        .iter()
        .any(|e| {
            let y = e.absolute_position().y;
            y >= top && y < bottom
        })
}

fn chord(app: &AppWindow, mods: &[Key], text: impl Into<SharedString>) {
    let text = text.into();
    for m in mods {
        key(app, *m, true);
    }
    key(app, text.clone(), true);
    key(app, text, false);
    for m in mods.iter().rev() {
        key(app, *m, false);
    }
}

/// What Alt+Shift+M does: the keyboard goes to the message pane (Home, End, Ctrl+Home).
fn focus_messages(app: &AppWindow) {
    app.set_msg_focus_tick(app.get_msg_focus_tick() + 1);
    testing::mock_elapsed_time(std::time::Duration::from_millis(16));
}

/// Lets the list lay out the cards around a new position and correct itself.
fn settle_list() {
    for _ in 0..16 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(50));
    }
}

/// The Posts tab shares the pane's button bar: its list ends above it, "Jump to first" is there
/// and takes the list to the channel's first post, and "Jump to newest" shows once the list is
/// scrolled away from the newest post and takes it back.
#[test]
fn the_posts_tab_has_the_button_bar_with_jump_to_first_and_jump_to_newest() {
    let h = many_posts(30);
    let log = wire(&h);
    let pane = ElementHandle::find_by_element_type_name(&h.app, "MessagePane")
        .next()
        .expect("the message pane");
    let posts = ElementHandle::find_by_element_type_name(&h.app, "ChannelPosts")
        .next()
        .expect("the Posts tab");
    let posts_bottom = posts.absolute_position().y + posts.size().height;
    let pane_bottom = pane.absolute_position().y + pane.size().height;
    assert!(
        (pane_bottom - posts_bottom - 44.).abs() < 0.5,
        "the posts end 44px above the pane's bottom: pane {pane_bottom}, posts {posts_bottom}"
    );
    let first = find_label(&h.app, "↑ Jump to first");
    assert_eq!(first.len(), 1, "Jump to first shows in the Posts tab");
    assert!(
        first[0].absolute_position().y >= posts_bottom,
        "Jump to first is over the posts"
    );
    assert!(
        find_label(&h.app, "↓ Jump to newest").is_empty(),
        "the list starts at its newest post"
    );

    // Wheel up: Jump to newest comes, and goes once it has taken the list back.
    let (p, s) = (posts.absolute_position(), posts.size());
    let at = LogicalPosition::new(p.x + s.width / 2., p.y + s.height / 2.);
    for _ in 0..6 {
        h.app.window().dispatch_event(WindowEvent::PointerScrolled {
            position: at,
            delta_x: 0.,
            delta_y: 400.,
        });
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
    for _ in 0..16 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(50));
    }
    assert!(
        !h.app.global::<crate::Motion>().get_scrolling(),
        "the list is at rest after the wheel"
    );
    let newest = find_label(&h.app, "↓ Jump to newest");
    assert_eq!(newest.len(), 1, "scrolled away from the newest post");
    assert!(
        newest[0].absolute_position().y >= posts_bottom,
        "Jump to newest is over the posts"
    );
    click(&newest[0]);
    for _ in 0..16 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(50));
    }
    assert!(
        find_label(&h.app, "↓ Jump to newest").is_empty(),
        "back at the newest post"
    );

    // Jump to first: the engine (no network here) lands on the first stored post, highlighted,
    // and the list shows its card.
    assert!(!post_on_screen(&h.app, "Poster 0"));
    let ticks = cs(&h.app).get_land_tick();
    click(&find_label(&h.app, "↑ Jump to first")[0]);
    assert_eq!(log.borrow().last().unwrap(), "jump-first ");
    assert_eq!(cs(&h.app).get_land_tick(), ticks + 1, "the list goes there");
    assert_eq!(cs(&h.app).get_land_index(), 0);
    let flashed: Vec<String> = cs(&h.app)
        .get_posts()
        .iter()
        .filter(|p| p.post.flash)
        .map(|p| p.post.id.to_string())
        .collect();
    assert_eq!(flashed, ["3000"], "the first post is highlighted");
    settle_list();
    assert!(post_on_screen(&h.app, "Poster 0"), "the first post shows");
    assert!(
        !post_on_screen(&h.app, "Poster 29"),
        "the newest is scrolled away"
    );
}

/// With the thread panel beside the posts, it runs to the pane's bottom (nothing is left empty
/// under it), and "Jump to first" centres on the posts column, not on the whole tab.
#[test]
fn the_thread_panel_runs_to_the_bottom_and_jump_to_first_centres_on_the_posts() {
    let h = many_posts(30);
    h.app.window().set_size(LogicalSize::new(1600., 900.));
    let _log = wire(&h);
    let pane = ElementHandle::find_by_element_type_name(&h.app, "MessagePane")
        .next()
        .expect("the message pane");
    let (_, _, _, pane_bottom) = edges(&pane);
    cs(&h.app).invoke_open_thread("3000".into(), false);
    settle();
    let panel = thread_panel(&h.app).expect("the thread panel");
    let (panel_left, _, _, panel_bottom) = edges(&panel);
    assert!(
        (panel_bottom - pane_bottom).abs() < 0.5,
        "the panel ends at the pane's bottom: panel {panel_bottom}, pane {pane_bottom}"
    );
    let (pane_left, ..) = edges(&pane);
    let first = find_label(&h.app, "↑ Jump to first");
    assert_eq!(first.len(), 1, "Jump to first shows beside the panel");
    let (l, _, r, _) = edges(&first[0]);
    let mid = (l + r) / 2.;
    let column_mid = (pane_left + panel_left) / 2.;
    assert!(
        (mid - column_mid).abs() < 20.,
        "Jump to first is in the middle of the posts: at {mid}, the column's middle {column_mid}"
    );
    assert!(r <= panel_left, "Jump to first is not under the panel");
}

/// With the keyboard in the message pane (Alt+Shift+M), Home and End scroll the Posts tab's list to its oldest and newest post (in
/// either order of "See new posts at top"), and Ctrl+Home is "Jump to first".
#[test]
fn home_end_and_ctrl_home_work_in_the_posts_tab() {
    for newest_top in [false, true] {
        let h = many_posts(30);
        let log = wire(&h);
        h.runner()(Cmd::Channels(ChannelCmd::Order(newest_top)));
        settle_list();
        assert!(
            post_on_screen(&h.app, "Poster 29"),
            "newest on top: {newest_top}"
        );

        focus_messages(&h.app);
        chord(&h.app, &[], Key::Home);
        settle_list();
        assert!(
            post_on_screen(&h.app, "Poster 0"),
            "newest on top: {newest_top}: Home goes to the oldest post"
        );
        assert!(!post_on_screen(&h.app, "Poster 29"));

        chord(&h.app, &[], Key::End);
        settle_list();
        assert!(
            post_on_screen(&h.app, "Poster 29"),
            "newest on top: {newest_top}: End goes back to the newest post"
        );
        assert!(!post_on_screen(&h.app, "Poster 0"));

        let before = log.borrow().len();
        chord(&h.app, &[Key::Control], Key::Home);
        assert_eq!(log.borrow().len(), before + 1);
        assert_eq!(log.borrow().last().unwrap(), "jump-first ");
    }
}

/// A list holding a window around an older post asks the engine for newer posts once it comes
/// near its newer end (the bottom, or the top with the newest posts on top), once per approach.
#[test]
fn an_anchored_posts_list_asks_for_newer_posts_once_near_its_newer_end() {
    for newest_top in [false, true] {
        let h = many_posts(60);
        let _log = wire(&h);
        h.runner()(Cmd::Channels(ChannelCmd::Order(newest_top)));
        settle_list();
        let asked = Rc::new(RefCell::new(0));
        {
            let a = asked.clone();
            h.app.on_load_newer(move || *a.borrow_mut() += 1);
        }
        h.app.set_window_anchored(true);
        // To the oldest post, far from the newer end.
        focus_messages(&h.app);
        chord(&h.app, &[], Key::Home);
        settle_list();
        assert_eq!(
            *asked.borrow(),
            0,
            "newest on top: {newest_top}: far from the newer end nothing is asked"
        );

        // Wheel toward the newer end, past where it asks.
        let posts = posts_list(&h.app);
        let (p, s) = (posts.absolute_position(), posts.size());
        let at = LogicalPosition::new(p.x + s.width / 2., p.y + s.height / 2.);
        for _ in 0..40 {
            h.app.window().dispatch_event(WindowEvent::PointerScrolled {
                position: at,
                delta_x: 0.,
                delta_y: if newest_top { 400. } else { -400. },
            });
            testing::mock_elapsed_time(std::time::Duration::from_millis(16));
        }
        assert_eq!(
            *asked.borrow(),
            1,
            "newest on top: {newest_top}: asked once near the newer end"
        );
        assert!(
            !find_label(&h.app, "↓ Jump to newest").is_empty(),
            "newest on top: {newest_top}: the end of the window is not the newest post"
        );
    }
}

/// While older posts are read (a jump, or the list reaching its oldest post) the Posts tab shows
/// the pane's loading line with Stop, not a line of its own; a jump that failed shows the error
/// line with Retry.
#[test]
fn the_posts_tab_shows_the_panes_loading_line_and_error_line() {
    let h = many_posts(30);
    let line_button =
        |id: &str| ElementHandle::find_by_element_id(&h.app, &format!("MessagePane::{id}")).next();
    assert!(line_button("stop-touch").is_none());

    h.app.set_loading_older(true);
    testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    assert_eq!(
        find_label(&h.app, "Loading older posts…").len(),
        1,
        "one loading line"
    );
    h.app.set_loading_progress(120);
    testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    assert_eq!(
        find_label(&h.app, "Loading older posts… (120 read)").len(),
        1
    );
    let stop = line_button("stop-touch").expect("Stop on the loading line");
    assert_eq!(stop.accessible_label().as_deref(), Some("Stop"));
    // Below the "Post in channel" bar, over the posts.
    let pill = line_button("older-pill").expect("the loading line");
    let posts = posts_list(&h.app);
    assert!(pill.absolute_position().y >= posts.absolute_position().y);

    h.app.set_loading_older(false);
    h.app.set_loading_progress(0);
    h.app.set_nav_error(240);
    testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    assert_eq!(
        find_label(&h.app, "Couldn't read older posts (240 read)").len(),
        1
    );
    let retry = line_button("retry-touch").expect("Retry on the error line");
    assert_eq!(retry.accessible_label().as_deref(), Some("Retry"));
}

#[test]
fn post_in_channel_opens_the_composer_with_a_subject_and_the_announcement_option() {
    let h = channel_harness(0);
    let log = wire(&h);
    // The composer is hidden until "Post in channel".
    assert!(
        ElementHandle::find_by_element_id(&h.app, "Composer::composer-input")
            .next()
            .is_none()
    );
    click(&first(&h.app, "Post in channel"));
    assert!(cs(&h.app).get_compose_open());
    assert!(!find_label(&h.app, "Announcement").is_empty());
    // A normal post goes the usual way (with its subject).
    h.app.set_post_subject("Release notes".into());
    let sent = record_send(&h.app);
    h.type_in_composer("v2 is out");
    enter(&h.app);
    assert_eq!(*sent.borrow(), vec!["v2 is out"]);
    assert!(
        !cs(&h.app).get_compose_open(),
        "the composer closes after sending"
    );
    assert!(log.borrow().is_empty());
}

#[test]
fn an_announcement_sends_its_headline_banner_color_and_text() {
    let h = channel_harness(0);
    let log = wire(&h);
    click(&first(&h.app, "Post in channel"));
    click(&first(&h.app, "Announcement"));
    assert!(cs(&h.app).get_announcement());
    // Pick the green banner and write the headline.
    click(&first(&h.app, "Banner color green"));
    assert_eq!(cs(&h.app).get_theme(), "green");
    cs(&h.app).set_headline("Big news".into());
    h.app.set_post_subject("Launch".into());
    h.type_in_composer("we ship on friday");
    enter(&h.app);
    assert_eq!(
        *log.borrow(),
        vec!["announce Launch | Big news | green | we ship on friday"]
    );
    assert!(
        !cs(&h.app).get_announcement(),
        "back to a normal post afterwards"
    );
    assert_eq!(cs(&h.app).get_headline(), "");
}

#[test]
fn announcement_posts_show_their_headline_banner_above_the_text() {
    let store = Store::open_in_memory().unwrap();
    demo::seed(&store, teams_proto::time::now_ms()).unwrap();
    let cards = json!([{"contentType": "application/vnd.microsoft.teams.messaging-announcementBanner",
        "content": {"imageData": {"colorTheme": "red"}}}]);
    store
        .upsert_message(&row(
            "1000",
            None,
            "8:orgid:00000000-0000-0000-0000-000000000003",
            "Sara Hassan",
            "details below the banner",
            json!({"s": "Outage", "c": cards.to_string(), "t": "All hands at noon"}),
        ))
        .unwrap();
    let h = Harness::with_store(store);
    h.runner()(Cmd::SelectChannel(TECH.into(), TECH_TITLE.into()));
    let p = cs(&h.app).get_posts().row_data(0).unwrap();
    assert_eq!(p.post.headline, "All hands at noon");
    let banner = p.post.card.row_data(0).unwrap();
    assert_eq!(
        (banner.kind.as_str(), banner.band.as_str()),
        ("banner", "attention")
    );
    assert_eq!(banner.plain, "All hands at noon");
    assert!(!find_label(&h.app, "Announcement All hands at noon").is_empty());
    // The post's own text still shows under the banner.
    assert_eq!(p.post.plain, "details below the banner");
}

#[test]
fn the_posts_menu_puts_new_posts_at_the_top() {
    let h = channel_harness(0);
    let log = wire(&h);
    assert_eq!(post_ids(&h.app), vec!["1000", "2000"]);
    click(&first(&h.app, "Posts options"));
    click(&first(&h.app, "See new posts at top"));
    assert_eq!(*log.borrow(), vec!["order top"]);
    assert_eq!(post_ids(&h.app), vec!["2000", "1000"]);
    assert!(cs(&h.app).get_newest_top());
    // And back.
    h.runner()(Cmd::Channels(ChannelCmd::Order(false)));
    assert_eq!(post_ids(&h.app), vec!["1000", "2000"]);
}

/// The author filter of the Posts tab: Sara started posts 1000 and 2000 (and I replied to the
/// first), I started post 3000.
fn author_harness() -> Harness {
    channel_harness_with(1, |store| {
        store
            .upsert_message(&row("3000", None, demo::ME, "Me", "My own post", json!({})))
            .unwrap();
    })
}

#[test]
fn the_author_filter_shows_only_the_posts_a_person_started() {
    let h = author_harness();
    let log = wire(&h);
    let sara = "8:orgid:00000000-0000-0000-0000-000000000003";
    assert_eq!(post_ids(&h.app), vec!["1000", "2000", "3000"]);
    assert_eq!(cs(&h.app).get_author_filter(), "");
    // The list offers the people whose posts are loaded, not me.
    let people: Vec<_> = cs(&h.app)
        .get_authors()
        .iter()
        .map(|a| (a.mri.to_string(), a.name.to_string()))
        .collect();
    assert_eq!(people, vec![(sara.to_string(), "Sara Hassan".to_string())]);

    // My posts: only the one I started, not the post I replied to.
    click(&first(&h.app, "Filter posts"));
    click(&first(&h.app, "My posts"));
    assert_eq!(*log.borrow(), vec!["filter-author me"]);
    assert_eq!(post_ids(&h.app), vec!["3000"]);
    assert!(cs(&h.app).get_posts().row_data(0).unwrap().post.mine);
    assert_eq!(cs(&h.app).get_author_filter(), "me");

    // A person from the list.
    h.runner()(Cmd::Channels(ChannelCmd::FilterAuthor(sara.into())));
    assert_eq!(post_ids(&h.app), vec!["1000", "2000"]);
    assert_eq!(cs(&h.app).get_author_filter_name(), "Sara Hassan");
    // My own MRI is "my posts".
    h.runner()(Cmd::Channels(ChannelCmd::FilterAuthor(demo::ME.into())));
    assert_eq!(cs(&h.app).get_author_filter(), "me");

    // The × on the active filter clears it.
    click(&first(&h.app, "Show all posts"));
    assert_eq!(log.borrow().last().unwrap(), "filter-author ");
    assert_eq!(post_ids(&h.app), vec!["1000", "2000", "3000"]);
    assert!(find_label(&h.app, "Show all posts").is_empty());
}

#[test]
fn a_filter_that_hides_every_loaded_post_says_so_and_offers_older_posts() {
    // Only Sara posted: nothing of mine is loaded.
    let h = channel_harness(0);
    assert!(find_label(&h.app, "Load older posts").is_empty());
    h.runner()(Cmd::Channels(ChannelCmd::FilterAuthor("me".into())));
    assert!(post_ids(&h.app).is_empty());
    assert!(!find_label(&h.app, "No posts by you yet").is_empty());
    assert!(!find_label(&h.app, "Load older posts").is_empty());
    assert!(find_label(&h.app, "No posts yet").is_empty());
    h.runner()(Cmd::Channels(ChannelCmd::FilterAuthor("".into())));
    assert_eq!(post_ids(&h.app), vec!["1000", "2000"]);
    assert!(find_label(&h.app, "Load older posts").is_empty());
}

#[test]
fn the_author_filter_ends_when_another_conversation_is_shown() {
    let h = author_harness();
    h.runner()(Cmd::Channels(ChannelCmd::FilterAuthor("me".into())));
    assert_eq!(post_ids(&h.app), vec!["3000"]);
    h.select(NOTES);
    h.runner()(Cmd::SelectChannel(TECH.into(), TECH_TITLE.into()));
    assert_eq!(cs(&h.app).get_author_filter(), "");
    assert_eq!(post_ids(&h.app), vec!["1000", "2000", "3000"]);
}

#[test]
fn my_posts_have_an_accent_bar_and_a_tinted_card() {
    let h = author_harness();
    let cards = post_cards(&h.app);
    assert_eq!(cards.len(), 3);
    // One bar, on the card of my post (the last), hugging its left edge.
    let bars: Vec<_> = ElementHandle::find_by_element_id(&h.app, "PostCard::mine-bar").collect();
    assert_eq!(bars.len(), 1, "only my post has the bar");
    let (bar, card) = (&bars[0], &cards[2]);
    assert!(bar.absolute_position().x < card.absolute_position().x + 6.);
    assert!(bar.absolute_position().y > card.absolute_position().y);
    assert!(bar.size().height < card.size().height);
}

#[test]
fn the_post_menu_follows_and_unfollows_a_thread() {
    let h = channel_harness(1);
    let log = wire(&h);
    // The post's "…" menu has Follow thread in channels.
    let post = rows(&h.app).into_iter().next().unwrap();
    open_menu(&h.app, &post);
    click(&menu_item(&h.app, "Follow thread"));
    assert_eq!(*log.borrow(), vec!["follow-msg 1000"]);
    assert_eq!(h.engine.test_followed("1000"), Some(true));
    assert!(cs(&h.app).get_posts().row_data(0).unwrap().following);
    // Opened again, it offers to unfollow.
    let post = rows(&h.app).into_iter().next().unwrap();
    open_menu(&h.app, &post);
    click(&menu_item(&h.app, "Unfollow thread"));
    assert_eq!(h.engine.test_followed("1000"), Some(false));
    assert!(log.borrow().iter().any(|l| l == "unfollow 1000"));
}
#[test]
fn a_chat_has_no_post_cards_and_no_follow_entry() {
    let h = Harness::new();
    h.select(BACKEND);
    // The list is 44px shorter than the pane (the button bar): it takes a moment to settle at its
    // newest message.
    for _ in 0..16 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(50));
    }
    assert!(find_label(&h.app, "Post in channel").is_empty());
    assert!(
        ElementHandle::find_by_element_id(&h.app, "Composer::composer-input")
            .next()
            .is_some()
    );
    // The same menu, opened by right click, has no Follow thread outside channels.
    // The chat opens at its newest message, with the first row above the view: wheel up to it.
    let list = ElementHandle::find_by_element_id(&h.app, "MessagePane::msg-list")
        .next()
        .expect("the message list");
    let (l, t, r, b) = rect(&list);
    h.app.window().dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new((l + r) / 2., (t + b) / 2.),
        delta_x: 0.,
        delta_y: 5000.,
    });
    for _ in 0..60 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
    let row = rows(&h.app).into_iter().next().unwrap();
    let (p, s) = (row.absolute_position(), row.size());
    let at = LogicalPosition::new(p.x + s.width / 2., p.y + s.height / 2.);
    h.app
        .window()
        .dispatch_event(WindowEvent::PointerMoved { position: at });
    for ev in [true, false] {
        h.app.window().dispatch_event(if ev {
            WindowEvent::PointerPressed {
                position: at,
                button: PointerEventButton::Right,
            }
        } else {
            WindowEvent::PointerReleased {
                position: at,
                button: PointerEventButton::Right,
            }
        });
    }
    assert!(h.app.get_menu_open());
    assert!(!menu_labels(&h.app).contains(&"Follow thread".to_string()));
    assert!(menu_labels(&h.app).contains(&"Copy message link".to_string()));
}

// ---- the post card's layout ----------------------------------------------------------------

/// The card of each post (`PostCard::card`), top to bottom.
fn post_cards(app: &AppWindow) -> Vec<ElementHandle> {
    let mut v: Vec<_> = ElementHandle::find_by_element_id(app, "PostCard::card").collect();
    v.sort_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
    v
}

fn posts_list(app: &AppWindow) -> ElementHandle {
    ElementHandle::find_by_element_id(app, "ChannelPosts::posts-list")
        .next()
        .expect("the posts list")
}

/// The tech channel with one post whose body is `html`, under the subject "Release notes".
fn one_post_harness(html: &str) -> Harness {
    let store = Store::open_in_memory().unwrap();
    demo::seed(&store, teams_proto::time::now_ms()).unwrap();
    let mut post = row(
        "1000",
        None,
        "8:orgid:00000000-0000-0000-0000-000000000003",
        "Sara Hassan",
        "",
        json!({"s": "Release notes"}),
    );
    post.content_html = html.into();
    store.upsert_message(&post).unwrap();
    let h = Harness::with_store(store);
    h.runner()(Cmd::SelectChannel(TECH.into(), TECH_TITLE.into()));
    h
}

/// A link of a post, here in a list of its body, opens its own menu on a right click, as in a
/// chat; its other words open the post's.
#[test]
fn a_right_click_on_a_link_of_a_post_opens_that_links_menu() {
    let h = one_post_harness(
        "<p>Before you start:</p><ul><li><a href=\"https://example.com/plan\">plan</a> first</li></ul>",
    );
    settle();
    let mut texts: Vec<_> =
        ElementHandle::find_by_element_type_name(&h.app, "MessageText").collect();
    texts.sort_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
    let (first, item) = (texts.first().unwrap(), texts.last().unwrap());
    for (e, url) in [(item, "https://example.com/plan"), (first, "")] {
        let (p, s) = (e.absolute_position(), e.size());
        let at = LogicalPosition::new(p.x + 6., p.y + s.height / 2.);
        let w = h.app.window();
        w.dispatch_event(WindowEvent::PointerMoved { position: at });
        crate::pointer_pressed(&h.app, at);
        w.dispatch_event(WindowEvent::PointerPressed {
            position: at,
            button: PointerEventButton::Right,
        });
        w.dispatch_event(WindowEvent::PointerReleased {
            position: at,
            button: PointerEventButton::Right,
        });
        crate::right_click_released(&h.app);
        settle();
        assert!(h.app.get_menu_open());
        assert_eq!(h.app.get_menu_link_url(), url);
        h.app.set_menu_open(false);
        settle();
    }
}

/// A picture of a post, or of a reply in its thread, opens its own menu on a right click.
#[test]
fn a_right_click_on_a_picture_of_a_post_or_a_reply_opens_that_pictures_menu() {
    const POST: &str = "https://pics.invalid/post.png";
    const REPLY: &str = "https://pics.invalid/reply.png";
    let store = Store::open_in_memory().unwrap();
    demo::seed(&store, teams_proto::time::now_ms()).unwrap();
    for (id, parent, url) in [("1000", None, POST), ("1001", Some("1000"), REPLY)] {
        let mut m = row(id, parent, SARA, "Sara Hassan", "", json!({}));
        m.content_html = format!(r#"<p>Look</p><p><img src="{url}" width="120" height="90"></p>"#);
        store.upsert_message(&m).unwrap();
    }
    let h = Harness::with_store(store);
    // Side by side: the thread panel does not cover the post.
    h.app.window().set_size(LogicalSize::new(1600., 900.));
    h.runner()(Cmd::SelectChannel(TECH.into(), TECH_TITLE.into()));
    let _log = wire(&h);
    settle();
    // Right clicks every picture on screen; the addresses whose menu opened.
    let opened = || {
        let mut urls = Vec::new();
        for e in find_label(&h.app, "Open image 1") {
            let (l, t, r, b) = edges(&e);
            let middle = LogicalPosition::new((l + r) / 2., (t + b) / 2.);
            super::link_hover::right_click(&h.app, middle);
            if h.app.get_menu_open() {
                urls.push(h.app.get_menu_image_url().to_string());
                // The pictures cannot be fetched here: only Open shows.
                assert_eq!(menu_labels(&h.app), ["Open"]);
                h.app.set_menu_open(false);
                settle();
            }
        }
        urls
    };
    assert_eq!(opened(), [POST]);

    cs(&h.app).invoke_open_thread("1000".into(), false);
    settle();
    // The panel is made when the tree is next read, then slides in.
    assert_eq!(rows_in(&thread_panel(&h.app).expect("the thread panel")), 2);
    settle();
    let urls = opened();
    assert!(urls.iter().any(|u| u == REPLY), "{urls:?}");
}

/// Teams draws a post as a card across the post column, its text the card's full width: a short
/// post is not a narrow chat bubble, and a chat message keeps its bubble.
#[test]
fn a_post_card_fills_the_column_and_its_text_runs_the_full_width() {
    let h = channel_harness(0);
    let (left, right) = span(&posts_list(&h.app));
    let cards = post_cards(&h.app);
    assert_eq!(cards.len(), 2);
    let (card_left, card_right) = span(&cards[1]);
    assert!(
        (card_left - left - 16.).abs() < 1.,
        "16px from the column's left edge: card {card_left}..{card_right}, column {left}..{right}"
    );
    // The scroll bar may take some of the right side.
    assert!(
        (15.5..=40.).contains(&(right - card_right)),
        "and about 16px from its right edge: card {card_left}..{card_right}, column {left}..{right}"
    );
    let post_rows = rows(&h.app);
    let post = bubble_of(&h.app, &post_rows[1]);
    assert!(
        (post.size().width - (cards[1].size().width - 48.)).abs() < 1.,
        "the post fills its card less its padding: post {}, card {}",
        post.size().width,
        cards[1].size().width
    );
    let chat = app_with_messages(vec![msg("m1", "A quiet post", false)]);
    let bubble = bubble_of(&chat, &rows(&chat)[0]);
    assert!(
        bubble.size().width < 200. && post.size().width > 2. * bubble.size().width,
        "a chat bubble keeps to its words: bubble {}, post {}",
        bubble.size().width,
        post.size().width
    );
}

/// On a very wide window the card stops at 1040px and sits in the middle of the column.
#[test]
fn a_post_card_on_a_wide_window_is_capped_and_centred() {
    let h = channel_harness(0);
    h.app.window().set_size(LogicalSize::new(2400., 900.));
    let (left, right) = span(&posts_list(&h.app));
    let card = &post_cards(&h.app)[1];
    let (card_left, card_right) = span(card);
    assert!(
        card.size().width <= 1040.5 && card.size().width > 1000.,
        "capped at 1040px: {}",
        card.size().width
    );
    let (gap_left, gap_right) = (card_left - left, right - card_right);
    assert!(
        gap_left > 100. && (gap_left - gap_right).abs() < 24.,
        "centred: {gap_left} left, {gap_right} right"
    );
}

/// The subject is the post's title: a large line under the header, above the text.
#[test]
fn the_subject_is_a_title_under_the_posts_header() {
    let h = channel_harness(0);
    let title = first(&h.app, "Upgrade plan");
    let row = &rows(&h.app)[0];
    let bubble = bubble_of(&h.app, row);
    assert!(
        title.absolute_position().y >= bubble.absolute_position().y + 32.,
        "under the 32px header: title at {}, post at {}",
        title.absolute_position().y,
        bubble.absolute_position().y
    );
    assert!(
        title.size().height >= 19.5,
        "a 20px title: {}",
        title.size().height
    );
    assert!(
        (title.size().width - bubble.size().width).abs() < 1.,
        "as wide as the post"
    );
}

/// A word longer than the card (a URL, a file name) wraps inside the card, in a paragraph and in a
/// list item; the card never leaves the column.
#[test]
fn a_long_unbroken_word_in_a_post_wraps_inside_its_card() {
    let word = super::overflow::LONG_WORD.repeat(4);
    let h = one_post_harness(&format!("<p>{word}</p><ul><li>{word}</li></ul>"));
    let (_, right) = span(&posts_list(&h.app));
    let card = &post_cards(&h.app)[0];
    let (_, card_right) = span(card);
    assert!(
        card_right <= right + 0.5,
        "the card ends at {card_right}, past the column at {right}"
    );
    let row = &rows(&h.app)[0];
    let post = bubble_of(&h.app, row);
    assert!(
        span(&post).1 <= card_right - 24. + 0.5,
        "the post ends at {}, past its card's padding at {}",
        span(&post).1,
        card_right - 24.
    );
}

/// Headings, bullets and numbers of a post are laid out block by block, each list item aligned by
/// its own direction; a chat message keeps its one block of text.
#[test]
fn a_post_lays_out_its_headings_and_lists_block_by_block() {
    let h = one_post_harness(
        "<h2>What is new</h2><p>Faster start</p><ul><li>one</li><li>نقطة أولى</li></ul><ol><li>first</li><li>second</li></ol>",
    );
    let p = cs(&h.app).get_posts().row_data(0).unwrap();
    let blocks: Vec<(String, String, bool)> = p
        .post
        .blocks
        .iter()
        .map(|b| (b.kind.to_string(), b.marker.to_string(), b.rtl))
        .collect();
    let b = |k: &str, m: &str, rtl| (k.to_string(), m.to_string(), rtl);
    assert_eq!(
        blocks,
        vec![
            b("heading", "", false),
            b("text", "", false),
            b("item", "•", false),
            b("item", "•", true),
            b("item", "1.", false),
            b("item", "2.", false),
        ]
    );
    assert_eq!(p.post.blocks.row_data(0).unwrap().level, 2);
    assert_eq!(rows(&h.app).len(), 1, "the post is drawn");
}

/// A post's picture keeps the grid's size whether or not its pixels are loaded (they are dropped
/// off screen, and the card must not change height), and a grid wider than the card shrinks to
/// fit it, keeping its shape.
#[test]
fn a_picture_in_a_post_keeps_its_size_and_fits_the_card() {
    let h = channel_harness(0);
    let posts = cs(&h.app).get_posts();
    let set_picture = |loaded: bool, pw: f32, ph: f32| {
        let mut p = posts.row_data(1).unwrap();
        let img = if loaded {
            slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(
                pw as u32, ph as u32,
            ))
        } else {
            slint::Image::default()
        };
        p.post.images = ModelRc::new(VecModel::from(vec![crate::ImageItem {
            url: "https://x.example/1.png".into(),
            img,
            loaded,
            w: pw,
            h: ph,
            ..Default::default()
        }]));
        p.post.grid_w = pw;
        p.post.grid_h = ph;
        posts.set_row_data(1, p);
    };
    let size = |app: &AppWindow| {
        let s = first(app, "Open image 1").size();
        (s.width, s.height)
    };
    set_picture(true, 420., 210.);
    let loaded = size(&h.app);
    assert!(
        (loaded.0 - 420.).abs() < 1. && (loaded.1 - 210.).abs() < 1.,
        "the grid's size: {loaded:?}"
    );
    set_picture(false, 420., 210.);
    assert_eq!(size(&h.app), loaded, "the same size without its pixels");

    set_picture(false, 1600., 800.);
    let card = post_cards(&h.app)[1].size().width;
    let (w, h2) = size(&h.app);
    assert!(
        (w - (card - 48.)).abs() < 1. && (h2 - w / 2.).abs() < 1.,
        "a grid wider than the card fits it: {w} x {h2}, card {card}"
    );
}

// ---- 8.8 adaptive cards ------------------------------------------------------------------

fn release_card() -> serde_json::Value {
    json!([{"contentType": "application/vnd.microsoft.card.adaptive", "content": {
        "type": "AdaptiveCard",
        "body": [
            {"type": "Container", "style": "attention", "items": [
                {"type": "TextBlock", "text": "AT RISK", "weight": "Bolder", "color": "Light"},
                {"type": "TextBlock", "text": "Release readiness", "size": "Large", "weight": "Bolder"}
            ]},
            {"type": "FactSet", "facts": [
                {"title": "Owner", "value": "ironteams"},
                {"title": "Date", "value": "Friday"}
            ]},
            {"type": "ColumnSet", "columns": [
                {"type": "Column", "width": "auto", "items": [{"type": "TextBlock", "text": "3", "size": "ExtraLarge", "color": "Warning"}]},
                {"type": "Column", "width": "stretch", "items": [{"type": "TextBlock", "text": "open items"}]}
            ]},
            {"type": "ActionSet", "actions": [
                {"type": "Action.OpenUrl", "title": "Open run", "url": "https://example.com/run/1"},
                {"type": "Action.Submit", "title": "Approve"}
            ]}
        ]
    }}])
}

fn card_harness() -> (Harness, Log) {
    let store = Store::open_in_memory().unwrap();
    demo::seed(&store, teams_proto::time::now_ms()).unwrap();
    let mut r = row(
        "3000",
        None,
        "28:bot",
        "Workflows",
        "Release readiness AT RISK",
        json!({"c": release_card().to_string()}),
    );
    r.conversation_id = "48:notes".into();
    store.upsert_message(&r).unwrap();
    let h = Harness::with_store(store);
    h.select(NOTES);
    let opened = Log::default();
    let l = opened.clone();
    h.app
        .on_open_url(move |u| l.borrow_mut().push(u.to_string()));
    (h, opened)
}

#[test]
fn a_workflows_card_is_drawn_with_a_colored_band_facts_columns_and_buttons() {
    let (h, _) = card_harness();
    let m = h
        .app
        .get_messages()
        .iter()
        .find(|m| m.id == "3000")
        .unwrap();
    let kinds: Vec<String> = m.card.iter().map(|r| r.kind.to_string()).collect();
    assert_eq!(
        kinds,
        ["text", "text", "fact", "fact", "columns", "actions"]
    );
    let band: Vec<String> = m.card.iter().map(|r| r.band.to_string()).collect();
    assert_eq!(
        band[..2],
        ["attention", "attention"],
        "the AT RISK container is a band"
    );
    assert_eq!(band[2], "");
    let title = m.card.row_data(1).unwrap();
    assert_eq!(title.size, 20.0, "size large");
    let cols = m.card.row_data(4).unwrap();
    assert_eq!(cols.cells.row_count(), 2);
    assert_eq!(cols.cells.row_data(0).unwrap().stretch, 0.0);
    assert_eq!(cols.cells.row_data(0).unwrap().tone, "warning");
    // The card's text is on screen: the band text, the fact labels and the buttons.
    for t in ["Owner", "Date", "Open run", "Approve"] {
        assert!(!find_label(&h.app, t).is_empty(), "{t:?} is drawn");
    }
}

#[test]
fn card_buttons_open_urls_in_the_browser_and_unsupported_actions_stay_disabled() {
    let (h, opened) = card_harness();
    for _ in 0..16 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(50));
    }
    let open = first(&h.app, "Open run");
    click(&open);
    assert_eq!(
        *opened.borrow(),
        vec!["https://example.com/run/1"],
        "button at {:?} size {:?}, window {:?}, list {:?}",
        open.absolute_position(),
        open.size(),
        h.app.window().size(),
        ElementHandle::find_by_element_id(&h.app, "MessagePane::msg-list")
            .next()
            .map(|l| rect(&l))
    );
    click(&first(&h.app, "Approve"));
    assert_eq!(
        opened.borrow().len(),
        1,
        "Action.Submit goes to the bot, not to the browser"
    );
    let approve = first(&h.app, "Approve");
    assert_eq!(
        approve.accessible_enabled(),
        Some(true),
        "Action.Submit can run now"
    );
}

const POLL_BOT: &str = "28:demo-poll-bot";

/// A poll in the notes chat, as a bot of the demo polls app sent it.
fn poll_harness() -> Harness {
    let store = Store::open_in_memory().unwrap();
    demo::seed(&store, teams_proto::time::now_ms()).unwrap();
    let cards = json!([{
        "appId": "demo-polls",
        "contentType": "application/vnd.microsoft.card.adaptive",
        "content": {
            "type": "AdaptiveCard",
            "body": [
                {"type": "TextBlock", "text": "Lunch?"},
                {"type": "Input.ChoiceSet", "id": "vote", "choices": [
                    {"title": "Pizza", "value": "Pizza"},
                    {"title": "Falafel", "value": "Falafel"},
                    {"title": "Salad", "value": "Salad"}]},
            ],
            "actions": [{"type": "Action.Execute", "title": "Vote", "verb": "vote",
                         "data": {"poll": "p1"}}],
        },
    }]);
    let mut r = row(
        "3100",
        None,
        POLL_BOT,
        "Polls",
        "Lunch?",
        json!({"c": cards.to_string()}),
    );
    r.conversation_id = "48:notes".into();
    store.upsert_message(&r).unwrap();
    let h = Harness::with_store(store);
    h.select(NOTES);
    h
}

fn poll_message(h: &Harness) -> crate::Msg {
    h.app
        .get_messages()
        .iter()
        .find(|m| m.id == "3100")
        .expect("the poll")
}

fn card_cmd(h: &Harness, c: crate::backend::ComposerAppsCmd) {
    h.runner()(Cmd::ComposerApps(c));
}

#[test]
fn a_poll_card_draws_its_choices_and_a_click_marks_one() {
    let h = poll_harness();
    let kinds: Vec<String> = poll_message(&h)
        .card
        .iter()
        .map(|r| r.kind.to_string())
        .collect();
    assert_eq!(kinds, ["text", "choice", "actions"]);
    let on = |h: &Harness| -> Vec<bool> {
        poll_message(h)
            .card
            .row_data(1)
            .unwrap()
            .choices
            .iter()
            .map(|c| c.on)
            .collect()
    };
    assert_eq!(on(&h), [false, false, false]);
    let vote = poll_message(&h)
        .card
        .row_data(2)
        .unwrap()
        .buttons
        .row_data(0)
        .unwrap();
    assert!(vote.act && vote.url.is_empty(), "a button for the bot");

    card_cmd(
        &h,
        crate::backend::ComposerAppsCmd::CardPick {
            key: "3100".into(),
            id: "vote".into(),
            index: 1,
        },
    );
    assert_eq!(on(&h), [false, true, false], "a radio: one at a time");
    card_cmd(
        &h,
        crate::backend::ComposerAppsCmd::CardPick {
            key: "3100".into(),
            id: "vote".into(),
            index: 2,
        },
    );
    assert_eq!(on(&h), [false, false, true]);
}

#[test]
fn voting_goes_to_the_bot_and_its_answer_replaces_the_card() {
    let h = poll_harness();
    card_cmd(
        &h,
        crate::backend::ComposerAppsCmd::CardPick {
            key: "3100".into(),
            id: "vote".into(),
            index: 0,
        },
    );
    card_cmd(
        &h,
        crate::backend::ComposerAppsCmd::CardAct {
            key: "3100".into(),
            row: 2,
            button: 0,
        },
    );
    let card = poll_message(&h).card;
    let texts: Vec<String> = card.iter().map(|r| r.plain.to_string()).collect();
    assert_eq!(texts, ["Thanks for voting", "Your vote: Pizza"]);
}

#[test]
fn an_empty_answer_leaves_the_card_as_it_is() {
    let (h, _) = card_harness();
    // The release card's sender is a bot, but nothing of the demo apps answers its button.
    let before = h
        .app
        .get_messages()
        .iter()
        .find(|m| m.id == "3000")
        .unwrap()
        .card
        .row_count();
    card_cmd(
        &h,
        crate::backend::ComposerAppsCmd::CardAct {
            key: "3000".into(),
            row: 5,
            button: 1,
        },
    );
    let after = h
        .app
        .get_messages()
        .iter()
        .find(|m| m.id == "3000")
        .unwrap()
        .card
        .row_count();
    assert_eq!(before, after, "an empty answer leaves the card as it is");
}

#[test]
fn a_message_without_a_card_still_shows_its_text() {
    let h = Harness::new();
    h.select(BACKEND);
    let m = h.app.get_messages().iter().next().unwrap();
    assert_eq!(m.card.row_count(), 0);
    assert!(!m.plain.is_empty());
}

// ---- 8.7 attach cloud files --------------------------------------------------------------

/// The composer's attach menu has "Attach cloud files", which opens the OneDrive picker over the
/// chat; picking a file there attaches it.
#[test]
fn attach_cloud_files_opens_the_picker_with_recent_and_shared_and_attaches_the_pick() {
    let h = Harness::new();
    h.select(NOTES);
    let log = Log::default();
    let (run, l) = (h.runner(), log.clone());
    h.app.global::<DriveStore>().on_command(move |name, arg| {
        l.borrow_mut()
            .push(format!("{name} {arg}").trim().to_owned());
        if let Some(c) = DriveCmd::parse(&name, &arg) {
            run(Cmd::Drive(c));
        }
    });
    // The composer's Attach menu has it.
    click(&toolbar(&h.app)[1]);
    click(&first(&h.app, "Attach cloud files"));
    assert_eq!(*log.borrow(), vec!["pick-begin attach"]);
    let s = h.app.global::<DriveStore>();
    assert_eq!(s.get_dialog(), "picker");
    assert!(!s.get_picker_folders_only(), "files can be chosen");
    let names: Vec<String> = s
        .get_picker_rows()
        .iter()
        .map(|r| r.name.to_string())
        .collect();
    assert_eq!(
        names[..3],
        ["My files", "Recent", "Shared with me"],
        "{names:?}"
    );
    // The picker is drawn over the chat view.
    assert!(!find_label(&h.app, "Folder My files").is_empty());
    click(&first(&h.app, "Folder My files"));
    click(&first(&h.app, "File Budget 2026.xlsx"));
    assert!(s.get_picker_can_choose());
    click(&first(&h.app, "Attach"));
    assert_eq!(s.get_dialog(), "");
    assert_eq!(
        h.app.get_banner(),
        "Demo mode: Budget 2026.xlsx would be attached",
        "the choice reaches the attach handler"
    );
}

/// Renders a channel with post cards, a Workflows card and the chat list sections offscreen to a
/// PNG, to look at the design without a display:
/// `IRONTEAMS_SHOT=/tmp/posts.png cargo test -p ironteams render_channel_png -- --ignored`
/// (`IRONTEAMS_SHOT_VIEW=posts|card|sections` picks the scene).
#[test]
#[ignore = "writes a PNG; run by hand"]
fn render_channel_png() {
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::{PhysicalSize, Rgb8Pixel};

    struct Shot(Rc<MinimalSoftwareWindow>);
    impl slint::platform::Platform for Shot {
        fn create_window_adapter(
            &self,
        ) -> Result<Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> {
            Ok(self.0.clone())
        }
    }
    let out = compat::var("IRONTEAMS_SHOT").expect("set IRONTEAMS_SHOT to the output PNG path");
    let scene = compat::var("IRONTEAMS_SHOT_VIEW").unwrap_or_default();
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Shot(window.clone()))).unwrap();
    let app = AppWindow::new().unwrap();
    let (w, h) = (1400u32, 900u32);
    window.set_size(PhysicalSize::new(w, h));
    app.set_login_state("ready".into());
    crate::composer::wire(&app);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = Store::open_in_memory().unwrap();
    demo::seed(&store, teams_proto::time::now_ms()).unwrap();
    let other = "8:orgid:00000000-0000-0000-0000-000000000003";
    let cards = json!([{"contentType": "application/vnd.microsoft.teams.messaging-announcementBanner",
        "content": {"imageData": {"colorTheme": "green"}}}]);
    store
        .upsert_message(&row(
            "1000",
            None,
            other,
            "Sara Hassan",
            "Postgres 17 is scheduled for the 28th. Please check your services.",
            json!({"s": "Upgrade plan"}),
        ))
        .unwrap();
    for (i, t) in [
        "Staging first?",
        "Yes, on Tuesday.",
        "Rollback plan is in the wiki.",
    ]
    .iter()
    .enumerate()
    {
        let (from, name) = if i == 1 {
            (demo::ME, "Me")
        } else {
            (other, "Omar Khaled")
        };
        store
            .upsert_message(&row(
                &format!("{}", 1001 + i),
                Some("1000"),
                from,
                name,
                t,
                json!({}),
            ))
            .unwrap();
    }
    store
        .upsert_message(&row(
            "2000",
            None,
            other,
            "Mona Adel",
            "Release 2.4 is live, thank you all.",
            json!({"s": "Shipped", "c": cards.to_string(), "t": "Release 2.4 is live"}),
        ))
        .unwrap();
    let mut card = row(
        "3000",
        None,
        "28:bot",
        "Workflows",
        "Release readiness",
        json!({"c": release_card().to_string()}),
    );
    card.compose_ms += 1000;
    store.upsert_message(&card).unwrap();
    let mut notes_card = card.clone();
    notes_card.id = "3001".into();
    notes_card.conversation_id = NOTES.into();
    store.upsert_message(&notes_card).unwrap();
    let engine = Engine::new(
        Client::offline("shot").unwrap(),
        store,
        session::Config::default(),
        UiHandle::new(app.as_weak()),
        demo::ME.into(),
        "Me".into(),
    );
    engine
        .offline
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let run = |cmd: Cmd| {
        rt.block_on(async {
            engine.clone().handle(cmd).await;
            engine.render_dirty();
        })
    };
    match scene.as_str() {
        "card" => run(Cmd::SelectChat(NOTES.into())),
        "sections" => {
            for (chat, name) in [(BACKEND, "Operations"), ("19:standup@thread.v2", "Dev")] {
                run(Cmd::Lists(crate::backend::ListsCmd::NewSection {
                    move_chat: Some(chat.into()),
                    name: name.into(),
                }));
            }
            run(Cmd::Lists(crate::backend::ListsCmd::Mute(
                "19:admin@thread.v2".into(),
            )));
            run(Cmd::SelectChat(NOTES.into()));
        }
        _ => run(Cmd::SelectChannel(TECH.into(), TECH_TITLE.into())),
    }
    app.show().unwrap();
    let mut buf = vec![Rgb8Pixel::default(); (w * h) as usize];
    // Let the chat's fade-in (Motion.enter) finish, so the picture shows the settled screen.
    for _ in 0..10 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(50));
        slint::platform::update_timers_and_animations();
    }
    window.draw_if_needed(|r| {
        r.render(&mut buf, w as usize);
    });
    let raw: Vec<u8> = buf.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
    image::save_buffer(&out, &raw, w, h, image::ColorType::Rgb8).unwrap();
}

/// A channel's people come from the directory search; without the network (or when the search
/// fails) the people in the store whose name matches are offered instead.
#[test]
fn a_channel_mention_offers_people_from_the_store_at_once() {
    use crate::PeopleStore;
    use crate::backend::PeopleCmd;
    let h = channel_harness(0);
    let _log = wire(&h);
    h.engine.test_store(|s| {
        s.upsert_user(&store::UserRow {
            mri: "8:orgid:00000000-0000-0000-0000-0000000000f1".into(),
            display_name: "Salma Nabil".into(),
            email: None,
            avatar: None,
            updated_ms: 1,
        })
        .unwrap()
    });
    h.runner()(Cmd::People(PeopleCmd::MentionQuery(format!(
        "thread\t{TECH}\tsal"
    ))));
    let p = h.app.global::<PeopleStore>();
    let names: Vec<String> = p
        .get_mention_items()
        .iter()
        .map(|p| p.name.to_string())
        .collect();
    assert!(names.contains(&"Salma Nabil".to_string()), "{names:?}");
    assert!(
        !p.get_mention_loading(),
        "offline: nothing more is on its way"
    );
}
