//! Trouter: Teams' real-time push channel (socket.io v0 over a WebSocket).
//!
//! Flow: allocate an endpoint (`/v4/a`), socket.io handshake, open the WebSocket, authenticate,
//! register three apps with the registrar, then acknowledge every pushed request.

use crate::client::Client;
use crate::client_info::{CLIENT_VERSION, TROUTER_TCCV, USER_AGENT};
use crate::endpoints::Endpoint;
use crate::error::{Error, Result};
use crate::linklog::{Link, close_note};
use crate::model::{Event, events_from_payload, presence_events};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::io::Read;
use std::sync::LazyLock;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use tokio_tungstenite::tungstenite::{
    Message as WsMessage, client::IntoClientRequest, http::HeaderValue,
};

/// What the trouter task reports to the app.
#[derive(Debug, Clone, PartialEq)]
pub enum TrouterEvent {
    Connected,
    /// The server dropped events; refetch recent history.
    Resync,
    Disconnected(String),
    Event(Box<Event>),
}

/// A socket.io v0 frame (`type:id:endpoint:data`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Disconnect,
    Connect,
    Heartbeat,
    /// `3` — a pushed request (JSON with id/url/headers/body).
    Message(String),
    /// `5` — an event (JSON with name/args).
    Event(String),
    /// `6` — ack of one of our sequenced frames.
    Ack(String),
    Error(String),
    Noop,
}

/// Parses one socket.io v0 frame. Data may itself contain `:`.
pub fn parse_frame(s: &str) -> Option<Frame> {
    let mut parts = s.splitn(4, ':');
    let kind = parts.next()?;
    let _id = parts.next().unwrap_or_default();
    let _endpoint = parts.next().unwrap_or_default();
    let data = parts.next().unwrap_or_default().to_string();
    Some(match kind {
        "0" => Frame::Disconnect,
        "1" => Frame::Connect,
        "2" => Frame::Heartbeat,
        "3" => Frame::Message(data),
        "5" => Frame::Event(data),
        "6" => Frame::Ack(data),
        "7" => Frame::Error(data),
        "8" => Frame::Noop,
        _ => return None,
    })
}

/// How often a connection sends its `ping` event (the server acks each one).
pub const PING_EVERY: Duration = Duration::from_secs(30);
/// How long a connection may hear nothing (no frame, not even a ping's ack) before it is taken
/// for dead and reconnected: a half-open socket (a network change, a suspend) reports no error
/// until the kernel gives up, minutes later. rusty-teams (MIT) uses the same limit.
pub const SILENCE_LIMIT: Duration = Duration::from_secs(100);
/// How long the WebSocket may take to open; a connect into a dead network otherwise hangs the
/// reconnect loop.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// The reply `frame` needs as a socket.io v0 heartbeat: a heartbeat (`2::`) is answered with one.
pub fn heartbeat_reply(frame: &Frame) -> Option<&'static str> {
    matches!(frame, Frame::Heartbeat).then_some("2::")
}

/// Whether a connection that has heard nothing for `quiet` is dead ([`SILENCE_LIMIT`]).
pub fn is_silent(quiet: Duration) -> bool {
    quiet > SILENCE_LIMIT
}

/// Whether the machine slept between two ping ticks, from the wall clock read at each (`prev`,
/// `now`): tokio's clock stops while suspended, so after a resume neither the silence limit nor
/// the ping timer sees the time asleep, and the dead socket would be kept for another
/// [`SILENCE_LIMIT`] of awake time. A gap past two ping intervals means a resume (or a runtime
/// frozen that long): reconnect at once. A clock set back says nothing.
pub fn slept_between(prev: std::time::SystemTime, now: std::time::SystemTime) -> bool {
    now.duration_since(prev)
        .is_ok_and(|gap| gap > 2 * PING_EVERY)
}

/// A pushed request after decoding.
#[derive(Debug, Clone, PartialEq)]
pub struct PushRequest {
    pub id: i64,
    pub url: String,
    pub body: Value,
}

/// How large a pushed chat body may get when inflated.
const MAX_PUSH_BYTES: u64 = 32 * 1024 * 1024;
/// Base64 of gzip's magic and method (1f 8b 08). No JSON starts with `H`.
const GZIP_BASE64_MAGIC: &str = "H4sI";

fn b64(s: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD
        .decode(s.trim())
        .ok()
}

fn read_capped(r: impl Read, max_bytes: u64) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    r.take(max_bytes + 1).read_to_end(&mut out).ok()?;
    (out.len() as u64 <= max_bytes).then_some(out)
}

fn gunzip(data: &[u8], max_bytes: u64) -> Option<Vec<u8>> {
    read_capped(flate2::read::GzDecoder::new(data), max_bytes)
}

// Adapted from rusty-teams (MIT), crates/calling/src/push.rs `inflated_json`.
/// `cp` has been seen as zlib, raw deflate and gzip.
fn inflate_json(data: &[u8], max_bytes: u64) -> Option<Value> {
    let parse = |bytes: Option<Vec<u8>>| serde_json::from_slice::<Value>(&bytes?).ok();
    parse(read_capped(flate2::read::ZlibDecoder::new(data), max_bytes))
        .or_else(|| {
            parse(read_capped(
                flate2::read::DeflateDecoder::new(data),
                max_bytes,
            ))
        })
        .or_else(|| parse(gunzip(data, max_bytes)))
}

/// The JSON body of a pushed request: plain, or gzip+base64 (with or without the
/// `X-Microsoft-Skype-Content-Encoding: gzip` header, `gzip_header`), with a `cp` (zlib, raw
/// deflate or gzip) or `gp` (base64) wrapper unpacked, inflated to at most `max_bytes`. `Null`
/// when empty, `None` when unreadable. The calling trouter decodes its pushes with it too.
pub fn decode_body(raw: &str, gzip_header: bool, max_bytes: u64) -> Option<Value> {
    let text = if gzip_header || raw.starts_with(GZIP_BASE64_MAGIC) {
        String::from_utf8(gunzip(&b64(raw)?, max_bytes)?).ok()?
    } else {
        raw.to_owned()
    };
    if text.trim().is_empty() {
        return Some(Value::Null);
    }
    let body: Value = serde_json::from_str(&text).ok()?;
    if let Some(cp) = body.get("cp").and_then(Value::as_str) {
        return inflate_json(&b64(cp)?, max_bytes);
    }
    if let Some(gp) = body.get("gp").and_then(Value::as_str) {
        return serde_json::from_slice(&b64(gp)?).ok();
    }
    Some(body)
}

/// Decodes a `3:::` frame's JSON ([`decode_body`]). `None` only when it has no request id
/// (nothing to ack): a body that cannot be read is `Null`, so the push is still acked and the
/// server does not redeliver it.
pub fn decode_push(data: &str) -> Option<PushRequest> {
    let v: Value = serde_json::from_str(data).ok()?;
    let id = v.get("id")?.as_i64()?;
    let url = v
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let raw = v.get("body").and_then(Value::as_str).unwrap_or_default();
    let gz = v
        .get("headers")
        .and_then(|h| h.as_object())
        .and_then(|h| {
            h.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("X-Microsoft-Skype-Content-Encoding"))
        })
        .and_then(|(_, val)| val.as_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gzip"));
    let body = decode_body(raw, gz, MAX_PUSH_BYTES).unwrap_or_else(|| {
        tracing::warn!(url = %crate::logsafe::url(&url), "trouter push body could not be decoded");
        Value::Null
    });
    Some(PushRequest { id, url, body })
}

/// Ack frame for a pushed request.
pub fn ack_frame(id: i64) -> String {
    format!("3:::{}", json!({"id": id, "status": 200, "body": ""}))
}

/// Events carried by a decoded push.
pub fn events_from_push(p: &PushRequest) -> Vec<Event> {
    let path = p.url.rsplit('/').next().unwrap_or_default();
    if path == "messaging" {
        events_from_payload(&p.body)
    } else if path.contains("resence") {
        presence_events(&p.body)
    } else {
        vec![]
    }
}

/// Endpoint allocation returned by `/v4/a`.
#[derive(Debug, Clone)]
struct Allocation {
    socketio: String,
    surl: String,
    ccid: String,
    connectparams: serde_json::Map<String, Value>,
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

fn connect_query(a: &Allocation, epid: &str) -> String {
    let mut q = String::from("v=v4&");
    for (k, v) in &a.connectparams {
        let val = v
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| v.to_string());
        q.push_str(&format!("{}={}&", enc(k), enc(&val)));
    }
    let tc =
        json!({"cv": TROUTER_TCCV, "ua": "TeamsCDL", "hr": "", "v": CLIENT_VERSION}).to_string();
    let con_num = format!("{}_1", crate::time::now_ms());
    q.push_str(&format!(
        "tc={}&con_num={}&epid={}&ccid={}&auth=true&timeout=40&",
        enc(&tc),
        enc(&con_num),
        enc(epid),
        enc(&a.ccid)
    ));
    q
}

/// Registration body for one app.
pub fn registration_body(app_id: &str, template: &str, path: &str, registration_id: &str) -> Value {
    json!({
        "clientDescription": {
            "appId": app_id, "aesKey": "", "languageId": "en-US", "platform": "edge",
            "templateKey": template, "platformUIVersion": CLIENT_VERSION
        },
        "registrationId": registration_id,
        "nodeId": "",
        "transports": {"TROUTER": [{"context": "", "path": path, "ttl": 86400}]}
    })
}

async fn allocate(client: &Client) -> Result<Allocation> {
    let url = format!(
        "https://go.trouter.teams.microsoft.com/v4/a?epid={}",
        enc(client.epid())
    );
    let v = client
        .json(Endpoint::TrouterAllocate, reqwest::Method::POST, &url, None)
        .await?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    Ok(Allocation {
        socketio: s("socketio").unwrap_or_else(|| "https://go.trouter.teams.microsoft.com/".into()),
        surl: s("surl").ok_or_else(|| Error::Protocol("trouter allocation has no surl".into()))?,
        ccid: s("ccid").unwrap_or_default(),
        connectparams: v
            .get("connectparams")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
    })
}

/// Parses `retryAfter` (`"00:02:52.0065811"`) from a throttling response.
pub fn retry_after(body: &str) -> Option<Duration> {
    let v: Value = serde_json::from_str(body).ok()?;
    let s = v.get("retryAfter")?.as_str()?;
    let mut parts = s.split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let sec: f64 = parts.next()?.parse().ok()?;
    Some(Duration::from_secs_f64(h * 3600.0 + m * 60.0 + sec))
}

/// Registers, returning how long to wait before retrying when it fails (never fatal: the socket
/// stays open and registration is retried).
async fn register_or_retry(client: &Client, surl: &str) -> Option<Duration> {
    match register(client, surl).await {
        Ok(()) => None,
        Err(Error::Status {
            status: 429, body, ..
        }) => {
            let wait =
                retry_after(&body).unwrap_or(Duration::from_secs(120)) + Duration::from_secs(2);
            tracing::warn!(?wait, "trouter registration throttled");
            Some(wait)
        }
        Err(e) => {
            tracing::warn!(%e, "trouter registration failed");
            Some(Duration::from_secs(60))
        }
    }
}

/// What one connection's registrations tell the app. The connection counts as up only once a
/// registration went through: until then nothing is pushed to it, so a `Connected` before that
/// would show the user online while their messages wait for the periodic sync. A registration
/// that failed, or a `trouter.message_loss`, leaves a gap that the next successful registration
/// closes with a [`TrouterEvent::Resync`].
#[derive(Debug, Default)]
pub struct RegState {
    registered: bool,
    catch_up: bool,
}

impl RegState {
    /// The server said it dropped events: catch up once registered again.
    pub fn message_loss(&mut self) {
        self.catch_up = true;
    }

    /// The events one registration attempt's result (`ok`) gives: the first success
    /// [`TrouterEvent::Connected`], a success after a failure or a message loss
    /// [`TrouterEvent::Resync`] too; a failure nothing.
    pub fn outcome(&mut self, ok: bool) -> Vec<TrouterEvent> {
        if !ok {
            self.catch_up = true;
            return vec![];
        }
        let mut events = vec![];
        if !self.registered {
            self.registered = true;
            events.push(TrouterEvent::Connected);
        }
        if std::mem::take(&mut self.catch_up) {
            events.push(TrouterEvent::Resync);
        }
        events
    }
}

async fn register(client: &Client, surl: &str) -> Result<()> {
    let regs = [
        (
            "NextGenCalling",
            "DesktopNgc_2.3:SkypeNgc",
            format!("{surl}NGCallManagerWin"),
            uuid::Uuid::new_v4().to_string(),
        ),
        (
            "SkypeSpacesWeb",
            "SkypeSpacesWeb_2.3",
            format!("{surl}SkypeSpacesWeb"),
            uuid::Uuid::new_v4().to_string(),
        ),
        // Must be last: this registration delivers chat events.
        (
            "TeamsCDLWebWorker",
            "TeamsCDLWebWorker_2.1",
            surl.to_string(),
            client.epid().to_string(),
        ),
    ];
    for (app, template, path, reg_id) in regs {
        let body = registration_body(app, template, &path, &reg_id);
        client
            .json(
                Endpoint::TrouterRegister,
                reqwest::Method::POST,
                "https://teams.microsoft.com/registrar/prod/V2/registrations",
                Some(&body),
            )
            .await?;
    }
    Ok(())
}

fn activity_cv() -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    format!("{}.0.1", &id[..22])
}

/// Whether the user is at the keyboard, as the trouter connections tell the presence service.
/// This device's presence endpoint is registered with `activityReporting: "Transport"`
/// (`presence::endpoint_body`), so the service takes its activity from the trouter's
/// `user.activity` events, as Teams web does (rusty-teams `realtime/native.rs`): an inactive here
/// is what turns the user Away. One value for the process: the keyboard belongs to the machine.
static USER_ACTIVE: LazyLock<watch::Sender<bool>> = LazyLock::new(|| watch::Sender::new(true));

/// The `surl` of the open trouter connection (`None` while there is none): the address the
/// services that push (presence) are told to deliver to. A new connection has a new one.
static SURL: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn current_surl() -> Option<String> {
    SURL.lock().unwrap().clone()
}

fn set_surl(surl: Option<String>) {
    *SURL.lock().unwrap() = surl;
}

/// Records whether the user is at the keyboard; a change goes out on every trouter connection at
/// once, and the current value on every (re)connect. The same value again sends nothing.
pub fn set_user_active(active: bool) {
    USER_ACTIVE.send_if_modified(|now| std::mem::replace(now, active) != active);
}

/// Follows [`set_user_active`] (for the calling crate's own trouter connection).
pub fn user_activity() -> watch::Receiver<bool> {
    USER_ACTIVE.subscribe()
}

/// The `user.activity` event telling the service whether the user is active.
pub fn activity_event(active: bool) -> Value {
    let state = if active { "active" } else { "inactive" };
    json!({"name": "user.activity", "args": [{"state": state, "cv": activity_cv()}]})
}

/// Runs the trouter connection forever, reconnecting with backoff. Events go to `tx`; the task
/// ends when the receiver is dropped. A personal (Teams free) account has no known trouter yet,
/// so it polls instead ([`poll`]).
pub async fn run(client: Client, tx: mpsc::UnboundedSender<TrouterEvent>) {
    if client.is_personal() {
        return poll(client, tx, POLL_EVERY).await;
    }
    let mut backoff = 1u64;
    let mut link = Link::new("trouter");
    loop {
        let started = tokio::time::Instant::now();
        link.attempt();
        let reason = match connect_once(&client, &tx, &mut link).await {
            Ok(()) => "closed".to_string(),
            Err(e) => e.to_string(),
        };
        set_surl(None);
        if tx.send(TrouterEvent::Disconnected(reason.clone())).is_err() {
            return;
        }
        link.down(&reason);
        if started.elapsed() > Duration::from_secs(120) {
            backoff = 1;
        }
        link.retry(Duration::from_secs(backoff));
        tokio::time::sleep(Duration::from_secs(backoff)).await;
        backoff = (backoff * 2).min(60);
    }
}

/// How often a personal account polls the chat service.
pub const POLL_EVERY: Duration = Duration::from_secs(20);

/// What one poll of the chat service got.
#[derive(Debug, Clone, PartialEq)]
pub enum PollOutcome {
    /// It answered.
    Answered,
    /// It refused for its quota (429) and asked to wait this long: it is reachable.
    Throttled(Duration),
    /// No answer, or an error answer.
    Failed(String),
}

/// What one poll changes: its outcome and whether the service answered last time (`connected`)
/// give the new state, the event to report and the wait before the next poll. A first answer
/// says [`TrouterEvent::Connected`], every later one [`TrouterEvent::Resync`] (the app reads the
/// chat list and the open chat again), and the first failure after an answer
/// [`TrouterEvent::Disconnected`]. A throttled poll changes nothing (the service is there, it
/// just asks for less) and waits as long as it was asked to, at least `every`.
pub fn poll_step(
    connected: bool,
    got: PollOutcome,
    every: Duration,
) -> (bool, Option<TrouterEvent>, Duration) {
    match (got, connected) {
        (PollOutcome::Answered, false) => (true, Some(TrouterEvent::Connected), every),
        (PollOutcome::Answered, true) => (true, Some(TrouterEvent::Resync), every),
        (PollOutcome::Throttled(wait), c) => (c, None, wait.max(every)),
        (PollOutcome::Failed(reason), true) => {
            (false, Some(TrouterEvent::Disconnected(reason)), every)
        }
        (PollOutcome::Failed(_), false) => (false, None, every),
    }
}

/// The wait a throttled poll is asked for when the answer names none.
const POLL_THROTTLED_WAIT: Duration = Duration::from_secs(60);

/// The real-time stand-in of a personal account until its push channel is known: asks the chat
/// service for its newest conversation every `every` and reports the result as [`poll_step`]
/// says. The probe is never answered from a cache (the property bag the own MRI comes from is
/// cached five minutes, which kept an offline account "connected", and its read quota of ten per
/// 30 minutes made false disconnects). New messages then come from the resync the app does on
/// [`TrouterEvent::Resync`], up to `every` late; typing and incoming calls do not come at all.
/// Ends when the receiver is dropped.
pub async fn poll(client: Client, tx: mpsc::UnboundedSender<TrouterEvent>, every: Duration) {
    tracing::info!(
        every_s = every.as_secs(),
        "personal account: polling the chat service"
    );
    let mut connected = false;
    loop {
        let got = match client.conversations(0, 1).await {
            Ok(_) => PollOutcome::Answered,
            Err(e @ Error::Status { status: 429, .. }) => {
                let wait = e.retry_after().unwrap_or(POLL_THROTTLED_WAIT);
                tracing::info!(wait_s = wait.as_secs(), "personal poll throttled");
                PollOutcome::Throttled(wait)
            }
            Err(e) => {
                let reason = e.to_string();
                tracing::debug!(reason = %crate::logsafe::text(&reason), "personal poll failed");
                PollOutcome::Failed(reason)
            }
        };
        let (now, ev, wait) = poll_step(connected, got, every);
        connected = now;
        if let Some(ev) = ev
            && tx.send(ev).is_err()
        {
            return;
        }
        tokio::time::sleep(wait).await;
    }
}

async fn connect_once(
    client: &Client,
    tx: &mpsc::UnboundedSender<TrouterEvent>,
    link: &mut Link,
) -> Result<()> {
    client.ensure_fresh().await?;
    let alloc = allocate(client).await?;
    link.step("allocate");
    set_surl(Some(alloc.surl.clone()));
    let query = connect_query(&alloc, client.epid());
    let base = if alloc.socketio.ends_with('/') {
        alloc.socketio.clone()
    } else {
        format!("{}/", alloc.socketio)
    };
    let (status, hs) = client
        .request(
            reqwest::Method::GET,
            &format!("{base}socket.io/1/?{query}"),
            None,
            &[],
        )
        .await?;
    link.step("handshake");
    if status != 200 {
        return Err(Error::status("trouter_handshake", status, &hs));
    }
    let sid = hs.split(':').next().unwrap_or_default().to_string();
    if sid.is_empty() {
        return Err(Error::Protocol(
            "trouter handshake returned no session id".into(),
        ));
    }
    let ws_url = format!(
        "{}socket.io/1/websocket/{sid}?{query}",
        base.replacen("https://", "wss://", 1)
    );
    let mut req = ws_url
        .into_client_request()
        .map_err(|e| Error::Ws(Box::new(e)))?;
    let tokens = client.tokens().await;
    let hv = |s: &str| HeaderValue::from_str(s).map_err(|e| Error::Protocol(e.to_string()));
    req.headers_mut().insert("User-Agent", hv(USER_AGENT)?);
    if let Some(sk) = &tokens.skype {
        req.headers_mut().insert("X-Skypetoken", hv(sk)?);
    }
    // Through the system proxy, as every REST call goes: on a proxy-only network a direct
    // websocket never opened (calls audit 2026-12-16, edge #2).
    let (ws, _) = tokio::time::timeout(CONNECT_TIMEOUT, crate::proxy::connect_websocket(req))
        .await
        .map_err(|_| Error::Protocol("trouter websocket did not open in time".into()))?
        .map_err(|e| Error::Ws(Box::new(e)))?;
    link.step("websocket");
    let (mut sink, mut stream) = ws.split();
    let mut seq: u64 = 0;
    let mut next = |payload: Value| {
        seq += 1;
        format!("5:{seq}+::{payload}")
    };
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.tick().await;
    // When the server was last heard from: a half-open socket is only noticed by its silence.
    let mut heard = tokio::time::Instant::now();
    // The wall clock at the last ping tick: it runs on through a suspend ([`slept_between`]).
    let mut last_tick = std::time::SystemTime::now();
    let mut active = user_activity();
    // Activity goes out once authenticated; a change before then is sent with the connect.
    let mut ready = false;
    let mut last_loss_register: Option<tokio::time::Instant> = None;
    let mut reg = RegState::default();
    // Registration runs beside the read loop: its up to three requests of up to 60 s each would
    // otherwise leave frames, heartbeats and pings unanswered past the server's 40 s tolerance.
    // One at a time; dropping the set (the connection ends) aborts it.
    let mut registrations: JoinSet<Option<Duration>> = JoinSet::new();
    let register_beside = |set: &mut JoinSet<Option<Duration>>| {
        let (client, surl) = (client.clone(), alloc.surl.clone());
        set.spawn(async move { register_or_retry(&client, &surl).await });
    };
    let reregister = tokio::time::sleep(Duration::from_secs(86400 - 600));
    tokio::pin!(reregister);
    loop {
        tokio::select! {
            msg = stream.next() => {
                let Some(msg) = msg else {
                    link.closed_by(close_note(None));
                    return Ok(());
                };
                let msg = msg.map_err(|e| Error::Ws(Box::new(e)))?;
                heard = tokio::time::Instant::now();
                let text = match msg {
                    WsMessage::Text(t) => t.to_string(),
                    WsMessage::Close(frame) => {
                        link.closed_by(close_note(frame.as_ref().map(|f| (u16::from(f.code), &*f.reason))));
                        return Ok(());
                    }
                    _ => continue,
                };
                let frame = parse_frame(&text);
                if let Some(reply) = frame.as_ref().and_then(heartbeat_reply) {
                    sink.send(WsMessage::text(reply)).await.map_err(|e| Error::Ws(Box::new(e)))?;
                }
                match frame {
                    Some(Frame::Connect) => {
                        let auth = json!({"name": "user.authenticate", "args": [{
                            "headers": {"X-Ms-Test-User": "False", "Authorization": format!("Bearer {}", tokens.spaces.clone().unwrap_or_default()), "X-MS-Migration": "True"},
                            "connectparams": alloc.connectparams,
                        }]});
                        sink.send(WsMessage::text(format!("5:::{auth}"))).await.map_err(|e| Error::Ws(Box::new(e)))?;
                        let now = *active.borrow_and_update();
                        sink.send(WsMessage::text(next(activity_event(now)))).await.map_err(|e| Error::Ws(Box::new(e)))?;
                        ready = true;
                        link.step("socketio");
                        link.up();
                        tracing::info!(active = now, "trouter: connected, user activity sent");
                        if registrations.is_empty() {
                            register_beside(&mut registrations);
                        }
                    }
                    Some(Frame::Message(data)) => {
                        link.message();
                        if let Some(push) = decode_push(&data) {
                            sink.send(WsMessage::text(ack_frame(push.id))).await.map_err(|e| Error::Ws(Box::new(e)))?;
                            for ev in events_from_push(&push) {
                                if tx.send(TrouterEvent::Event(Box::new(ev))).is_err() { return Ok(()); }
                            }
                        }
                    }
                    Some(Frame::Event(data)) if data.contains("trouter.message_loss") => {
                        // The server dropped events. Re-register at most once a minute (more trips
                        // the registrar's throttling) and ask the app to catch up.
                        if last_loss_register.is_none_or(|t: tokio::time::Instant| t.elapsed() > Duration::from_secs(60)) {
                            last_loss_register = Some(tokio::time::Instant::now());
                            reg.message_loss();
                            if registrations.is_empty() {
                                register_beside(&mut registrations);
                            }
                        }
                    }
                    Some(Frame::Disconnect) => {
                        link.closed_by("socket.io disconnect frame");
                        return Ok(());
                    }
                    _ => {}
                }
            }
            _ = ping.tick() => {
                link.tick();
                let wall = std::time::SystemTime::now();
                if slept_between(last_tick, wall) {
                    return Err(Error::Protocol("trouter: the machine slept, reconnecting".into()));
                }
                last_tick = wall;
                if is_silent(heard.elapsed()) {
                    return Err(Error::Protocol(format!("trouter silent for {} s", heard.elapsed().as_secs())));
                }
                sink.send(WsMessage::text(next(json!({"name": "ping"})))).await.map_err(|e| Error::Ws(Box::new(e)))?;
            }
            Ok(()) = active.changed(), if ready => {
                let now = *active.borrow_and_update();
                sink.send(WsMessage::text(next(activity_event(now)))).await.map_err(|e| Error::Ws(Box::new(e)))?;
                tracing::info!(active = now, "trouter: user activity sent");
            }
            Some(done) = registrations.join_next() => {
                link.step("register");
                // A registration task that panicked is a failed one.
                let retry = done.unwrap_or(Some(Duration::from_secs(60)));
                reregister.as_mut().reset(tokio::time::Instant::now() + retry.unwrap_or(Duration::from_secs(86400 - 600)));
                for ev in reg.outcome(retry.is_none()) {
                    if tx.send(ev).is_err() { return Ok(()); }
                }
            }
            _ = &mut reregister, if registrations.is_empty() => {
                register_beside(&mut registrations);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_personal_poll_connects_resyncs_and_disconnects() {
        let every = POLL_EVERY;
        assert_eq!(
            poll_step(false, PollOutcome::Answered, every),
            (true, Some(TrouterEvent::Connected), every)
        );
        assert_eq!(
            poll_step(true, PollOutcome::Answered, every),
            (true, Some(TrouterEvent::Resync), every)
        );
        assert_eq!(
            poll_step(true, PollOutcome::Failed("offline".into()), every),
            (
                false,
                Some(TrouterEvent::Disconnected("offline".into())),
                every
            )
        );
        // Still failing: nothing new to say.
        assert_eq!(
            poll_step(false, PollOutcome::Failed("offline".into()), every),
            (false, None, every)
        );
    }

    // A Teams free account's 429 "10Per30Minutes" was taken for an outage: the app flapped to
    // Disconnected and polled on at once. A throttled service is reachable: nothing changes and
    // the next poll waits as asked.
    #[test]
    fn a_throttled_poll_keeps_the_state_and_waits_as_asked() {
        let every = POLL_EVERY;
        let asked = Duration::from_secs(300);
        assert_eq!(
            poll_step(true, PollOutcome::Throttled(asked), every),
            (true, None, asked)
        );
        assert_eq!(
            poll_step(false, PollOutcome::Throttled(asked), every),
            (false, None, asked)
        );
        // Asked for less than the usual interval: the usual interval.
        assert_eq!(
            poll_step(true, PollOutcome::Throttled(Duration::from_secs(1)), every),
            (true, None, every)
        );
    }
    // A failed registration reported Connected at once and its later success said nothing, so
    // messages pushed in the gap waited up to 20 minutes for the periodic sync.
    #[test]
    fn connected_waits_for_a_registration_and_a_late_one_catches_up() {
        let mut reg = RegState::default();
        assert_eq!(reg.outcome(false), vec![]);
        assert_eq!(
            reg.outcome(true),
            vec![TrouterEvent::Connected, TrouterEvent::Resync]
        );
        // Renewed while registered: nothing to say.
        assert_eq!(reg.outcome(true), vec![]);
        // The server dropped events: catch up once registered again.
        reg.message_loss();
        assert_eq!(reg.outcome(true), vec![TrouterEvent::Resync]);
        // A first registration that goes through at once: just Connected.
        assert_eq!(
            RegState::default().outcome(true),
            vec![TrouterEvent::Connected]
        );
    }
    use std::io::Write;

    #[test]
    fn frames() {
        assert_eq!(parse_frame("1::"), Some(Frame::Connect));
        assert_eq!(parse_frame("2::"), Some(Frame::Heartbeat));
        assert_eq!(
            parse_frame("3:::{\"a\":\"b:c\"}"),
            Some(Frame::Message("{\"a\":\"b:c\"}".into()))
        );
        assert_eq!(
            parse_frame("5:12+::{\"name\":\"x\"}"),
            Some(Frame::Event("{\"name\":\"x\"}".into()))
        );
        assert_eq!(parse_frame("6:::3+[]"), Some(Frame::Ack("3+[]".into())));
        assert_eq!(parse_frame("0::"), Some(Frame::Disconnect));
        assert_eq!(parse_frame("x::"), None);
    }

    // A socket.io v0 heartbeat is answered with one; nothing else is answered this way.
    #[test]
    fn a_heartbeat_is_answered() {
        assert_eq!(heartbeat_reply(&parse_frame("2::").unwrap()), Some("2::"));
        assert_eq!(heartbeat_reply(&parse_frame("1::").unwrap()), None);
        assert_eq!(heartbeat_reply(&parse_frame("6:::3+[]").unwrap()), None);
    }

    // A half-open socket (a network change, a suspend) got no error until the kernel gave up,
    // minutes later ("Connection timed out (os error 110)", live 2026-12-01), and every push
    // meanwhile was lost. Our pings are acked every 30 s, so a connection that has heard nothing
    // for longer than three of them is dead.
    #[test]
    fn a_connection_silent_past_three_pings_is_dead() {
        assert!(!is_silent(Duration::from_secs(31)));
        assert!(!is_silent(SILENCE_LIMIT));
        assert!(is_silent(SILENCE_LIMIT + Duration::from_secs(1)));
        assert!(!is_silent(3 * PING_EVERY));
    }

    // After a suspend tokio's clock had not moved, so a dead socket was kept for another 100 s
    // of awake time; the wall clock shows the sleep.
    #[test]
    fn a_wall_clock_gap_past_two_pings_is_a_resume() {
        let t = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000);
        assert!(!slept_between(t, t + PING_EVERY));
        assert!(!slept_between(t, t + 2 * PING_EVERY));
        assert!(slept_between(
            t,
            t + 2 * PING_EVERY + Duration::from_secs(1)
        ));
        assert!(slept_between(t, t + Duration::from_secs(3600)));
        // The clock was set back: no sleep to see.
        assert!(!slept_between(t, t - Duration::from_secs(3600)));
    }

    fn gz(s: &str) -> String {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(s.as_bytes()).unwrap();
        base64::engine::general_purpose::STANDARD.encode(e.finish().unwrap())
    }

    const PAYLOAD: &str = r#"{"resourceType":"NewMessage","resource":{"id":"1","conversationLink":"https://h/v1/users/ME/conversations/19:a@thread.v2","from":"https://h/contacts/8:orgid:x","imdisplayname":"Sara","composetime":"2026-11-18T11:24:38Z","messagetype":"RichText/Html","content":"<p>hi</p>"}}"#;

    #[test]
    fn decodes_plain_push() {
        let frame =
            json!({"id": 7, "url": "https://t/v4/f/x/messaging", "headers": {}, "body": PAYLOAD})
                .to_string();
        let p = decode_push(&frame).unwrap();
        assert_eq!(p.id, 7);
        let ev = events_from_push(&p);
        assert!(matches!(&ev[..], [Event::NewMessage(m)] if m.sender_name == "Sara"));
        assert_eq!(ack_frame(7), r#"3:::{"body":"","id":7,"status":200}"#);
    }

    #[test]
    fn decodes_gzip_header_push() {
        let frame = json!({"id": 1, "url": "https://t/messaging", "headers": {"X-Microsoft-Skype-Content-Encoding": "gzip"}, "body": gz(PAYLOAD)}).to_string();
        assert_eq!(events_from_push(&decode_push(&frame).unwrap()).len(), 1);
    }

    #[test]
    fn decodes_cp_and_gp_bodies() {
        let cp = json!({"cp": gz(PAYLOAD)}).to_string();
        let frame =
            json!({"id": 2, "url": "https://t/messaging", "headers": {}, "body": cp}).to_string();
        assert_eq!(events_from_push(&decode_push(&frame).unwrap()).len(), 1);
        let gp =
            json!({"gp": base64::engine::general_purpose::STANDARD.encode(PAYLOAD)}).to_string();
        let frame =
            json!({"id": 3, "url": "https://t/messaging", "headers": {}, "body": gp}).to_string();
        assert_eq!(events_from_push(&decode_push(&frame).unwrap()).len(), 1);
    }

    #[test]
    fn presence_push() {
        let body =
            json!({"presence": [{"mri": "8:orgid:a", "presence": {"availability": "Busy"}}]})
                .to_string();
        let frame = json!({"id": 4, "url": "https://t/x/TeamsUnifiedPresenceService", "headers": {}, "body": body}).to_string();
        assert_eq!(
            events_from_push(&decode_push(&frame).unwrap()),
            vec![Event::Presence {
                mri: "8:orgid:a".into(),
                availability: "Busy".into(),
                activity: String::new()
            }]
        );
    }

    // A push whose body could not be read was dropped without an ack, so the server
    // redelivered it; and a zlib `cp` body (seen by the calling trouter) was never read.
    #[test]
    fn an_unreadable_push_is_still_acked_and_carries_nothing() {
        assert!(decode_push("not json").is_none());
        assert!(decode_push(r#"{"url":"u","body":""}"#).is_none());
        let p = decode_push(r#"{"id":1,"url":"https://t/messaging","headers":{"X-Microsoft-Skype-Content-Encoding":"gzip"},"body":"!!!"}"#).unwrap();
        assert_eq!((p.id, &p.body), (1, &Value::Null));
        assert!(events_from_push(&p).is_empty());
        let p =
            decode_push(r#"{"id":2,"url":"https://t/messaging","headers":{},"body":"{not json"}"#)
                .unwrap();
        assert_eq!((p.id, &p.body), (2, &Value::Null));
    }

    #[test]
    fn decodes_zlib_and_raw_deflate_cp_bodies() {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(PAYLOAD.as_bytes()).unwrap();
        let zlib = base64::engine::general_purpose::STANDARD.encode(z.finish().unwrap());
        let mut d = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        d.write_all(PAYLOAD.as_bytes()).unwrap();
        let deflate = base64::engine::general_purpose::STANDARD.encode(d.finish().unwrap());
        for (id, cp) in [(5, zlib), (6, deflate)] {
            let body = json!({"cp": cp}).to_string();
            let frame =
                json!({"id": id, "url": "https://t/messaging", "headers": {}, "body": body})
                    .to_string();
            assert_eq!(events_from_push(&decode_push(&frame).unwrap()).len(), 1);
        }
    }

    #[test]
    fn parses_retry_after() {
        let d = retry_after(
            r#"{"code":42901,"retryAfter":"00:02:52.0065811","message":"Request was throttled"}"#,
        )
        .unwrap();
        assert_eq!(d.as_secs(), 172);
        assert!(retry_after("{}").is_none());
    }

    #[test]
    fn query_and_registration_shapes() {
        let mut cp = serde_json::Map::new();
        cp.insert("sr".into(), json!("abc"));
        let a = Allocation {
            socketio: "https://s/".into(),
            surl: "https://s/v4/f/x/".into(),
            ccid: "cc".into(),
            connectparams: cp,
        };
        let q = connect_query(&a, "ep");
        assert!(q.starts_with("v=v4&sr=abc&tc="));
        assert!(q.contains("&epid=ep&ccid=cc&auth=true&timeout=40&"));
        let r = registration_body(
            "TeamsCDLWebWorker",
            "TeamsCDLWebWorker_2.1",
            "https://s/v4/f/x/",
            "ep",
        );
        assert_eq!(r["transports"]["TROUTER"][0]["ttl"], 86400);
        assert_eq!(r["registrationId"], "ep");
        assert_eq!(activity_cv().len(), 26);
    }

    #[test]
    fn the_activity_event_carries_active_or_inactive() {
        let inactive = activity_event(false);
        assert_eq!(inactive["name"], "user.activity");
        assert_eq!(inactive["args"][0]["state"], "inactive");
        assert_eq!(inactive["args"][0]["cv"].as_str().unwrap().len(), 26);
        assert_eq!(activity_event(true)["args"][0]["state"], "active");
    }

    #[test]
    fn the_user_activity_wakes_the_connections_only_when_it_changes() {
        let mut seen = user_activity();
        seen.borrow_and_update();
        set_user_active(false);
        assert!(seen.has_changed().unwrap());
        assert!(!*seen.borrow_and_update());
        // The same answer again is no news: nothing is sent.
        set_user_active(false);
        assert!(!seen.has_changed().unwrap());
        set_user_active(true);
        assert!(*seen.borrow_and_update());
    }
}
