//! The crash report contract between the app and the Worker (docs/designs/crash-reports.md,
//! "Wire contract"): `api/crash/codes.json` and the fixtures.
//!
//! `codes.json` holds the names a trail can carry (`trail::COMMANDS`); the fixtures are built
//! from the real [`CrashReport`] type: four valid reports, and one invalid report per rule the
//! Worker checks (the rule is in the file name). The test writes them to
//! `<target>/api-regen/crash/` and fails when they differ from the committed `api/crash/`, as
//! `reports/contract_tests.rs` does for problem reports. The list of files (`site`) is not part
//! of the committed contract: the Worker makes it from git history (`scripts/crash-sites.sh`).

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::report::{AccountKind, Bucket, CrashReport, DEPENDENCY, Kind, Side, VERSION};
use crate::backend::trail::COMMANDS;

/// A fixed install id in the allowed format (lowercase hex, no hyphens).
const INSTALL: &str = "0123456789abcdef0123456789abcdef";
/// A fixed version, so the files do not change with each release.
const APP_VERSION: &str = "0.0.0-fixture";
/// A file of the workspace, as a panic names it.
const SITE: &str = "crates/ironteams/src/backend/outbox.rs";

/// The folder of the committed contract.
fn committed_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/crash")
}

/// The same logic as `crates/teams-proto/tests/openapi.rs`.
fn target_dir() -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"),
    }
}

fn trail(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

/// The valid reports, by file name.
fn valid() -> Vec<(&'static str, CrashReport)> {
    let panic = CrashReport {
        v: VERSION,
        install: INSTALL.into(),
        app_version: APP_VERSION.into(),
        os: "windows".into(),
        arch: "x86_64".into(),
        account_kind: AccountKind::Work,
        kind: Kind::Panic,
        site: Some(SITE.into()),
        line: Some(212),
        fatal: Some(true),
        side: None,
        bucket: None,
        trail: trail(&["SelectChat", "Send"]),
    };
    let dependency = CrashReport {
        os: "linux".into(),
        account_kind: AccountKind::Personal,
        site: Some(DEPENDENCY.into()),
        line: Some(88),
        fatal: Some(false),
        trail: Vec::new(),
        ..panic.clone()
    };
    let public = CrashReport {
        os: "linux".into(),
        site: Some("dep:euclid-0.22.14/src/point.rs".into()),
        line: Some(471),
        ..panic.clone()
    };
    let freeze = CrashReport {
        os: "macos".into(),
        arch: "aarch64".into(),
        account_kind: AccountKind::Guest,
        kind: Kind::Freeze,
        site: None,
        line: None,
        fatal: None,
        side: Some(Side::Ui),
        bucket: Some(Bucket::UpToFiveMinutes),
        trail: trail(&["Calendar"]),
        ..panic.clone()
    };
    vec![
        ("panic", panic),
        ("panic_dependency", dependency),
        ("panic_crate", public),
        ("freeze", freeze),
    ]
}

/// The invalid reports, by file name: the valid `panic` report with one rule broken.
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
                r.insert("message".into(), json!("boom"));
            }),
        ),
        (
            "missing_field",
            broken(|r| {
                r.remove("arch");
            }),
        ),
        (
            "bad_type",
            broken(|r| {
                r.insert("line".into(), json!("212"));
            }),
        ),
        (
            "bad_v",
            broken(|r| {
                r.insert("v".into(), json!(2));
            }),
        ),
        (
            "bad_install",
            broken(|r| {
                r.insert("install".into(), json!(INSTALL.to_uppercase()));
            }),
        ),
        (
            "bad_version",
            broken(|r| {
                r.insert("app_version".into(), json!("0.3"));
            }),
        ),
        (
            "bad_enum",
            broken(|r| {
                r.insert("os".into(), json!("freebsd"));
            }),
        ),
        (
            "field_of_other_kind",
            broken(|r| {
                r.insert("side".into(), json!("ui"));
            }),
        ),
        (
            "bad_site",
            broken(|r| {
                r.insert(
                    "site".into(),
                    json!("crates/ironteams/src/backend/does_not_exist.rs"),
                );
            }),
        ),
        (
            "bad_line",
            broken(|r| {
                r.insert("line".into(), json!(0));
            }),
        ),
        (
            "bad_trail",
            broken(|r| {
                r.insert("trail".into(), json!(["SelectChat", "Whatever"]));
            }),
        ),
    ]
}

/// The same value with every object's keys in sorted order.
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

/// `codes.json`: `v` first, then the sorted command names, two-space indent, a final newline.
fn codes() -> String {
    let names: Vec<String> = COMMANDS.iter().map(|n| format!("    \"{n}\"")).collect();
    format!(
        "{{\n  \"v\": 1,\n  \"commands\": [\n{}\n  ]\n}}\n",
        names.join(",\n")
    )
}

/// Every file as (`fixtures/valid/panic.json`, its text).
fn files() -> Vec<(String, String)> {
    let mut files = vec![("codes.json".to_owned(), codes())];
    files.extend(valid().into_iter().map(|(name, r)| {
        let value = serde_json::to_value(r).expect("a report is JSON");
        (format!("fixtures/valid/{name}.json"), rendered(value))
    }));
    files.extend(
        invalid()
            .into_iter()
            .map(|(name, value)| (format!("fixtures/invalid/{name}.json"), rendered(value))),
    );
    files
}

/// The committed files under `dir`, as `codes.json` and `fixtures/<sub>/name`.
fn committed_names(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    if dir.join("codes.json").exists() {
        names.push("codes.json".to_owned());
    }
    for sub in ["valid", "invalid"] {
        let Ok(entries) = fs::read_dir(dir.join("fixtures").join(sub)) else {
            continue;
        };
        for entry in entries.flatten() {
            names.push(format!(
                "fixtures/{sub}/{}",
                entry.file_name().to_string_lossy()
            ));
        }
    }
    names.sort();
    names
}

#[test]
fn the_committed_crash_contract_is_the_generated_one() {
    let files = files();
    let out = target_dir().join("api-regen/crash");
    for (name, text) in &files {
        let path = out.join(name);
        fs::create_dir_all(path.parent().expect("a file is in a folder"))
            .expect("create target/api-regen/crash");
        fs::write(&path, text).expect("write a contract file");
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
        "api/crash differs from the generated contract:\n  {}\n\
         Commit the files of the CI artifact `api-regen` (job `check` uploads \
         target/api-regen/): copy crash/** to api/crash/ (no local build needed).",
        problems.join("\n  ")
    );
}

#[test]
fn the_valid_fixtures_read_back_and_have_a_fixed_identity() {
    for (name, r) in valid() {
        let text = serde_json::to_string(&r).unwrap();
        assert_eq!(
            serde_json::from_str::<CrashReport>(&text).unwrap(),
            r,
            "{name}"
        );
        assert_eq!(r.install, INSTALL, "{name}");
        assert_eq!(r.app_version, APP_VERSION, "{name}");
        for n in &r.trail {
            assert!(COMMANDS.contains(&n.as_str()), "{name}: {n}");
        }
        let panic = r.kind == Kind::Panic;
        assert_eq!(
            r.site.is_some() && r.line.is_some() && r.fatal.is_some(),
            panic
        );
        assert_eq!(r.side.is_some() && r.bucket.is_some(), !panic);
    }
    assert!(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(SITE)
            .exists(),
        "the valid site is a real file"
    );
}

#[test]
fn each_invalid_fixture_breaks_exactly_the_rule_in_its_name() {
    let parses = |name: &str| {
        let (_, value) = invalid()
            .into_iter()
            .find(|(n, _)| *n == name)
            .unwrap_or_else(|| panic!("no invalid fixture {name}"));
        serde_json::from_value::<CrashReport>(value)
    };
    // The shape rules are the type's own.
    for name in ["extra_field", "missing_field", "bad_type"] {
        assert!(parses(name).is_err(), "{name}");
    }
    // The value rules are the Worker's: the type reads these.
    for name in [
        "bad_v",
        "bad_install",
        "bad_version",
        "bad_enum",
        "field_of_other_kind",
        "bad_site",
        "bad_line",
        "bad_trail",
    ] {
        assert!(
            parses(name).is_ok(),
            "{name} must differ from a valid report in one value"
        );
    }
    let r = parses("bad_trail").unwrap();
    assert!(r.trail.iter().any(|n| !COMMANDS.contains(&n.as_str())));
    let r = parses("field_of_other_kind").unwrap();
    assert!(r.kind == Kind::Panic && r.side.is_some());
    assert_eq!(parses("bad_line").unwrap().line, Some(0));
}
