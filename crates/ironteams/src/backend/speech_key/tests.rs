//! The ElevenLabs key and the engine choice through the engine, with an in-memory keyring and a
//! temporary config folder. Requests go only to the loopback server of `cloud_stt/tests.rs` (the
//! app's client sends nothing under test). The key is a made-up string.

use super::*;
use crate::backend::SecretKey;
use crate::backend::SpeechCmd;
use crate::backend::cloud_stt::tests::{MISSING_FILE, MODELS, RESIDENCY, Server, reply};
use crate::backend::cloud_stt::{Cloud, Failure};
use crate::backend::speech::tests::engine_at_home;
use session::MemoryStore;

const KEY: &str = "sk_0123456789abcdef0123456789abcdef";

fn on_disk(paths: &session::Paths) -> GeneralPrefs {
    GeneralPrefs::load_from(&paths.config_dir.join(appearance::general::FILE_NAME))
}

fn save_key(k: &str) -> SpeechCmd {
    SpeechCmd::SaveKey(SecretKey::new(k))
}

/// An engine with an empty keyring, and a key saved in it when `with_key`.
async fn setup(
    with_key: bool,
) -> (
    Arc<Engine>,
    crate::AppWindow,
    tempfile::TempDir,
    session::Paths,
    Arc<MemoryStore>,
) {
    let (e, w, tmp, paths) = engine_at_home();
    let store = Arc::new(MemoryStore::default());
    e.test_set_token_store(store.clone());
    if with_key {
        e.speech_cmd(save_key(KEY)).await.unwrap();
    }
    (e, w, tmp, paths, store)
}

#[tokio::test]
async fn saving_a_key_puts_it_in_the_keyring_and_the_page_only_learns_that_one_is_saved() {
    let (e, _w, _tmp, paths, store) = setup(false).await;
    assert_eq!(e.test_key_view(), KeyView::default());
    e.speech_cmd(save_key(&format!("  {KEY}\n"))).await.unwrap();
    assert_eq!(store.keys(), [session::STT_KEY_ENTRY]);
    assert_eq!(session::stt_key(&*store).as_deref(), Some(KEY), "trimmed");
    let view = e.test_key_view();
    assert!(view.saved && !view.busy, "{view:?}");
    assert_eq!(
        view.status,
        Failure::Offline.text(),
        "the check after Save cannot reach ElevenLabs in a test"
    );
    assert_eq!(view.engine, SttEngine::Whisper, "saving does not switch");
    // Nothing the page gets, a log line or a file holds the key.
    assert!(!format!("{view:?}").contains("0123456789abcdef"));
    assert!(!format!("{:?}", save_key(KEY)).contains("0123456789abcdef"));
    let general = std::fs::read_to_string(paths.config_dir.join(appearance::general::FILE_NAME));
    assert!(!general.unwrap_or_default().contains("0123456789abcdef"));
}

#[tokio::test]
async fn the_key_is_read_from_the_keyring_once_and_kept_in_memory() {
    let (e, _w, _tmp, _paths, store) = setup(false).await;
    assert_eq!(e.stt_key().await, None);
    // A key put in the keyring behind the engine's back is not seen: it was read once.
    session::set_stt_key(&*store, KEY).unwrap();
    assert_eq!(e.stt_key().await, None);

    let (e, _w, _tmp, _paths, store) = setup(false).await;
    session::set_stt_key(&*store, KEY).unwrap();
    assert_eq!(e.stt_key().await.as_deref(), Some(KEY), "read on first use");
    store.delete(session::STT_KEY_ENTRY).unwrap();
    assert_eq!(e.stt_key().await.as_deref(), Some(KEY), "and then kept");
}

#[tokio::test]
async fn an_empty_or_odd_key_is_refused_and_nothing_is_stored() {
    let (e, _w, _tmp, _paths, store) = setup(false).await;
    for (typed, say) in [
        ("", KEY_EMPTY),
        ("   ", KEY_EMPTY),
        ("sk_abc def", KEY_ODD),
        ("sk_\u{627}\u{644}", KEY_ODD),
    ] {
        e.speech_cmd(save_key(typed)).await.unwrap();
        let view = e.test_key_view();
        assert_eq!(
            (view.saved, view.status.as_str()),
            (false, say),
            "{typed:?}"
        );
    }
    assert!(store.keys().is_empty());
}

#[tokio::test]
async fn a_keyring_that_refuses_says_so_and_no_key_is_kept() {
    struct Closed;
    impl TokenStore for Closed {
        fn get(&self, _: &str) -> session::Result<Option<String>> {
            Ok(None)
        }
        fn set(&self, _: &str, _: &str) -> session::Result<()> {
            Err(session::Error::Account("locked".into()))
        }
        fn delete(&self, _: &str) -> session::Result<()> {
            Err(session::Error::Account("locked".into()))
        }
    }
    let (e, _w, _tmp, _paths, _store) = setup(false).await;
    e.test_set_token_store(Arc::new(Closed));
    e.speech_cmd(save_key(KEY)).await.unwrap();
    let view = e.test_key_view();
    assert_eq!((view.saved, view.busy), (false, false));
    assert_eq!(view.status, KEY_NOT_SAVED);
    assert_eq!(e.stt_key().await, None);
}

#[tokio::test]
async fn an_engine_without_a_key_stays_whisper() {
    let (e, _w, _tmp, paths, _store) = setup(false).await;
    e.speech_cmd(SpeechCmd::SetEngine(SttEngine::ElevenLabs))
        .await
        .unwrap();
    let view = e.test_key_view();
    assert_eq!(view.engine, SttEngine::Whisper);
    assert!(!view.notice_needed, "no notice before there is a key");
    assert_eq!(view.status, KEY_FIRST);
    assert_eq!(on_disk(&paths).stt_engine, SttEngine::Whisper);
    assert_eq!(e.stt_engine().await, SttEngine::Whisper);
}

#[tokio::test]
async fn the_first_switch_to_elevenlabs_asks_for_the_notice_and_cancel_keeps_whisper() {
    let (e, _w, _tmp, paths, _store) = setup(true).await;
    e.speech_cmd(SpeechCmd::SetEngine(SttEngine::ElevenLabs))
        .await
        .unwrap();
    let view = e.test_key_view();
    assert!(view.notice_needed);
    assert_eq!(view.engine, SttEngine::Whisper, "unchanged until accepted");
    assert_eq!(on_disk(&paths).stt_engine, SttEngine::Whisper);

    // Cancel on the notice is "Whisper".
    e.speech_cmd(SpeechCmd::SetEngine(SttEngine::Whisper))
        .await
        .unwrap();
    let view = e.test_key_view();
    assert!(!view.notice_needed);
    assert_eq!(view.engine, SttEngine::Whisper);
    assert_eq!(on_disk(&paths).elevenlabs_notice, 0, "nothing accepted");

    // An Accept nobody asked for does nothing.
    e.speech_cmd(SpeechCmd::AcceptNotice).await.unwrap();
    assert_eq!(e.test_key_view().engine, SttEngine::Whisper);
    assert_eq!(on_disk(&paths).elevenlabs_notice, 0);
}

#[tokio::test]
async fn accepting_the_notice_switches_and_it_is_not_asked_again() {
    let (e, _w, _tmp, paths, _store) = setup(true).await;
    e.speech_cmd(SpeechCmd::SetEngine(SttEngine::ElevenLabs))
        .await
        .unwrap();
    e.speech_cmd(SpeechCmd::AcceptNotice).await.unwrap();
    let view = e.test_key_view();
    assert_eq!(view.engine, SttEngine::ElevenLabs);
    assert!(!view.notice_needed);
    let saved = on_disk(&paths);
    assert_eq!(saved.stt_engine, SttEngine::ElevenLabs);
    assert_eq!(saved.elevenlabs_notice, NOTICE_VERSION);
    assert_eq!(e.stt_engine().await, SttEngine::ElevenLabs);

    e.speech_cmd(SpeechCmd::SetEngine(SttEngine::Whisper))
        .await
        .unwrap();
    assert_eq!(on_disk(&paths).stt_engine, SttEngine::Whisper);
    e.speech_cmd(SpeechCmd::SetEngine(SttEngine::ElevenLabs))
        .await
        .unwrap();
    let view = e.test_key_view();
    assert_eq!(
        view.engine,
        SttEngine::ElevenLabs,
        "the notice was accepted"
    );
    assert!(!view.notice_needed);
    assert_eq!(on_disk(&paths).stt_engine, SttEngine::ElevenLabs);
}

#[tokio::test]
async fn removing_the_key_deletes_it_and_the_engine_goes_back_to_whisper() {
    let (e, _w, _tmp, paths, store) = setup(true).await;
    e.speech_cmd(SpeechCmd::SetEngine(SttEngine::ElevenLabs))
        .await
        .unwrap();
    e.speech_cmd(SpeechCmd::AcceptNotice).await.unwrap();
    e.speech_cmd(SpeechCmd::RemoveKey).await.unwrap();
    assert!(store.keys().is_empty());
    let view = e.test_key_view();
    assert_eq!((view.saved, view.engine), (false, SttEngine::Whisper));
    assert_eq!(view.status, KEY_REMOVED);
    assert_eq!(e.stt_key().await, None);
    let saved = on_disk(&paths);
    assert_eq!(saved.stt_engine, SttEngine::Whisper);
    assert_eq!(
        saved.elevenlabs_notice, NOTICE_VERSION,
        "the notice stays accepted"
    );
}

#[tokio::test]
async fn a_saved_choice_of_elevenlabs_without_a_key_reads_as_whisper() {
    // The key was deleted outside IronTeams while ElevenLabs was the engine.
    let (e, _w, _tmp, paths, _store) = setup(false).await;
    let path = paths.config_dir.join(appearance::general::FILE_NAME);
    GeneralPrefs {
        stt_engine: SttEngine::ElevenLabs,
        elevenlabs_notice: NOTICE_VERSION,
        ..GeneralPrefs::default()
    }
    .save_to(&path)
    .unwrap();
    assert_eq!(e.stt_engine().await, SttEngine::Whisper);
    assert_eq!(e.test_key_view().engine, SttEngine::Whisper);
}

#[tokio::test]
async fn saving_a_key_finds_its_host_checks_it_and_names_the_region() {
    const EU: &str = "api.eu.residency.elevenlabs.io";
    let server = Server::start(|req| match (req.method.as_str(), req.host.as_str()) {
        ("GET", EU) => reply("200 OK", MODELS),
        ("GET", _) => reply("401 Unauthorized", RESIDENCY),
        // The permission check sends no file: a missing-file answer means it may transcribe.
        _ => reply("400 Bad Request", MISSING_FILE),
    });
    let (e, _w, _tmp, paths, _store) = setup(false).await;
    e.test_set_cloud(Cloud::loopback(server.port));
    e.speech_cmd(save_key(KEY)).await.unwrap();
    let view = e.test_key_view();
    assert_eq!(
        (view.status.as_str(), view.busy),
        ("Key works (EU data residency)", false)
    );
    assert_eq!(on_disk(&paths).elevenlabs_host.as_deref(), Some(EU));
    assert_eq!(e.stt_host().as_deref(), Some(EU));
    let posts: Vec<_> = server
        .requests()
        .into_iter()
        .filter(|r| r.method == "POST")
        .collect();
    assert_eq!(posts.len(), 1, "one permission check");
    assert_eq!(posts[0].host, EU);

    // Remove forgets the host.
    e.speech_cmd(SpeechCmd::RemoveKey).await.unwrap();
    assert_eq!(on_disk(&paths).elevenlabs_host, None);
    assert_eq!(e.stt_host(), None);
}

#[tokio::test]
async fn a_key_without_the_permission_says_so_and_keeps_its_host() {
    let server = Server::start(|req| match req.method.as_str() {
        "GET" => reply("200 OK", MODELS),
        _ => reply(
            "401 Unauthorized",
            crate::backend::cloud_stt::tests::MISSING_PERMISSION,
        ),
    });
    let (e, _w, _tmp, paths, _store) = setup(false).await;
    e.test_set_cloud(Cloud::loopback(server.port));
    e.speech_cmd(save_key(KEY)).await.unwrap();
    assert_eq!(e.test_key_view().status, Failure::NoPermission.text());
    assert_eq!(
        on_disk(&paths).elevenlabs_host.as_deref(),
        Some("api.elevenlabs.io")
    );
}
