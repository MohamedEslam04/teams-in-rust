use super::*;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};

/// One request as the test server saw it.
#[derive(Debug, Clone)]
struct Req {
    host: String,
    path: String,
    range: Option<String>,
}

/// A hand-written HTTP server on loopback: `handler` turns each request into the raw reply.
struct Server {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<Req>>>,
}

impl Server {
    fn start(handler: impl Fn(&Req, u16) -> Vec<u8> + Send + Sync + 'static) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (log, handler) = (seen.clone(), Arc::new(handler));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let (log, handler) = (log.clone(), handler.clone());
                std::thread::spawn(move || {
                    let mut head = Vec::new();
                    let mut buf = [0u8; 1024];
                    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                        match stream.read(&mut buf) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => head.extend_from_slice(&buf[..n]),
                        }
                    }
                    let text = String::from_utf8_lossy(&head).into_owned();
                    let header = |name: &str| {
                        text.lines().find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case(name).then(|| v.trim().to_owned())
                        })
                    };
                    let req = Req {
                        host: header("host").unwrap_or_default(),
                        path: text
                            .split_whitespace()
                            .nth(1)
                            .unwrap_or_default()
                            .to_owned(),
                        range: header("range"),
                    };
                    log.lock().unwrap().push(req.clone());
                    let _ = stream.write_all(&handler(&req, addr.port()));
                    let _ = stream.flush();
                });
            }
        });
        Server { addr, seen }
    }

    fn requests(&self) -> Vec<Req> {
        self.seen.lock().unwrap().clone()
    }

    /// A client that sends `files.test` and `cdn.test` to this server and never uses a proxy.
    fn client(&self) -> reqwest::Client {
        // The tests build their client themselves, before `download` would install it.
        teams_proto::client::install_crypto_provider();
        client_builder(false)
            .no_proxy()
            .resolve("files.test", self.addr)
            .resolve("cdn.test", self.addr)
            .build()
            .unwrap()
    }

    fn env(&self) -> DownloadEnv {
        DownloadEnv {
            https_only: false,
            free_space: |_| Ok(u64::MAX),
            client: Some(self.client()),
        }
    }
}

/// A raw reply; `declared` is the Content-Length, which may be more than `body` (a cut body).
fn reply(status: &str, headers: &[String], declared: usize, body: &[u8]) -> Vec<u8> {
    let mut out =
        format!("HTTP/1.1 {status}\r\nContent-Length: {declared}\r\nConnection: close\r\n");
    for h in headers {
        out.push_str(h);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    let mut out = out.into_bytes();
    out.extend_from_slice(body);
    out
}

fn ok(body: &[u8]) -> Vec<u8> {
    reply("200 OK", &[], body.len(), body)
}

fn redirect(to: &str) -> Vec<u8> {
    reply("302 Found", &[format!("Location: {to}")], 0, &[])
}

/// The file the tests download.
fn content() -> Vec<u8> {
    (0..200_000u32).map(|i| (i * 31 % 251) as u8).collect()
}

fn sha256_hex(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

struct Fixture {
    data: Vec<u8>,
    sha256: String,
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let data = content();
        Fixture {
            sha256: sha256_hex(&data),
            data,
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn pin<'a>(&'a self, url: &'a str) -> PinnedFile<'a> {
        PinnedFile {
            url,
            sha256: &self.sha256,
            bytes: self.data.len() as u64,
        }
    }

    fn dest(&self) -> PathBuf {
        self.dir.path().join("sub").join("file.bin")
    }

    fn part(&self) -> PathBuf {
        part_path(&self.dest())
    }
}

fn no_progress(_: u64, _: u64) {}

#[tokio::test]
async fn a_redirect_to_another_host_is_followed_and_the_file_checks_out() {
    let fx = Fixture::new();
    let data = fx.data.clone();
    let server = Server::start(move |req, port| match req.path.as_str() {
        "/file" => redirect(&format!("http://cdn.test:{port}/blob")),
        "/blob" => ok(&data),
        _ => reply("404 Not Found", &[], 0, &[]),
    });
    let url = format!("http://files.test:{}/file", server.addr.port());
    let got = Mutex::new(Vec::new());
    let path = download(
        &fx.pin(&url),
        &fx.dest(),
        |got_bytes, total| got.lock().unwrap().push((got_bytes, total)),
        &AtomicBool::new(false),
        &server.env(),
    )
    .await
    .unwrap();
    assert_eq!(path, fx.dest());
    assert_eq!(std::fs::read(&path).unwrap(), fx.data);
    assert!(!fx.part().exists());
    let hosts: Vec<_> = server.requests().iter().map(|r| r.host.clone()).collect();
    assert!(hosts[0].starts_with("files.test"), "{hosts:?}");
    assert!(hosts[1].starts_with("cdn.test"), "{hosts:?}");
    let got = got.into_inner().unwrap();
    let total = fx.data.len() as u64;
    assert_eq!(got.first(), Some(&(0, total)));
    assert_eq!(got.last(), Some(&(total, total)));
    assert!(got.windows(2).all(|w| w[0].0 <= w[1].0));
}

#[tokio::test]
async fn a_redirect_loop_gives_up() {
    let fx = Fixture::new();
    let server = Server::start(|_, port| redirect(&format!("http://files.test:{port}/again")));
    let url = format!("http://files.test:{}/file", server.addr.port());
    let result = download(
        &fx.pin(&url),
        &fx.dest(),
        no_progress,
        &AtomicBool::new(false),
        &server.env(),
    )
    .await;
    assert_eq!(result, Err(DownloadError::Network));
    assert!(!fx.dest().exists());
    // The first request and MAX_REDIRECTS followed redirects, no more.
    assert!(server.requests().len() <= MAX_REDIRECTS + 1);
}

#[tokio::test]
async fn a_body_cut_short_resumes_from_the_pinned_url_with_a_range() {
    let fx = Fixture::new();
    let (data, cut) = (fx.data.clone(), fx.data.len() / 3);
    // The first answer promises everything, sends a third and hangs up.
    let server = Server::start(move |req, port| match (req.path.as_str(), &req.range) {
        ("/file", _) => redirect(&format!("http://cdn.test:{port}/blob")),
        ("/blob", None) => reply("200 OK", &[], data.len(), &data[..cut]),
        ("/blob", Some(_)) => reply(
            "206 Partial Content",
            &[format!(
                "Content-Range: bytes {cut}-{}/{}",
                data.len() - 1,
                data.len()
            )],
            data.len() - cut,
            &data[cut..],
        ),
        _ => reply("404 Not Found", &[], 0, &[]),
    });
    let url = format!("http://files.test:{}/file", server.addr.port());
    let cancel = AtomicBool::new(false);

    let first = download(
        &fx.pin(&url),
        &fx.dest(),
        no_progress,
        &cancel,
        &server.env(),
    )
    .await;
    assert_eq!(first, Err(DownloadError::Network));
    assert_eq!(std::fs::read(fx.part()).unwrap(), fx.data[..cut]);
    assert!(!fx.dest().exists());

    let first_progress = Mutex::new(None);
    let second = download(
        &fx.pin(&url),
        &fx.dest(),
        |got, _| {
            first_progress.lock().unwrap().get_or_insert(got);
        },
        &cancel,
        &server.env(),
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read(&second).unwrap(), fx.data);
    assert!(!fx.part().exists());
    // Progress starts where the partial file ended.
    assert_eq!(first_progress.into_inner().unwrap(), Some(cut as u64));
    // The new request went to the pinned URL (and was redirected again), not to the old target.
    let seen = server.requests();
    let resumed = &seen[seen.len() - 2];
    assert!(resumed.host.starts_with("files.test") && resumed.path == "/file");
    assert_eq!(
        resumed.range.as_deref(),
        Some(format!("bytes={cut}-").as_str())
    );
}

#[tokio::test]
async fn a_200_reply_to_a_range_request_starts_over() {
    let fx = Fixture::new();
    let data = fx.data.clone();
    let server = Server::start(move |_, _| ok(&data));
    std::fs::create_dir_all(fx.dest().parent().unwrap()).unwrap();
    // A partial file that is not a prefix of the real one: a start over must drop it.
    let junk = b"not the start of the file";
    std::fs::write(fx.part(), junk).unwrap();
    let url = format!("http://files.test:{}/file", server.addr.port());
    let path = download(
        &fx.pin(&url),
        &fx.dest(),
        no_progress,
        &AtomicBool::new(false),
        &server.env(),
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read(path).unwrap(), fx.data);
    let seen = server.requests();
    assert_eq!(
        seen[0].range.as_deref(),
        Some(format!("bytes={}-", junk.len()).as_str())
    );
}

#[tokio::test]
async fn a_partial_file_that_is_already_whole_needs_no_request() {
    let fx = Fixture::new();
    let server = Server::start(|_, _| reply("500 Oops", &[], 0, &[]));
    std::fs::create_dir_all(fx.dest().parent().unwrap()).unwrap();
    std::fs::write(fx.part(), &fx.data).unwrap();
    let url = format!("http://files.test:{}/file", server.addr.port());
    let path = download(
        &fx.pin(&url),
        &fx.dest(),
        no_progress,
        &AtomicBool::new(false),
        &server.env(),
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read(path).unwrap(), fx.data);
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn a_wrong_hash_deletes_the_partial_file() {
    let fx = Fixture::new();
    let mut wrong = fx.data.clone();
    wrong[1000] ^= 0xff;
    let server = Server::start(move |_, _| ok(&wrong));
    let url = format!("http://files.test:{}/file", server.addr.port());
    let result = download(
        &fx.pin(&url),
        &fx.dest(),
        no_progress,
        &AtomicBool::new(false),
        &server.env(),
    )
    .await;
    assert_eq!(result, Err(DownloadError::Damaged));
    assert!(!fx.part().exists());
    assert!(!fx.dest().exists());
}

#[tokio::test]
async fn a_body_longer_than_the_pin_deletes_the_partial_file() {
    let fx = Fixture::new();
    let mut long = fx.data.clone();
    long.extend_from_slice(b"extra");
    let server = Server::start(move |_, _| ok(&long));
    let url = format!("http://files.test:{}/file", server.addr.port());
    let result = download(
        &fx.pin(&url),
        &fx.dest(),
        no_progress,
        &AtomicBool::new(false),
        &server.env(),
    )
    .await;
    assert_eq!(result, Err(DownloadError::Damaged));
    assert!(!fx.part().exists());
}

#[tokio::test]
async fn cancel_keeps_the_partial_file() {
    let fx = Fixture::new();
    // Half the body, then a pause long enough for the cancel to be seen before the rest.
    let half = fx.data.len() / 2;
    let data = fx.data.clone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 2048];
        let _ = stream.read(&mut buf);
        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", data.len());
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&data[..half]);
        let _ = stream.flush();
        std::thread::sleep(Duration::from_secs(5));
    });
    teams_proto::client::install_crypto_provider();
    let client = client_builder(false)
        .no_proxy()
        .resolve("files.test", addr)
        .build()
        .unwrap();
    let env = DownloadEnv {
        https_only: false,
        free_space: |_| Ok(u64::MAX),
        client: Some(client),
    };
    let url = format!("http://files.test:{}/file", addr.port());
    let cancel = AtomicBool::new(false);
    let total = fx.data.len() as u64;
    let result = download(
        &fx.pin(&url),
        &fx.dest(),
        |got, _| {
            if got > 0 && got < total {
                cancel.store(true, Ordering::Relaxed);
            }
        },
        &cancel,
        &env,
    )
    .await;
    assert_eq!(result, Err(DownloadError::Cancelled));
    let kept = std::fs::read(fx.part()).unwrap();
    assert!(!kept.is_empty() && kept.len() <= half);
    assert_eq!(kept, fx.data[..kept.len()]);
    assert!(!fx.dest().exists());
}

#[tokio::test]
async fn a_cancel_before_the_start_asks_for_nothing() {
    let fx = Fixture::new();
    let server = Server::start(|_, _| reply("500 Oops", &[], 0, &[]));
    let url = format!("http://files.test:{}/file", server.addr.port());
    let result = download(
        &fx.pin(&url),
        &fx.dest(),
        no_progress,
        &AtomicBool::new(true),
        &server.env(),
    )
    .await;
    assert_eq!(result, Err(DownloadError::Cancelled));
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn too_little_disk_space_stops_before_any_request() {
    let fx = Fixture::new();
    let server = Server::start(|_, _| reply("500 Oops", &[], 0, &[]));
    let mut env = server.env();
    env.free_space = |_| Ok(1000);
    let url = format!("http://files.test:{}/file", server.addr.port());
    let result = download(
        &fx.pin(&url),
        &fx.dest(),
        no_progress,
        &AtomicBool::new(false),
        &env,
    )
    .await;
    let bytes = fx.data.len() as u64;
    assert_eq!(
        result,
        Err(DownloadError::NoSpace {
            free: 1000,
            needed: bytes + bytes / 10
        })
    );
    assert!(server.requests().is_empty());
    assert!(!fx.part().exists());

    // Exactly the bytes plus 10% is enough.
    let data = fx.data.clone();
    let server = Server::start(move |_, _| ok(&data));
    let mut env = server.env();
    env.free_space = |_| Ok(220_000);
    let url = format!("http://files.test:{}/file", server.addr.port());
    let result = download(
        &fx.pin(&url),
        &fx.dest(),
        no_progress,
        &AtomicBool::new(false),
        &env,
    )
    .await;
    assert!(result.is_ok(), "{result:?}");
}

#[tokio::test]
async fn only_the_rest_of_a_partial_file_needs_space() {
    let fx = Fixture::new();
    let (data, have) = (fx.data.clone(), 150_000usize);
    let server = Server::start(move |_, _| {
        reply("206 Partial Content", &[], data.len() - have, &data[have..])
    });
    std::fs::create_dir_all(fx.dest().parent().unwrap()).unwrap();
    std::fs::write(fx.part(), &fx.data[..have]).unwrap();
    let mut env = server.env();
    // 50,000 bytes to come plus 10% is 55,000.
    env.free_space = |_| Ok(55_000);
    let url = format!("http://files.test:{}/file", server.addr.port());
    let result = download(
        &fx.pin(&url),
        &fx.dest(),
        no_progress,
        &AtomicBool::new(false),
        &env,
    )
    .await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(std::fs::read(fx.dest()).unwrap(), fx.data);
}

#[tokio::test]
async fn nothing_is_downloaded_in_a_test_without_its_own_client() {
    let fx = Fixture::new();
    let server = Server::start(|_, _| reply("500 Oops", &[], 0, &[]));
    assert!(crate::external::suppressed());
    let url = format!("http://127.0.0.1:{}/file", server.addr.port());
    let result = download(
        &fx.pin(&url),
        &fx.dest(),
        no_progress,
        &AtomicBool::new(false),
        &DownloadEnv::real(),
    )
    .await;
    assert_eq!(result, Err(DownloadError::Network));
    assert!(server.requests().is_empty());
    // Not even the folder was made.
    assert!(!fx.dest().parent().unwrap().exists());
}

#[test]
fn the_real_free_space_call_answers_for_a_real_folder() {
    let dir = tempfile::tempdir().unwrap();
    assert!(free_space(dir.path()).unwrap() > 0);
    assert!(free_space(&dir.path().join("missing")).is_err());
}

#[test]
fn the_partial_file_sits_next_to_the_file() {
    assert_eq!(
        part_path(Path::new("/data/tools/.ffmpeg-6.0.1-x86_64")),
        Path::new("/data/tools/.ffmpeg-6.0.1-x86_64.part")
    );
}
