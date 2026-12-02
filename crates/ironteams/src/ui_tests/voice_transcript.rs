//! The transcript under a voice message (`docs/designs/speech-to-text.md`, slices 6 and 7),
//! through the real engine and window: Teams' own transcript with its label, a deleted message
//! without one, every state of a Whisper transcription (the button with and without the model,
//! waiting, running with part of the text, done with a mark and the warning, no speech, failed),
//! a message being sent without a button, and a mark that plays the message from its start. The
//! row is drawn again when any of it changes, and with both texts the reader switches between
//! them (D7c). An ElevenLabs text (docs/designs/elevenlabs-stt.md) has its own label and pill
//! name, a running ElevenLabs job its progress line, a fallback its note, and a finished text
//! "Transcribe again" with the other engine after a confirmation. The fixtures are synthetic
//! English sentences.

use super::*;
use crate::data::{SegmentData, VoiceData};
use store::MessageRow;

const LABEL: &str =
    "Teams' transcript. It may miss words, English words inside Arabic in particular.";
const WHISPER_LABEL: &str = "Automatic transcript, made on this device, may contain errors";
const WARNING: &str = "Whisper was unsure about this message. Check it against the audio.";
/// The player's own row, without a transcript under it.
const PLAYER_HEIGHT: f32 = 48.0;

fn audio_url(key: &str) -> String {
    format!("https://example.invalid/v1/objects/{key}/views/audio")
}

/// A voice message from someone else in the backend channel, as the store keeps it.
fn voice_row(id: &str, key: &str, deleted: bool) -> MessageRow {
    let card = serde_json::json!([{
        "contentType": teams_proto::voice::AUDIO_CARD,
        "content": { "duration": "PT13S", "media": [{ "url": audio_url(key) }] },
    }]);
    MessageRow {
        id: id.into(),
        conversation_id: BACKEND.into(),
        parent_id: None,
        sender_mri: "8:orgid:00000000-0000-0000-0000-000000000002".into(),
        sender_name: "Ahmed Ali".into(),
        compose_ms: teams_proto::time::now_ms(),
        edited_ms: None,
        deleted,
        message_type: "RichText/Html".into(),
        content_html: teams_proto::cards::attachments_html(&card).unwrap(),
        client_message_id: None,
        reactions_json: "{}".into(),
    }
}

/// The backend channel open, with `row` as its newest message and Teams' transcript of `key`
/// known when `cues` is not empty.
fn open_with(row: MessageRow, key: &str, cues: &[(i64, &str)]) -> Harness {
    open_after(row, key, cues, |_| {})
}

/// As `open_with`, with `setup` run on the engine before the chat opens.
fn open_after(
    row: MessageRow,
    key: &str,
    cues: &[(i64, &str)],
    setup: impl FnOnce(&Engine),
) -> Harness {
    let store = Store::open_in_memory().unwrap();
    demo::seed(&store, teams_proto::time::now_ms()).unwrap();
    store.upsert_message(&row).unwrap();
    let h = Harness::with_store(store);
    if !cues.is_empty() {
        h.engine.test_teams_preview(key, cues);
    }
    setup(&h.engine);
    h.select(BACKEND);
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
    h
}

/// The voice message of the row `id`, as the window holds it.
fn voice_of(h: &Harness, id: &str) -> crate::VoiceItem {
    let row = h
        .app
        .get_messages()
        .iter()
        .find(|m| m.id == id)
        .expect("the row is drawn");
    row.voices.row_data(0).expect("its voice message")
}

fn player_heights(app: &AppWindow) -> Vec<f32> {
    ElementHandle::find_by_element_type_name(app, "VoicePlayer")
        .map(|e| e.size().height)
        .collect()
}

#[test]
fn a_row_with_teams_text_shows_it_with_its_label() {
    let h = open_with(
        voice_row("7001", "0-voice-a", false),
        "0-voice-a",
        &[
            (0, "The build is green again."),
            (2_400, "Please review it."),
        ],
    );
    let v = voice_of(&h, "7001");
    assert!(v.has_teams);
    assert_eq!(v.stt_state, "none");
    assert!(v.can_transcribe);
    assert!(!v.rtl);
    let drawn = format!("{:?}", v.teams_text);
    assert!(
        drawn.contains("The build is green again. Please review it."),
        "{drawn}"
    );
    assert_eq!(find_label(&h.app, LABEL).len(), 1, "the label, once");
    let heights = player_heights(&h.app);
    assert!(
        heights.iter().any(|&height| height > PLAYER_HEIGHT),
        "the text grows the player: {heights:?}"
    );
}

#[test]
fn a_row_without_teams_text_shows_only_the_button_under_the_player() {
    let h = open_with(voice_row("7002", "0-voice-b", false), "0-voice-b", &[]);
    let v = voice_of(&h, "7002");
    assert!(!v.has_teams);
    assert_eq!(v.stt_state, "none");
    assert!(find_label(&h.app, LABEL).is_empty());
    // The button and its inner text share the label, so count the button itself.
    let buttons: Vec<ElementHandle> = in_player(&h, "Set up transcription")
        .into_iter()
        .filter(|e| e.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Button))
        .collect();
    assert_eq!(buttons.len(), 1, "one Set up transcription button");
    let heights = player_heights(&h.app);
    assert!(!heights.is_empty(), "the player is drawn");
    // Slice 7 adds the button row under the player; nothing else is under it.
    let button = buttons[0].size().height;
    assert!(
        heights
            .iter()
            .all(|&height| height <= PLAYER_HEIGHT + button + 4.0),
        "{heights:?}"
    );
}

#[test]
fn a_deleted_row_shows_no_teams_text() {
    let h = open_with(
        voice_row("7003", "0-voice-c", true),
        "0-voice-c",
        &[(0, "This was said before it was deleted.")],
    );
    let v = voice_of(&h, "7003");
    assert!(!v.has_teams, "Teams' text is known but not shown");
    assert!(find_label(&h.app, LABEL).is_empty());
}

#[test]
fn the_fingerprint_changes_when_a_cue_changes() {
    use crate::ui::row_fingerprint::{of, sample_row};
    let row = |text: &str, low: bool, t0_ms: i32| {
        let mut m = sample_row("1", "");
        m.voices.push(VoiceData {
            key: "0-voice-d".into(),
            url: audio_url("0-voice-d"),
            duration_ms: 13_000,
            peaks: vec![],
            unplayed: false,
            failed: false,
            stt_state: "none",
            whisper: vec![],
            stt_warn: false,
            stt_progress: 0,
            stt_error: String::new(),
            stt_engine: "",
            stt_phase: "",
            stt_note: String::new(),
            teams: vec![SegmentData {
                text: text.into(),
                low,
                t0_ms,
            }],
            can_transcribe: true,
        });
        m
    };
    let base = of(&row("The build is green.", false, 0));
    assert_eq!(base, of(&row("The build is green.", false, 0)));
    assert_ne!(base, of(&row("The build is red.", false, 0)), "its text");
    assert_ne!(base, of(&row("The build is green.", true, 0)), "its mark");
    assert_ne!(
        base,
        of(&row("The build is green.", false, 400)),
        "its start"
    );
}

#[test]
fn the_fingerprint_changes_with_every_part_of_whispers_state() {
    use crate::ui::row_fingerprint::{of, sample_row};
    struct Stt {
        state: &'static str,
        text: &'static str,
        low: bool,
        t0_ms: i32,
        warn: bool,
        progress: i32,
        error: &'static str,
    }
    let base_stt = || Stt {
        state: "running",
        text: "The build is green.",
        low: false,
        t0_ms: 0,
        warn: false,
        progress: 40,
        error: "",
    };
    let row = |s: Stt| {
        let mut m = sample_row("1", "");
        m.voices.push(VoiceData {
            key: "0-voice-d".into(),
            url: audio_url("0-voice-d"),
            duration_ms: 13_000,
            peaks: vec![],
            unplayed: false,
            failed: false,
            stt_state: s.state,
            whisper: vec![SegmentData {
                text: s.text.into(),
                low: s.low,
                t0_ms: s.t0_ms,
            }],
            stt_warn: s.warn,
            stt_progress: s.progress,
            stt_error: s.error.into(),
            stt_engine: "whisper",
            stt_phase: "",
            stt_note: String::new(),
            teams: vec![],
            can_transcribe: true,
        });
        of(&m)
    };
    let base = row(base_stt());
    assert_eq!(base, row(base_stt()));
    let changes = [
        (
            "state",
            Stt {
                state: "done",
                ..base_stt()
            },
        ),
        (
            "text",
            Stt {
                text: "The build is red.",
                ..base_stt()
            },
        ),
        (
            "mark",
            Stt {
                low: true,
                ..base_stt()
            },
        ),
        (
            "start",
            Stt {
                t0_ms: 400,
                ..base_stt()
            },
        ),
        (
            "warning",
            Stt {
                warn: true,
                ..base_stt()
            },
        ),
        (
            "progress",
            Stt {
                progress: 41,
                ..base_stt()
            },
        ),
        (
            "error",
            Stt {
                error: "Transcription failed.",
                ..base_stt()
            },
        ),
    ];
    for (what, s) in changes {
        assert_ne!(base, row(s), "its {what}");
    }
}

/// The elements labelled `label` inside a voice player (another "Cancel" may be elsewhere).
fn in_player(h: &Harness, label: &str) -> Vec<ElementHandle> {
    let players: Vec<(LogicalPosition, LogicalSize)> =
        ElementHandle::find_by_element_type_name(&h.app, "VoicePlayer")
            .map(|e| (e.absolute_position(), e.size()))
            .collect();
    find_label(&h.app, label)
        .into_iter()
        .filter(|e| {
            let p = e.absolute_position();
            players.iter().any(|(at, size)| {
                p.x >= at.x && p.y >= at.y && p.x <= at.x + size.width && p.y <= at.y + size.height
            })
        })
        .collect()
}

/// The keys and URLs the row's Transcribe and Cancel buttons send.
fn record_transcribe(h: &Harness) -> Log {
    let log: Log = Rc::default();
    let store = h.app.global::<crate::VoiceStore>();
    let l = log.clone();
    store.on_transcribe(move |key, url| l.borrow_mut().push(format!("transcribe {key} {url}")));
    let l = log.clone();
    store.on_cancel_transcribe(move |key| l.borrow_mut().push(format!("cancel {key}")));
    log
}

#[test]
fn without_the_model_the_button_opens_settings_on_speech_to_text() {
    let h = open_after(
        voice_row("7101", "0-voice-e", false),
        "0-voice-e",
        &[],
        |e| e.test_speech_installed(false),
    );
    let log = record_transcribe(&h);
    assert!(in_player(&h, "Transcribe").is_empty());
    click(&in_player(&h, "Set up transcription")[0]);
    let settings = h.app.global::<crate::SettingsStore>();
    assert!(settings.get_open());
    assert_eq!(settings.get_page(), "speech");
    assert!(log.borrow().is_empty(), "nothing is transcribed");
}

#[test]
fn with_the_model_transcribe_sends_the_messages_key_and_url_and_keeps_teams_text() {
    let h = open_after(
        voice_row("7102", "0-voice-f", false),
        "0-voice-f",
        &[(0, "The build is green again.")],
        |e| e.test_speech_installed(true),
    );
    let log = record_transcribe(&h);
    assert_eq!(
        find_label(&h.app, LABEL).len(),
        1,
        "Teams' text above the button"
    );
    click(&in_player(&h, "Transcribe")[0]);
    assert_eq!(
        *log.borrow(),
        [format!("transcribe 0-voice-f {}", audio_url("0-voice-f"))]
    );
}

#[test]
fn a_waiting_message_says_so_and_can_be_cancelled() {
    let h = open_after(
        voice_row("7103", "0-voice-g", false),
        "0-voice-g",
        &[],
        |e| {
            e.test_speech_installed(true);
            e.test_speech_queued("0-voice-g", &audio_url("0-voice-g"));
        },
    );
    let log = record_transcribe(&h);
    assert_eq!(voice_of(&h, "7103").stt_state, "queued");
    assert_eq!(find_label(&h.app, "Waiting…").len(), 1);
    assert!(in_player(&h, "Transcribe").is_empty());
    click(&in_player(&h, "Cancel")[0]);
    assert_eq!(*log.borrow(), ["cancel 0-voice-g"]);
}

#[test]
fn a_running_job_shows_its_progress_and_the_text_so_far_instead_of_teams() {
    let h = open_after(
        voice_row("7104", "0-voice-h", false),
        "0-voice-h",
        &[(0, "Teams heard this.")],
        |e| {
            e.test_speech_installed(true);
            e.test_speech_running("0-voice-h", 40, &[(0, 1_500, "The first sentence.")]);
        },
    );
    let log = record_transcribe(&h);
    let v = voice_of(&h, "7104");
    assert_eq!(v.stt_state, "running");
    assert_eq!(v.stt_progress, 40);
    assert!(v.has_teams, "Teams' text is kept");
    let drawn = format!("{:?}", v.whisper_text);
    assert!(drawn.contains("The first sentence."), "{drawn}");
    assert!(
        find_label(&h.app, LABEL).is_empty(),
        "Whisper's text replaces Teams'"
    );
    assert_eq!(find_label(&h.app, "Transcribing, 40%").len(), 1);
    assert!(find_label(&h.app, WHISPER_LABEL).is_empty(), "not done yet");
    click(&in_player(&h, "Cancel")[0]);
    assert_eq!(*log.borrow(), ["cancel 0-voice-h"]);
}

#[test]
fn a_done_transcript_shows_its_label_its_mark_and_the_warning() {
    let h = open_after(
        voice_row("7105", "0-voice-i", false),
        "0-voice-i",
        &[(0, "Teams heard this.")],
        |e| {
            e.test_speech_stored(
                "0-voice-i",
                stt::MEAN_P_WARN - 0.1,
                &[
                    (0, "The build is green.", false),
                    (2_400, "maybe twice", true),
                ],
            )
        },
    );
    let v = voice_of(&h, "7105");
    assert_eq!(v.stt_state, "done");
    assert!(v.stt_warn);
    let drawn = format!("{:?}", v.whisper_text);
    assert!(drawn.contains("The build is green."), "{drawn}");
    assert!(drawn.contains("maybe twice"), "{drawn}");
    assert_eq!(find_label(&h.app, WHISPER_LABEL).len(), 1);
    assert_eq!(find_label(&h.app, WARNING).len(), 1);
    assert!(
        find_label(&h.app, LABEL).is_empty(),
        "Whisper's text replaces Teams'"
    );
    assert!(in_player(&h, "Transcribe").is_empty());
    assert!(in_player(&h, "Set up transcription").is_empty());
}

#[test]
fn a_sure_transcript_has_no_warning() {
    let h = open_after(
        voice_row("7106", "0-voice-j", false),
        "0-voice-j",
        &[],
        |e| e.test_speech_stored("0-voice-j", 0.9, &[(0, "The build is green.", false)]),
    );
    assert!(!voice_of(&h, "7106").stt_warn);
    assert_eq!(find_label(&h.app, WHISPER_LABEL).len(), 1);
    assert!(find_label(&h.app, WARNING).is_empty());
}

#[test]
fn a_silent_message_says_no_speech_found() {
    let h = open_after(
        voice_row("7107", "0-voice-k", false),
        "0-voice-k",
        &[],
        |e| e.test_speech_stored("0-voice-k", 0.0, &[]),
    );
    assert_eq!(voice_of(&h, "7107").stt_state, "no-speech");
    assert_eq!(find_label(&h.app, "No speech found").len(), 1);
    assert!(find_label(&h.app, WHISPER_LABEL).is_empty());
}

#[test]
fn a_failed_job_shows_why_and_try_again_sends_it_again() {
    let h = open_after(
        voice_row("7108", "0-voice-l", false),
        "0-voice-l",
        &[],
        |e| {
            e.test_speech_installed(true);
            e.test_speech_failed("0-voice-l", "Transcription took too long");
        },
    );
    let log = record_transcribe(&h);
    let v = voice_of(&h, "7108");
    assert_eq!(v.stt_state, "failed");
    assert_eq!(v.stt_error, "Transcription took too long");
    assert_eq!(find_label(&h.app, "Transcription took too long").len(), 1);
    click(&in_player(&h, "Try again")[0]);
    assert_eq!(
        *log.borrow(),
        [format!("transcribe 0-voice-l {}", audio_url("0-voice-l"))]
    );
}

#[test]
fn a_message_being_sent_has_no_button() {
    let h = open_after(
        voice_row("7109", "local-1795000000000", false),
        "local-1795000000000",
        &[],
        |e| e.test_speech_installed(true),
    );
    let v = voice_of(&h, "7109");
    assert!(!v.can_transcribe);
    assert!(in_player(&h, "Transcribe").is_empty());
    assert!(in_player(&h, "Set up transcription").is_empty());
}

#[test]
fn a_mark_plays_the_message_from_its_start() {
    let unsure = "maybe this part was heard right or maybe it was not, and the whole of it is \
                  one long unsure segment that wraps over several lines of the bubble, so a \
                  click in its middle lands on the link of the segment";
    let h = open_after(
        voice_row("7110", "0-voice-m", false),
        "0-voice-m",
        &[],
        |e| e.test_speech_stored("0-voice-m", 0.9, &[(2_400, unsure, true)]),
    );
    let duration = voice_of(&h, "7110").duration_ms;
    let want = 2_400.0 / duration.max(1) as f32;
    let store = h.app.global::<crate::VoiceStore>();
    assert!((store.invoke_mark_fraction("2400".into(), duration) - want).abs() < 1e-6);
    let seeks: Log = Rc::default();
    let s = seeks.clone();
    store.on_seek(move |key, url, f| s.borrow_mut().push(format!("{key} {url} {f:.4}")));
    let text = ElementHandle::find_by_element_id(&h.app, "VoicePlayer::whisper-text")
        .next()
        .expect("Whisper's text is drawn");
    click(&text);
    assert_eq!(
        *seeks.borrow(),
        [format!("0-voice-m {} {want:.4}", audio_url("0-voice-m"))]
    );
}

const SHOW_WHISPER: &str = "Show Whisper's transcript";
const SHOW_TEAMS: &str = "Show Teams' transcript";

/// The buttons labelled `label` in a voice player (a button and its text share the label).
fn player_buttons(h: &Harness, label: &str) -> Vec<ElementHandle> {
    in_player(h, label)
        .into_iter()
        .filter(|e| e.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Button))
        .collect()
}

/// A row with both Teams' text and a finished Whisper transcript.
fn both_texts(id: &str, key: &str) -> Harness {
    open_after(
        voice_row(id, key, false),
        key,
        &[(0, "Teams heard this.")],
        |e| e.test_speech_stored(key, 0.9, &[(0, "Whisper heard that.", false)]),
    )
}

#[test]
fn no_toggle_when_only_one_text_exists() {
    // Teams' text only: Whisper not run.
    let h = open_with(
        voice_row("7201", "0-voice-n", false),
        "0-voice-n",
        &[(0, "Teams heard this.")],
    );
    assert!(player_buttons(&h, SHOW_WHISPER).is_empty());
    assert!(player_buttons(&h, SHOW_TEAMS).is_empty());
    // Whisper's text only: Teams has none.
    let h = open_after(
        voice_row("7202", "0-voice-o", false),
        "0-voice-o",
        &[],
        |e| e.test_speech_stored("0-voice-o", 0.9, &[(0, "Whisper heard that.", false)]),
    );
    assert!(player_buttons(&h, SHOW_WHISPER).is_empty());
    assert!(player_buttons(&h, SHOW_TEAMS).is_empty());
    // Both known but Whisper still running: Whisper's text replaces Teams', no choice yet.
    let h = open_after(
        voice_row("7203", "0-voice-p", false),
        "0-voice-p",
        &[(0, "Teams heard this.")],
        |e| {
            e.test_speech_installed(true);
            e.test_speech_running("0-voice-p", 40, &[(0, 1_500, "The first sentence.")]);
        },
    );
    assert!(player_buttons(&h, SHOW_WHISPER).is_empty());
    assert!(player_buttons(&h, SHOW_TEAMS).is_empty());
}

#[test]
fn both_texts_show_a_toggle_with_whisper_selected() {
    let h = both_texts("7204", "0-voice-q");
    assert_eq!(player_buttons(&h, SHOW_WHISPER).len(), 1);
    assert_eq!(player_buttons(&h, SHOW_TEAMS).len(), 1);
    let v = voice_of(&h, "7204");
    assert!(v.has_teams);
    assert!(!v.show_teams, "Whisper is the default");
    assert_eq!(find_label(&h.app, WHISPER_LABEL).len(), 1);
    assert!(
        find_label(&h.app, LABEL).is_empty(),
        "Teams' label is hidden"
    );
}

#[test]
fn the_toggle_switches_to_teams_text_and_label_and_back() {
    let h = both_texts("7205", "0-voice-r");
    // The backend is not involved: the choice is the window's own.
    click(&player_buttons(&h, SHOW_TEAMS)[0]);
    assert!(voice_of(&h, "7205").show_teams);
    assert_eq!(find_label(&h.app, LABEL).len(), 1, "Teams' label");
    assert!(find_label(&h.app, WHISPER_LABEL).is_empty());
    assert!(find_label(&h.app, WARNING).is_empty());
    assert!(
        ElementHandle::find_by_element_id(&h.app, "VoicePlayer::whisper-text")
            .next()
            .is_none(),
        "Whisper's text is gone"
    );
    click(&player_buttons(&h, SHOW_WHISPER)[0]);
    assert!(!voice_of(&h, "7205").show_teams);
    assert_eq!(find_label(&h.app, WHISPER_LABEL).len(), 1);
    assert!(find_label(&h.app, LABEL).is_empty());
}

#[test]
fn a_long_transcript_is_folded_under_show_more_and_a_short_one_is_not() {
    let sentence =
        "The release waits for the database move, and the team checks the numbers again.";
    let cues: Vec<(i64, &str)> = (0..14).map(|i| (i * 2_000, sentence)).collect();
    let h = open_with(
        voice_row("7101", "0-voice-long", false),
        "0-voice-long",
        &cues,
    );
    let more = in_player(&h, "Show more");
    assert_eq!(more.len(), 1, "a long transcript has Show more");
    let folded = player_heights(&h.app)[0];
    let widths: Vec<f32> = ElementHandle::find_by_element_type_name(&h.app, "VoicePlayer")
        .map(|e| e.size().width)
        .collect();
    assert!(
        widths[0] > 360.0,
        "the transcript widens the bubble: {widths:?}"
    );

    click(&more[0]);
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
    assert_eq!(in_player(&h, "Show less").len(), 1);
    let open = player_heights(&h.app)[0];
    assert!(
        open > folded + 20.0,
        "Show more shows it all: {folded} -> {open}"
    );

    click(&in_player(&h, "Show less")[0]);
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
    assert_eq!(
        player_heights(&h.app)[0],
        folded,
        "Show less folds it again"
    );

    let short = open_with(
        voice_row("7102", "0-voice-short", false),
        "0-voice-short",
        &[(0, "The build is green again.")],
    );
    assert!(in_player(&short, "Show more").is_empty());
}

const ELEVENLABS_LABEL: &str = "ElevenLabs transcript. May contain errors.";
const SHOW_ELEVENLABS: &str = "Show ElevenLabs' transcript";
const AGAIN_ELEVENLABS: &str = "Transcribe again with ElevenLabs";
const AGAIN_WHISPER: &str = "Transcribe again with Whisper";
/// A made-up key; the rows never see it.
const KEY: &str = "sk_0123456789abcdef0123456789abcdef";

fn settle() {
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
}

/// The keys and URLs the row's "Transcribe again" sends.
fn record_again(h: &Harness) -> Log {
    let log: Log = Rc::default();
    let l = log.clone();
    h.app
        .global::<crate::VoiceStore>()
        .on_transcribe_again(move |key, url| l.borrow_mut().push(format!("again {key} {url}")));
    log
}

#[test]
fn an_elevenlabs_text_has_its_own_label_and_pill_name() {
    let h = open_after(
        voice_row("7301", "0-voice-s", false),
        "0-voice-s",
        &[(0, "Teams heard this.")],
        |e| e.test_speech_stored_elevenlabs("0-voice-s", &[(0, "ElevenLabs heard that.")]),
    );
    let v = voice_of(&h, "7301");
    assert_eq!(
        (v.stt_state.as_str(), v.stt_engine.as_str()),
        ("done", "elevenlabs")
    );
    assert_eq!(find_label(&h.app, ELEVENLABS_LABEL).len(), 1);
    assert!(find_label(&h.app, WHISPER_LABEL).is_empty());
    assert_eq!(
        player_buttons(&h, SHOW_ELEVENLABS).len(),
        1,
        "the pill names it"
    );
    assert!(player_buttons(&h, SHOW_WHISPER).is_empty());
    assert_eq!(player_buttons(&h, SHOW_TEAMS).len(), 1);
    assert!(
        ElementHandle::find_by_element_id(&h.app, "VoicePlayer::whisper-text")
            .next()
            .is_some(),
        "the text is drawn where Whisper's is"
    );
}

#[test]
fn a_fallback_note_shows_under_the_text() {
    let note = "ElevenLabs: No ElevenLabs credits left. Used Whisper on this computer instead.";
    let h = open_after(
        voice_row("7302", "0-voice-t", false),
        "0-voice-t",
        &[],
        |e| {
            e.test_speech_stored("0-voice-t", 0.9, &[(0, "Whisper heard that.", false)]);
            e.test_speech_note("0-voice-t", note);
        },
    );
    assert_eq!(voice_of(&h, "7302").stt_note, note);
    assert_eq!(find_label(&h.app, note).len(), 1);
    assert_eq!(
        find_label(&h.app, WHISPER_LABEL).len(),
        1,
        "Whisper's label"
    );
}

#[test]
fn an_elevenlabs_job_shows_the_upload_then_transcribing_with_cancel() {
    let h = open_after(
        voice_row("7303", "0-voice-u", false),
        "0-voice-u",
        &[],
        |e| e.test_speech_cloud_running("0-voice-u", 40),
    );
    let log = record_transcribe(&h);
    let v = voice_of(&h, "7303");
    assert_eq!(
        (v.stt_state.as_str(), v.stt_phase.as_str(), v.stt_progress),
        ("running", "uploading", 40)
    );
    assert_eq!(find_label(&h.app, "Sending to ElevenLabs… 40%").len(), 1);
    assert!(
        find_label(&h.app, "Transcribing, 40%").is_empty(),
        "no Whisper bar"
    );
    click(&in_player(&h, "Cancel")[0]);
    assert_eq!(*log.borrow(), ["cancel 0-voice-u"]);
}

// One harness per test: the message rows' model is a thread-local bound to the first window a
// thread opens (`ui::MESSAGES`), so a second harness in the same test draws no rows of its own.
#[test]
fn an_elevenlabs_job_says_transcribing_once_the_upload_is_done() {
    let h = open_after(
        voice_row("7304", "0-voice-v", false),
        "0-voice-v",
        &[],
        |e| e.test_speech_cloud_running("0-voice-v", 100),
    );
    assert_eq!(find_label(&h.app, "Transcribing…").len(), 1);
}

#[test]
fn with_elevenlabs_chosen_transcribe_needs_no_whisper() {
    let h = open_after(
        voice_row("7305", "0-voice-w", false),
        "0-voice-w",
        &[],
        |e| {
            e.test_speech_installed(false);
            e.test_choose_elevenlabs(KEY, "api.elevenlabs.io");
        },
    );
    let log = record_transcribe(&h);
    assert!(in_player(&h, "Set up transcription").is_empty());
    click(&in_player(&h, "Transcribe")[0]);
    assert_eq!(
        *log.borrow(),
        [format!("transcribe 0-voice-w {}", audio_url("0-voice-w"))]
    );
}

#[test]
fn transcribe_again_asks_before_the_text_is_replaced() {
    let h = open_after(
        voice_row("7306", "0-voice-x", false),
        "0-voice-x",
        &[],
        |e| {
            e.test_speech_stored("0-voice-x", 0.9, &[(0, "Whisper heard that.", false)]);
            e.test_choose_elevenlabs(KEY, "api.elevenlabs.io");
        },
    );
    let log = record_again(&h);
    let confirm = "ElevenLabs' text will replace the current text.";
    assert!(find_label(&h.app, confirm).is_empty());
    click(&player_buttons(&h, AGAIN_ELEVENLABS)[0]);
    settle();
    assert!(log.borrow().is_empty(), "nothing is sent before the answer");
    assert_eq!(find_label(&h.app, confirm).len(), 1);
    assert!(player_buttons(&h, AGAIN_ELEVENLABS).is_empty());

    // Cancel keeps the text and sends nothing.
    click(&player_buttons(&h, "Cancel")[0]);
    settle();
    assert!(log.borrow().is_empty());
    assert!(find_label(&h.app, confirm).is_empty());

    click(&player_buttons(&h, AGAIN_ELEVENLABS)[0]);
    settle();
    click(&player_buttons(&h, "Replace")[0]);
    settle();
    assert_eq!(
        *log.borrow(),
        [format!("again 0-voice-x {}", audio_url("0-voice-x"))]
    );
    assert!(find_label(&h.app, confirm).is_empty());
}

#[test]
fn transcribe_again_offers_nothing_when_the_other_engine_cannot_run() {
    // A Whisper text, ElevenLabs not chosen: nothing to offer.
    let h = open_after(
        voice_row("7307", "0-voice-y", false),
        "0-voice-y",
        &[],
        |e| {
            e.test_speech_installed(true);
            e.test_speech_stored("0-voice-y", 0.9, &[(0, "Whisper heard that.", false)]);
        },
    );
    assert_eq!(
        find_label(&h.app, WHISPER_LABEL).len(),
        1,
        "the row is drawn"
    );
    assert!(player_buttons(&h, AGAIN_ELEVENLABS).is_empty());
    assert!(player_buttons(&h, AGAIN_WHISPER).is_empty());
}

#[test]
fn transcribe_again_with_whisper_shows_once_whisper_is_installed() {
    let h = open_after(
        voice_row("7308", "0-voice-z", false),
        "0-voice-z",
        &[],
        |e| e.test_speech_stored_elevenlabs("0-voice-z", &[(0, "ElevenLabs heard that.")]),
    );
    assert_eq!(
        find_label(&h.app, ELEVENLABS_LABEL).len(),
        1,
        "the row is drawn"
    );
    assert!(
        player_buttons(&h, AGAIN_WHISPER).is_empty(),
        "Whisper is not installed"
    );
    h.engine.test_speech_installed(true);
    settle();
    assert_eq!(player_buttons(&h, AGAIN_WHISPER).len(), 1);
    assert!(player_buttons(&h, AGAIN_ELEVENLABS).is_empty());
}

#[test]
fn the_fingerprint_changes_with_the_engine_the_phase_and_the_note() {
    use crate::ui::row_fingerprint::{of, sample_row};
    let row = |engine: &'static str, phase: &'static str, note: &str| {
        let mut m = sample_row("1", "");
        m.voices.push(VoiceData {
            key: "0-voice-d".into(),
            url: audio_url("0-voice-d"),
            duration_ms: 13_000,
            peaks: vec![],
            unplayed: false,
            failed: false,
            stt_state: "running",
            whisper: vec![],
            stt_warn: false,
            stt_progress: 40,
            stt_error: String::new(),
            stt_engine: engine,
            stt_phase: phase,
            stt_note: note.into(),
            teams: vec![],
            can_transcribe: true,
        });
        of(&m)
    };
    let base = row("elevenlabs", "uploading", "");
    assert_eq!(base, row("elevenlabs", "uploading", ""));
    assert_ne!(base, row("whisper", "uploading", ""), "its engine");
    assert_ne!(base, row("elevenlabs", "transcribing", ""), "its phase");
    assert_ne!(base, row("elevenlabs", "uploading", "A note."), "its note");
}
