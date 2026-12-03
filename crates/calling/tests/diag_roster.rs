//! The roster's changes as one log line (`calling::diag::roster_delta`): short ids, roles and
//! states only, never a name.

use calling::diag::roster_delta;
use calling::signaling::roster::{Roster, roster_snapshot};
use serde_json::{Value, json};

fn fixture(name: &str) -> Value {
    let text = match name {
        "join_answer" => include_str!("fixtures/controls/join_answer.json"),
        "roster_delta" => include_str!("fixtures/controls/roster_delta.json"),
        other => panic!("no fixture {other}"),
    };
    serde_json::from_str(text).unwrap()
}

fn joined() -> Roster {
    let answer = fixture("join_answer");
    let mut roster = Roster::default();
    assert!(roster.apply_snapshot(roster_snapshot(&answer).unwrap()));
    roster
}

#[test]
fn joining_lists_everyone_with_their_role_and_the_lobby() {
    let line = roster_delta(&Roster::default(), &joined()).unwrap();
    assert!(line.starts_with("count=4 lobby=1 joined=["), "{line}");
    assert!(line.contains("..0000a1(organizer)"), "{line}");
    assert!(line.contains("..0000a2(presenter)"), "{line}");
    assert!(line.contains("..0000b2(attendee)"), "{line}");
    assert!(line.contains("..000c01(- lobby)"), "{line}");
    assert!(line.ends_with("left=[] changed=[]"), "{line}");
    // Short ids only: no display name, no whole MRI.
    assert!(!line.contains("Example"), "{line}");
    assert!(!line.contains("8:orgid:"), "{line}");
}

#[test]
fn a_delta_says_who_left_and_what_changed() {
    let before = joined();
    let mut after = before.clone();
    assert!(after.apply(&fixture("roster_delta")));
    assert_eq!(
        roster_delta(&before, &after).unwrap(),
        "count=3 lobby=0 joined=[] left=[..000c01] changed=[..0000a2 unmuted+hand down]"
    );
}

#[test]
fn admission_role_changes_and_nothing_changed() {
    let before = joined();
    assert_eq!(roster_delta(&before, &before), None);
    let mut after = before.clone();
    after.apply(&json!({"participants": {
        "8:orgid:00000000-0000-0000-0000-0000000000b2": {
            "version": 3, "state": "active", "meetingRole": "presenter",
            "endpoints": {"00000000-0000-4000-8000-0000000000e3": {
                "modalityJoined": "Call",
                "endpointState": {"endpointStateSequenceNumber": 1, "state": {"isMuted": false}},
                "call": {"mediaStreams": [{"type": "audio", "label": "main-audio", "sourceId": 401,
                    "direction": "sendrecv", "serverMuted": false}]}
            }}
        }
    }}));
    let line = roster_delta(&before, &after).unwrap();
    assert!(
        line.contains("..0000b2 role attendee->presenter+unmuted"),
        "{line}"
    );
}
