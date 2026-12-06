//! The engine choice and the shared dispatch. ElevenLabs runs against the loopback server of
//! `elevenlabs::testing`; Whisper never runs a helper here (no build is installed).

use super::*;
use crate::elevenlabs::testing::{ANSWER, KEY, MODELS, Server, reply};
use crate::elevenlabs::{Cloud, HOSTS};
use std::cell::Cell;
use std::sync::Mutex;

fn save(config: &Path, engine: SttEngine, host: Option<&str>) {
    let prefs = GeneralPrefs {
        stt_engine: engine,
        elevenlabs_host: host.map(str::to_owned),
        ..GeneralPrefs::default()
    };
    prefs
        .save_to(&config.join(appearance::general::FILE_NAME))
        .unwrap();
}

/// `select` on fresh folders, with `key` as the keyring's answer. The second value: whether the
/// keyring was asked.
fn pick(config: &Path, data: &Path, key: Option<&str>) -> (Result<Engine, NotReady>, bool) {
    let asked = Cell::new(false);
    let read_key = || {
        asked.set(true);
        key.map(str::to_owned)
    };
    let got = select(Setup {
        config_dir: config,
        data_dir: data,
        read_key: &read_key,
        threads: 2,
        cloud: Arc::new(Cloud::new(true)),
    });
    (got, asked.get())
}

fn name(r: &Result<Engine, NotReady>) -> Result<&'static str, NotReady> {
    r.as_ref().map(Engine::stored_name).map_err(|e| *e)
}

#[test]
fn elevenlabs_needs_a_key_and_whisper_is_the_rest() {
    use SttEngine::{ElevenLabs, Whisper};
    assert_eq!(in_use(ElevenLabs, true), ElevenLabs);
    assert_eq!(in_use(ElevenLabs, false), Whisper);
    assert_eq!(in_use(Whisper, true), Whisper);
    assert_eq!(in_use(Whisper, false), Whisper);
}

#[test]
fn whisper_chosen_but_not_installed_names_whisper_and_never_asks_the_keyring() {
    let (config, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    // No general.json at all: the default is Whisper.
    let (got, asked) = pick(config.path(), data.path(), Some(KEY));
    assert_eq!(name(&got), Err(NotReady::Whisper));
    assert!(!asked, "a Whisper user's keyring is never read");
    save(config.path(), SttEngine::Whisper, None);
    let (got, asked) = pick(config.path(), data.path(), Some(KEY));
    assert_eq!(name(&got), Err(NotReady::Whisper));
    assert!(!asked);
    assert!(NotReady::Whisper.what().contains("Whisper"));
}

#[test]
fn elevenlabs_chosen_with_a_key_is_elevenlabs() {
    let (config, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    save(config.path(), SttEngine::ElevenLabs, Some(HOSTS[1]));
    let (got, asked) = pick(config.path(), data.path(), Some(KEY));
    assert!(asked);
    assert_eq!(name(&got), Ok(stt::db::ENGINE_ELEVENLABS));
}

#[test]
fn elevenlabs_chosen_without_a_key_and_without_whisper_names_the_key() {
    let (config, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    save(config.path(), SttEngine::ElevenLabs, None);
    let (got, asked) = pick(config.path(), data.path(), None);
    assert!(asked);
    assert_eq!(name(&got), Err(NotReady::ElevenLabsKey));
    assert!(NotReady::ElevenLabsKey.what().contains("ElevenLabs key"));
}

/// The files `whisper::installed` looks for, at their pinned sizes (sparse files).
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn install_whisper(data: &Path) {
    let layout = whisper::Layout::new(data.to_path_buf());
    let sized = |path: std::path::PathBuf, bytes: u64| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::File::create(&path)
            .unwrap()
            .set_len(bytes)
            .unwrap();
    };
    let helper = &whisper::helpers_here()[0];
    sized(layout.helper(helper.build), 10);
    sized(layout.model_file(&stt::pins::MODEL), stt::pins::MODEL.bytes);
    sized(
        layout.model_file(&stt::pins::VAD_MODEL),
        stt::pins::VAD_MODEL.bytes,
    );
    assert!(whisper::installed(&layout));
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn elevenlabs_chosen_without_a_key_runs_whisper_like_the_transcribe_button() {
    let (config, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    install_whisper(data.path());
    save(config.path(), SttEngine::ElevenLabs, None);
    let (got, _) = pick(config.path(), data.path(), None);
    assert_eq!(name(&got), Ok(stt::db::ENGINE_WHISPER));
    save(config.path(), SttEngine::Whisper, None);
    let (got, _) = pick(config.path(), data.path(), None);
    assert_eq!(name(&got), Ok(stt::db::ENGINE_WHISPER));
}

fn input(bytes: &[u8]) -> Input<'_> {
    Input {
        object_id: "0-weu-d2-abc",
        bytes,
        audio_ms: None,
        max_ms: None,
    }
}

fn cancel() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

#[tokio::test]
async fn elevenlabs_through_the_dispatch_stores_its_name_and_finds_the_host_once() {
    let server = Server::start(|req| match req.method.as_str() {
        "GET" => reply("200 OK", MODELS),
        _ => reply("200 OK", ANSWER),
    });
    let found = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let f = found.clone();
    let engine = Engine::ElevenLabs(
        elevenlabs::ElevenLabs::new(Arc::new(Cloud::loopback(server.port)), KEY.into(), None)
            .on_host(Arc::new(move |h: &str| {
                f.lock().unwrap().push(h.to_owned())
            })),
    );
    let s = seen.clone();
    let watch: Watch = Arc::new(move |w: Seen<'_>| {
        if let Seen::Upload(p) = w {
            s.lock().unwrap().push(p);
        }
    });
    // The real clip of the speed test: its length is decoded for the deadline.
    let t = engine
        .transcribe(input(stt::SPEED_TEST_CLIP), cancel(), watch)
        .await
        .unwrap();
    assert_eq!(t.engine, stt::db::ENGINE_ELEVENLABS);
    assert_eq!(t.object_id, "0-weu-d2-abc");
    assert_eq!(t.status, stt::db::Status::Done);
    assert_eq!(t.segments.len(), 3);
    assert!(t.audio_ms > 20_000, "{}", t.audio_ms);
    assert_eq!(*found.lock().unwrap(), vec![HOSTS[0].to_owned()]);
    assert_eq!(seen.lock().unwrap().last(), Some(&100));
    let reqs = server.requests();
    assert_eq!(
        reqs.iter().map(|r| r.method.as_str()).collect::<Vec<_>>(),
        ["GET", "POST"]
    );
}

#[tokio::test]
async fn a_clip_over_the_cap_is_not_sent() {
    let server = Server::start(|_| reply("200 OK", ANSWER));
    let engine = Engine::ElevenLabs(elevenlabs::ElevenLabs::new(
        Arc::new(Cloud::loopback(server.port)),
        KEY.into(),
        Some(HOSTS[0].into()),
    ));
    let got = engine
        .transcribe(
            Input {
                max_ms: Some(1_000),
                ..input(stt::SPEED_TEST_CLIP)
            },
            cancel(),
            quiet(),
        )
        .await;
    assert_eq!(got.unwrap_err(), JobError::ClipTooLong);
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn whisper_reports_fixed_failures() {
    let data = tempfile::tempdir().unwrap();
    let engine = Engine::Whisper(whisper::Whisper {
        layout: whisper::Layout::new(data.path().to_path_buf()),
        threads: 1,
    });
    let junk = engine
        .transcribe(input(b"not audio"), cancel(), quiet())
        .await;
    assert_eq!(junk.unwrap_err(), JobError::NoAudio);
    // A real recording, but no helper build is installed.
    let none = engine
        .transcribe(input(stt::SPEED_TEST_CLIP), cancel(), quiet())
        .await;
    assert_eq!(none.unwrap_err(), JobError::Failed);
    assert_eq!(JobError::NoAudio.text(), "Couldn't load the voice message.");
    assert_eq!(JobError::Failed.text(), "Transcription failed.");
    assert_eq!(JobError::TooLong.text(), "Transcription took too long");
}
