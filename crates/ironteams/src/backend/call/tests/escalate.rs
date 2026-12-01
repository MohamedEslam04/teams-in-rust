//! A 1:1 call that becomes a group call (`escalate.rs`), on the model alone.
use super::*;

const ME: &str = "8:orgid:00000000-0000-0000-0000-000000000001";
const ADA: &str = "8:orgid:00000000-0000-0000-0000-000000000002";
const BO: &str = "8:orgid:00000000-0000-0000-0000-000000000003";
const DM: &str =
    "19:00000000-0000-0000-0000-000000000001_00000000-0000-0000-0000-000000000002@unq.gbl.spaces";
const GROUP: &str = "19:00000000000000000000000000000009@thread.v2";

fn direct(chat: &str, t0: Instant) -> CallModel {
    let mut m = CallModel::default();
    assert!(m.adopted(
        CallKind::Direct {
            peer_name: "Ada".into(),
            chat_id: chat.into(),
        },
        devices(),
        t0,
    ));
    m
}

fn person(mri: &str, me: bool, lobby: bool) -> Person {
    Person {
        mri: mri.into(),
        name: "x".into(),
        me,
        lobby,
        ..Default::default()
    }
}

#[test]
fn a_one_on_one_chat_id_is_told_from_a_group_chat_s() {
    assert!(is_one_on_one_chat(DM));
    assert!(!is_one_on_one_chat(GROUP));
    assert!(!is_one_on_one_chat("19:meeting_x@thread.v2"));
}

#[test]
fn a_one_on_one_call_needs_a_group_chat_of_everyone_in_it_and_the_added_person() {
    let t0 = Instant::now();
    let mut m = direct(DM, t0);
    // No roster yet: the 1:1 chat's other person.
    assert_eq!(
        m.group_chat_members(BO, ME),
        Some(vec![ADA.to_owned(), BO.to_owned()])
    );
    // The roster without us, the lobby, bots and a second device of the same person.
    m.apply(
        Event::Roster(vec![
            person(ME, true, false),
            person(ADA, false, false),
            person(ADA, false, false),
            person("28:bot-1", false, false),
            person("8:orgid:waiting", false, true),
        ]),
        t0,
    );
    assert_eq!(
        m.group_chat_members(BO, ME),
        Some(vec![ADA.to_owned(), BO.to_owned()])
    );
    // A plain 1:1 add names no thread.
    assert_eq!(m.group_thread(), None);
}

#[test]
fn nobody_known_to_be_in_the_call_or_a_meeting_needs_no_group_chat() {
    let t0 = Instant::now();
    // An unknown chat and an empty roster: nobody to put in the chat.
    assert_eq!(direct("", t0).group_chat_members(BO, ME), None);
    // A 1:1 chat that is not ours.
    assert_eq!(
        direct(DM, t0).group_chat_members(BO, "8:orgid:00000000-0000-0000-0000-000000000007"),
        None
    );
    // A meeting keeps its own path.
    let mut m = connected(t0);
    m.apply(Event::Roster(vec![person(ADA, false, false)]), t0);
    assert_eq!(m.group_chat_members(BO, ME), None);
    assert_eq!(m.group_thread(), None);
    // A call that ended.
    let mut m = direct(DM, t0);
    m.leave(t0);
    assert_eq!(m.group_chat_members(BO, ME), None);
}

#[test]
fn an_escalated_call_is_the_group_chat_s_and_adds_with_its_thread() {
    let t0 = Instant::now();
    let mut m = direct(DM, t0);
    assert!(
        !m.escalated("19:other@unq.gbl.spaces", GROUP, "Ada, Bo"),
        "another call"
    );
    assert!(m.escalated(DM, GROUP, "Ada, Bo"));
    let d = m.data(t0);
    assert_eq!((d.chat_id.as_str(), d.title.as_str()), (GROUP, "Ada, Bo"));
    assert_eq!(d.kind, "direct");
    assert_eq!(m.former_chat, DM);
    assert_eq!(m.group_thread().as_deref(), Some(GROUP));
    assert_eq!(m.group_chat_members(BO, ME), None, "it has its chat");

    let seq = m.find_started();
    m.found(
        seq,
        vec![Found {
            mri: BO.into(),
            name: "Bo".into(),
            subtitle: String::new(),
        }],
    );
    assert_eq!(
        m.invite(BO, t0),
        Some(Control::AddPerson {
            mri: BO.into(),
            name: "Bo".into(),
            thread: Some(GROUP.into()),
        })
    );
    m.leave(t0);
    assert!(
        !m.escalated(GROUP, "19:x@thread.v2", "x"),
        "the call is over"
    );
}

#[test]
fn a_call_rung_from_a_group_chat_adds_with_that_chat_s_thread() {
    let t0 = Instant::now();
    let m = direct(GROUP, t0);
    assert_eq!(m.group_thread().as_deref(), Some(GROUP));
    assert_eq!(m.group_chat_members(BO, ME), None);
}
