//! What the engine starts for each kind of account. A personal (Teams free) account starts only
//! what IronTeams speaks for Teams free today: the chats (the live loop polls the chat service for
//! it, `teams_proto::trouter::poll`), the Activity feed (`48:notifications`, also on the chat
//! service), the read-only calendar (the Teams middle tier, `calendar::Calendar::view_personal`),
//! the cache upkeep, the local reminders and people presence
//! (its Teams free host is UNVERIFIED; a refusal is only logged). Every other subsystem talks to
//! work-only services: for a personal account its requests would fail at once
//! (`teams_proto::Error::NotForPersonal`), so they are not started at all
//! (docs/accounts/personal.md).
//!
//! It also holds the one chat-list difference: a Teams free chat has no member list from the work
//! chat aggregator, so its title falls back to the name on its last message.

/// A background part of the engine that `Engine::start_online` starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Subsystem {
    People,
    Apps,
    Manage,
    Calls,
    NotifyPrefs,
    CacheUpkeep,
    MyPhoto,
    MyPresence,
    PeoplePresence,
    Reminders,
    MuteExpiry,
    OngoingCalls,
    Live,
    Calendar,
    Activity,
}

/// Whether `s` starts for a personal (`personal`) or a work account. A work account starts
/// everything, as before.
pub(super) fn starts(personal: bool, s: Subsystem) -> bool {
    use Subsystem::*;
    !personal
        || matches!(
            s,
            CacheUpkeep | PeoplePresence | Reminders | Live | Calendar | Activity
        )
}

/// The names a personal account's chat is titled with: the members' names when they are known,
/// else the sender of the last message when it is someone else (Teams free 1:1 chats are
/// `19:…@thread.v2` threads, so the member list cannot be read from the id, and the work chat
/// aggregator that lists members is not available).
pub(super) fn personal_title_names(
    others: Vec<String>,
    last: Option<&teams_proto::model::Message>,
    me: &str,
) -> Vec<String> {
    if !others.is_empty() {
        return others;
    }
    last.filter(|m| m.sender_mri != me && !m.sender_name.trim().is_empty())
        .map(|m| vec![m.sender_name.clone()])
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::Subsystem::*;
    use super::*;

    fn msg(from: &str, name: &str) -> teams_proto::model::Message {
        teams_proto::model::Message {
            id: "1".into(),
            conversation_id: "19:chat@thread.v2".into(),
            parent_id: None,
            sender_mri: from.into(),
            sender_name: name.into(),
            compose_ms: 1,
            edited_ms: None,
            deleted: false,
            message_type: "RichText/Html".into(),
            content: String::new(),
            client_message_id: None,
            reactions: vec![],
            files: vec![],
            subject: None,
            mentions: vec![],
            card: None,
            importance: Default::default(),
            announcement: None,
            language_stamp: None,
            acknowledged_by: Vec::new(),
            links: vec![],
        }
    }

    #[test]
    fn a_personal_chat_without_member_names_is_titled_by_its_last_sender() {
        let me = "8:live:.cid.0123456789abcdef";
        let other = msg("8:live:.cid.fedcba9876543210", "Sam Example");
        assert_eq!(
            personal_title_names(vec![], Some(&other), me),
            vec!["Sam Example"]
        );
        // Known member names win.
        assert_eq!(
            personal_title_names(vec!["Alex".into()], Some(&other), me),
            vec!["Alex"]
        );
        // My own last message, a nameless one or none: no name (the chat keeps its default title).
        assert!(personal_title_names(vec![], Some(&msg(me, "Me")), me).is_empty());
        assert!(personal_title_names(vec![], Some(&msg("8:live:x", " ")), me).is_empty());
        assert!(personal_title_names(vec![], None, me).is_empty());
    }

    const ALL: [Subsystem; 15] = [
        People,
        Apps,
        Manage,
        Calls,
        NotifyPrefs,
        CacheUpkeep,
        MyPhoto,
        MyPresence,
        PeoplePresence,
        Reminders,
        MuteExpiry,
        OngoingCalls,
        Live,
        Calendar,
        Activity,
    ];

    #[test]
    fn a_work_account_starts_everything() {
        assert!(ALL.iter().all(|s| starts(false, *s)));
    }

    #[test]
    fn a_personal_account_starts_the_chat_parts_the_calendar_and_the_activity_feed() {
        let on: Vec<Subsystem> = ALL.into_iter().filter(|s| starts(true, *s)).collect();
        assert_eq!(
            on,
            vec![
                CacheUpkeep,
                PeoplePresence,
                Reminders,
                Live,
                Calendar,
                Activity
            ]
        );
    }
}
