//! A message sent through `send_draft` puts a hand-set Be right back or Appear away back to the
//! automatic status, and says so in its answer; nothing else the AI does touches the status.

use super::*;
use crate::access_log::{STATUS_RESET_FILE, take_status_reset};
use teams_proto::time::now_ms;

fn be_away(h: &Harness, availability: &str, activity: &str) {
    *h.fake.my_presence.lock().unwrap() = Some((availability.into(), activity.into()));
}

/// The presence writes the fake recorded.
fn status_writes(h: &Harness) -> Vec<String> {
    h.fake
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("execute Presence"))
        .collect()
}

async fn send_text(h: &Harness) -> String {
    let s = h.server();
    let drafted = s
        .draft_message(Parameters(chat_text("on my way")))
        .await
        .unwrap();
    s.send_draft(Parameters(DraftId {
        draft_id: draft_id_of(&drafted),
    }))
    .await
    .unwrap()
}

#[tokio::test]
async fn a_message_resets_be_right_back_and_the_answer_says_so() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    be_away(&h, "BeRightBack", "BeRightBack");
    let answer = send_text(&h).await;
    assert!(answer.starts_with("Done."), "{answer}");
    assert!(
        answer.contains("status was reset from Be right back to automatic"),
        "{answer}"
    );
    assert_eq!(
        status_writes(&h),
        ["execute Presence { availability: None, until_iso: None }"]
    );
    // The desktop app is told, to show its Undo notice.
    let data = h.dir.path().join("data");
    assert!(data.join(STATUS_RESET_FILE).exists());
    assert_eq!(
        take_status_reset(&data, now_ms()).as_deref(),
        Some("BeRightBack")
    );
}

#[tokio::test]
async fn a_message_resets_appear_away_too() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    be_away(&h, "Away", "Away");
    let answer = send_text(&h).await;
    assert!(
        answer.contains("status was reset from Appear away to automatic"),
        "{answer}"
    );
    assert_eq!(status_writes(&h).len(), 1);
}

#[tokio::test]
async fn busy_do_not_disturb_offline_and_automatic_statuses_are_left_alone() {
    for (availability, activity) in [
        ("Busy", ""),
        ("DoNotDisturb", ""),
        ("Offline", "OffWork"),
        ("Available", ""),
        ("Away", "Inactive"),
    ] {
        let h = harness();
        h.allow(ALLOWED, Level::ReadDraft);
        be_away(&h, availability, activity);
        let answer = send_text(&h).await;
        assert!(!answer.contains("was reset"), "{availability}: {answer}");
        assert!(status_writes(&h).is_empty(), "{availability}");
    }
}

#[tokio::test]
async fn a_reaction_leaves_a_hand_set_status_alone() {
    let h = harness();
    h.allow(ALLOWED, Level::ReadDraft);
    *h.fake.page.lock().unwrap() = Some(vec![msg(ALLOWED, OTHER, "lunch?", 5_000)]);
    be_away(&h, "BeRightBack", "BeRightBack");
    let s = h.server();
    let drafted = s
        .draft_reaction(Parameters(DraftReaction {
            chat_id: ALLOWED.into(),
            message_id: "5000".into(),
            reaction: "like".into(),
            remove: false,
        }))
        .await
        .unwrap();
    let answer = s
        .send_draft(Parameters(DraftId {
            draft_id: draft_id_of(&drafted),
        }))
        .await
        .unwrap();
    assert!(!answer.contains("was reset"), "{answer}");
    assert!(status_writes(&h).is_empty());
    assert!(!h.dir.path().join("data").join(STATUS_RESET_FILE).exists());
}
