//! The send pipeline of crash reports (docs/designs/crash-reports.md, "The send pipeline" and
//! "Start-up and the gate").
//!
//! For one pending file: the [`gate`]; the [`CrashReport`] (the install id, and `fatal` or the
//! freeze bucket from the run's clean-exit marker); the daily limit (one report per key per UTC
//! day per install, a file made with `create_new` under `<data_dir>/crash/days/<date>/`); the
//! shared transport; then the outcome decides what happens to the pending file, the day file
//! and the record (`reports/<account>/crash.jsonl`).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};
use teams_proto::time::{iso_utc, now_ms};

use super::super::install_id;
use super::super::sender::Transport;
use super::super::sent_log::{Entry, SentLog, Status};
use super::CRASH_NOTICE;
use super::report::{CrashReport, PendingReport};

/// Pending files and clean-exit markers older than this are deleted unsent.
const KEEP: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// What the gate says about sending now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Gate {
    /// Keep the pending file for a later pass.
    Wait,
    /// Delete the pending file: reports are off.
    Drop,
    Send,
}

/// What the gate looks at.
#[derive(Clone, Copy, Debug)]
pub(super) struct GateInputs {
    /// `SENDING`, and not demo mode or a test build (`update_check::network_allowed`).
    pub(super) can_send: bool,
    /// The Worker said stop to this run's crash transport.
    pub(super) stopped: bool,
    /// `IRONTEAMS_REPORTS=off`.
    pub(super) env_off: bool,
    pub(super) prefs: Prefs,
}

/// The crash fields of the preferences file, read before each send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Prefs {
    /// The Settings switch.
    pub(super) crash_reports: bool,
    /// The version of the notice that was shown.
    pub(super) notice: u32,
}

/// The gate, a pure function of its inputs (the design's table, in order).
pub(super) fn gate(i: GateInputs) -> Gate {
    if !i.can_send || i.stopped {
        Gate::Wait
    } else if i.env_off || !i.prefs.crash_reports {
        Gate::Drop
    } else if i.prefs.notice < CRASH_NOTICE {
        Gate::Wait
    } else {
        Gate::Send
    }
}

/// What became of one pending file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    /// Kept: the gate said wait, or the day file could not be made.
    Waiting,
    /// Kept: it belongs to the run that is going on (the start pass leaves those alone).
    ThisRun,
    /// Deleted unsent: reports are off.
    Dropped,
    /// Deleted unsent: not a pending report, or its key was already sent today.
    Skipped,
    /// The Worker answered with a final code (2xx or a 4xx other than a stop or 429): deleted
    /// and recorded.
    Answered(u16),
    /// The Worker said stop: kept, and crash sending stops for this run.
    Stopped,
    /// No answer, 429 or 5xx after the retries: kept and recorded as `not_sent`.
    NotSent,
}

impl Outcome {
    /// Whether a start pass goes on to the next file.
    fn goes_on(self) -> bool {
        matches!(
            self,
            Outcome::ThisRun | Outcome::Dropped | Outcome::Skipped | Outcome::Answered(_)
        )
    }
}

/// The first half of a send, done on a blocking thread.
enum Prepared {
    Done(Outcome),
    Ready {
        report: CrashReport,
        day_file: PathBuf,
    },
}

/// Everything a crash send needs, for the account this process runs.
pub(super) struct Pipeline {
    data_dir: PathBuf,
    /// `<data_dir>/crash/pending/<account>`.
    pending: PathBuf,
    /// This run's id.
    run: String,
    transport: Transport,
    log: SentLog,
    can_send: bool,
    env_off: bool,
    /// Reads the preferences file (a file read: not for a runtime thread).
    prefs: Box<dyn Fn() -> Prefs + Send + Sync>,
    /// Today's UTC date, `2026-12-08`.
    today: fn() -> String,
}

impl Pipeline {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        data_dir: &Path,
        account_dir: &str,
        run: &str,
        transport: Transport,
        can_send: bool,
        env_off: bool,
        prefs: Box<dyn Fn() -> Prefs + Send + Sync>,
        today: fn() -> String,
    ) -> Pipeline {
        Pipeline {
            data_dir: data_dir.to_path_buf(),
            pending: pending_dir(data_dir, account_dir),
            run: run.to_owned(),
            transport,
            log: SentLog::with_file(data_dir, account_dir, super::super::sent_log::CRASH_FILE),
            can_send,
            env_off,
            prefs,
            today,
        }
    }

    /// The gate now, with the preferences read from the file.
    fn gate_now(&self) -> Gate {
        gate(GateInputs {
            can_send: self.can_send,
            stopped: self.transport.stopped(),
            env_off: self.env_off,
            prefs: (self.prefs)(),
        })
    }

    /// Sends every pending file of this account (not those of this run), oldest name first,
    /// until one has to wait or the Worker cannot take it.
    pub(super) async fn pass(&'static self) {
        let dir = self.pending.clone();
        let files = tokio::task::spawn_blocking(move || pending_files(&dir))
            .await
            .unwrap_or_default();
        for path in files {
            if !self.send_file(path, true).await.goes_on() {
                break;
            }
        }
    }

    /// Sends one pending file. `at_start`: from the start pass, which leaves this run's files
    /// alone.
    pub(super) async fn send_file(&'static self, path: PathBuf, at_start: bool) -> Outcome {
        let file = path.clone();
        let prepared = tokio::task::spawn_blocking(move || self.prepare(&file, at_start)).await;
        let (report, day_file) = match prepared {
            Ok(Prepared::Ready { report, day_file }) => (report, day_file),
            Ok(Prepared::Done(outcome)) => return outcome,
            Err(_) => return Outcome::Waiting,
        };
        let Ok(body) = serde_json::to_string(&report) else {
            let _ = fs::remove_file(&day_file);
            return Outcome::Waiting;
        };
        let status = self
            .transport
            .deliver(&body, move || self.gate_now() == Gate::Send)
            .await;
        let stopped = self.transport.stopped();
        let finish = move || self.finish(&path, &day_file, report, status, stopped);
        tokio::task::spawn_blocking(finish)
            .await
            .unwrap_or(Outcome::Waiting)
    }

    /// Reads the file, asks the gate, builds the report and takes the day's slot for its key.
    fn prepare(&self, path: &Path, at_start: bool) -> Prepared {
        let pending = fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<PendingReport>(&b).ok());
        let Some(pending) = pending else {
            let _ = fs::remove_file(path);
            return Prepared::Done(Outcome::Skipped);
        };
        if at_start && pending.run == self.run {
            return Prepared::Done(Outcome::ThisRun);
        }
        match self.gate_now() {
            Gate::Wait => return Prepared::Done(Outcome::Waiting),
            Gate::Drop => {
                let _ = fs::remove_file(path);
                return Prepared::Done(Outcome::Dropped);
            }
            Gate::Send => {}
        }
        let clean = clean_marker(&self.pending, &pending.run).is_some_and(|m| m.exists());
        let install = install_id::current(&self.data_dir, &install_id::this_month());
        let report = pending.to_report(&install, clean);
        let day_file = day_file(&self.data_dir, &(self.today)(), &report.key());
        match take_day(&day_file) {
            Ok(true) => Prepared::Ready { report, day_file },
            Ok(false) => {
                let _ = fs::remove_file(path);
                Prepared::Done(Outcome::Skipped)
            }
            Err(_) => Prepared::Done(Outcome::Waiting),
        }
    }

    /// Applies the answer: the design's outcome table.
    fn finish(
        &self,
        path: &Path,
        day_file: &Path,
        report: CrashReport,
        status: Option<Status>,
        stopped: bool,
    ) -> Outcome {
        let record = |status: Status| {
            self.log.append(&Entry {
                sent_at: iso_utc(now_ms()),
                status,
                report: report.clone(),
            });
        };
        match status {
            // The gate changed before an attempt: nothing was sent.
            None => {
                let _ = fs::remove_file(day_file);
                Outcome::Waiting
            }
            Some(Status::Http(403)) if stopped => {
                let _ = fs::remove_file(day_file);
                Outcome::Stopped
            }
            Some(Status::NotSent) => {
                let _ = fs::remove_file(day_file);
                record(Status::NotSent);
                Outcome::NotSent
            }
            Some(Status::Http(code)) => {
                let _ = fs::remove_file(path);
                record(Status::Http(code));
                Outcome::Answered(code)
            }
        }
    }
}

/// `<data_dir>/crash/pending/<account>`.
pub(super) fn pending_dir(data_dir: &Path, account_dir: &str) -> PathBuf {
    data_dir.join("crash").join("pending").join(account_dir)
}

/// The pending report files of one account folder, sorted by name.
fn pending_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == "json"))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

/// `<pending>/<run>.clean`, written just before a clean exit; `None` for a run id that is not
/// one of ours (`<pid>-<ms>`), so a damaged file cannot point outside the folder.
pub(super) fn clean_marker(pending: &Path, run: &str) -> Option<PathBuf> {
    let ours = !run.is_empty() && run.bytes().all(|b| b.is_ascii_digit() || b == b'-');
    ours.then(|| pending.join(format!("{run}.clean")))
}

/// `<data_dir>/crash/days/<date>/<sha256 of the key>`.
fn day_file(data_dir: &Path, date: &str, key: &str) -> PathBuf {
    let hash: String = Sha256::digest(key.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    data_dir.join("crash").join("days").join(date).join(hash)
}

/// Takes the day's slot of a key: `true` when this call made the file, `false` when the key was
/// sent today already (by any account window).
fn take_day(day_file: &Path) -> io::Result<bool> {
    if let Some(dir) = day_file.parent() {
        fs::create_dir_all(dir)?;
    }
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(day_file)
    {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

/// Deletes what no pass will send: pending files and markers older than 7 days in every
/// account folder of `<data_dir>/crash/pending`, and the day folders before `today`.
pub(super) fn cleanup(data_dir: &Path, today: &str, now: SystemTime) {
    let crash = data_dir.join("crash");
    if let Ok(accounts) = fs::read_dir(crash.join("pending")) {
        for account in accounts.filter_map(Result::ok).map(|e| e.path()) {
            let Ok(files) = fs::read_dir(&account) else {
                continue;
            };
            for file in files.filter_map(Result::ok) {
                let old = file
                    .metadata()
                    .and_then(|m| m.modified())
                    .is_ok_and(|t| now.duration_since(t).is_ok_and(|age| age > KEEP));
                if old {
                    let _ = fs::remove_file(file.path());
                }
            }
        }
    }
    if let Ok(days) = fs::read_dir(crash.join("days")) {
        for day in days.filter_map(Result::ok) {
            if day.file_name().to_str().is_some_and(|d| d < today) {
                let _ = fs::remove_dir_all(day.path());
            }
        }
    }
}

/// Today's UTC date, `2026-12-08`.
pub(super) fn utc_today() -> String {
    iso_utc(now_ms())[..10].to_owned()
}

#[cfg(test)]
mod tests {
    use super::super::super::sender::crash_url;
    use super::super::super::sent_log::{SentReport, read_all};
    use super::super::super::stub::stub;
    use super::super::report::{AccountKind, Bucket, Kind, Side};
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    const RUN: &str = "100-1700000000000";
    const OLD_RUN: &str = "99-1690000000000";

    fn no_wait(_: u32) -> Duration {
        Duration::ZERO
    }

    fn today() -> String {
        "2026-12-08".into()
    }

    /// The preferences of a user who saw the notice and left the switch on.
    fn on() -> Prefs {
        Prefs {
            crash_reports: true,
            notice: CRASH_NOTICE,
        }
    }

    /// A pipeline for `url` with the preferences `prefs` returns, kept for the life of the test
    /// process (the methods take `&'static self`).
    fn pipeline(
        url: &str,
        dir: &Path,
        prefs: impl Fn() -> Prefs + Send + Sync + 'static,
    ) -> &'static Pipeline {
        let mut transport = Transport::new(crash_url(url));
        transport.retry_delay = no_wait;
        Box::leak(Box::new(Pipeline::new(
            dir,
            "work",
            RUN,
            transport,
            true,
            false,
            Box::new(prefs),
            today,
        )))
    }

    fn write_pending(p: &Pipeline, name: &str, report: &PendingReport) -> PathBuf {
        fs::create_dir_all(&p.pending).unwrap();
        let path = p.pending.join(name);
        fs::write(&path, serde_json::to_vec(report).unwrap()).unwrap();
        path
    }

    fn panic_of(run: &str) -> PendingReport {
        let mut r = PendingReport::panic(run, AccountKind::Work, "crates/ironteams/src/x.rs", 7);
        r.trail = vec!["Send".into()];
        r
    }

    fn day_files(dir: &Path) -> usize {
        fs::read_dir(dir.join("crash/days").join(today()))
            .map(|d| d.count())
            .unwrap_or(0)
    }

    fn crash_records(dir: &Path) -> Vec<(Status, CrashReport)> {
        read_all(dir)
            .into_iter()
            .filter_map(|e| match e.report {
                SentReport::Crash(r) => Some((e.status, r)),
                SentReport::Drift(_) => None,
            })
            .collect()
    }

    fn inputs(prefs: Prefs) -> GateInputs {
        GateInputs {
            can_send: true,
            stopped: false,
            env_off: false,
            prefs,
        }
    }

    #[test]
    fn the_gate_follows_its_table_in_order() {
        assert_eq!(gate(inputs(on())), Gate::Send);
        let off = Prefs {
            crash_reports: false,
            notice: CRASH_NOTICE,
        };
        let unseen = Prefs {
            crash_reports: true,
            notice: 0,
        };
        // Not allowed to send (SENDING off, demo, a test build) or stopped: wait, whatever else.
        for prefs in [on(), off, unseen] {
            let mut i = inputs(prefs);
            i.can_send = false;
            assert_eq!(gate(i), Gate::Wait, "{prefs:?}");
            let mut i = inputs(prefs);
            i.stopped = true;
            i.env_off = true;
            assert_eq!(gate(i), Gate::Wait, "{prefs:?}");
        }
        // Off by the environment or the switch: drop, even before the notice.
        let mut i = inputs(unseen);
        i.env_off = true;
        assert_eq!(gate(i), Gate::Drop);
        assert_eq!(gate(inputs(off)), Gate::Drop);
        // On, but the notice was not shown yet: wait.
        assert_eq!(gate(inputs(unseen)), Gate::Wait);
    }

    #[tokio::test]
    async fn a_202_deletes_the_file_keeps_the_day_and_records_the_report() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(202, r#"{"accepted":true}"#)]).await;
        let p = pipeline(&srv.url, tmp.path(), on);
        let path = write_pending(p, "panic-a.json", &panic_of(OLD_RUN));
        assert_eq!(
            p.send_file(path.clone(), true).await,
            Outcome::Answered(202)
        );
        assert!(!path.exists());
        assert_eq!(day_files(tmp.path()), 1);
        let reqs = srv.requests.lock().unwrap().clone();
        assert!(reqs[0].starts_with("POST /v1/crash "), "{}", reqs[0]);
        let body = reqs[0].split_once("\r\n\r\n").unwrap().1;
        let sent: CrashReport = serde_json::from_str(body).unwrap();
        assert_eq!(sent.kind, Kind::Panic);
        assert_eq!(sent.site.as_deref(), Some("crates/ironteams/src/x.rs"));
        assert_eq!(sent.fatal, Some(true), "its run never ended cleanly");
        assert_eq!(sent.trail, ["Send"]);
        assert_eq!(crash_records(tmp.path()), [(Status::Http(202), sent)]);
    }

    #[tokio::test]
    async fn a_400_deletes_the_file_and_keeps_the_day() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(400, r#"{"error":"invalid","rule":"bad_site"}"#)]).await;
        let p = pipeline(&srv.url, tmp.path(), on);
        let path = write_pending(p, "panic-a.json", &panic_of(OLD_RUN));
        assert_eq!(
            p.send_file(path.clone(), true).await,
            Outcome::Answered(400)
        );
        assert!(!path.exists());
        assert_eq!(day_files(tmp.path()), 1);
        assert_eq!(srv.requests.lock().unwrap().len(), 1, "not retried");
        assert_eq!(crash_records(tmp.path())[0].0, Status::Http(400));
    }

    #[tokio::test]
    async fn a_stop_keeps_the_file_rolls_the_day_back_and_stops_this_run_only() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(403, r#"{"stop":true}"#)]).await;
        let p = pipeline(&srv.url, tmp.path(), on);
        let path = write_pending(p, "panic-a.json", &panic_of(OLD_RUN));
        assert_eq!(p.send_file(path.clone(), true).await, Outcome::Stopped);
        assert!(path.exists());
        assert_eq!(day_files(tmp.path()), 0);
        assert!(crash_records(tmp.path()).is_empty());
        // The next send waits without a request.
        assert_eq!(p.send_file(path.clone(), true).await, Outcome::Waiting);
        assert_eq!(srv.requests.lock().unwrap().len(), 1);
        // Another transport (drift's) is not stopped.
        assert!(!Transport::new(srv.url.clone()).stopped());
    }

    #[tokio::test]
    async fn a_429_or_5xx_after_the_retries_keeps_the_file_and_records_not_sent() {
        for code in [429, 503] {
            let tmp = tempfile::tempdir().unwrap();
            let srv = stub(vec![(code, "")]).await;
            let p = pipeline(&srv.url, tmp.path(), on);
            let path = write_pending(p, "panic-a.json", &panic_of(OLD_RUN));
            assert_eq!(p.send_file(path.clone(), true).await, Outcome::NotSent);
            assert!(path.exists(), "{code}");
            assert_eq!(day_files(tmp.path()), 0, "{code}: the day is rolled back");
            assert_eq!(srv.requests.lock().unwrap().len(), 4, "{code}");
            assert_eq!(crash_records(tmp.path())[0].0, Status::NotSent);
        }
    }

    #[tokio::test]
    async fn the_start_pass_ends_at_the_first_file_that_cannot_be_sent() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(500, "")]).await;
        let p = pipeline(&srv.url, tmp.path(), on);
        let a = write_pending(p, "panic-a.json", &panic_of(OLD_RUN));
        let mut other = panic_of(OLD_RUN);
        other.site = Some("crates/ironteams/src/y.rs".into());
        let b = write_pending(p, "panic-b.json", &other);
        p.pass().await;
        assert!(a.exists() && b.exists());
        assert_eq!(
            srv.requests.lock().unwrap().len(),
            4,
            "one file's attempts only"
        );
    }

    #[tokio::test]
    async fn the_same_key_is_sent_once_a_day_and_the_repeat_is_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(202, "")]).await;
        let p = pipeline(&srv.url, tmp.path(), on);
        let a = write_pending(p, "panic-a.json", &panic_of(OLD_RUN));
        let mut same_file = panic_of(OLD_RUN);
        same_file.line = Some(99);
        let b = write_pending(p, "panic-b.json", &same_file);
        p.pass().await;
        assert!(!a.exists() && !b.exists());
        assert_eq!(srv.requests.lock().unwrap().len(), 1);
        assert_eq!(crash_records(tmp.path()).len(), 1);
    }

    #[tokio::test]
    async fn the_start_pass_leaves_this_runs_files_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(202, "")]).await;
        let p = pipeline(&srv.url, tmp.path(), on);
        let freeze = PendingReport::freeze(RUN, AccountKind::Work, Side::Ui);
        let mine = write_pending(p, "freeze-ui-now.json", &freeze);
        p.pass().await;
        assert!(mine.exists());
        assert!(srv.requests.lock().unwrap().is_empty());
        // Sent by the freeze hook once it has its bucket.
        assert_eq!(
            p.send_file(mine.clone(), false).await,
            Outcome::Answered(202)
        );
    }

    #[tokio::test]
    async fn waiting_for_the_notice_keeps_everything_and_sends_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(202, "")]).await;
        let p = pipeline(&srv.url, tmp.path(), || Prefs {
            crash_reports: true,
            notice: 0,
        });
        let path = write_pending(p, "panic-a.json", &panic_of(OLD_RUN));
        assert_eq!(p.send_file(path.clone(), true).await, Outcome::Waiting);
        assert!(path.exists());
        assert!(srv.requests.lock().unwrap().is_empty());
        assert_eq!(day_files(tmp.path()), 0);
        assert!(!tmp.path().join("reports").exists(), "no install id either");
    }

    #[tokio::test]
    async fn reports_off_deletes_the_pending_files_unsent() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(202, "")]).await;
        let p = pipeline(&srv.url, tmp.path(), || Prefs {
            crash_reports: false,
            notice: 0,
        });
        let path = write_pending(p, "panic-a.json", &panic_of(OLD_RUN));
        assert_eq!(p.send_file(path.clone(), true).await, Outcome::Dropped);
        assert!(!path.exists());
        assert!(srv.requests.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_switch_turned_off_before_the_attempt_sends_nothing_and_rolls_back() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(202, "")]).await;
        let reads = Arc::new(AtomicU32::new(0));
        let counter = reads.clone();
        // On for the gate in `prepare`, off for the check before the first attempt.
        let p = pipeline(&srv.url, tmp.path(), move || Prefs {
            crash_reports: counter.fetch_add(1, Ordering::Relaxed) == 0,
            notice: CRASH_NOTICE,
        });
        let path = write_pending(p, "panic-a.json", &panic_of(OLD_RUN));
        assert_eq!(p.send_file(path.clone(), true).await, Outcome::Waiting);
        assert!(path.exists());
        assert_eq!(day_files(tmp.path()), 0);
        assert!(srv.requests.lock().unwrap().is_empty());
        assert!(reads.load(Ordering::Relaxed) >= 2);
    }

    #[tokio::test]
    async fn fatal_and_the_freeze_bucket_follow_the_clean_marker() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(202, "")]).await;
        let p = pipeline(&srv.url, tmp.path(), on);
        let clean_run = "7-1";
        fs::create_dir_all(&p.pending).unwrap();
        fs::write(clean_marker(&p.pending, clean_run).unwrap(), b"").unwrap();
        let mut panic = panic_of(clean_run);
        panic.site = Some("crates/a/src/clean.rs".into());
        write_pending(p, "1.json", &panic);
        write_pending(p, "2.json", &panic_of(OLD_RUN));
        write_pending(
            p,
            "3.json",
            &PendingReport::freeze(clean_run, AccountKind::Work, Side::Ui),
        );
        write_pending(
            p,
            "4.json",
            &PendingReport::freeze(OLD_RUN, AccountKind::Work, Side::Runtime),
        );
        let mut measured = PendingReport::freeze(OLD_RUN, AccountKind::Work, Side::Ui);
        measured.bucket = Some(Bucket::UpToAMinute);
        p.pass().await;
        let sent: Vec<CrashReport> = srv
            .requests
            .lock()
            .unwrap()
            .iter()
            .map(|r| serde_json::from_str(r.split_once("\r\n\r\n").unwrap().1).unwrap())
            .collect();
        assert_eq!(sent.len(), 4);
        assert_eq!(sent[0].fatal, Some(false), "its run ended cleanly");
        assert_eq!(sent[1].fatal, Some(true));
        assert_eq!(sent[2].bucket, Some(Bucket::Unknown));
        assert_eq!(sent[3].bucket, Some(Bucket::Killed));
        // A measured freeze keeps its bucket (another day, so the key is free again).
        let tmp = tempfile::tempdir().unwrap();
        let p = pipeline(&srv.url, tmp.path(), on);
        let path = write_pending(p, "5.json", &measured);
        p.send_file(path, true).await;
        let last = srv.requests.lock().unwrap().last().cloned().unwrap();
        let r: CrashReport = serde_json::from_str(last.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(r.bucket, Some(Bucket::UpToAMinute));
    }

    #[tokio::test]
    async fn a_file_that_is_not_a_pending_report_is_deleted_unsent() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(202, "")]).await;
        let p = pipeline(&srv.url, tmp.path(), on);
        fs::create_dir_all(&p.pending).unwrap();
        let path = p.pending.join("panic-x.json");
        fs::write(&path, br#"{"v":1,"message":"hello"}"#).unwrap();
        assert_eq!(p.send_file(path.clone(), true).await, Outcome::Skipped);
        assert!(!path.exists());
        assert!(srv.requests.lock().unwrap().is_empty());
    }

    #[test]
    fn a_marker_is_only_made_for_a_run_id_of_ours() {
        let dir = Path::new("/p");
        assert_eq!(
            clean_marker(dir, "12-34"),
            Some(PathBuf::from("/p/12-34.clean"))
        );
        for bad in ["", "../x", "12/34", "a-1"] {
            assert_eq!(clean_marker(dir, bad), None, "{bad}");
        }
    }

    #[test]
    fn the_day_slot_is_taken_once_across_threads_and_free_again_the_next_utc_day() {
        let tmp = tempfile::tempdir().unwrap();
        let key = "crash:panic:crates/ironteams/src/x.rs";
        let file = day_file(tmp.path(), "2026-12-08", key);
        let won = Arc::new(AtomicU32::new(0));
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let (file, won) = (file.clone(), won.clone());
                std::thread::spawn(move || {
                    if take_day(&file).unwrap() {
                        won.fetch_add(1, Ordering::Relaxed);
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(won.load(Ordering::Relaxed), 1);
        assert!(!take_day(&file).unwrap());
        assert!(take_day(&day_file(tmp.path(), "2026-12-09", key)).unwrap());
        // The file name says nothing about the key.
        let name = file.file_name().unwrap().to_str().unwrap();
        assert_eq!(name.len(), 64);
        assert!(!name.contains("crash"));
    }

    #[test]
    fn old_pending_files_and_past_day_folders_are_cleaned_up() {
        let tmp = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let work = tmp.path().join("crash/pending/work");
        let other = tmp.path().join("crash/pending/personal");
        for dir in [&work, &other] {
            fs::create_dir_all(dir).unwrap();
        }
        let old = other.join("panic-old.json");
        let fresh = work.join("panic-new.json");
        let marker = work.join("1-2.clean");
        for f in [&old, &fresh, &marker] {
            fs::write(f, b"{}").unwrap();
        }
        let eight_days = Duration::from_secs(8 * 24 * 60 * 60);
        for f in [&old, &marker] {
            fs::File::options()
                .write(true)
                .open(f)
                .unwrap()
                .set_modified(now - eight_days)
                .unwrap();
        }
        let days = tmp.path().join("crash/days");
        for d in ["2026-12-07", "2026-12-08"] {
            fs::create_dir_all(days.join(d)).unwrap();
        }
        cleanup(tmp.path(), "2026-12-08", now);
        assert!(!old.exists() && !marker.exists());
        assert!(fresh.exists());
        assert!(!days.join("2026-12-07").exists());
        assert!(days.join("2026-12-08").exists());
    }

    #[test]
    fn the_utc_date_is_a_date() {
        let d = utc_today();
        assert_eq!(d.len(), 10);
        assert_eq!(&d[4..5], "-");
    }
}
