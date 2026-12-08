//! What IronTeams says it sends must match what it sends (docs/designs/crash-reports.md, CR-G7).
//!
//! Every text that states the promise is read here as it is in the repository: the old promise
//! ("sends nothing unless you turn on problem reports") must not come back, the new one must be
//! in each of them, and `docs/privacy.md` must list every field of a crash report and say on
//! what basis reports are sent and whom to contact.

use std::path::{Path, PathBuf};

use super::report::{AccountKind, Bucket, CrashReport, Kind, Side};

/// The files that state what IronTeams sends, from the repository root.
const PROMISE_FILES: &[&str] = &[
    "README.md",
    "docs/privacy.md",
    "site/index.html",
    "site/install.html",
    "site/getting-started.html",
    "site/faq.html",
    "site/platforms.html",
    "site/404.html",
    "site/troubleshooting.html",
    "packaging/io.github.mohamedeslam04.ironteams.metainfo.xml",
    "packaging/rpm/ironteams.spec",
    "crates/ironteams/src/sign_in_failure.rs",
];

/// Texts that must not say the old promise, without having to repeat the new one.
const OTHER_FILES: &[&str] = &[
    "crates/ironteams/ui/pages/settings_pages.slint",
    "crates/diag/src/lib.rs",
];

/// The old promise, in the words it was written in.
const OLD: &[&str] = &[
    "sends nothing unless",
    "sends no diagnostic data",
    "sends nothing about you",
];

/// The new promise, in every file of [`PROMISE_FILES`].
const NEW: &str = "sends crash reports unless you turn them off";

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The file as one line of text: no `///` or `//!` markers, `&gt;` and `&amp;` decoded, every
/// run of white space one space, lower case.
fn read(rel: &str) -> String {
    let path = repo_root().join(rel);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    text.replace("//!", " ")
        .replace("///", " ")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[test]
fn no_text_says_the_old_promise() {
    for rel in PROMISE_FILES.iter().chain(OTHER_FILES) {
        let text = read(rel);
        for old in OLD {
            assert!(!text.contains(old), "{rel} still says {old:?}");
        }
    }
}

#[test]
fn every_text_says_crash_reports_are_sent_unless_turned_off() {
    for rel in PROMISE_FILES {
        assert!(read(rel).contains(NEW), "{rel} does not say {NEW:?}");
    }
}

/// Every field a crash report can have, from the type that is sent.
fn crash_fields() -> Vec<String> {
    let panic = CrashReport {
        v: 1,
        install: "0123456789abcdef0123456789abcdef".into(),
        app_version: "0.3.0".into(),
        os: "linux".into(),
        arch: "x86_64".into(),
        account_kind: AccountKind::Work,
        kind: Kind::Panic,
        site: Some("crates/ironteams/src/main.rs".into()),
        line: Some(1),
        fatal: Some(true),
        side: None,
        bucket: None,
        trail: Vec::new(),
    };
    let freeze = CrashReport {
        kind: Kind::Freeze,
        site: None,
        line: None,
        fatal: None,
        side: Some(Side::Ui),
        bucket: Some(Bucket::Killed),
        ..panic.clone()
    };
    let mut fields: Vec<String> = [panic, freeze]
        .iter()
        .flat_map(|r| {
            serde_json::to_value(r)
                .unwrap()
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>()
        })
        .collect();
    fields.sort();
    fields.dedup();
    fields
}

#[test]
fn the_privacy_page_lists_every_crash_report_field_its_legal_basis_and_a_contact() {
    let path = repo_root().join("docs/privacy.md");
    let md = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    // The "Crash reports" section, up to the next section of the same level.
    let start = md
        .find("\n## Crash reports")
        .expect("docs/privacy.md has a \"## Crash reports\" section");
    let section = &md[start + 1..];
    let section = section[3..]
        .find("\n## ")
        .map_or(section, |end| &section[..end + 3]);
    let fields = crash_fields();
    assert_eq!(fields.len(), 13, "{fields:?}");
    for field in &fields {
        assert!(
            section.contains(&format!("| `{field}` |")),
            "docs/privacy.md has no row for the crash report field `{field}`"
        );
    }
    assert!(
        md.lines().any(|l| l.trim() == "## Legal basis"),
        "docs/privacy.md has no \"## Legal basis\" section"
    );
    assert!(
        md.lines().any(|l| l.trim_start().starts_with("Contact:")),
        "docs/privacy.md has no \"Contact:\" line"
    );
}
