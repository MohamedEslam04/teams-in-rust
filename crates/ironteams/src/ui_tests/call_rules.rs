//! Settings › Calls with the call settings read from Teams (`teams_proto::call_settings`):
//! forwarding, also ring, the unanswered rule, the call group, delegates and voicemail. There is
//! no engine here, so every change is a dry run and the tests read the planned request; a pick
//! shows at once and the page goes back to what Teams has afterwards.

use super::settings::{Home, checked, control, open_page, store, window};
use super::*;
use crate::backend::settings::{CallRules, CallRulesData, ServerData};
use serde_json::json;
use std::collections::HashMap;

const MT: &str = "https://mt.invalid";

fn teams_settings() -> serde_json::Value {
    json!({
        "callRedirectionSettings": {
            "callForwardingSettings": {"isEnabled": false, "forwardingType": "Simultaneous", "delaySeconds": 0},
            "unansweredCallSettings": {"isEnabled": true, "targetType": "Voicemail", "target": null, "delaySeconds": 20, "safeForward": false},
            "callGroupDetails": {"callOrder": "simultaneous", "delaySeconds": 0, "targets": ["8:orgid:ada", "+15551234567"]},
            "favoriteTargets": {"targets": []}
        },
        "electedSettings": {
            "vmEnabled": true,
            "vmCallAnswerRule": "RegularVoicemail",
            "vmAudioLang": "en-US",
            "vmTransferTarget": null,
            "vmDefaultGreetingPromptOverwrite": "Hi",
            "vmDefaultOofGreetingPromptOverwrite": "",
            "vmUseOof": false,
            "vmUseAutoRepliesForOof": false
        },
        "delegationSettings": {
            "userDelegates": {"delegates": [
                {"userMri": "8:orgid:bob", "isActive": true,
                 "allowedActions": {"makeCalls": true, "receiveCalls": true, "manageSettings": false}}
            ]},
            "userDelegators": {"delegators": []}
        },
        "isEvEnabled": true
    })
}

fn server(calls: CallRules) -> ServerData {
    ServerData {
        middle_tier: MT.into(),
        calls,
        ..Default::default()
    }
}

fn read() -> CallRules {
    CallRules::Read(Box::new(CallRulesData {
        settings: teams_proto::call_settings::parse(&teams_settings()).unwrap(),
        me: "8:orgid:me".into(),
        names: HashMap::from([
            ("8:orgid:ada".to_owned(), "Ada Lovelace".to_owned()),
            ("8:orgid:bob".to_owned(), "Bob Builder".to_owned()),
        ]),
    }))
}

/// The Calls page, tall enough for its last rows, with the settings read.
fn page(tag: &str) -> super::settings::Ui {
    let ui = window(Home::new(tag));
    open_page(&ui.app, "calls");
    ui.app.window().set_size(LogicalSize::new(1000., 9000.));
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
    UiHandle::new(ui.app.as_weak()).settings_server(server(read()));
    ui
}

fn press(app: &AppWindow, label: &str) {
    control(app, label).invoke_accessible_default_action();
}

fn newest(app: &AppWindow) -> String {
    store(app)
        .get_dry_runs()
        .row_data(0)
        .map(|s| s.to_string())
        .unwrap_or_default()
}

fn type_into(app: &AppWindow, label: &str, text: &str) {
    control(app, label).set_accessible_value(text);
}

#[test]
fn the_calls_page_shows_the_rules_read_from_teams() {
    let ui = page("call-rules-show");
    let app = &ui.app;
    assert!(checked(app, "When I get a call: Ring me"));
    assert!(checked(app, "Also ring: No one else"));
    assert!(checked(app, "If unanswered: Voicemail"));
    assert!(checked(app, "Ring for: 20 seconds"));
    assert_eq!(
        control(app, "Ring for: 20 seconds").accessible_enabled(),
        Some(true)
    );
    // The call group by name (a number as it is), in order.
    control(app, "Remove Ada Lovelace");
    control(app, "Remove +15551234567");
    assert!(checked(app, "Ring order: Everyone at once"));
    // The delegate and what they may do.
    assert!(checked(app, "Bob Builder: Make calls for me"));
    assert!(checked(app, "Bob Builder: Take my calls"));
    assert!(!checked(app, "Bob Builder: Change my call settings"));
    // Voicemail.
    assert!(checked(
        app,
        "When a call goes to voicemail: Play my greeting and take a message"
    ));
    assert!(checked(app, "Greeting language: English (United States)"));
    assert_eq!(store(app).get_cs_vm_greeting(), "Hi");
    // Recording a greeting is a call to one's own voicemail, which IronTeams cannot place: no
    // dead button stands for it.
    assert!(find_label(app, "Record a greeting").is_empty());
}

#[test]
fn forwarding_my_calls_plans_the_redirection_write_and_shows_teams_again() {
    let ui = page("call-rules-forward");
    let app = &ui.app;
    press(app, "When I get a call: Forward my calls");
    let run = newest(app);
    assert!(
        run.starts_with(&format!(
            "POST {MT}/beta/usersettings/8:orgid:me/callredirectionsettings"
        )),
        "{run}"
    );
    assert!(run.contains(r#""forwardingType":"Immediate""#), "{run}");
    assert!(run.contains(r#""targetType":"Voicemail""#), "{run}");
    // A dry run changes nothing in Teams: the page shows what Teams has.
    assert_eq!(store(app).get_cs_mode(), "ring");
    assert!(store(app).get_notice().contains("Dry run"));
}

/// Focuses a picker's box (as a click does), types `text` and presses Enter.
fn type_and_enter(app: &AppWindow, label: &str, text: &str) {
    let field = control(app, label);
    click(&field);
    field.set_accessible_value(text);
    enter(app);
}

/// The directory answers a picker's search with these people (as the engine does).
fn suggest(app: &AppWindow, pick_box: &str, query: &str, people: &[(&str, &str)]) {
    let s = app.global::<crate::PersonPickStore>();
    s.set_box(pick_box.into());
    s.set_query(query.into());
    s.set_searching(false);
    s.set_results(ModelRc::new(VecModel::from(
        people
            .iter()
            .map(|(id, name)| crate::PickPerson {
                id: (*id).into(),
                name: (*name).into(),
                detail: "Engineering".into(),
                initials: crate::data::initials(name).into(),
                ..Default::default()
            })
            .collect::<Vec<_>>(),
    )));
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
}

fn shown(app: &AppWindow, text: &str) -> bool {
    ElementHandle::find_by_accessible_label(app, text)
        .next()
        .is_some()
}

#[test]
fn a_number_for_also_ring_is_planned_and_a_name_has_to_be_picked() {
    let ui = page("call-rules-also");
    let app = &ui.app;
    press(app, "Also ring: A person or number");
    // Picking "a person" sends nothing yet: the people picker appears.
    assert!(store(app).get_dry_runs().row_count() == 0);
    let field = "Also ring this person or number";
    type_and_enter(app, field, "+20 100 123 4567");
    let run = newest(app);
    assert!(run.contains(r#""target":"+201001234567""#), "{run}");
    assert!(run.contains(r#""forwardingType":"Simultaneous""#), "{run}");

    // A typed name is not a person: nothing is sent, and the box says to pick from the list.
    let before = store(app).get_dry_runs().row_count();
    press(app, "Also ring: A person or number");
    type_and_enter(app, field, "Ada");
    assert_eq!(store(app).get_dry_runs().row_count(), before);
    assert!(shown(
        app,
        "Pick a person from the list, or type a whole email address or phone number."
    ));
}

#[test]
fn a_person_picked_from_the_suggestions_is_sent_by_id() {
    let ui = page("call-rules-pick");
    let app = &ui.app;
    press(app, "Also ring: A person or number");
    let field = control(app, "Also ring this person or number");
    click(&field);
    field.set_accessible_value("Ad");
    // Two people match: neither is taken until one is picked.
    suggest(
        app,
        "cs-also",
        "Ad",
        &[
            ("8:orgid:adam", "Adam Smith"),
            ("8:orgid:ada", "Ada Lovelace"),
        ],
    );
    assert_eq!(store(app).get_dry_runs().row_count(), 0);
    control(app, "Ada Lovelace, Engineering").invoke_accessible_default_action();
    let run = newest(app);
    assert!(run.contains("8:orgid:ada"), "{run}");
    assert!(!run.contains("8:orgid:adam"), "{run}");
}

#[test]
fn an_ambiguous_name_the_engine_refuses_shows_under_its_box() {
    let ui = page("call-rules-ambiguous");
    let app = &ui.app;
    press(app, "Also ring: A person or number");
    let why = "Several people match “Ada”. Pick the person from the list.";
    UiHandle::new(app.as_weak()).settings_field_error("cs-also".into(), why.into());
    assert!(shown(app, why), "the refusal is under the box");
    assert!(!store(app).get_notice().contains("Several"));
}

#[test]
fn a_change_teams_would_refuse_says_why_and_changes_nothing() {
    let ui = page("call-rules-refused");
    let app = &ui.app;
    press(
        app,
        "When a call goes to voicemail: Play my greeting and let the caller transfer",
    );
    assert!(
        store(app).get_notice().contains("transfer number"),
        "{}",
        store(app).get_notice()
    );
    assert_eq!(store(app).get_dry_runs().row_count(), 0);
    assert_eq!(store(app).get_cs_vm_rule(), "RegularVoicemail");
}

#[test]
fn the_call_group_and_delegates_plan_their_writes() {
    let ui = page("call-rules-people");
    let app = &ui.app;
    press(app, "Remove Ada Lovelace");
    let run = newest(app);
    assert!(run.contains("/callredirectionsettings"), "{run}");
    assert!(run.contains(r#""targets":["+15551234567"]"#), "{run}");

    let field = control(app, "Add to the call group");
    click(&field);
    field.set_accessible_value("Carl");
    suggest(
        app,
        "cs-group-add",
        "Carl",
        &[("8:orgid:carl", "Carl Sagan")],
    );
    control(app, "Carl Sagan, Engineering").invoke_accessible_default_action();
    assert!(newest(app).contains("8:orgid:carl"));

    press(app, "Bob Builder: Change my call settings");
    let run = newest(app);
    assert!(
        run.starts_with(&format!(
            "PATCH {MT}/beta/usersettings/8:orgid:me/delegate/8:orgid:bob"
        )),
        "{run}"
    );
    assert!(run.contains(r#""manageSettings":true"#), "{run}");

    press(app, "Remove delegate Bob Builder");
    assert_eq!(
        newest(app),
        format!("DELETE {MT}/beta/usersettings/8:orgid:me/delegate/8:orgid:bob")
    );
}

#[test]
fn the_voicemail_greeting_and_language_plan_the_voicemail_write() {
    let ui = page("call-rules-voicemail");
    let app = &ui.app;
    press(app, "Greeting language: Arabic (Egypt)");
    let run = newest(app);
    assert!(
        run.starts_with(&format!(
            "POST {MT}/beta/usersettings/8:orgid:me/voicemailsettings"
        )),
        "{run}"
    );
    assert!(run.contains(r#""vmAudioLang":"ar-EG""#), "{run}");

    type_into(app, "What callers hear", "Hello, leave a message.");
    press(app, "Save Greeting");
    assert!(newest(app).contains("Hello, leave a message."));

    press(app, "Use the default greeting");
    assert!(newest(app).contains(r#""vmDefaultGreetingPromptOverwrite":"""#));

    press(app, "Always play my out-of-office greeting");
    assert!(newest(app).contains(r#""vmUseOof":true"#));
}

#[test]
fn call_settings_teams_refused_to_read_stay_disabled_and_say_why() {
    let ui = window(Home::new("call-rules-unavailable"));
    let app = &ui.app;
    open_page(app, "calls");
    app.window().set_size(LogicalSize::new(1000., 9000.));
    UiHandle::new(app.as_weak()).settings_server(server(CallRules::Unavailable(
        "Teams refused: your account may need a Teams Phone license, or a policy blocks it.".into(),
    )));
    assert_eq!(store(app).get_cs_state(), "unavailable");
    assert!(store(app).get_cs_note().contains("Teams Phone license"));
    assert_eq!(
        control(app, "When I get a call: Ring me").accessible_enabled(),
        Some(false)
    );
    // A pick that still reaches the page changes nothing.
    store(app).invoke_command("call-rule".into(), "mode\u{1f}forward".into());
    assert_eq!(store(app).get_dry_runs().row_count(), 0);
    assert!(store(app).get_notice().contains("were not read"));
}
