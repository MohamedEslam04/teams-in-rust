//! The local record of problem and crash reports: what was sent, when, and what came back.
//!
//! Two files per account window, in `<data_dir>/reports/<account>/` (the folder named as
//! `drift_store` names its account folder): `sent.jsonl` for problem (API drift) reports and
//! `crash.jsonl` for crash reports. One line per report:
//! `{"sent_at":"<ISO UTC>","status":<HTTP code or "not_sent">,"report":<exact JSON as sent>}`.
//! Each line is written in one append call (mode 0600), and past 1 MiB the file becomes
//! `<file>.1`, like `drift_store`'s events. Which kind of report a line holds follows from the
//! file it is in ([`SentReport`]).
//!
//! The app runs one process per account window, so normally one process writes a file; the
//! writer's lock keeps its own threads apart. Should two processes ever share a file, a line is
//! still never cut in two (one append call each), and the worst a rotation race costs is the
//! older history.
//!
//! "Reports sent" (Settings > Privacy) reads every account's files with [`read_all`].

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::Serialize;
use serde_json::{Value, json};

use super::crash::report::CrashReport;
use super::report::ProblemReport;
use crate::backend::util::private_open_options;

/// The record of problem (API drift) reports.
pub const FILE: &str = "sent.jsonl";
/// The record of crash reports.
pub const CRASH_FILE: &str = "crash.jsonl";
/// `sent.jsonl` is renamed once it is larger than this.
const MAX_BYTES: u64 = 1 << 20;
/// A line longer than this is not one of ours (a report is at most 4 KiB).
const MAX_LINE_BYTES: usize = 8 * 1024;
/// How many entries "Reports sent" shows.
pub const SHOWN: usize = 200;
/// The `status` of a report that never got an answer.
const NOT_SENT: &str = "not_sent";

/// What happened to a report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The Worker answered with this HTTP code.
    Http(u16),
    /// Every attempt failed (no answer, 5xx or 429).
    NotSent,
}

impl Status {
    /// Whether the Worker took the report (2xx).
    pub fn delivered(self) -> bool {
        matches!(self, Status::Http(c) if (200..300).contains(&c))
    }

    /// The text for the screen: the code, or `not_sent`.
    pub fn text(self) -> String {
        match self {
            Status::Http(c) => c.to_string(),
            Status::NotSent => NOT_SENT.to_owned(),
        }
    }

    fn to_json(self) -> Value {
        match self {
            Status::Http(c) => json!(c),
            Status::NotSent => json!(NOT_SENT),
        }
    }

    fn from_json(v: &Value) -> Option<Status> {
        match v {
            Value::Number(n) => n
                .as_u64()
                .and_then(|c| u16::try_from(c).ok())
                .map(Status::Http),
            Value::String(s) if s == NOT_SENT => Some(Status::NotSent),
            _ => None,
        }
    }
}

/// A report as it was sent: which kind follows from the file it was read from. It serialises
/// as the report itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum SentReport {
    Drift(ProblemReport),
    Crash(CrashReport),
}

/// One line of a record. Written with the report type of its file; read back as a
/// [`SentReport`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry<R = SentReport> {
    /// ISO UTC, `2026-12-10T08:00:00Z`.
    pub sent_at: String,
    pub status: Status,
    pub report: R,
}

impl<R: Serialize> Entry<R> {
    /// The line, without its newline.
    fn to_line(&self) -> String {
        json!({
            "sent_at": self.sent_at,
            "status": self.status.to_json(),
            "report": self.report,
        })
        .to_string()
    }
}

impl Entry {
    /// Reads a line of the file `file`; `None` for anything that is not an entry of ours (a
    /// line torn by a crash, a report of the other kind).
    fn from_line(line: &str, file: &str) -> Option<Entry> {
        if line.len() > MAX_LINE_BYTES {
            return None;
        }
        let v: Value = serde_json::from_str(line).ok()?;
        let obj = v.as_object()?;
        let report = obj.get("report")?.clone();
        let report = if file == CRASH_FILE {
            SentReport::Crash(serde_json::from_value(report).ok()?)
        } else {
            SentReport::Drift(serde_json::from_value(report).ok()?)
        };
        Some(Entry {
            sent_at: obj.get("sent_at")?.as_str()?.to_owned(),
            status: Status::from_json(obj.get("status")?)?,
            report,
        })
    }
}

/// The writer of one record file of one account.
pub struct SentLog {
    dir: PathBuf,
    /// [`FILE`] or [`CRASH_FILE`].
    file: &'static str,
    max_bytes: u64,
    /// One writer at a time, so a rotation cannot cut between two appends.
    lock: Mutex<()>,
}

impl SentLog {
    /// The problem report record of `account_dir` (a folder name as `drift_store::dir_name`
    /// makes it) under `<data_dir>/reports`.
    pub fn new(data_dir: &Path, account_dir: &str) -> SentLog {
        SentLog::with_file(data_dir, account_dir, FILE)
    }

    /// The record `file` ([`FILE`] or [`CRASH_FILE`]) of `account_dir`.
    pub fn with_file(data_dir: &Path, account_dir: &str, file: &'static str) -> SentLog {
        SentLog {
            dir: data_dir.join("reports").join(account_dir),
            file,
            max_bytes: MAX_BYTES,
            lock: Mutex::new(()),
        }
    }

    /// Appends one entry, rotating first when the file is over the limit. A failure is logged
    /// and dropped: a report must not fail for its record.
    pub fn append<R: Serialize>(&self, entry: &Entry<R>) {
        let mut line = entry.to_line();
        line.push('\n');
        let _one_writer = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(err) = self.write_line(&line) {
            tracing::warn!(%err, "reports: could not write the record");
        }
    }

    fn write_line(&self, line: &str) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(self.file);
        if fs::metadata(&path).is_ok_and(|m| m.len() > self.max_bytes) {
            let old = self.dir.join(old_name(self.file));
            // A rename does not replace an existing file on every platform.
            let _ = fs::remove_file(&old);
            // Another process may have rotated just now: then there is nothing left to move.
            let _ = fs::rename(&path, &old);
        }
        private_open_options()
            .append(true)
            .create(true)
            .open(&path)?
            .write_all(line.as_bytes())
    }
}

/// The rotated name of a record file: `sent.jsonl.1`.
fn old_name(file: &str) -> String {
    format!("{file}.1")
}

/// The entries of the record `file` in `dir` (its rotated file first), oldest first; lines that
/// are not ours are skipped.
fn read_file(dir: &Path, file: &str) -> Vec<Entry> {
    let mut entries = Vec::new();
    for path in [dir.join(old_name(file)), dir.join(file)] {
        let Ok(bytes) = fs::read(path) else {
            continue;
        };
        entries.extend(
            String::from_utf8_lossy(&bytes)
                .lines()
                .filter_map(|l| Entry::from_line(l, file)),
        );
    }
    entries
}

/// The newest [`SHOWN`] entries of every `reports/*/sent.jsonl` and `reports/*/crash.jsonl`
/// (and their `.1`), newest first. Reads files: not for a runtime thread.
pub fn read_all(data_dir: &Path) -> Vec<Entry> {
    let mut all = Vec::new();
    if let Ok(entries) = fs::read_dir(data_dir.join("reports")) {
        for dir in entries.filter_map(Result::ok).map(|e| e.path()) {
            if dir.is_dir() {
                all.extend(read_file(&dir, FILE));
                all.extend(read_file(&dir, CRASH_FILE));
            }
        }
    }
    // ISO UTC times sort as text; the sort is stable, so equal times keep their file order.
    all.sort_by(|a, b| b.sent_at.cmp(&a.sent_at));
    all.truncate(SHOWN);
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(path: &str) -> ProblemReport {
        ProblemReport {
            v: 1,
            install: "0123456789abcdef0123456789abcdef".into(),
            app_version: "0.2.7".into(),
            os: "linux".into(),
            account_kind: "work".into(),
            endpoint: "conversation_list".into(),
            path: path.into(),
            change: "missing".into(),
            from: None,
            to: None,
        }
    }

    fn entry(at: &str, status: Status, path: &str) -> Entry {
        Entry {
            sent_at: at.into(),
            status,
            report: SentReport::Drift(report(path)),
        }
    }

    /// The drift path of an entry, `crash` for a crash report.
    fn path_of(e: &Entry) -> &str {
        match &e.report {
            SentReport::Drift(r) => &r.path,
            SentReport::Crash(_) => "crash",
        }
    }

    #[test]
    fn a_line_has_the_time_the_status_and_the_report_as_sent() {
        let e = entry("2026-12-10T08:00:00Z", Status::Http(202), "a.b");
        let v: Value = serde_json::from_str(&e.to_line()).unwrap();
        assert_eq!(v["sent_at"], "2026-12-10T08:00:00Z");
        assert_eq!(v["status"], 202);
        assert_eq!(v["report"], serde_json::to_value(&e.report).unwrap());
        let n = entry("2026-12-10T08:00:00Z", Status::NotSent, "a.b");
        let v: Value = serde_json::from_str(&n.to_line()).unwrap();
        assert_eq!(v["status"], "not_sent");
        assert_eq!(Entry::from_line(&e.to_line(), FILE), Some(e));
        assert_eq!(Entry::from_line(&n.to_line(), FILE), Some(n));
    }

    #[test]
    fn only_a_2xx_is_delivered() {
        assert!(Status::Http(202).delivered());
        for s in [Status::Http(400), Status::Http(403), Status::NotSent] {
            assert!(!s.delivered(), "{s:?}");
        }
        assert_eq!(Status::Http(400).text(), "400");
        assert_eq!(Status::NotSent.text(), "not_sent");
    }

    #[test]
    fn lines_that_are_not_ours_are_skipped() {
        let good = entry("2026-12-10T08:00:00Z", Status::Http(202), "a").to_line();
        let extra_field = good.replace("\"v\":1", "\"v\":1,\"text\":\"hi\"");
        let too_long = "x".repeat(MAX_LINE_BYTES + 1);
        for bad in [
            "",
            "{",
            "[]",
            r#"{"sent_at":"x","status":202}"#,
            r#"{"sent_at":"x","status":"maybe","report":{}}"#,
            r#"{"sent_at":"x","status":99999,"report":{}}"#,
            // A report with a field the type does not have.
            extra_field.as_str(),
            too_long.as_str(),
        ] {
            assert_eq!(Entry::from_line(bad, FILE), None, "{bad:.60}");
        }
    }

    #[test]
    fn entries_are_appended_as_lines_and_read_back_newest_first() {
        let tmp = tempfile::tempdir().unwrap();
        let log = SentLog::new(tmp.path(), "work");
        log.append(&entry("2026-12-10T08:00:00Z", Status::Http(202), "a"));
        log.append(&entry("2026-12-10T09:00:00Z", Status::NotSent, "b"));
        let other = SentLog::new(tmp.path(), "personal");
        other.append(&entry("2026-12-10T08:30:00Z", Status::Http(400), "c"));
        let got = read_all(tmp.path());
        let paths: Vec<&str> = got.iter().map(path_of).collect();
        assert_eq!(paths, ["b", "c", "a"]);
        assert_eq!(got[0].status, Status::NotSent);
        // The install id file sits next to the account folders and is not one of them.
        fs::write(tmp.path().join("reports/install-id-2026-12"), "x").unwrap();
        assert_eq!(read_all(tmp.path()).len(), 3);
    }

    #[test]
    fn crash_reports_have_their_own_file_and_are_read_with_the_others() {
        use super::super::crash::report::{AccountKind, PendingReport};
        let tmp = tempfile::tempdir().unwrap();
        let crash = PendingReport::panic("1-2", AccountKind::Work, "crates/a/src/b.rs", 3)
            .to_report("0123456789abcdef0123456789abcdef", false);
        SentLog::with_file(tmp.path(), "work", CRASH_FILE).append(&Entry {
            sent_at: "2026-12-10T09:00:00Z".into(),
            status: Status::Http(202),
            report: crash.clone(),
        });
        SentLog::new(tmp.path(), "work").append(&entry(
            "2026-12-10T08:00:00Z",
            Status::Http(202),
            "a",
        ));
        let dir = tmp.path().join("reports/work");
        assert!(dir.join(CRASH_FILE).exists() && dir.join(FILE).exists());
        let got = read_all(tmp.path());
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].report, SentReport::Crash(crash.clone()));
        assert_eq!(path_of(&got[1]), "a");
        // The report serialises as itself, for "Reports sent".
        assert_eq!(
            serde_json::to_value(&got[0].report).unwrap(),
            serde_json::to_value(&crash).unwrap()
        );
        // A line of the other kind in a file is not ours.
        let drift_line = entry("2026-12-10T08:00:00Z", Status::Http(202), "a").to_line();
        assert_eq!(Entry::from_line(&drift_line, CRASH_FILE), None);
        let crash_line = got[0].to_line();
        assert_eq!(Entry::from_line(&crash_line, FILE), None);
    }

    #[test]
    fn nothing_recorded_reads_as_empty_and_a_torn_line_is_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(read_all(tmp.path()).is_empty());
        let log = SentLog::new(tmp.path(), "work");
        log.append(&entry("2026-12-10T08:00:00Z", Status::Http(202), "a"));
        let file = tmp.path().join("reports/work").join(FILE);
        let mut text = fs::read_to_string(&file).unwrap();
        text.push_str("{\"sent_at\":\"2026-12-1");
        fs::write(&file, text).unwrap();
        assert_eq!(read_all(tmp.path()).len(), 1);
    }

    #[test]
    fn only_the_newest_entries_are_shown() {
        let tmp = tempfile::tempdir().unwrap();
        let log = SentLog::new(tmp.path(), "work");
        for i in 0..(SHOWN + 5) {
            log.append(&entry(
                &format!("2026-12-10T08:{:02}:{:02}Z", i / 60, i % 60),
                Status::Http(202),
                &format!("p{i}"),
            ));
        }
        let got = read_all(tmp.path());
        assert_eq!(got.len(), SHOWN);
        assert_eq!(path_of(&got[0]), format!("p{}", SHOWN + 4));
    }

    #[test]
    fn the_file_is_rotated_past_the_limit_without_losing_or_cutting_a_line() {
        let tmp = tempfile::tempdir().unwrap();
        let mut log = SentLog::new(tmp.path(), "work");
        log.max_bytes = 600;
        let dir = tmp.path().join("reports/work");
        for i in 0..20 {
            log.append(&entry(
                "2026-12-10T08:00:00Z",
                Status::Http(202),
                &format!("a{i}"),
            ));
        }
        let current = fs::read_to_string(dir.join(FILE)).unwrap();
        let old = fs::read_to_string(dir.join(old_name(FILE))).unwrap();
        for l in current.lines().chain(old.lines()) {
            assert!(Entry::from_line(l, FILE).is_some(), "{l}");
        }
        assert!(current.contains("\"a19\"") && old.lines().count() > 0);
        assert!(current.len() as u64 <= 600 + 600);
        // The next rotation replaces the old file; there is never a third one.
        for i in 20..60 {
            log.append(&entry(
                "2026-12-10T08:00:00Z",
                Status::Http(202),
                &format!("a{i}"),
            ));
        }
        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");
    }

    #[test]
    fn writers_in_several_threads_never_cut_a_line() {
        let tmp = tempfile::tempdir().unwrap();
        let mut log = SentLog::new(tmp.path(), "work");
        log.max_bytes = 2000;
        let log = std::sync::Arc::new(log);
        let threads: Vec<_> = (0..4)
            .map(|t| {
                let log = log.clone();
                std::thread::spawn(move || {
                    for i in 0..30 {
                        log.append(&entry(
                            "2026-12-10T08:00:00Z",
                            Status::Http(202),
                            &format!("t{t}-{i}"),
                        ));
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let dir = tmp.path().join("reports/work");
        for name in [FILE.to_owned(), old_name(FILE)] {
            let text = fs::read_to_string(dir.join(&name)).unwrap_or_default();
            for l in text.lines() {
                assert!(Entry::from_line(l, FILE).is_some(), "{name}: {l}");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        SentLog::new(tmp.path(), "work").append(&entry(
            "2026-12-10T08:00:00Z",
            Status::Http(202),
            "a",
        ));
        let mode = fs::metadata(tmp.path().join("reports/work").join(FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
