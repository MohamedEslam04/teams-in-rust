//! The trouter websocket through an HTTP CONNECT proxy, offline: the proxy and the websocket
//! server both run on loopback.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use teams_proto::proxy::{HttpProxy, connect_websocket_via};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

/// A websocket server that echoes every text message.
async fn echo_server() -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(tcp).await else {
                    return;
                };
                while let Some(Ok(msg)) = ws.next().await {
                    if msg.is_text() && ws.send(msg).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    addr
}

async fn read_head(tcp: &mut TcpStream) -> String {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if tcp.read(&mut byte).await.unwrap_or(0) == 0 {
            break;
        }
        head.push(byte[0]);
    }
    String::from_utf8_lossy(&head).into_owned()
}

/// An HTTP proxy that answers CONNECT with `status` and, on 200, tunnels. Every request head it
/// read is kept.
async fn connect_proxy(status: &'static str) -> (std::net::SocketAddr, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let log = Arc::clone(&log);
            tokio::spawn(async move {
                let head = read_head(&mut client).await;
                log.lock().unwrap().push(head.clone());
                let target = head
                    .lines()
                    .next()
                    .and_then(|l| l.strip_prefix("CONNECT "))
                    .and_then(|l| l.split_whitespace().next())
                    .unwrap_or_default()
                    .to_owned();
                let answer = format!("HTTP/1.1 {status}\r\n\r\n");
                if !status.starts_with("200") {
                    let _ = client.write_all(answer.as_bytes()).await;
                    return;
                }
                let Ok(mut upstream) = TcpStream::connect(target).await else {
                    return;
                };
                client.write_all(answer.as_bytes()).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
            });
        }
    });
    (addr, seen)
}

#[tokio::test]
async fn the_websocket_opens_through_a_connect_tunnel() {
    let server = echo_server().await;
    let (proxy_addr, seen) = connect_proxy("200 Connection established").await;
    let proxy = HttpProxy::new(proxy_addr.to_string(), Some("Basic dTpw".into()));
    let req = format!("ws://{server}/socket.io/1/websocket/sid?x=1")
        .into_client_request()
        .unwrap();
    let (mut ws, _) = tokio::time::timeout(
        Duration::from_secs(10),
        connect_websocket_via(req, Some(&proxy)),
    )
    .await
    .expect("bounded")
    .unwrap();
    ws.send(Message::text("1::")).await.unwrap();
    let echoed = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("bounded")
        .unwrap()
        .unwrap();
    assert_eq!(echoed, Message::text("1::"));
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(
        seen[0].starts_with(&format!("CONNECT {server} HTTP/1.1\r\n")),
        "{seen:?}"
    );
    assert!(
        seen[0].contains("\r\nProxy-Authorization: Basic dTpw\r\n"),
        "{seen:?}"
    );
}

#[tokio::test]
async fn a_proxy_that_refuses_the_tunnel_fails_the_connect() {
    let server = echo_server().await;
    let (proxy_addr, _) = connect_proxy("407 Proxy Authentication Required").await;
    let proxy = HttpProxy::new(proxy_addr.to_string(), None);
    let req = format!("ws://{server}/").into_client_request().unwrap();
    let err = tokio::time::timeout(
        Duration::from_secs(10),
        connect_websocket_via(req, Some(&proxy)),
    )
    .await
    .expect("bounded")
    .unwrap_err();
    assert!(err.to_string().contains("407"), "{err}");
}

#[tokio::test]
async fn without_a_proxy_the_websocket_goes_direct() {
    let server = echo_server().await;
    let req = format!("ws://{server}/").into_client_request().unwrap();
    let (mut ws, _) = connect_websocket_via(req, None).await.unwrap();
    ws.send(Message::text("2::")).await.unwrap();
    let echoed = ws.next().await.unwrap().unwrap();
    assert_eq!(echoed, Message::text("2::"));
}
