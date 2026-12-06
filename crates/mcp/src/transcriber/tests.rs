//! `transcribe_voice`'s job with the real engine choice and the real transcripts file, in temp
//! folders. ElevenLabs answers from the loopback server of `transcribe::elevenlabs::testing`; the
//! recording is the speed test's clip. Whisper never runs (no build is installed).

use super::*;
use crate::gateway::ServiceError;
use appearance::GeneralPrefs;
use appearance::general::SttEngine;
use std::sync::atomic::AtomicUsize;
use transcribe::elevenlabs::HOSTS;
use transcribe::elevenlabs::testing::{ANSWER, KEY, NO_CREDITS, Server, reply};

const OBJECT: &str = "0-weu-d2-77777777";

struct Folders {
    _tmp: tempfile::TempDir,
    config: PathBuf,
    data: PathBuf,
    transcripts: PathBuf,
}

fn folders(engine: SttEngine) -> Folders {
    let tmp = tempfile::tempdir().unwrap();
    let (config, data) = (tmp.path().join("config"), tmp.path().join("data"));
    std::fs::create_dir_all(&config).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    GeneralPrefs {
        stt_engine: engine,
        elevenlabs_host: Some(HOSTS[0].into()),
        ..GeneralPrefs::default()
    }
    .save_to(&config.join(appearance::general::FILE_NAME))
    .unwrap();
    Folders {
        transcripts: data.join("transcripts-work.sqlite"),
        _tmp: tmp,
        config,
        data,
    }
}

/// A transcriber on `f` whose keyring answers `key` and counts how often it is asked.
fn transcriber(f: &Folders, key: Option<&str>, port: u16) -> (Transcriber, Arc<AtomicUsize>) {
    let asked = Arc::new(AtomicUsize::new(0));
    let (a, key) = (asked.clone(), key.map(str::to_owned));
    let t = Transcriber::for_tests(
        f.config.clone(),
        f.data.clone(),
        Some(f.transcripts.clone()),
        Arc::new(move || {
            a.fetch_add(1, Ordering::SeqCst);
            key.clone()
        }),
        Cloud::loopback(port),
    );
    (t, asked)
}

/// Runs a job whose download hands over the speed test's clip and counts the downloads.
async fn run(t: &Transcriber, downloads: &Arc<AtomicUsize>) -> BResult<Transcription> {
    let d = downloads.clone();
    t.run(OBJECT, move || async move {
        d.fetch_add(1, Ordering::SeqCst);
        Ok(stt::SPEED_TEST_CLIP.to_vec())
    })
    .await
}

#[tokio::test]
async fn the_elevenlabs_setting_sends_the_clip_to_elevenlabs_and_stores_the_text() {
    let server = Server::start(|_| reply("200 OK", ANSWER));
    let f = folders(SttEngine::ElevenLabs);
    let (t, asked) = transcriber(&f, Some(KEY), server.port);
    let downloads = Arc::new(AtomicUsize::new(0));
    let Ok(Transcription::Done(got)) = run(&t, &downloads).await else {
        panic!("a transcript");
    };
    assert_eq!(got.engine, stt::db::ENGINE_ELEVENLABS);
    assert_eq!(got.object_id, OBJECT);
    assert_eq!(asked.load(Ordering::SeqCst), 1, "the key is read once");
    assert_eq!(downloads.load(Ordering::SeqCst), 1);
    let reqs = server.requests();
    assert_eq!(
        reqs.len(),
        1,
        "one upload, no host search: the host was saved"
    );
    assert_eq!(reqs[0].host, HOSTS[0]);
    // Stored where the desktop app reads it.
    let db = TranscriptDb::open_ro(&f.transcripts).unwrap().unwrap();
    assert_eq!(db.get(OBJECT).unwrap(), Some(got));
    // A second call finds it stored: no download, no request.
    assert!(matches!(
        run(&t, &downloads).await,
        Ok(Transcription::Done(_))
    ));
    assert_eq!(downloads.load(Ordering::SeqCst), 1);
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn whisper_not_installed_is_not_ready_and_nothing_is_downloaded() {
    let server = Server::start(|_| reply("200 OK", ANSWER));
    let f = folders(SttEngine::Whisper);
    let (t, asked) = transcriber(&f, Some(KEY), server.port);
    let downloads = Arc::new(AtomicUsize::new(0));
    assert_eq!(
        run(&t, &downloads).await,
        Ok(Transcription::NotReady(transcribe::NotReady::Whisper))
    );
    assert_eq!(downloads.load(Ordering::SeqCst), 0);
    assert_eq!(
        asked.load(Ordering::SeqCst),
        0,
        "a Whisper user's keyring is not read"
    );
    assert!(server.requests().is_empty());
    assert!(!f.transcripts.exists(), "nothing stored, no file made");
}

#[tokio::test]
async fn elevenlabs_without_a_key_and_without_whisper_names_the_key() {
    let server = Server::start(|_| reply("200 OK", ANSWER));
    let f = folders(SttEngine::ElevenLabs);
    let (t, _) = transcriber(&f, None, server.port);
    let downloads = Arc::new(AtomicUsize::new(0));
    assert_eq!(
        run(&t, &downloads).await,
        Ok(Transcription::NotReady(transcribe::NotReady::ElevenLabsKey))
    );
    assert_eq!(downloads.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn an_elevenlabs_failure_is_its_fixed_text_and_stores_nothing() {
    let server = Server::start(|_| reply("402 Payment Required", NO_CREDITS));
    let f = folders(SttEngine::ElevenLabs);
    let (t, _) = transcriber(&f, Some(KEY), server.port);
    let downloads = Arc::new(AtomicUsize::new(0));
    assert_eq!(
        run(&t, &downloads).await,
        Ok(Transcription::Failed("No ElevenLabs credits left."))
    );
    let stored = TranscriptDb::open_ro(&f.transcripts)
        .unwrap()
        .and_then(|db| db.get(OBJECT).unwrap());
    assert_eq!(stored, None);
}

#[tokio::test]
async fn a_failed_download_is_the_service_error() {
    let server = Server::start(|_| reply("200 OK", ANSWER));
    let f = folders(SttEngine::ElevenLabs);
    let (t, _) = transcriber(&f, Some(KEY), server.port);
    let got = t
        .run(OBJECT, || async { Err(ServiceError::Throttled) })
        .await;
    assert_eq!(got, Err(ServiceError::Throttled));
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn a_job_past_its_time_limit_is_stopped_with_a_fixed_text() {
    // The server never answers in time.
    let server = Server::start(|_| {
        std::thread::sleep(Duration::from_secs(5));
        reply("200 OK", ANSWER)
    });
    let f = folders(SttEngine::ElevenLabs);
    let (mut t, _) = transcriber(&f, Some(KEY), server.port);
    t.timeout = Duration::from_millis(300);
    let downloads = Arc::new(AtomicUsize::new(0));
    assert_eq!(
        run(&t, &downloads).await,
        Ok(Transcription::Failed(TIMED_OUT))
    );
    assert!(!f.transcripts.exists());
}
