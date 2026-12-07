use super::*;

const ME: &str = "8:orgid:00000000-0000-0000-0000-00000000000a";
const A: &str = "8:orgid:00000000-0000-0000-0000-00000000000b";
const B: &str = "8:orgid:00000000-0000-0000-0000-00000000000c";
const C: &str = "8:orgid:00000000-0000-0000-0000-00000000000d";

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

/// The other message boxes name themselves and the conversation they send to; the open chat's
/// composer sends the bare query and id, as before.
#[test]
fn scoped_mention_arguments_name_their_box_and_conversation() {
    assert_eq!(
        scoped_query("thread\t19:c@thread.tacv2\tsa"),
        Some(("thread", "19:c@thread.tacv2", "sa"))
    );
    assert_eq!(
        scoped_query("activity\t\tsa ha"),
        Some(("activity", "", "sa ha"))
    );
    assert_eq!(scoped_query("sa"), None);
    assert_eq!(scoped_query("\tconv\tsa"), None);
    assert_eq!(scoped_query("thread\tconv"), None);
    assert_eq!(scoped_pick(&format!("thread\t{A}")), Some(("thread", A)));
    assert_eq!(scoped_pick(A), None);
    assert_eq!(scoped_pick(&format!("\t{A}")), None);
}

#[test]
fn commands_parse_by_name() {
    assert_eq!(
        PeopleCmd::parse("mention-query", "sa"),
        Some(PeopleCmd::MentionQuery("sa".into()))
    );
    assert_eq!(
        PeopleCmd::parse("mention-drop", "toast"),
        Some(PeopleCmd::MentionDrop("toast".into()))
    );
    assert_eq!(
        PeopleCmd::parse("add-history", "none"),
        Some(PeopleCmd::AddHistory(HistoryShare::None))
    );
    assert_eq!(
        PeopleCmd::parse("add-history", "all"),
        Some(PeopleCmd::AddHistory(HistoryShare::All))
    );
    assert_eq!(
        PeopleCmd::parse("add-history", "days:14"),
        Some(PeopleCmd::AddHistory(HistoryShare::Days(14)))
    );
    assert_eq!(
        PeopleCmd::parse("remove", "8:orgid:a"),
        Some(PeopleCmd::Remove("8:orgid:a".into()))
    );
    assert_eq!(
        PeopleCmd::parse("group-photo", ""),
        Some(PeopleCmd::GroupPhoto)
    );
    assert_eq!(
        PeopleCmd::parse("group-photo-remove", ""),
        Some(PeopleCmd::GroupPhotoRemove)
    );
    assert_eq!(
        PeopleCmd::parse("receipts", "off"),
        Some(PeopleCmd::Receipts(false))
    );
    assert_eq!(
        PeopleCmd::parse("jump-first", ""),
        Some(PeopleCmd::JumpFirst)
    );
    assert_eq!(
        PeopleCmd::parse("jump-date", "days:7"),
        Some(PeopleCmd::JumpDate("days:7".into()))
    );
    assert_eq!(
        PeopleCmd::parse("quote-jump", "1700000000000"),
        Some(PeopleCmd::QuoteJump("1700000000000".into()))
    );
    assert_eq!(PeopleCmd::parse("nav-stop", ""), Some(PeopleCmd::NavStop));
    assert_eq!(PeopleCmd::parse("nav-retry", ""), Some(PeopleCmd::NavRetry));
    assert_eq!(PeopleCmd::parse("nope", ""), None);
}

#[test]
fn one_person_is_a_direct_chat_with_the_deterministic_id() {
    let want = one_on_one_id(oid_of_mri(ME).unwrap(), oid_of_mri(A).unwrap());
    assert_eq!(plan(ME, &s(&[A]), &[]), Plan::Direct(want.clone()));
    // Adding ourselves changes nothing.
    assert_eq!(plan(ME, &s(&[ME, A]), &[]), Plan::Direct(want));
}

#[test]
fn only_ourselves_is_the_notes_chat() {
    assert_eq!(plan(ME, &s(&[ME]), &[]), Plan::Notes);
    assert_eq!(plan(ME, &[], &[]), Plan::Notes);
}

#[test]
fn several_people_open_the_group_with_exactly_that_roster_or_create_one() {
    let groups = vec![
        ("19:ab@thread.v2".to_string(), s(&[ME, A, B])),
        ("19:abc@thread.v2".to_string(), s(&[ME, A, B, C])),
    ];
    // Order and our own entry do not matter.
    assert_eq!(
        plan(ME, &s(&[B, A]), &groups),
        Plan::Existing("19:ab@thread.v2".into())
    );
    assert_eq!(
        plan(ME, &s(&[ME, C, B, A]), &groups),
        Plan::Existing("19:abc@thread.v2".into())
    );
    // A subset or a different set is a new group.
    assert_eq!(
        plan(ME, &s(&[A, C]), &groups),
        Plan::CreateGroup(s(&[A, C]))
    );
    assert_eq!(
        plan(ME, &s(&[A, B, C, "8:orgid:x"]), &groups),
        Plan::CreateGroup(s(&[A, B, C, "8:orgid:x"]))
    );
}

#[test]
fn a_guest_has_no_direct_chat_id() {
    assert_eq!(plan(ME, &s(&["8:live:guest"]), &[]), Plan::Unsupported);
}

#[test]
fn query_words_must_start_words_of_the_name() {
    assert!(matches_query("Sara Hassan", "sa"));
    assert!(matches_query("Sara Hassan", "ha sa"));
    assert!(matches_query("Sara Hassan", ""));
    assert!(!matches_query("Sara Hassan", "ra"));
    assert!(matches_query("سارة حسن", "حس"));
}

#[test]
fn an_edited_message_gets_its_at_signs_back() {
    let m = |name: &str, mri: &str| Mention {
        item_id: 0,
        mri: mri.into(),
        display_name: name.into(),
        kind: MentionKind::Person,
    };
    let (text, entries) = with_at_signs(
        "Sara Hassan please ask Omar",
        &[m("Sara Hassan", "8:orgid:a"), m("Omar", "8:orgid:b")],
    );
    assert_eq!(text, "@Sara Hassan please ask @Omar");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].mri, "8:orgid:b");
    // A name that is gone from the text is skipped.
    let (text, entries) = with_at_signs("hello", &[m("Sara", "8:orgid:a")]);
    assert_eq!(text, "hello");
    assert!(entries.is_empty());
}

#[test]
fn pins_are_newest_first() {
    let pin = |id: &str, at: &str| teams_proto::actions::PinnedMessage {
        message_id: id.into(),
        folder_id: String::new(),
        pinned_at: at.into(),
    };
    let mut v = vec![
        pin("1", "2026-11-01T10:00:00Z"),
        pin("3", "2026-11-03T10:00:00Z"),
        pin("2", "2026-11-02T10:00:00Z"),
    ];
    sort_pins(&mut v);
    let ids: Vec<&str> = v.iter().map(|p| p.message_id.as_str()).collect();
    assert_eq!(ids, ["3", "2", "1"]);
}

fn horizon(mri: &str, id: &str) -> Horizon {
    Horizon {
        mri: mri.into(),
        last_read_id: id.into(),
        read_ms: 0,
    }
}

#[test]
fn receipt_is_sent_until_someone_reads_it_then_seen_with_names() {
    let name = |m: &str| if m == A { "Sara".into() } else { "Omar".into() };
    let none = receipt(&[], ME, "100", 100, false, name);
    assert_eq!(none, ("sent".into(), String::new(), vec![]));
    let older = receipt(&[horizon(A, "90")], ME, "100", 100, false, name);
    assert_eq!(older.0, "sent", "read up to an older message only");
    let seen = receipt(&[horizon(A, "100")], ME, "100", 100, false, name);
    assert_eq!(
        seen,
        ("seen".into(), "Sara".into(), vec!["Sara".to_string()])
    );
    let two = receipt(
        &[horizon(A, "120"), horizon(B, "100"), horizon(ME, "999")],
        ME,
        "100",
        100,
        false,
        name,
    );
    assert_eq!(two.1, "Sara, Omar", "our own horizon is not a reader");
    // 1:1 says just "Seen".
    let one = receipt(&[horizon(A, "100")], ME, "100", 100, true, name);
    assert_eq!(one, ("seen".into(), String::new(), vec![]));
}

#[test]
fn many_readers_are_cut_to_three_names() {
    let hs: Vec<Horizon> = (0..5).map(|i| horizon(&format!("m{i}"), "100")).collect();
    let r = receipt(&hs, ME, "100", 100, false, |m| m.to_uppercase());
    assert_eq!(r.1, "M0, M1, M2 +2");
    assert_eq!(
        r.2,
        ["M0", "M1", "M2", "M3", "M4"],
        "the popup lists every reader, not just the three in the line"
    );
}

#[test]
fn only_the_newest_read_message_of_mine_is_seen_and_the_later_ones_are_sent() {
    let mine = [("100", 100), ("200", 200), ("300", 300)];
    // The other person has read up to the second one.
    let states = delivery_states(&[horizon(A, "200")], ME, &mine);
    assert_eq!(states, ["", "seen", "sent"]);
    // Read past the last one: only the last is seen.
    assert_eq!(
        delivery_states(&[horizon(A, "999")], ME, &mine),
        ["", "", "seen"]
    );
    // Read nothing of mine (or only an older message): all are sent.
    assert_eq!(
        delivery_states(&[horizon(A, "50")], ME, &mine),
        ["sent", "sent", "sent"]
    );
    assert_eq!(delivery_states(&[], ME, &mine), ["sent", "sent", "sent"]);
    // My own horizon does not count as the other person reading.
    assert_eq!(
        delivery_states(&[horizon(ME, "999")], ME, &mine),
        ["sent", "sent", "sent"]
    );
    assert!(delivery_states(&[horizon(A, "200")], ME, &[]).is_empty());
}

/// Seen live on a Teams free chat: `consumptionhorizons` answers 403 for one thread. It is not
/// asked again, and a transient fault still is.
#[test]
fn a_refused_read_of_the_horizons_is_not_asked_again_but_a_fault_is() {
    use teams_proto::Error;
    for status in [403, 404, 501] {
        assert!(horizons_refused(&Error::status("horizons", status, "")));
    }
    assert!(horizons_refused(&Error::NotMember {
        context: "horizons"
    }));
    assert!(horizons_refused(&Error::NotForPersonal));
    for status in [408, 429, 500, 502, 503] {
        assert!(!horizons_refused(&Error::status("horizons", status, "")));
    }
    assert!(!horizons_refused(&Error::NotReady));
}

#[test]
fn a_mention_search_answer_is_used_again_while_fresh_and_its_start_shows_for_a_longer_query() {
    use super::mention_flow::{answered_start, cached_answer, keep_answer};
    use std::time::{Duration, Instant};
    let t0 = Instant::now();
    let sara = vec![(A.to_string(), "Sara Hassan".to_string())];
    let mut cache = Default::default();
    keep_answer(&mut cache, "Sa", sara.clone(), t0);
    // Any case; not an answer for a longer query, but its start is.
    assert_eq!(cached_answer(&cache, "sA", t0), Some(sara.clone()));
    assert_eq!(cached_answer(&cache, "sar", t0), None);
    assert_eq!(answered_start(&cache, "sar", t0), Some(sara.clone()));
    assert_eq!(
        answered_start(&cache, "sa", t0),
        None,
        "the query itself is not its start"
    );
    // The longest start wins.
    keep_answer(&mut cache, "sar", Vec::new(), t0);
    assert_eq!(answered_start(&cache, "sara", t0), Some(Vec::new()));
    // Arabic letters are whole characters.
    keep_answer(&mut cache, "س", sara.clone(), t0);
    assert_eq!(answered_start(&cache, "سا", t0), Some(sara.clone()));
    // Stale after the time to live.
    let later = t0 + MENTION_SEARCH_TTL + Duration::from_secs(1);
    assert_eq!(cached_answer(&cache, "sa", later), None);
    assert_eq!(answered_start(&cache, "sar", later), None);
}

#[test]
fn the_mention_search_cache_drops_its_oldest_answers() {
    use super::mention_flow::{SearchCache, cached_answer, keep_answer};
    use std::time::{Duration, Instant};
    let t0 = Instant::now();
    let mut cache = SearchCache::default();
    for i in 0..=MENTION_SEARCH_KEEP {
        keep_answer(
            &mut cache,
            &format!("q{i}"),
            Vec::new(),
            t0 + Duration::from_millis(i as u64),
        );
    }
    assert_eq!(cache.len(), MENTION_SEARCH_KEEP);
    assert_eq!(cached_answer(&cache, "q0", t0), None, "the oldest went");
    assert!(cached_answer(&cache, &format!("q{MENTION_SEARCH_KEEP}"), t0).is_some());
}

#[test]
fn the_apps_that_answer_a_mention_are_the_place_s_bots_in_its_scope() {
    use super::mention_flow::mentionable_bots;
    let apps = app_store::bots::parse_place_apps(&json!({"value": {"definitions": [
        {"id": "linear", "name": "Linear", "bots": [
            {"id": "linear-bot", "scopes": ["Team", "GroupChat", "Personal"]},
        ]},
        {"id": "alerts", "name": "Alerts", "bots": [
            {"id": "alerts-bot", "scopes": ["team"], "isNotificationOnly": true},
        ]},
        {"id": "standup", "name": "Standup", "bots": [{"id": "28:standup-bot", "scopes": ["groupchat"]}]},
        {"id": "gifs", "name": "GIF Search", "inputExtensions": [
            {"botId": "gif-bot", "scopes": ["team"], "commands": []},
        ]},
    ]}}));
    assert_eq!(
        mentionable_bots(&apps, "team"),
        [("28:linear-bot".to_string(), "Linear".to_string())],
        "notify-only bots and message extensions do not answer a mention"
    );
    assert_eq!(
        mentionable_bots(&apps, "groupchat"),
        [
            ("28:linear-bot".to_string(), "Linear".to_string()),
            ("28:standup-bot".to_string(), "Standup".to_string()),
        ]
    );
}
