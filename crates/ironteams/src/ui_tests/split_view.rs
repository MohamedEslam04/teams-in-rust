//! Split view: a second chat in a pane right of the open one, inside the main window. It takes the
//! pop-out window's path (`MediaStore` "split", "split-send" and "split-close"), so the engine
//! fills it, and its message box is the main composer, which sends through the engine's send
//! path to the pane's chat.

use super::*;
use crate::backend::MediaCmd;
use crate::{ComposeStore, MediaStore, PendingAttachment, SplitStore, VoiceRecStore};
use i_slint_backend_testing::AccessibleRole;

const CHANNEL: &str = "19:team1@thread.tacv2";

/// `MediaStore` commands go to the engine, as `main.rs` wires them.
fn wire_media(h: &Harness) {
    let run = h.runner();
    h.app.global::<MediaStore>().on_command(move |n, a| {
        if let Some(c) = MediaCmd::parse(&n, &a) {
            run(Cmd::Media(c));
        }
    });
}

fn open_split(h: &Harness, conv: &str) {
    h.app
        .global::<MediaStore>()
        .invoke_command("split".into(), conv.into());
}

/// The split pane, while it shows.
fn pane(app: &AppWindow) -> Option<ElementHandle> {
    ElementHandle::find_by_element_type_name(app, "ChatColumn").next()
}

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

/// The split pane's message box: the second composer of the window (the main one is first).
fn split_input(app: &AppWindow) -> ElementHandle {
    let boxes: Vec<_> =
        ElementHandle::find_by_element_id(app, "Composer::composer-input").collect();
    assert_eq!(boxes.len(), 2, "the main composer and the split pane's");
    boxes[1].clone()
}

fn count(app: &AppWindow, type_name: &str) -> usize {
    ElementHandle::find_by_element_type_name(app, type_name).count()
}

fn button(app: &AppWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(app, label)
        .find(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .unwrap_or_else(|| panic!("a {label:?} button"))
}

fn header_items(app: &AppWindow) -> Vec<String> {
    ElementHandle::find_by_element_type_name(app, "MenuItem")
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .map(|e| label(&e))
        .collect()
}

fn resize(app: &AppWindow, width: f32) {
    app.window().set_size(LogicalSize::new(width, 800.));
}

#[test]
fn the_split_pane_shows_a_second_chat_beside_the_open_one_and_sends_from_its_own_box() {
    let h = Harness::new();
    wire_media(&h);
    h.select(NOTES);
    let main_rows = h.app.get_messages().row_count();
    open_split(&h, BACKEND);

    let s = h.app.global::<SplitStore>();
    assert!(s.get_open());
    assert_eq!(s.get_conv_id(), BACKEND);
    assert_eq!(s.get_title(), "Backend Team");
    let before = s.get_messages().row_count();
    assert!(before > 0, "the split chat's messages are shown");
    assert_eq!(
        h.app.get_current_id(),
        NOTES,
        "the main pane keeps its chat"
    );

    // Right of the main conversation, inside the window.
    let p = pane(&h.app).expect("the split pane");
    let main = composer(&h.app);
    let (px, pw) = (p.absolute_position().x, p.size().width);
    assert!(
        px >= main.absolute_position().x + main.size().width - 0.5,
        "the pane ({px}) is right of the main composer"
    );
    assert!(pw >= 300. && px + pw <= 1200.5, "{px} + {pw}");

    // Its own box: Enter sends to the split chat, the main chat and its draft are untouched.
    split_input(&h.app).mock_single_click(PointerEventButton::Left);
    assert!(
        s.get_active(),
        "a click makes the split pane the active one"
    );
    type_text(&h.app, "from the split");
    enter(&h.app);
    assert_eq!(s.get_draft(), "");
    let msgs = s.get_messages();
    assert_eq!(msgs.row_count(), before + 1);
    assert_eq!(msgs.row_data(before).unwrap().plain, "from the split");
    assert_eq!(h.app.get_messages().row_count(), main_rows);
    assert_eq!(h.app.get_draft(), "");

    // Back in the main composer, the main pane is the active one again.
    composer(&h.app).mock_single_click(PointerEventButton::Left);
    assert!(!s.get_active());

    // Another chat from the list replaces the main pane only.
    h.select(BACKEND);
    assert_eq!(h.app.get_current_id(), BACKEND);
    assert!(s.get_open());
    assert_eq!(s.get_conv_id(), BACKEND);
    assert!(pane(&h.app).is_some());

    // X closes it and drops its rows.
    click(&button(&h.app, "Close split view"));
    assert!(!s.get_open());
    assert!(pane(&h.app).is_none());
    assert_eq!(s.get_messages().row_count(), 0);
}

#[test]
fn escape_in_the_split_pane_closes_it() {
    let h = Harness::new();
    wire_media(&h);
    h.select(NOTES);
    open_split(&h, BACKEND);
    split_input(&h.app).mock_single_click(PointerEventButton::Left);
    key(&h.app, Key::Escape, true);
    key(&h.app, Key::Escape, false);
    let s = h.app.global::<SplitStore>();
    assert!(!s.get_open());
    assert!(pane(&h.app).is_none());
    assert_eq!(h.app.get_current_id(), NOTES, "the main chat stays");
}

#[test]
fn channels_stay_in_the_main_pane() {
    let h = Harness::new();
    wire_media(&h);
    h.select(NOTES);
    open_split(&h, CHANNEL);
    assert!(!h.app.global::<SplitStore>().get_open());
    assert!(pane(&h.app).is_none());
}

#[test]
fn the_chat_header_menu_opens_the_chat_in_split_view_when_the_window_has_room() {
    let h = Harness::new();
    wire_media(&h);
    h.select(BACKEND);
    click(&button(&h.app, "More chat options"));
    click(
        &ElementHandle::find_by_element_type_name(&h.app, "MenuItem")
            .find(|e| label(e) == "Open in split view")
            .expect("Open in split view in the header menu"),
    );
    let s = h.app.global::<SplitStore>();
    assert!(s.get_open());
    assert_eq!(s.get_conv_id(), BACKEND);
    assert!(pane(&h.app).is_some());

    // Too narrow for two chats: the header does not offer it and the pane gives way until the
    // window is wide enough again.
    resize(&h.app, 960.);
    assert!(
        pane(&h.app).is_none(),
        "no room for the split pane at 960px"
    );
    click(&button(&h.app, "More chat options"));
    assert!(
        !header_items(&h.app).contains(&"Open in split view".to_string()),
        "{:?}",
        header_items(&h.app)
    );
    resize(&h.app, 1200.);
    assert!(pane(&h.app).is_some(), "back once the window is wide again");
}

#[test]
fn a_split_box_that_goes_with_the_keyboard_no_longer_counts_as_in_use() {
    let h = Harness::new();
    wire_media(&h);
    h.select(NOTES);
    open_split(&h, BACKEND);
    split_input(&h.app).mock_single_click(PointerEventButton::Left);
    testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    let s = h.app.global::<SplitStore>();
    assert!(s.get_box_focused());
    resize(&h.app, 960.);
    assert!(pane(&h.app).is_none());
    testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    assert!(s.get_open(), "it comes back with the room");
    assert!(!s.get_box_focused());
}

#[test]
fn opening_it_in_a_narrow_window_says_to_make_the_window_wider() {
    let h = Harness::new();
    wire_media(&h);
    h.select(NOTES);
    resize(&h.app, 960.);
    open_split(&h, BACKEND);
    assert!(pane(&h.app).is_none());
    assert!(
        h.app.get_banner().contains("wider"),
        "{:?}",
        h.app.get_banner()
    );
    resize(&h.app, 1200.);
    assert!(pane(&h.app).is_some());
}

#[test]
fn the_divider_drags_the_split_pane_wider_and_keeps_both_panes_readable() {
    let h = Harness::new();
    wire_media(&h);
    h.select(NOTES);
    open_split(&h, BACKEND);
    let width = || pane(&h.app).expect("the split pane").size().width;
    let before = width();
    let divider = ElementHandle::find_by_accessible_label(&h.app, "Split view width")
        .next()
        .expect("the split divider");
    let p = divider.absolute_position();
    let s = divider.size();
    let at = LogicalPosition::new(p.x + s.width / 2., p.y + s.height / 2.);
    let w = h.app.window();
    w.dispatch_event(WindowEvent::PointerMoved { position: at });
    w.dispatch_event(WindowEvent::PointerPressed {
        position: at,
        button: PointerEventButton::Left,
    });
    w.dispatch_event(WindowEvent::PointerMoved {
        position: LogicalPosition::new(at.x - 30., at.y),
    });
    w.dispatch_event(WindowEvent::PointerReleased {
        position: LogicalPosition::new(at.x - 30., at.y),
        button: PointerEventButton::Left,
    });
    let after = width();
    assert!(
        (after - (before + 30.)).abs() < 1.,
        "dragged left by 30px: {before} -> {after}"
    );

    // Far to the left: the main conversation keeps its minimum width.
    let p = divider.absolute_position();
    let at = LogicalPosition::new(p.x + s.width / 2., p.y + s.height / 2.);
    w.dispatch_event(WindowEvent::PointerPressed {
        position: at,
        button: PointerEventButton::Left,
    });
    w.dispatch_event(WindowEvent::PointerMoved {
        position: LogicalPosition::new(at.x - 600., at.y),
    });
    w.dispatch_event(WindowEvent::PointerReleased {
        position: LogicalPosition::new(at.x - 600., at.y),
        button: PointerEventButton::Left,
    });
    // The main conversation starts left of its composer box; the divider stays 300px past it.
    let room = divider.absolute_position().x - composer(&h.app).absolute_position().x;
    assert!(room >= 300., "the main conversation keeps room: {room}");
}
#[test]
fn the_split_pane_has_the_main_composer_and_a_header_with_the_chats_picture() {
    let h = Harness::new();
    wire_media(&h);
    h.select(NOTES);
    assert_eq!(count(&h.app, "ComposerToolbar"), 1);
    open_split(&h, BACKEND);
    assert_eq!(
        count(&h.app, "ComposerToolbar"),
        2,
        "the pane's box has the main composer's toolbar"
    );
    let p = pane(&h.app).expect("the split pane");
    let px = p.absolute_position().x;
    let in_pane = |label: &str| {
        ElementHandle::find_by_accessible_label(&h.app, label)
            .filter(|e| e.absolute_position().x >= px)
            .count()
    };
    assert_eq!(in_pane("Attach file"), 1, "Attach in the pane");
    assert_eq!(in_pane("Show formatting options"), 1, "Format in the pane");
    // A group chat without a photo shows the group glyph, as the open chat's header does.
    let s = h.app.global::<SplitStore>();
    assert_eq!(s.get_kind(), "group");
    assert_eq!(in_pane("Group chat"), 1);

    // A 1:1 chat: the other person's initials and their presence on the picture.
    let ahmed = "8:orgid:00000000-0000-0000-0000-000000000002";
    h.engine.test_set_presence(ahmed, "Busy");
    open_split(
        &h,
        "19:00000000-0000-0000-0000-000000000001_00000000-0000-0000-0000-000000000002@unq.gbl.spaces",
    );
    assert_eq!(s.get_person(), ahmed);
    assert_eq!(s.get_presence(), "Busy");
    assert_eq!(s.get_initials(), "AA");
    assert_eq!(s.get_kind(), "chat");

    click(&button(&h.app, "Close split view"));
    assert_eq!(count(&h.app, "ComposerToolbar"), 1);
}

#[test]
fn the_box_in_use_follows_the_focus_and_the_engine_writes_to_its_chat() {
    let h = Harness::new();
    wire_media(&h);
    wire_compose(&h);
    h.select(NOTES);
    open_split(&h, BACKEND);
    let compose = h.app.global::<ComposeStore>();
    split_input(&h.app).mock_single_click(PointerEventButton::Left);
    assert_eq!(compose.get_in_use(), "split");
    assert_eq!(h.engine.compose_to_for_test().as_deref(), Some(BACKEND));

    composer(&h.app).mock_single_click(PointerEventButton::Left);
    assert_eq!(compose.get_in_use(), "main");
    assert_eq!(h.engine.compose_to_for_test(), None);

    // A toolbar button of the pane's box makes it the one in use before it acts.
    let px = pane(&h.app).expect("the split pane").absolute_position().x;
    let format = ElementHandle::find_by_accessible_label(&h.app, "Show formatting options")
        .find(|e| e.absolute_position().x >= px)
        .expect("the pane's Format button");
    click(&format);
    assert_eq!(compose.get_in_use(), "split");
    assert_eq!(h.engine.compose_to_for_test().as_deref(), Some(BACKEND));

    // Closing the pane gives the keys back to the open chat's box.
    click(&button(&h.app, "Close split view"));
    assert_eq!(compose.get_in_use(), "main");
    assert_eq!(h.engine.compose_to_for_test(), None);
}

#[test]
fn only_the_box_in_use_shows_the_chips_and_the_recorder() {
    let h = Harness::new();
    wire_media(&h);
    h.select(NOTES);
    open_split(&h, BACKEND);
    h.app
        .set_pending_attachments(ModelRc::new(VecModel::from(vec![PendingAttachment {
            name: "report.pdf".into(),
            detail: "1.2 MB".into(),
            ..Default::default()
        }])));
    h.app
        .global::<VoiceRecStore>()
        .set_state("recording".into());
    let px = pane(&h.app).expect("the split pane").absolute_position().x;
    let where_is = |type_name: &str| -> Vec<bool> {
        ElementHandle::find_by_element_type_name(&h.app, type_name)
            .map(|e| e.absolute_position().x >= px)
            .collect()
    };
    // The open chat's box is in use.
    composer(&h.app).mock_single_click(PointerEventButton::Left);
    assert_eq!(where_is("ComposerAttachments"), [false]);
    assert_eq!(where_is("VoiceRecorderBar"), [false]);

    split_input(&h.app).mock_single_click(PointerEventButton::Left);
    assert_eq!(where_is("ComposerAttachments"), [true]);
    assert_eq!(where_is("VoiceRecorderBar"), [true]);
    h.app.global::<VoiceRecStore>().set_state("idle".into());
}

#[test]
fn the_split_box_sends_its_importance_and_never_to_the_open_chat() {
    let h = Harness::new();
    wire_media(&h);
    h.select(NOTES);
    open_split(&h, BACKEND);
    let before = h
        .engine
        .test_store(|st| st.outbox_for(BACKEND).unwrap().len());
    split_input(&h.app).mock_single_click(PointerEventButton::Left);
    let s = h.app.global::<SplitStore>();
    s.set_urgent(true);
    type_text(&h.app, "right now");
    enter(&h.app);
    assert!(!s.get_urgent(), "used up by the send");
    let queued = h.engine.test_store(|st| st.outbox_for(BACKEND).unwrap());
    assert_eq!(queued.len(), before + 1);
    let last = queued.last().unwrap();
    assert!(last.html.contains("right now"), "{}", last.html);
    assert_eq!(last.importance, "urgent");
    assert!(
        h.engine
            .test_store(|st| st.outbox_for(NOTES).unwrap())
            .is_empty(),
        "nothing for the open chat"
    );
    assert_eq!(h.app.get_draft(), "");
}

// ---- the pop-out window's message box: the same composer, in a window with globals of its own ----

/// Lets the window run its timers and layout for a few frames.
fn settle() {
    for _ in 0..4 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
}

fn open_popout(h: &Harness, conv: &str) -> crate::ChatWindow {
    h.app
        .global::<MediaStore>()
        .invoke_command("popout".into(), conv.into());
    let cw = crate::ui::popout::popout_window().expect("the pop-out window");
    cw.window().set_size(LogicalSize::new(560., 680.));
    cw
}

#[test]
fn the_pop_out_has_the_main_composer_and_its_box_writes_to_its_own_chat() {
    let h = Harness::new();
    wire_media(&h);
    let chosen = Rc::new(RefCell::new(Vec::<(String, String)>::new()));
    {
        // Recorded, and made the box in use in both windows as `popout::install` does (this
        // handler takes its place).
        let c = chosen.clone();
        let weak = slint::ComponentHandle::as_weak(&h.app);
        h.app
            .global::<ComposeStore>()
            .on_choose(move |which, conv| {
                c.borrow_mut().push((which.to_string(), conv.to_string()));
                if let Some(app) = weak.upgrade() {
                    app.global::<ComposeStore>().set_in_use(which.clone());
                    if let Some(cw) = crate::ui::popout::popout_window() {
                        cw.global::<ComposeStore>().set_in_use(which);
                    }
                }
            });
    }
    h.select(NOTES);
    let cw = open_popout(&h, BACKEND);
    assert_eq!(
        ElementHandle::find_by_element_type_name(&cw, "ComposerToolbar").count(),
        1,
        "the main composer's toolbar"
    );
    assert_eq!(
        ElementHandle::find_by_accessible_label(&cw, "Show formatting options").count(),
        1
    );

    // Its box is used (the composer reports it through `ComposeStore.choose`, which the window
    // forwards): the box in use is the pop-out's in both windows, and the main window heard the
    // chat. Typing in its box is checked below
    // (`the_pop_out_box_has_a_line_to_type_in_and_takes_a_click_and_keys`).
    cw.global::<ComposeStore>()
        .invoke_choose("popout".into(), BACKEND.into());
    assert_eq!(cw.global::<ComposeStore>().get_in_use(), "popout");
    assert_eq!(h.app.global::<ComposeStore>().get_in_use(), "popout");
    assert_eq!(
        chosen.borrow().last().cloned(),
        Some(("popout".to_string(), BACKEND.to_string()))
    );

    // What the box sends goes to the pop-out's chat with the importance chosen in it, never to
    // the open chat.
    cw.set_urgent(true);
    cw.invoke_send("from the window".into());
    let queued = h.engine.test_store(|st| st.outbox_for(BACKEND).unwrap());
    let last = queued.last().expect("queued for the pop-out's chat");
    assert!(last.html.contains("from the window"), "{}", last.html);
    assert_eq!(last.importance, "urgent");
    assert!(
        h.engine
            .test_store(|st| st.outbox_for(NOTES).unwrap())
            .is_empty()
    );
    assert_eq!(h.app.get_draft(), "");
}

#[test]
fn the_pop_out_box_has_a_line_to_type_in_and_takes_a_click_and_keys() {
    // Its composer is built with the window, before `popout::wire_composer` gives its `LineApi`
    // the main window's functions: the editor's first split came back empty and the box had no
    // input at all (seen live: no click or key reached it).
    let h = Harness::new();
    wire_media(&h);
    h.select(NOTES);
    let cw = open_popout(&h, BACKEND);
    cw.show().unwrap();
    settle();
    assert_eq!(
        ElementHandle::find_by_element_id(&cw, "LineEditor::ti").count(),
        1,
        "one line input in the box"
    );
    ElementHandle::find_by_element_id(&cw, "Composer::composer-input")
        .next()
        .expect("the pop-out's box")
        .mock_single_click(PointerEventButton::Left);
    settle();
    for ch in "hi".chars() {
        cw.window()
            .dispatch_event(WindowEvent::KeyPressed { text: ch.into() });
        cw.window()
            .dispatch_event(WindowEvent::KeyReleased { text: ch.into() });
    }
    settle();
    assert_eq!(
        cw.get_draft(),
        "hi",
        "the keys typed into the pop-out's box"
    );
}

#[test]
fn the_pop_out_shows_the_main_windows_composer_state_while_its_box_is_in_use() {
    let h = Harness::new();
    wire_media(&h);
    h.select(NOTES);
    let cw = open_popout(&h, BACKEND);
    h.app
        .set_pending_attachments(ModelRc::new(VecModel::from(vec![PendingAttachment {
            name: "report.pdf".into(),
            detail: "1.2 MB".into(),
            ..Default::default()
        }])));
    h.app
        .global::<VoiceRecStore>()
        .set_state("recording".into());
    crate::ui::popout::mirror(&h.app);
    let count_in =
        |type_name: &str| ElementHandle::find_by_element_type_name(&cw, type_name).count();
    // The open chat's box is in use: the pop-out draws neither.
    h.app.global::<ComposeStore>().set_in_use("main".into());
    cw.global::<ComposeStore>().set_in_use("main".into());
    assert_eq!(count_in("ComposerAttachments"), 0);
    assert_eq!(count_in("VoiceRecorderBar"), 0);
    cw.global::<ComposeStore>().set_in_use("popout".into());
    assert_eq!(count_in("ComposerAttachments"), 1);
    assert_eq!(count_in("VoiceRecorderBar"), 1);
    h.app.global::<VoiceRecStore>().set_state("idle".into());
    crate::ui::popout::mirror(&h.app);
    assert_eq!(count_in("VoiceRecorderBar"), 0);
}

#[test]
fn the_pop_out_header_shows_the_persons_picture_and_presence() {
    let h = Harness::new();
    wire_media(&h);
    h.select(NOTES);
    let ahmed = "8:orgid:00000000-0000-0000-0000-000000000002";
    h.engine.test_set_presence(ahmed, "Away");
    let cw = open_popout(
        &h,
        "19:00000000-0000-0000-0000-000000000001_00000000-0000-0000-0000-000000000002@unq.gbl.spaces",
    );
    assert_eq!(cw.get_person(), ahmed);
    assert_eq!(cw.get_presence(), "Away");
    assert_eq!(cw.get_initials(), "AA");
    assert_eq!(cw.get_kind(), "chat");
}

#[test]
fn the_pop_out_has_dictation_when_settings_turn_it_on() {
    let h = Harness::new();
    wire_media(&h);
    h.select(NOTES);
    h.app.global::<crate::SettingsStore>().set_dictation(true);
    let toggled = Rc::new(RefCell::new(0));
    {
        let t = toggled.clone();
        h.app
            .global::<crate::DictationStore>()
            .on_toggle(move || *t.borrow_mut() += 1);
    }
    let cw = open_popout(&h, BACKEND);
    // The switch is copied into the window, so its toolbar has the button.
    assert!(cw.global::<crate::SettingsStore>().get_dictation());
    assert_eq!(
        ElementHandle::find_by_accessible_label(&cw, "Dictate: speak to type (Ctrl+Shift+S)")
            .count(),
        1
    );
    // Its button reaches the engine through the main window's store.
    cw.global::<crate::DictationStore>().invoke_toggle();
    assert_eq!(*toggled.borrow(), 1);
    // The panel follows the main window's state.
    h.app
        .global::<crate::DictationStore>()
        .set_state("listening".into());
    crate::ui::popout::mirror_dictation(&h.app);
    assert_eq!(
        cw.global::<crate::DictationStore>().get_state(),
        "listening"
    );
}
