//! API drift (`teams_proto::drift`): shapes, merging, the breaking rule with its N-in-a-row
//! counter, the early returns, the warn line and the panic guard.
//!
//! The drift state is global to the process: each test observes its own endpoint, and the tests
//! take one lock, since `set_enabled` and the panic test switch drift off for everyone.

use std::io;
use std::sync::{Arc, Mutex, MutexGuard, Once, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use teams_proto::drift::{self, Change, DriftEvent, Kind, Shape, ValueKind, shape::ANY_KEY};
use teams_proto::endpoints::{Endpoint, EndpointSpec, HttpMethod};
use tracing_subscriber::fmt::MakeWriter;

static SERIAL: Mutex<()> = Mutex::new(());
static EVENTS: Mutex<Vec<DriftEvent>> = Mutex::new(Vec::new());
static SINK: Once = Once::new();

/// Takes the test lock, installs the collecting sink once and makes sure drift is on.
fn setup() -> MutexGuard<'static, ()> {
    let guard = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    SINK.call_once(|| {
        drift::set_sink(Box::new(|e| {
            EVENTS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(e.clone());
        }));
    });
    drift::set_enabled(true);
    guard
}

/// The counted differences the sink got for the endpoint id.
fn events(id: &str) -> Vec<DriftEvent> {
    EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|e| e.endpoint == id)
        .cloned()
        .collect()
}

fn spec(
    id: &'static str,
    reads: &'static [&'static str],
    enums: &'static [(&'static str, &'static [&'static str])],
) -> EndpointSpec {
    EndpointSpec {
        id,
        method: HttpMethod::Get,
        hosts: &["example.invalid"],
        path: "/test",
        reads,
        enums,
        export: false,
        doc: None,
        parser: &[],
    }
}

/// A baseline merged from `values`, as `drift export` would write it.
fn baseline(values: &[Value]) -> Shape {
    let mut shape = Shape::default();
    for v in values {
        shape.merge(&Shape::of(v));
    }
    shape
}

fn observed(endpoint: Endpoint) -> Option<Shape> {
    drift::snapshot()
        .into_iter()
        .find(|(e, _)| *e == endpoint)
        .map(|(_, s)| s)
}

/// A writer the log lines of one test go to.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Captured {
    type Writer = Captured;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// What `f` logs at debug level and above, on this thread.
fn logged(f: impl FnOnce()) -> String {
    let out = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(out.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .without_time()
        .finish();
    tracing::subscriber::with_default(subscriber, f);
    let bytes = out.0.lock().unwrap_or_else(PoisonError::into_inner).clone();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn chat(id: &str, with_last_message: bool) -> Value {
    let mut c = json!({"id": id, "type": "Conversation"});
    if with_last_message {
        c["lastMessage"] = json!({"id": "1", "content": "hello"});
    }
    c
}

const LAST_MESSAGE: &str = "conversations[].lastMessage";

#[test]
fn null_and_string_merge_into_both_kinds_and_are_no_difference() {
    let _g = setup();
    let a = json!({"topic": "Lunch"});
    let b = json!({"topic": null});
    let base = baseline(&[a.clone(), b.clone()]);
    let kinds = base.fields["topic"].shape.kinds;
    assert!(kinds.contains(ValueKind::String) && kinds.contains(ValueKind::Null));
    assert_eq!(kinds.iter().count(), 2);
    assert!(base.fields["topic"].always());
    let spec = spec("test_null_merge", &["topic"], &[]);
    for v in [&a, &b] {
        let seen = {
            let mut s = Shape::default();
            s.add(v, Some(&base));
            s
        };
        let diffs = drift::compare(&spec, &base, &seen, v);
        assert!(diffs.is_empty(), "{diffs:?}");
    }
    // A baseline with a string only: `null` is no evidence, so not breaking.
    let strict = baseline(std::slice::from_ref(&a));
    let diffs = drift::compare(&spec, &strict, &Shape::of(&b), &b);
    assert!(diffs.iter().all(|d| !d.breaking), "{diffs:?}");
}

#[test]
fn an_empty_array_adds_no_item_evidence() {
    let _g = setup();
    let empty = json!({"conversations": []});
    let s = Shape::of(&empty);
    assert!(s.fields["conversations"].shape.items.is_none());
    let base = baseline(&[json!({"conversations": [chat("a", true)]}), empty.clone()]);
    let items = base.fields["conversations"].shape.items.as_deref().unwrap();
    assert_eq!(items.objects, 1);
    assert!(items.fields["lastMessage"].always());
    // No evidence: no difference, however often it comes.
    let spec = spec("test_empty_array", &[LAST_MESSAGE], &[]);
    let diffs = drift::compare(&spec, &base, &Shape::of(&empty), &empty);
    assert!(diffs.is_empty(), "{diffs:?}");
}

#[test]
fn an_optional_top_level_field_is_not_always() {
    let _g = setup();
    let base = baseline(&[
        json!({"a": 1, "b": 2}),
        json!({"a": 1}),
        json!({"a": 3, "b": 4}),
    ]);
    assert!(base.fields["a"].always());
    assert!(!base.fields["b"].always());
    assert_eq!((base.fields["b"].seen, base.fields["b"].present), (3, 2));
}

#[test]
fn an_id_keyed_map_collapses_to_one_key() {
    let _g = setup();
    let v = json!({"members": {
        "8:orgid:2f0d4b7e-8a7c-4c1e-9d1a-3b5c6d7e8f90": {"role": "Admin"},
        "19:abc@thread.v2": {"role": "User"},
        "2f0d4b7e-8a7c-4c1e-9d1a-3b5c6d7e8f91": {"role": "User"},
        "ada@contoso.com": {"role": "Guest"}
    }});
    let s = Shape::of(&v);
    let members = &s.fields["members"].shape;
    assert_eq!(members.fields.keys().collect::<Vec<_>>(), vec![ANY_KEY]);
    assert!(members.fields[ANY_KEY].shape.fields["role"].always());
    let text = serde_json::to_string(&s).unwrap();
    assert!(!text.contains("orgid") && !text.contains("contoso") && !text.contains("2f0d"));
}

#[test]
fn a_map_stays_collapsed_where_the_baseline_has_key() {
    let _g = setup();
    let base = baseline(&[json!({"members": {"8:orgid:a1": {"role": "Admin"}}})]);
    // Keys that do not look like ids: named without a baseline, collapsed with it.
    let v = json!({"members": {"alice": {"role": "User"}, "bob": {"role": "User"}}});
    let plain = Shape::of(&v);
    assert!(plain.fields["members"].shape.fields.contains_key("alice"));
    let mut sticky = Shape::default();
    sticky.add(&v, Some(&base));
    let members = &sticky.fields["members"].shape;
    assert_eq!(members.fields.keys().collect::<Vec<_>>(), vec![ANY_KEY]);
    let diffs = drift::compare(&spec("test_sticky", &[], &[]), &base, &sticky, &v);
    assert!(diffs.is_empty(), "{diffs:?}");
}

#[test]
fn a_missing_always_read_field_counts_after_exactly_n_and_resets() {
    let _g = setup();
    let endpoint = Endpoint::MessageList;
    let spec = spec("test_n_in_a_row", &[LAST_MESSAGE], &[]);
    let good = json!({"conversations": [chat("a", true), chat("b", true)]});
    let bad = json!({"conversations": [chat("a", false), chat("b", false)]});
    let base = baseline(std::slice::from_ref(&good));
    let observe = |v: &Value| drift::observe_with(endpoint, &spec, Some(&base), v);
    assert_eq!(drift::CONFIRM_AFTER, 3);

    observe(&bad);
    observe(&bad);
    observe(&good); // resets
    observe(&bad);
    observe(&bad);
    assert!(events("test_n_in_a_row").is_empty());
    observe(&bad);
    assert_eq!(
        events("test_n_in_a_row"),
        vec![DriftEvent {
            endpoint: "test_n_in_a_row",
            kind: Kind::Breaking,
            path: LAST_MESSAGE.into(),
            change: Change::Missing,
        }]
    );
    // The merged shape of the process now has `lastMessage` as optional.
    let shape = observed(endpoint).unwrap();
    let items = shape.fields["conversations"]
        .shape
        .items
        .as_deref()
        .unwrap();
    assert!(!items.fields["lastMessage"].always());
}

#[test]
fn one_chat_without_a_last_message_is_no_difference() {
    let _g = setup();
    let endpoint = Endpoint::ConversationGet;
    let spec = spec("test_one_empty_chat", &[LAST_MESSAGE], &[]);
    let base = baseline(&[json!({"conversations": [chat("a", true)]})]);
    let mixed = json!({"conversations": [chat("a", true), chat("b", false)]});
    for _ in 0..5 {
        drift::observe_with(endpoint, &spec, Some(&base), &mixed);
    }
    assert!(events("test_one_empty_chat").is_empty());
}

#[test]
fn a_field_missing_with_its_parent_is_not_counted() {
    let _g = setup();
    let endpoint = Endpoint::ThreadGet;
    let spec = spec("test_parent_absent", &[LAST_MESSAGE], &[]);
    let base = baseline(&[json!({"conversations": [chat("a", true)]})]);
    let bad = json!({"conversations": [chat("a", false)]});
    for v in [
        json!({"conversations": []}),
        json!({"conversations": null}),
        json!({"other": 1}),
        json!({"conversations": ["not an object"]}),
    ] {
        for _ in 0..5 {
            drift::observe_with(endpoint, &spec, Some(&base), &v);
        }
    }
    assert!(events("test_parent_absent").is_empty());
    // No evidence neither counts nor resets: two bad, one without the parent, one bad.
    drift::observe_with(endpoint, &spec, Some(&base), &bad);
    drift::observe_with(endpoint, &spec, Some(&base), &bad);
    drift::observe_with(endpoint, &spec, Some(&base), &json!({"conversations": []}));
    assert!(events("test_parent_absent").is_empty());
    drift::observe_with(endpoint, &spec, Some(&base), &bad);
    assert_eq!(events("test_parent_absent").len(), 1);
}

#[test]
fn a_missing_field_that_is_not_read_is_informational() {
    let _g = setup();
    let endpoint = Endpoint::ThreadListMembers;
    let spec = spec("test_not_read", &["a"], &[]);
    let base = baseline(&[json!({"a": 1, "b": 2})]);
    let v = json!({"a": 1, "c": true});
    let diffs = drift::compare(&spec, &base, &Shape::of(&v), &v);
    assert!(diffs.iter().all(|d| !d.breaking), "{diffs:?}");
    assert!(
        diffs
            .iter()
            .any(|d| d.path == "b" && d.change == Change::Missing)
    );
    assert!(
        diffs
            .iter()
            .any(|d| d.path == "c" && d.change == Change::Added)
    );
    let log = logged(|| {
        for _ in 0..5 {
            drift::observe_with(endpoint, &spec, Some(&base), &v);
        }
    });
    assert!(events("test_not_read").is_empty());
    assert_eq!(
        log.matches("drift endpoint=test_not_read kind=informational path=b change=missing")
            .count(),
        1,
        "{log}"
    );
    assert!(!log.contains("kind=breaking"), "{log}");
}

#[test]
fn a_changed_kind_of_a_read_field_is_breaking() {
    let _g = setup();
    let spec = spec("test_kind", &["count"], &[]);
    let base = baseline(&[json!({"count": 1})]);
    let v = json!({"count": "1"});
    let diffs = drift::compare(&spec, &base, &Shape::of(&v), &v);
    let breaking: Vec<_> = diffs.iter().filter(|d| d.breaking).collect();
    assert_eq!(breaking.len(), 1, "{diffs:?}");
    assert!(matches!(breaking[0].change, Change::KindChanged { .. }));
    assert_eq!(
        breaking[0].change.to_string(),
        "kind_changed from=number to=string"
    );
    // The same change is not reported twice.
    assert_eq!(diffs.len(), 1, "{diffs:?}");
}

#[test]
fn an_unknown_enum_value_is_breaking_and_never_shown() {
    let _g = setup();
    let spec = spec(
        "test_enum",
        &[],
        &[("conversations[].type", &["Conversation", "Thread"])],
    );
    let base = baseline(&[json!({"conversations": [chat("a", true)]})]);
    let known = json!({"conversations": [chat("a", true)]});
    let diffs = drift::compare(&spec, &base, &Shape::of(&known), &known);
    assert!(diffs.is_empty(), "{diffs:?}");
    let unknown = json!({"conversations": [{"id": "a", "type": "SecretKind", "lastMessage": {"id": "1", "content": "x"}}]});
    let diffs = drift::compare(&spec, &base, &Shape::of(&unknown), &unknown);
    assert_eq!(diffs.len(), 1, "{diffs:?}");
    assert!(diffs[0].breaking);
    assert_eq!(diffs[0].change, Change::UnknownEnumValue);
    assert_eq!(diffs[0].path, "conversations[].type");
    assert!(!format!("{diffs:?}").contains("SecretKind"));
}

#[test]
fn graph_probe_disabled_and_empty_answers_are_ignored() {
    let _g = setup();
    let v = json!({"value": [{"id": "x"}]});
    drift::observe(Endpoint::Graph("group mail"), &v);
    drift::observe(Endpoint::Probe("probe"), &v);
    let snapshot = drift::snapshot();
    assert!(
        snapshot.iter().all(|(e, _)| e.spec().is_some()),
        "a label-only endpoint was observed"
    );

    drift::set_enabled(false);
    drift::observe(Endpoint::TagList, &v);
    drift::observe_with(
        Endpoint::TagList,
        &spec("test_disabled", &[], &[]),
        None,
        &v,
    );
    drift::set_enabled(true);
    assert!(observed(Endpoint::TagList).is_none());

    drift::observe(Endpoint::TagListCards, &Value::Null);
    assert!(observed(Endpoint::TagListCards).is_none());

    // An endpoint without a baseline keeps its merged shape for export.
    drift::observe(Endpoint::TagListMembers, &v);
    drift::observe(Endpoint::TagListMembers, &json!({"value": []}));
    let shape = observed(Endpoint::TagListMembers).unwrap();
    assert_eq!(shape.objects, 2);
    assert!(shape.fields["value"].always());
}

#[test]
fn the_warning_is_written_once_per_endpoint_and_path() {
    let _g = setup();
    let endpoint = Endpoint::DraftList;
    let spec = spec("test_warn_once", &[LAST_MESSAGE, "conversations[].id"], &[]);
    let good = json!({"conversations": [chat("a", true)]});
    let bad = json!({"conversations": [chat("a", false)]});
    let base = baseline(std::slice::from_ref(&good));
    let log = logged(|| {
        for _ in 0..10 {
            drift::observe_with(endpoint, &spec, Some(&base), &bad);
        }
        drift::observe_with(endpoint, &spec, Some(&base), &good);
        for _ in 0..5 {
            drift::observe_with(endpoint, &spec, Some(&base), &bad);
        }
    });
    let line = "drift endpoint=test_warn_once kind=breaking path=conversations[].lastMessage change=missing";
    assert_eq!(log.matches(line).count(), 1, "{log}");
    assert_eq!(log.matches("kind=breaking").count(), 1, "{log}");
    assert!(log.contains("WARN"), "{log}");
    assert_eq!(events("test_warn_once").len(), 1);
}

#[test]
fn a_panic_inside_observe_turns_drift_off_and_does_not_propagate() {
    let _g = setup();
    let endpoint = Endpoint::DraftCreate;
    let spec = spec("test_panic", &[], &[]);
    let v = json!({"a": 1});
    let log = logged(|| {
        drift::panic_on_next_observe();
        drift::observe_with(endpoint, &spec, None, &v);
        assert!(!drift::is_enabled());
        // Off: nothing is recorded.
        drift::observe_with(endpoint, &spec, None, &v);
        assert!(observed(endpoint).is_none());
        // A second panic after turning it on again is not logged again.
        drift::set_enabled(true);
        drift::panic_on_next_observe();
        drift::observe_with(endpoint, &spec, None, &v);
        assert!(!drift::is_enabled());
    });
    assert_eq!(log.matches("observe panicked").count(), 1, "{log}");
    // The state is still usable.
    drift::set_enabled(true);
    drift::observe_with(endpoint, &spec, None, &v);
    assert!(observed(endpoint).is_some());
}

/// A chat list like the chat service's, `n` conversations.
fn large_chat_list(n: usize) -> Value {
    let conversations: Vec<Value> = (0..n)
        .map(|i| {
            let mut members = Map::new();
            members.insert(
                format!("8:orgid:{i:08x}-0000-4000-8000-000000000000"),
                json!({"role": "Admin", "isReader": false}),
            );
            members.insert(
                "8:orgid:00000000-1111-4222-8333-444444444444".into(),
                json!({"role": "User", "isReader": false}),
            );
            json!({
                "id": format!("19:{i:032x}@thread.v2"),
                "version": i,
                "type": "Conversation",
                "targetLink": "https://emea.ng.msg.teams.microsoft.com/v1/threads/x",
                "messages": "https://emea.ng.msg.teams.microsoft.com/v1/users/ME/x/messages",
                "lastUpdatedMessageId": i,
                "threadProperties": {
                    "topic": if i % 3 == 0 { Value::Null } else { json!("Project chat") },
                    "lastjoinat": "1732900000000", "version": "1", "membercount": "3",
                    "productThreadType": "Chat", "threadType": "chat", "createdat": "1",
                    "spaceType": "standard", "uniquerosterthread": "true"
                },
                "memberProperties": {"role": "User", "isReader": false, "memberExpirationTime": 0},
                "properties": {
                    "consumptionhorizon": "1;2;3", "lastimreceivedtime": "2026-12-04T10:00:00Z",
                    "favorite": "false", "isemptyconversation": "false"
                },
                "lastMessage": {
                    "id": "1732900000000", "type": "Message", "messagetype": "RichText/Html",
                    "content": "<p>hello there, see you at the meeting</p>",
                    "from": "https://emea.ng.msg.teams.microsoft.com/v1/users/ME/contacts/8:orgid:x",
                    "imdisplayname": "Ada Lovelace", "composetime": "2026-12-04T10:00:00Z",
                    "originalarrivaltime": "2026-12-04T10:00:00Z", "clientmessageid": "123",
                    "version": "1", "properties": {"emotions": "[]", "importance": ""}
                },
                "rcMetadata": {"lu": 1, "lm": 1},
                "members": members
            })
        })
        .collect();
    json!({
        "conversations": conversations,
        "_metadata": {
            "totalCount": n, "forwardLink": "https://x/f", "backwardLink": "https://x/b",
            "syncState": "https://x/s", "lastCompleteSegmentStartTime": 1,
            "lastCompleteSegmentEndTime": 2
        }
    })
}

fn median(mut times: Vec<Duration>) -> Duration {
    times.sort();
    times[times.len() / 2]
}

/// Not an assertion: the time `observe` takes on a large chat list, printed for the CI log
/// (`.config/nextest.toml` shows this test's output).
#[test]
fn observe_timing_on_a_large_chat_list() {
    let _g = setup();
    let n = 1000;
    let v = large_chat_list(n);
    let bytes = serde_json::to_vec(&v).map(|b| b.len()).unwrap_or_default();
    let base = Shape::of(&v);
    let spec = spec(
        "test_timing",
        &[
            "conversations[].id",
            "conversations[].lastMessage",
            "conversations[].lastMessage.content",
            "conversations[].threadProperties.topic",
            "conversations[].members.<key>.role",
            "_metadata.syncState",
        ],
        &[(
            "conversations[].lastMessage.messagetype",
            &["RichText/Html", "Text"],
        )],
    );
    let runs = 20;
    let mut with_baseline = Vec::with_capacity(runs);
    let mut without_baseline = Vec::with_capacity(runs);
    // One warm-up run each.
    drift::observe_with(Endpoint::EngageListCommunities, &spec, Some(&base), &v);
    drift::observe_with(Endpoint::EngageGetUser, &spec, None, &v);
    for _ in 0..runs {
        let t = Instant::now();
        drift::observe_with(Endpoint::EngageListCommunities, &spec, Some(&base), &v);
        with_baseline.push(t.elapsed());
        let t = Instant::now();
        drift::observe_with(Endpoint::EngageGetUser, &spec, None, &v);
        without_baseline.push(t.elapsed());
    }
    assert!(events("test_timing").is_empty());
    let line = format!(
        "observe timing: chat list of {n} conversations ({} KiB of JSON), {runs} runs: \
         with a baseline median {:.2} ms (min {:.2} ms), without a baseline median {:.2} ms \
         (min {:.2} ms){}",
        bytes / 1024,
        median(with_baseline.clone()).as_secs_f64() * 1000.0,
        with_baseline
            .iter()
            .min()
            .copied()
            .unwrap_or_default()
            .as_secs_f64()
            * 1000.0,
        median(without_baseline.clone()).as_secs_f64() * 1000.0,
        without_baseline
            .iter()
            .min()
            .copied()
            .unwrap_or_default()
            .as_secs_f64()
            * 1000.0,
        if cfg!(debug_assertions) {
            ", debug build"
        } else {
            ""
        }
    );
    println!("{line}");
    eprintln!("{line}");
}
