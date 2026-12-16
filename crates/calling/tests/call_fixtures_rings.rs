//! Regression fixtures for incoming call rings and their end callbacks: one of each for every
//! kind of caller we have seen or expect (a work colleague, another company, a guest, a Teams
//! free account, a phone number, a bot, a group chat), anonymized (`tests/fixtures/rings/README.md`),
//! and what `invitation` derives from each today: the log line, whether the call is multi-party,
//! and the end reason.
//!
//! They pin current behaviour. Where the behaviour is a known gap (the audit lists it), the test
//! says so, so a fix changes the expected line on purpose.

use calling::Modality;
use calling::invitation::{
    CallEvent, EndReason, group_thread, is_multi_party, mri_kind, own_participant_id,
    parse_call_event, parse_invitation, ring_summary,
};
use serde_json::Value;

/// A callback URL of the kind the calling trouter pushes for an ended call.
const END_URL: &str =
    "https://trouter.example.invalid/v4/f/AbCd/callAgent/sess-1/ff96380a/call/end/";

const GROUP_THREAD: &str = "19:0a1b2c3d4e5f60718293a4b5c6d7e8f9@thread.v2";
const LINKS: &str = "links=[attach,mediaAnswer,progress,reject,udpTransport]";
const ONE_TO_ONE_KEYS: &str =
    "keys=[callNotification,conversationInvitation,debugContent,groupContext]";
const GROUP_KEYS: &str = "keys=[callNotification,conversationInvitation,debugContent,groupChat,groupContext,meetingProperties]";

struct Case {
    name: &'static str,
    ring: &'static str,
    end: &'static str,
    /// The caller's kind of id, as the log prints it.
    kind: &'static str,
    /// `from.displayName` when the ring carries a non-empty one.
    display_name: Option<&'static str>,
    summary: String,
    multi_party: bool,
    group_thread: Option<&'static str>,
    modalities: Vec<Modality>,
    end_reason: (i64, i64, &'static str),
}

macro_rules! fixture {
    ($name:literal) => {
        (
            include_str!(concat!("fixtures/rings/", $name, ".ring.json")),
            include_str!(concat!("fixtures/rings/", $name, ".end.json")),
        )
    };
}

fn summary(
    kind: &str,
    tenants: &str,
    modalities: &str,
    multi: bool,
    chat: bool,
    keys: &str,
) -> String {
    format!(
        "from={kind} tenants={tenants} offer=none modalities={modalities} {LINKS} \
         multiParty={multi} groupChat={} {keys}",
        if chat { "yes" } else { "no" }
    )
}

fn cases() -> Vec<Case> {
    let (ring, end) = fixture!("one_to_one_orgid");
    let one_to_one = Case {
        name: "one_to_one_orgid",
        ring,
        end,
        kind: "8:orgid",
        display_name: Some("Caller Example"),
        summary: summary("8:orgid", "same", "[Audio]", false, false, ONE_TO_ONE_KEYS),
        multi_party: false,
        group_thread: None,
        modalities: vec![Modality::Audio],
        end_reason: (0, 0, "CallEndReasonLocalUserInitiated"),
    };
    let (ring, end) = fixture!("other_tenant");
    let other_tenant = Case {
        name: "other_tenant",
        ring,
        end,
        kind: "8:orgid",
        display_name: Some("Federated Example"),
        summary: summary(
            "8:orgid",
            "different",
            "[Audio, Video]",
            false,
            false,
            ONE_TO_ONE_KEYS,
        ),
        multi_party: false,
        group_thread: None,
        modalities: vec![Modality::Audio, Modality::Video],
        end_reason: (410, 3808, "MediaError"),
    };
    let (ring, end) = fixture!("guest");
    let guest = Case {
        name: "guest",
        ring,
        end,
        kind: "8:teamsvisitor",
        display_name: Some("Guest Example"),
        summary: summary(
            "8:teamsvisitor",
            "same",
            "[Audio]",
            false,
            false,
            ONE_TO_ONE_KEYS,
        ),
        multi_party: false,
        group_thread: None,
        modalities: vec![Modality::Audio],
        // An end that names no code at all: the log prints it as zeros and an empty phrase.
        end_reason: (0, 0, ""),
    };
    let (ring, end) = fixture!("teams_free_8live");
    let teams_free = Case {
        name: "teams_free_8live",
        ring,
        end,
        kind: "8:live",
        // The ring carries an empty name and no tenant.
        display_name: None,
        summary: summary("8:live", "?", "[Audio]", false, false, ONE_TO_ONE_KEYS),
        multi_party: false,
        group_thread: None,
        modalities: vec![Modality::Audio],
        end_reason: (603, 10003, "CallEndReasonDeclined"),
    };
    let (ring, end) = fixture!("pstn_4");
    let pstn = Case {
        name: "pstn_4",
        ring,
        end,
        kind: "4",
        // A phone number has no profile and the ring names none.
        display_name: None,
        summary: summary("4", "?", "[Audio]", false, false, ONE_TO_ONE_KEYS),
        multi_party: false,
        group_thread: None,
        modalities: vec![Modality::Audio],
        end_reason: (1000, 0, "InternalDiagCode"),
    };
    let (ring, end) = fixture!("bot_28");
    let bot = Case {
        name: "bot_28",
        ring,
        end,
        kind: "28",
        display_name: Some("Support Bot Example"),
        summary: summary("28", "?", "[Audio]", false, false, ONE_TO_ONE_KEYS),
        multi_party: false,
        group_thread: None,
        modalities: vec![Modality::Audio],
        end_reason: (0, 4097, "EndForAllInitiatedByLocalUser"),
    };
    let (ring, end) = fixture!("group_thread");
    let group = Case {
        name: "group_thread",
        ring,
        end,
        kind: "8:orgid",
        display_name: Some("Caller Example"),
        summary: summary("8:orgid", "same", "[Audio]", true, true, GROUP_KEYS),
        multi_party: true,
        group_thread: Some(GROUP_THREAD),
        modalities: vec![Modality::Audio],
        // What holding an answered group call ends with (meetings audit #1).
        end_reason: (410, 301028, "OfferContentTypeNotConsistent"),
    };
    let (ring, end) = fixture!("multi_party_on_direct_thread");
    let flagged = Case {
        name: "multi_party_on_direct_thread",
        ring,
        end,
        kind: "8:orgid",
        display_name: Some("Caller Example"),
        // Flagged multi-party, but its chat is a 1:1 chat's: `groupChat=no` (live: the other
        // side adds a third person to a 1:1 call, one-to-one audit #6).
        summary: summary("8:orgid", "same", "[Audio]", true, false, GROUP_KEYS),
        multi_party: true,
        group_thread: None,
        modalities: vec![Modality::Audio],
        end_reason: (0, 5003, "Removing"),
    };
    vec![
        one_to_one,
        other_tenant,
        guest,
        teams_free,
        pstn,
        bot,
        group,
        flagged,
    ]
}

fn json(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn every_ring_names_its_caller_and_something_to_answer_with() {
    for c in cases() {
        let inv = parse_invitation(&json(c.ring)).unwrap_or_else(|e| panic!("{}: {e}", c.name));
        assert_eq!(mri_kind(&inv.from.mri), c.kind, "{}", c.name);
        assert!(inv.links.get("attach").is_some(), "{}", c.name);
        assert!(inv.links.get("reject").is_some(), "{}", c.name);
        // Every ring seen live names the media offer nowhere: it is fetched on answering.
        assert_eq!(inv.offer, None, "{}", c.name);
        assert_eq!(inv.modalities, c.modalities, "{}", c.name);
        assert!(own_participant_id(&inv).is_some(), "{}", c.name);
    }
}

/// The ring line in the log: what separates a work colleague, another company, a guest, a
/// Teams free account, a phone number and a bot without printing an id, a name or a link.
#[test]
fn the_ring_summary_tells_each_kind_of_caller_apart() {
    for c in cases() {
        let inv = parse_invitation(&json(c.ring)).unwrap();
        let line = ring_summary(&inv);
        assert_eq!(line, c.summary, "{}", c.name);
        for private in ["https://", "Example", "00000000-", "19:", "+1555"] {
            assert!(
                !line.contains(private),
                "{}: {private} in the log line: {line}",
                c.name
            );
        }
    }
}

#[test]
fn a_ring_is_multi_party_by_its_flag_or_by_a_group_chat_thread() {
    for c in cases() {
        let inv = parse_invitation(&json(c.ring)).unwrap();
        assert_eq!(is_multi_party(&inv), c.multi_party, "{}", c.name);
        assert_eq!(group_thread(&inv), c.group_thread, "{}", c.name);
    }
}

/// The flag alone makes a ring multi-party, but a 1:1 chat's thread is no group chat (so such a
/// ring has `multiParty=true groupChat=no`, and the audit asks for it to be answered in place).
#[test]
fn a_one_to_one_chat_thread_is_not_a_group_chat_even_when_flagged() {
    let case = cases().pop().unwrap();
    assert_eq!(case.name, "multi_party_on_direct_thread");
    let body = json(case.ring);
    let thread = body["groupChat"]["threadId"].as_str().unwrap();
    assert!(thread.ends_with("@unq.gbl.spaces"), "{thread}");
    let inv = parse_invitation(&body).unwrap();
    assert!(is_multi_party(&inv));
    assert_eq!(group_thread(&inv), None);
}

/// The name a ring shows is the ring's own `displayName`; when it has none (or an empty one) the
/// caller is looked up in the local store and, failing that, shown by its raw id
/// (`Engine::on_invitation`, `person_name`, crates/ironteams/src/backend/call_direct.rs). This
/// pins the input of that fallback: which kinds of ring arrive with no name today. The raw id on
/// screen is a known gap (edge audit #7); when a shared caller label lands, extend this test.
#[test]
fn a_ring_without_a_name_is_left_to_the_stores_fallback() {
    for c in cases() {
        let inv = parse_invitation(&json(c.ring)).unwrap();
        assert_eq!(
            inv.from.display_name.as_deref(),
            c.display_name,
            "{}",
            c.name
        );
        // A named caller is never shown by its id.
        if let Some(name) = &inv.from.display_name {
            assert_ne!(name, &inv.from.mri, "{}", c.name);
        }
    }
    let nameless: Vec<&str> = cases()
        .iter()
        .filter(|c| c.display_name.is_none())
        .map(|c| c.name)
        .collect();
    assert_eq!(nameless, ["teams_free_8live", "pstn_4"]);
}

/// What the end callback says per kind of call: the code, sub code and phrase the log and the
/// end-reason text start from.
#[test]
fn each_end_callback_parses_into_its_reason_and_log_line() {
    for c in cases() {
        let (path, event) = parse_call_event(END_URL, &json(c.end))
            .unwrap_or_else(|| panic!("{}: not a call event", c.name));
        assert_eq!((path.scope.as_str(), path.event.as_str()), ("call", "end"));
        let (code, sub_code, phrase) = c.end_reason;
        let reason = EndReason {
            code,
            sub_code,
            phrase: phrase.to_owned(),
        };
        assert_eq!(event, CallEvent::Ended(reason), "{}", c.name);
        assert_eq!(
            event.summary(),
            format!("end code={code} sub={sub_code} phrase={phrase}"),
            "{}",
            c.name
        );
    }
}
