//! Selecting across messages, as Teams on the web does: a press in a message and a drag up or down
//! past it selects every message from there to the one under the pointer, Ctrl+C copies them as
//! text, and a click, Esc or typing in the composer clears it. A drag inside one message stays
//! that text's own selection. The pointer goes through `msg_select::Pointer` first, as the winit
//! hooks in `main.rs` and `ui/popout.rs` send it, then to the window.

use super::*;
use crate::msg_select::Pointer;
use crate::{ChatWindow, MediaStore, MessagePointer, MsgSelect};
use std::time::Duration;

fn settle() {
    for _ in 0..4 {
        testing::mock_elapsed_time(Duration::from_millis(16));
    }
}

fn said(id: &str, sender: &str, time: &str, text: &str, mine: bool) -> Msg {
    Msg {
        sender: sender.into(),
        time: time.into(),
        ..msg(id, text, mine)
    }
}

fn history_line(id: &str, text: &str) -> Msg {
    Msg {
        id: id.into(),
        system: true,
        plain: text.into(),
        ..Default::default()
    }
}

fn four() -> Vec<Msg> {
    vec![
        said("m1", "Sara Ali", "10:00", "Are we still on?", false),
        said("m2", "Me", "10:01", "Yes, at noon", true),
        history_line("m3", "Sara added Omar to the chat."),
        said("m4", "Omar", "10:03", "مرحبا بالجميع", false),
    ]
}

fn media_log(app: &AppWindow) -> Log {
    let log = Log::default();
    let l = log.clone();
    app.global::<MediaStore>()
        .on_command(move |n, a| l.borrow_mut().push(format!("media {n} {a}")));
    log
}

fn mid(e: &ElementHandle) -> LogicalPosition {
    let (p, s) = (e.absolute_position(), e.size());
    LogicalPosition::new(p.x + s.width / 2., p.y + s.height / 2.)
}

fn by_y(mut v: Vec<ElementHandle>) -> Vec<ElementHandle> {
    v.sort_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
    v
}

/// The words of the messages on screen, top to bottom.
fn texts<C: ComponentHandle>(w: &C) -> Vec<ElementHandle> {
    by_y(ElementHandle::find_by_element_type_name(w, "MessageText").collect())
}

/// The rows drawn as selected across messages.
fn washed<C: ComponentHandle>(w: &C) -> usize {
    ElementHandle::find_by_element_id(w, "MessageRow::sel-wash").count()
}

/// The left button of a window, through `Pointer` first as the window's event hook does.
struct Mouse<'a, C: ComponentHandle> {
    w: &'a C,
    left: Pointer,
    /// The window's own press handling before the press (true: the press is on the message menu).
    on_press: fn(&C, LogicalPosition) -> bool,
    /// The window's own release handling for a click (not a drag).
    on_click: fn(&C),
}

impl<'a, C> Mouse<'a, C>
where
    C: ComponentHandle,
    for<'b> MsgSelect<'b>: slint::Global<'b, C>,
{
    fn sel(&self) -> MsgSelect<'_> {
        self.w.global::<MsgSelect>()
    }
    fn to(&self, at: LogicalPosition) {
        self.left.moved(&self.sel(), at);
        self.w
            .window()
            .dispatch_event(WindowEvent::PointerMoved { position: at });
        settle();
    }
    fn down(&self, at: LogicalPosition) {
        self.to(at);
        let in_menu = (self.on_press)(self.w, at);
        self.left.pressed(&self.sel(), at, in_menu);
        self.w.window().dispatch_event(WindowEvent::PointerPressed {
            position: at,
            button: PointerEventButton::Left,
        });
        settle();
    }
    fn up(&self, at: LogicalPosition) {
        self.to(at);
        if !self.left.released(&self.sel()) {
            (self.on_click)(self.w);
        }
        self.w
            .window()
            .dispatch_event(WindowEvent::PointerReleased {
                position: at,
                button: PointerEventButton::Left,
            });
        settle();
    }
    /// Presses at `from`, moves in steps to `to` and lets go there.
    fn drag(&self, from: LogicalPosition, to: LogicalPosition) {
        self.down(from);
        for k in 1..=8 {
            let t = k as f32 / 8.;
            self.to(LogicalPosition::new(
                from.x + (to.x - from.x) * t,
                from.y + (to.y - from.y) * t,
            ));
        }
        self.up(to);
    }
    fn click(&self, at: LogicalPosition) {
        self.down(at);
        self.up(at);
    }
}

fn main_mouse(app: &AppWindow) -> Mouse<'_, AppWindow> {
    Mouse {
        w: app,
        left: Pointer::default(),
        // As `main.rs`: a press outside the message menu closes it first.
        on_press: |a, at| {
            crate::pointer_pressed(a, at);
            a.get_menu_open()
        },
        on_click: crate::left_click_released,
    }
}

fn chord<C: ComponentHandle>(w: &C, ch: char) {
    let key = |text: SharedString, pressed: bool| {
        w.window().dispatch_event(if pressed {
            WindowEvent::KeyPressed { text }
        } else {
            WindowEvent::KeyReleased { text }
        })
    };
    key(Key::Control.into(), true);
    key(ch.to_string().into(), true);
    key(ch.to_string().into(), false);
    key(Key::Control.into(), false);
}

fn copies(log: &Log) -> Vec<String> {
    log.borrow()
        .iter()
        .filter(|l| l.starts_with("media text-copy"))
        .cloned()
        .collect()
}

const FOUR_COPIED: &str = "media text-copy Sara Ali, 10:00\nAre we still on?\n\nMe, 10:01\nYes, at noon\n\nSara added Omar to the chat.\n\nOmar, 10:03\nمرحبا بالجميع";

#[test]
fn a_drag_from_one_message_down_to_another_selects_every_message_between_and_ctrl_c_copies_them() {
    let app = app_with_messages(four());
    let log = media_log(&app);
    let mouse = main_mouse(&app);
    let t = texts(&app);
    assert_eq!(
        t.len(),
        3,
        "three messages have words (the fourth is a history line)"
    );

    mouse.drag(mid(&t[0]), mid(&t[2]));
    let sel = app.global::<MsgSelect>();
    assert!(sel.get_active(), "the drag selects across messages");
    assert_eq!((sel.get_anchor(), sel.get_focus()), (0, 3));
    assert_eq!(
        washed(&app),
        4,
        "mine, theirs and the history line between are selected"
    );

    chord(&app, 'c');
    assert_eq!(copies(&log), [FOUR_COPIED]);
    assert!(sel.get_active(), "copying keeps the selection");
}

#[test]
fn a_drag_upwards_copies_in_reading_order_too() {
    let app = app_with_messages(four());
    let log = media_log(&app);
    let mouse = main_mouse(&app);
    let t = texts(&app);
    mouse.drag(mid(&t[2]), mid(&t[0]));
    let sel = app.global::<MsgSelect>();
    assert_eq!((sel.get_anchor(), sel.get_focus()), (3, 0));
    chord(&app, 'c');
    assert_eq!(copies(&log), [FOUR_COPIED]);
}

#[test]
fn a_drag_inside_one_message_stays_its_own_text_selection() {
    let app = app_with_messages(four());
    let log = media_log(&app);
    let mouse = main_mouse(&app);
    let clicks = app.global::<MessagePointer>().get_left_clicks();
    let t = texts(&app);
    let (p, s) = (t[0].absolute_position(), t[0].size());
    let y = p.y + s.height / 2.;
    mouse.drag(
        LogicalPosition::new(p.x + 1., y),
        LogicalPosition::new(p.x + s.width - 1., y),
    );
    let sel = app.global::<MsgSelect>();
    assert!(!sel.get_active(), "nothing is selected across messages");
    assert_eq!(washed(&app), 0);
    assert_eq!(
        app.global::<MessagePointer>().get_left_clicks(),
        clicks,
        "a drag is no click, so the text keeps the keyboard and its selection"
    );
    chord(&app, 'c');
    assert!(
        copies(&log).is_empty(),
        "Ctrl+C is the text's own copy: {:?}",
        log.borrow()
    );
}

#[test]
fn esc_a_click_or_typing_in_the_composer_clears_the_selection() {
    let app = app_with_messages(four());
    let mouse = main_mouse(&app);
    let t = texts(&app);
    let sel = app.global::<MsgSelect>();

    mouse.drag(mid(&t[0]), mid(&t[1]));
    assert!(sel.get_active());
    key(&app, Key::Escape, true);
    key(&app, Key::Escape, false);
    settle();
    assert!(!sel.get_active(), "Esc clears it");
    assert_eq!(washed(&app), 0);

    mouse.drag(mid(&t[0]), mid(&t[1]));
    assert!(sel.get_active());
    mouse.click(mid(&composer(&app)));
    assert!(!sel.get_active(), "a click elsewhere clears it");
    assert_eq!(washed(&app), 0);

    // From the bubble's edge (not its words), so the composer keeps the keyboard.
    let rows = by_y(rows(&app));
    let edge = |r: &ElementHandle| {
        let (p, s) = (r.absolute_position(), r.size());
        LogicalPosition::new(p.x + 4., p.y + s.height / 2.)
    };
    mouse.drag(edge(&rows[0]), edge(&rows[1]));
    assert!(sel.get_active());
    type_text(&app, "x");
    settle();
    assert!(!sel.get_active(), "typing in the composer clears it");
    assert_eq!(app.get_draft(), "x", "and the key still types");
}

#[test]
fn letting_go_over_a_link_after_a_drag_opens_nothing_but_a_click_on_it_does() {
    let mut msgs = four();
    msgs[3] = Msg {
        // Wider than the bubble's header, so the middle of the words is on the link.
        body: slint::StyledText::from_markdown(
            "[the plan for the whole of next quarter](https://example.com/plan)",
        )
        .unwrap(),
        ..said(
            "m4",
            "Omar",
            "10:03",
            "the plan for the whole of next quarter",
            false,
        )
    };
    let app = app_with_messages(msgs);
    let opened = Log::default();
    let o = opened.clone();
    app.on_open_url(move |u| o.borrow_mut().push(u.to_string()));
    let mouse = main_mouse(&app);
    let t = texts(&app);

    mouse.drag(mid(&t[0]), mid(&t[2]));
    assert!(app.global::<MsgSelect>().get_active());
    assert!(opened.borrow().is_empty(), "{:?}", opened.borrow());

    mouse.click(mid(&t[2]));
    assert!(!app.global::<MsgSelect>().get_active());
    assert_eq!(*opened.borrow(), ["https://example.com/plan"]);
}

#[test]
fn the_message_menu_copy_text_copies_the_selection() {
    let app = app_with_messages(four());
    let log = media_log(&app);
    let mouse = main_mouse(&app);
    let t = texts(&app);
    mouse.drag(mid(&t[0]), mid(&t[2]));
    // A right click on the selection opens the menu (`main.rs` counts the right button going up).
    let at = mid(&t[1]);
    mouse.to(at);
    app.window().dispatch_event(WindowEvent::PointerPressed {
        position: at,
        button: PointerEventButton::Right,
    });
    crate::right_click_released(&app);
    app.window().dispatch_event(WindowEvent::PointerReleased {
        position: at,
        button: PointerEventButton::Right,
    });
    settle();
    assert!(app.get_menu_open());
    assert!(
        app.global::<MsgSelect>().get_active(),
        "a right click keeps the selection"
    );
    mouse.click(mid(&menu_item(&app, "Copy text")));
    assert_eq!(copies(&log), [FOUR_COPIED]);
}

#[test]
fn dragging_past_the_top_of_the_list_scrolls_it_and_selects_on() {
    let msgs: Vec<Msg> = (0..40)
        .map(|i| {
            said(
                &format!("m{i}"),
                "Sara",
                "10:00",
                &format!("line {i}"),
                i % 2 == 0,
            )
        })
        .collect();
    let app = app_with_messages(msgs);
    let mouse = main_mouse(&app);
    let t = texts(&app);
    let first_shown = t
        .iter()
        .find(|e| e.absolute_position().y > 120.)
        .expect("a message on screen")
        .clone();
    mouse.down(mid(&first_shown));
    mouse.to(LogicalPosition::new(
        mid(&first_shown).x,
        mid(&first_shown).y - 10.,
    ));
    mouse.to(LogicalPosition::new(mid(&first_shown).x, 2.));
    let sel = app.global::<MsgSelect>();
    let reached = sel.get_focus();
    for _ in 0..30 {
        testing::mock_elapsed_time(Duration::from_millis(16));
        // A frame: the list builds the rows that scrolled into view (drawing does it in the app).
        let _ = texts(&app);
    }
    assert!(sel.get_active());
    assert!(
        sel.get_focus() < reached,
        "the list scrolled up under the pointer: focus {} then {} (at the bottom: {})",
        reached,
        sel.get_focus(),
        app.get_at_bottom()
    );
}

#[test]
fn a_pop_out_window_selects_and_copies_across_its_messages() {
    init_platform();
    let cw = ChatWindow::new().unwrap();
    crate::msg_select::wire_popout(&cw);
    cw.window().set_size(LogicalSize::new(600., 700.));
    cw.set_messages(ModelRc::new(VecModel::from(four())));
    cw.show().unwrap();
    settle();
    let log = Log::default();
    let l = log.clone();
    cw.global::<MediaStore>()
        .on_command(move |n, a| l.borrow_mut().push(format!("media {n} {a}")));
    let mouse = Mouse {
        w: &cw,
        left: Pointer::default(),
        on_press: |_, _| false,
        on_click: |_| {},
    };
    let t = texts(&cw);
    mouse.drag(mid(&t[0]), mid(&t[2]));
    assert!(cw.global::<MsgSelect>().get_active());
    assert_eq!(washed(&cw), 4);
    chord(&cw, 'c');
    assert_eq!(copies(&log), [FOUR_COPIED]);
}
