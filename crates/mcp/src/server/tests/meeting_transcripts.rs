//! Meeting recordings and transcripts: `read_chat` says what a recording or transcript message is
//! in plain words instead of Teams' "Play" link and JSON, and `read_meeting_transcript` returns
//! Teams' transcript of a recording, behind the chat's own level.

use super::*;
use crate::gateway::{
    MEETING_TRANSCRIPT_GONE, MEETING_TRANSCRIPT_NO_ACCESS, MEETING_TRANSCRIPT_NOT_READY,
    NO_MEETING_RECORDING, NO_MEETING_TRANSCRIPT, ServiceError, not_a_recording,
};
use teams_proto::model::Message;
use teams_proto::recaps::Cue;

fn set_page(h: &Harness, page: Vec<Message>) {
    *h.fake.page.lock().unwrap() = Some(page);
}

/// A recorded and transcribed meeting, as its chat holds it: transcription and recording start
/// (1000, 1100), the recording is saved (2000) and ready (2100), and a message after it (3000).
fn meeting_page() -> Vec<Message> {
    vec![
        transcript_message(MEETING_ALLOWED, 1_000, "call-1"),
        recording_message(MEETING_ALLOWED, 1_100, "Initial", "call-1"),
        recording_message(MEETING_ALLOWED, 2_000, "ChunkFinished", "call-1"),
        recording_message(MEETING_ALLOWED, 2_100, "Success", "call-1"),
        msg(MEETING_ALLOWED, OTHER, "thanks all", 3_000),
    ]
}

async fn transcript(
    s: &Server,
    chat: &str,
    message_id: Option<&str>,
    from_line: Option<u32>,
) -> Result<String, String> {
    s.read_meeting_transcript(Parameters(ReadMeetingTranscript {
        chat_id: chat.to_string(),
        message_id: message_id.map(str::to_string),
        from_line,
    }))
    .await
}

#[tokio::test]
async fn read_chat_says_what_a_recording_and_a_transcript_are_instead_of_play_and_json() {
    let h = harness();
    h.allow(MEETING_ALLOWED, Level::Read);
    set_page(&h, meeting_page());
    let out = call(&h.server(), "read_chat", MEETING_ALLOWED)
        .await
        .unwrap();
    assert!(
        out.contains("(message 1000, sender 8:orgid:other): Meeting transcription started."),
        "{out}"
    );
    assert!(
        out.contains(
            "(message 2100, sender 8:orgid:other): Meeting recording ready: Weekly sync-20261201_100000-Meeting Recording (19:02). It has a transcript: read_meeting_transcript reads it. Recording: https://contoso-my.sharepoint.com/"
        ),
        "{out}"
    );
    assert!(out.contains("thanks all"), "{out}");
    for raw in ["Play", "scopeId", "isExportedToOdsp", "storageId", "{\\\""] {
        assert!(!out.contains(raw), "raw {raw:?} in:\n{out}");
    }
    // The recording's earlier states say nothing its ready message does not.
    for earlier in ["message 1100", "message 2000", "recording started"] {
        assert!(!out.contains(earlier), "{earlier:?} in:\n{out}");
    }
}

#[tokio::test]
async fn a_recording_still_being_saved_or_failed_reads_as_such() {
    let h = harness();
    h.allow(MEETING_ALLOWED, Level::Read);
    set_page(
        &h,
        vec![
            recording_message(MEETING_ALLOWED, 1_100, "Initial", "call-1"),
            recording_message(MEETING_ALLOWED, 1_200, "Failure", "call-2"),
        ],
    );
    let out = call(&h.server(), "read_chat", MEETING_ALLOWED)
        .await
        .unwrap();
    assert!(
        out.contains("(message 1100, sender 8:orgid:other): Meeting recording started, or Teams is still saving it."),
        "{out}"
    );
    assert!(
        out.contains("(message 1200, sender 8:orgid:other): Meeting recording failed."),
        "{out}"
    );
    assert!(!out.contains("Play"), "{out}");
}

#[tokio::test]
async fn the_transcript_has_speakers_and_times_and_is_read_from_the_recordings_item() {
    let h = harness();
    h.allow(MEETING_ALLOWED, Level::Read);
    set_page(&h, meeting_page());
    let out = transcript(&h.server(), MEETING_ALLOWED, None, None)
        .await
        .unwrap();
    let lines: Vec<&str> = out.lines().collect();
    assert!(
        lines[0].starts_with(
            "Meeting transcript made by Teams (may contain errors): Weekly sync-20261201_100000-Meeting Recording. Recording message 2100, posted 1970-01-01T00:00Z, recording started 1970-01-01T00:00Z, length 19:02. 2 lines."
        ),
        "{out}"
    );
    assert_eq!(
        &lines[1..],
        [
            format!("[0:00:05] Alex Example: {MEETING_SAID}").as_str(),
            "[0:01:05] Sam Example: sounds good",
        ]
    );
    assert!(
        h.fake.fetched("meeting_transcript item-call-1"),
        "{:?}",
        h.fake.calls()
    );
    let reads: Vec<_> = h
        .log()
        .into_iter()
        .filter(|l| l["tool"] == "read_meeting_transcript")
        .collect();
    assert_eq!(reads.len(), 1);
    assert_eq!(reads[0]["decision"], "allowed");
    assert_eq!(reads[0]["hashes"][0], hash_id(MEETING_ALLOWED));
}

#[tokio::test]
async fn a_blocked_meeting_chat_gives_no_transcript_and_nothing_is_fetched() {
    let h = harness();
    h.allow(MEETING_ALLOWED, Level::Read);
    set_page(&h, meeting_page());
    let s = h.server();
    assert_eq!(
        transcript(&s, MEETING_BLOCKED, None, None).await,
        Err(REFUSAL.to_string())
    );
    assert!(h.fake.calls().is_empty(), "{:?}", h.fake.calls());
    // The calendar switch does not open it either: the chat's own level decides.
    let scope = h.scope.clone();
    h.set(|p| p.scope_entry(&scope).calendar_people = true);
    assert_eq!(
        transcript(&s, MEETING_BLOCKED, None, None).await,
        Err(REFUSAL.to_string())
    );
    assert!(h.fake.calls().is_empty(), "{:?}", h.fake.calls());
}

#[tokio::test]
async fn a_transcript_fetched_while_the_chat_was_blocked_is_dropped() {
    let h = harness();
    h.allow(MEETING_ALLOWED, Level::Read);
    set_page(&h, meeting_page());
    let (writer, scope) = (h.writer.clone(), h.scope.clone());
    *h.fake.during_meeting_transcript.lock().unwrap() = Some(Box::new(move || {
        writer
            .update(|p| {
                p.scope_entry(&scope)
                    .set_conversation(MEETING_ALLOWED, None)
                    .unwrap()
            })
            .unwrap();
    }));
    let out = transcript(&h.server(), MEETING_ALLOWED, None, None).await;
    assert_eq!(out, Err(REFUSAL.to_string()));
}

#[tokio::test]
async fn a_chat_without_a_finished_recording_says_why_and_asks_nothing_more() {
    let h = harness();
    h.allow(MEETING_ALLOWED, Level::Read);
    let s = h.server();
    set_page(&h, vec![msg(MEETING_ALLOWED, OTHER, "hello", 1_000)]);
    assert_eq!(
        transcript(&s, MEETING_ALLOWED, None, None).await,
        Err(NO_MEETING_RECORDING.to_string())
    );
    // Transcription started, the recording is still being saved.
    set_page(
        &h,
        vec![
            transcript_message(MEETING_ALLOWED, 1_000, "call-1"),
            recording_message(MEETING_ALLOWED, 1_100, "ChunkFinished", "call-1"),
        ],
    );
    assert_eq!(
        transcript(&s, MEETING_ALLOWED, None, None).await,
        Err(MEETING_TRANSCRIPT_NOT_READY.to_string())
    );
    // A deleted recording message is no recording.
    let mut gone = recording_message(MEETING_ALLOWED, 2_100, "Success", "call-1");
    gone.deleted = true;
    set_page(&h, vec![gone]);
    assert_eq!(
        transcript(&s, MEETING_ALLOWED, None, None).await,
        Err(NO_MEETING_RECORDING.to_string())
    );
    assert!(
        !h.fake.fetched("meeting_transcript"),
        "{:?}",
        h.fake.calls()
    );
}

#[tokio::test]
async fn what_teams_answers_for_the_transcript_becomes_a_fixed_text() {
    for (answer, text) in [
        (Ok(None), NO_MEETING_TRANSCRIPT),
        (Ok(Some(Vec::<Cue>::new())), NO_MEETING_TRANSCRIPT),
        (Err(ServiceError::NotAllowed), MEETING_TRANSCRIPT_NO_ACCESS),
        (Err(ServiceError::NotFound), MEETING_TRANSCRIPT_GONE),
        (Err(ServiceError::Throttled), ServiceError::Throttled.text()),
    ] {
        let h = harness();
        h.allow(MEETING_ALLOWED, Level::Read);
        set_page(&h, meeting_page());
        *h.fake.meeting_transcript.lock().unwrap() = Some(answer.clone());
        assert_eq!(
            transcript(&h.server(), MEETING_ALLOWED, None, None).await,
            Err(text.to_string()),
            "{answer:?}"
        );
    }
}

#[tokio::test]
async fn the_newest_recording_is_read_unless_a_message_names_another() {
    let h = harness();
    h.allow(MEETING_ALLOWED, Level::Read);
    let mut page = meeting_page();
    page.push(recording_message(
        MEETING_ALLOWED,
        9_100,
        "Success",
        "call-2",
    ));
    set_page(&h, page);
    let s = h.server();
    let newest = transcript(&s, MEETING_ALLOWED, None, None).await.unwrap();
    assert!(newest.contains("Recording message 9100"), "{newest}");
    assert!(h.fake.fetched("meeting_transcript item-call-2"));
    let named = transcript(&s, MEETING_ALLOWED, Some("2100"), None)
        .await
        .unwrap();
    assert!(named.contains("Recording message 2100"), "{named}");
    assert!(h.fake.fetched("meeting_transcript item-call-1"));
    assert_eq!(
        transcript(&s, MEETING_ALLOWED, Some("3000"), None).await,
        Err(not_a_recording("3000", &["2100", "9100"]))
    );
}

#[tokio::test]
async fn a_long_transcript_comes_in_parts() {
    let h = harness();
    h.allow(MEETING_ALLOWED, Level::Read);
    set_page(&h, meeting_page());
    let cues: Vec<Cue> = (0..3_000)
        .map(|i| Cue {
            start_ms: i * 1_000,
            speaker: if i % 2 == 0 {
                "Alex Example"
            } else {
                "Sam Example"
            }
            .into(),
            text: format!("line {i} of a long meeting"),
        })
        .collect();
    *h.fake.meeting_transcript.lock().unwrap() = Some(Ok(Some(cues)));
    let s = h.server();
    let first = transcript(&s, MEETING_ALLOWED, None, None).await.unwrap();
    assert!(first.contains("3000 lines"), "{}", &first[..200]);
    assert!(first.contains("] Alex Example: line 0 of a long meeting"));
    let next = first
        .lines()
        .last()
        .and_then(|l| l.strip_prefix("(more lines: from_line="))
        .and_then(|l| l.strip_suffix(')'))
        .and_then(|n| n.parse::<u32>().ok())
        .expect("where the next part starts");
    assert!(first.chars().count() < 45_000);
    let second = transcript(&s, MEETING_ALLOWED, None, Some(next))
        .await
        .unwrap();
    assert!(
        second
            .lines()
            .nth(1)
            .unwrap()
            .contains(&format!(": line {} of a long meeting", next - 1)),
        "{}",
        &second[..300]
    );
}
