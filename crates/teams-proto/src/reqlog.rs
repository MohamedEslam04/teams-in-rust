//! One log line for every HTTP request the client sends, and a summary every few minutes.
//!
//! A request is logged when it ends, at `debug` when it went well and at `warn` when it failed
//! (a status of 400 or more, a transport error, a timeout) or took 3 seconds or more:
//!
//! ```text
//! WARN teams_proto::http: http method=GET host=emea.ng.msg.teams.microsoft.com
//!   path=/v1/users/ME/conversations/..abcdef/messages status=503 ms=412 bytes=96 attempt=1
//!   cv=xYz12/AbC.0 req_id=0b1c...
//! ```
//!
//! An answer the caller expects is no warning: [`is_expected_miss`] names the ones every caller
//! shares (a guest's mailbox, a person without a manager or a picture, a tenant that forbids
//! `followedSites`), and [`Req::expect`] lets a caller name its own, such as the Teams free feed
//! that does not exist yet. They are logged at `debug`, whatever their status.
//!
//! Only ids that are safe go in (see [`crate::logsafe::path`]): no query string, no token, no
//! name, no message text, no address. `cv` and `req_id` are the correlation headers Teams
//! answers with (`ms-cv`, `x-ms-request-id`, `request-id`); a Microsoft support case or a server
//! log can be searched for them.
//!
//! The ordinary traffic is visible without a flood through the summary: every 5 minutes, at
//! `info`, one line per host with the number of requests, errors, slow ones and the p50 and p95
//! latency. It is written by the first request after the window ends ([`flush_summary`] writes
//! it at exit), so no task is needed.

use crate::logsafe;
use reqwest::header::HeaderMap;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use url::Url;

/// A request this slow is logged at `warn` even when it succeeded.
const SLOW: Duration = Duration::from_secs(3);
/// How long the summary window is.
const WINDOW: Duration = Duration::from_secs(300);
/// Most latencies kept per host in one window; the counts go on past it.
const MAX_SAMPLES: usize = 20_000;
/// Most hosts in one summary; the rest are counted under `(other)`.
const MAX_HOSTS: usize = 64;

/// Whether the caller expects this answer (`status`, body), so it is no fault: a plain function,
/// so a request carries it without holding anything.
pub type Expected = fn(u16, &str) -> bool;

/// One request being sent. Create it with [`Req::begin`] right before the send, send with
/// [`Req::send`] and read the body with [`Req::text`] or [`Req::bytes`], which write the line.
/// A request that is dropped some other way (an early return on a status, a cancelled future)
/// still writes its line, with what is known.
///
/// `send`, `text` and `bytes` return boxed futures for the same reason.
pub struct Req {
    s: Box<State>,
}

type Boxed<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

impl Req {
    /// A request to `url`; `attempt` counts from 1 (the resend after a 401 or a dropped
    /// connection is 2).
    pub fn begin(method: &reqwest::Method, url: &Url, attempt: u32) -> Req {
        Req {
            s: Box::new(State::begin(method, url, attempt)),
        }
    }

    /// [`Req::begin`] for a URL that is a string; one that does not parse is logged as `?`.
    pub fn begin_str(method: &reqwest::Method, url: &str, attempt: u32) -> Req {
        Req {
            s: Box::new(State::begin_str(method, url, attempt)),
        }
    }

    /// `host path`, for a log line of the caller's own.
    pub fn label(&self) -> String {
        self.s.label()
    }

    /// Marks the answers this caller expects: one that `expected` accepts is logged at `debug`
    /// even though its status is an error (see [`is_expected_miss`] for the ones all callers
    /// share). Never for an answer that is a fault of the caller or the service.
    pub fn expect(&mut self, expected: Expected) {
        self.s.expected = Some(expected);
    }

    /// Sends the request. A failure is logged here, at `warn`, with its kind (`timeout`,
    /// `connect`, ...) and the cause without the URL, and returned.
    pub fn send(
        &mut self,
        request: reqwest::RequestBuilder,
    ) -> Boxed<'_, Result<reqwest::Response, reqwest::Error>> {
        Box::pin(self.s.send(request))
    }

    /// Reads the body as text and writes the line (with the body size).
    pub fn text(self, resp: reqwest::Response) -> Boxed<'static, Result<String, reqwest::Error>> {
        Box::pin(State::text(*self.s, resp))
    }

    /// Reads the body and writes the line (with the body size).
    pub fn bytes(self, resp: reqwest::Response) -> Boxed<'static, Result<Vec<u8>, reqwest::Error>> {
        Box::pin(State::bytes(*self.s, resp))
    }

    /// Writes the line for an answer whose body is not read (or is read by the caller).
    pub fn done(&mut self, size: Option<usize>) {
        self.s.done(size);
    }
}

/// The state of a [`Req`], boxed so that a caller's future holds a pointer, not these fields (the
/// futures of the request functions are awaited from deep in the engine; they are big enough).
struct State {
    method: String,
    host: String,
    path: String,
    attempt: u32,
    start: Instant,
    status: Option<u16>,
    cv: Option<String>,
    req_id: Option<String>,
    logged: bool,
    /// The answer was one that only says "there is none" ([`is_expected_miss`], or what the caller
    /// marked with [`Req::expect`]): not a warning.
    expected_miss: bool,
    /// The caller's own list of expected answers.
    expected: Option<Expected>,
}

impl State {
    /// A request to `url`; `attempt` counts from 1 (the resend after a 401 or a dropped
    /// connection is 2).
    fn begin(method: &reqwest::Method, url: &Url, attempt: u32) -> State {
        let host = url.host_str().unwrap_or("?");
        let path = if logsafe::is_service_host(host) {
            logsafe::path(url.path())
        } else {
            "/<external>".to_owned()
        };
        State {
            method: method.as_str().to_owned(),
            host: logsafe::host(host),
            path,
            attempt,
            start: Instant::now(),
            status: None,
            cv: None,
            req_id: None,
            logged: false,
            expected_miss: false,
            expected: None,
        }
    }

    /// [`Req::begin`] for a URL that is a string; one that does not parse is logged as `?`.
    fn begin_str(method: &reqwest::Method, url: &str, attempt: u32) -> State {
        match Url::parse(url) {
            Ok(url) => State::begin(method, &url, attempt),
            Err(_) => State {
                method: method.as_str().to_owned(),
                host: "?".to_owned(),
                path: "?".to_owned(),
                attempt,
                start: Instant::now(),
                status: None,
                cv: None,
                req_id: None,
                logged: false,
                expected_miss: false,
                expected: None,
            },
        }
    }

    /// `host path`, for a log line of the caller's own.
    fn label(&self) -> String {
        format!("{} {}", self.host, self.path)
    }

    /// Sends the request. A failure is logged here, at `warn`, with its kind (`timeout`,
    /// `connect`, ...) and the cause without the URL, and returned.
    async fn send(
        &mut self,
        request: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, reqwest::Error> {
        self.start = Instant::now();
        match request.send().await {
            Ok(resp) => {
                self.status = Some(resp.status().as_u16());
                let (cv, req_id) = correlation(resp.headers());
                self.cv = cv;
                self.req_id = req_id;
                Ok(resp)
            }
            Err(e) => {
                self.emit(Outcome::Failed(describe(&e)), None);
                Err(e)
            }
        }
    }

    /// Reads the body as text and writes the line (with the body size).
    async fn text(mut self, resp: reqwest::Response) -> Result<String, reqwest::Error> {
        match resp.text().await {
            Ok(text) => {
                self.judge(&text);
                self.done(Some(text.len()));
                Ok(text)
            }
            Err(e) => {
                self.emit(Outcome::Failed(describe(&e)), None);
                Err(e)
            }
        }
    }

    /// Reads the body and writes the line (with the body size).
    async fn bytes(mut self, resp: reqwest::Response) -> Result<Vec<u8>, reqwest::Error> {
        match resp.bytes().await {
            Ok(bytes) => {
                if self.status.is_some_and(|s| s >= 400) {
                    self.judge(&String::from_utf8_lossy(&bytes));
                }
                self.done(Some(bytes.len()));
                Ok(bytes.to_vec())
            }
            Err(e) => {
                self.emit(Outcome::Failed(describe(&e)), None);
                Err(e)
            }
        }
    }

    /// Decides from the body whether the answer is one that is expected, so it is no warning.
    fn judge(&mut self, body: &str) {
        self.expected_miss = is_expected_miss(self.status, &self.path, body)
            || self
                .status
                .zip(self.expected)
                .is_some_and(|(status, expected)| status >= 400 && expected(status, body));
    }

    /// Writes the line for an answer whose body is not read (or is read by the caller).
    fn done(&mut self, size: Option<usize>) {
        // A body that was not read (a picture that answered 404 and was dropped) is judged by the
        // status and the path alone.
        if size.is_none() && !self.logged {
            self.judge("");
        }
        self.emit(Outcome::Answered, size);
    }

    fn emit(&mut self, outcome: Outcome, size: Option<usize>) {
        if self.logged {
            return;
        }
        self.logged = true;
        let ms = self.start.elapsed().as_millis() as u64;
        let failed = matches!(outcome, Outcome::Failed(_));
        let cancelled = matches!(outcome, Outcome::Cancelled);
        let level = if cancelled || self.expected_miss {
            Level::Debug
        } else {
            level_for(self.status, ms, failed)
        };
        if !cancelled {
            record(&self.host, ms, level == Level::Warn);
        }
        let status = self.status.unwrap_or(0);
        let bytes = size.map_or(-1, |s| s as i64);
        let cv = self.cv.as_deref().unwrap_or("-");
        let req_id = self.req_id.as_deref().unwrap_or("-");
        let err = match &outcome {
            Outcome::Failed(e) => e.as_str(),
            Outcome::Cancelled => "cancelled",
            Outcome::Answered => "-",
        };
        let (method, host, path, attempt) = (&self.method, &self.host, &self.path, self.attempt);
        macro_rules! line {
            ($mac:ident) => {
                tracing::$mac!(
                    target: "teams_proto::http",
                    %method, %host, %path, status, ms, bytes, attempt, cv, req_id, err,
                    "http"
                )
            };
        }
        match level {
            Level::Warn => line!(warn),
            Level::Debug => line!(debug),
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        if self.logged {
            return;
        }
        if self.status.is_some() {
            self.done(None);
        } else {
            // Dropped while waiting: the caller gave up (a view was closed, a task aborted).
            self.emit(Outcome::Cancelled, None);
        }
    }
}

enum Outcome {
    Answered,
    /// The caller dropped the request before an answer came: a closed view, an aborted task.
    Cancelled,
    Failed(String),
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Level {
    Warn,
    Debug,
}

/// `warn` for a failure, a status of 400 or more and a slow request; `debug` for the rest.
fn level_for(status: Option<u16>, ms: u64, failed: bool) -> Level {
    if failed || status.is_none_or(|s| s >= 400) || ms >= SLOW.as_millis() as u64 {
        Level::Warn
    } else {
        Level::Debug
    }
}

/// An answer that only says "there is none here" or "not for you", which is no fault: a guest's
/// mailbox call (404 `MailboxNotEnabledForRESTAPI`, see `Error::is_no_mailbox`), a person's
/// manager (a person without one answers 404), a person's picture (404 for a person who has none,
/// work and Teams free) and `me/followedSites` (403 where the tenant forbids it; the caller reads
/// the sites of the joined teams instead). Logged at `debug`, not `warn` (seen live 2026-12-04 and
/// 2026-12-05, where one session wrote a dozen such warnings).
fn is_expected_miss(status: Option<u16>, path: &str, body: &str) -> bool {
    match status {
        Some(404) => {
            body.contains("MailboxNotEnabledForRESTAPI")
                || (path.starts_with("/v1.0/users/") && path.ends_with("/manager"))
                || path.contains("/profilepicturev2")
        }
        Some(403) => path.ends_with("/me/followedSites"),
        _ => false,
    }
}

/// The correlation ids of an answer: `ms-cv` and `x-ms-request-id` (or `request-id`).
fn correlation(headers: &HeaderMap) -> (Option<String>, Option<String>) {
    let get = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(safe_id)
    };
    let req_id = get("x-ms-request-id").or_else(|| get("request-id"));
    (get("ms-cv"), req_id)
}

/// A correlation id as it is, when it looks like one (short, letters, digits and `-._:=+/`).
fn safe_id(v: &str) -> Option<String> {
    let v = v.trim();
    let ok = !v.is_empty()
        && v.len() <= 64
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._:=+/".contains(&b));
    ok.then(|| v.to_owned())
}

/// A transport error for the log: its kind and the causes below it. The text of the error
/// itself holds the URL, with its query, so it is left out.
pub fn describe(e: &reqwest::Error) -> String {
    let kind = if e.is_timeout() {
        "timeout"
    } else if e.is_connect() {
        "connect"
    } else if e.is_redirect() {
        "redirect"
    } else if e.is_body() {
        "body"
    } else if e.is_decode() {
        "decode"
    } else {
        "request"
    };
    let mut causes = Vec::new();
    let mut cur = std::error::Error::source(e);
    while let Some(c) = cur {
        causes.push(c.to_string());
        cur = c.source();
    }
    if causes.is_empty() {
        return kind.to_owned();
    }
    format!(
        "{kind}: {}",
        mask_addresses(&logsafe::text(&causes.join(": ")))
    )
}

/// Replaces every IP address (with or without a port) in `text` with `<ip>`.
fn mask_addresses(text: &str) -> String {
    text.split(' ')
        .map(|word| {
            let core = word.trim_matches(|c: char| matches!(c, '(' | ')' | ',' | ';' | '"' | '\''));
            let host = core.rsplit_once(':').map_or(core, |(h, _)| h);
            let is_ip = |s: &str| {
                s.trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok()
            };
            if is_ip(core) || is_ip(host) {
                word.replace(core, "<ip>")
            } else {
                word.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// What one host did in a window.
#[derive(Default)]
struct HostStats {
    count: u64,
    errors: u64,
    slow: u64,
    ms: Vec<u64>,
}

/// The requests of the current window, per host.
struct Stats {
    since: Instant,
    hosts: HashMap<String, HostStats>,
}

impl Stats {
    fn new(now: Instant) -> Stats {
        Stats {
            since: now,
            hosts: HashMap::new(),
        }
    }

    fn record(&mut self, host: &str, ms: u64, errored: bool) {
        let key = if self.hosts.contains_key(host) || self.hosts.len() < MAX_HOSTS {
            host
        } else {
            "(other)"
        };
        let h = self.hosts.entry(key.to_owned()).or_default();
        h.count += 1;
        if errored {
            h.errors += 1;
        }
        if ms >= SLOW.as_millis() as u64 {
            h.slow += 1;
        }
        if h.ms.len() < MAX_SAMPLES {
            h.ms.push(ms);
        }
    }

    /// The summary lines of the window, busiest host first, and a new empty window.
    fn take(&mut self, now: Instant) -> Vec<String> {
        let window = now.saturating_duration_since(self.since).as_secs();
        let mut hosts: Vec<(String, HostStats)> = self.hosts.drain().collect();
        self.since = now;
        hosts.sort_by(|a, b| b.1.count.cmp(&a.1.count).then_with(|| a.0.cmp(&b.0)));
        hosts
            .into_iter()
            .map(|(host, mut h)| {
                h.ms.sort_unstable();
                format!(
                    "http summary window_s={window} host={host} requests={} errors={} slow={} p50_ms={} p95_ms={} max_ms={}",
                    h.count,
                    h.errors,
                    h.slow,
                    percentile(&h.ms, 50),
                    percentile(&h.ms, 95),
                    h.ms.last().copied().unwrap_or(0),
                )
            })
            .collect()
    }
}

/// The `p`th percentile (nearest rank) of sorted `values`; 0 when there are none.
fn percentile(values: &[u64], p: usize) -> u64 {
    if values.is_empty() {
        return 0;
    }
    let rank = (p * values.len()).div_ceil(100).max(1);
    values[rank - 1]
}

static STATS: Mutex<Option<Stats>> = Mutex::new(None);

fn record(host: &str, ms: u64, errored: bool) {
    let now = Instant::now();
    let due = {
        let mut guard = STATS.lock().unwrap_or_else(|e| e.into_inner());
        let stats = guard.get_or_insert_with(|| Stats::new(now));
        stats.record(host, ms, errored);
        if now.saturating_duration_since(stats.since) >= WINDOW {
            Some(stats.take(now))
        } else {
            None
        }
    };
    for line in due.into_iter().flatten() {
        tracing::info!(target: "teams_proto::http", "{line}");
    }
}

/// Writes the summary of the window so far (at exit, so the last minutes are in the log).
pub fn flush_summary() {
    let lines = {
        let mut guard = STATS.lock().unwrap_or_else(|e| e.into_inner());
        guard.as_mut().map(|s| s.take(Instant::now()))
    };
    for line in lines.into_iter().flatten() {
        tracing::info!(target: "teams_proto::http", "{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_and_slow_requests_are_warnings_the_rest_debug() {
        assert_eq!(level_for(Some(200), 40, false), Level::Debug);
        assert_eq!(level_for(Some(204), 2999, false), Level::Debug);
        assert_eq!(level_for(Some(302), 40, false), Level::Debug);
        assert_eq!(level_for(Some(200), 3000, false), Level::Warn);
        assert_eq!(level_for(Some(404), 10, false), Level::Warn);
        assert_eq!(level_for(Some(503), 10, false), Level::Warn);
        assert_eq!(level_for(None, 10, true), Level::Warn);
        assert_eq!(level_for(None, 10, false), Level::Warn);
    }

    #[test]
    fn a_404_that_only_says_there_is_none_is_expected() {
        let mailbox = r#"{"error":{"code":"MailboxNotEnabledForRESTAPI"}}"#;
        assert!(is_expected_miss(Some(404), "/v1.0/me/calendars", mailbox));
        assert!(is_expected_miss(
            Some(404),
            "/v1.0/users/..532492/manager",
            "{}"
        ));
        // Another 404, another status, or another manager path is still a warning.
        assert!(!is_expected_miss(Some(404), "/v1.0/me/events/..abc", "{}"));
        assert!(!is_expected_miss(
            Some(403),
            "/v1.0/users/..1/manager",
            "{}"
        ));
        assert!(!is_expected_miss(Some(500), "/v1.0/me/calendars", mailbox));
        assert!(!is_expected_miss(Some(404), "/v1.0/me/manager", "{}"));
    }

    #[test]
    fn a_missing_picture_and_a_forbidden_followed_sites_are_expected() {
        // A person without a picture: the work middle tier and Teams free both answer 404.
        for path in [
            "/api/mt/beta/users/..EzNWJh/profilepicturev2",
            "/api/mt/emea/beta/users/..x/profilepicturev2/..b2",
            "/api/mt/part/emea-02/beta/users/..x/profilepicturev2/teams/..c1",
        ] {
            assert!(is_expected_miss(Some(404), path, ""), "{path}");
            // Any other status of a picture call is a fault.
            assert!(!is_expected_miss(Some(500), path, ""), "{path}");
            assert!(!is_expected_miss(Some(401), path, ""), "{path}");
        }
        // A tenant that forbids the followed sites answers 403.
        assert!(is_expected_miss(Some(403), "/v1.0/me/followedSites", ""));
        assert!(!is_expected_miss(Some(404), "/v1.0/me/followedSites", ""));
        assert!(!is_expected_miss(Some(500), "/v1.0/me/followedSites", ""));
        // Another Graph path refused with 403 is still a warning.
        assert!(!is_expected_miss(Some(403), "/v1.0/me/drive/following", ""));
        assert!(!is_expected_miss(Some(403), "/v1.0/me/calendars", ""));
    }

    /// The feed of a Teams free account that has had no activity yet.
    fn missing_feed(status: u16, body: &str) -> bool {
        status == 404 && body.contains("LocationLookupFailed")
    }

    fn judged(mut req: Req, status: u16, body: &str) -> Req {
        req.s.status = Some(status);
        req.s.judge(body);
        req
    }

    #[test]
    fn what_a_caller_expects_is_no_warning_and_nothing_else_is_hidden() {
        let url = Url::parse("https://msgapi.teams.live.com/v1/users/ME/conversations/x/messages")
            .unwrap();
        let get = reqwest::Method::GET;
        // Without the caller's mark the 404 stays a warning.
        let r = judged(Req::begin(&get, &url, 1), 404, "LocationLookupFailed");
        assert!(!r.s.expected_miss);
        // With it, the answer it names is expected ...
        let mut marked = Req::begin(&get, &url, 1);
        marked.expect(missing_feed);
        let r = judged(marked, 404, "{\"subCode\":\"LocationLookupFailed\"}");
        assert!(r.s.expected_miss);
        // ... and another answer of the same call is not.
        for (status, body) in [
            (404, "Conversation was not found"),
            (500, "LocationLookupFailed"),
            (200, "LocationLookupFailed"),
        ] {
            let mut marked = Req::begin(&get, &url, 1);
            marked.expect(missing_feed);
            assert!(!judged(marked, status, body).s.expected_miss, "{status}");
        }
    }

    #[test]
    fn an_answer_whose_body_is_not_read_is_judged_by_status_and_path() {
        let url = Url::parse("https://teams.live.com/api/mt/beta/users/8:live:x/profilepicturev2")
            .unwrap();
        let get = reqwest::Method::GET;
        let mut r = Req::begin(&get, &url, 1);
        r.s.status = Some(404);
        r.done(None);
        assert!(r.s.expected_miss);
        let mut r = Req::begin(&get, &url, 1);
        r.s.status = Some(500);
        r.done(None);
        assert!(!r.s.expected_miss);
    }

    #[test]
    fn percentiles_use_the_nearest_rank() {
        assert_eq!(percentile(&[], 50), 0);
        assert_eq!(percentile(&[7], 95), 7);
        let v: Vec<u64> = (1..=100).collect();
        assert_eq!(percentile(&v, 50), 50);
        assert_eq!(percentile(&v, 95), 95);
        assert_eq!(percentile(&[10, 20, 30, 40], 50), 20);
        assert_eq!(percentile(&[10, 20, 30, 40], 95), 40);
    }

    #[test]
    fn the_summary_counts_per_host_busiest_first_and_starts_over() {
        let t0 = Instant::now();
        let mut s = Stats::new(t0);
        for ms in [100, 200, 300, 4000] {
            s.record("a.example", ms, ms >= 4000);
        }
        s.record("b.example", 50, false);
        s.record("a.example", 150, true);
        let lines = s.take(t0 + Duration::from_secs(300));
        assert_eq!(lines.len(), 2);
        assert_eq!(
            lines[0],
            "http summary window_s=300 host=a.example requests=5 errors=2 slow=1 p50_ms=200 p95_ms=4000 max_ms=4000"
        );
        assert!(
            lines[1].contains("host=b.example requests=1 errors=0"),
            "{}",
            lines[1]
        );
        assert!(s.take(t0 + Duration::from_secs(600)).is_empty());
    }

    #[test]
    fn hosts_past_the_cap_are_counted_together() {
        let mut s = Stats::new(Instant::now());
        for i in 0..MAX_HOSTS + 5 {
            s.record(&format!("h{i}.example"), 1, false);
        }
        assert_eq!(s.hosts.len(), MAX_HOSTS + 1);
        assert_eq!(s.hosts["(other)"].count, 5);
    }

    #[test]
    fn a_correlation_id_is_kept_only_when_it_looks_like_one() {
        let mut h = HeaderMap::new();
        h.insert("ms-cv", "xYz12/AbC.0".parse().unwrap());
        h.insert(
            "request-id",
            "0b1c2d3e-4f50-6172-8394-a5b6c7d8e9f0".parse().unwrap(),
        );
        let (cv, id) = correlation(&h);
        assert_eq!(cv.as_deref(), Some("xYz12/AbC.0"));
        assert_eq!(id.as_deref(), Some("0b1c2d3e-4f50-6172-8394-a5b6c7d8e9f0"));
        h.insert("x-ms-request-id", "first".parse().unwrap());
        assert_eq!(correlation(&h).1.as_deref(), Some("first"));
        h.insert("ms-cv", "has spaces and \"quotes\"".parse().unwrap());
        assert_eq!(correlation(&h).0, None);
        h.insert("ms-cv", "x".repeat(65).parse().unwrap());
        assert_eq!(correlation(&h).0, None);
        assert_eq!(correlation(&HeaderMap::new()), (None, None));
    }

    #[test]
    fn addresses_in_an_error_text_are_hidden() {
        assert_eq!(
            mask_addresses("tcp connect error: Connection refused (os error 111) 10.0.0.7:443"),
            "tcp connect error: Connection refused (os error 111) <ip>"
        );
        assert_eq!(mask_addresses("to [::1]:8080 failed"), "to <ip> failed");
        assert_eq!(
            mask_addresses("dns error: no such host"),
            "dns error: no such host"
        );
    }

    #[test]
    fn a_request_logs_host_and_shortened_path_only() {
        let url = Url::parse(
            "https://emea.ng.msg.teams.microsoft.com/v1/users/ME/conversations/19%3Aabcdef0123456789abcdef%40thread.v2/messages?sig=SECRET",
        )
        .unwrap();
        let r = Req::begin(&reqwest::Method::GET, &url, 1);
        assert_eq!(
            r.label(),
            "emea.ng.msg.teams.microsoft.com /v1/users/ME/conversations/..abcdef/messages"
        );
        let r = Req::begin_str(&reqwest::Method::GET, "https://example.org/a/b?token=x", 1);
        assert_eq!(r.label(), "example.org /<external>");
        let r = Req::begin_str(&reqwest::Method::GET, "not a url", 1);
        assert_eq!(r.label(), "? ?");
    }

    #[test]
    fn a_flow_webhook_link_is_never_logged_with_its_signature_or_query() {
        // The Power Automate API call that returns the link, and the link itself (a host that
        // is not a service host: its path is not logged either).
        let api = "https://api.flow.microsoft.com/providers/Microsoft.ProcessSimple/environments/Default-0123456789abcdef/flows/0b1c2d3e-4f50-6172-8394-a5b6c7d8e9f0/triggers/manual/listCallbackUrl?api-version=2016-11-01&sig=TOPSECRETSIG123";
        let link = "https://prod-00.westus.logic.azure.com:443/workflows/0123456789abcdef/triggers/manual/paths/invoke?api-version=2016-06-01&sp=%2Ftriggers%2Fmanual%2Frun&sv=1.0&sig=TOPSECRETSIG123";
        for url in [api, link] {
            let r = Req::begin_str(&reqwest::Method::POST, url, 1);
            let label = r.label();
            assert!(
                !label.contains("TOPSECRETSIG123")
                    && !label.contains("sig")
                    && !label.contains('?'),
                "{label}"
            );
        }
        let r = Req::begin_str(&reqwest::Method::POST, api, 1);
        assert_eq!(
            r.label(),
            "api.flow.microsoft.com /providers/Microsoft.ProcessSimple/environments/..abcdef/flows/..d8e9f0/triggers/manual/listCallbackUrl"
        );
        let r = Req::begin_str(&reqwest::Method::POST, link, 1);
        assert_eq!(r.label(), "prod-00.westus.logic.azure.com /<external>");
    }

    #[tokio::test]
    async fn a_refused_connection_is_a_connect_error_without_the_address() {
        crate::client::install_crypto_provider();
        let client = reqwest::Client::new();
        let mut r = Req::begin_str(&reqwest::Method::GET, "http://127.0.0.1:1/path?secret=1", 1);
        let err = r
            .send(client.get("http://127.0.0.1:1/path?secret=1"))
            .await
            .unwrap_err();
        let text = describe(&err);
        assert!(text.starts_with("connect"), "{text}");
        assert!(
            !text.contains("127.0.0.1") && !text.contains("secret"),
            "{text}"
        );
    }
}
