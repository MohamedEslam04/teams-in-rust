//! The local record of problem reports: what was sent, when, and what came back.
//!
//! One file per account window: `<data_dir>/reports/<account>/sent.jsonl`, the folder named as
//! `drift_store` names its account folder. One line per report:
//! `{"sent_at":"<ISO UTC>","status":<HTTP code or "not_sent">,"report":<exact JSON as sent>}`.
//! Each line is written in one append call (mode 0600), and past 1 MiB the file becomes
//! `sent.jsonl.1`, like `drift_store`'s events.
//!
//! The app runs one process per account window, so normally one process writes a file; the
//! writer's lock keeps its own threads apart. Should two processes ever share a file, a line is
//! still never cut in two (one append call each), and the worst a rotation race costs is the
//! older history.
//!
//! "Reports sent" (Settings > Privacy) reads every account's file with [`read_all`].

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde_json::{Value, json};

use super::report::ProblemReport;
use crate::backend::util::private_open_options;

pub const FILE: &str = "sent.jsonl";
pub const FILE_OLD: &str = "sent.jsonl.1";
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

/// One line of a record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// ISO UTC, `2026-12-10T08:00:00Z`.
    pub sent_at: String,
    pub status: Status,
    pub report: ProblemReport,
}

impl Entry {
    /// The line, without its newline.
    fn to_line(&self) -> String {
        json!({
            "sent_at": self.sent_at,
            "status": self.status.to_json(),
            "report": self.report,
        })
        .to_string()
    }

    /// Reads a line; `None` for anything that is not an entry of ours (a line torn by a crash).
    fn from_line(line: &str) -> Option<Entry> {
        if line.len() > MAX_LINE_BYTES {
            return None;
        }
        let v: Value = serde_json::from_str(line).ok()?;
        let obj = v.as_object()?;
        Some(Entry {
            sent_at: obj.get("sent_at")?.as_str()?.to_owned(),
            status: Status::from_json(obj.get("status")?)?,
            report: serde_json::from_value(obj.get("report")?.clone()).ok()?,
        })
    }
}

/// The writer of one account's record.
pub struct SentLog {
    dir: PathBuf,
    max_bytes: u64,
    /// One writer at a time, so a rotation cannot cut between two appends.
    lock: Mutex<()>,
}

impl SentLog {
    /// The record of `account_dir` (a folder name as `drift_store::dir_name` makes it) under
    /// `<data_dir>/reports`.
    pub fn new(data_dir: &Path, account_dir: &str) -> SentLog {
        SentLog::in_dir(data_dir.join("reports").join(account_dir))
    }

    fn in_dir(dir: PathBuf) -> SentLog {
        SentLog {
            dir,
            max_bytes: MAX_BYTES,
            lock: Mutex::new(()),
        }
    }

    /// Appends one entry, rotating first when the file is over the limit. A failure is logged
    /// and dropped: a report must not fail for its record.
    pub fn append(&self, entry: &Entry) {
        let mut line = entry.to_line();
        line.push('\n');
        let _one_writer = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(err) = self.write_line(&line) {
            tracing::warn!(%err, "reports: could not write the record");
        }
    }

    fn write_line(&self, line: &str) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(FILE);
        if fs::metadata(&path).is_ok_and(|m| m.len() > self.max_bytes) {
            let old = self.dir.join(FILE_OLD);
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

/// The entries of one file, oldest first; lines that are not ours are skipped.
fn read_file(path: &Path) -> Vec<Entry> {
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    String::from_utf8_lossy(&bytes)
        .lines()
        .filter_map(Entry::from_line)
        .collect()
}

/// The newest [`SHOWN`] entries of every `reports/*/sent.jsonl` (and its `.1`), newest first.
/// Reads files: not for a runtime thread.
pub fn read_all(data_dir: &Path) -> Vec<Entry> {
    let mut all = Vec::new();
    if let Ok(entries) = fs::read_dir(data_dir.join("reports")) {
        for dir in entries.filter_map(Result::ok).map(|e| e.path()) {
            if dir.is_dir() {
                all.extend(read_file(&dir.join(FILE_OLD)));
                all.extend(read_file(&dir.join(FILE)));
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
            report: report(path),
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
        assert_eq!(Entry::from_line(&e.to_line()), Some(e));
        assert_eq!(Entry::from_line(&n.to_line()), Some(n));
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
            assert_eq!(Entry::from_line(bad), None, "{bad:.60}");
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
        let paths: Vec<&str> = got.iter().map(|e| e.report.path.as_str()).collect();
        assert_eq!(paths, ["b", "c", "a"]);
        assert_eq!(got[0].status, Status::NotSent);
        // The install id file sits next to the account folders and is not one of them.
        fs::write(tmp.path().join("reports/install-id-2026-12"), "x").unwrap();
        assert_eq!(read_all(tmp.path()).len(), 3);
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
        assert_eq!(got[0].report.path, format!("p{}", SHOWN + 4));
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
        let old = fs::read_to_string(dir.join(FILE_OLD)).unwrap();
        for l in current.lines().chain(old.lines()) {
            assert!(Entry::from_line(l).is_some(), "{l}");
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
        for name in [FILE, FILE_OLD] {
            let text = fs::read_to_string(dir.join(name)).unwrap_or_default();
            for l in text.lines() {
                assert!(Entry::from_line(l).is_some(), "{name}: {l}");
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
