//! Crash reports (docs/designs/crash-reports.md): a panic, or a UI thread or async runtime that
//! did not run for 20 seconds, becomes one small typed report to the Worker's `/v1/crash`.
//!
//! - Capture: the panic hook (`logging`) calls [`on_panic`] first, which writes
//!   `<data_dir>/crash/pending/<account>/panic-<run>-<n>.json` (at most [`MAX_PANIC_FILES`] a
//!   run) with `std::fs::write`: no tracing, no blocking lock, no `unwrap`. The watchdog
//!   (`support::watchdog`) calls [`on_freeze`]: `freeze-<side>-<run>.json` at 20 seconds, its
//!   bucket when the side runs again, and then the send of that file on the backend runtime.
//!   Both do nothing until [`bind_account`] ran and while the hook flag is off
//!   ([`set_hook_on`]: [`SENDING`], not `IRONTEAMS_REPORTS=off`, and the Settings switch).
//! - [`clean_exit`] writes `<run>.clean` just before `logging::log_exit`: a panic of a run with
//!   that marker is sent with `fatal: false`.
//! - [`send_pending_at_start`] cleans up and sends this account's pending files through
//!   [`pipeline`]: the gate (nothing leaves before the notice was shown), the daily limit and the
//!   shared transport, recorded in `reports/<account>/crash.jsonl`.
//!
//! Nothing is sent before the notice (`ui::crash_notice`) has been shown once: the gate waits
//! while `crash_notice` is below [`CRASH_NOTICE`]. `IRONTEAMS_REPORTS=off` ([`env_off`]) or the
//! Settings switch turns capture off and deletes what waits.

mod pipeline;
pub mod report;

#[cfg(test)]
mod contract_tests;
#[cfg(test)]
mod promise_tests;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use self::pipeline::{Pipeline, Prefs};
use self::report::{AccountKind, Bucket, PendingReport, Side};
use super::sender::{self, Transport};
use crate::support::watchdog;

/// Whether this build sends crash reports (after the notice, unless turned off).
pub const SENDING: bool = true;
/// The version of the notice that must have been shown before anything is sent.
pub const CRASH_NOTICE: u32 = 1;
/// Panic files one run writes at most.
const MAX_PANIC_FILES: u32 = 5;

/// What `early_init` learns before the account is known.
struct Early {
    data_dir: PathBuf,
    /// `<pid>-<start ms>`.
    run: String,
    /// `IRONTEAMS_REPORTS=off`.
    env_off: bool,
}

/// The account this process runs, once `bind_account` ran.
struct Bound {
    capture: Capture,
    pipeline: Pipeline,
}

static EARLY: OnceLock<Early> = OnceLock::new();
static BOUND: OnceLock<Bound> = OnceLock::new();
/// The backend runtime, for the send of a freeze that ended.
static RUNTIME: OnceLock<tokio::runtime::Handle> = OnceLock::new();
/// Whether the panic sink and the freeze hook write files.
static HOOK_ON: AtomicBool = AtomicBool::new(false);

/// Writes this run's pending files. Its methods never panic and never log.
struct Capture {
    /// `<data_dir>/crash/pending/<account>`.
    dir: PathBuf,
    run: String,
    account_kind: AccountKind,
    /// Panic files written by this run.
    panics: AtomicU32,
    /// Whether this run wrote any file (then the clean exit writes its marker).
    wrote: AtomicBool,
}

impl Capture {
    fn new(dir: PathBuf, run: &str, account_kind: AccountKind) -> Capture {
        Capture {
            dir,
            run: run.to_owned(),
            account_kind,
            panics: AtomicU32::new(0),
            wrote: AtomicBool::new(false),
        }
    }

    fn write(&self, name: &str, report: &PendingReport) -> bool {
        let Ok(body) = serde_json::to_vec(report) else {
            return false;
        };
        let written =
            fs::create_dir_all(&self.dir).is_ok() && fs::write(self.dir.join(name), body).is_ok();
        if written {
            self.wrote.store(true, Ordering::Relaxed);
        }
        written
    }

    /// A panic at `file`:`line`. Only the first [`MAX_PANIC_FILES`] of a run are kept.
    fn panic(&self, file: &str, line: u32, trail: Vec<String>) -> bool {
        let n = self.panics.fetch_add(1, Ordering::Relaxed);
        if n >= MAX_PANIC_FILES {
            return false;
        }
        let mut report = PendingReport::panic(&self.run, self.account_kind, file, line);
        report.trail = trail;
        self.write(&format!("panic-{}-{n}.json", self.run), &report)
    }

    fn freeze_path(&self, side: Side) -> PathBuf {
        let side = match side {
            Side::Ui => "ui",
            Side::Runtime => "runtime",
        };
        self.dir.join(format!("freeze-{side}-{}.json", self.run))
    }

    /// A freeze of `side` that has just reached 20 seconds: its file, without a bucket.
    fn freeze_began(&self, side: Side, trail: Vec<String>) -> bool {
        let mut report = PendingReport::freeze(&self.run, self.account_kind, side);
        report.trail = trail;
        let path = self.freeze_path(side);
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        self.write(name, &report)
    }

    /// The freeze of `side` ended: its file gets `bucket`. The path to send, `None` when there
    /// is no file of this freeze (reports were off when it began).
    fn freeze_ended(&self, side: Side, bucket: Bucket) -> Option<PathBuf> {
        let path = self.freeze_path(side);
        let mut report: PendingReport = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
        report.bucket = Some(bucket);
        fs::write(&path, serde_json::to_vec(&report).ok()?).ok()?;
        Some(path)
    }

    /// The clean-exit marker of this run, when it wrote anything.
    fn clean_exit(&self) {
        if self.wrote.load(Ordering::Relaxed)
            && let Some(marker) = pipeline::clean_marker(&self.dir, &self.run)
        {
            let _ = fs::write(marker, b"");
        }
    }
}

/// The hook flag from the Settings switch: on only when this build sends ([`SENDING`]) and
/// `IRONTEAMS_REPORTS=off` is not set. Settings calls it when it applies the preferences, and
/// each send's read of the preferences file does too.
pub(crate) fn set_hook_on(crash_reports: bool) {
    let env_off = EARLY.get().is_some_and(|e| e.env_off);
    HOOK_ON.store(hook_flag(env_off, crash_reports), Ordering::Relaxed);
}

fn hook_flag(env_off: bool, crash_reports: bool) -> bool {
    SENDING && !env_off && crash_reports
}

fn hook_on() -> bool {
    HOOK_ON.load(Ordering::Relaxed)
}

/// `IRONTEAMS_REPORTS=off` is set for this process: no crash and no problem reports, no notice,
/// and Settings shows a line in place of the switches.
pub(crate) fn env_off() -> bool {
    sender::reports_off()
}

/// The trail of the moment, as owned names.
fn trail() -> Vec<String> {
    crate::backend::trail::recent()
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// The panic sink: a pending file, when that is on. Runs inside the panic hook.
fn on_panic(info: &std::panic::PanicHookInfo<'_>) {
    if !hook_on() {
        return;
    }
    let (Some(bound), Some(at)) = (BOUND.get(), info.location()) else {
        return;
    };
    bound.capture.panic(at.file(), at.line(), trail());
}

/// The freeze hook, on the watchdog's thread.
fn on_freeze(side: watchdog::Side, freeze: watchdog::Freeze) {
    if !hook_on() {
        return;
    }
    let Some(bound) = BOUND.get() else {
        return;
    };
    let side = match side {
        watchdog::Side::Ui => Side::Ui,
        watchdog::Side::Runtime => Side::Runtime,
    };
    match freeze {
        watchdog::Freeze::Began => {
            bound.capture.freeze_began(side, trail());
        }
        watchdog::Freeze::Ended { gap, slept } => {
            let bucket = if slept {
                Bucket::Unknown
            } else {
                Bucket::of_secs(gap.as_secs())
            };
            if let Some(path) = bound.capture.freeze_ended(side, bucket)
                && let Some(rt) = RUNTIME.get()
            {
                rt.spawn(bound.pipeline.send_file(path, false));
            }
        }
    }
}

/// Step 2 of the start-up (not in demo mode): this run's id, `IRONTEAMS_REPORTS`, and the panic
/// sink and freeze hook (which do nothing before [`bind_account`]).
pub(crate) fn early_init(data_dir: &Path) {
    let run = format!(
        "{}-{}",
        std::process::id(),
        teams_proto::time::now_ms().max(0)
    );
    let _ = EARLY.set(Early {
        data_dir: data_dir.to_path_buf(),
        run,
        env_off: sender::reports_off(),
    });
    crate::logging::set_panic_sink(on_panic);
    watchdog::set_freeze_hook(on_freeze);
}

/// Step 3: the account this window runs (its config label, named as `drift_store` names its
/// folders) and its kind; the hook flag from the preferences file. A panic before this is not
/// captured.
pub(crate) fn bind_account(account: &str, account_kind: AccountKind) {
    let Some(early) = EARLY.get() else {
        return;
    };
    let account_dir = crate::backend::drift_store::dir_name(account);
    let transport = Transport::new(sender::crash_url(&sender::reports_url()));
    let pipeline = Pipeline::new(
        &early.data_dir,
        &account_dir,
        &early.run,
        transport,
        SENDING && crate::update_check::network_allowed(),
        early.env_off,
        Box::new(read_prefs),
        pipeline::utc_today,
    );
    let capture = Capture::new(
        pipeline::pending_dir(&early.data_dir, &account_dir),
        &early.run,
        account_kind,
    );
    let _ = BOUND.set(Bound { capture, pipeline });
    set_hook_on(appearance::GeneralPrefs::load().crash_reports);
}

/// The crash fields of the preferences file; refreshes the hook flag on the way.
fn read_prefs() -> Prefs {
    let g = appearance::GeneralPrefs::load();
    set_hook_on(g.crash_reports);
    Prefs {
        crash_reports: g.crash_reports,
        notice: g.crash_notice,
    }
}

/// Step 4, on the backend runtime once it exists: keeps the runtime for freeze sends, deletes
/// pending files older than 7 days and past day folders, then sends this account's pending
/// files. Never waits for sign-in and never blocks the UI thread.
pub(crate) async fn send_pending_at_start() {
    let _ = RUNTIME.set(tokio::runtime::Handle::current());
    let (Some(early), Some(bound)) = (EARLY.get(), BOUND.get()) else {
        return;
    };
    let dir = early.data_dir.clone();
    let _ = tokio::task::spawn_blocking(move || {
        pipeline::cleanup(&dir, &pipeline::utc_today(), std::time::SystemTime::now())
    })
    .await;
    bound.pipeline.pass().await;
}

/// Just before `logging::log_exit`: this run ended cleanly.
pub(crate) fn clean_exit() {
    if let Some(bound) = BOUND.get() {
        bound.capture.clean_exit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUN: &str = "5-6";

    fn capture(dir: &Path) -> Capture {
        Capture::new(dir.join("crash/pending/work"), RUN, AccountKind::Work)
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .map(|d| {
                d.filter_map(Result::ok)
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    #[test]
    fn a_panic_file_holds_the_site_the_line_and_the_trail_and_a_run_writes_five_at_most() {
        let tmp = tempfile::tempdir().unwrap();
        let c = capture(tmp.path());
        for _ in 0..7 {
            c.panic(
                r"crates\ironteams\src\backend\outbox.rs",
                212,
                vec!["SelectChat".into()],
            );
        }
        assert_eq!(names(&c.dir).len(), 5);
        let p: PendingReport =
            serde_json::from_slice(&fs::read(c.dir.join(format!("panic-{RUN}-0.json"))).unwrap())
                .unwrap();
        assert_eq!(
            p.site.as_deref(),
            Some("crates/ironteams/src/backend/outbox.rs")
        );
        assert_eq!(p.line, Some(212));
        assert_eq!(p.trail, ["SelectChat"]);
        assert_eq!(p.run, RUN);
    }

    #[test]
    fn an_unwritable_folder_writes_nothing_and_does_not_panic() {
        let tmp = tempfile::tempdir().unwrap();
        // A file where the folder should be.
        let blocker = tmp.path().join("crash");
        fs::write(&blocker, "not a folder").unwrap();
        let c = capture(tmp.path());
        assert!(!c.panic("crates/a/src/b.rs", 1, Vec::new()));
        assert!(!c.freeze_began(Side::Ui, Vec::new()));
        assert_eq!(c.freeze_ended(Side::Ui, Bucket::Killed), None);
        c.clean_exit();
        assert!(!c.wrote.load(Ordering::Relaxed));
    }

    #[test]
    fn a_freeze_file_is_written_without_a_bucket_and_gets_one_when_it_ends() {
        let tmp = tempfile::tempdir().unwrap();
        let c = capture(tmp.path());
        assert_eq!(
            c.freeze_ended(Side::Ui, Bucket::UpToAMinute),
            None,
            "none began"
        );
        assert!(c.freeze_began(Side::Ui, vec!["Calendar".into()]));
        let path = c.freeze_path(Side::Ui);
        let p: PendingReport = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!((p.side, p.bucket), (Some(Side::Ui), None));
        assert_eq!(
            c.freeze_ended(Side::Ui, Bucket::UpToFiveMinutes),
            Some(path.clone())
        );
        let p: PendingReport = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(p.bucket, Some(Bucket::UpToFiveMinutes));
        assert_eq!(p.trail, ["Calendar"]);
        assert_eq!(
            path.file_name().unwrap().to_str().unwrap(),
            format!("freeze-ui-{RUN}.json")
        );
    }

    #[test]
    fn the_clean_marker_is_written_only_by_a_run_that_wrote_a_file() {
        let tmp = tempfile::tempdir().unwrap();
        let c = capture(tmp.path());
        c.clean_exit();
        assert!(names(&c.dir).is_empty());
        c.panic("crates/a/src/b.rs", 3, Vec::new());
        c.clean_exit();
        assert!(names(&c.dir).contains(&format!("{RUN}.clean")));
    }

    #[test]
    fn this_build_sends_but_a_test_build_never_does() {
        // `SENDING` is on: the switch turns the hooks on unless `IRONTEAMS_REPORTS=off`.
        assert!(hook_flag(false, true));
        assert!(!hook_flag(false, false));
        assert!(!hook_flag(true, true));
        // A test build (`network_allowed`) only waits, even after the notice.
        let gate = pipeline::gate(pipeline::GateInputs {
            can_send: SENDING && crate::update_check::network_allowed(),
            stopped: false,
            env_off: false,
            prefs: Prefs {
                crash_reports: true,
                notice: CRASH_NOTICE,
            },
        });
        assert_eq!(gate, pipeline::Gate::Wait);
    }
}
