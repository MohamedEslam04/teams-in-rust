//! The system proxy for the connections reqwest does not make: the trouter websockets and TURN
//! over TLS (`calling::relay::tls`).
//!
//! reqwest (`system-proxy`) sends every REST call through the proxy the system names: the
//! `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY` variables, else the OS settings (the Windows
//! registry, macOS System Configuration). A websocket or a TLS stream opened with
//! `TcpStream::connect` went direct instead, so on a network that lets traffic out only through
//! a proxy the trouter never connected and calls never rang (calls audit 2026-12-16, edge #2).
//! [`connect_tcp`] asks the matcher reqwest itself uses (hyper-util's `Matcher::from_system`)
//! and, when it names an `http://` proxy, opens an HTTP CONNECT tunnel through it (RFC 9110
//! §9.3.6); TLS then runs inside the tunnel, end to end. Loopback always goes direct. An
//! `https://` or SOCKS proxy is not spoken here: such a connection goes direct, with a warning,
//! as before.

use std::io;

use hyper_util::client::proxy::matcher::Matcher;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::error::UrlError;
use tokio_tungstenite::tungstenite::handshake::client::{Request, Response};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

/// The longest proxy answer head read before giving up on it.
const MAX_HEAD: usize = 8 * 1024;

/// A websocket as `tokio_tungstenite::connect_async` returns it.
pub type WebSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// An HTTP proxy that tunnels with CONNECT.
#[derive(Clone, PartialEq, Eq)]
pub struct HttpProxy {
    /// `host:port` of the proxy.
    authority: String,
    /// The `Proxy-Authorization` value (`Basic …`), from credentials in the proxy URL.
    authorization: Option<String>,
}

impl std::fmt::Debug for HttpProxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the credentials.
        f.debug_struct("HttpProxy")
            .field("authority", &self.authority)
            .field("authorization", &self.authorization.is_some())
            .finish()
    }
}

impl HttpProxy {
    pub fn new(authority: impl Into<String>, authorization: Option<String>) -> Self {
        Self {
            authority: authority.into(),
            authorization,
        }
    }

    pub fn authority(&self) -> &str {
        &self.authority
    }

    /// The proxy reqwest's system proxy would use for `https://host:port`, if any.
    pub fn system_for(host: &str, port: u16) -> Option<Self> {
        if is_loopback(host) {
            return None;
        }
        Self::from_matcher(&Matcher::from_system(), host, port)
    }

    /// The proxy `matcher` names for `https://host:port`, if it is one this module speaks.
    pub fn from_matcher(matcher: &Matcher, host: &str, port: u16) -> Option<Self> {
        let dst: http::Uri = format!("https://{}/", authority(host, port)).parse().ok()?;
        let found = matcher.intercept(&dst)?;
        let uri = found.uri();
        match uri.scheme_str() {
            None | Some("http") => {}
            Some(other) => {
                tracing::warn!(
                    scheme = other,
                    "system proxy is not an http:// proxy; connecting directly"
                );
                return None;
            }
        }
        let proxy_host = uri.host()?;
        let authorization = found
            .basic_auth()
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        Some(Self {
            authority: authority(proxy_host, uri.port_u16().unwrap_or(80)),
            authorization,
        })
    }

    /// A TCP stream to `host:port` through this proxy, ready for TLS.
    pub async fn tunnel(&self, host: &str, port: u16) -> io::Result<TcpStream> {
        let mut tcp = TcpStream::connect(self.authority.as_str()).await?;
        tcp.set_nodelay(true)?;
        let request = connect_request(&authority(host, port), self.authorization.as_deref());
        tcp.write_all(request.as_bytes()).await?;
        let head = read_head(&mut tcp).await?;
        check_connect_answer(&head)?;
        Ok(tcp)
    }
}

/// `host:port`, an IPv6 address in brackets.
pub fn authority(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn is_loopback(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    bare.eq_ignore_ascii_case("localhost")
        || bare
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// The CONNECT request for `target` (`host:port`).
pub fn connect_request(target: &str, authorization: Option<&str>) -> String {
    let mut r = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if let Some(auth) = authorization {
        r.push_str(&format!("Proxy-Authorization: {auth}\r\n"));
    }
    r.push_str("\r\n");
    r
}

/// Reads the proxy's answer head, byte by byte so nothing of the tunnel is consumed.
async fn read_head(tcp: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut head = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() >= MAX_HEAD {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "proxy answer head too long",
            ));
        }
        if tcp.read(&mut byte).await? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "proxy closed the connection before answering CONNECT",
            ));
        }
        head.push(byte[0]);
    }
    Ok(head)
}

/// `Ok` when the proxy's answer head says the tunnel is open (any 2xx).
pub fn check_connect_answer(head: &[u8]) -> io::Result<()> {
    let line = head.split(|b| *b == b'\n').next().unwrap_or_default();
    let line = String::from_utf8_lossy(line);
    let mut parts = line.split_whitespace();
    let version = parts.next().unwrap_or_default();
    let status = parts.next().and_then(|s| s.parse::<u16>().ok());
    match status {
        Some(s) if version.starts_with("HTTP/") && (200..300).contains(&s) => Ok(()),
        Some(s) => Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("proxy refused the tunnel: {s}"),
        )),
        None => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "proxy answered CONNECT with no status",
        )),
    }
}

/// A TCP stream to `host:port`, through the system proxy when it names one for that address.
pub async fn connect_tcp(host: &str, port: u16) -> io::Result<TcpStream> {
    match HttpProxy::system_for(host, port) {
        Some(proxy) => {
            tracing::debug!(proxy = proxy.authority(), "through the system proxy");
            proxy.tunnel(host, port).await
        }
        None => {
            let bare = host.trim_start_matches('[').trim_end_matches(']');
            TcpStream::connect((bare, port)).await
        }
    }
}

fn port_of(uri: &http::Uri) -> Option<u16> {
    uri.port_u16().or(match uri.scheme_str() {
        Some("wss" | "https") => Some(443),
        Some("ws" | "http") => Some(80),
        _ => None,
    })
}

/// `tokio_tungstenite::connect_async`, through the system proxy when it names one for the
/// websocket's host.
pub async fn connect_websocket(
    req: Request,
) -> Result<(WebSocket, Response), tokio_tungstenite::tungstenite::Error> {
    let proxy = match (req.uri().host(), port_of(req.uri())) {
        (Some(host), Some(port)) => HttpProxy::system_for(host, port),
        _ => None,
    };
    connect_websocket_via(req, proxy.as_ref()).await
}

/// [`connect_websocket`] through `proxy` (direct when `None`).
pub async fn connect_websocket_via(
    req: Request,
    proxy: Option<&HttpProxy>,
) -> Result<(WebSocket, Response), tokio_tungstenite::tungstenite::Error> {
    use tokio_tungstenite::tungstenite::Error;
    let Some(proxy) = proxy else {
        return tokio_tungstenite::connect_async(req).await;
    };
    let host = req
        .uri()
        .host()
        .ok_or(Error::Url(UrlError::NoHostName))?
        .to_owned();
    let port = port_of(req.uri()).ok_or(Error::Url(UrlError::UnsupportedUrlScheme))?;
    tracing::debug!(
        proxy = proxy.authority(),
        "websocket through the system proxy"
    );
    let tcp = proxy.tunnel(&host, port).await.map_err(Error::Io)?;
    tokio_tungstenite::client_async_tls_with_config(req, tcp, None, None).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_connect_request_names_the_target_and_the_credentials() {
        assert_eq!(
            connect_request("trouter.example.test:443", None),
            "CONNECT trouter.example.test:443 HTTP/1.1\r\nHost: trouter.example.test:443\r\n\r\n"
        );
        assert_eq!(
            connect_request("[2001:db8::7]:443", Some("Basic dTpw")),
            "CONNECT [2001:db8::7]:443 HTTP/1.1\r\nHost: [2001:db8::7]:443\r\nProxy-Authorization: Basic dTpw\r\n\r\n"
        );
    }

    #[test]
    fn only_a_2xx_answer_opens_the_tunnel() {
        assert!(check_connect_answer(b"HTTP/1.1 200 Connection established\r\n\r\n").is_ok());
        assert!(check_connect_answer(b"HTTP/1.0 200 OK\r\nProxy-agent: x\r\n\r\n").is_ok());
        let refused = check_connect_answer(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n");
        assert!(refused.unwrap_err().to_string().contains("407"));
        assert!(check_connect_answer(b"garbage\r\n\r\n").is_err());
    }

    #[test]
    fn ipv6_targets_are_bracketed_once() {
        assert_eq!(authority("2001:db8::7", 443), "[2001:db8::7]:443");
        assert_eq!(authority("[2001:db8::7]", 443), "[2001:db8::7]:443");
        assert_eq!(authority("198.51.100.7", 443), "198.51.100.7:443");
    }

    #[test]
    fn the_matcher_picks_the_https_proxy_and_honours_no_proxy() {
        let m = Matcher::builder()
            .https("http://user:secret@proxy.example.test:3128")
            .no("bypass.example.test")
            .build();
        let p = HttpProxy::from_matcher(&m, "trouter.example.test", 443).unwrap();
        assert_eq!(p.authority(), "proxy.example.test:3128");
        assert_eq!(p.authorization.as_deref(), Some("Basic dXNlcjpzZWNyZXQ="));
        assert!(!format!("{p:?}").contains("dXNlcjpzZWNyZXQ"));
        assert!(HttpProxy::from_matcher(&m, "bypass.example.test", 443).is_none());
        // Port 80 when the proxy URL gives none.
        let bare = Matcher::builder()
            .https("http://proxy.example.test")
            .build();
        assert_eq!(
            HttpProxy::from_matcher(&bare, "trouter.example.test", 443)
                .unwrap()
                .authority(),
            "proxy.example.test:80"
        );
        // A SOCKS proxy is not spoken here: direct.
        let socks = Matcher::builder()
            .https("socks5://proxy.example.test:1080")
            .build();
        assert!(HttpProxy::from_matcher(&socks, "trouter.example.test", 443).is_none());
        // Without a proxy: direct.
        let none = Matcher::builder().build();
        assert!(HttpProxy::from_matcher(&none, "trouter.example.test", 443).is_none());
    }

    #[test]
    fn loopback_never_goes_through_a_proxy() {
        assert!(HttpProxy::system_for("127.0.0.1", 443).is_none());
        assert!(HttpProxy::system_for("::1", 443).is_none());
        assert!(HttpProxy::system_for("localhost", 443).is_none());
    }
}
