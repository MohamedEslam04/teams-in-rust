//! "Waiting on me" through the real window: the chip next to Catch up counts the chats waiting
//! on my reply and opens their list; Reply opens the chat (a channel by its title), Done sends
//! the command; nothing waiting draws no chip.

use super::*;
use crate::{WaitingRow, WaitingStore};

fn row(id: &str, sender: &str, mention: bool, channel: bool) -> WaitingRow {
    WaitingRow {
        conversation_id: id.into(),
        message_id: format!("m-{id}").into(),
        channel,
        title: "Agent backend".into(),
        sender: sender.into(),
        initials: "MK".into(),
        mention,
        hours: 3,
        minutes: 10,
        text: "can you review it?".into(),
        ..Default::default()
    }
}

type Cmds = Rc<RefCell<Vec<(String, String)>>>;

/// Mona (a 1:1 chat) and Youssef (mentioned me in a channel) wait; chats and channels opened and
/// the commands sent are logged.
fn app_with_waiting() -> (AppWindow, Log, Cmds) {
    let app = app_with_messages(vec![]);
    let store = app.global::<WaitingStore>();
    store.set_items(ModelRc::new(VecModel::from(vec![
        row("c1", "Mona Kamal", false, false),
        row("ch1", "Youssef Adel", true, true),
    ])));
    let log = Log::default();
    let l = log.clone();
    app.on_select_chat(move |id| l.borrow_mut().push(format!("chat {id}")));
    let l = log.clone();
    app.on_select_channel(move |id, title| l.borrow_mut().push(format!("channel {id} {title}")));
    let cmds = Cmds::default();
    let c = cmds.clone();
    store.on_command(move |name, arg| c.borrow_mut().push((name.to_string(), arg.to_string())));
    (app, log, cmds)
}

fn open_list(app: &AppWindow) {
    let chip = find_label(app, "Waiting on me · 2");
    assert!(!chip.is_empty(), "a chip with the waiting count");
    chip[0].mock_single_click(PointerEventButton::Left);
    assert!(
        app.global::<WaitingStore>().get_open(),
        "the chip opens the list"
    );
}

fn buttons(app: &AppWindow, id: &str) -> Vec<ElementHandle> {
    ElementHandle::find_by_element_id(app, id).collect()
}

#[test]
fn the_chip_counts_the_waiting_chats_and_opens_their_list() {
    let (app, _, _) = app_with_waiting();
    assert!(
        find_label(&app, "Read, not answered").is_empty(),
        "closed at first"
    );
    open_list(&app);
    assert!(!find_label(&app, "Read, not answered").is_empty());
    assert!(
        !find_label(
            &app,
            "Mona Kamal, 1:1 chat, waiting 3h 10m: can you review it?"
        )
        .is_empty()
    );
    assert!(
        !find_label(
            &app,
            "Youssef Adel, Mentioned you in Agent backend, waiting 3h 10m: can you review it?"
        )
        .is_empty()
    );
    // The chip again closes it.
    find_label(&app, "Waiting on me · 2")[0].mock_single_click(PointerEventButton::Left);
    assert!(!app.global::<WaitingStore>().get_open());
}

#[test]
fn reply_opens_the_chat_or_the_channel_and_closes_the_list() {
    let (app, log, _) = app_with_waiting();
    open_list(&app);
    let reply = buttons(&app, "WaitingItem::replybtn");
    assert_eq!(reply.len(), 2, "one Reply per row");
    reply[0].mock_single_click(PointerEventButton::Left);
    assert_eq!(*log.borrow(), vec!["chat c1"]);
    assert!(!app.global::<WaitingStore>().get_open());
    open_list(&app);
    buttons(&app, "WaitingItem::replybtn")[1].mock_single_click(PointerEventButton::Left);
    assert_eq!(*log.borrow(), vec!["chat c1", "channel ch1 Agent backend"]);
}

#[test]
fn done_sends_the_chat_and_its_message() {
    let (app, log, cmds) = app_with_waiting();
    open_list(&app);
    buttons(&app, "WaitingItem::donebtn")[1].mock_single_click(PointerEventButton::Left);
    assert_eq!(
        *cmds.borrow(),
        vec![("done".to_string(), "ch1\tm-ch1".to_string())]
    );
    assert!(log.borrow().is_empty(), "Done opens nothing");
}

#[test]
fn nothing_waiting_draws_no_chip_and_catch_up_keeps_its_own() {
    let app = app_with_messages(vec![]);
    app.set_chats_main(ModelRc::new(VecModel::from(vec![
        super::catch_up::unread_row("c2", "Omar", false),
    ])));
    assert!(find_label(&app, "Waiting on me · 0").is_empty());
    assert!(
        !find_label(&app, "Catch up · 1").is_empty(),
        "Catch up alone in the row"
    );
    // With something waiting, both chips show.
    app.global::<WaitingStore>()
        .set_items(ModelRc::new(VecModel::from(vec![row(
            "c1", "Mona", false, false,
        )])));
    assert!(!find_label(&app, "Waiting on me · 1").is_empty());
    assert!(!find_label(&app, "Catch up · 1").is_empty());
}
