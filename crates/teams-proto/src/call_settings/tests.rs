//! The fixture is built from the field list in the Teams web client's code (`VoiceAdminSettings`
//! and its parts), not captured from an account: UNVERIFIED against a live answer.

use super::*;

const MT: &str = "https://teams.microsoft.com/api/mt/emea";
const ME: &str = "8:orgid:00000000-0000-0000-0000-0000000000me";

fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../tests/fixtures/call_settings/aggregate.json"
    ))
    .unwrap()
}

fn settings() -> VoiceSettings {
    parse(&fixture()).unwrap()
}

/// `s` with its redirection replaced by `raw` (a `callRedirectionSettings` object).
fn with_redirection(raw: Value) -> VoiceSettings {
    let mut v = fixture();
    v["voiceAdminSettings"]["value"]["callRedirectionSettings"] = raw;
    parse(&v).unwrap()
}

fn body(change: Change) -> Value {
    body_of(&settings(), change)
}

fn body_of(s: &VoiceSettings, change: Change) -> Value {
    let r = plan(MT, ME, s, &change).unwrap();
    assert_eq!(r.method, Method::POST);
    assert_eq!(
        r.url,
        format!("{MT}/beta/usersettings/{ME}/callredirectionsettings")
    );
    r.body.unwrap()
}

fn refused(s: &VoiceSettings, change: Change) -> String {
    plan(MT, ME, s, &change).unwrap_err()
}

#[test]
fn the_read_asks_the_aggregate_settings_for_the_voice_settings() {
    let r = read_request(MT);
    assert_eq!(r.method, Method::POST);
    assert_eq!(r.url, format!("{MT}/beta/users/useraggregatesettings"));
    assert_eq!(r.body, Some(json!({"voiceAdminSettings": true})));
}

#[test]
fn the_fixture_reads_as_also_ring_a_person_voicemail_after_30s_and_an_ordered_group() {
    let s = settings();
    let r = &s.redirection;
    assert_eq!(r.incoming(), Incoming::Ring);
    assert_eq!(
        r.also_ring(),
        Target::Person("8:orgid:11111111-2222-3333-4444-555555abcdef".into())
    );
    assert_eq!(r.forward_delay, 5);
    assert_eq!(r.unanswered_target(), Target::Voicemail);
    assert_eq!(r.ring_for, 30);
    assert!(r.unanswered_applies());
    assert!(r.group_in_order);
    assert_eq!(r.group.len(), 2);
    assert_eq!(s.ev_enabled, Some(true));
    let vm = s.voicemail.as_ref().unwrap();
    assert_eq!(vm.answer_rule, "RegularVoicemail");
    assert_eq!(vm.language, "en-US");
    assert_eq!(vm.greeting, "");
    assert_eq!(vm.oof_greeting, "I am away this week.");
    assert!(vm.oof_with_auto_replies && !vm.oof_always && !vm.has_transfer_target);
    assert_eq!(s.delegates.len(), 1);
    let d = &s.delegates[0];
    assert!(d.make_calls && d.receive_calls && !d.manage_settings && d.active);
    assert!(s.delegators.is_empty());
    // People to name: the also-ring person, the group's person (not the number), the delegate.
    assert_eq!(s.people().len(), 3);
}

#[test]
fn a_voicesettings_answer_and_empty_rules_read_as_teams_defaults() {
    let s = parse(&json!({"callRedirectionSettings": {}, "isEvEnabled": false})).unwrap();
    assert_eq!(s.redirection.incoming(), Incoming::Ring);
    assert_eq!(s.redirection.also_ring(), Target::Nobody);
    assert_eq!(s.redirection.unanswered_target(), Target::Voicemail);
    assert_eq!(s.redirection.ring_for, DEFAULT_RING_FOR);
    assert_eq!(s.voicemail, None);
    assert_eq!(s.ev_enabled, Some(false));
}

#[test]
fn an_answer_without_voice_settings_is_an_error() {
    assert!(parse(&json!({})).is_err());
    let e = parse(&json!({"voiceAdminSettings": {"resultCode": "Error"}})).unwrap_err();
    assert!(e.to_string().contains("Error"), "{e}");
}

#[test]
fn an_enabled_rule_without_a_type_forwards() {
    let s = with_redirection(
        json!({"callForwardingSettings": {"isEnabled": true, "targetType": "Voicemail"}}),
    );
    assert_eq!(
        s.redirection.incoming(),
        Incoming::Forward(Target::Voicemail)
    );
    assert!(!s.redirection.unanswered_applies());
}

#[test]
fn forwarding_to_voicemail_turns_the_unanswered_rule_off_and_keeps_unknown_fields() {
    let b = body(Change::ForwardTo(Target::Voicemail));
    let f = &b["callForwardingSettings"];
    assert_eq!(f["isEnabled"], true);
    assert_eq!(f["forwardingType"], "Immediate");
    assert_eq!(f["targetType"], "Voicemail");
    assert_eq!(f["target"], Value::Null);
    assert_eq!(f["delaySeconds"], 0);
    assert_eq!(b["unansweredCallSettings"]["isEnabled"], false);
    assert_eq!(b["futureField"], json!({"kept": true}));
    assert_eq!(b["callGroupDetails"]["targets"][1], "+15551234567");
    // The client's type names are not sent back.
    assert!(!b.to_string().contains("__typename"), "{b}");
}

#[test]
fn forwarding_to_a_number_sends_it_without_separators() {
    let b = body(Change::ForwardTo(Target::Person(
        "+1 (555) 765-4321".into(),
    )));
    let f = &b["callForwardingSettings"];
    assert_eq!(f["targetType"], "SingleTarget");
    assert_eq!(f["target"], "+15557654321");
}

#[test]
fn ring_me_stops_forwarding_and_brings_the_unanswered_rule_back() {
    let s = parse(&{
        let mut v = fixture();
        v["voiceAdminSettings"]["value"]["callRedirectionSettings"] =
            body(Change::ForwardTo(Target::Voicemail));
        v
    })
    .unwrap();
    let b = body_of(&s, Change::Ring);
    let f = &b["callForwardingSettings"];
    assert_eq!(f["isEnabled"], false);
    assert_eq!(f["forwardingType"], "Simultaneous");
    assert!(f.get("targetType").is_none(), "DoNothing is left out: {f}");
    assert_eq!(b["unansweredCallSettings"]["isEnabled"], true);
    assert_eq!(b["unansweredCallSettings"]["targetType"], "Voicemail");
}

#[test]
fn also_ring_keeps_its_delay_and_never_rings_voicemail() {
    let b = body(Change::AlsoRing(Target::CallGroup));
    let f = &b["callForwardingSettings"];
    assert_eq!(f["forwardingType"], "Simultaneous");
    assert_eq!(f["targetType"], "Group");
    assert_eq!(f["delaySeconds"], 5);
    assert_eq!(
        refused(&settings(), Change::AlsoRing(Target::Voicemail)),
        "Voicemail can't ring at the same time as you."
    );
    let b = body(Change::AlsoRingDelay(15));
    assert_eq!(b["callForwardingSettings"]["delaySeconds"], 15);
    // Also ring no one is "ring me".
    let b = body(Change::AlsoRing(Target::Nobody));
    assert_eq!(b["callForwardingSettings"]["isEnabled"], false);
}

#[test]
fn the_unanswered_rule_takes_a_target_and_a_ring_time() {
    let b = body(Change::Unanswered(Target::Person(
        "8:orgid:aaaaaaaa-0000-0000-0000-000000000001".into(),
    )));
    let u = &b["unansweredCallSettings"];
    assert_eq!(u["isEnabled"], true);
    assert_eq!(u["targetType"], "SingleTarget");
    assert_eq!(u["delaySeconds"], 30);
    let b = body(Change::Unanswered(Target::Nobody));
    assert_eq!(b["unansweredCallSettings"]["isEnabled"], false);
    assert!(b["unansweredCallSettings"].get("targetType").is_none());
    let b = body(Change::RingFor(50));
    assert_eq!(b["unansweredCallSettings"]["delaySeconds"], 50);
    assert!(refused(&settings(), Change::RingFor(0)).contains("ring a while"));
}

#[test]
fn no_unanswered_rule_while_calls_are_forwarded() {
    let s = with_redirection(json!({
        "callForwardingSettings": {"isEnabled": true, "forwardingType": "Immediate", "targetType": "Voicemail", "delaySeconds": 0},
        "unansweredCallSettings": {"isEnabled": false, "targetType": "Voicemail", "delaySeconds": 20},
    }));
    assert!(refused(&s, Change::Unanswered(Target::Voicemail)).contains("forwarded"));
}

#[test]
fn forwarding_to_delegates_sets_the_unanswered_rule_fully_on_or_off() {
    // On with a target: safe forward on.
    let b = body(Change::ForwardTo(Target::Delegates));
    let u = &b["unansweredCallSettings"];
    assert_eq!(b["callForwardingSettings"]["targetType"], "MyDelegates");
    assert_eq!(u["isEnabled"], true);
    assert_eq!(u["safeForward"], true);
    // Off: no type, safe forward off.
    let s = with_redirection(json!({
        "unansweredCallSettings": {"isEnabled": false, "delaySeconds": 20, "safeForward": false},
    }));
    let b = body_of(&s, Change::ForwardTo(Target::Delegates));
    let u = &b["unansweredCallSettings"];
    assert_eq!(u["isEnabled"], false);
    assert_eq!(u["safeForward"], false);
    assert!(u.get("targetType").is_none());
}

#[test]
fn a_person_must_be_known_before_a_write() {
    let e = refused(
        &settings(),
        Change::ForwardTo(Target::Person("Ada Lovelace".into())),
    );
    assert!(e.contains("not looked up"), "{e}");
    assert!(refused(&settings(), Change::ForwardTo(Target::Person(" ".into()))).contains("Type"));
}

#[test]
fn the_call_group_adds_removes_and_falls_back_to_everyone_at_once() {
    let b = body(Change::GroupAdd("8:orgid:new".into()));
    let g = &b["callGroupDetails"];
    assert_eq!(g["targets"].as_array().unwrap().len(), 3);
    assert_eq!(g["callOrder"], "inOrder");
    assert!(refused(&settings(), Change::GroupAdd("+1 555 123 4567".into())).contains("already"));
    // Two people ring in order; one alone rings "at once".
    let b = body(Change::GroupRemove("+15551234567".into()));
    assert_eq!(
        b["callGroupDetails"]["targets"],
        json!(["8:orgid:aaaaaaaa-0000-0000-0000-000000000001"])
    );
    assert_eq!(b["callGroupDetails"]["callOrder"], "simultaneous");
    let b = body(Change::GroupInOrder(false));
    assert_eq!(b["callGroupDetails"]["callOrder"], "simultaneous");
    let one = with_redirection(
        json!({"callGroupDetails": {"callOrder": "simultaneous", "targets": ["+15550000001"]}}),
    );
    assert!(refused(&one, Change::GroupInOrder(true)).contains("2 to 5"));
    let many: Vec<String> = (0..25).map(|i| format!("+1555000{i:04}")).collect();
    let full = with_redirection(json!({"callGroupDetails": {"targets": many}}));
    assert!(refused(&full, Change::GroupAdd("+15559999999".into())).contains("25"));
}

#[test]
fn voicemail_writes_only_the_vm_fields_with_the_change() {
    let r = plan(
        MT,
        ME,
        &settings(),
        &Change::GreetingLanguage("ar-eg".into()),
    )
    .unwrap();
    assert_eq!(r.method, Method::POST);
    assert_eq!(
        r.url,
        format!("{MT}/beta/usersettings/{ME}/voicemailsettings")
    );
    let b = r.body.unwrap();
    assert_eq!(b["vmAudioLang"], "ar-EG");
    assert_eq!(b["vmCallAnswerRule"], "RegularVoicemail");
    assert!(b.get("blockOutgoingCallerId").is_none(), "{b}");
    let vm = |c| plan(MT, ME, &settings(), &c).unwrap().body.unwrap();
    assert_eq!(
        vm(Change::Greeting("  Hi, leave a message. ".into()))["vmDefaultGreetingPromptOverwrite"],
        "Hi, leave a message."
    );
    assert_eq!(
        vm(Change::Greeting(String::new()))["vmDefaultGreetingPromptOverwrite"],
        ""
    );
    assert_eq!(vm(Change::OofAlways(true))["vmUseOof"], true);
    assert_eq!(
        vm(Change::OofWithAutoReplies(false))["vmUseAutoRepliesForOof"],
        false
    );
    assert_eq!(
        vm(Change::OofGreeting("Back Monday".into()))["vmDefaultOofGreetingPromptOverwrite"],
        "Back Monday"
    );
    let b = vm(Change::AnswerRule("declinecall".into()));
    assert_eq!(b["vmCallAnswerRule"], "DeclineCall");
    assert_eq!(b["vmEnabled"], true);
}

#[test]
fn voicemail_refuses_what_teams_would_refuse() {
    let s = settings();
    assert!(refused(&s, Change::AnswerRule("PromptOnlyWithTransfer".into())).contains("transfer"));
    assert!(refused(&s, Change::AnswerRule("Shout".into())).contains("not a voicemail answer"));
    assert!(refused(&s, Change::GreetingLanguage("english".into())).contains("language code"));
    let none = parse(&json!({"callRedirectionSettings": {}})).unwrap();
    assert!(refused(&none, Change::Greeting("x".into())).contains("did not send"));
}

#[test]
fn delegates_are_added_changed_and_removed() {
    let s = settings();
    let d = "8:orgid:dddddddd-0000-0000-0000-00000000d001";
    let add = plan(MT, ME, &s, &Change::DelegateAdd("8:orgid:new-one".into())).unwrap();
    assert_eq!(add.method, Method::POST);
    assert_eq!(add.url, format!("{MT}/beta/usersettings/{ME}/delegate"));
    assert_eq!(
        add.body.unwrap(),
        json!({"userMri": "8:orgid:new-one", "isActive": true,
               "allowedActions": {"makeCalls": true, "receiveCalls": true, "manageSettings": false}})
    );
    assert!(refused(&s, Change::DelegateAdd(d.into())).contains("already"));
    assert!(refused(&s, Change::DelegateAdd(ME.into())).contains("own delegate"));
    assert!(refused(&s, Change::DelegateAdd("+15551234567".into())).contains("not a phone number"));

    let edit = plan(
        MT,
        ME,
        &s,
        &Change::DelegateAllows(d.into(), Permission::ManageSettings, true),
    )
    .unwrap();
    assert_eq!(edit.method, Method::PATCH);
    assert_eq!(
        edit.url,
        format!("{MT}/beta/usersettings/{ME}/delegate/{d}")
    );
    let b = edit.body.unwrap();
    assert_eq!(b["isActive"], true);
    assert_eq!(b["allowedActions"]["manageSettings"], true);
    assert_eq!(b["allowedActions"]["makeCalls"], true);
    // Permissions this module does not show are kept.
    assert_eq!(b["allowedActions"]["pickUpHeldCalls"], true);

    let del = plan(MT, ME, &s, &Change::DelegateRemove(d.into())).unwrap();
    assert_eq!(del.method, Method::DELETE);
    assert_eq!(del.url, format!("{MT}/beta/usersettings/{ME}/delegate/{d}"));
    assert_eq!(del.body, None);
    assert!(
        refused(&s, Change::DelegateRemove("8:orgid:nobody".into())).contains("not your delegate")
    );
}

#[test]
fn typed_text_is_an_mri_a_number_or_a_name() {
    assert_eq!(who(" 8:orgid:abc "), Who::Mri("8:orgid:abc".into()));
    assert_eq!(who("+20 100 123 4567"), Who::Number("+201001234567".into()));
    assert_eq!(who("tel:+15551234567"), Who::Number("+15551234567".into()));
    assert_eq!(who("ada@contoso.com"), Who::Query("ada@contoso.com".into()));
    assert_eq!(who("12"), Who::Query("12".into()));
    assert_eq!(who("日本"), Who::Query("日本".into()));
    assert_eq!(who(""), Who::Empty);
}

#[test]
fn the_log_never_has_a_whole_number_or_a_name() {
    assert_eq!(mask("+201001234567"), "+**********67");
    assert_eq!(
        mask("8:orgid:11111111-2222-3333-4444-555555abcdef"),
        "..abcdef"
    );
    assert_eq!(mask("ada@contoso.com"), "<person>");
    assert_eq!(
        mask_digits("refused +201001234567 for 12 s"),
        "refused +**********67 for 12 s"
    );
    let c = Change::ForwardTo(Target::Person("+15557654321".into()));
    assert_eq!(c.name(), "forward-to");
    assert_eq!(c.log_value(), "person +*********21");
    assert_eq!(
        Change::Greeting("secret words".into()).log_value(),
        "12 chars"
    );
}

#[test]
fn a_typed_name_is_a_query_until_it_is_looked_up() {
    let c = Change::GroupAdd("Ada".into());
    assert_eq!(c.person_query(), Some("Ada"));
    let c = c.with_person("8:orgid:ada");
    assert_eq!(c, Change::GroupAdd("8:orgid:ada".into()));
    assert_eq!(c.person_query(), None);
    assert_eq!(
        Change::ForwardTo(Target::Person("+15551234567".into())).person_query(),
        None
    );
    assert_eq!(
        Target::from_slug("person", " Ada "),
        Some(Target::Person("Ada".into()))
    );
    assert_eq!(Target::from_slug("nope", ""), None);
}

#[test]
fn language_codes_are_written_the_web_clients_way() {
    assert_eq!(language_code("en-us").as_deref(), Some("en-US"));
    assert_eq!(language_code("fil-PH").as_deref(), Some("fil-PH"));
    assert_eq!(language_code("en"), None);
    assert_eq!(language_code("en-USA"), None);
}
