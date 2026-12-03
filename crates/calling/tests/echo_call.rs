//! "Make a test call": the conversation that calls nobody, the add of Teams' echo bot into it with
//! the 1:1 chat with the bot, that chat's ids and create body, and the end once the bot leaves.
//! Shapes from rusty-teams (MIT), live there; synthetic values only.

use calling::Links;
use calling::signaling::echo::{
    ECHO_BOT_MRI, EchoWatch, echo_bot_request, echo_bot_threads, echo_chat_body, test_call_body,
};
use calling::signaling::{CallSession, CallbackLinks, LocalEndpoint};
use calling::{Modality, SdpBlob};
use serde_json::{Value, json};

const ME: &str = "8:orgid:00000000-0000-0000-0000-0000000000b2";
const CONTROLLER: &str =
    "https://api.flightproxy.skype.com/api/v2/cp/conv-example.conv.skype.com/conv/AAAA?i=1";
const THREAD: &str =
    "19:00000000-0000-0000-0000-0000000000b2_cf28171e-fcfd-47e4-a1d6-79460b0b3ca0@unq.gbl.spaces";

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

#[test]
fn the_echo_bot_is_rusty_teams_proven_one() {
    assert_eq!(ECHO_BOT_MRI, "28:cf28171e-fcfd-47e4-a1d6-79460b0b3ca0");
}

/// The test call rings nobody: Teams' `UserInitiatedTestCall` scenario, no dial-out, no chat.
#[test]
fn a_test_call_rings_nobody_in_the_test_call_scenario() {
    let b = test_call_body(&session(), &SdpBlob::ngc("v=0\r\n"), &[Modality::Audio]);
    let req = &b["conversationRequest"];
    assert_eq!(req["scenario"], "UserInitiatedTestCall");
    assert_eq!(req["suppressDialout"], true);
    assert_eq!(b["participants"]["to"], json!([]));
    assert_eq!(b["participants"]["from"]["id"], ME);
    assert_eq!(b["groupChat"], Value::Null);
    assert_eq!(b["callInvitation"]["callModalities"], json!(["Audio"]));
}

/// Once the call runs the bot is added with the 1:1 chat with it, on the conversation's
/// `addParticipantAndModality` link: no display name, a fresh participant id, both callbacks.
#[test]
fn the_echo_bot_is_added_with_its_chat() {
    let links = Links(
        [(
            "addParticipantAndModality".to_owned(),
            "https://conv.example.invalid/addParticipantAndModality".to_owned(),
        )]
        .into_iter()
        .collect(),
    );
    let (url, b) = echo_bot_request(&session(), &links, CONTROLLER, THREAD);
    assert_eq!(
        url,
        "https://conv.example.invalid/addParticipantAndModality"
    );
    let to = &b["participants"]["to"][0];
    assert_eq!(to["id"], ECHO_BOT_MRI);
    assert!(to.get("displayName").is_none(), "{to}");
    assert_eq!(to["participantId"].as_str().map(str::len), Some(36));
    assert_eq!(
        b["groupChat"],
        json!({"threadId": THREAD, "messageId": null})
    );
    assert_eq!(b["groupContext"], Value::Null);
    assert_eq!(b["disableUnmute"], false);
    for name in ["addParticipantSuccess", "addParticipantFailure"] {
        assert!(
            b["links"][name]
                .as_str()
                .is_some_and(|l| l.contains(&format!("conversation/{name}/"))),
            "{name}: {}",
            b["links"]
        );
    }
    // Without the link, under the controller.
    let (url, _) = echo_bot_request(&session(), &Links::default(), CONTROLLER, THREAD);
    assert!(
        url.contains("/conv/AAAA/addParticipantAndModality"),
        "{url}"
    );
}

/// The 1:1 chat with the bot has one of two ids (either order); none for a guest.
#[test]
fn the_echo_chat_is_looked_up_in_both_orders() {
    let [first, second] = echo_bot_threads(ME).unwrap();
    assert_eq!(first, THREAD);
    assert_eq!(
        second,
        "19:cf28171e-fcfd-47e4-a1d6-79460b0b3ca0_00000000-0000-0000-0000-0000000000b2@unq.gbl.spaces"
    );
    assert_eq!(echo_bot_threads("8:teamsvisitor:abc"), None);
}

#[test]
fn the_echo_chat_is_created_as_a_unique_roster_chat() {
    let b = echo_chat_body(ME);
    assert_eq!(
        b["members"],
        json!([{"id": ME, "role": "Admin"}, {"id": ECHO_BOT_MRI, "role": "Admin"}])
    );
    assert_eq!(b["properties"]["threadType"], "chat");
    assert_eq!(b["properties"]["fixedRoster"], true);
    assert_eq!(b["properties"]["uniquerosterthread"], true);
}

/// The test call ends when the bot hangs up, as in Teams: once it was in the roster and is not.
#[test]
fn the_test_call_ends_once_the_bot_left() {
    let mut watch = EchoWatch::default();
    assert!(!watch.bot_left([ME]), "not in yet");
    assert!(!watch.bot_left([ME, ECHO_BOT_MRI]));
    assert!(!watch.bot_left([ECHO_BOT_MRI]));
    assert!(watch.bot_left([ME]), "gone");
    assert!(watch.seen());
    assert!(!EchoWatch::default().seen());
}
