//! Keeps what API drift detection finds on disk (docs/designs/api-drift.md, section 4).
//!
//! `teams_proto::drift` compares every parsed answer with the committed baselines and merges its
//! shape in memory; it writes no files. This module installs the sink that gets each counted
//! difference and saves the shapes, per account, because the app runs one process per account
//! window and they share `<data_dir>`:
//!
//! - `<data_dir>/drift/<account>/events.jsonl`: one JSON object per counted difference (`ts`,
//!   `endpoint`, `kind`, `path`, `change`, `account_kind`), appended as whole lines. Past 1 MiB
//!   the file becomes `events.jsonl.1` (replacing an older one). Mode 0600 on unix.
//! - `<data_dir>/drift/<account>/observed/<endpoint id>.json`: the merged shape with raw counts
//!   ([`Observed`]), written every 10 minutes and at exit. `ironteams-cli drift export` merges
//!   these files of every account into the committed baselines.
//!
//! The sink also hands each difference to `reports::sender`, which sends a problem report when
//! the user turned that on (Settings > Privacy).
//!
//! No value from an answer is ever written: an event holds the endpoint id, the kind, a path and
//! the change; a shape holds field names and value kinds.
//!
//! `IRONTEAMS_DRIFT=off` turns drift detection off for the process.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use serde_json::json;
use teams_proto::drift::{self, DriftEvent, Observed, Shape};
use teams_proto::endpoints::Endpoint;
use teams_proto::time::{iso_utc, now_ms};

use super::reports;
use super::util::private_open_options;

const EVENTS: &str = "events.jsonl";
const EVENTS_OLD: &str = "events.jsonl.1";
/// `events.jsonl` is renamed once it is larger than this.
const MAX_EVENTS_BYTES: u64 = 1 << 20;
/// How often the observed shapes are saved while the app runs.
const SAVE_EVERY: Duration = Duration::from_secs(10 * 60);
/// How many of the newest events the diagnostics section shows per account.
const BUNDLE_EVENTS: usize = 40;
/// A line longer than this is not one of ours.
const MAX_LINE_BYTES: usize = 2000;

/// The files of one account's drift folder.
struct Store {
    dir: PathBuf,
    /// `work` or `personal`.
    account_kind: &'static str,
    max_events_bytes: u64,
    /// One writer at a time, so a rotation cannot cut between two appends.
    events: Mutex<()>,
    /// What each observed file held before this process wrote it, by endpoint id.
    /// `drift::snapshot()` is everything this process saw since it started, so each save is
    /// "what the file held at the start, merged with the snapshot", never "the file merged with
    /// the snapshot" (that would count the earlier answers again at every save).
    bases: Mutex<HashMap<String, Shape>>,
}

static STORE: OnceLock<Store> = OnceLock::new();

/// Whether `IRONTEAMS_DRIFT` leaves detection on: only `off` turns it off.
fn wanted(value: Option<&str>) -> bool {
    !value.is_some_and(|v| v.trim().eq_ignore_ascii_case("off"))
}

/// Starts drift detection for the account this process runs: reads `IRONTEAMS_DRIFT` (`off`
/// disables it), installs the sink and saves the observed shapes every 10 minutes. Call it once
/// the account is signed in, from inside the tokio runtime. [`save_now`] writes the rest at exit.
pub fn start(data_dir: &Path, account: &str, account_kind: &'static str) {
    if !wanted(compat::var("IRONTEAMS_DRIFT").ok().as_deref()) {
        drift::set_enabled(false);
        tracing::info!("drift: off (IRONTEAMS_DRIFT=off)");
        return;
    }
    drift::set_enabled(true);
    let dir = data_dir.join("drift").join(dir_name(account));
    if STORE.set(Store::new(dir, account_kind)).is_err() {
        return;
    }
    reports::sender::init(data_dir, &dir_name(account));
    drift::set_sink(Box::new(|event| {
        if let Some(store) = STORE.get() {
            store.append(event, &iso_utc(now_ms()));
            // Only when the user turned problem reports on; it starts a task and returns.
            reports::sender::on_drift(event, store.account_kind);
        }
    }));
    tokio::spawn(async {
        loop {
            tokio::time::sleep(SAVE_EVERY).await;
            // Files and a lock: not on a runtime thread.
            let _ = tokio::task::spawn_blocking(save_now).await;
        }
    });
}

/// Saves the observed shapes now (a blocking call). Does nothing when [`start`] did not run or
/// drift is off.
pub fn save_now() {
    if let Some(store) = STORE.get() {
        store.save(drift::snapshot());
    }
}

/// The folder name of an account label: its letters, digits, `.`, `_` and `-`, anything else
/// `_`, never empty and never only dots.
pub(crate) fn dir_name(label: &str) -> String {
    let name: String = label
        .chars()
        .take(64)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if name.chars().all(|c| c == '.') {
        "default".into()
    } else {
        name
    }
}

/// The JSON line of one event, with its newline.
fn event_line(event: &DriftEvent, ts: &str, account_kind: &str) -> String {
    let mut line = json!({
        "ts": ts,
        "endpoint": event.endpoint,
        "kind": event.kind.as_str(),
        "path": event.path,
        "change": event.change.to_string(),
        "account_kind": account_kind,
    })
    .to_string();
    line.push('\n');
    line
}

impl Store {
    fn new(dir: PathBuf, account_kind: &'static str) -> Store {
        Store {
            dir,
            account_kind,
            max_events_bytes: MAX_EVENTS_BYTES,
            events: Mutex::new(()),
            bases: Mutex::new(HashMap::new()),
        }
    }

    /// Appends one event line, rotating first when the file is over the limit. A failure is
    /// logged and dropped: the request that found the difference must not fail for it.
    fn append(&self, event: &DriftEvent, ts: &str) {
        let line = event_line(event, ts, self.account_kind);
        let _one_writer = self.events.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(err) = self.write_line(&line) {
            tracing::warn!(%err, "drift: could not write an event");
        }
    }

    fn write_line(&self, line: &str) -> std::io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(EVENTS);
        if fs::metadata(&path).is_ok_and(|m| m.len() > self.max_events_bytes) {
            let old = self.dir.join(EVENTS_OLD);
            // A rename does not replace an existing file on every platform.
            let _ = fs::remove_file(&old);
            fs::rename(&path, &old)?;
        }
        private_open_options()
            .append(true)
            .create(true)
            .open(&path)?
            .write_all(line.as_bytes())
    }

    /// Writes `observed/<id>.json` for each shape: the shape the file held when this process
    /// first wrote it, merged with `shapes` (see [`Store::bases`]).
    fn save(&self, shapes: Vec<(Endpoint, Shape)>) {
        if shapes.is_empty() {
            return;
        }
        let dir = self.dir.join("observed");
        if let Err(err) = fs::create_dir_all(&dir) {
            tracing::warn!(%err, "drift: could not create the observed folder");
            return;
        }
        let mut bases = self.bases.lock().unwrap_or_else(PoisonError::into_inner);
        for (endpoint, shape) in shapes {
            let id = endpoint.label();
            let path = dir.join(format!("{id}.json"));
            let base = bases
                .entry(id.to_owned())
                .or_insert_with(|| read_observed(&path, id));
            let mut merged = base.clone();
            merged.merge(&shape);
            let observed = Observed {
                endpoint: id.to_owned(),
                shape: merged,
            };
            if let Err(err) = write_observed(&path, &observed) {
                tracing::warn!(%err, endpoint = id, "drift: could not save the observed shape");
            }
        }
    }
}

/// The shape an observed file holds; empty when there is no file or it is not ours.
fn read_observed(path: &Path, id: &str) -> Shape {
    let Ok(bytes) = fs::read(path) else {
        return Shape::default();
    };
    match serde_json::from_slice::<Observed>(&bytes) {
        Ok(o) if o.endpoint == id => o.shape,
        _ => {
            tracing::warn!(
                endpoint = id,
                "drift: an observed file is not readable, replacing it"
            );
            Shape::default()
        }
    }
}

/// Writes the file whole through a temporary one, so a reader never sees half of it.
fn write_observed(path: &Path, observed: &Observed) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec(observed).map_err(std::io::Error::other)?;
    private_open_options()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)?
        .write_all(&bytes)?;
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// The `drift.txt` section of the diagnostics bundle: per account folder, how many events there
/// are, the newest ones and the endpoints with an observed shape. It reads the files, so it works
/// in the separate `--report-problem` process.
pub fn bundle_text(data_dir: &Path) -> String {
    let mut accounts: Vec<PathBuf> = fs::read_dir(data_dir.join("drift"))
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default();
    accounts.sort();
    if accounts.is_empty() {
        return "no drift data: nothing was recorded yet, or IRONTEAMS_DRIFT=off\n".into();
    }
    let mut out = String::new();
    for dir in accounts {
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push_str(&format!("account {name}\n"));
        let older = event_lines(&dir.join(EVENTS_OLD));
        let current = event_lines(&dir.join(EVENTS));
        out.push_str(&format!(
            "events: {} ({EVENTS} {}, {EVENTS_OLD} {})\n",
            older.len() + current.len(),
            current.len(),
            older.len()
        ));
        let all: Vec<&String> = older.iter().chain(&current).collect();
        for line in &all[all.len().saturating_sub(BUNDLE_EVENTS)..] {
            out.push_str(line);
            out.push('\n');
        }
        let ids = observed_ids(&dir.join("observed"));
        if ids.is_empty() {
            out.push_str("observed endpoints: none\n");
        } else {
            out.push_str(&format!(
                "observed endpoints ({}): {}\n",
                ids.len(),
                ids.join(", ")
            ));
        }
        out.push('\n');
    }
    out
}

/// The event lines of a file, oldest first: the lines that are JSON objects of a sane length (a
/// line torn by a crash is skipped).
fn event_lines(path: &Path) -> Vec<String> {
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    String::from_utf8_lossy(&bytes)
        .lines()
        .filter(|l| l.len() <= MAX_LINE_BYTES)
        .filter(|l| serde_json::from_str::<serde_json::Value>(l).is_ok_and(|v| v.is_object()))
        .map(str::to_owned)
        .collect()
}

/// The endpoint ids that have an observed file, sorted.
fn observed_ids(dir: &Path) -> Vec<String> {
    let mut ids: Vec<String> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "json"))
                .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use teams_proto::drift::{Change, Kind, Kinds, ValueKind};

    fn event(path: &str, change: Change) -> DriftEvent {
        DriftEvent {
            endpoint: "conversation_list",
            kind: Kind::Breaking,
            path: path.into(),
            change,
        }
    }

    fn store(dir: &Path) -> Store {
        Store::new(dir.join("drift").join("work"), "work")
    }

    fn observed_file(dir: &Path, id: &str) -> Observed {
        let path = dir.join("drift/work/observed").join(format!("{id}.json"));
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    #[test]
    fn only_off_turns_drift_off() {
        assert!(!wanted(Some("off")));
        assert!(!wanted(Some(" OFF ")));
        assert!(wanted(None));
        assert!(wanted(Some("on")));
        assert!(wanted(Some("")));
        assert!(wanted(Some("offline")));
    }

    #[test]
    fn an_account_label_is_one_plain_folder_name() {
        assert_eq!(dir_name("work"), "work");
        assert_eq!(dir_name("me.2_x-y"), "me.2_x-y");
        assert_eq!(dir_name("../etc"), ".._etc");
        assert_eq!(dir_name("a/b\\c d"), "a_b_c_d");
        assert_eq!(dir_name(""), "default");
        assert_eq!(dir_name(".."), "default");
        assert_eq!(dir_name(&"a".repeat(100)).len(), 64);
    }

    #[test]
    fn an_event_line_has_the_six_fields_and_no_value() {
        let e = event(
            "conversations[].lastMessage",
            Change::KindChanged {
                from: Kinds::of(&[ValueKind::String]),
                to: Kinds::of(&[ValueKind::Number]),
            },
        );
        let line = event_line(&e, "2026-12-10T08:00:00Z", "personal");
        assert!(line.ends_with('\n') && line.matches('\n').count() == 1);
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(
            v,
            json!({
                "ts": "2026-12-10T08:00:00Z",
                "endpoint": "conversation_list",
                "kind": "breaking",
                "path": "conversations[].lastMessage",
                "change": "kind_changed from=string to=number",
                "account_kind": "personal",
            })
        );
    }

    #[test]
    fn events_are_appended_as_lines_and_rotated_past_the_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let mut s = store(tmp.path());
        s.max_events_bytes = 400;
        let dir = tmp.path().join("drift/work");
        for i in 0..20 {
            s.append(
                &event(&format!("a{i}"), Change::Missing),
                "2026-12-10T08:00:00Z",
            );
        }
        let current = fs::read_to_string(dir.join(EVENTS)).unwrap();
        let old = fs::read_to_string(dir.join(EVENTS_OLD)).unwrap();
        // Whole lines in both files, none lost, the newest one in the current file.
        for l in current.lines().chain(old.lines()) {
            assert!(serde_json::from_str::<Value>(l).unwrap().is_object(), "{l}");
        }
        assert!(current.contains("\"a19\""));
        assert!(old.lines().count() > 0 && current.lines().count() > 0);
        assert!(current.len() as u64 <= 400 + 200);
        // The next rotation replaces the old file, it does not keep a third one.
        for i in 20..60 {
            s.append(
                &event(&format!("a{i}"), Change::Missing),
                "2026-12-10T08:00:00Z",
            );
        }
        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");
    }

    #[cfg(unix)]
    #[test]
    fn the_files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let s = store(tmp.path());
        s.append(&event("a", Change::Added), "2026-12-10T08:00:00Z");
        let shape = Shape::of(&json!({"a": 1}));
        s.save(vec![(Endpoint::ConversationList, shape)]);
        for rel in ["events.jsonl", "observed/conversation_list.json"] {
            let mode = fs::metadata(tmp.path().join("drift/work").join(rel))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "{rel}");
        }
    }

    #[test]
    fn a_save_merges_the_snapshot_into_what_the_file_held_without_counting_twice() {
        let tmp = tempfile::tempdir().unwrap();
        // An earlier session left a file.
        let s1 = Shape::of(&json!({"a": 1}));
        let first = store(tmp.path());
        first.save(vec![(Endpoint::ConversationList, s1.clone())]);
        let earlier = observed_file(tmp.path(), "conversation_list").shape;
        assert_eq!(earlier, s1);

        // A new process: its snapshot is cumulative, saved twice.
        let process = store(tmp.path());
        let mut snap = Shape::of(&json!({"a": 2, "b": "x"}));
        process.save(vec![(Endpoint::ConversationList, snap.clone())]);
        snap.merge(&Shape::of(&json!({"a": 3})));
        process.save(vec![(Endpoint::ConversationList, snap.clone())]);

        let mut expected = earlier.clone();
        expected.merge(&snap);
        let saved = observed_file(tmp.path(), "conversation_list");
        assert_eq!(saved.endpoint, "conversation_list");
        assert_eq!(saved.shape, expected);
        // Two answers of this process plus the one before: three objects (saving the cumulative
        // snapshot twice onto the file would have made four).
        assert_eq!(saved.shape.objects, 3);
        assert_eq!(saved.shape.fields["a"].present, 3);
        assert_eq!(saved.shape.fields["b"].present, 1);
        assert_eq!(saved.shape.fields["b"].seen, 3);
        // No temporary file is left behind.
        let left: Vec<_> = fs::read_dir(tmp.path().join("drift/work/observed"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left.len(), 1, "{left:?}");
    }

    #[test]
    fn a_file_that_is_not_an_observed_shape_is_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("drift/work/observed");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("conversation_list.json"), "not json").unwrap();
        let s = store(tmp.path());
        let shape = Shape::of(&json!({"a": 1}));
        s.save(vec![(Endpoint::ConversationList, shape.clone())]);
        assert_eq!(observed_file(tmp.path(), "conversation_list").shape, shape);
    }

    #[test]
    fn the_bundle_text_reads_the_files_of_every_account() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(bundle_text(tmp.path()).starts_with("no drift data"));

        let s = store(tmp.path());
        s.append(&event("a.b", Change::Missing), "2026-12-10T08:00:00Z");
        s.save(vec![
            (Endpoint::ConversationList, Shape::of(&json!({"a": 1}))),
            (Endpoint::PresenceGet, Shape::of(&json!({"b": 1}))),
        ]);
        let other = Store::new(tmp.path().join("drift").join("personal"), "personal");
        other.append(&event("c", Change::Added), "2026-12-10T09:00:00Z");
        // A line cut by a crash is skipped.
        let events = tmp.path().join("drift/personal").join(EVENTS);
        let mut text = fs::read_to_string(&events).unwrap();
        text.push_str("{\"ts\":\"2026-12-1");
        fs::write(&events, text).unwrap();

        let text = bundle_text(tmp.path());
        assert!(text.contains("account personal\nevents: 1 "), "{text}");
        assert!(text.contains("account work\nevents: 1 "), "{text}");
        assert!(text.contains("\"path\":\"a.b\""), "{text}");
        assert!(text.contains("\"path\":\"c\""), "{text}");
        assert!(
            text.contains("observed endpoints (2): conversation_list, presence_get"),
            "{text}"
        );
        assert!(text.contains("observed endpoints: none"), "{text}");
        assert!(text.find("account personal") < text.find("account work"));
    }

    #[test]
    fn the_bundle_text_shows_only_the_newest_events() {
        let tmp = tempfile::tempdir().unwrap();
        let s = store(tmp.path());
        for i in 0..(BUNDLE_EVENTS + 5) {
            s.append(
                &event(&format!("p{i}"), Change::Missing),
                "2026-12-10T08:00:00Z",
            );
        }
        let text = bundle_text(tmp.path());
        assert!(
            text.contains(&format!("events: {} ", BUNDLE_EVENTS + 5)),
            "{text}"
        );
        assert!(!text.contains("\"p0\"") && text.contains(&format!("\"p{}\"", BUNDLE_EVENTS + 4)));
    }
}
