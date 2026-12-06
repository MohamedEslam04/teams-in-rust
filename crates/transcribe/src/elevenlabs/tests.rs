use super::testing::*;
use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;

fn pcm() -> Vec<i16> {
    vec![1, -2, 0x1234, i16::MIN]
}

async fn transcribe(cloud: &Cloud, host: &str) -> Result<CloudText, Failure> {
    cloud
        .transcribe(
            KEY,
            host,
            Audio::Pcm16(&pcm()),
            &AtomicBool::new(false),
            |_| {},
        )
        .await
}

/// The value of a text field in a multipart body.
fn form_field(body: &[u8], name: &str) -> Option<String> {
    let marker = format!("name=\"{name}\"\r\n\r\n");
    let start = find(body, marker.as_bytes())? + marker.len();
    let len = find(&body[start..], b"\r\n")?;
    Some(String::from_utf8_lossy(&body[start..start + len]).into_owned())
}

/// The bytes of the file part named `file_name`.
fn form_file(body: &[u8], file_name: &str) -> Option<Vec<u8>> {
    let marker =
        format!("filename=\"{file_name}\"\r\nContent-Type: application/octet-stream\r\n\r\n");
    let start = find(body, marker.as_bytes())? + marker.len();
    let len = find(&body[start..], b"\r\n--")?;
    Some(body[start..start + len].to_vec())
}

/// Captured log output.
#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl Write for Logs {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Logs {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

/// Every log line of this thread, at every level, until the guard drops.
fn capture() -> (Logs, tracing::subscriber::DefaultGuard) {
    let logs = Logs::default();
    let writer = logs.clone();
    let sub = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    let guard = tracing::subscriber::set_default(sub);
    // Tests run in parallel: another thread may have registered the `elevenlabs: request`
    // callsite while no subscriber of this thread existed, caching it as never wanted. Asking
    // every live subscriber again makes this thread's subscriber see it (flaked on Windows).
    tracing::callsite::rebuild_interest_cache();
    (logs, guard)
}

#[tokio::test]
async fn a_transcript_comes_back_in_segments_with_the_fields_and_the_key() {
    let server = Server::start(|_| reply("200 OK", ANSWER));
    let cloud = Cloud::loopback(server.port);
    let seen = Mutex::new(Vec::new());
    let audio = vec![7u8; 1_000_000];
    let text = cloud
        .transcribe(
            KEY,
            HOSTS[2],
            Audio::M4a {
                bytes: &audio,
                audio_ms: 46_000,
            },
            &AtomicBool::new(false),
            |pct| seen.lock().unwrap().push(pct),
        )
        .await
        .unwrap();
    assert_eq!(text.text, "بص الـ response جه؟ OK يا ريس Deploy بكرة.");
    assert_eq!(text.host, HOSTS[2]);
    assert_eq!(text.segments.len(), 3);
    assert_eq!(text.speech_ms, 3100);

    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    let req = &reqs[0];
    assert_eq!((req.method.as_str(), req.path.as_str()), ("POST", STT_PATH));
    assert_eq!(req.host, HOSTS[2]);
    assert_eq!(req.header("xi-api-key"), Some(KEY));
    let boundary = req
        .header("content-type")
        .and_then(|v| v.strip_prefix("multipart/form-data; boundary="))
        .unwrap();
    assert!(req.body.starts_with(format!("--{boundary}\r\n").as_bytes()));
    for (name, value) in [
        ("model_id", "scribe_v3"),
        ("language_code", "ara"),
        ("secondary_language_codes", "eng"),
        ("tag_audio_events", "false"),
        ("diarize", "false"),
        ("no_verbatim", "true"),
    ] {
        assert_eq!(
            form_field(&req.body, name).as_deref(),
            Some(value),
            "{name}"
        );
    }
    assert_eq!(form_field(&req.body, "file_format"), None);
    assert_eq!(form_file(&req.body, "voice.m4a"), Some(audio));

    let seen = seen.into_inner().unwrap();
    assert_eq!(seen.last(), Some(&100), "{seen:?}");
    assert!(seen.windows(2).all(|w| w[0] <= w[1]), "{seen:?}");
}

#[tokio::test]
async fn dictation_audio_goes_as_little_endian_pcm() {
    let server = Server::start(|_| reply("200 OK", ANSWER));
    let cloud = Cloud::loopback(server.port);
    transcribe(&cloud, HOSTS[0]).await.unwrap();
    let req = &server.requests()[0];
    assert_eq!(
        form_field(&req.body, "file_format").as_deref(),
        Some("pcm_s16le_16")
    );
    assert_eq!(
        form_file(&req.body, "dictation.pcm"),
        Some(vec![0x01, 0x00, 0xfe, 0xff, 0x34, 0x12, 0x00, 0x80])
    );
}

#[tokio::test]
async fn every_failure_row_of_the_design_table() {
    let rows: [(&str, &str, Failure); 10] = [
        ("401 Unauthorized", INVALID_KEY, Failure::BadKey),
        (
            "401 Unauthorized",
            MISSING_PERMISSION,
            Failure::NoPermission,
        ),
        ("403 Forbidden", FORBIDDEN, Failure::NoPermission),
        // The host search finds the same host again: nothing more to try.
        ("401 Unauthorized", RESIDENCY, Failure::WrongHost),
        ("402 Payment Required", NO_CREDITS, Failure::NoCredit),
        ("429 Too Many Requests", RATE_LIMIT, Failure::Busy),
        ("400 Bad Request", BAD_AUDIO, Failure::BadAudio),
        ("422 Unprocessable Entity", BAD_AUDIO, Failure::BadAudio),
        (
            "500 Internal Server Error",
            SERVER_ERROR,
            Failure::Server(500),
        ),
        ("503 Service Unavailable", "", Failure::Server(503)),
    ];
    for (status, body, want) in rows {
        let server = Server::start(move |req| match req.method.as_str() {
            "GET" => reply("200 OK", MODELS),
            _ => reply(status, body),
        });
        let cloud = Cloud::loopback(server.port);
        assert_eq!(
            transcribe(&cloud, HOSTS[0]).await,
            Err(want),
            "{status} {body}"
        );
        let posts = server
            .requests()
            .iter()
            .filter(|r| r.method == "POST")
            .count();
        assert_eq!(posts, 1, "{status}: sent once, never again");
        assert_eq!(cloud.cooling(), want.cools_off().map(|_| want), "{status}");
    }
}

#[tokio::test]
async fn no_connection_after_three_tries_is_offline_and_cools_off() {
    let reserved = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = reserved.local_addr().unwrap().port();
    drop(reserved);
    let tries = Arc::new(AtomicU64::new(0));
    let mut cloud = Cloud::loopback(port);
    let counter = tries.clone();
    cloud.before_try = Some(Box::new(move |_: u32| {
        counter.fetch_add(1, Ordering::SeqCst);
    }));
    assert_eq!(transcribe(&cloud, HOSTS[0]).await, Err(Failure::Offline));
    assert_eq!(tries.load(Ordering::SeqCst), 3);
    assert_eq!(cloud.cooling(), Some(Failure::Offline));
    // Cooling off: the next one is not even tried.
    assert_eq!(transcribe(&cloud, HOSTS[0]).await, Err(Failure::Offline));
    assert_eq!(tries.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn refused_twice_then_up_succeeds_on_the_third_try() {
    let reserved = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = reserved.local_addr().unwrap().port();
    drop(reserved);
    let started: Arc<Mutex<Option<Server>>> = Arc::new(Mutex::new(None));
    let mut cloud = Cloud::loopback(port);
    let slot = started.clone();
    cloud.before_try = Some(Box::new(move |attempt: u32| {
        if attempt == 3 {
            let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
            *slot.lock().unwrap() = Some(Server::on(listener, |_| reply("200 OK", ANSWER)));
        }
    }));
    let text = transcribe(&cloud, HOSTS[0]).await.unwrap();
    assert_eq!(text.segments.len(), 3);
    let server = started.lock().unwrap().take().unwrap();
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn a_server_error_is_not_sent_again() {
    let server = Server::start(|_| reply("500 Internal Server Error", SERVER_ERROR));
    let cloud = Cloud::loopback(server.port);
    assert_eq!(
        transcribe(&cloud, HOSTS[0]).await,
        Err(Failure::Server(500))
    );
    assert_eq!(server.requests().len(), 1);
    assert_eq!(cloud.cooling(), None);
}

#[tokio::test]
async fn a_connection_that_breaks_during_the_upload_is_not_tried_again() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let accepted = Arc::new(AtomicU64::new(0));
    let count = accepted.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            count.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            // Hang up with most of the upload unread.
            drop(stream);
        }
    });
    let cloud = Cloud::loopback(port);
    let audio = vec![0u8; 4 * 1024 * 1024];
    let result = cloud
        .transcribe(
            KEY,
            HOSTS[0],
            Audio::M4a {
                bytes: &audio,
                audio_ms: 1000,
            },
            &AtomicBool::new(false),
            |_| {},
        )
        .await;
    assert_eq!(result.map(|_| ()), Err(Failure::Offline));
    assert_eq!(accepted.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_redirect_is_not_followed_and_the_other_host_never_sees_the_key() {
    let other = Server::start(|_| reply("200 OK", ANSWER));
    let target = format!("http://other.test:{}{STT_PATH}", other.port);
    let server = Server::start(move |_| {
        format!(
            "HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .into_bytes()
    });
    let cloud = Cloud::loopback(server.port);
    assert_eq!(
        transcribe(&cloud, HOSTS[0]).await,
        Err(Failure::Server(302))
    );
    assert_eq!(server.requests().len(), 1);
    assert!(other.requests().is_empty());
}

#[tokio::test]
async fn the_host_search_picks_the_third_host() {
    let server = Server::start(|req| match req.host.as_str() {
        "api.elevenlabs.io" => reply("401 Unauthorized", RESIDENCY),
        "api.us.elevenlabs.io" => reply("401 Unauthorized", INVALID_KEY),
        "api.eu.residency.elevenlabs.io" => reply("200 OK", MODELS),
        _ => reply("500 Internal Server Error", SERVER_ERROR),
    });
    let cloud = Cloud::loopback(server.port);
    assert_eq!(
        cloud.find_host(KEY).await.as_deref(),
        Ok("api.eu.residency.elevenlabs.io")
    );
    let reqs = server.requests();
    let asked: Vec<_> = reqs.iter().map(|r| r.host.as_str()).collect();
    assert_eq!(asked, &HOSTS[..3]);
    assert!(
        reqs.iter()
            .all(|r| r.method == "GET" && r.path == MODELS_PATH)
    );
    assert!(reqs.iter().all(|r| r.header("xi-api-key") == Some(KEY)));
}

#[tokio::test]
async fn a_key_that_may_not_list_models_still_picks_its_host() {
    let server = Server::start(|req| match req.host.as_str() {
        "api.elevenlabs.io" => reply("401 Unauthorized", RESIDENCY),
        _ => reply("401 Unauthorized", MISSING_PERMISSION),
    });
    let cloud = Cloud::loopback(server.port);
    assert_eq!(cloud.find_host(KEY).await.as_deref(), Ok(HOSTS[1]));
}

#[tokio::test]
async fn a_key_no_host_knows_is_a_bad_key() {
    let server = Server::start(|_| reply("401 Unauthorized", INVALID_KEY));
    let cloud = Cloud::loopback(server.port);
    assert_eq!(cloud.find_host(KEY).await, Err(Failure::BadKey));
    assert_eq!(server.requests().len(), HOSTS.len());
    // The search sets no cool-off: it runs when the key is saved.
    assert_eq!(cloud.cooling(), None);
}

#[tokio::test]
async fn a_wrong_host_is_found_again_once_and_the_request_repeated_there() {
    let server = Server::start(|req| match (req.method.as_str(), req.host.as_str()) {
        ("POST", "api.eu.residency.elevenlabs.io") => reply("200 OK", ANSWER),
        ("POST", _) => reply("401 Unauthorized", RESIDENCY),
        ("GET", "api.eu.residency.elevenlabs.io") => reply("200 OK", MODELS),
        ("GET", "api.elevenlabs.io") => reply("401 Unauthorized", RESIDENCY),
        _ => reply("401 Unauthorized", INVALID_KEY),
    });
    let cloud = Cloud::loopback(server.port);
    let text = transcribe(&cloud, HOSTS[0]).await.unwrap();
    assert_eq!(text.host, "api.eu.residency.elevenlabs.io");
    let seen: Vec<_> = server
        .requests()
        .iter()
        .map(|r| format!("{} {}", r.method, r.host))
        .collect();
    assert_eq!(
        seen,
        [
            "POST api.elevenlabs.io",
            "GET api.elevenlabs.io",
            "GET api.us.elevenlabs.io",
            "GET api.eu.residency.elevenlabs.io",
            "POST api.eu.residency.elevenlabs.io",
        ]
    );
}

#[tokio::test]
async fn the_permission_check_sends_no_file() {
    let server = Server::start(|_| reply("400 Bad Request", MISSING_FILE));
    let cloud = Cloud::loopback(server.port);
    assert_eq!(cloud.check_permission(KEY, HOSTS[2]).await, Ok(()));
    let req = &server.requests()[0];
    assert_eq!((req.method.as_str(), req.path.as_str()), ("POST", STT_PATH));
    assert_eq!(req.host, HOSTS[2]);
    assert_eq!(form_field(&req.body, "model_id").as_deref(), Some(MODEL));
    assert!(find(&req.body, b"filename=").is_none());
    assert!(find(&req.body, b"name=\"file\"").is_none());

    let server = Server::start(|_| reply("401 Unauthorized", MISSING_PERMISSION));
    let cloud = Cloud::loopback(server.port);
    assert_eq!(
        cloud.check_permission(KEY, HOSTS[2]).await,
        Err(Failure::NoPermission)
    );
    assert_eq!(cloud.cooling(), None);
}

#[tokio::test]
async fn cancel_during_the_upload_stops_it() {
    // The server takes the head and then reads nothing: the upload stalls part way.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 1024];
        let _ = stream.read(&mut buf);
        std::thread::sleep(Duration::from_secs(10));
    });
    let cloud = Cloud::loopback(port);
    let audio = vec![0u8; 32 * 1024 * 1024];
    let cancel = AtomicBool::new(false);
    let seen = Mutex::new(Vec::new());
    let started = Instant::now();
    let result = cloud
        .transcribe(
            KEY,
            HOSTS[0],
            Audio::M4a {
                bytes: &audio,
                audio_ms: 60_000,
            },
            &cancel,
            |pct| {
                seen.lock().unwrap().push(pct);
                if pct > 0 && pct < 100 {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
        )
        .await;
    assert_eq!(result.map(|_| ()), Err(Failure::Cancelled));
    assert!(started.elapsed() < Duration::from_secs(5));
    let seen = seen.into_inner().unwrap();
    assert!(seen.iter().all(|&p| p < 100), "{seen:?}");
    assert_eq!(cloud.cooling(), None);
}

#[tokio::test]
async fn no_answer_within_the_deadline_is_too_long() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = read_request(&mut stream);
        std::thread::sleep(Duration::from_secs(5));
    });
    let mut cloud = Cloud::loopback(port);
    cloud.deadline_base = Duration::from_millis(300);
    let started = Instant::now();
    let result = cloud
        .transcribe(
            KEY,
            HOSTS[0],
            Audio::Pcm16(&[]),
            &AtomicBool::new(false),
            |_| {},
        )
        .await;
    assert_eq!(result, Err(Failure::TooLong));
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn the_deadline_is_30_s_plus_four_times_the_audio() {
    // Gate E1: a 46 s message took 164 s; twice the audio (122 s) would have cut it off.
    assert_eq!(
        deadline(DEADLINE_BASE, 46_000),
        Duration::from_secs(30 + 184)
    );
    assert_eq!(deadline(DEADLINE_BASE, 0), Duration::from_secs(30));
    assert_eq!(deadline(DEADLINE_BASE, -5), Duration::from_secs(30));
}

#[tokio::test]
async fn an_answer_over_2_mb_is_dropped() {
    let big = format!("{{\"text\": \"{}\"}}", "a".repeat(3 * 1024 * 1024));
    // Declared too long up front.
    let declared = big.clone();
    let server = Server::start(move |_| reply("200 OK", &declared));
    let cloud = Cloud::loopback(server.port);
    assert_eq!(
        transcribe(&cloud, HOSTS[0]).await,
        Err(Failure::Server(200))
    );
    // No length: cut off while reading.
    let server = Server::start(move |_| {
        let mut out = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
        out.extend_from_slice(big.as_bytes());
        out
    });
    let cloud = Cloud::loopback(server.port);
    assert_eq!(
        transcribe(&cloud, HOSTS[0]).await,
        Err(Failure::Server(200))
    );
}

#[tokio::test]
async fn an_answer_that_is_not_json_is_a_server_failure() {
    let server = Server::start(|_| reply("200 OK", "<html>captive portal</html>"));
    let cloud = Cloud::loopback(server.port);
    assert_eq!(
        transcribe(&cloud, HOSTS[0]).await,
        Err(Failure::Server(200))
    );
}

#[tokio::test]
async fn a_cool_off_sends_nothing_until_the_key_is_saved_again() {
    let server = Server::start(|_| reply("402 Payment Required", NO_CREDITS));
    let cloud = Cloud::loopback(server.port);
    assert_eq!(transcribe(&cloud, HOSTS[0]).await, Err(Failure::NoCredit));
    assert_eq!(transcribe(&cloud, HOSTS[0]).await, Err(Failure::NoCredit));
    assert_eq!(server.requests().len(), 1);
    cloud.clear_cool_off();
    assert_eq!(transcribe(&cloud, HOSTS[0]).await, Err(Failure::NoCredit));
    assert_eq!(server.requests().len(), 2);
    // A cool-off that ran out lets the next one through.
    *cloud.cool_off.lock().unwrap() = Some((Instant::now(), Failure::BadKey));
    assert_eq!(cloud.cooling(), None);
}

#[tokio::test]
async fn suppressed_sends_nothing() {
    // The app's client in its tests and demo mode: nothing goes out, and it says so at once.
    let cloud = Cloud::new(true);
    let started = Instant::now();
    assert_eq!(transcribe(&cloud, HOSTS[0]).await, Err(Failure::Offline));
    assert_eq!(cloud.find_host(KEY).await, Err(Failure::Offline));
    assert_eq!(
        cloud.check_permission(KEY, HOSTS[0]).await,
        Err(Failure::Offline)
    );
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(cloud.cooling(), None);

    // The same with a client whose every request would go through a loopback proxy: the proxy
    // sees nothing.
    let proxy = Server::start(|_| reply("502 Bad Gateway", ""));
    teams_proto::client::install_crypto_provider();
    let client = client_builder(true)
        .proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{}", proxy.port)).unwrap())
        .build()
        .unwrap();
    let cloud = Cloud {
        client: Some(client),
        base: None,
        ..Cloud::loopback(0)
    };
    let (logs, _guard) = capture();
    assert_eq!(transcribe(&cloud, HOSTS[0]).await, Err(Failure::Offline));
    assert_eq!(cloud.find_host(KEY).await, Err(Failure::Offline));
    assert_eq!(
        cloud.check_permission(KEY, HOSTS[0]).await,
        Err(Failure::Offline)
    );
    assert!(proxy.requests().is_empty());
    assert!(logs.text().contains("not sent (demo mode or test)"));
}

#[tokio::test]
async fn the_key_and_the_text_are_never_in_the_url_or_the_log() {
    let server = Server::start(|req| match req.method.as_str() {
        "GET" => reply("200 OK", MODELS),
        _ if req.body.windows(4).any(|w| w == b"\x01\x00\xfe\xff") => reply("200 OK", ANSWER),
        _ => reply("401 Unauthorized", INVALID_KEY),
    });
    let cloud = Cloud::loopback(server.port);
    let (logs, guard) = capture();
    transcribe(&cloud, HOSTS[0]).await.unwrap();
    cloud.find_host(KEY).await.unwrap();
    let _ = cloud
        .transcribe(
            KEY,
            HOSTS[0],
            Audio::M4a {
                bytes: b"m4a",
                audio_ms: 10,
            },
            &AtomicBool::new(false),
            |_| {},
        )
        .await;
    drop(guard);
    let reqs = server.requests();
    assert_eq!(reqs.len(), 3);
    assert!(reqs.iter().all(|r| !r.path.contains(KEY)));
    assert!(reqs.iter().all(|r| r.header("xi-api-key") == Some(KEY)));
    let text = logs.text();
    assert!(text.contains("elevenlabs: request"), "{text}");
    assert!(text.contains("api.elevenlabs.io"), "{text}");
    assert!(!text.contains(KEY), "{text}");
    assert!(!text.contains(&KEY[3..20]), "{text}");
    assert!(!text.contains("xi-api-key"), "{text}");
    assert!(!text.contains("response"), "{text}");
    assert!(!text.contains("بكرة"), "{text}");
    assert!(!text.contains("Invalid API key"), "{text}");
}

#[test]
fn segments_break_at_sentence_ends_and_long_pauses() {
    let answer = parse_answer(ANSWER.as_bytes()).unwrap();
    let got = segments(&answer.words);
    let want = [
        (0, 120, 1500, "بص الـ response جه؟"),
        (1, 2000, 2900, "OK يا ريس"),
        (2, 4300, 5400, "Deploy بكرة."),
    ];
    assert_eq!(got.len(), want.len(), "{got:?}");
    for (seg, (i, t0, t1, text)) in got.iter().zip(want) {
        assert_eq!(
            (seg.i, seg.t0_ms, seg.t1_ms, seg.text.as_str()),
            (i, t0, t1, text)
        );
        assert_eq!((seg.p, seg.no_speech), (1.0, 0.0));
    }
    assert_eq!(speech_ms(&answer.words), 3100);
}

#[test]
fn no_words_is_no_speech() {
    let answer = parse_answer(br#"{"text": "", "words": []}"#).unwrap();
    assert!(segments(&answer.words).is_empty());
    assert_eq!(speech_ms(&answer.words), 0);
    // Only an audio event and spacing: no speech either.
    let answer = parse_answer(
        br#"{"text": "(music)", "words": [
            {"text": " ", "start": 0.0, "end": 0.5, "type": "spacing"},
            {"text": "(music)", "start": 0.5, "end": 3.0, "type": "audio_event"}]}"#,
    )
    .unwrap();
    assert!(segments(&answer.words).is_empty());
    assert_eq!(speech_ms(&answer.words), 0);
}

#[test]
fn multipart_byte_layout() {
    let body = multipart(
        "BOUNDARY",
        &[("model_id", "scribe_v3"), ("diarize", "false")],
        Some(("voice.m4a", "application/octet-stream", b"\x00\xffab")),
    );
    let want: &[u8] = b"--BOUNDARY\r\n\
Content-Disposition: form-data; name=\"model_id\"\r\n\r\nscribe_v3\r\n\
--BOUNDARY\r\n\
Content-Disposition: form-data; name=\"diarize\"\r\n\r\nfalse\r\n\
--BOUNDARY\r\n\
Content-Disposition: form-data; name=\"file\"; filename=\"voice.m4a\"\r\n\
Content-Type: application/octet-stream\r\n\r\n\x00\xffab\r\n\
--BOUNDARY--\r\n";
    assert_eq!(body, want);

    let body = multipart("B", &[("model_id", "scribe_v3")], None);
    assert_eq!(
        body,
        b"--B\r\nContent-Disposition: form-data; name=\"model_id\"\r\n\r\nscribe_v3\r\n--B--\r\n"
    );
}

#[test]
fn boundaries_differ() {
    let (a, b) = (boundary(), boundary());
    assert_ne!(a, b);
    assert!(a.starts_with("ironteams-") && a.len() == "ironteams-".len() + 32);
}

#[test]
fn classify_reads_the_detail() {
    assert_eq!(classify(401, INVALID_KEY.as_bytes()), Failure::BadKey);
    assert_eq!(
        classify(401, MISSING_PERMISSION.as_bytes()),
        Failure::NoPermission
    );
    assert_eq!(classify(401, RESIDENCY.as_bytes()), Failure::WrongHost);
    // The code may come as `code` or `status`, or only the message may say it.
    assert_eq!(
        classify(
            401,
            br#"{"detail": {"type": "unauthorized", "code": "missing_permissions", "message": "x"}}"#
        ),
        Failure::NoPermission
    );
    assert_eq!(
        classify(
            401,
            br#"{"detail": "The API key you used is missing the permission speech_to_text."}"#
        ),
        Failure::NoPermission
    );
    assert_eq!(classify(401, b"not json"), Failure::BadKey);
    assert_eq!(classify(401, b""), Failure::BadKey);
    assert_eq!(classify(402, NO_CREDITS.as_bytes()), Failure::NoCredit);
    assert_eq!(classify(403, FORBIDDEN.as_bytes()), Failure::NoPermission);
    assert_eq!(classify(429, RATE_LIMIT.as_bytes()), Failure::Busy);
    for status in [400, 413, 415, 422] {
        assert_eq!(classify(status, BAD_AUDIO.as_bytes()), Failure::BadAudio);
    }
    for status in [302, 404, 500, 502, 503] {
        assert_eq!(classify(status, b""), Failure::Server(status));
    }
}

#[test]
fn failure_texts_and_cool_offs_follow_the_design_table() {
    let rows = [
        (
            Failure::BadKey,
            "ElevenLabs refused the key. Check it in Settings › Speech to text.",
            Some(COOL_OFF_KEY),
        ),
        (
            Failure::NoPermission,
            "This ElevenLabs key has no speech-to-text permission. Turn it on in ElevenLabs › Developers › API Keys.",
            Some(COOL_OFF_KEY),
        ),
        (
            Failure::NoCredit,
            "No ElevenLabs credits left.",
            Some(COOL_OFF_KEY),
        ),
        (
            Failure::Busy,
            "ElevenLabs is busy (rate limit). Try again in a minute.",
            None,
        ),
        (
            Failure::BadAudio,
            "ElevenLabs couldn't read this audio.",
            None,
        ),
        (Failure::Server(500), "ElevenLabs had a server error.", None),
        (
            Failure::Offline,
            "Can't reach ElevenLabs.",
            Some(COOL_OFF_OFFLINE),
        ),
        (Failure::TooLong, "ElevenLabs took too long.", None),
    ];
    for (failure, text, cool_off) in rows {
        assert_eq!(failure.text(), text);
        assert_eq!(failure.cools_off(), cool_off, "{failure:?}");
    }
    assert_eq!(COOL_OFF_KEY, Duration::from_secs(600));
    assert_eq!(COOL_OFF_OFFLINE, Duration::from_secs(60));
    for failure in [Failure::WrongHost, Failure::Cancelled] {
        assert!(!failure.text().is_empty());
        assert_eq!(failure.cools_off(), None);
    }
}

#[test]
fn the_hosts_and_the_model() {
    assert_eq!(
        HOSTS,
        [
            "api.elevenlabs.io",
            "api.us.elevenlabs.io",
            "api.eu.residency.elevenlabs.io",
            "api.in.residency.elevenlabs.io",
            "api.sg.residency.elevenlabs.io",
        ]
    );
    assert_eq!(MODEL, "scribe_v3");
    let cloud = Cloud::new(true);
    assert_eq!(
        cloud.url(HOSTS[2], STT_PATH),
        "https://api.eu.residency.elevenlabs.io/v1/speech-to-text"
    );
}

#[test]
fn every_host_has_a_region_name_for_settings() {
    assert_eq!(
        HOSTS.map(region_name),
        [
            "global",
            "US",
            "EU data residency",
            "India data residency",
            "Singapore data residency"
        ]
    );
    assert_eq!(region_name("other.test"), "other.test");
}
