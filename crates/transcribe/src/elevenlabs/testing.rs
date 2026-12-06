//! Test support: a hand-written HTTP server on loopback with synthetic ElevenLabs answers, and a
//! [`Cloud`] that talks to it. This crate's tests use it, and so do the desktop app's (the
//! `testing` feature); nothing here runs in a release build.

use super::*;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};

/// A made-up key in ElevenLabs' shape.
pub const KEY: &str = "sk_test0123456789abcdef0123456789abcdef0123456789ab";

// Synthetic, shaped like ElevenLabs' docs; replace with a captured answer (date) before release.
pub const ANSWER: &str = r#"{
  "language_code": "ara",
  "language_probability": 0.98,
  "text": "بص الـ response جه؟ OK يا ريس Deploy بكرة.",
  "words": [
    {"text": "بص", "start": 0.12, "end": 0.40, "type": "word", "logprob": -0.05},
    {"text": " ", "start": 0.40, "end": 0.46, "type": "spacing", "logprob": 0.0},
    {"text": "الـ", "start": 0.46, "end": 0.60, "type": "word", "logprob": -0.21},
    {"text": " ", "start": 0.60, "end": 0.62, "type": "spacing", "logprob": 0.0},
    {"text": "response", "start": 0.62, "end": 1.10, "type": "word", "logprob": -0.02},
    {"text": " ", "start": 1.10, "end": 1.15, "type": "spacing", "logprob": 0.0},
    {"text": "جه؟", "start": 1.15, "end": 1.50, "type": "word", "logprob": -0.11},
    {"text": " ", "start": 1.50, "end": 2.00, "type": "spacing", "logprob": 0.0},
    {"text": "OK", "start": 2.00, "end": 2.30, "type": "word", "logprob": -0.01},
    {"text": " ", "start": 2.30, "end": 2.35, "type": "spacing", "logprob": 0.0},
    {"text": "يا", "start": 2.35, "end": 2.50, "type": "word", "logprob": -0.03},
    {"text": " ", "start": 2.50, "end": 2.55, "type": "spacing", "logprob": 0.0},
    {"text": "ريس", "start": 2.55, "end": 2.90, "type": "word", "logprob": -0.09},
    {"text": " ", "start": 2.90, "end": 4.30, "type": "spacing", "logprob": 0.0},
    {"text": "Deploy", "start": 4.30, "end": 4.80, "type": "word", "logprob": -0.04},
    {"text": " ", "start": 4.80, "end": 4.85, "type": "spacing", "logprob": 0.0},
    {"text": "بكرة.", "start": 4.85, "end": 5.40, "type": "word", "logprob": -0.06},
    {"text": "(laughs)", "start": 5.50, "end": 6.00, "type": "audio_event", "logprob": 0.0}
  ]
}"#;

// Synthetic, shaped like ElevenLabs' docs and the Gate E1 answers (docs/egm/
// concepts_brief_elevenlabs_stt.md); replace with captured answers (date) before release.
pub const INVALID_KEY: &str =
    r#"{"detail": {"status": "invalid_api_key", "message": "Invalid API key"}}"#;
pub const MISSING_PERMISSION: &str = r#"{"detail": {"status": "missing_permissions", "message": "The API key you used is missing the permission speech_to_text to execute this operation."}}"#;
pub const RESIDENCY: &str = r#"{"detail": {"status": "invalid_api_key", "message": "This API key belongs to a data residency stack. Use the API host of that stack."}}"#;
pub const NO_CREDITS: &str = r#"{"detail": {"type": "payment_required", "code": "insufficient_credits", "message": "You have 0 credits remaining."}}"#;
pub const FORBIDDEN: &str = r#"{"detail": {"type": "forbidden", "code": "insufficient_permissions", "message": "This key may not use this model."}}"#;
pub const RATE_LIMIT: &str = r#"{"detail": {"type": "rate_limited", "code": "rate_limit_exceeded", "message": "Too many requests."}}"#;
pub const BAD_AUDIO: &str = r#"{"detail": {"type": "invalid_request", "code": "invalid_audio_format", "message": "The audio file could not be decoded."}}"#;
pub const MISSING_FILE: &str = r#"{"detail": {"status": "invalid_parameters", "message": "Must provide either file or cloud_storage_url parameter."}}"#;
pub const SERVER_ERROR: &str = r#"{"detail": "Internal Server Error"}"#;
pub const MODELS: &str = r#"[{"model_id": "scribe_v3", "name": "Scribe v3"}]"#;

/// One request as the test server saw it.
#[derive(Debug, Clone)]
pub struct Req {
    /// The Host header without the port.
    pub host: String,
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Req {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

pub fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Reads one request: the head, then `Content-Length` bytes of body.
pub fn read_request(stream: &mut TcpStream) -> Option<Req> {
    let mut data = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    let head_end = loop {
        if let Some(at) = find(&data, b"\r\n\r\n") {
            break at + 4;
        }
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => return None,
            Ok(n) => data.extend_from_slice(&buf[..n]),
        }
    };
    let head = String::from_utf8_lossy(&data[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split_whitespace();
    let (method, path) = (first.next()?.to_owned(), first.next()?.to_owned());
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            Some((k.trim().to_owned(), v.trim().to_owned()))
        })
        .collect();
    let mut req = Req {
        host: String::new(),
        method,
        path,
        headers,
        body: data[head_end..].to_vec(),
    };
    req.host = req
        .header("host")
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default()
        .to_owned();
    let len: usize = req
        .header("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    while req.body.len() < len {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => req.body.extend_from_slice(&buf[..n]),
        }
    }
    Some(req)
}

/// A hand-written HTTP server on loopback, one request per connection: `handler` turns each
/// request into the raw reply.
pub struct Server {
    pub port: u16,
    seen: Arc<Mutex<Vec<Req>>>,
}

impl Server {
    pub fn start(handler: impl Fn(&Req) -> Vec<u8> + Send + Sync + 'static) -> Server {
        Server::on(TcpListener::bind("127.0.0.1:0").unwrap(), handler)
    }

    pub fn on(
        listener: TcpListener,
        handler: impl Fn(&Req) -> Vec<u8> + Send + Sync + 'static,
    ) -> Server {
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (log, handler) = (seen.clone(), Arc::new(handler));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let (log, handler) = (log.clone(), handler.clone());
                std::thread::spawn(move || {
                    let Some(req) = read_request(&mut stream) else {
                        return;
                    };
                    log.lock().unwrap().push(req.clone());
                    let _ = stream.write_all(&handler(&req));
                    let _ = stream.flush();
                });
            }
        });
        Server { port, seen }
    }

    pub fn requests(&self) -> Vec<Req> {
        self.seen.lock().unwrap().clone()
    }
}

pub fn reply(status: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// A client that sends every ElevenLabs host and `other.test` to loopback, never through a proxy.
pub fn loopback_client() -> reqwest::Client {
    teams_proto::client::install_crypto_provider();
    let lo = SocketAddr::from(([127, 0, 0, 1], 0));
    let mut builder = client_builder(false).no_proxy();
    for host in HOSTS.iter().chain(&["other.test"]) {
        builder = builder.resolve(host, lo);
    }
    builder.build().unwrap()
}

impl Cloud {
    /// Tests: plain http to `port` on loopback (allowed under `suppressed()`), short pauses.
    pub fn loopback(port: u16) -> Cloud {
        Cloud {
            client: Some(loopback_client()),
            base: Some(port),
            suppressed: true,
            cool_off: Mutex::new(None),
            retry_pause: Duration::from_millis(10),
            deadline_base: Duration::from_secs(10),
            #[cfg(test)]
            before_try: None,
        }
    }
}
