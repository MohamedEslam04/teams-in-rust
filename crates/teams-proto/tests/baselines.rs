//! The committed baselines in `api/baselines/` are safe to publish and agree with the registry:
//! each names an endpoint that may be exported, holds no id-like key, and covers every path the
//! endpoint's `reads` names. An empty or missing directory passes.

use std::fs;
use std::path::{Path, PathBuf};

use teams_proto::drift::Shape;
use teams_proto::drift::shape::{ANY_KEY, Baseline};
use teams_proto::endpoints::{Endpoint, EndpointSpec, ReadStep, parse_read_path};
use teams_proto::logsafe::is_id_like_key;

fn baselines_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/baselines")
}

/// Every `*.json` file of the directory, sorted, with its text.
fn files() -> Vec<(String, String)> {
    let Ok(entries) = fs::read_dir(baselines_dir()) else {
        return Vec::new();
    };
    let mut out: Vec<(String, String)> = entries
        .map(|e| e.expect("api/baselines is readable").path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            let text = fs::read_to_string(&p).unwrap_or_else(|e| panic!("{name}: {e}"));
            (name, text)
        })
        .collect();
    out.sort();
    out
}

fn spec_of(id: &str) -> Option<&'static EndpointSpec> {
    Endpoint::ALL
        .iter()
        .filter_map(|e| e.spec())
        .find(|s| s.id == id)
}

/// `^[A-Za-z_@$][A-Za-z0-9_@$.:-]{0,63}$`
fn is_plain_key(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let rest = chars.as_str();
    (first.is_ascii_alphabetic() || matches!(first, '_' | '@' | '$'))
        && rest.chars().count() <= 63
        && rest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '@' | '$' | '.' | ':' | '-'))
}

/// Every field name in the tree, with its path for the message.
fn keys(node: &Shape, path: &str, out: &mut Vec<(String, String)>) {
    if let Some(items) = &node.items {
        keys(items, &format!("{path}[]"), out);
    }
    for (name, field) in &node.fields {
        let here = format!("{path}.{name}");
        out.push((name.clone(), here.clone()));
        keys(&field.shape, &here, out);
    }
}

fn has_path(mut node: &Shape, steps: &[ReadStep]) -> bool {
    for step in steps {
        let next = match step {
            ReadStep::Key(name) => node.fields.get(name.as_str()).map(|f| &f.shape),
            ReadStep::AnyKey => node.fields.get(ANY_KEY).map(|f| &f.shape),
            ReadStep::Items => node.items.as_deref(),
        };
        match next {
            Some(n) => node = n,
            None => return false,
        }
    }
    true
}

#[test]
fn every_baseline_names_an_exportable_endpoint() {
    for (name, text) in files() {
        let b: Baseline = serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("{name} is not in the baseline format: {e}"));
        let spec = spec_of(&b.endpoint)
            .unwrap_or_else(|| panic!("{name}: no endpoint {:?} in the registry", b.endpoint));
        assert!(
            spec.export,
            "{name}: endpoint {} is not marked `export: true`",
            spec.id
        );
        assert_eq!(
            name,
            format!("{}.json", spec.id),
            "{name}: the file is named after its endpoint id"
        );
    }
}

#[test]
fn no_baseline_key_is_an_id() {
    for (name, text) in files() {
        let b: Baseline = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut all = Vec::new();
        keys(&b.shape, "$", &mut all);
        for (key, path) in all {
            assert!(
                key == ANY_KEY || !is_id_like_key(&key),
                "{name}: the key at {path} looks like an id"
            );
            assert!(
                key == ANY_KEY || is_plain_key(&key),
                "{name}: the key at {path} is not a plain field name"
            );
        }
    }
}

#[test]
fn every_baseline_covers_the_reads_of_its_endpoint() {
    for (name, text) in files() {
        let b: Baseline = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
        let spec = spec_of(&b.endpoint).unwrap_or_else(|| panic!("{name}: unknown endpoint"));
        assert!(
            !spec.reads.is_empty(),
            "{name}: the endpoint has no `reads`"
        );
        for read in spec.reads {
            let steps = parse_read_path(read).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(
                has_path(&b.shape, &steps),
                "{name}: the baseline has no {read:?}"
            );
        }
    }
}

#[test]
fn the_key_checks_work() {
    assert!(is_plain_key("lastMessage") && is_plain_key("@odata.type") && is_plain_key("_x"));
    assert!(!is_plain_key("") && !is_plain_key("1a") && !is_plain_key("a b"));
    assert!(is_plain_key(&"a".repeat(64)) && !is_plain_key(&"a".repeat(65)));
    assert!(is_id_like_key(
        "8:orgid:2f0d4b7e-8a7c-4c1e-9d1a-3b5c6d7e8f90"
    ));
}
