//! When a dictation may start, where its text goes, what the user is told, and the text added to
//! a chat's stored draft when its box no longer shows it. No microphone and no helper: the
//! session itself is tested in `stt` (src/dictation/tests.rs, tests/dictation.rs).

use super::*;
use std::sync::atomic::Ordering;
use store::ConvKind;

const OPEN: &str = "48:notes";
const OTHER: &str = "19:other@thread.v2";
const SECOND: &str = "19:second@thread.v2";

#[test]
fn a_dictation_starts_only_with_speech_to_text_set_up_and_the_microphone_free() {
    let ok = Facts {
        installed: true,
        ..Facts::default()
    };
    assert_eq!(refuse(ok), None);
    assert_eq!(refuse(Facts::default()), Some(NOT_SET_UP));
    let with = |f: fn(&mut Facts)| {
        let mut facts = ok;
        f(&mut facts);
        refuse(facts)
    };
    assert_eq!(with(|f| f.in_call = true), Some(IN_CALL));
    assert_eq!(with(|f| f.recording_voice = true), Some(VOICE_BUSY));
    assert_eq!(with(|f| f.clip_open = true), Some(CLIP_BUSY));
    assert_eq!(with(|f| f.setup_running = true), Some(SETUP_BUSY));
}

fn bound(to: Option<&str>, target: &str, conv: &str) -> Bound {
    Bound {
        to: to.map(str::to_owned),
        target: target.into(),
        conv: conv.into(),
    }
}

#[test]
fn the_text_goes_in_at_the_cursor_only_in_its_own_box_showing_its_own_chat() {
    let main = bound(None, OPEN, OPEN);
    assert_eq!(route(&main, None, Some(OPEN), None), Route::Caret);
    // Another chat opened, or a thread of it: the chat's draft.
    assert_eq!(route(&main, None, Some(OTHER), None), Route::Draft);
    let thread = format!("{OPEN};messageid=1");
    assert_eq!(route(&main, None, Some(&thread), None), Route::Draft);
    // The split pane's box is in use now.
    assert_eq!(
        route(&main, Some(SECOND), Some(SECOND), Some(SECOND)),
        Route::Draft
    );

    let split = bound(Some(SECOND), SECOND, SECOND);
    assert_eq!(
        route(&split, Some(SECOND), Some(SECOND), Some(SECOND)),
        Route::Caret
    );
    // The open chat's box took the keys back, or the pane closed.
    assert_eq!(route(&split, None, Some(OPEN), Some(SECOND)), Route::Draft);
    assert_eq!(
        route(&split, Some(SECOND), Some(SECOND), None),
        Route::Draft
    );
}

#[test]
fn the_user_hears_why_it_stopped_and_what_was_left_out() {
    let said = |text: &str| Outcome {
        text: text.into(),
        ..Outcome::default()
    };
    assert_eq!(
        notice(&said("مرحبا")),
        None,
        "the text went in: nothing to say"
    );
    assert_eq!(notice(&said("")).as_deref(), Some("No speech was heard."));
    assert_eq!(
        notice(&Outcome {
            skipped: 2,
            uncertain: true,
            ..said("hi")
        })
        .as_deref(),
        Some(
            "2 parts were skipped: no clear speech. Check the dictated text: some of it may be wrong."
        )
    );
    assert_eq!(
        notice(&Outcome {
            stop: Some(Stop::Limit),
            ..said("hi")
        })
        .as_deref(),
        Some("Dictation stops after 5 minutes.")
    );
    assert_eq!(
        notice(&Outcome {
            stop: Some(Stop::Call),
            failed: Some("the microphone could not be opened (busy)".into()),
            ..Outcome::default()
        })
        .as_deref(),
        Some(
            "Dictation stopped: a call started. Dictation failed: the microphone could not be opened (busy)."
        )
    );
    assert_eq!(
        notice(&Outcome {
            cancelled: true,
            ..Outcome::default()
        }),
        None,
        "Esc says nothing"
    );
}

fn conversation(id: &str, kind: ConvKind, title: &str) -> store::ConversationRow {
    store::ConversationRow {
        id: id.into(),
        kind,
        title: title.into(),
        team_id: None,
        team_name: None,
        last_activity_ms: 1,
        last_preview: String::new(),
        unread: false,
        favorite: false,
        read_horizon_ms: 0,
    }
}

/// An offline engine on an in-memory store, with Notes open.
fn engine() -> Arc<Engine> {
    i_slint_backend_testing::init_no_event_loop();
    let window = crate::AppWindow::new().unwrap();
    let ui = crate::ui_api::UiHandle::new(slint::ComponentHandle::as_weak(&window));
    let store = store::Store::open_in_memory().unwrap();
    for (id, kind, title) in [
        (OPEN, ConvKind::Notes, "Notes"),
        (OTHER, ConvKind::Group, "Other"),
    ] {
        store
            .upsert_conversation(&conversation(id, kind, title))
            .unwrap();
    }
    let e = Engine::new(
        teams_proto::Client::offline("test").unwrap(),
        store,
        session::Config::default(),
        ui,
        "8:me".into(),
        "Me".into(),
    );
    e.offline.store(true, Ordering::Relaxed);
    e.view.lock().unwrap().current = Some(OPEN.into());
    e
}

#[tokio::test]
async fn after_a_chat_switch_the_text_is_added_to_the_draft_of_the_chat_it_was_said_in() {
    let e = engine();
    e.dispatch(crate::backend::Cmd::DraftEdited("before".into()));
    let b = e.dictation_bound().unwrap();
    assert_eq!(b, bound(None, OPEN, OPEN));
    // Another chat opens while the last part is transcribed.
    e.flush_draft();
    e.view.lock().unwrap().current = Some(OTHER.into());
    e.dictation_deliver(&b, " ثم قال hello ");
    assert_eq!(
        e.stored_draft(OPEN).map(|d| d.text).as_deref(),
        Some("before ثم قال hello")
    );
    assert!(
        e.stored_draft(OTHER).is_none(),
        "never into the chat now open"
    );
}

#[tokio::test]
async fn a_dictation_is_refused_until_speech_to_text_is_set_up() {
    let e = engine();
    e.dictation_cmd(DictationCmd::Toggle);
    assert!(!e.dictating());
    // Esc with nothing running does nothing.
    e.dictation_cmd(DictationCmd::Cancel);
    assert!(!e.dictating());
}
