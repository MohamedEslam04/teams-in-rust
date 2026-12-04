//! The contract between the app and the Worker (design section 2): the fixtures.
//!
//! The fixtures are built from the real [`ProblemReport`] type: one valid report per kind of
//! change, and one invalid report per rule the Worker checks (the rule is in the file name).
//! The test writes them to `<target>/api-regen/reports/fixtures/{valid,invalid}/` and fails when
//! they differ from the committed `api/reports/fixtures/`. The Worker's tests load the
//! committed files: every valid one must be accepted and every invalid one rejected for the
//! rule its name gives. The file is a unit test, not one under `tests/`, because `ironteams` has
//! no library target (see `architecture_tests.rs`).

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use teams_proto::drift::baselines::baseline_file;
use teams_proto::drift::{Change, DriftEvent, Kind, Kinds, ValueKind};
use teams_proto::endpoints::{Endpoint, EndpointSpec};

use super::report::ProblemReport;

/// A fixed install id in the allowed format (lowercase hex, no hyphens).
const INSTALL: &str = "0123456789abcdef0123456789abcdef";
/// A fixed version, so the files do not change with each release.
const APP_VERSION: &str = "0.0.0-fixture";

/// The folder of the committed fixtures.
fn committed_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/reports/fixtures")
}

/// The same logic as `crates/teams-proto/tests/openapi.rs`.
fn target_dir() -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"),
    }
}

fn spec_of(id: &str) -> Option<&'static EndpointSpec> {
    Endpoint::ALL
        .iter()
        .filter_map(|e| e.spec())
        .find(|spec| spec.id == id)
}

/// Whether `path` is one of the endpoint's `reads` or `enums` paths.
fn is_known_path(spec: &EndpointSpec, path: &str) -> bool {
    spec.reads.iter().any(|p| *p == path) || spec.enums.iter().any(|(p, _)| *p == path)
}

/// A report for `change` at `path` of `endpoint`, with the machine-dependent fields pinned.
fn report(endpoint: &'static str, path: &str, change: Change, account_kind: &str) -> ProblemReport {
    let event = DriftEvent {
        endpoint,
        kind: Kind::Breaking,
        path: path.to_owned(),
        change,
    };
    let mut report = ProblemReport::from_drift(&event, account_kind, INSTALL);
    report.app_version = APP_VERSION.to_owned();
    report.os = "linux".to_owned();
    report
}

/// The three valid reports, by file name: a real endpoint with a baseline, and a path in its
/// `reads` (the enum path for `unknown_enum_value`).
fn valid() -> Vec<(&'static str, ProblemReport)> {
    vec![
        (
            "missing",
            report(
                "conversation_list",
                "conversations[].id",
                Change::Missing,
                "work",
            ),
        ),
        (
            "kind_changed",
            report(
                "conversation_list",
                "conversations[].lastMessage.composetime",
                Change::KindChanged {
                    from: Kinds::of(&[ValueKind::String]),
                    to: Kinds::of(&[ValueKind::Null, ValueKind::Number]),
                },
                "personal",
            ),
        ),
        (
            "unknown_enum_value",
            report(
                "conversation_list",
                "conversations[].threadProperties.threadType",
                Change::UnknownEnumValue,
                "work",
            ),
        ),
    ]
}

/// The invalid reports, by file name: the valid `missing` report with one rule broken.
fn invalid() -> Vec<(&'static str, Value)> {
    let (_, first) = valid().remove(0);
    let base = serde_json::to_value(first).expect("a report is JSON");
    let broken = |change: fn(&mut Map<String, Value>)| {
        let mut value = base.clone();
        change(value.as_object_mut().expect("a report is an object"));
        value
    };
    vec![
        (
            "extra_field",
            broken(|r| {
                r.insert("extra".into(), json!(true));
            }),
        ),
        (
            "missing_field",
            broken(|r| {
                r.remove("account_kind");
            }),
        ),
        (
            "bad_enum",
            broken(|r| {
                r.insert("os".into(), json!("freebsd"));
            }),
        ),
        (
            "unknown_endpoint",
            broken(|r| {
                r.insert("endpoint".into(), json!("no_such_endpoint"));
            }),
        ),
        // A registry endpoint that has no baseline: the AMS upload was never loaded.
        (
            "unobserved_endpoint",
            broken(|r| {
                r.insert("endpoint".into(), json!("ams_create_object"));
                r.insert("path".into(), json!("id"));
            }),
        ),
        (
            "path_not_in_reads",
            broken(|r| {
                r.insert("path".into(), json!("conversations[].notRead"));
            }),
        ),
        (
            "bad_version",
            broken(|r| {
                r.insert("app_version".into(), json!("1.0"));
            }),
        ),
        (
            "bad_install",
            broken(|r| {
                r.insert("install".into(), json!(INSTALL.to_uppercase()));
            }),
        ),
        (
            "from_without_kind_changed",
            broken(|r| {
                r.insert("from".into(), json!("string"));
                r.insert("to".into(), json!("number"));
            }),
        ),
    ]
}

/// The same value with every object's keys in sorted order (whatever order `serde_json`'s map
/// keeps), so the files do not depend on which features of `serde_json` are on.
fn sorted(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut pairs: Vec<(String, Value)> = map.into_iter().collect();
            pairs.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(pairs.into_iter().map(|(k, v)| (k, sorted(v))).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

/// The text of a fixture file: pretty JSON, sorted keys, a trailing newline.
fn rendered(value: Value) -> String {
    let mut text = serde_json::to_string_pretty(&sorted(value)).expect("a fixture is JSON");
    text.push('\n');
    text
}

/// Every fixture as (`valid/missing.json`, its text).
fn files() -> Vec<(String, String)> {
    let valid = valid().into_iter().map(|(name, r)| {
        let value = serde_json::to_value(r).expect("a report is JSON");
        (format!("valid/{name}.json"), rendered(value))
    });
    let invalid = invalid()
        .into_iter()
        .map(|(name, value)| (format!("invalid/{name}.json"), rendered(value)));
    valid.chain(invalid).collect()
}

/// The `.json` files committed in `dir/<sub>`, as `sub/name`.
fn committed_names(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for sub in ["valid", "invalid"] {
        let Ok(entries) = fs::read_dir(dir.join(sub)) else {
            continue;
        };
        for entry in entries.flatten() {
            names.push(format!("{sub}/{}", entry.file_name().to_string_lossy()));
        }
    }
    names.sort();
    names
}

#[test]
fn the_committed_fixtures_are_the_generated_ones() {
    let files = files();
    let out = target_dir().join("api-regen/reports/fixtures");
    for (name, text) in &files {
        let path = out.join(name);
        fs::create_dir_all(path.parent().expect("a fixture is in a folder"))
            .expect("create target/api-regen/reports/fixtures");
        fs::write(&path, text).expect("write a fixture");
    }

    let committed = committed_dir();
    let mut problems = Vec::new();
    for (name, text) in &files {
        match fs::read_to_string(committed.join(name)) {
            // Git may check the files out with CRLF on Windows.
            Ok(have) if have.replace("\r\n", "\n") == *text => {}
            Ok(_) => problems.push(format!("{name} is out of date")),
            Err(e) => problems.push(format!("{name} cannot be read ({e})")),
        }
    }
    for name in committed_names(&committed) {
        if !files.iter().any(|(n, _)| *n == name) {
            problems.push(format!("{name} is not generated any more: delete it"));
        }
    }
    assert!(
        problems.is_empty(),
        "api/reports/fixtures differs from the generated fixtures:\n  {}\n\
         Commit the files of the CI artifact `api-regen` (job `check` uploads \
         target/api-regen/): copy reports/fixtures/** to api/reports/fixtures/ (no local build \
         needed).",
        problems.join("\n  ")
    );
}

#[test]
fn every_valid_fixture_names_a_registry_endpoint_and_one_of_its_paths() {
    for (name, r) in valid() {
        let spec =
            spec_of(&r.endpoint).unwrap_or_else(|| panic!("{name}: no endpoint {}", r.endpoint));
        assert!(
            is_known_path(spec, &r.path),
            "{name}: {} is not read",
            r.path
        );
        assert_eq!(r.change, name);
        assert_eq!(r.from.is_some(), name == "kind_changed", "{name}");
        assert_eq!(r.from.is_some(), r.to.is_some(), "{name}");
    }
    let enum_path = valid()[2].1.path.clone();
    let spec = spec_of("conversation_list").expect("conversation_list is declared");
    assert!(spec.enums.iter().any(|(p, _)| *p == enum_path));
}

#[test]
fn the_valid_fixtures_have_a_fixed_identity() {
    for (name, r) in valid() {
        assert_eq!(r.install, INSTALL, "{name}");
        assert_eq!(r.app_version, APP_VERSION, "{name}");
        assert!(!r.install.contains('-'), "{name}");
    }
}

#[test]
fn each_invalid_fixture_breaks_exactly_the_rule_in_its_name() {
    let parses = |name: &str| {
        let (_, value) = invalid()
            .into_iter()
            .find(|(n, _)| *n == name)
            .unwrap_or_else(|| panic!("no invalid fixture {name}"));
        serde_json::from_value::<ProblemReport>(value)
    };

    // The shape rules are the type's own.
    assert!(parses("extra_field").is_err());
    assert!(parses("missing_field").is_err());
    // The value rules need the registry, so the type reads these and the Worker rejects them.
    for name in [
        "bad_enum",
        "unknown_endpoint",
        "unobserved_endpoint",
        "path_not_in_reads",
        "bad_version",
        "bad_install",
        "from_without_kind_changed",
    ] {
        assert!(
            parses(name).is_ok(),
            "{name} must differ from a valid report in one value"
        );
    }

    let endpoint = parses("unknown_endpoint").unwrap().endpoint;
    assert!(spec_of(&endpoint).is_none());

    let r = parses("unobserved_endpoint").unwrap();
    let spec = spec_of(&r.endpoint).expect("the endpoint is declared");
    assert!(is_known_path(spec, &r.path), "its path is read");
    assert!(baseline_file(spec.id).is_none(), "it has no baseline");

    let r = parses("path_not_in_reads").unwrap();
    let spec = spec_of(&r.endpoint).expect("the endpoint is declared");
    assert!(!is_known_path(spec, &r.path));

    assert!(
        parses("bad_install")
            .unwrap()
            .install
            .chars()
            .any(|c| c.is_ascii_uppercase())
    );
    assert_eq!(parses("bad_version").unwrap().app_version, "1.0");
    assert_eq!(parses("bad_enum").unwrap().os, "freebsd");
    let r = parses("from_without_kind_changed").unwrap();
    assert_eq!(r.change, "missing");
    assert!(r.from.is_some() && r.to.is_some());
}
