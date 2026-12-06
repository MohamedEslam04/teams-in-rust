//! Settings > Speech to text: the ElevenLabs key and the engine choice
//! (docs/designs/elevenlabs-stt.md, "1. The key" and "6. Settings").
//!
//! - **The key** lives in the system keyring (`session::stt_key`, `set_stt_key`, `delete_stt_key`),
//!   never in a file. The engine reads it once per run and keeps it in memory (`Keys.key`); Save
//!   and Remove update both. The page only ever learns whether a key is saved (`SpeechView.
//!   key_saved`). The key is never logged and never pushed to the UI.
//! - **The engine** (`GeneralPrefs.stt_engine`) is Whisper until the user picks ElevenLabs, which
//!   needs a saved key and an accepted notice (`NOTICE_VERSION`, stored as
//!   `GeneralPrefs.elevenlabs_notice`). A switch without the accepted notice only sets
//!   `notice_needed`; Cancel on the notice is `SetEngine(Whisper)`.
//! - **Save key** stores the key, then checks it with ElevenLabs without sending audio
//!   (`cloud_stt::Cloud::find_host`, then `check_permission`): the host it belongs to is kept in
//!   `GeneralPrefs.elevenlabs_host` (not a secret) and the status line says "Key works (EU data
//!   residency)" or the failure's text. A save ends any cool-off. Remove key forgets the host.
//!
//! The preferences are read from `general.json` once and kept; every change is written back at
//! once. Settings' own saves of that file take these three fields from the file (see
//! `settings::prefs::Local::save_general`). `stt_engine` reads the keyring only when ElevenLabs
//! is the saved choice, so a Whisper user's keyring is never asked.

use super::Engine;
use crate::ui_api::SpeechView;
use appearance::GeneralPrefs;
use appearance::general::SttEngine;
use session::TokenStore;
use std::path::PathBuf;
use std::sync::Arc;

/// The version of the ElevenLabs notice. A wording change bumps it, so the notice is asked again.
pub(super) const NOTICE_VERSION: u32 = 1;

const KEY_CHECKING: &str = "Key saved. Checking it with ElevenLabs…";
const KEY_REMOVED: &str = "Key removed";
const KEY_EMPTY: &str = "Paste your ElevenLabs key first.";
const KEY_ODD: &str = "That is not an ElevenLabs key: it has spaces or odd characters.";
const KEY_NOT_SAVED: &str = "Couldn't save the key in the system keyring";
const KEY_NOT_REMOVED: &str = "Couldn't remove the key from the system keyring";
const KEY_FIRST: &str = "Save your ElevenLabs key first.";
const PREFS_NOT_SAVED: &str = "Couldn't save the speech-to-text setting.";

/// What the page shows of the key and the engine.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct KeyView {
    pub engine: SttEngine,
    pub saved: bool,
    pub status: String,
    pub busy: bool,
    pub notice_needed: bool,
}

/// The key and the engine choice in memory (`speech::State.keys`). No `Debug`: it holds the key.
pub(super) struct Keys {
    /// Where the key is kept: the system keyring in the app, a map in tests.
    store: Arc<dyn TokenStore>,
    /// The key, read once: `None` while unread, `Some(None)` when there is none.
    key: Option<Option<String>>,
    /// `general.json`'s `stt_engine` and `elevenlabs_notice`, once read.
    prefs: Option<(SttEngine, u32)>,
    /// `general.json`'s `elevenlabs_host`, read with `prefs`: the host the key belongs to.
    host: Option<String>,
    status: String,
    busy: bool,
    notice_needed: bool,
}

impl Default for Keys {
    fn default() -> Keys {
        // Tests never touch the user's keyring.
        #[cfg(test)]
        let store: Arc<dyn TokenStore> = Arc::new(session::MemoryStore::default());
        #[cfg(not(test))]
        let store: Arc<dyn TokenStore> = Arc::new(session::SystemKeyring);
        Keys {
            store,
            key: None,
            prefs: None,
            host: None,
            status: String::new(),
            busy: false,
            notice_needed: false,
        }
    }
}

impl Keys {
    fn has_key(&self) -> bool {
        matches!(&self.key, Some(Some(_)))
    }

    /// The engine in use: ElevenLabs only while a key is saved (`transcribe::in_use`, the rule
    /// the MCP server's `transcribe_voice` follows too).
    fn engine(&self) -> SttEngine {
        self.prefs.map_or(SttEngine::Whisper, |(chosen, _)| {
            transcribe::in_use(chosen, self.has_key())
        })
    }

    pub(super) fn view(&self) -> KeyView {
        KeyView {
            engine: self.engine(),
            saved: self.has_key(),
            status: self.status.clone(),
            busy: self.busy,
            notice_needed: self.notice_needed,
        }
    }
}

/// The key as typed or pasted: no spaces or control characters (it goes into a header).
fn clean_key(raw: &str) -> Result<String, &'static str> {
    let key = raw.trim();
    if key.is_empty() {
        Err(KEY_EMPTY)
    } else if !key.chars().all(|c| c.is_ascii_graphic()) {
        Err(KEY_ODD)
    } else {
        Ok(key.to_owned())
    }
}

/// The fields of `SpeechView` this module owns.
pub(super) fn fill(v: &mut SpeechView, k: &KeyView) {
    v.engine = k.engine.slug().into();
    v.key_saved = k.saved;
    v.key_status = k.status.clone();
    v.key_busy = k.busy;
    v.notice_needed = k.notice_needed;
}

impl Engine {
    pub(super) fn stt_prefs_path(&self) -> Option<PathBuf> {
        Some(
            self.cache_paths()?
                .config_dir
                .join(appearance::general::FILE_NAME),
        )
    }

    /// Reads `general.json`'s speech-to-text fields once.
    fn stt_load_prefs(&self) {
        if self.speech.lock().unwrap().keys.prefs.is_some() {
            return;
        }
        let p = self
            .stt_prefs_path()
            .map(|path| GeneralPrefs::load_from(&path))
            .unwrap_or_default();
        let mut st = self.speech.lock().unwrap();
        if st.keys.prefs.is_none() {
            st.keys.prefs = Some((p.stt_engine, p.elevenlabs_notice));
            st.keys.host = p.elevenlabs_host;
        }
    }

    /// Reads the key (the keyring, off the async threads) and the preferences, once each.
    pub(super) async fn stt_load(self: &Arc<Self>) {
        let store = {
            let st = self.speech.lock().unwrap();
            st.keys.key.is_none().then(|| st.keys.store.clone())
        };
        if let Some(store) = store {
            let key = tokio::task::spawn_blocking(move || session::stt_key(&*store))
                .await
                .unwrap_or(None);
            let mut st = self.speech.lock().unwrap();
            // A Save that ran meanwhile wins.
            st.keys.key.get_or_insert(key);
        }
        self.stt_load_prefs();
    }

    /// The engine in use without waiting: Whisper when that is the saved choice, ElevenLabs when
    /// the key was read already; `None` when ElevenLabs is chosen and the keyring was not read
    /// yet (dictation then calls `stt_engine().await` first and starts at once otherwise).
    pub(super) fn stt_engine_now(&self) -> Option<SttEngine> {
        self.stt_load_prefs();
        let st = self.speech.lock().unwrap();
        match st.keys.prefs {
            Some((SttEngine::ElevenLabs, _)) => st.keys.key.is_some().then(|| st.keys.engine()),
            _ => Some(SttEngine::Whisper),
        }
    }

    /// The saved ElevenLabs key, read from the keyring once per run.
    pub(super) async fn stt_key(self: &Arc<Self>) -> Option<String> {
        self.stt_load().await;
        self.speech.lock().unwrap().keys.key.clone().flatten()
    }

    /// The engine voice messages and dictation use: Whisper unless ElevenLabs was chosen and a
    /// key is saved. The keyring is read only when ElevenLabs is the saved choice.
    pub(super) async fn stt_engine(self: &Arc<Self>) -> SttEngine {
        self.stt_load_prefs();
        let chosen = matches!(
            self.speech.lock().unwrap().keys.prefs,
            Some((SttEngine::ElevenLabs, _))
        );
        if !chosen {
            return SttEngine::Whisper;
        }
        self.stt_load().await;
        self.speech.lock().unwrap().keys.engine()
    }

    /// The host the saved key belongs to (`GeneralPrefs.elevenlabs_host`), when known.
    pub(super) fn stt_host(&self) -> Option<String> {
        self.stt_load_prefs();
        self.speech.lock().unwrap().keys.host.clone()
    }

    /// Remembers the key's host in `general.json` and in memory (`None` forgets it). A failed
    /// write is logged; the host is then found again next time.
    pub(super) fn stt_save_host(&self, host: Option<&str>) {
        self.stt_load_prefs();
        if let Some(path) = self.stt_prefs_path() {
            let mut p = GeneralPrefs::load_from(&path);
            p.elevenlabs_host = host.map(str::to_owned);
            if let Err(err) = p.save_to(&path) {
                tracing::warn!(%err, "speech: could not save the ElevenLabs host");
            }
        }
        self.speech.lock().unwrap().keys.host = host.map(str::to_owned);
    }

    fn stt_set_status(&self, status: &str, busy: bool) {
        {
            let mut st = self.speech.lock().unwrap();
            st.keys.status = status.to_owned();
            st.keys.busy = busy;
        }
        self.push_speech();
    }

    /// Changes the engine, and the accepted notice when given: written to `general.json` first,
    /// then kept in memory. A failed write says so and changes nothing.
    fn stt_save_prefs(&self, engine: SttEngine, notice: Option<u32>) -> bool {
        let Some(path) = self.stt_prefs_path() else {
            self.ui.settings_notice(PREFS_NOT_SAVED.into());
            return false;
        };
        let mut p = GeneralPrefs::load_from(&path);
        p.stt_engine = engine;
        if let Some(n) = notice {
            p.elevenlabs_notice = n;
        }
        if let Err(err) = p.save_to(&path) {
            tracing::warn!(%err, "speech: could not save the engine choice");
            self.ui.settings_notice(PREFS_NOT_SAVED.into());
            return false;
        }
        self.speech.lock().unwrap().keys.prefs = Some((p.stt_engine, p.elevenlabs_notice));
        true
    }

    /// "Save key": the key goes to the keyring and into memory, then it is checked with
    /// ElevenLabs (`stt_check_key`).
    pub(super) async fn stt_save_key(self: &Arc<Self>, raw: &str) {
        let key = match clean_key(raw) {
            Ok(k) => k,
            Err(why) => return self.stt_set_status(why, false),
        };
        self.stt_load().await;
        self.stt_set_status("", true);
        let store = self.speech.lock().unwrap().keys.store.clone();
        let k = key.clone();
        let saved = tokio::task::spawn_blocking(move || session::set_stt_key(&*store, &k)).await;
        match saved {
            Ok(Ok(())) => {
                self.speech.lock().unwrap().keys.key = Some(Some(key.clone()));
                self.stt_check_key(&key).await;
            }
            other => {
                if let Ok(Err(err)) = other {
                    tracing::warn!(%err, "speech: could not save the key in the keyring");
                }
                self.stt_set_status(KEY_NOT_SAVED, false);
            }
        }
    }

    /// After Save: finds the key's host and checks its speech-to-text permission, sending no
    /// audio. The page shows "busy" meanwhile, then "Key works (<region>)" or why not. A found
    /// host is kept even when the permission check fails. The cool-off of an earlier failure ends.
    async fn stt_check_key(self: &Arc<Self>, key: &str) {
        self.stt_set_status(KEY_CHECKING, true);
        let cloud = self.speech_cloud();
        cloud.clear_cool_off();
        let host = match cloud.find_host(key).await {
            Ok(host) => host,
            Err(failure) => return self.stt_set_status(failure.text(), false),
        };
        self.stt_save_host(Some(&host));
        match cloud.check_permission(key, &host).await {
            Ok(()) => {
                let works = format!("Key works ({})", super::cloud_stt::region_name(&host));
                self.stt_set_status(&works, false);
            }
            Err(failure) => self.stt_set_status(failure.text(), false),
        }
    }

    /// "Remove key": out of the keyring and out of memory, with its host; the engine goes back to
    /// Whisper.
    pub(super) async fn stt_remove_key(self: &Arc<Self>) {
        self.stt_load().await;
        self.stt_set_status("", true);
        let store = self.speech.lock().unwrap().keys.store.clone();
        let removed = tokio::task::spawn_blocking(move || session::delete_stt_key(&*store)).await;
        if !matches!(removed, Ok(Ok(()))) {
            if let Ok(Err(err)) = removed {
                tracing::warn!(%err, "speech: could not remove the key from the keyring");
            }
            return self.stt_set_status(KEY_NOT_REMOVED, false);
        }
        {
            let mut st = self.speech.lock().unwrap();
            st.keys.key = Some(None);
            st.keys.notice_needed = false;
        }
        self.stt_save_host(None);
        let was = self.speech.lock().unwrap().keys.prefs;
        if matches!(was, Some((SttEngine::ElevenLabs, _))) {
            let notice = was.map(|(_, n)| n);
            self.stt_save_prefs(SttEngine::Whisper, notice);
        }
        self.stt_set_status(KEY_REMOVED, false);
    }

    /// The engine picked on the page. ElevenLabs needs a saved key, and the notice accepted
    /// first (`notice_needed`); Whisper always works and also answers the notice's Cancel.
    pub(super) async fn stt_set_engine(self: &Arc<Self>, engine: SttEngine) {
        self.stt_load().await;
        if engine == SttEngine::Whisper {
            self.speech.lock().unwrap().keys.notice_needed = false;
            self.stt_save_prefs(SttEngine::Whisper, None);
            return self.push_speech();
        }
        let (has_key, accepted) = {
            let st = self.speech.lock().unwrap();
            let accepted = st.keys.prefs.map_or(0, |(_, n)| n);
            (st.keys.has_key(), accepted)
        };
        if !has_key {
            self.speech.lock().unwrap().keys.notice_needed = false;
            return self.stt_set_status(KEY_FIRST, false);
        }
        if accepted < NOTICE_VERSION {
            self.speech.lock().unwrap().keys.notice_needed = true;
            return self.push_speech();
        }
        self.speech.lock().unwrap().keys.notice_needed = false;
        self.stt_save_prefs(SttEngine::ElevenLabs, None);
        self.push_speech();
    }

    /// The notice's Accept: remembers the version and switches to ElevenLabs.
    pub(super) async fn stt_accept_notice(self: &Arc<Self>) {
        self.stt_load().await;
        let (asked, has_key) = {
            let st = self.speech.lock().unwrap();
            (st.keys.notice_needed, st.keys.has_key())
        };
        if !asked {
            return;
        }
        self.speech.lock().unwrap().keys.notice_needed = false;
        if !has_key {
            return self.stt_set_status(KEY_FIRST, false);
        }
        self.stt_save_prefs(SttEngine::ElevenLabs, Some(NOTICE_VERSION));
        self.push_speech();
    }

    /// Tests: keep the key in `store` instead of the default in-memory one.
    #[cfg(test)]
    pub(crate) fn test_set_token_store(&self, store: Arc<dyn TokenStore>) {
        self.speech.lock().unwrap().keys.store = store;
    }

    /// Tests: ElevenLabs chosen (notice accepted) with `key` saved on `host`, in memory only, and
    /// the rows told so.
    #[cfg(test)]
    pub(crate) fn test_choose_elevenlabs(&self, key: &str, host: &str) {
        {
            let mut st = self.speech.lock().unwrap();
            st.keys.key = Some(Some(key.to_owned()));
            st.keys.prefs = Some((SttEngine::ElevenLabs, NOTICE_VERSION));
            st.keys.host = Some(host.to_owned());
        }
        self.ui.speech_cloud(true);
    }

    /// Tests: what the page shows of the key and the engine.
    #[cfg(test)]
    pub(super) fn test_key_view(&self) -> KeyView {
        self.speech.lock().unwrap().keys.view()
    }
}

#[cfg(test)]
mod tests;
