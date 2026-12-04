//! `ironteams-cli drift export [--to api/baselines]`: turns what the app observed into baselines
//! (docs/designs/api-drift.md, section 5).
//!
//! The app (`backend/drift_store.rs`) keeps one observed file per endpoint and account in
//! `<data_dir>/drift/<account>/observed/<id>.json`. This command merges the files of every
//! account, keeps the endpoints whose registry entry has `export: true` and writes
//! `<dir>/<id>.json` in the baseline format (`always` and kinds, no counts). It reads files only:
//! no sign-in, no network. A file whose shape did not change is left alone, so its
//! `first_observed` stays; the maintainer reviews the diff and commits it.
//!
//! Then it reads every `*.json` baseline in the folder back and writes `<dir>/../openapi.json`
//! (`api/openapi.json` by default) with `teams_proto::openapi`, so the reference is built from the
//! baselines just written and not from the ones embedded in this binary. `scripts/drift-pr.sh`
//! commits both.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use session::Paths;
use teams_proto::drift::{Baseline, Observed, Shape};
use teams_proto::endpoints::Endpoint;
use teams_proto::openapi;
use teams_proto::time::{iso_utc, now_ms};

pub const USAGE: &str =
    "usage: ironteams-cli drift export [--to <dir>]   (default dir: api/baselines)";

const DEFAULT_TO: &str = "api/baselines";

/// What an export did, by endpoint id.
#[derive(Debug, Default, PartialEq, Eq)]
struct Report {
    added: Vec<String>,
    changed: Vec<String>,
    unchanged: Vec<String>,
    /// Observed endpoints that are not exportable (no `export: true`), or files that are not
    /// observed shapes.
    skipped: Vec<String>,
}

pub fn run(paths: &Paths, args: &[String]) -> Result<()> {
    let to = parse(args)?;
    let today = iso_utc(now_ms());
    let report = export(
        &paths.data_dir.join("drift"),
        &to,
        &today[..10],
        &is_exportable,
    )?;
    for (what, ids) in [
        ("added", &report.added),
        ("changed", &report.changed),
        ("unchanged", &report.unchanged),
    ] {
        for id in ids {
            println!("{what:<9} {}", to.join(format!("{id}.json")).display());
        }
    }
    for what in &report.skipped {
        println!("skipped   {what}");
    }
    println!(
        "{} added, {} changed, {} unchanged, {} skipped",
        report.added.len(),
        report.changed.len(),
        report.unchanged.len(),
        report.skipped.len()
    );
    if report.added.is_empty() && report.changed.is_empty() && report.unchanged.is_empty() {
        println!(
            "nothing to export: no observed shape of an endpoint marked `export: true` in \
             {}",
            paths.data_dir.join("drift").display()
        );
    }
    let reference = write_openapi(&to)?;
    println!("openapi   {}", reference.display());
    Ok(())
}

/// Writes `<to>/../openapi.json`, built from the `*.json` baselines in `to`, and returns its path.
/// The text is the one `tests/openapi.rs` compares `api/openapi.json` with.
fn write_openapi(to: &Path) -> Result<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(to)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    let mut baselines = Vec::new();
    for file in &files {
        let bytes = fs::read(file).with_context(|| format!("read {}", file.display()))?;
        let baseline: Baseline = serde_json::from_slice(&bytes)
            .with_context(|| format!("{} is not a baseline", file.display()))?;
        if file.file_stem().and_then(|s| s.to_str()) != Some(baseline.endpoint.as_str()) {
            bail!(
                "{} holds the baseline of {}: the file is named after its endpoint",
                file.display(),
                baseline.endpoint
            );
        }
        baselines.push(baseline);
    }
    let folder = to.parent().unwrap_or(Path::new(""));
    let target = folder.join("openapi.json");
    if !folder.as_os_str().is_empty() {
        fs::create_dir_all(folder).with_context(|| format!("create {}", folder.display()))?;
    }
    fs::write(&target, openapi::render(&baselines))
        .with_context(|| format!("write {}", target.display()))?;
    Ok(target)
}

/// The folder given with `--to`, or the default.
fn parse(args: &[String]) -> Result<PathBuf> {
    if args.first().map(String::as_str) != Some("export") {
        bail!(USAGE);
    }
    match &args[1..] {
        [] => Ok(PathBuf::from(DEFAULT_TO)),
        [flag, dir] if flag == "--to" => Ok(PathBuf::from(dir)),
        _ => bail!(USAGE),
    }
}

/// Whether the registry marks the endpoint `id` as one whose shape may be committed.
fn is_exportable(id: &str) -> bool {
    Endpoint::ALL
        .iter()
        .filter_map(|e| e.spec())
        .any(|s| s.id == id && s.export)
}

/// Merges `<observed_root>/*/observed/*.json` by endpoint and writes the exportable ones to
/// `to`. `today` (`2026-12-10`) is the `first_observed` of a new or changed baseline.
fn export(
    observed_root: &Path,
    to: &Path,
    today: &str,
    exportable: &dyn Fn(&str) -> bool,
) -> Result<Report> {
    let mut report = Report::default();
    let mut merged: BTreeMap<String, Shape> = BTreeMap::new();
    for file in observed_files(observed_root) {
        let parsed = fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Observed>(&bytes).ok());
        match parsed {
            Some(o) => merged.entry(o.endpoint).or_default().merge(&o.shape),
            None => report
                .skipped
                .push(format!("{}: not an observed shape", file.display())),
        }
    }
    for (id, shape) in merged {
        if !exportable(&id) {
            report
                .skipped
                .push(format!("{id}: not marked `export: true`"));
            continue;
        }
        let path = to.join(format!("{id}.json"));
        let first_observed = match fs::read(&path) {
            Ok(bytes) => {
                let old: Baseline = serde_json::from_slice(&bytes)
                    .with_context(|| format!("{} is not a baseline", path.display()))?;
                if old.shape.to_value() == shape.to_value() {
                    report.unchanged.push(id);
                    continue;
                }
                report.changed.push(id.clone());
                today.to_owned()
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                report.added.push(id.clone());
                today.to_owned()
            }
            Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
        };
        fs::create_dir_all(to).with_context(|| format!("create {}", to.display()))?;
        let baseline = Baseline {
            endpoint: id,
            first_observed,
            shape,
        };
        let mut text = serde_json::to_string_pretty(&baseline)?;
        text.push('\n');
        fs::write(&path, text).with_context(|| format!("write {}", path.display()))?;
    }
    Ok(report)
}

/// Every `<root>/<account>/observed/<id>.json`, sorted.
fn observed_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for account in fs::read_dir(root).into_iter().flatten().flatten() {
        let observed = account.path().join("observed");
        for entry in fs::read_dir(observed).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|x| x == "json") {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A folder of its own under the system temp folder, removed when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Scratch {
            static COUNT: AtomicUsize = AtomicUsize::new(0);
            let n = COUNT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("ironteams-drift-test-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn observe(root: &Path, account: &str, id: &str, answers: &[Value]) {
        let mut shape = Shape::default();
        for a in answers {
            shape.merge(&Shape::of(a));
        }
        let dir = root.join(account).join("observed");
        fs::create_dir_all(&dir).unwrap();
        let file = Observed {
            endpoint: id.into(),
            shape,
        };
        fs::write(
            dir.join(format!("{id}.json")),
            serde_json::to_vec(&file).unwrap(),
        )
        .unwrap();
    }

    fn all(id: &str) -> bool {
        id != "presence_get"
    }

    fn read(to: &Path, id: &str) -> Baseline {
        serde_json::from_slice(&fs::read(to.join(format!("{id}.json"))).unwrap()).unwrap()
    }

    #[test]
    fn the_arguments() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            parse(&a(&["export"])).unwrap(),
            PathBuf::from("api/baselines")
        );
        assert_eq!(
            parse(&a(&["export", "--to", "out"])).unwrap(),
            PathBuf::from("out")
        );
        assert!(parse(&a(&[])).is_err());
        assert!(parse(&a(&["export", "--to"])).is_err());
        assert!(parse(&a(&["export", "out"])).is_err());
        assert!(parse(&a(&["import"])).is_err());
    }

    #[test]
    fn the_registry_decides_what_is_exportable() {
        assert!(!is_exportable("no_such_endpoint"));
        let tmp = Scratch::new();
        observe(tmp.path(), "work", "conversation_list", &[json!({"a": 1})]);
        let to = tmp.path().join("out");
        let report = export(tmp.path(), &to, "2026-12-10", &is_exportable).unwrap();
        assert_eq!(report.added.len() + report.skipped.len(), 1);
    }

    #[test]
    fn accounts_are_merged_and_only_exportable_endpoints_are_written() {
        let tmp = Scratch::new();
        let root = tmp.path().join("drift");
        observe(
            &root,
            "work",
            "conversation_list",
            &[json!({"a": 1, "w": "x"})],
        );
        observe(
            &root,
            "personal",
            "conversation_list",
            &[json!({"a": 2, "p": true})],
        );
        observe(&root, "work", "presence_get", &[json!({"x": 1})]);
        let to = tmp.path().join("baselines");

        let report = export(&root, &to, "2026-12-10", &all).unwrap();
        assert_eq!(report.added, ["conversation_list"]);
        assert!(report.changed.is_empty() && report.unchanged.is_empty());
        assert_eq!(report.skipped, ["presence_get: not marked `export: true`"]);
        assert!(!to.join("presence_get.json").exists());

        let b = read(&to, "conversation_list");
        assert_eq!(b.endpoint, "conversation_list");
        assert_eq!(b.first_observed, "2026-12-10");
        // Both accounts' fields: sent by one account only, so not `always`.
        assert!(b.shape.fields["a"].always());
        assert!(!b.shape.fields["w"].always());
        assert!(!b.shape.fields["p"].always());
        // The file holds no counts.
        let text = fs::read_to_string(to.join("conversation_list.json")).unwrap();
        assert!(!text.contains("seen") && !text.contains("present") && text.ends_with("}\n"));
    }

    #[test]
    fn an_unchanged_shape_keeps_its_first_observed_and_a_changed_one_gets_today() {
        let tmp = Scratch::new();
        let root = tmp.path().join("drift");
        let to = tmp.path().join("baselines");
        observe(&root, "work", "conversation_list", &[json!({"a": 1})]);
        export(&root, &to, "2026-12-10", &all).unwrap();
        let first = fs::read_to_string(to.join("conversation_list.json")).unwrap();

        // The same shape seen again, with other counts: the file is not touched.
        observe(
            &root,
            "work",
            "conversation_list",
            &[json!({"a": 5}), json!({"a": 6})],
        );
        let report = export(&root, &to, "2026-12-20", &all).unwrap();
        assert_eq!(report.unchanged, ["conversation_list"]);
        assert!(report.added.is_empty() && report.changed.is_empty());
        assert_eq!(
            fs::read_to_string(to.join("conversation_list.json")).unwrap(),
            first
        );

        // A new field: changed, with the new date.
        observe(
            &root,
            "work",
            "conversation_list",
            &[json!({"a": 1, "b": null})],
        );
        let report = export(&root, &to, "2026-12-30", &all).unwrap();
        assert_eq!(report.changed, ["conversation_list"]);
        let b = read(&to, "conversation_list");
        assert_eq!(b.first_observed, "2026-12-30");
        assert!(b.shape.fields.contains_key("b"));
    }

    #[test]
    fn a_file_that_is_not_an_observed_shape_is_reported_not_fatal() {
        let tmp = Scratch::new();
        let root = tmp.path().join("drift");
        observe(&root, "work", "conversation_list", &[json!({"a": 1})]);
        fs::write(root.join("work/observed/broken.json"), "nope").unwrap();
        // Not an observed file: another folder and another extension.
        fs::write(root.join("work/events.jsonl"), "{}\n").unwrap();
        fs::write(root.join("work/observed/x.json.tmp"), "{}").unwrap();
        let report = export(&root, &tmp.path().join("b"), "2026-12-10", &all).unwrap();
        assert_eq!(report.added, ["conversation_list"]);
        assert_eq!(report.skipped.len(), 1);
        assert!(
            report.skipped[0].contains("broken.json"),
            "{:?}",
            report.skipped
        );
    }

    #[test]
    fn no_drift_folder_exports_nothing() {
        let tmp = Scratch::new();
        let report = export(
            &tmp.path().join("none"),
            &tmp.path().join("b"),
            "2026-12-10",
            &all,
        );
        assert_eq!(report.unwrap(), Report::default());
        assert!(!tmp.path().join("b").exists());
    }

    #[test]
    fn the_reference_is_built_from_the_baseline_files_next_to_it() {
        let tmp = Scratch::new();
        let root = tmp.path().join("drift");
        let to = tmp.path().join("api").join("baselines");
        observe(&root, "work", "conversation_list", &[json!({"a": 1})]);
        export(&root, &to, "2026-12-10", &all).unwrap();
        // Not a baseline file: another extension is left alone.
        fs::write(to.join("notes.txt"), "not json").unwrap();

        let written = write_openapi(&to).unwrap();
        assert_eq!(written, tmp.path().join("api").join("openapi.json"));
        let text = fs::read_to_string(&written).unwrap();
        assert!(text.ends_with("}\n"));
        assert_eq!(text, openapi::render(&[read(&to, "conversation_list")]));
        let doc: Value = serde_json::from_str(&text).unwrap();
        let op = &doc["paths"]["/v1/users/ME/conversations"]["get"];
        assert_eq!(op["x-observed"], json!(true));
        assert_eq!(op["x-first-observed"], "2026-12-10");
        // An endpoint without a baseline file stays unobserved, whatever this binary embeds.
        let other = &doc["paths"]["/v1/users/ME/conversations/{conversation}/messages"]["get"];
        assert_eq!(other["x-observed"], json!(false));
    }

    #[test]
    fn no_baselines_still_give_a_reference() {
        let tmp = Scratch::new();
        let to = tmp.path().join("baselines");
        let written = write_openapi(&to).unwrap();
        assert_eq!(written, tmp.path().join("openapi.json"));
        assert_eq!(fs::read_to_string(written).unwrap(), openapi::render(&[]));
    }

    #[test]
    fn a_baseline_file_that_is_wrong_stops_the_reference() {
        let tmp = Scratch::new();
        let to = tmp.path().join("baselines");
        fs::create_dir_all(&to).unwrap();
        fs::write(to.join("conversation_list.json"), "nope").unwrap();
        let e = write_openapi(&to).unwrap_err().to_string();
        assert!(e.contains("is not a baseline"), "{e}");

        // A baseline under another endpoint's name.
        let root = tmp.path().join("drift");
        observe(&root, "work", "conversation_list", &[json!({"a": 1})]);
        let other = tmp.path().join("other");
        export(&root, &other, "2026-12-10", &all).unwrap();
        fs::rename(
            other.join("conversation_list.json"),
            other.join("message_list.json"),
        )
        .unwrap();
        let e = write_openapi(&other).unwrap_err().to_string();
        assert!(e.contains("named after its endpoint"), "{e}");
    }
}
