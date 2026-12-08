//! Sends problem reports (docs/designs/api-drift-phases-2-4.md, Technical Plan section 1).
//!
//! `drift_store`'s sink calls [`on_drift`] for each counted difference. A confirmed breaking
//! one becomes a [`ProblemReport`] and, only when the user turned on "Send problem reports"
//! (Settings > Privacy), goes to the Worker in the background:
//!
//! - One report per (endpoint, change, path) per process.
//! - The switch is read from the preferences file just before each attempt, so every account
//!   window follows the latest setting at once. Off sends nothing and records nothing.
//!   `IRONTEAMS_REPORTS=off` in the environment counts as off.
//! - A 5xx, a 429 or a network error is retried up to [`RETRIES`] times with the back-off of
//!   `other_accounts::delay_after`; another 4xx ends it. A report that never got an answer is
//!   recorded as `not_sent`: there is no queue, and the same break is found again in a later
//!   session.
//! - `403 {"stop": true}` (the Worker's kill switch) stops all sending for the rest of the
//!   process.
//! - Every attempt goes through `teams_proto::reqlog`, like `update_check`. Nothing is sent in
//!   demo mode or in tests (`update_check::network_allowed`).
//!
//! The URL is [`DEFAULT_URL`]; `IRONTEAMS_REPORTS_URL` replaces it.
//!
//! [`Transport`] is the HTTP part (the POST, the retries and the stop answer). Crash reports
//! (`reports::crash`) use one of their own, so a stop from one route does not stop the other.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use teams_proto::drift::{DriftEvent, Kind};
use teams_proto::time::{iso_utc, now_ms};

use super::install_id;
use super::report::ProblemReport;
use super::sent_log::{Entry, SentLog, Status};
use crate::backend::other_accounts::delay_after;

/// Where reports go: the one place the Worker's address is written.
pub const DEFAULT_URL: &str = "https://ironteams-drift.mohamedeslam0419.workers.dev/v1/report";
const USER_AGENT: &str = "ironteams";
const TIMEOUT: Duration = Duration::from_secs(10);
/// Retries after the first attempt.
const RETRIES: u32 = 3;

/// What one POST came to.
enum Attempt {
    /// The Worker answered with this status and body.
    Answer(u16, String),
    /// No answer: the connection failed or timed out.
    NoAnswer,
}

/// One route of the Worker: where to post, how long to wait between attempts, and whether the
/// Worker said stop. Each kind of report has its own, so a stop ends only that kind.
pub(super) struct Transport {
    url: String,
    /// The wait before retry number `n` (from 0).
    pub(super) retry_delay: fn(u32) -> Duration,
    /// The Worker said stop.
    stopped: AtomicBool,
}

impl Transport {
    pub(super) fn new(url: String) -> Transport {
        Transport {
            url,
            retry_delay: delay_after,
            stopped: AtomicBool::new(false),
        }
    }

    /// Whether the Worker answered `403 {"stop": true}` on this route in this process.
    pub(super) fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    /// Posts `body`, retrying what may work later. `wanted` is asked (on a blocking thread)
    /// just before every attempt; `None` when it says no or the route is stopped before an
    /// attempt: nothing was sent and there is nothing to record.
    pub(super) async fn deliver<F>(&self, body: &str, wanted: F) -> Option<Status>
    where
        F: Fn() -> bool + Clone + Send + 'static,
    {
        for attempt in 0..=RETRIES {
            if attempt > 0 {
                tokio::time::sleep((self.retry_delay)(attempt - 1)).await;
            }
            // Re-read just before every send: the switch may have changed while waiting.
            let ask = wanted.clone();
            let on = tokio::task::spawn_blocking(ask).await.unwrap_or(false);
            if !on || self.stopped() {
                return None;
            }
            match post(&self.url, body, attempt + 1).await {
                Attempt::Answer(code, text) => match code {
                    200..=299 => return Some(Status::Http(code)),
                    403 if is_stop(&text) => {
                        tracing::info!(url = %self.url, "reports: the service asked senders to stop");
                        self.stopped.store(true, Ordering::Relaxed);
                        return Some(Status::Http(code));
                    }
                    429 | 500..=599 => {}
                    // Anything else will not change by asking again.
                    _ => return Some(Status::Http(code)),
                },
                Attempt::NoAnswer => {}
            }
        }
        Some(Status::NotSent)
    }
}

/// Everything a send needs. One per process in production; tests build their own.
struct Sender {
    transport: Transport,
    data_dir: PathBuf,
    log: SentLog,
    /// Whether the user has the switch on, read when asked (a file read).
    enabled: Box<dyn Fn() -> bool + Send + Sync>,
    /// The keys of the reports this process has taken in hand.
    seen: Mutex<HashSet<String>>,
}

impl Sender {
    fn new(
        url: String,
        data_dir: &Path,
        account_dir: &str,
        enabled: Box<dyn Fn() -> bool + Send + Sync>,
    ) -> Sender {
        Sender {
            transport: Transport::new(url),
            data_dir: data_dir.to_path_buf(),
            log: SentLog::new(data_dir, account_dir),
            enabled,
            seen: Mutex::new(HashSet::new()),
        }
    }

    /// Takes one drift event: sends its report when that is wanted. Never fails; what happened
    /// is in the record.
    async fn report(&'static self, event: &DriftEvent, account_kind: &str) {
        if event.kind != Kind::Breaking || self.transport.stopped() {
            return;
        }
        let key = format!("{}|{}|{}", event.endpoint, event.change.name(), event.path);
        // Files: off the runtime's threads.
        let wanted = tokio::task::spawn_blocking(move || (self.enabled)())
            .await
            .unwrap_or(false);
        if !wanted || !self.take(key) {
            return;
        }
        let dir = self.data_dir.clone();
        let Ok(install) = tokio::task::spawn_blocking(move || {
            install_id::current(&dir, &install_id::this_month())
        })
        .await
        else {
            return;
        };
        let report = ProblemReport::from_drift(event, account_kind, &install);
        let Ok(body) = serde_json::to_string(&report) else {
            return;
        };
        let status = self
            .transport
            .deliver(&body, move || (self.enabled)())
            .await;
        if let Some(status) = status {
            let entry = Entry {
                sent_at: iso_utc(now_ms()),
                status,
                report,
            };
            let _ = tokio::task::spawn_blocking(move || self.log.append(&entry)).await;
        }
    }

    /// `true` the first time a key is seen.
    fn take(&self, key: String) -> bool {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key)
    }
}

/// Whether a 403 body is `{"stop": true}`.
fn is_stop(body: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("stop").and_then(serde_json::Value::as_bool))
        .unwrap_or(false)
}

/// One POST of `body`. The request has no cookies, no token and no identity: only a content
/// type and the generic user agent.
async fn post(url: &str, body: &str, attempt: u32) -> Attempt {
    teams_proto::client::install_crypto_provider();
    let Ok(client) = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(TIMEOUT)
        .build()
    else {
        return Attempt::NoAnswer;
    };
    let req = client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body.to_owned());
    let mut rq = teams_proto::reqlog::Req::begin_str(&reqwest::Method::POST, url, attempt);
    let Ok(resp) = rq.send(req).await else {
        return Attempt::NoAnswer;
    };
    let code = resp.status().as_u16();
    // The answer's text is only needed for a 403; a body that cannot be read is empty.
    let text = rq.text(resp).await.unwrap_or_default();
    Attempt::Answer(code, text)
}

/// The URL in use: `IRONTEAMS_REPORTS_URL` when it is set and not empty.
fn url_from(over: Option<&str>) -> String {
    match over.map(str::trim) {
        Some(u) if !u.is_empty() => u.to_owned(),
        _ => DEFAULT_URL.to_owned(),
    }
}

/// The problem reports URL of this process ([`DEFAULT_URL`] or `IRONTEAMS_REPORTS_URL`).
pub(super) fn reports_url() -> String {
    url_from(compat::var("IRONTEAMS_REPORTS_URL").ok().as_deref())
}

/// The crash route next to a reports URL: a trailing `/v1/report` becomes `/v1/crash`; any
/// other URL gets `/v1/crash` after it, without a doubled `/`.
pub(super) fn crash_url(reports_url: &str) -> String {
    match reports_url.strip_suffix("/v1/report") {
        Some(base) => format!("{base}/v1/crash"),
        None => format!("{}/v1/crash", reports_url.trim_end_matches('/')),
    }
}

/// Whether an `IRONTEAMS_REPORTS` value turns reports off: only `off` does.
pub(super) fn is_off(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim().eq_ignore_ascii_case("off"))
}

/// Whether `IRONTEAMS_REPORTS=off` is set for this process: no crash and no problem reports.
pub(super) fn reports_off() -> bool {
    is_off(compat::var("IRONTEAMS_REPORTS").ok().as_deref())
}

static SENDER: OnceLock<Sender> = OnceLock::new();

/// Sets the sender up for the account this process runs. Call once, from `drift_store::start`.
/// `account_dir` is the account's folder name there.
pub fn init(data_dir: &Path, account_dir: &str) {
    let _ = SENDER.set(Sender::new(
        reports_url(),
        data_dir,
        account_dir,
        Box::new(|| !reports_off() && appearance::GeneralPrefs::load().send_problem_reports),
    ));
}

/// Called by `drift_store`'s sink for each counted difference, on the thread of the request, so
/// it only starts a task. Does nothing in demo mode and in tests, before [`init`], and outside
/// the tokio runtime.
pub fn on_drift(event: &DriftEvent, account_kind: &str) {
    if !crate::update_check::network_allowed() {
        return;
    }
    let (Some(sender), Ok(rt)) = (SENDER.get(), tokio::runtime::Handle::try_current()) else {
        return;
    };
    let (event, account_kind) = (event.clone(), account_kind.to_owned());
    rt.spawn(async move { sender.report(&event, &account_kind).await });
}

#[cfg(test)]
mod tests {
    use super::super::stub::stub;
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use teams_proto::drift::Change;
    use tokio::net::TcpListener;

    fn no_wait(_: u32) -> Duration {
        Duration::ZERO
    }

    /// A sender with the switch in `on`, kept for the life of the test process (the methods
    /// take `&'static self` so a task can own it).
    fn sender(url: &str, dir: &Path, on: &Arc<AtomicBool>) -> &'static Sender {
        let on = on.clone();
        let mut s = Sender::new(
            url.to_owned(),
            dir,
            "work",
            Box::new(move || on.load(Ordering::Relaxed)),
        );
        s.transport.retry_delay = no_wait;
        Box::leak(Box::new(s))
    }

    fn event(path: &str) -> DriftEvent {
        DriftEvent {
            endpoint: "conversation_list",
            kind: Kind::Breaking,
            path: path.into(),
            change: Change::Missing,
        }
    }

    fn record(dir: &Path) -> Vec<Entry> {
        super::super::sent_log::read_all(dir)
    }

    /// The drift report of a record line (every line these tests write is one).
    fn drift(e: &Entry) -> &ProblemReport {
        match &e.report {
            super::super::sent_log::SentReport::Drift(r) => r,
            other => panic!("not a drift report: {other:?}"),
        }
    }

    fn switch(on: bool) -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(on))
    }

    #[tokio::test]
    async fn off_sends_nothing_and_records_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(202, "")]).await;
        let s = sender(&srv.url, tmp.path(), &switch(false));
        s.report(&event("a.b"), "work").await;
        assert!(srv.requests.lock().unwrap().is_empty());
        assert!(record(tmp.path()).is_empty());
        assert!(
            !tmp.path().join("reports").exists(),
            "not even an install id is made"
        );
    }

    #[tokio::test]
    async fn on_sends_one_report_and_records_it_as_sent() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(202, "")]).await;
        let s = sender(&srv.url, tmp.path(), &switch(true));
        s.report(&event("a.b"), "personal").await;
        let reqs = srv.requests.lock().unwrap().clone();
        assert_eq!(reqs.len(), 1);
        assert!(reqs[0].starts_with("POST /v1/report "), "{}", reqs[0]);
        let lower = reqs[0].to_ascii_lowercase();
        assert!(lower.contains("content-type: application/json"), "{lower}");
        assert!(!lower.contains("authorization") && !lower.contains("cookie"));
        let body = reqs[0].split_once("\r\n\r\n").unwrap().1;
        let sent: ProblemReport = serde_json::from_str(body).unwrap();
        assert_eq!(sent.endpoint, "conversation_list");
        assert_eq!(sent.path, "a.b");
        assert_eq!(sent.change, "missing");
        assert_eq!(sent.account_kind, "personal");
        let rec = record(tmp.path());
        assert_eq!(rec.len(), 1);
        assert_eq!(rec[0].status, Status::Http(202));
        assert_eq!(drift(&rec[0]), &sent, "the record holds the report as sent");
    }

    #[tokio::test]
    async fn a_break_is_reported_once_per_process_and_informational_ones_never() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(202, "")]).await;
        let s = sender(&srv.url, tmp.path(), &switch(true));
        s.report(&event("a.b"), "work").await;
        s.report(&event("a.b"), "work").await;
        s.report(&event("a.c"), "work").await;
        let mut added = event("a.d");
        added.kind = Kind::Informational;
        added.change = Change::Added;
        s.report(&added, "work").await;
        assert_eq!(srv.requests.lock().unwrap().len(), 2);
        assert_eq!(record(tmp.path()).len(), 2);
    }

    #[tokio::test]
    async fn the_same_install_id_is_used_for_every_report_of_the_month() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(202, "")]).await;
        let s = sender(&srv.url, tmp.path(), &switch(true));
        s.report(&event("a"), "work").await;
        s.report(&event("b"), "work").await;
        let rec = record(tmp.path());
        assert_eq!(rec.len(), 2);
        assert_eq!(drift(&rec[0]).install, drift(&rec[1]).install);
    }

    #[tokio::test]
    async fn a_5xx_and_a_429_are_retried() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(503, ""), (429, ""), (202, "")]).await;
        let s = sender(&srv.url, tmp.path(), &switch(true));
        s.report(&event("a.b"), "work").await;
        assert_eq!(srv.requests.lock().unwrap().len(), 3);
        let rec = record(tmp.path());
        assert_eq!(rec.len(), 1, "one line for the report, not one per attempt");
        assert_eq!(rec[0].status, Status::Http(202));
    }

    #[tokio::test]
    async fn a_400_is_recorded_and_not_retried() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(400, "")]).await;
        let s = sender(&srv.url, tmp.path(), &switch(true));
        s.report(&event("a.b"), "work").await;
        assert_eq!(srv.requests.lock().unwrap().len(), 1);
        let rec = record(tmp.path());
        assert_eq!(rec[0].status, Status::Http(400));
        assert!(!rec[0].status.delivered());
    }

    #[tokio::test]
    async fn a_stop_answer_ends_all_sending_for_the_process() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(403, r#"{"stop":true}"#)]).await;
        let s = sender(&srv.url, tmp.path(), &switch(true));
        s.report(&event("a.b"), "work").await;
        assert!(s.transport.stopped());
        s.report(&event("a.c"), "work").await;
        assert_eq!(srv.requests.lock().unwrap().len(), 1, "no retry, no next");
        assert_eq!(record(tmp.path()).len(), 1);
    }

    #[tokio::test]
    async fn a_403_that_is_not_a_stop_does_not_stop_sending() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(403, r#"{"error":"nope"}"#), (202, "")]).await;
        let s = sender(&srv.url, tmp.path(), &switch(true));
        s.report(&event("a.b"), "work").await;
        assert!(!s.transport.stopped());
        s.report(&event("a.c"), "work").await;
        assert_eq!(srv.requests.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn when_every_attempt_fails_the_report_is_recorded_as_not_sent() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(500, "")]).await;
        let s = sender(&srv.url, tmp.path(), &switch(true));
        s.report(&event("a.b"), "work").await;
        // The first attempt and the retries, then it gives up.
        assert_eq!(srv.requests.lock().unwrap().len() as u32, 1 + RETRIES);
        let rec = record(tmp.path());
        assert_eq!(rec.len(), 1);
        assert_eq!(rec[0].status, Status::NotSent);
    }

    #[tokio::test]
    async fn no_answer_at_all_is_not_sent_too() {
        let tmp = tempfile::tempdir().unwrap();
        // A port nobody listens on.
        let closed = {
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            format!("http://{}/v1/report", l.local_addr().unwrap())
        };
        let s = sender(&closed, tmp.path(), &switch(true));
        s.report(&event("a.b"), "work").await;
        assert_eq!(record(tmp.path())[0].status, Status::NotSent);
    }

    #[tokio::test]
    async fn turning_the_switch_off_between_attempts_stops_the_retries_and_records_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let srv = stub(vec![(500, "")]).await;
        let on = switch(true);
        let flips = Arc::new(AtomicUsize::new(0));
        let mut s = Sender::new(
            srv.url.clone(),
            tmp.path(),
            "work",
            Box::new({
                let flips = flips.clone();
                let on = on.clone();
                // On for the check before the first send and the one before its first attempt.
                move || {
                    let n = flips.fetch_add(1, Ordering::Relaxed);
                    n < 2 && on.load(Ordering::Relaxed)
                }
            }),
        );
        s.transport.retry_delay = no_wait;
        let s: &'static Sender = Box::leak(Box::new(s));
        s.report(&event("a.b"), "work").await;
        assert_eq!(srv.requests.lock().unwrap().len(), 1);
        assert!(record(tmp.path()).is_empty());
    }

    #[test]
    fn the_url_can_be_replaced_by_the_environment() {
        assert_eq!(url_from(None), DEFAULT_URL);
        assert_eq!(url_from(Some("  ")), DEFAULT_URL);
        assert_eq!(
            url_from(Some(" http://localhost:8787/v1/report ")),
            "http://localhost:8787/v1/report"
        );
        assert!(DEFAULT_URL.starts_with("https://") && DEFAULT_URL.ends_with("/v1/report"));
    }

    #[test]
    fn the_crash_url_sits_next_to_the_reports_url() {
        assert_eq!(
            crash_url(DEFAULT_URL),
            "https://ironteams-drift.mohamedeslam0419.workers.dev/v1/crash"
        );
        assert_eq!(
            crash_url("http://127.0.0.1:8787/v1/report"),
            "http://127.0.0.1:8787/v1/crash"
        );
        assert_eq!(
            crash_url("http://127.0.0.1:8787"),
            "http://127.0.0.1:8787/v1/crash"
        );
        assert_eq!(
            crash_url("http://127.0.0.1:8787/"),
            "http://127.0.0.1:8787/v1/crash"
        );
    }

    #[test]
    fn only_off_turns_reports_off() {
        assert!(is_off(Some("off")) && is_off(Some(" OFF ")));
        for v in [None, Some(""), Some("on"), Some("0"), Some("false")] {
            assert!(!is_off(v), "{v:?}");
        }
    }

    #[tokio::test]
    async fn a_stop_on_one_route_leaves_another_route_sending() {
        let srv = stub(vec![(403, r#"{"stop":true}"#), (202, "")]).await;
        let mut crash = Transport::new(srv.url.clone());
        crash.retry_delay = no_wait;
        let drift = Transport::new(srv.url.clone());
        assert_eq!(crash.deliver("{}", || true).await, Some(Status::Http(403)));
        assert!(crash.stopped() && !drift.stopped());
        assert_eq!(crash.deliver("{}", || true).await, None, "stopped");
        assert_eq!(drift.deliver("{}", || true).await, Some(Status::Http(202)));
        assert_eq!(srv.requests.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_stop_body_is_exactly_stop_true() {
        assert!(is_stop(r#"{"stop":true}"#));
        assert!(is_stop(r#"{"stop": true, "x": 1}"#));
        for body in ["", "{", r#"{"stop":false}"#, r#"{"stop":"true"}"#, "[]"] {
            assert!(!is_stop(body), "{body:?}");
        }
    }

    #[tokio::test]
    async fn nothing_is_sent_from_tests_or_before_init() {
        // `on_drift` is the entry the drift sink uses: tests are not allowed the network.
        on_drift(&event("a.b"), "work");
        assert!(SENDER.get().is_none());
    }
}
