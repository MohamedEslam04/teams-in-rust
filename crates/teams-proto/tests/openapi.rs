//! The generated OpenAPI reference: `api/openapi.json` is built from the endpoint registry
//! (`teams_proto::endpoints`) and the committed baselines, and must be the file this test writes.
//!
//! The test writes the document to `<target>/api-regen/openapi.json` (the target directory is
//! `CARGO_TARGET_DIR` when set, else the workspace's `target/`) and fails when the committed file
//! differs. CI uploads `target/api-regen/` as the artifact `api-regen` when a test fails, so the
//! file can be committed without building locally.
//!
//! The output is deterministic: no dates, no hash-map order, every object's keys sorted.

use std::fs;
use std::path::{Path, PathBuf};

use teams_proto::drift::baselines;
use teams_proto::openapi;

/// The text of `api/openapi.json` built from the baselines embedded in this build.
fn rendered() -> String {
    openapi::render(&baselines::all())
}

fn target_dir() -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"),
    }
}

fn committed_file() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/openapi.json")
}

#[test]
fn the_committed_reference_is_the_generated_one() {
    let text = rendered();
    let dir = target_dir().join("api-regen");
    fs::create_dir_all(&dir).expect("create target/api-regen");
    fs::write(dir.join("openapi.json"), &text).expect("write target/api-regen/openapi.json");

    let committed = fs::read_to_string(committed_file()).unwrap_or_else(|e| {
        panic!(
            "api/openapi.json cannot be read ({e}): commit the file the CI job `check` uploads as \
             the artifact `api-regen` (target/api-regen/openapi.json) to api/openapi.json"
        )
    });
    // Git may check the file out with CRLF on Windows.
    assert!(
        committed.replace("\r\n", "\n") == text,
        "api/openapi.json is out of date: replace it with target/api-regen/openapi.json (the CI \
         job `check` uploads it as the artifact `api-regen`)"
    );
}

#[test]
fn the_document_is_deterministic_and_sorted() {
    assert_eq!(rendered(), rendered());
    let text = rendered();
    assert!(text.ends_with("}\n"));
    // `info` precedes `openapi` only if the keys were not sorted.
    let at = |key: &str| text.find(key).unwrap_or_else(|| panic!("no {key}"));
    assert!(at("\"externalDocs\"") < at("\"info\""));
    assert!(at("\"info\"") < at("\"openapi\""));
    assert!(at("\"openapi\"") < at("\"paths\""));
}
