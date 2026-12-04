//! Layering guard: see `docs/ARCHITECTURE.md`.
//!
//! `ui_api` <- `backend`: the backend reaches the UI only through `crate::ui_api`.
//! `ui` -> `ui_api` + `support` + `backend::Cmd`: nothing below `ui` may name `crate::ui` or
//! `crate::backend`. The scan is plain text and std-only. It is a unit test, not a file under
//! `tests/`: cargo builds the whole binary a second time for an integration test of a bin crate,
//! and the CI test job was killed for memory when this test lived there.

use std::fs;
use std::path::{Path, PathBuf};

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

/// Every `.rs` file under `path` (or `path` itself, when it is a file), sorted.
fn rust_files(path: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut todo = vec![path.to_path_buf()];
    while let Some(p) = todo.pop() {
        if p.is_dir() {
            for entry in fs::read_dir(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display())) {
                todo.push(entry.expect("directory entry").path());
            }
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
    out.sort();
    out
}

/// The 1-based lines of `text` that contain `needle` where `rejects(next)` holds for the char
/// after it (`None` at the end of the text).
fn lines_with(text: &str, needle: &str, rejects: impl Fn(Option<char>) -> bool) -> Vec<usize> {
    let mut lines = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let mut from = 0;
        while let Some(at) = line[from..].find(needle) {
            let end = from + at + needle.len();
            if rejects(line[end..].chars().next()) {
                lines.push(n + 1);
                break;
            }
            from = end;
        }
    }
    lines
}

fn rel(p: &Path) -> String {
    p.strip_prefix(src()).unwrap_or(p).display().to_string()
}

#[test]
fn the_backend_never_names_the_ui() {
    let files = rust_files(&src().join("backend"));
    assert!(!files.is_empty(), "no files found under src/backend");
    let mut found = Vec::new();
    for f in files {
        let text = fs::read_to_string(&f).unwrap();
        // `crate::ui_api` (and `crate::ui_tests`) are fine; `crate::ui::x`, `crate::ui;` are not.
        let is_ident = |c: Option<char>| c.is_some_and(|c| c == '_' || c.is_ascii_alphanumeric());
        for n in lines_with(&text, "crate::ui", |next| !is_ident(next)) {
            found.push(format!("{}:{n}", rel(&f)));
        }
    }
    assert!(
        found.is_empty(),
        "backend/ must reach the UI through crate::ui_api only:\n{}",
        found.join("\n")
    );
}

#[test]
fn ui_api_and_support_depend_on_nothing_above_them() {
    let mut files = rust_files(&src().join("support"));
    files.push(src().join("support.rs"));
    files.push(src().join("ui_api.rs"));
    let mut found = Vec::new();
    for f in files {
        let text = fs::read_to_string(&f).unwrap_or_else(|e| panic!("read {}: {e}", f.display()));
        for (needle, rejects) in [
            ("crate::backend", (|_| true) as fn(Option<char>) -> bool),
            ("crate::ui::", |_| true),
        ] {
            for n in lines_with(&text, needle, rejects) {
                found.push(format!("{}:{n}: {needle}", rel(&f)));
            }
        }
    }
    assert!(
        found.is_empty(),
        "ui_api and support sit below backend and ui:\n{}",
        found.join("\n")
    );
}

/// Every HTTP request the app sends is logged through `teams_proto::reqlog::Req` (one line per
/// request, a summary per host): a bare `.send()` on a request builder writes nothing. Only
/// `reqlog` itself, the `ironteams-cli` spike tool and test code may call it.
#[test]
fn every_http_request_goes_through_reqlog() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found = Vec::new();
    let mut scanned = 0;
    for entry in fs::read_dir(&crates).expect("read crates/") {
        let dir = entry.expect("directory entry").path();
        if dir.file_name().is_some_and(|n| n == "ironteams-cli") {
            continue;
        }
        for f in rust_files(&dir.join("src")) {
            let name = f.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            if name == "reqlog.rs" || name == "tests.rs" || name.ends_with("_tests.rs") {
                continue;
            }
            let text = fs::read_to_string(&f).unwrap();
            // Test modules sit at the end of a file.
            let code = text.split("#[cfg(test)]").next().unwrap_or_default();
            scanned += 1;
            for n in lines_with(code, ".send()", |_| true) {
                found.push(format!(
                    "{}:{n}",
                    f.strip_prefix(&crates).unwrap_or(&f).display()
                ));
            }
        }
    }
    assert!(
        scanned > 100,
        "only {scanned} files found under crates/*/src"
    );
    assert!(
        found.is_empty(),
        "send requests with teams_proto::reqlog::Req (`rq.send(builder)`), not `.send()`:\n{}",
        found.join("\n")
    );
}

/// `Endpoint::Probe` labels a discovery call to an endpoint that the registry does not declare
/// (`teams_proto::endpoints`). Only the `ironteams-cli` spike tool makes such calls: the app
/// declares what it sends. The registry's own definition and test code are exempt.
#[test]
fn endpoint_probe_only_in_cli() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    // Spelled in two parts so that this file does not name it.
    let needle = format!("Endpoint::{}", "Probe");
    let mut found = Vec::new();
    let mut scanned = 0;
    for entry in fs::read_dir(&crates).expect("read crates/") {
        let dir = entry.expect("directory entry").path();
        if dir.file_name().is_some_and(|n| n == "ironteams-cli") {
            continue;
        }
        for f in rust_files(&dir.join("src")) {
            let name = f.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            if name == "endpoints.rs" || name == "tests.rs" || name.ends_with("_tests.rs") {
                continue;
            }
            let text = fs::read_to_string(&f).unwrap();
            scanned += 1;
            for n in lines_with(&text, &needle, |_| true) {
                found.push(format!(
                    "{}:{n}",
                    f.strip_prefix(&crates).unwrap_or(&f).display()
                ));
            }
        }
    }
    assert!(
        scanned > 100,
        "only {scanned} files found under crates/*/src"
    );
    assert!(
        found.is_empty(),
        "{needle} is for ironteams-cli only; declare the endpoint in teams_proto::endpoints:\n{}",
        found.join("\n")
    );
}
