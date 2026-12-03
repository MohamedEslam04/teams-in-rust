//! Organizer and presenter controls in a meeting (mute others, remove or deny, spotlight, hands,
//! lock, roles, end for all) as pure request builders, and what the roster and a conversation
//! update say about them (offline, synthetic fixtures).

use calling::Links;
use calling::signaling::bodies::parse_links;
use calling::signaling::controls::Controls;
use calling::signaling::organizer::{Moderation, meeting_locked, moderation_request};
use calling::signaling::roster::{MeetingRole, RaisedHand, Roster};
use calling::signaling::{CallSession, CallbackLinks, LocalEndpoint};
use reqwest::Method;
use serde_json::{Value, json};

const CONTROLLER: &str = "https://api.flightproxy.skype.com/api/v2/cp/conv-example.conv.skype.com/conv/AAAAAAAAAAAAAAAAAAAAAA?i=1";
const ORGANIZER: &str = "8:orgid:00000000-0000-0000-0000-0000000000a1";
const PRESENTER: &str = "8:orgid:00000000-0000-0000-0000-0000000000a2";
const ME: &str = "8:orgid:00000000-0000-0000-0000-0000000000b2";
const GUEST: &str = "8:teamsvisitor:00000000000000000000000000000c01";

fn session() -> CallSession {
    CallSession {
        me: LocalEndpoint {
            mri: ME.into(),
            display_name: "Self Example".into(),
            endpoint_id: "sess-1".into(),
            participant_id: "part-1".into(),
            language_id: "en-US".into(),
        },
        callbacks: CallbackLinks::new("https://trouter.example.invalid/v4/f/AbCd/", "sess-1"),
        chain_id: "chain-1".into(),
        media_leg_id: "LEG1".into(),
    }
}

fn fixture(name: &str) -> Value {
    let text = match name {
        "roster_moderation" => include_str!("fixtures/organizer/roster_moderation.json"),
        "conversation_update_locked" => {
            include_str!("fixtures/organizer/conversation_update_locked.json")
        }
        other => panic!("no fixture {other}"),
    };
    serde_json::from_str(text).unwrap()
}

fn links() -> Links {
    parse_links(&fixture("conversation_update_locked")["links"])
}

fn roster() -> Roster {
    let mut r = Roster::default();
    assert!(r.apply(&fixture("roster_moderation")));
    r
}

fn request(m: &Moderation) -> calling::signaling::organizer::ModerationRequest {
    moderation_request(
        &session(),
        &links(),
        CONTROLLER,
        &mut Controls::default(),
        m,
    )
    .unwrap()
}

#[test]
fn the_roster_reads_a_spotlight_like_a_hand() {
    let r = roster();
    let p = r.get(PRESENTER).unwrap();
    assert_eq!(
        p.spotlight,
        Some(RaisedHand {
            state_id: "spot-7".into(),
            rank: Some(1)
        })
    );
    assert_eq!(p.hand.as_ref().unwrap().state_id, "hand-3");
    assert_eq!(r.get(ORGANIZER).unwrap().spotlight, None);
}

/// Teams web reads a role from `meetingRole`, the `meetingRoles` list and the endpoint's
/// `endpointMeetingRoles`; an attendee anywhere is an attendee.
#[test]
fn the_role_comes_from_every_place_teams_names_it() {
    let r = roster();
    assert_eq!(r.get(ORGANIZER).unwrap().role, Some(MeetingRole::Organizer));
    assert_eq!(r.get(PRESENTER).unwrap().role, Some(MeetingRole::Presenter));
    assert_eq!(
        r.get(ME).unwrap().role,
        Some(MeetingRole::Attendee),
        "the endpoint's attendee role wins over the participant's presenter"
    );
    assert_eq!(r.get(GUEST).unwrap().role, Some(MeetingRole::Attendee));
}

#[test]
fn muting_names_each_person_with_the_specified_scope() {
    let r = request(&Moderation::Mute(vec![PRESENTER.into(), ORGANIZER.into()]));
    assert_eq!(r.op, "mute_participants");
    assert_eq!(r.method, Method::POST);
    assert_eq!(r.url, links().get("mute").unwrap());
    assert_eq!(
        r.body,
        json!({
            "from": session().me.wire(),
            "scope": "specified",
            "muteParticipants": [{"id": PRESENTER}, {"id": ORGANIZER}],
            "mediaTypes": ["audio"],
        })
    );
}

#[test]
fn removing_or_denying_names_the_person_and_both_callbacks() {
    let r = request(&Moderation::Remove {
        mri: GUEST.into(),
        display_name: "Guest Example".into(),
    });
    assert_eq!((r.op, r.method), ("remove_participant", Method::POST));
    assert_eq!(r.url, links().get("removeParticipant").unwrap());
    assert_eq!(r.body["participants"]["from"], session().me.wire());
    assert_eq!(
        r.body["participants"]["to"],
        json!([{"id": GUEST, "displayName": "Guest Example"}])
    );
    let s = session();
    assert_eq!(
        r.body["links"]["removeParticipantSuccess"],
        s.callbacks.conversation("removeParticipantSuccess")
    );
    assert_eq!(
        r.body["links"]["removeParticipantFailure"],
        s.callbacks.conversation("removeParticipantFailure")
    );
}

#[test]
fn a_spotlight_is_a_published_state_for_that_person_and_each_takes_a_new_sequence() {
    let (s, links) = (session(), links());
    let mut controls = Controls::default();
    let mut next = |m| moderation_request(&s, &links, CONTROLLER, &mut controls, &m).unwrap();
    let a = next(Moderation::Spotlight(PRESENTER.into()));
    assert_eq!((a.op, a.method.clone()), ("publish_state", Method::POST));
    assert_eq!(a.url, links.get("publishState").unwrap());
    assert_eq!(
        a.body,
        json!({
            "from": s.me.wire(),
            "publishedState": {
                "stateType": "spotlight",
                "level": "user",
                "content": {},
                "sequenceNumber": 1,
            },
            "scope": "specified",
            "to": [{"id": PRESENTER}],
        })
    );
    let own = next(Moderation::Spotlight(ME.into()));
    assert_eq!(own.body["publishedState"]["sequenceNumber"], 2);
    assert!(own.body.get("scope").is_none() && own.body.get("to").is_none());
}

#[test]
fn a_spotlight_or_someone_elses_hand_is_withdrawn_by_its_state_id() {
    let r = request(&Moderation::RemoveStates(vec!["spot-7".into()]));
    assert_eq!((r.op, r.method), ("remove_state", Method::POST));
    assert_eq!(r.url, links().get("removeState").unwrap());
    assert_eq!(
        r.body,
        json!({"from": session().me.wire(), "sequenceNumber": 1, "scope": "specified", "stateIds": ["spot-7"]})
    );
}

#[test]
fn lowering_all_hands_removes_every_raise_hands_state() {
    let r = request(&Moderation::LowerAllHands);
    assert_eq!(r.url, links().get("removeState").unwrap());
    assert_eq!(
        r.body,
        json!({"from": session().me.wire(), "sequenceNumber": 1, "scope": "all", "stateType": "raiseHands"})
    );
}

#[test]
fn locking_puts_the_meeting_setting() {
    let r = request(&Moderation::Lock(true));
    assert_eq!((r.op, r.method), ("update_meeting_settings", Method::PUT));
    assert_eq!(r.url, links().get("updateMeetingSettings").unwrap());
    assert_eq!(
        r.body,
        json!({"from": session().me.wire(), "meetingSettings": {"lockMeeting": true}, "sequenceNumber": 1})
    );
    assert_eq!(
        request(&Moderation::Lock(false)).body["meetingSettings"]["lockMeeting"],
        false
    );
}

#[test]
fn a_role_change_targets_one_person_with_the_wire_role() {
    let r = request(&Moderation::Role {
        mri: PRESENTER.into(),
        role: MeetingRole::Attendee,
    });
    assert_eq!((r.op, r.method), ("update_participant_role", Method::POST));
    assert_eq!(r.url, links().get("updateParticipantRole").unwrap());
    assert_eq!(
        r.body,
        json!({"from": session().me.wire(), "scope": "specified", "to": [{"id": PRESENTER, "meetingRole": "attendee"}]})
    );
}

#[test]
fn ending_for_everyone_deletes_the_conversation() {
    let r = request(&Moderation::EndForAll);
    assert_eq!((r.op, r.method), ("end_for_all", Method::DELETE));
    assert_eq!(r.url, CONTROLLER);
    assert_eq!(
        r.body,
        json!({
            "participants": {"from": session().me.wire()},
            "conversationTransactionEnd": {"reason": "noError", "code": 0, "phrase": "ConversationEndForAllInitiated"},
            "callTransactionEnd": {"code": 0, "phrase": "CallEndReasonLocalUserInitiated"},
        })
    );
    let no_controller = moderation_request(
        &session(),
        &links(),
        "",
        &mut Controls::default(),
        &Moderation::EndForAll,
    );
    assert!(
        no_controller.is_err(),
        "nothing to delete without a controller"
    );
}

#[test]
fn an_operation_without_its_link_goes_under_the_controller() {
    let r = moderation_request(
        &session(),
        &Links::default(),
        CONTROLLER,
        &mut Controls::default(),
        &Moderation::Mute(vec![PRESENTER.into()]),
    )
    .unwrap();
    assert_eq!(
        r.url,
        "https://api.flightproxy.skype.com/api/v2/cp/conv-example.conv.skype.com/conv/AAAAAAAAAAAAAAAAAAAAAA/mute?i=1"
    );
}

#[test]
fn a_conversation_update_says_whether_the_meeting_is_locked() {
    assert_eq!(
        meeting_locked(&fixture("conversation_update_locked")),
        Some(true)
    );
    assert_eq!(
        meeting_locked(&json!({"meetingCapability": {"lockMeeting": false}})),
        Some(false)
    );
    assert_eq!(meeting_locked(&json!({"meetingDetails": {}})), None);
    assert_eq!(meeting_locked(&json!({"other": 1})), None);
}
