//! Teams' own transcript under a voice message (`docs/designs/speech-to-text.md`, slice 6),
//! through the real engine and window: a row with Teams' text shows it with its label, a row
//! without shows nothing new, a deleted message shows none, and the row is drawn again when a
//! cue changes. The fixtures are synthetic English sentences.

use super::*;
use crate::data::{SegmentData, VoiceData};
use store::MessageRow;

const LABEL: &str =
    "Teams' transcript. It may miss words, English words inside Arabic in particular.";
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
    let store = Store::open_in_memory().unwrap();
    demo::seed(&store, teams_proto::time::now_ms()).unwrap();
    store.upsert_message(&row).unwrap();
    let h = Harness::with_store(store);
    if !cues.is_empty() {
        h.engine.test_teams_preview(key, cues);
    }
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
fn a_row_without_teams_text_shows_nothing_new() {
    let h = open_with(voice_row("7002", "0-voice-b", false), "0-voice-b", &[]);
    let v = voice_of(&h, "7002");
    assert!(!v.has_teams);
    assert_eq!(v.stt_state, "none");
    assert!(find_label(&h.app, LABEL).is_empty());
    let heights = player_heights(&h.app);
    assert!(!heights.is_empty(), "the player is drawn");
    assert!(
        heights.iter().all(|&height| height == PLAYER_HEIGHT),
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
