//! Moving around a long chat (plans/chat.md 5.11) through the real window: the first message, a
//! date, a reply's original, the "↑ New messages" button and Ctrl+F. `PeopleStore` and
//! `FindStore` commands run on the engine as `main.rs` wires them; the engine has no network, so a
//! jump lands on what the cache holds.

use super::*;
use crate::backend::{FindCmd, PeopleCmd};
use crate::{FindStore, PeopleStore};
use i_slint_backend_testing::AccessibleRole;
use store::MessageRow;

const DAY: i64 = 86_400_000;

fn note(id: &str, ms: i64, html: &str) -> MessageRow {
    MessageRow {
        id: id.into(),
        conversation_id: NOTES.into(),
        parent_id: None,
        sender_mri: demo::ME.into(),
        sender_name: "Me".into(),
        compose_ms: ms,
        edited_ms: None,
        deleted: false,
        message_type: "RichText/Html".into(),
        content_html: html.into(),
        client_message_id: None,
        reactions_json: "{}".into(),
    }
}

/// The demo cache plus `rows`; every `PeopleStore` and `FindStore` command is recorded and run.
fn harness(rows: &[MessageRow]) -> (Harness, Log) {
    harness_with(rows, Harness::with_store)
}

/// [`harness`] with the harness `make` builds on the store.
fn harness_with(rows: &[MessageRow], make: impl FnOnce(Store) -> Harness) -> (Harness, Log) {
    let store = Store::open_in_memory().unwrap();
    demo::seed(&store, teams_proto::time::now_ms()).unwrap();
    for r in rows {
        store.upsert_message(r).unwrap();
    }
    let h = make(store);
    let log = Log::default();
    let (run, l) = (h.runner(), log.clone());
    h.app.global::<PeopleStore>().on_command(move |name, arg| {
        l.borrow_mut().push(format!("{name} {arg}"));
        if let Some(c) = PeopleCmd::parse(&name, &arg) {
            run(Cmd::People(c));
        }
    });
    let (run, l) = (h.runner(), log.clone());
    h.app.global::<FindStore>().on_command(move |name, arg| {
        l.borrow_mut().push(format!("{name} {arg}"));
        if let Some(c) = FindCmd::parse(&name, &arg) {
            run(Cmd::Find(c));
        }
    });
    (h, log)
}

fn flashed(app: &AppWindow) -> Vec<String> {
    app.get_messages()
        .iter()
        .filter(|m| m.flash)
        .map(|m| m.id.to_string())
        .collect()
}

/// The notes chat's rows as the list draws them, oldest first.
fn drawn_rows(h: &Harness) -> Vec<MessageRow> {
    let all = h
        .engine
        .test_store(|s| s.messages_before(NOTES, None, usize::MAX).unwrap());
    let (visible, _) = crate::backend::meeting_cards::visible_rows(&all);
    visible.into_iter().cloned().collect()
}

fn the_button(app: &AppWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(app, label)
        .find(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .unwrap_or_else(|| panic!("no {label:?} button"))
}

fn menu_item(app: &AppWindow, name: &str) -> ElementHandle {
    ElementHandle::find_by_element_type_name(app, "MenuItem")
        .find(|r| label(r) == name)
        .unwrap_or_else(|| panic!("menu item {name:?}"))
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

/// Lets the list lay out the rows around a new position and correct itself.
fn settle() {
    for _ in 0..16 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(50));
    }
}

fn list(app: &AppWindow) -> ElementHandle {
    ElementHandle::find_by_element_id(app, "MessagePane::msg-list")
        .next()
        .expect("the message list")
}

// ---- the first message -------------------------------------------------------

#[test]
fn the_chat_menu_jumps_to_the_first_message_past_the_loaded_page() {
    let now = teams_proto::time::now_ms();
    let rows: Vec<_> = (0..150)
        .map(|i| {
            note(
                &format!("{}", 7000 + i),
                now - 7_200_000 + i,
                &format!("<p>old note {i}</p>"),
            )
        })
        .collect();
    let (h, log) = harness(&rows);
    h.select(NOTES);
    let drawn = drawn_rows(&h);
    assert!(
        h.app.get_messages().row_count() < drawn.len(),
        "the chat opens with its newest page only"
    );
    let ticks = h.app.get_divider_tick();

    click(&the_button(&h.app, "More chat options"));
    click(&menu_item(&h.app, "Jump to first message"));

    assert_eq!(log.borrow().last().unwrap(), "jump-first ");
    let first = drawn[0].id.clone();
    assert_eq!(
        h.app.get_messages().row_count(),
        drawn.len(),
        "the whole history is listed"
    );
    assert_eq!(h.app.get_messages().row_data(0).unwrap().id, first);
    assert_eq!(
        flashed(&h.app),
        vec![first],
        "the first message is highlighted"
    );
    assert_eq!(h.app.get_divider_index(), 0);
    assert!(h.app.get_divider_tick() > ticks, "the list scrolls to it");
    assert!(!h.app.get_loading_older(), "no loading line is left behind");
}

#[test]
fn ctrl_alt_home_and_ctrl_home_in_the_message_pane_ask_for_the_first_message() {
    let (h, log) = harness(&[]);
    h.select(NOTES);
    composer(&h.app).mock_single_click(PointerEventButton::Left);
    // Slint on Windows reads Ctrl+Alt plus a key that is not a letter or digit as AltGr when the
    // event carries no `text_without_modifiers`, which a synthetic event never does, and drops
    // both modifiers. A real key press does carry it. The chord's mapping is covered on every
    // platform by `shortcuts::tests`.
    if !cfg!(windows) {
        chord(&h.app, &[Key::Control, Key::Alt], Key::Home);
        assert_eq!(log.borrow().last().unwrap(), "jump-first ");
    }

    // Alt+Shift+M: Home and End keep scrolling the loaded list, Ctrl+Home goes to the start.
    chord(&h.app, &[Key::Alt, Key::Shift], "m");
    let before = log.borrow().len();
    chord(&h.app, &[], Key::Home);
    chord(&h.app, &[], Key::End);
    assert_eq!(log.borrow().len(), before, "Home and End only scroll");
    chord(&h.app, &[Key::Control], Key::Home);
    assert_eq!(log.borrow().last().unwrap(), "jump-first ");
}

// ---- a jump whose pages cannot be read --------------------------------------------

/// [`harness`] whose service never answers: the client has no service host yet (as before the
/// first refresh of a cache-first start), so every page a jump asks for fails with "not ready",
/// an error that passes by itself: the page is asked for again, then the jump gives up.
fn harness_without_service(rows: &[MessageRow]) -> (Harness, Log) {
    harness_with(rows, |store| {
        let client = Client::restore(teams_proto::Session {
            tenant: String::new(),
            refresh_token: String::new(),
            epid: "test".into(),
        })
        .unwrap();
        Harness::with_client(store, client, false)
    })
}

/// The jump line's button with this element id (`retry-touch`, `stop-touch`), if it shows.
fn line_button(app: &AppWindow, id: &str) -> Option<ElementHandle> {
    ElementHandle::find_by_element_id(app, &format!("MessagePane::{id}")).next()
}

#[test]
fn a_jump_whose_pages_fail_offers_retry_instead_of_a_banner() {
    let now = teams_proto::time::now_ms();
    let rows: Vec<_> = (0..150)
        .map(|i| {
            note(
                &format!("{}", 7000 + i),
                now - 7_200_000 + i,
                &format!("<p>old note {i}</p>"),
            )
        })
        .collect();
    let (h, log) = harness_without_service(&rows);
    h.select(NOTES);
    let shown = h.app.get_messages().row_count();

    h.runner()(Cmd::People(PeopleCmd::JumpFirst));

    assert_eq!(
        h.app.get_nav_error(),
        0,
        "the error line says how many messages were read"
    );
    assert!(
        !h.app.get_loading_older(),
        "the loading line gave way to the error line"
    );
    let banner = h.app.get_banner();
    assert!(
        !banner.contains("older messages"),
        "no red banner: {banner}"
    );
    assert_eq!(
        h.app.get_messages().row_count(),
        shown,
        "the list stays where it was"
    );
    let retry = line_button(&h.app, "retry-touch").expect("Retry on the error line");
    assert_eq!(retry.accessible_label().as_deref(), Some("Retry"));
    let dismiss = line_button(&h.app, "stop-touch").expect("Dismiss on the error line");
    assert_eq!(dismiss.accessible_label().as_deref(), Some("Dismiss"));

    // Retry runs the jump again; the service still does not answer.
    click(&retry);
    assert_eq!(log.borrow().last().unwrap(), "nav-retry ");
    assert_eq!(h.app.get_nav_error(), 0);
    assert!(line_button(&h.app, "retry-touch").is_some());

    // Dismiss takes the error line away.
    click(&line_button(&h.app, "stop-touch").unwrap());
    assert_eq!(log.borrow().last().unwrap(), "nav-stop ");
    assert_eq!(h.app.get_nav_error(), -1);
    assert!(line_button(&h.app, "retry-touch").is_none());
    assert!(line_button(&h.app, "stop-touch").is_none());
}

#[test]
fn the_loading_line_of_a_jump_has_a_stop_button() {
    let (h, log) = harness(&[]);
    h.select(NOTES);
    assert!(line_button(&h.app, "stop-touch").is_none());

    h.app.set_loading_older(true);
    h.app.set_loading_progress(120);
    let stop = line_button(&h.app, "stop-touch").expect("Stop on the loading line");
    assert_eq!(stop.accessible_label().as_deref(), Some("Stop"));
    assert!(
        line_button(&h.app, "retry-touch").is_none(),
        "no Retry while it reads"
    );
    click(&stop);
    assert_eq!(log.borrow().last().unwrap(), "nav-stop ");
}

// ---- a date ---------------------------------------------------------------------

fn local_day(ms: i64) -> chrono::NaiveDate {
    appearance::formats::local(ms).unwrap().date()
}

#[test]
fn a_typed_date_jumps_to_the_first_message_of_that_day() {
    let now = teams_proto::time::now_ms();
    let rows: Vec<_> = (0..30)
        .map(|i| {
            note(
                &format!("{}", 8000 + i),
                now - 40 * DAY + i * DAY,
                &format!("<p>day {i}</p>"),
            )
        })
        .collect();
    let (h, log) = harness(&rows);
    h.select(NOTES);
    let day = local_day(rows[10].compose_ms);
    let expected = drawn_rows(&h)
        .into_iter()
        .find(|r| local_day(r.compose_ms) >= day)
        .unwrap()
        .id;

    click(&the_button(&h.app, "More chat options"));
    click(&menu_item(&h.app, "Jump to a date"));
    assert!(h.app.global::<PeopleStore>().get_jump_date_open());
    let field = ElementHandle::find_by_accessible_label(&h.app, "Date")
        .find(|e| e.accessible_role() == Some(AccessibleRole::TextInput))
        .expect("the date box");
    click(&field);
    let typed = day.format("%Y-%m-%d").to_string();
    type_text(&h.app, &typed);
    enter(&h.app);

    assert_eq!(*log.borrow().last().unwrap(), format!("jump-date {typed}"));
    assert!(!h.app.global::<PeopleStore>().get_jump_date_open());
    assert_eq!(flashed(&h.app), vec![expected]);
}

#[test]
fn the_quick_choices_a_day_line_and_wrong_dates() {
    let (h, log) = harness(&[]);
    h.select(NOTES);
    settle();
    // A day line in the chat opens the dialog too.
    let day_line = ElementHandle::find_by_element_id(&h.app, "MessageRow::day-touch")
        .next()
        .expect("a clickable day line");
    click(&day_line);
    assert!(h.app.global::<PeopleStore>().get_jump_date_open());
    click(&the_button(&h.app, "Yesterday"));
    assert_eq!(log.borrow().last().unwrap(), "jump-date days:1");
    assert!(!h.app.global::<PeopleStore>().get_jump_date_open());

    h.runner()(Cmd::People(PeopleCmd::JumpDate("15/03/2026".into())));
    assert_eq!(h.app.get_banner(), "Type the date as YYYY-MM-DD");
    let later = local_day(teams_proto::time::now_ms() + 3 * DAY);
    h.runner()(Cmd::People(PeopleCmd::JumpDate(
        later.format("%Y-%m-%d").to_string(),
    )));
    assert_eq!(h.app.get_banner(), "No messages on or after that day");

    // A wrong shape typed in the dialog is said under the box, and the dialog stays open.
    let sent = log.borrow().len();
    h.app.global::<PeopleStore>().set_jump_date_open(true);
    settle();
    let field = ElementHandle::find_by_accessible_label(&h.app, "Date")
        .find(|e| e.accessible_role() == Some(AccessibleRole::TextInput))
        .expect("the date box");
    click(&field);
    type_text(&h.app, "15/03/2026");
    enter(&h.app);
    settle();
    assert!(h.app.global::<PeopleStore>().get_jump_date_open());
    assert_eq!(log.borrow().len(), sent, "nothing was sent");
    assert!(
        !find_label(
            &h.app,
            "Type the date as year-month-day, for example 2026-03-12."
        )
        .is_empty()
    );
}

// ---- a reply's original ---------------------------------------------------------

#[test]
fn a_reply_quote_jumps_to_the_original_or_says_it_is_gone() {
    let now = teams_proto::time::now_ms();
    let original = note("9000", now - 5 * 3_600_000, "<p>the original words</p>");
    let mut rows = vec![original.clone()];
    rows.extend((0..100).map(|i| {
        note(
            &format!("{}", 9001 + i),
            now - 4 * 3_600_000 + i,
            &format!("<p>filler {i}</p>"),
        )
    }));
    // The newest message: a reply quoting the original.
    rows.push(note(
        "9500",
        now + 1000,
        &render::reply_html(
            "9000",
            demo::ME,
            "Me",
            original.compose_ms,
            "the original words",
            "my answer",
        ),
    ));
    let (h, log) = harness(&rows);
    h.select(NOTES);
    settle();
    let shown = |app: &AppWindow| app.get_messages().iter().any(|m| m.id == "9000");
    assert!(!shown(&h.app), "the original is above the loaded page");
    let reply = h
        .app
        .get_messages()
        .iter()
        .find(|m| m.id == "9500")
        .unwrap();
    assert_eq!(reply.quotes.row_count(), 1);
    assert_eq!(reply.quotes.row_data(0).unwrap().id, "9000");

    click(&the_button(&h.app, "Go to the original message"));
    assert_eq!(log.borrow().last().unwrap(), "quote-jump 9000");
    assert!(shown(&h.app), "the list grew to the original");
    assert_eq!(flashed(&h.app), vec!["9000".to_string()]);

    h.runner()(Cmd::People(PeopleCmd::QuoteJump("gone-1".into())));
    assert_eq!(h.app.get_banner(), "The original message is not available");
    assert!(h.app.get_banner_info(), "a notice, not an error");
}

// ---- "↑ New messages" ------------------------------------------------------------

#[test]
fn the_engine_tells_the_list_where_the_divider_is_and_how_many_follow_it() {
    let now = teams_proto::time::now_ms();
    let rows: Vec<_> = (0..5)
        .map(|i| {
            let mut r = note(
                &format!("{}", 9100 + i),
                now - 600_000 + i * 1000,
                "<p>from Sara</p>",
            );
            r.sender_mri = "8:orgid:sara".into();
            r.sender_name = "Sara".into();
            r
        })
        .collect();
    let (h, _) = harness(&rows);
    // Read up to the second of Sara's messages.
    h.engine
        .test_store(|s| s.mark_unread(NOTES, now - 600_000 + 1500).unwrap());
    h.select(NOTES);
    let at = h.app.get_unread_index();
    assert!(at >= 0, "the chat has a divider");
    let row = h.app.get_messages().row_data(at as usize).unwrap();
    assert_eq!(row.id, "9102");
    assert!(row.new_above);
    assert_eq!(h.app.get_unread_count(), 3, "Sara's three unread messages");
}

#[test]
fn the_new_messages_button_shows_while_the_divider_is_above_and_scrolls_back_to_it() {
    let mut msgs: Vec<Msg> = (0..80)
        .map(|i| msg(&format!("m{i}"), &format!("message {i}"), false))
        .collect();
    msgs[5].new_above = true;
    let app = app_with_messages(msgs);
    app.set_unread_index(5);
    app.set_unread_count(75);
    app.set_scroll_tick(app.get_scroll_tick() + 1);
    settle();
    let pill = find_label(&app, "↑ New messages · 75");
    assert_eq!(pill.len(), 1, "the divider is far above the newest message");

    // Beside Jump to newest when both show, never on top of it.
    app.set_at_bottom(false);
    let newest = find_label(&app, "↓ Jump to newest");
    assert_eq!(newest.len(), 1);
    let pill = find_label(&app, "↑ New messages · 75");
    let (a, b) = (&pill[0], &newest[0]);
    let (ax, bx) = (a.absolute_position().x, b.absolute_position().x);
    assert!(
        ax + a.size().width <= bx || bx + b.size().width <= ax,
        "the buttons overlap: {ax}+{} and {bx}+{}",
        a.size().width,
        b.size().width
    );
    assert!((a.absolute_position().y - b.absolute_position().y).abs() < 1.);

    click(&pill[0]);
    settle();
    let divider = find_label(&app, "New messages");
    assert_eq!(divider.len(), 1, "the divider row is on screen");
    let l = list(&app);
    let y = divider[0].absolute_position().y;
    assert!(
        y >= l.absolute_position().y && y < l.absolute_position().y + l.size().height,
        "divider at y={y}"
    );
    assert!(
        find_label(&app, "↑ New messages · 75").is_empty(),
        "the button goes once the divider is in view"
    );
}

#[test]
fn the_buttons_never_cover_the_newest_message() {
    let mut msgs: Vec<Msg> = (0..80)
        .map(|i| msg(&format!("m{i}"), &format!("message {i}"), false))
        .collect();
    msgs[5].new_above = true;
    let app = app_with_messages(msgs);
    app.set_unread_index(5);
    app.set_unread_count(75);
    app.set_scroll_tick(app.get_scroll_tick() + 1);
    settle();
    let pill = find_label(&app, "↑ New messages · 75");
    assert_eq!(pill.len(), 1, "the divider is far above the newest message");
    // The list ends at the newest message: it must end above the button, not under it. The
    // room the list keeps under it (`MessageRow::room`) is no part of the message.
    let all = rows(&app);
    let last = all
        .iter()
        .max_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y))
        .expect("rows");
    let room = ElementHandle::find_by_element_id(&app, "MessageRow::room").next();
    let newest_bottom = match room {
        Some(room) => room.absolute_position().y,
        None => last.absolute_position().y + last.size().height,
    };
    let top = pill[0].absolute_position().y;
    assert!(
        newest_bottom <= top,
        "the newest message ends at y={newest_bottom}, under the button at y={top}"
    );
}

// ---- the window around a jump's target (docs/designs/conversation-navigation.md) ------

/// The most rows a window anchored on a message holds (`backend::WINDOW_ROWS`).
const ROW_BUDGET: usize = 240;

/// `n` notes two hours ago, 1 ms apart: with the demo's two notes, a chat longer than
/// [`ROW_BUDGET`] when `n` is.
fn old_notes(n: i64) -> Vec<MessageRow> {
    let now = teams_proto::time::now_ms();
    (0..n)
        .map(|i| {
            note(
                &format!("{}", 20000 + i),
                now - 7_200_000 + i,
                &format!("<p>old note {i}</p>"),
            )
        })
        .collect()
}

/// The ids of the rows the list holds, in order.
fn listed(app: &AppWindow) -> Vec<String> {
    app.get_messages()
        .iter()
        .map(|m| m.id.to_string())
        .collect()
}

/// The ids of the notes chat's rows as the list draws them, oldest first.
fn drawn_ids(h: &Harness) -> Vec<String> {
    drawn_rows(h).into_iter().map(|r| r.id).collect()
}

/// Where the list's rows start among all of the chat's rows, after checking they are a run of
/// them in order (no row left out, none from elsewhere).
fn run_start(rows: &[String], all: &[String]) -> usize {
    let at = all
        .iter()
        .position(|id| *id == rows[0])
        .expect("the first row is stored");
    assert_eq!(rows, &all[at..at + rows.len()], "a run of the chat's rows");
    at
}

#[test]
fn a_jump_to_the_first_message_of_a_long_chat_holds_a_window_around_it() {
    let (h, _) = harness(&old_notes(400));
    h.select(NOTES);
    let all = drawn_ids(&h);
    assert!(all.len() > ROW_BUDGET);

    h.runner()(Cmd::People(PeopleCmd::JumpFirst));

    let rows = listed(&h.app);
    assert!(rows.len() <= ROW_BUDGET, "{} rows held", rows.len());
    assert_eq!(rows[0], all[0], "the first message is the first row");
    assert_eq!(run_start(&rows, &all), 0);
    assert!(
        !rows.contains(all.last().unwrap()),
        "the newest message is not loaded with it"
    );
    assert_eq!(flashed(&h.app), vec![all[0].clone()]);
    // The list it tells is never pinned there and shows Jump to newest (drawn in
    // `list_stability::an_anchored_window_sliding_newer_keeps_the_rows_in_view_still_in_every_frame`).
    assert!(h.app.get_window_anchored(), "the window is anchored");
}

#[test]
fn jump_to_newest_goes_back_to_the_newest_page_at_once() {
    let (h, _) = harness(&old_notes(400));
    h.select(NOTES);
    let all = drawn_ids(&h);
    h.runner()(Cmd::People(PeopleCmd::JumpFirst));
    assert!(h.app.get_window_anchored());
    // As `main.rs` wires the window's callback (the button and End call it).
    let run = h.runner();
    h.app.on_jump_to_newest(move || run(Cmd::JumpNewest));
    let ticks = h.app.get_scroll_tick();

    h.app.invoke_jump_to_newest();

    assert!(!h.app.get_window_anchored());
    let rows = listed(&h.app);
    assert_eq!(rows.len(), 60, "the newest page, nothing in between");
    assert_eq!(rows.last(), all.last(), "down to the newest message");
    assert!(
        h.app.get_scroll_tick() > ticks,
        "the list goes to the newest message"
    );
}

#[test]
fn newer_rows_slide_the_window_within_its_budget_back_to_the_newest_rows() {
    let (h, _) = harness(&old_notes(400));
    h.select(NOTES);
    let all = drawn_ids(&h);
    h.runner()(Cmd::People(PeopleCmd::JumpFirst));
    let mut start = 0;
    let mut steps = 0;
    while h.app.get_window_anchored() {
        h.runner()(Cmd::LoadNewer);
        steps += 1;
        assert!(steps < 20, "the window reaches the newest rows");
        let rows = listed(&h.app);
        assert!(
            rows.len() <= ROW_BUDGET,
            "step {steps}: {} rows",
            rows.len()
        );
        let at = run_start(&rows, &all);
        assert!(at >= start, "step {steps}: the window only moves newer");
        start = at;
    }
    assert!(steps > 1, "it took more than one step ({steps})");
    let rows = listed(&h.app);
    assert!(rows.len() <= ROW_BUDGET);
    assert_eq!(
        rows.last(),
        all.last(),
        "the newest message is the last row"
    );
    run_start(&rows, &all);
}

#[test]
fn older_rows_above_a_jump_target_keep_the_window_within_its_budget() {
    let notes = old_notes(400);
    let target = notes[150].id.clone();
    let (h, _) = harness(&notes);
    h.select(NOTES);
    let all = drawn_ids(&h);
    // The start of the history is known (the server has nothing older): the stored rows above
    // the next jump's target still come in.
    h.runner()(Cmd::People(PeopleCmd::JumpFirst));

    h.runner()(Cmd::People(PeopleCmd::QuoteJump(target.clone())));

    assert!(h.app.get_window_anchored());
    let rows = listed(&h.app);
    assert_eq!(rows[20], target, "the target, with 20 rows above it");
    assert!(rows.len() <= ROW_BUDGET);
    run_start(&rows, &all);
    for step in 0..6 {
        h.runner()(Cmd::LoadOlder);
        let rows = listed(&h.app);
        assert!(rows.len() <= ROW_BUDGET, "step {step}: {} rows", rows.len());
        run_start(&rows, &all);
    }
    assert_eq!(listed(&h.app)[0], all[0], "up to the first message");
}

#[test]
fn at_first_tells_when_the_first_message_is_the_top_row() {
    let (h, _) = harness(&old_notes(400));
    h.select(NOTES);
    let all = drawn_ids(&h);
    let top = listed(&h.app)[0].clone();
    h.runner()(Cmd::RowsShown(top, String::new()));
    assert!(
        !h.app.get_at_first(),
        "the newest page does not start the chat"
    );

    h.runner()(Cmd::People(PeopleCmd::JumpFirst));
    h.runner()(Cmd::RowsShown(all[0].clone(), all[5].clone()));
    assert!(h.app.get_at_first(), "the first message is the top row");
    h.runner()(Cmd::RowsShown(all[3].clone(), all[9].clone()));
    assert!(!h.app.get_at_first(), "scrolled down from it");
    h.runner()(Cmd::RowsShown(all[0].clone(), all[5].clone()));
    assert!(h.app.get_at_first());
    h.runner()(Cmd::JumpNewest);
    assert!(!h.app.get_at_first(), "back at the newest page");
}

#[test]
fn a_jump_never_shows_rows_across_a_hole_in_the_cache() {
    let now = teams_proto::time::now_ms();
    let note_at = |id: i64, ms: i64| note(&format!("{id}"), ms, &format!("<p>note {id}</p>"));
    let older: Vec<_> = (0..100)
        .map(|i| note_at(30000 + i, now - 36_000_000 + i))
        .collect();
    let newer: Vec<_> = (0..100)
        .map(|i| note_at(40000 + i, now - 3_600_000 + i))
        .collect();
    let (h, _) = harness(&[older.clone(), newer.clone()].concat());
    // The messages between the two runs were never read.
    h.engine.test_store(|s| {
        s.add_history_gap(NOTES, newer[0].compose_ms, older[99].compose_ms)
            .unwrap()
    });
    h.select(NOTES);
    let all = drawn_ids(&h);

    h.runner()(Cmd::People(PeopleCmd::JumpFirst));

    let rows = listed(&h.app);
    assert!(
        h.app.get_window_anchored(),
        "the newest rows are beyond the hole"
    );
    assert_eq!(
        rows.last(),
        Some(&older[99].id),
        "the window stops at the hole"
    );
    assert!(
        newer.iter().all(|n| !rows.contains(&n.id)),
        "no row from beyond the hole"
    );
    // Without the network the hole stays: newer rows do not cross it.
    h.runner()(Cmd::LoadNewer);
    assert_eq!(listed(&h.app), rows);
    // Jump to newest still goes to the newest rows.
    h.runner()(Cmd::JumpNewest);
    assert_eq!(listed(&h.app).last(), all.last());
}

/// A message pushed live into the notes chat at `ms`.
fn live_note(id: &str, from: &str, ms: i64) -> teams_proto::model::Message {
    teams_proto::model::Message {
        id: id.into(),
        conversation_id: NOTES.into(),
        parent_id: None,
        sender_mri: from.into(),
        sender_name: "Sara".into(),
        compose_ms: ms,
        edited_ms: None,
        deleted: false,
        message_type: "RichText/Html".into(),
        content: "<p>just now</p>".into(),
        client_message_id: None,
        reactions: vec![],
        files: vec![],
        subject: None,
        mentions: vec![],
        card: None,
        importance: Default::default(),
        announcement: None,
        language_stamp: None,
        acknowledged_by: Vec::new(),
        links: vec![],
    }
}

#[test]
fn a_message_arriving_while_the_window_is_anchored_is_counted_and_moves_nothing() {
    let (h, _) = harness(&old_notes(400));
    h.select(NOTES);
    h.runner()(Cmd::People(PeopleCmd::JumpFirst));
    let rows = listed(&h.app);
    let now = teams_proto::time::now_ms();
    h.rt.block_on(async {
        h.engine
            .test_live_message(live_note("live-1", "8:orgid:sara", now + 1000));
        h.engine.render_dirty();
    });
    assert_eq!(listed(&h.app), rows, "the window did not move");
    assert!(h.app.get_window_anchored());
    assert_eq!(h.app.get_new_count(), 1, "counted on Jump to newest");

    // My own message (sent from another device) goes back to the newest rows, as it always
    // scrolls into view.
    h.rt.block_on(async {
        h.engine
            .test_live_message(live_note("live-2", demo::ME, now + 2000));
        h.engine.render_dirty();
    });
    assert!(!h.app.get_window_anchored());
    assert_eq!(listed(&h.app).last().map(String::as_str), Some("live-2"));
}

#[test]
fn an_edit_of_the_newest_message_from_another_client_changes_the_chat_list_preview() {
    let (h, _) = harness(&old_notes(5));
    let now = teams_proto::time::now_ms();
    let mut m = live_note("live-1", "8:orgid:sara", now + 1000);
    h.rt.block_on(async { h.engine.test_live_message(m.clone()) });
    let first = h.engine.test_preview(NOTES).unwrap();
    assert!(first.contains("just now"), "{first}");

    // The phone (or the AI helper) edits it: the same message, new text, edit time.
    m.content = "<p>fixed typo</p>".into();
    m.edited_ms = Some(now + 5000);
    h.rt.block_on(async { h.engine.test_live_message(m) });
    let after = h.engine.test_preview(NOTES).unwrap();
    assert!(after.contains("fixed typo"), "{after}");
}

// ---- the button bar ------------------------------------------------------------------

/// The buttons sit in a bar under the list, in the layout flow: the list ends above the bar and
/// keeps its height whether or not a button shows.
#[test]
fn the_button_bar_is_under_the_list_and_the_list_keeps_its_height() {
    let msgs: Vec<Msg> = (0..80)
        .map(|i| msg(&format!("m{i}"), &format!("message {i}"), false))
        .collect();
    let app = app_with_messages(msgs);
    app.set_scroll_tick(app.get_scroll_tick() + 1);
    settle();
    let pane = ElementHandle::find_by_element_type_name(&app, "MessagePane")
        .next()
        .expect("the message pane");
    let pane_bottom = pane.absolute_position().y + pane.size().height;
    let l = list(&app);
    let list_bottom = l.absolute_position().y + l.size().height;
    assert!(
        (pane_bottom - list_bottom - 44.).abs() < 0.5,
        "the list ends 44px above the pane's bottom: pane {pane_bottom}, list {list_bottom}"
    );

    // At the newest message only "Jump to first" shows, below the list.
    assert!(find_label(&app, "↓ Jump to newest").is_empty());
    let first = find_label(&app, "↑ Jump to first");
    assert_eq!(
        first.len(),
        1,
        "Jump to first shows in a chat with messages"
    );
    assert!(
        first[0].absolute_position().y >= list_bottom,
        "Jump to first is over the list"
    );
    let height = l.size().height;

    // Away from it Jump to newest joins: the same bar, the same list.
    app.set_at_bottom(false);
    let newest = find_label(&app, "↓ Jump to newest");
    assert_eq!(newest.len(), 1);
    assert!(
        newest[0].absolute_position().y >= list_bottom,
        "Jump to newest is over the list"
    );
    assert_eq!(
        list(&app).size().height,
        height,
        "a button came: the list moved"
    );
    let (a, b) = (&first[0], &newest[0]);
    assert!(
        a.absolute_position().x + a.size().width <= b.absolute_position().x,
        "Jump to first, then Jump to newest, side by side"
    );
}

// ---- Ctrl+F ------------------------------------------------------------------------

#[test]
fn ctrl_f_opens_find_in_chat_and_again_goes_back_to_its_box() {
    let (h, log) = harness(&[]);
    h.select(NOTES);
    let fs = h.app.global::<FindStore>();
    composer(&h.app).mock_single_click(PointerEventButton::Left);
    chord(&h.app, &[Key::Control], "f");
    assert!(fs.get_chat_find_open());
    assert_eq!(log.borrow().last().unwrap(), "find-open ");
    let tick = fs.get_chat_find_tick();
    let sent = log.borrow().len();
    chord(&h.app, &[Key::Control], "f");
    assert!(fs.get_chat_find_open(), "a second Ctrl+F keeps it open");
    assert_eq!(fs.get_chat_find_tick(), tick + 1, "and focuses the box");
    assert_eq!(log.borrow().len(), sent, "without opening it again");
}

#[test]
fn ctrl_f_finds_in_a_channel_and_does_nothing_outside_a_conversation() {
    let (h, _) = harness(&[]);
    h.runner()(Cmd::SelectChannel(
        "19:team1@thread.tacv2".into(),
        "General".into(),
    ));
    // Keys reach the app's chords once an input has the focus; a channel shows no composer until
    // "Post in channel", so the top search box takes it.
    ElementHandle::find_by_element_id(&h.app, "TopSearch::input")
        .next()
        .expect("the top search box")
        .mock_single_click(PointerEventButton::Left);
    chord(&h.app, &[Key::Control], "f");
    assert!(h.app.global::<FindStore>().get_chat_find_open());

    let (h, log) = harness(&[]);
    h.select(NOTES);
    composer(&h.app).mock_single_click(PointerEventButton::Left);
    h.app.set_view("activity".into());
    chord(&h.app, &[Key::Control], "f");
    assert!(!h.app.global::<FindStore>().get_chat_find_open());
    assert!(log.borrow().iter().all(|l| l != "find-open "));
}
