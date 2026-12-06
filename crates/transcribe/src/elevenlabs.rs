//! ElevenLabs speech to text (docs/designs/elevenlabs-stt.md, Technical Plan section 2): the HTTP
//! client, finding the host a key belongs to, the request, and the failure classes.
//!
//! The key is the user's own, paid one, so:
//! - The module has its own `reqwest::Client`, never `teams_proto::Client` (which follows
//!   redirects): redirects are never followed (`redirect::Policy::none()`), so the `xi-api-key`
//!   header never reaches another host; HTTPS only; the system proxy (reqwest's default, with the
//!   `system-proxy` feature the workspace turns on through teams-proto); a 10 s connect timeout;
//!   an answer is read up to 2 MB and dropped past that.
//! - Nothing is sent by a client made with `Cloud::new(true)` (the app passes its
//!   `external::suppressed()`: tests and demo mode): every call answers [`Failure::Offline`]
//!   ("Can't reach ElevenLabs."), as if the network were off, and sets no cool-off. Only a
//!   [`Cloud`] built by the tests' `Cloud::loopback` (plain http to a stated loopback port, the
//!   `testing` feature) sends anything then.
//! - Headers, bodies, the key and the transcript text are never logged: one `info!` line per
//!   request with the host, status, audio seconds, bytes sent, time and tries.
//! - Only a failed connection is tried again (nothing was uploaded, so nothing was billed), up to
//!   [`CONNECT_TRIES`] tries in all. Once a connection is made, a failure is final.
//!
//! Callers: [`ElevenLabs`], the engine both the desktop app's Transcribe queue and the MCP server's
//! `transcribe_voice` run (one [`Cloud`] per process: `speech::State` in the app); dictation and
//! Save key in the app (`speech_key.rs`: `find_host`, then `check_permission`).

use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use bytes::Bytes;
use stt::db::{Status, Stored, StoredSegment};
use stt::runner::Segment;

use crate::{Input, JobError, Seen, Watch};

/// The hosts a key can belong to, in the order they are asked: the global stack first, then the
/// US one and the data-residency stacks. A key answers 401 "data residency" on the others.
pub const HOSTS: [&str; 5] = [
    "api.elevenlabs.io",
    "api.us.elevenlabs.io",
    "api.eu.residency.elevenlabs.io",
    "api.in.residency.elevenlabs.io",
    "api.sg.residency.elevenlabs.io",
];
/// ElevenLabs' batch speech-to-text model (Gate E1 ran on it).
pub const MODEL: &str = "scribe_v3";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest answer read; a longer one is a server failure.
const MAX_ANSWER: usize = 2 * 1024 * 1024;
/// Cool-off after `BadKey`, `NoPermission` or `NoCredit` (or until the key is saved again).
const COOL_OFF_KEY: Duration = Duration::from_secs(10 * 60);
/// Cool-off after `Offline`.
const COOL_OFF_OFFLINE: Duration = Duration::from_secs(60);
/// Tries of one request in all; only a failed connection is tried again.
const CONNECT_TRIES: u32 = 3;
/// Wait before a failed connection is tried again.
const RETRY_PAUSE: Duration = Duration::from_secs(2);
/// The fixed part of a request's deadline; 4 s per second of audio come on top.
const DEADLINE_BASE: Duration = Duration::from_secs(30);
/// How often a request looks at the cancel flag, the deadline and the upload progress.
const TICK: Duration = Duration::from_millis(100);
/// Bytes handed to the connection at a time (the upload progress counts them).
const CHUNK: usize = 64 * 1024;
/// Dictation's sample rate (`Audio::Pcm16`).
const PCM_RATE: i64 = 16_000;
/// A pause between two words longer than this starts a new segment, in seconds.
const SEGMENT_GAP_S: f64 = 1.0;
const STT_PATH: &str = "/v1/speech-to-text";
const MODELS_PATH: &str = "/v1/models";

/// The deadline of one transcription: `base` (30 s in the app) plus 4 s per second of audio
/// (Gate E1 saw a 46 s message take 164 s on a slow link, almost all of it upload).
pub fn deadline(base: Duration, audio_ms: i64) -> Duration {
    base + Duration::from_millis(u64::try_from(audio_ms).unwrap_or(0).saturating_mul(4))
}

/// What Settings calls the stack a key belongs to: "global", "US", or "EU", "India" or
/// "Singapore data residency". Another host is named as it is.
pub fn region_name(host: &str) -> &str {
    match host {
        "api.elevenlabs.io" => "global",
        "api.us.elevenlabs.io" => "US",
        "api.eu.residency.elevenlabs.io" => "EU data residency",
        "api.in.residency.elevenlabs.io" => "India data residency",
        "api.sg.residency.elevenlabs.io" => "Singapore data residency",
        other => other,
    }
}

/// The audio to transcribe.
#[derive(Debug, Clone, Copy)]
pub enum Audio<'a> {
    /// A voice message's cached recording, sent unchanged, and its length (the deadline grows
    /// with it; the bytes are not decoded here).
    M4a { bytes: &'a [u8], audio_ms: i64 },
    /// 16 kHz mono samples (dictation), sent as 16-bit little-endian PCM
    /// (`file_format=pcm_s16le_16`).
    Pcm16(&'a [i16]),
}

impl Audio<'_> {
    fn audio_ms(&self) -> i64 {
        match self {
            Audio::M4a { audio_ms, .. } => *audio_ms,
            Audio::Pcm16(samples) => samples.len() as i64 * 1000 / PCM_RATE,
        }
    }

    /// The file part: name and bytes.
    fn file(&self) -> (&'static str, Vec<u8>) {
        match self {
            Audio::M4a { bytes, .. } => ("voice.m4a", bytes.to_vec()),
            Audio::Pcm16(samples) => (
                "dictation.pcm",
                samples.iter().flat_map(|s| s.to_le_bytes()).collect(),
            ),
        }
    }
}

/// Why ElevenLabs gave no transcript. The caller shows [`Failure::text`] and, when it can, goes
/// on with Whisper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// 401 `invalid_api_key` (or any other 401 that is not one of the two below).
    BadKey,
    /// 401 `missing_permissions`, or 403.
    NoPermission,
    /// 401 "data residency": the key belongs to another host. [`Cloud::transcribe`] finds the
    /// host again once and repeats; this comes back only when that did not help.
    WrongHost,
    /// 402 `insufficient_credits`.
    NoCredit,
    /// 429.
    Busy,
    /// 400, 413, 415 or 422: the audio (or, for `check_permission`, the missing file).
    BadAudio,
    /// Any other status (5xx, a redirect that was not followed, an unexpected 4xx), an answer
    /// over 2 MB or one that is not the expected JSON.
    Server(u16),
    /// No connection after every try, a connection that broke, demo mode or a test.
    Offline,
    /// No answer within the deadline.
    TooLong,
    /// The cancel flag was set.
    Cancelled,
}

impl Failure {
    /// The text the user sees.
    pub fn text(self) -> &'static str {
        match self {
            Failure::BadKey => "ElevenLabs refused the key. Check it in Settings › Speech to text.",
            Failure::NoPermission => {
                "This ElevenLabs key has no speech-to-text permission. Turn it on in ElevenLabs › Developers › API Keys."
            }
            // The design shows no text here (the host is found again); this is what is left
            // when that did not help.
            Failure::WrongHost => {
                "ElevenLabs doesn't accept this key on its server. Save the key again in Settings › Speech to text."
            }
            Failure::NoCredit => "No ElevenLabs credits left.",
            Failure::Busy => "ElevenLabs is busy (rate limit). Try again in a minute.",
            Failure::BadAudio => "ElevenLabs couldn't read this audio.",
            Failure::Server(_) => "ElevenLabs had a server error.",
            Failure::Offline => "Can't reach ElevenLabs.",
            Failure::TooLong => "ElevenLabs took too long.",
            Failure::Cancelled => "Cancelled.",
        }
    }

    /// How long ElevenLabs is not called again after this failure ([`Cloud::cooling`]).
    pub fn cools_off(self) -> Option<Duration> {
        match self {
            Failure::BadKey | Failure::NoPermission | Failure::NoCredit => Some(COOL_OFF_KEY),
            Failure::Offline => Some(COOL_OFF_OFFLINE),
            _ => None,
        }
    }
}

/// A transcript from ElevenLabs.
#[derive(Debug, Clone, PartialEq)]
pub struct CloudText {
    /// Words grouped at sentence ends and pauses over 1 s; `p` 1.0, `no_speech` 0.
    pub segments: Vec<Segment>,
    /// The time covered by words; 0 means no speech was found.
    pub speech_ms: i64,
    pub text: String,
    /// The host that answered. It differs from the one passed in when the key had moved (a 401
    /// "data residency" and a new host search): the caller stores it in place of the old one.
    pub host: String,
}

/// The ElevenLabs client of the engine. Cheap to share; one per engine.
pub struct Cloud {
    /// `None` when the client could not be built (logged): every call is then `Offline`.
    client: Option<reqwest::Client>,
    /// Tests only: plain http to this loopback port (the test client resolves every host name to
    /// loopback). `None` in the app: https to the real hosts, and nothing while `suppressed`.
    base: Option<u16>,
    /// Nothing may be sent (the app's tests and demo mode), unless `base` names a loopback port.
    suppressed: bool,
    /// Until when, and why, ElevenLabs is not called ([`Failure::cools_off`]).
    cool_off: Mutex<Option<(Instant, Failure)>>,
    retry_pause: Duration,
    deadline_base: Duration,
    /// Tests only: runs before each try of a request, with the try's number (from 1).
    #[cfg(test)]
    before_try: Option<Box<dyn Fn(u32) + Send + Sync>>,
}

/// The builder of the real client (`https_only` as given). Tests add `.resolve(..)` and
/// `.no_proxy()` and build it themselves.
pub fn client_builder(https_only: bool) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent("IronTeams")
        .https_only(https_only)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
}

/// What a request sends.
enum Payload {
    Get,
    Post { content_type: String, bytes: Bytes },
}

impl Payload {
    fn len(&self) -> u64 {
        match self {
            Payload::Get => 0,
            Payload::Post { bytes, .. } => bytes.len() as u64,
        }
    }
}

/// One request: where, what, and its limits.
struct Call<'a> {
    host: &'a str,
    path: &'a str,
    key: &'a str,
    payload: &'a Payload,
    audio_ms: i64,
    deadline: Instant,
    cancel: &'a AtomicBool,
    progress: &'a (dyn Fn(u8) + Sync),
}

/// How one try ended without an answer.
enum Step {
    /// The connection was not made: nothing was sent, so it may be tried again.
    Connect,
    Done(Failure),
}

impl Cloud {
    /// The real client: https to the real hosts. With `suppressed` (the app's tests and demo
    /// mode) it sends nothing and every call is `Offline`.
    pub fn new(suppressed: bool) -> Cloud {
        teams_proto::client::install_crypto_provider();
        let client = client_builder(true)
            .build()
            .map_err(|err| tracing::warn!(%err, "elevenlabs: could not build the HTTP client"))
            .ok();
        Cloud {
            client,
            base: None,
            suppressed,
            cool_off: Mutex::new(None),
            retry_pause: RETRY_PAUSE,
            deadline_base: DEADLINE_BASE,
            #[cfg(test)]
            before_try: None,
        }
    }

    /// Why ElevenLabs is not called now, when a failure's cool-off is still running.
    pub fn cooling(&self) -> Option<Failure> {
        let mut slot = self.cool_off.lock().unwrap_or_else(|e| e.into_inner());
        match *slot {
            Some((until, why)) if Instant::now() < until => Some(why),
            Some(_) => {
                *slot = None;
                None
            }
            None => None,
        }
    }

    /// Ends any cool-off: the key was saved again.
    pub fn clear_cool_off(&self) {
        *self.cool_off.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn note(&self, failure: Failure) {
        if let Some(wait) = failure.cools_off() {
            *self.cool_off.lock().unwrap_or_else(|e| e.into_inner()) =
                Some((Instant::now() + wait, failure));
        }
    }

    /// True when nothing may be sent: demo mode or a test, unless the test chose a loopback port.
    fn blocked(&self) -> bool {
        let blocked = self.base.is_none() && self.suppressed;
        if blocked {
            tracing::info!("elevenlabs: not sent (demo mode or test)");
        }
        blocked
    }

    fn url(&self, host: &str, path: &str) -> String {
        match self.base {
            None => format!("https://{host}{path}"),
            Some(port) => format!("http://{host}:{port}{path}"),
        }
    }

    /// The host this key belongs to, asked with `GET /v1/models` on each of [`HOSTS`] in order (no
    /// audio is sent). A 2xx, 402, 403 or 429, or a 401 `missing_permissions` (the key is known
    /// there but may not list models) picks the host; any other 401 goes on to the next one.
    /// When no host picks the key: the last failure of a host that could not answer (`Offline`,
    /// `Server`), else `BadKey`. Sets no cool-off (the Save path calls it).
    pub async fn find_host(&self, key: &str) -> Result<String, Failure> {
        if self.blocked() {
            return Err(Failure::Offline);
        }
        self.search_host(key, &AtomicBool::new(false)).await
    }

    async fn search_host(&self, key: &str, cancel: &AtomicBool) -> Result<String, Failure> {
        let mut unanswered = None;
        for host in HOSTS {
            let call = Call {
                host,
                path: MODELS_PATH,
                key,
                payload: &Payload::Get,
                audio_ms: 0,
                deadline: Instant::now() + self.deadline_base,
                cancel,
                progress: &|_: u8| {},
            };
            match self.send(&call).await {
                Ok((status, _)) if (200..300).contains(&status) => return Ok(host.to_owned()),
                Ok((401, body)) => {
                    if classify(401, &body) == Failure::NoPermission {
                        return Ok(host.to_owned());
                    }
                }
                Ok((402 | 403 | 429, _)) => return Ok(host.to_owned()),
                Ok((status, _)) => unanswered = Some(Failure::Server(status)),
                Err(Failure::Cancelled) => return Err(Failure::Cancelled),
                Err(failure) => unanswered = Some(failure),
            }
        }
        Err(unanswered.unwrap_or(Failure::BadKey))
    }

    /// Checks that the key may use speech to text on `host`: the request carries the fields but no
    /// file, so nothing is transcribed or billed. A missing-file answer (`BadAudio`: 400 or 422)
    /// means yes; 401 `missing_permissions` or 403 is `NoPermission`. Sets no cool-off.
    pub async fn check_permission(&self, key: &str, host: &str) -> Result<(), Failure> {
        if self.blocked() {
            return Err(Failure::Offline);
        }
        let boundary = boundary();
        let payload = Payload::Post {
            content_type: format!("multipart/form-data; boundary={boundary}"),
            bytes: Bytes::from(multipart(&boundary, &fields(false), None)),
        };
        let call = Call {
            host,
            path: STT_PATH,
            key,
            payload: &payload,
            audio_ms: 0,
            deadline: Instant::now() + self.deadline_base,
            cancel: &AtomicBool::new(false),
            progress: &|_: u8| {},
        };
        match self.send(&call).await? {
            (status, _) if (200..300).contains(&status) => Ok(()),
            (status, body) => match classify(status, &body) {
                Failure::BadAudio => Ok(()),
                failure => Err(failure),
            },
        }
    }

    /// Transcribes `audio` on `host` with `key`. `progress(0..=100)` follows the upload; setting
    /// `cancel` stops the request (`Cancelled`). The whole call, retries included, runs under
    /// [`deadline`]. On `WrongHost` the host is found again once and the request repeated there
    /// ([`CloudText::host`] then names the new host). During a cool-off nothing is sent and the
    /// failure that started it comes back; a failure with [`Failure::cools_off`] starts one.
    pub async fn transcribe(
        &self,
        key: &str,
        host: &str,
        audio: Audio<'_>,
        cancel: &AtomicBool,
        progress: impl Fn(u8) + Sync,
    ) -> Result<CloudText, Failure> {
        if let Some(why) = self.cooling() {
            tracing::info!(failure = ?why, "elevenlabs: not sent (cooling off)");
            return Err(why);
        }
        if self.blocked() {
            return Err(Failure::Offline);
        }
        let audio_ms = audio.audio_ms();
        let until = Instant::now() + deadline(self.deadline_base, audio_ms);
        let boundary = boundary();
        let (file_name, file) = audio.file();
        let fields = fields(matches!(audio, Audio::Pcm16(_)));
        let payload = Payload::Post {
            content_type: format!("multipart/form-data; boundary={boundary}"),
            bytes: Bytes::from(multipart(
                &boundary,
                &fields,
                Some((file_name, "application/octet-stream", &file)),
            )),
        };
        drop(file);
        let mut host = host.to_owned();
        let mut searched = false;
        loop {
            let call = Call {
                host: &host,
                path: STT_PATH,
                key,
                payload: &payload,
                audio_ms,
                deadline: until,
                cancel,
                progress: &progress,
            };
            let failure = match self.send(&call).await {
                Ok((status, body)) if (200..300).contains(&status) => match parse_answer(&body) {
                    Some(answer) => {
                        return Ok(CloudText {
                            segments: segments(&answer.words),
                            speech_ms: speech_ms(&answer.words),
                            text: answer.text.trim().to_owned(),
                            host,
                        });
                    }
                    None => Failure::Server(status),
                },
                Ok((status, body)) => classify(status, &body),
                Err(failure) => failure,
            };
            let failure = if failure == Failure::WrongHost && !searched {
                searched = true;
                match self.search_host(key, cancel).await {
                    Ok(found) if found != host => {
                        tracing::info!(host = %found, "elevenlabs: the key's host changed");
                        host = found;
                        continue;
                    }
                    Ok(_) => Failure::WrongHost,
                    Err(failure) => failure,
                }
            } else {
                failure
            };
            self.note(failure);
            return Err(failure);
        }
    }

    /// One request with connect-only retries, logged in one line (never the key, the headers or
    /// the bodies). Returns the status and the body (at most [`MAX_ANSWER`] bytes).
    async fn send(&self, call: &Call<'_>) -> Result<(u16, Vec<u8>), Failure> {
        let started = Instant::now();
        let (result, tries) = self.tries(call).await;
        tracing::info!(
            host = call.host,
            status = result.as_ref().map_or(0, |r| r.0),
            audio_s = call.audio_ms as f64 / 1000.0,
            bytes = call.payload.len(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            tries,
            failure = ?result.as_ref().err(),
            "elevenlabs: request"
        );
        result
    }

    async fn tries(&self, call: &Call<'_>) -> (Result<(u16, Vec<u8>), Failure>, u32) {
        let Some(client) = &self.client else {
            return (Err(Failure::Offline), 0);
        };
        let Ok(mut key) = reqwest::header::HeaderValue::from_str(call.key) else {
            return (Err(Failure::BadKey), 0);
        };
        key.set_sensitive(true);
        let url = self.url(call.host, call.path);
        let mut shown = None;
        for attempt in 1..=CONNECT_TRIES {
            if attempt > 1
                && let Err(failure) = self.pause(call).await
            {
                return (Err(failure), attempt - 1);
            }
            if call.cancel.load(Ordering::Relaxed) {
                return (Err(Failure::Cancelled), attempt - 1);
            }
            self.before_try(attempt);
            let sent = Arc::new(AtomicU64::new(0));
            let request = match call.payload {
                Payload::Get => client.get(&url),
                Payload::Post {
                    content_type,
                    bytes,
                } => client
                    .post(&url)
                    .header(reqwest::header::CONTENT_TYPE, content_type)
                    .header(reqwest::header::CONTENT_LENGTH, bytes.len())
                    .body(reqwest::Body::wrap(Upload {
                        data: bytes.clone(),
                        at: 0,
                        sent: sent.clone(),
                    })),
            }
            .header("xi-api-key", key.clone())
            .header(reqwest::header::ACCEPT, "application/json");
            match self
                .exchange(request, &url, attempt, call, &sent, &mut shown)
                .await
            {
                Ok(answer) => return (Ok(answer), attempt),
                Err(Step::Connect) => {}
                Err(Step::Done(failure)) => return (Err(failure), attempt),
            }
        }
        (Err(Failure::Offline), CONNECT_TRIES)
    }

    /// Tests: runs their hook before each try.
    #[cfg(test)]
    fn before_try(&self, attempt: u32) {
        if let Some(hook) = &self.before_try {
            hook(attempt);
        }
    }

    #[cfg(not(test))]
    fn before_try(&self, _attempt: u32) {}

    /// The wait before another connection try, watching the cancel flag and the deadline.
    async fn pause(&self, call: &Call<'_>) -> Result<(), Failure> {
        let until = Instant::now() + self.retry_pause;
        while Instant::now() < until {
            stopped(call)?;
            tokio::time::sleep(TICK.min(until.saturating_duration_since(Instant::now()))).await;
        }
        stopped(call)
    }

    /// Sends one try and reads its answer, every [`TICK`] reporting the upload and checking the
    /// cancel flag and the deadline.
    async fn exchange(
        &self,
        request: reqwest::RequestBuilder,
        url: &str,
        attempt: u32,
        call: &Call<'_>,
        sent: &AtomicU64,
        shown: &mut Option<u8>,
    ) -> Result<(u16, Vec<u8>), Step> {
        let total = call.payload.len();
        let report = |shown: &mut Option<u8>| {
            // A GET has no upload to report.
            if let Some(pct) = (sent.load(Ordering::Relaxed).min(total) * 100).checked_div(total)
                && *shown != Some(pct as u8)
            {
                *shown = Some(pct as u8);
                (call.progress)(pct as u8);
            }
        };
        let method = match call.payload {
            Payload::Get => reqwest::Method::GET,
            Payload::Post { .. } => reqwest::Method::POST,
        };
        let mut rq = teams_proto::reqlog::Req::begin_str(&method, url, attempt);
        let response = {
            let mut send = std::pin::pin!(rq.send(request));
            loop {
                tokio::select! {
                    response = &mut send => break response,
                    () = tokio::time::sleep(TICK) => {}
                }
                report(&mut *shown);
                stopped(call).map_err(Step::Done)?;
            }
        };
        let mut response = match response {
            Ok(response) => response,
            Err(err) if err.is_connect() => {
                tracing::debug!(error = %err.without_url(), "elevenlabs: no connection");
                return Err(Step::Connect);
            }
            Err(err) => {
                tracing::debug!(error = %err.without_url(), "elevenlabs: the request broke");
                return Err(Step::Done(Failure::Offline));
            }
        };
        report(&mut *shown);
        let status = response.status().as_u16();
        if response
            .content_length()
            .is_some_and(|n| n > MAX_ANSWER as u64)
        {
            return Err(Step::Done(Failure::Server(status)));
        }
        let mut body = Vec::new();
        loop {
            let chunk = tokio::select! {
                chunk = response.chunk() => chunk,
                () = tokio::time::sleep(TICK) => {
                    stopped(call).map_err(Step::Done)?;
                    continue;
                }
            };
            match chunk {
                Ok(Some(chunk)) => {
                    if body.len() + chunk.len() > MAX_ANSWER {
                        return Err(Step::Done(Failure::Server(status)));
                    }
                    body.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(_) => return Err(Step::Done(Failure::Offline)),
            }
        }
        rq.done(Some(body.len()));
        Ok((status, body))
    }
}

/// `Cancelled` when the flag is set, `TooLong` past the deadline.
fn stopped(call: &Call<'_>) -> Result<(), Failure> {
    if call.cancel.load(Ordering::Relaxed) {
        Err(Failure::Cancelled)
    } else if Instant::now() >= call.deadline {
        Err(Failure::TooLong)
    } else {
        Ok(())
    }
}

/// The request body, handed out in [`CHUNK`]s so the bytes taken by the connection can be counted.
struct Upload {
    data: Bytes,
    at: usize,
    sent: Arc<AtomicU64>,
}

impl http_body::Body for Upload {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<Result<http_body::Frame<Bytes>, Self::Error>>> {
        let this = self.get_mut();
        if this.at >= this.data.len() {
            return Poll::Ready(None);
        }
        let end = (this.at + CHUNK).min(this.data.len());
        let chunk = this.data.slice(this.at..end);
        this.at = end;
        this.sent.store(end as u64, Ordering::Relaxed);
        Poll::Ready(Some(Ok(http_body::Frame::data(chunk))))
    }

    fn is_end_stream(&self) -> bool {
        self.at >= self.data.len()
    }

    fn size_hint(&self) -> http_body::SizeHint {
        http_body::SizeHint::with_exact((self.data.len() - self.at) as u64)
    }
}

/// The text fields of a request, in order (as `scripts/stt-compare-e1.py` sends them, plus
/// `no_verbatim`); `pcm` adds `file_format=pcm_s16le_16`.
fn fields(pcm: bool) -> Vec<(&'static str, &'static str)> {
    let mut out = vec![
        ("model_id", MODEL),
        ("language_code", "ara"),
        ("secondary_language_codes", "eng"),
        ("tag_audio_events", "false"),
        ("diarize", "false"),
        ("no_verbatim", "true"),
    ];
    if pcm {
        out.push(("file_format", "pcm_s16le_16"));
    }
    out
}

/// A random multipart boundary (128 bits from the standard library's random hash keys).
fn boundary() -> String {
    use std::hash::{BuildHasher, Hasher};
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let half = || {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(nanos);
        h.finish()
    };
    format!("ironteams-{:016x}{:016x}", half(), half())
}

/// A `multipart/form-data` body: each text field, then the file part `file` when given
/// (`(file name, content type, bytes)`), then the closing boundary.
fn multipart(
    boundary: &str,
    fields: &[(&str, &str)],
    file: Option<(&str, &str, &[u8])>,
) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, value) in fields {
        out.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    if let Some((file_name, content_type, bytes)) = file {
        out.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; \
                 filename=\"{file_name}\"\r\nContent-Type: {content_type}\r\n\r\n"
            )
            .as_bytes(),
        );
        out.extend_from_slice(bytes);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    out
}

/// The failure class of a non-2xx answer. The body is ElevenLabs' error JSON,
/// `{"detail": {"type" or "status", "code", "message"}}` (or `"detail": "<message>"`); anything
/// else counts as no detail.
fn classify(status: u16, body: &[u8]) -> Failure {
    let detail = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("detail").cloned());
    let field = |name: &str| {
        detail
            .as_ref()
            .and_then(|d| d.get(name))
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
    };
    let message = match detail.as_ref().and_then(|d| d.as_str()) {
        Some(text) => text.to_ascii_lowercase(),
        None => field("message"),
    };
    let named = |code: &str| {
        ["code", "status", "type"]
            .iter()
            .any(|&name| field(name) == code)
    };
    match status {
        401 if named("missing_permissions") || message.contains("missing the permission") => {
            Failure::NoPermission
        }
        401 if message.contains("residency") => Failure::WrongHost,
        401 => Failure::BadKey,
        402 => Failure::NoCredit,
        403 => Failure::NoPermission,
        429 => Failure::Busy,
        400 | 413 | 415 | 422 => Failure::BadAudio,
        _ => Failure::Server(status),
    }
}

/// One item of the answer's `words`: a word, a `spacing` or an `audio_event`; times in seconds.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
struct Word {
    #[serde(default)]
    text: String,
    #[serde(default)]
    start: Option<f64>,
    #[serde(default)]
    end: Option<f64>,
    #[serde(default, rename = "type")]
    kind: String,
}

impl Word {
    /// A spoken word (anything that is not a spacing or an audio event).
    fn spoken(&self) -> bool {
        !matches!(self.kind.as_str(), "spacing" | "audio_event")
    }
}

#[derive(Debug, serde::Deserialize)]
struct Answer {
    #[serde(default)]
    text: String,
    #[serde(default)]
    words: Vec<Word>,
}

/// The JSON of a 2xx answer; `None` when it is not one.
fn parse_answer(body: &[u8]) -> Option<Answer> {
    serde_json::from_slice(body).ok()
}

fn ms(seconds: f64) -> i64 {
    (seconds * 1000.0).round() as i64
}

/// The words grouped into segments: a segment ends after a word ending in `.` `?` `؟` or `!`, or
/// before a word that starts more than 1 s after the previous one. Times are the first word's
/// start and the last word's end; spacings are kept in the text but not in the times; audio
/// events are dropped. `p` is 1.0 and `no_speech` 0 (ElevenLabs gives neither).
fn segments(words: &[Word]) -> Vec<Segment> {
    let mut out = Vec::new();
    let mut text = String::new();
    let mut span: Option<(f64, f64)> = None;
    let mut prev_end: Option<f64> = None;
    for word in words {
        match word.kind.as_str() {
            "audio_event" => continue,
            "spacing" => {
                if span.is_some() {
                    text.push_str(&word.text);
                }
                continue;
            }
            _ => {}
        }
        let start = word.start.or(prev_end).unwrap_or(0.0);
        let end = word.end.unwrap_or(start).max(start);
        if prev_end.is_some_and(|prev| start - prev > SEGMENT_GAP_S) {
            flush(&mut out, &mut text, &mut span);
        }
        span = Some(span.map_or((start, end), |(s, _)| (s, end)));
        text.push_str(&word.text);
        prev_end = Some(end);
        if word.text.trim_end().ends_with(['.', '?', '؟', '!']) {
            flush(&mut out, &mut text, &mut span);
        }
    }
    flush(&mut out, &mut text, &mut span);
    out
}

/// Ends the open segment, if it has any text.
fn flush(out: &mut Vec<Segment>, text: &mut String, span: &mut Option<(f64, f64)>) {
    let trimmed = text.trim();
    if let Some((start, end)) = span.take()
        && !trimmed.is_empty()
    {
        out.push(Segment {
            i: out.len() as u32,
            t0_ms: ms(start),
            t1_ms: ms(end),
            text: trimmed.to_owned(),
            p: 1.0,
            no_speech: 0.0,
        });
    }
    text.clear();
}

/// The time covered by spoken words, in ms.
fn speech_ms(words: &[Word]) -> i64 {
    words
        .iter()
        .filter(|w| w.spoken())
        .filter_map(|w| Some(ms(w.end?) - ms(w.start?)))
        .map(|d| d.max(0))
        .sum()
}

/// The transcript to store for an ElevenLabs answer: engine `elevenlabs`, model `scribe_v3`, no
/// helper version, and neutral numbers where Whisper has its confidence (`mean_p` and every `p`
/// 1, `no_speech` 0, no marks): the engine column, not these numbers, says that none exists. No
/// words is no speech.
pub fn cloud_stored(
    key: &str,
    text: &CloudText,
    audio_ms: i64,
    wall_ms: i64,
    created_ms: i64,
) -> Stored {
    Stored {
        object_id: key.to_owned(),
        status: if text.speech_ms > 0 && !text.segments.is_empty() {
            Status::Done
        } else {
            Status::NoSpeech
        },
        model: MODEL.to_owned(),
        helper_version: String::new(),
        created_ms,
        audio_ms,
        speech_ms: text.speech_ms,
        mean_p: 1.0,
        wall_ms,
        engine: stt::db::ENGINE_ELEVENLABS.to_owned(),
        segments: text
            .segments
            .iter()
            .enumerate()
            .map(|(idx, s)| StoredSegment {
                idx: u32::try_from(idx).unwrap_or(u32::MAX),
                t0_ms: s.t0_ms,
                t1_ms: s.t1_ms,
                text: s.text.clone(),
                p: 1.0,
                no_speech: 0.0,
                low: false,
            })
            .collect(),
    }
}

/// Called with the host the key belongs to when it was found (no host was known) or changed (a
/// "data residency" answer): the app keeps it in `general.json`.
pub type OnHost = Arc<dyn Fn(&str) + Send + Sync>;

/// The ElevenLabs engine: the user's key, the host it belongs to when known, and the shared
/// client (its cool-off is per process). No `Debug`: it holds the key, which is never logged,
/// never in an error and never returned.
pub struct ElevenLabs {
    cloud: Arc<Cloud>,
    key: String,
    host: Option<String>,
    on_host: Option<OnHost>,
}

impl ElevenLabs {
    pub fn new(cloud: Arc<Cloud>, key: String, host: Option<String>) -> ElevenLabs {
        ElevenLabs {
            cloud,
            key,
            host,
            on_host: None,
        }
    }

    /// Tells `f` the key's host when it is found or changes. Without it the host is only used.
    pub fn on_host(mut self, f: OnHost) -> ElevenLabs {
        self.on_host = Some(f);
        self
    }

    fn found(&self, host: &str) {
        if let Some(f) = &self.on_host {
            f(host);
        }
    }

    /// One voice message: its length (`input.audio_ms`, else decoded once, for the request's
    /// deadline and `input.max_ms`), the key's host (searched when none is known), then one
    /// request with the recording as it is. `watch` gets the upload's share as `Seen::Upload`.
    /// During a cool-off nothing is sent and the failure that started it comes back.
    pub async fn transcribe(
        &self,
        input: Input<'_>,
        cancel: Arc<AtomicBool>,
        watch: Watch,
    ) -> Result<Stored, JobError> {
        let started = Instant::now();
        if let Some(why) = self.cloud.cooling() {
            tracing::info!(failure = ?why, "speech: ElevenLabs is cooling off, nothing sent");
            return Err(JobError::Cloud(why));
        }
        let audio_ms = match input.audio_ms {
            Some(ms) => ms,
            None => crate::length_ms(input.bytes).await?,
        };
        if input.max_ms.is_some_and(|max| audio_ms > max) {
            tracing::info!(audio_ms, "speech: the voice message is over the length cap");
            return Err(JobError::ClipTooLong);
        }
        let audio_ms = i64::try_from(audio_ms).unwrap_or(i64::MAX);
        let host = match &self.host {
            Some(host) => host.clone(),
            None => match self.cloud.find_host(&self.key).await {
                Ok(host) => {
                    self.found(&host);
                    host
                }
                Err(failure) => return Err(JobError::Cloud(failure)),
            },
        };
        tracing::info!(audio_ms, "speech: sending a voice message to ElevenLabs");
        let answer = self
            .cloud
            .transcribe(
                &self.key,
                &host,
                Audio::M4a {
                    bytes: input.bytes,
                    audio_ms,
                },
                &cancel,
                move |pct| watch(Seen::Upload(pct)),
            )
            .await;
        match answer {
            Ok(text) => {
                if text.host != host {
                    self.found(&text.host);
                }
                let wall_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
                tracing::info!(
                    audio_ms,
                    wall_ms,
                    speech_ms = text.speech_ms,
                    chars = text.text.chars().count(),
                    "speech: ElevenLabs done"
                );
                Ok(cloud_stored(
                    input.object_id,
                    &text,
                    audio_ms,
                    wall_ms,
                    teams_proto::time::now_ms(),
                ))
            }
            Err(Failure::Cancelled) => Err(JobError::Cancelled),
            Err(failure) => Err(JobError::Cloud(failure)),
        }
    }
}

/// The loopback test server, its fixtures and `Cloud::loopback`: this crate's tests, and the
/// desktop app's through the `testing` feature.
#[cfg(any(test, feature = "testing"))]
pub mod testing;

#[cfg(test)]
mod tests;
