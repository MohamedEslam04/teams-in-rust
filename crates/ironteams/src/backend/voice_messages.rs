//! Voice messages: the players in chat rows and the recorder in the composer.
//!
//! A received voice message is fetched once into the media cache (`<object id>.m4a`, the file the
//! old "▶ Play" link wrote too), decoded with the `voice` crate and turned into waveform bars,
//! which are kept next to it (`<object id>.peaks.json`) so a restart does not decode again. Until
//! then the row shows quiet placeholder bars.
//!
//! Which messages I have played is local, per account, in the store's key/value table
//! (`voice-played:<self MRI>`): Teams keeps no such mark. My own messages never count as unplayed.
//!
//! Teams' own transcript of a message, when Teams made one, is fetched once in the background and
//! kept next to the recording (`<object id>.teams.json`, [`TeamsPreview`]); the row shows it as a
//! preview. A "no transcript" answer is asked again once, an hour later. A failed fetch keeps
//! nothing: the next session asks again. Fetching it never runs Whisper.

use super::Engine;
use super::ffmpeg_tool::Purpose;
use super::speech;
use crate::data::{SegmentData, VoiceData};
use crate::support::save_as;
use crate::ui_api::{PlayerView, RecorderView};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use store::OutboxKind;
use teams_proto::cards::VoiceClip;
use teams_proto::recaps::Cue;

/// Key prefix of the played list; the account follows.
const PLAYED_PREFIX: &str = "voice-played:";
/// The played list keeps this many messages, the most recent ones.
const PLAYED_MAX: usize = 2000;
/// Bars of a message's waveform.
pub(super) const BARS: usize = 48;
/// Largest voice message fetched (15 minutes of 64 kbit/s AAC is about 7 MB).
const MAX_BYTES: usize = 64 * 1024 * 1024;
/// The version of the cached Teams transcript file; another one is read as absent.
const TEAMS_CACHE_VERSION: u32 = 1;
/// Teams' "no transcript" answer is asked again once, this long after.
const TEAMS_RECHECK_MS: i64 = 60 * 60 * 1000;

/// Waits before the retries of a recording download Teams answered with 403. A message that has
/// just arrived can be refused for a few seconds before its media object is readable (the same
/// object answers a moment later); a recording that stays refused is a real refusal. The last
/// retry follows a token refresh.
const REFUSED_WAITS: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(13),
];

/// True for the 403 answer of the media service.
fn is_refused(err: &teams_proto::Error) -> bool {
    matches!(err, teams_proto::Error::Status { status: 403, .. })
}

/// Runs `attempt(n)` (`n` counts from 0), and again after each of `waits` while it is refused
/// with 403. Any other answer, or the last refusal, is returned as it is: one failure, no loop.
async fn retry_refused<T, F, Fut>(
    waits: &[Duration],
    mut attempt: F,
) -> Result<T, teams_proto::Error>
where
    F: FnMut(usize) -> Fut,
    Fut: std::future::Future<Output = Result<T, teams_proto::Error>>,
{
    let mut n = 0;
    loop {
        match attempt(n).await {
            Err(e) if is_refused(&e) && n < waits.len() => {
                tokio::time::sleep(waits[n]).await;
                n += 1;
            }
            other => return other,
        }
    }
}

/// The host of an address, for a log line (never the path or the query).
fn host_of(url: &str) -> &str {
    url.split("://")
        .nth(1)
        .and_then(|rest| rest.split(['/', '?']).next())
        .unwrap_or("")
}

/// A message's waveform and exact length, as cached next to its recording.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Waveform {
    pub peaks: Vec<f32>,
    pub duration_ms: u64,
}

/// Teams' own transcript of a message, as cached next to its recording (`<key>.teams.json`).
/// Empty `cues` is Teams' "no transcript" answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct TeamsPreview {
    pub v: u32,
    /// When Teams answered.
    pub checked_ms: i64,
    /// The answer came from the second ask, after a "no transcript".
    pub rechecked: bool,
    pub cues: Vec<TeamsCue>,
}

/// A sentence of Teams' transcript.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct TeamsCue {
    pub start_ms: i64,
    pub text: String,
}

/// Teams should be asked: it never was, or it said "no transcript" at least an hour ago and was
/// not asked again yet.
fn teams_due(known: Option<&TeamsPreview>, now_ms: i64) -> bool {
    known.is_none_or(|p| {
        p.cues.is_empty() && !p.rechecked && now_ms - p.checked_ms >= TEAMS_RECHECK_MS
    })
}

/// What Teams answered at `now_ms`, after what was known before (`known`, a "no transcript").
fn teams_answer(known: Option<&TeamsPreview>, cues: Vec<Cue>, now_ms: i64) -> TeamsPreview {
    TeamsPreview {
        v: TEAMS_CACHE_VERSION,
        checked_ms: now_ms,
        rechecked: known.is_some(),
        cues: cues
            .into_iter()
            .map(|c| TeamsCue {
                start_ms: c.start_ms,
                text: c.text,
            })
            .collect(),
    }
}

/// The Teams transcript a row shows: none for a deleted message.
fn teams_segments(known: Option<&TeamsPreview>, deleted: bool) -> Vec<SegmentData> {
    match known {
        Some(p) if !deleted => p
            .cues
            .iter()
            .map(|c| SegmentData {
                text: c.text.clone(),
                low: false,
                t0_ms: c.start_ms.clamp(0, i64::from(i32::MAX)) as i32,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// A message being sent plays from a local key: it has no object at Teams yet.
fn is_local(key: &str) -> bool {
    key.starts_with("local-")
}

/// The player's key while the recording is listened back.
const PREVIEW_KEY: &str = "recording-preview";
/// Live waveform bars of the recorder.
const LIVE_BARS: usize = 40;
/// How often the player and the recorder are drawn while one of them runs.
const TICK: Duration = Duration::from_millis(50);
/// A recording shorter than this is dropped instead of sent (a slip of the button).
const SHORTEST: Duration = Duration::from_millis(800);
/// The speeds the speed button cycles through.
const SPEEDS: [f32; 3] = [1.0, 1.5, 2.0];

/// Commands of the voice player (`VoiceStore`) and recorder (`VoiceRecStore`).
#[derive(Debug, Clone, PartialEq)]
pub enum VoiceCmd {
    /// Play or pause a message: its key and media URL.
    Toggle(String, String),
    /// Jump to a fraction of a message, playing it.
    Seek(String, String, f32),
    CycleSpeed,
    RecordStart,
    RecordPause,
    RecordResume,
    RecordDiscard,
    RecordSend,
    PreviewToggle,
    PreviewSeek(f32),
    /// The banner's "Download ffmpeg" (Linux, `ffmpeg_tool`).
    DownloadFfmpeg,
}

pub(super) struct State {
    /// Played messages, oldest first; loaded on first use.
    played: Option<Vec<String>>,
    waves: HashMap<String, Waveform>,
    fetching: HashSet<String>,
    failed: HashSet<String>,
    /// Teams' transcripts known, by key (cached on disk too).
    teams: HashMap<String, TeamsPreview>,
    /// Keys whose Teams transcript is being asked for, or whose ask failed this session.
    teams_fetching: HashSet<String>,
    player: Option<voice::Player>,
    /// The decoded message the player holds.
    clip: Option<(String, Arc<voice::Clip>)>,
    speed: f32,
    loading: String,
    recorder: Option<voice::Recorder>,
    /// Where the recording goes: the chat (or thread) open when it started.
    recording_for: Option<String>,
    rec_state: &'static str,
    /// What was recorded up to the pause, for listening back and its waveform.
    preview: Option<Arc<voice::Clip>>,
    problem: String,
    ticking: bool,
}

impl Default for State {
    fn default() -> Self {
        State {
            played: None,
            waves: HashMap::new(),
            fetching: HashSet::new(),
            failed: HashSet::new(),
            teams: HashMap::new(),
            teams_fetching: HashSet::new(),
            player: None,
            clip: None,
            speed: 1.0,
            loading: String::new(),
            recorder: None,
            recording_for: None,
            rec_state: "idle",
            preview: None,
            problem: String::new(),
            ticking: false,
        }
    }
}

/// A recording begins: the bar shows "starting" until the microphone is open.
fn begin_start(st: &mut State, target: String) {
    st.recording_for = Some(target);
    st.rec_state = "starting";
    st.preview = None;
    st.problem.clear();
}

/// The speed after `speed` on the speed button.
pub(super) fn next_speed(speed: f32) -> f32 {
    let at = SPEEDS.iter().position(|s| (s - speed).abs() < 0.01);
    SPEEDS[at.map_or(0, |i| (i + 1) % SPEEDS.len())]
}

/// True when the recording can be encoded: ffmpeg runs (`IRONTEAMS_FFMPEG`, beside the executable,
/// downloaded or on `PATH`), or the system's AAC encoder is there (Windows, macOS).
fn encoder_present() -> bool {
    voice::encoder_available()
}

/// The chosen microphone and speaker (Settings > Devices).
pub(super) fn chosen_devices() -> devices::DevicePrefs {
    session::Paths::new()
        .map(|p| super::settings::Local::load(&p.config_dir).devices)
        .unwrap_or_default()
}

/// The media object id in an AMS URL (`…/v1/objects/<id>/views/audio`), reduced to the
/// characters a file name may hold ([`teams_proto::voice::object_id`]). It names the cached files
/// and identifies the message for the player.
pub(crate) fn object_key(url: &str) -> String {
    teams_proto::voice::object_id(url)
}

/// Calm bars shown until the recording is fetched: the same for a key every time, so a row
/// does not flicker when it is drawn again.
pub(super) fn placeholder(key: &str, bars: usize) -> Vec<f32> {
    let mut h: u32 = 2_166_136_261;
    for b in key.bytes() {
        h = (h ^ u32::from(b)).wrapping_mul(16_777_619);
    }
    (0..bars)
        .map(|i| {
            h ^= h << 13;
            h ^= h >> 17;
            h ^= h << 5;
            let wobble = (h % 1000) as f32 / 1000.0;
            // A soft hump in the middle, like speech, between 0.15 and 0.45.
            let middle = 1.0 - ((i as f32 + 0.5) / bars as f32 * 2.0 - 1.0).abs();
            0.15 + 0.15 * middle + 0.15 * wobble
        })
        .collect()
}

/// Adds `key` to the played list (most recent last, at most [`PLAYED_MAX`]). False when it was
/// there already.
pub(super) fn mark_played(list: &mut Vec<String>, key: &str) -> bool {
    if list.iter().any(|k| k == key) {
        return false;
    }
    list.push(key.to_owned());
    if list.len() > PLAYED_MAX {
        let extra = list.len() - PLAYED_MAX;
        list.drain(..extra);
    }
    true
}

fn media_dir() -> Option<PathBuf> {
    Some(super::cache::media_dir(
        &super::cache::current_account_dir()?
    ))
}

/// Where a voice message's recording is cached.
pub(super) fn media_path(key: &str) -> Option<PathBuf> {
    Some(media_dir()?.join(format!("{key}.m4a")))
}

fn wave_path(key: &str) -> Option<PathBuf> {
    Some(media_dir()?.join(format!("{key}.peaks.json")))
}

fn teams_path(key: &str) -> Option<PathBuf> {
    Some(media_dir()?.join(format!("{key}.teams.json")))
}

/// The cached Teams transcript of `key`, when there is one of this version.
fn read_teams(key: &str) -> Option<TeamsPreview> {
    let bytes = std::fs::read(teams_path(key)?).ok()?;
    serde_json::from_slice::<TeamsPreview>(&bytes)
        .ok()
        .filter(|p| p.v == TEAMS_CACHE_VERSION)
}

fn write_teams(key: &str, p: &TeamsPreview) {
    let Some(path) = teams_path(key) else { return };
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&path, serde_json::to_vec(p).unwrap_or_default()));
    if let Err(err) = written {
        tracing::warn!(%err, "Teams' transcript of a voice message not cached");
    }
}

impl Engine {
    /// The players of a row's voice messages. A message whose waveform is not known yet gets
    /// placeholder bars and is fetched in the background; the rows are drawn again when it is.
    /// Teams' transcript is fetched the same way; Whisper's state comes from the transcription
    /// queue, else the stored transcript (`speech_row`). A `deleted` row shows neither.
    pub(super) fn voice_rows(
        self: &Arc<Self>,
        clips: &[VoiceClip],
        mine: bool,
        deleted: bool,
    ) -> Vec<VoiceData> {
        let mut out = Vec::with_capacity(clips.len());
        for clip in clips {
            let key = object_key(&clip.url);
            if key.is_empty() {
                continue;
            }
            let local = is_local(&key);
            let (wave, failed, unplayed, teams, teams_wanted) = {
                let mut st = self.voice.lock().unwrap();
                self.load_played(&mut st);
                if !st.waves.contains_key(&key)
                    && let Some(w) = wave_path(&key)
                        .and_then(|p| std::fs::read(p).ok())
                        .and_then(|b| serde_json::from_slice::<Waveform>(&b).ok())
                {
                    st.waves.insert(key.clone(), w);
                }
                let played = st.played.as_ref().is_some_and(|l| l.contains(&key));
                let asks_teams = !local && !deleted;
                if asks_teams
                    && !st.teams.contains_key(&key)
                    && let Some(p) = read_teams(&key)
                {
                    st.teams.insert(key.clone(), p);
                }
                let known = st.teams.get(&key);
                (
                    st.waves.get(&key).cloned(),
                    st.failed.contains(&key),
                    !mine && !played,
                    teams_segments(known, deleted),
                    asks_teams && teams_due(known, teams_proto::time::now_ms()),
                )
            };
            if wave.is_none() && !failed {
                self.fetch_voice(key.clone(), clip.url.clone());
            }
            if teams_wanted {
                self.fetch_teams(key.clone(), clip.url.clone());
            }
            // A deleted message shows no transcript; one being sent has none yet.
            let transcript = if local || deleted {
                speech::RowState::default()
            } else {
                self.speech_row(&key)
            };
            out.push(VoiceData {
                peaks: wave
                    .as_ref()
                    .map(|w| w.peaks.clone())
                    .unwrap_or_else(|| placeholder(&key, BARS)),
                duration_ms: wave
                    .as_ref()
                    .map_or(clip.duration_ms, |w| w.duration_ms)
                    .min(i32::MAX as u64) as i32,
                key,
                url: clip.url.clone(),
                unplayed,
                failed,
                stt_state: transcript.state,
                whisper: transcript.whisper,
                stt_warn: transcript.warn,
                stt_progress: transcript.progress,
                stt_error: transcript.error,
                stt_engine: transcript.engine,
                stt_phase: transcript.phase,
                stt_note: transcript.note,
                teams,
                can_transcribe: !local,
            });
        }
        out
    }

    /// Asks Teams for its transcript of `key` in the background, once at a time per message, and
    /// caches the answer next to the recording. The rows are drawn again when it brought text.
    fn fetch_teams(self: &Arc<Self>, key: String, url: String) {
        if is_local(&key)
            || !self
                .voice
                .lock()
                .unwrap()
                .teams_fetching
                .insert(key.clone())
        {
            return;
        }
        let e = self.clone();
        tokio::spawn(async move {
            let answer =
                retry_refused(&REFUSED_WAITS, |_| e.client.voice_teams_transcript(&url)).await;
            let fetched = {
                let mut st = e.voice.lock().unwrap();
                match answer {
                    Ok(cues) => {
                        st.teams_fetching.remove(&key);
                        let p = teams_answer(
                            st.teams.get(&key),
                            cues.unwrap_or_default(),
                            teams_proto::time::now_ms(),
                        );
                        st.teams.insert(key.clone(), p.clone());
                        Some(p)
                    }
                    Err(err) => {
                        // Before the first sign-in answered nothing was sent: the next row build
                        // asks again. Any other failure waits for the next session.
                        if matches!(err, teams_proto::Error::NotReady) {
                            st.teams_fetching.remove(&key);
                        } else {
                            tracing::info!(%err, "Teams' transcript of a voice message not fetched");
                        }
                        None
                    }
                }
            };
            if let Some(p) = fetched {
                write_teams(&key, &p);
                if !p.cues.is_empty() {
                    e.mark(|d| d.messages = true);
                }
            }
        });
    }

    /// Tests: the recording of `key` was measured at `duration_ms`.
    #[cfg(test)]
    pub(crate) fn test_voice_duration(&self, key: &str, duration_ms: u64) {
        self.voice.lock().unwrap().waves.insert(
            key.into(),
            Waveform {
                peaks: Vec::new(),
                duration_ms,
            },
        );
    }

    /// Tests: Teams' transcript of `key` is known, as if fetched now.
    #[cfg(test)]
    pub(crate) fn test_teams_preview(&self, key: &str, cues: &[(i64, &str)]) {
        let cues = cues
            .iter()
            .map(|(start_ms, text)| Cue {
                start_ms: *start_ms,
                speaker: String::new(),
                text: (*text).into(),
            })
            .collect();
        let p = teams_answer(None, cues, teams_proto::time::now_ms());
        self.voice.lock().unwrap().teams.insert(key.into(), p);
    }

    fn load_played(&self, st: &mut State) {
        if st.played.is_none() {
            let saved = self
                .store
                .lock()
                .unwrap()
                .get_kv(&format!("{PLAYED_PREFIX}{}", self.me))
                .ok()
                .flatten()
                .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
                .unwrap_or_default();
            st.played = Some(saved);
        }
    }

    /// Notes that I played `key`, so its dot goes away (and stays away after a restart).
    pub(super) fn voice_played(&self, key: &str) {
        let saved = {
            let mut st = self.voice.lock().unwrap();
            self.load_played(&mut st);
            let list = st.played.get_or_insert_with(Vec::new);
            mark_played(list, key).then(|| serde_json::to_string(list).unwrap_or_default())
        };
        if let Some(json) = saved {
            let _ = self
                .store
                .lock()
                .unwrap()
                .set_kv(&format!("{PLAYED_PREFIX}{}", self.me), &json);
            self.mark(|d| d.messages = true);
        }
    }

    /// The length of `key`'s recording, when its waveform was measured (its row drew it).
    pub(super) fn voice_duration_ms(&self, key: &str) -> Option<u64> {
        self.voice
            .lock()
            .unwrap()
            .waves
            .get(key)
            .map(|w| w.duration_ms)
            .filter(|&ms| ms > 0)
    }

    /// The recording of `key`: from the cache, or fetched into it.
    pub(super) async fn voice_bytes(&self, key: &str, url: &str) -> anyhow::Result<Vec<u8>> {
        let path = media_path(key).ok_or_else(|| anyhow::anyhow!("no cache directory"))?;
        if let Ok(b) = std::fs::read(&path) {
            return Ok(b);
        }
        let retries = REFUSED_WAITS.len();
        let data = retry_refused(&REFUSED_WAITS, |n| async move {
            if n == retries {
                // The last retry: the token may be what the service dislikes.
                if let Err(err) = self.client.refresh_all().await {
                    tracing::warn!(%err, "token refresh before the last voice download retry failed");
                }
            }
            let got = self.client.download_media(url, MAX_BYTES).await;
            if let Err(e) = &got
                && is_refused(e)
            {
                tracing::warn!(
                    host = host_of(url),
                    token = "skypetoken_asm cookie",
                    attempt = n + 1,
                    "voice message download refused (403)"
                );
            }
            got
        })
        .await?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, &data)?;
        Ok(data)
    }

    /// The name the Save dialog starts with for the voice message `msg`: "Voice message" and the
    /// day and time it was sent, as an `.m4a` (what Teams records).
    fn voice_file_name(&self, msg: &str) -> String {
        let sent = self
            .store
            .lock()
            .unwrap()
            .message(msg)
            .ok()
            .flatten()
            .and_then(|row| chrono::DateTime::from_timestamp_millis(row.compose_ms))
            .map(|t| t.with_timezone(&chrono::Local).format(" %Y-%m-%d %H.%M"));
        match sent {
            Some(when) => format!("Voice message{when}.m4a"),
            None => "Voice message.m4a".to_string(),
        }
    }

    /// "Save voice message": the format menu (Original, MP3, WAV), the Save dialog, then the file
    /// and the "Saved" notice. The recording is the one the player uses (`voice_bytes`: the cache
    /// when it was fetched for playing, else one download that fills it).
    pub(super) async fn voice_save(
        self: &Arc<Self>,
        msg: &str,
        key: &str,
        url: &str,
    ) -> anyhow::Result<()> {
        let Some(pick) = self.ask_save(&self.voice_file_name(msg)).await else {
            return Ok(());
        };
        let path = self.voice_write(key, url, pick.path, pick.format).await?;
        self.ui.saved_banner(path);
        Ok(())
    }

    /// Writes the recording of `key` to `path` in `format`; the path back.
    pub(crate) async fn voice_write(
        &self,
        key: &str,
        url: &str,
        path: PathBuf,
        format: convert::Format,
    ) -> anyhow::Result<PathBuf> {
        let bytes = self.speech_audio(key, url).await.map_err(|err| {
            tracing::warn!(%err, "voice save: the recording did not load");
            anyhow::anyhow!("Couldn't download the voice message.")
        })?;
        let to = path.clone();
        tokio::task::spawn_blocking(move || save_as::write_as(&to, bytes, format)).await??;
        Ok(path)
    }

    /// Fetches and measures a voice message in the background, once at a time per message.
    fn fetch_voice(self: &Arc<Self>, key: String, url: String) {
        if !self.voice.lock().unwrap().fetching.insert(key.clone()) {
            return;
        }
        let e = self.clone();
        tokio::spawn(async move {
            let wave = match e.voice_bytes(&key, &url).await {
                Ok(bytes) => tokio::task::spawn_blocking(move || {
                    let clip = voice::decode(&bytes)?;
                    anyhow::Ok(Waveform {
                        peaks: voice::peaks(&clip, BARS),
                        duration_ms: clip.duration().as_millis() as u64,
                    })
                })
                .await
                .map_err(anyhow::Error::from)
                .and_then(|r| r),
                Err(err) => Err(err),
            };
            let mut st = e.voice.lock().unwrap();
            st.fetching.remove(&key);
            match wave {
                Ok(w) => {
                    if let Some(p) = wave_path(&key)
                        && let Ok(json) = serde_json::to_vec(&w)
                    {
                        let _ = std::fs::write(p, json);
                    }
                    st.waves.insert(key, w);
                }
                Err(err) => {
                    tracing::warn!(%err, "voice message could not be fetched");
                    st.failed.insert(key);
                }
            }
            drop(st);
            e.mark(|d| d.messages = true);
        });
    }
}

impl Engine {
    pub(super) async fn voice_cmd(self: &Arc<Self>, cmd: VoiceCmd) -> anyhow::Result<()> {
        match cmd {
            VoiceCmd::Toggle(key, url) => self.voice_toggle(key, url).await?,
            VoiceCmd::Seek(key, url, fraction) => self.voice_seek(key, url, fraction).await?,
            VoiceCmd::CycleSpeed => {
                let mut st = self.voice.lock().unwrap();
                st.speed = next_speed(st.speed);
                let speed = st.speed;
                if let Some(p) = st.player.as_mut() {
                    p.set_speed(speed);
                }
            }
            VoiceCmd::RecordStart => self.record_start()?,
            VoiceCmd::DownloadFfmpeg => self.download_ffmpeg(),
            VoiceCmd::RecordPause => {
                let mut st = self.voice.lock().unwrap();
                if let Some(r) = st.recorder.as_ref() {
                    r.pause();
                    st.preview = Some(Arc::new(r.snapshot()));
                    st.rec_state = "paused";
                }
            }
            VoiceCmd::RecordResume => {
                let mut st = self.voice.lock().unwrap();
                stop_preview(&mut st);
                if let Some(r) = st.recorder.as_ref() {
                    r.resume();
                    st.rec_state = "recording";
                    st.preview = None;
                }
            }
            VoiceCmd::RecordDiscard => {
                let mut st = self.voice.lock().unwrap();
                stop_preview(&mut st);
                if let Some(r) = st.recorder.take() {
                    r.cancel();
                }
                st.recording_for = None;
                st.preview = None;
                st.rec_state = "idle";
                drop(st);
                self.call_mic_release();
            }
            VoiceCmd::RecordSend => self.record_send().await?,
            VoiceCmd::PreviewToggle => {
                let mut st = self.voice.lock().unwrap();
                let Some(clip) = st.preview.clone() else {
                    return Ok(());
                };
                let speed = st.speed;
                let player = st.player.get_or_insert_with(voice::Player::new);
                let state = player.state();
                if state.key.as_deref() == Some(PREVIEW_KEY) {
                    if state.playing {
                        player.pause();
                    } else {
                        player.resume()?;
                    }
                } else {
                    player.set_output_device(chosen_devices().speaker.as_deref());
                    player.play(PREVIEW_KEY, clip, Duration::ZERO, speed)?;
                }
            }
            VoiceCmd::PreviewSeek(fraction) => {
                let mut st = self.voice.lock().unwrap();
                let Some(clip) = st.preview.clone() else {
                    return Ok(());
                };
                let at = clip.duration().mul_f32(fraction.clamp(0.0, 1.0));
                let speed = st.speed;
                let player = st.player.get_or_insert_with(voice::Player::new);
                if player.state().key.as_deref() == Some(PREVIEW_KEY) {
                    player.seek(at);
                } else {
                    player.set_output_device(chosen_devices().speaker.as_deref());
                    player.play(PREVIEW_KEY, clip, at, speed)?;
                }
            }
        }
        self.voice_tick();
        Ok(())
    }

    /// Plays, pauses or resumes a message.
    async fn voice_toggle(self: &Arc<Self>, key: String, url: String) -> anyhow::Result<()> {
        {
            let mut st = self.voice.lock().unwrap();
            if let Some(player) = st.player.as_mut() {
                let state = player.state();
                if state.key.as_deref() == Some(key.as_str()) {
                    if state.playing {
                        player.pause();
                    } else {
                        player.resume()?;
                    }
                    return Ok(());
                }
            }
        }
        self.voice_play(key, url, 0.0).await
    }

    /// Moves within the message playing, or starts another one at `fraction`.
    async fn voice_seek(
        self: &Arc<Self>,
        key: String,
        url: String,
        fraction: f32,
    ) -> anyhow::Result<()> {
        {
            let mut st = self.voice.lock().unwrap();
            if let Some(player) = st.player.as_mut() {
                let state = player.state();
                if state.key.as_deref() == Some(key.as_str()) {
                    player.seek(state.duration.mul_f32(fraction.clamp(0.0, 1.0)));
                    return Ok(());
                }
            }
        }
        self.voice_play(key, url, fraction).await
    }

    /// Fetches and decodes a message if needed, then plays it from `fraction` of its length.
    async fn voice_play(
        self: &Arc<Self>,
        key: String,
        url: String,
        fraction: f32,
    ) -> anyhow::Result<()> {
        let cached = {
            let mut st = self.voice.lock().unwrap();
            if st.recorder.is_some() {
                // The microphone is open: no playing over a recording.
                return Ok(());
            }
            st.loading = key.clone();
            st.clip
                .as_ref()
                .filter(|(k, _)| *k == key)
                .map(|(_, c)| c.clone())
        };
        self.voice_tick();
        let clip = match cached {
            Some(c) => Ok(c),
            None => match self.voice_bytes(&key, &url).await {
                Ok(bytes) => tokio::task::spawn_blocking(move || voice::decode(&bytes))
                    .await
                    .map_err(anyhow::Error::from)
                    .and_then(|r| r.map_err(anyhow::Error::from))
                    .map(Arc::new),
                Err(e) => Err(e),
            },
        };
        let mut st = self.voice.lock().unwrap();
        st.loading.clear();
        let clip = match clip {
            Ok(c) => c,
            Err(err) => {
                st.failed.insert(key);
                drop(st);
                self.mark(|d| d.messages = true);
                return Err(err.context("Couldn't play the voice message"));
            }
        };
        st.clip = Some((key.clone(), clip.clone()));
        let speed = st.speed;
        let at = clip.duration().mul_f32(fraction.clamp(0.0, 1.0));
        let player = st.player.get_or_insert_with(voice::Player::new);
        player.set_output_device(chosen_devices().speaker.as_deref());
        player.play(&key, clip, at, speed)?;
        drop(st);
        self.voice_played(&key);
        Ok(())
    }

    /// A voice message is being recorded (starting, recording, paused or being encoded): an
    /// account switch would discard it.
    pub(super) fn voice_recording(&self) -> bool {
        self.voice.lock().unwrap().rec_state != "idle"
    }

    /// A voice message or a dictation takes the microphone: a call with its microphone on is
    /// muted until [`Self::call_mic_release`], and the user is told.
    pub(super) fn call_mic_hold(&self) {
        #[cfg(feature = "calls")]
        if self.calls.mute_for_recording() {
            self.ui.info(super::dictation::CALL_MUTED.into());
        }
    }

    /// The recording or dictation ended: the call it muted is unmuted (once; nothing when the
    /// user changed the mute meanwhile).
    pub(super) fn call_mic_release(&self) {
        #[cfg(feature = "calls")]
        self.calls.unmute_after_recording();
    }

    fn record_start(self: &Arc<Self>) -> anyhow::Result<()> {
        if self.voice.lock().unwrap().rec_state != "idle" {
            return Ok(());
        }
        // Dictation has the microphone.
        if self.dictating() {
            self.ui.info(super::dictation::MIC_TAKEN.into());
            return Ok(());
        }
        // The chat of the message box the recording was started in.
        let Some(target) = self.compose_target() else {
            return Ok(());
        };
        if !encoder_present() {
            self.ffmpeg_missing(Purpose::Voice);
            return Ok(());
        }
        // The bar shows "Starting microphone…" at once: opening the device can take seconds.
        begin_start(&mut self.voice.lock().unwrap(), target);
        self.voice_tick();
        // During a call the recorder opens the microphone next to the call's: the call is muted
        // until the recording is sent or deleted.
        self.call_mic_hold();
        let prefs = chosen_devices();
        let denoise = voice::denoise_wanted(&prefs);
        let mic = prefs.microphone;
        let e = self.clone();
        tokio::spawn(async move {
            let opened = tokio::task::spawn_blocking(move || {
                voice::Recorder::start(mic.as_deref(), denoise)
            })
            .await;
            e.microphone_opened(
                opened
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.map_err(|e| e.to_string())),
            );
        });
        Ok(())
    }

    /// The microphone opened (or not): the bar switches to recording, or goes away with the
    /// reason. A recording discarded while it was opening is dropped, which stops it.
    fn microphone_opened(self: &Arc<Self>, opened: Result<voice::Recorder, String>) {
        let failed = {
            let mut st = self.voice.lock().unwrap();
            if st.rec_state != "starting" {
                return;
            }
            match opened {
                Ok(recorder) => {
                    if let Some(p) = st.player.as_mut() {
                        p.stop();
                    }
                    st.recorder = Some(recorder);
                    st.rec_state = "recording";
                    st.preview = None;
                    st.problem.clear();
                    None
                }
                Err(e) => {
                    st.rec_state = "idle";
                    st.recording_for = None;
                    Some(e)
                }
            }
        };
        if let Some(e) = failed {
            self.call_mic_release();
            self.ui.banner(format!("Couldn't open the microphone: {e}"));
        }
        self.voice_tick();
    }

    /// Stops the recording, encodes it and queues it in the outbox. Its row plays from the local
    /// file at once; the outbox uploads and sends it (now, or after a reconnect).
    async fn record_send(self: &Arc<Self>) -> anyhow::Result<()> {
        let (recorder, target) = {
            let mut st = self.voice.lock().unwrap();
            stop_preview(&mut st);
            let Some(r) = st.recorder.take() else {
                return Ok(());
            };
            st.rec_state = "sending";
            (r, st.recording_for.take())
        };
        // The recording stops here: the call gets its microphone back before the encoding.
        self.call_mic_release();
        self.voice_tick();
        let done = |e: &Arc<Self>| {
            let mut st = e.voice.lock().unwrap();
            st.rec_state = "idle";
            st.preview = None;
        };
        let clip = match recorder.finish() {
            Ok(c) => c,
            Err(err) => {
                done(self);
                return Err(anyhow::anyhow!("The recording failed: {err}"));
            }
        };
        let Some(target) = target else {
            done(self);
            return Ok(());
        };
        if clip.duration() < SHORTEST {
            done(self);
            self.ui
                .info("Hold on a little longer: the recording was too short to send.".into());
            return Ok(());
        }
        let duration_ms = clip.duration().as_millis() as u64;
        let peaks = voice::peaks(&clip, BARS);
        let encoded = tokio::task::spawn_blocking(move || voice::encode_m4a(&clip)).await;
        done(self);
        let m4a = match encoded {
            Ok(Ok(m4a)) => m4a,
            Ok(Err(voice::Error::EncoderMissing)) => {
                if cfg!(target_os = "linux") {
                    self.ffmpeg_missing(Purpose::Voice);
                    return Ok(());
                }
                anyhow::bail!("Install ffmpeg to send voice messages.")
            }
            Ok(Err(err)) => anyhow::bail!("The recording could not be encoded: {err}"),
            Err(err) => return Err(err.into()),
        };
        self.send_recording(target, &m4a, peaks, duration_ms)
    }

    /// Queues an encoded recording for `target` (the chat of the box it was started in) and
    /// sends it.
    fn send_recording(
        self: &Arc<Self>,
        target: String,
        m4a: &[u8],
        peaks: Vec<f32>,
        duration_ms: u64,
    ) -> anyhow::Result<()> {
        // A reply chosen in this chat (the bar over the composer) goes with the recording: the
        // open chat's box's, so not one recorded in the channel thread panel's box.
        let reply = {
            let mut v = self.view.lock().unwrap();
            let (chat, _) = target.split_once(";messageid=").unwrap_or((&target, ""));
            let open_box = self.current_target_locked(&v).as_deref() == Some(target.as_str());
            if open_box
                && v.reply_to
                    .as_ref()
                    .is_some_and(|r| r.conversation_id == chat)
            {
                v.reply_to.take()
            } else {
                None
            }
        };
        let quote = reply.as_ref().map(|r| {
            (
                self.reply_quote_html(r),
                teams_proto::chatsvc::quoted_messages_property(&r.id, &r.sender_mri, r.compose_ms),
            )
        });
        if let Err(err) = self.queue_voice(target, m4a, peaks, duration_ms, quote) {
            if let Some(r) = reply {
                self.view.lock().unwrap().reply_to = Some(r);
            }
            return Err(err);
        }
        if reply.is_some() {
            self.ui.reply_bar(String::new(), String::new(), false);
        }
        let e = self.clone();
        tokio::spawn(async move { e.flush_outbox(false).await });
        Ok(())
    }

    /// A recording made in the message box in use now (the chat `record_start` binds it to) and
    /// sent, as if it had been recorded and encoded. Needs the runtime (it spawns the send).
    #[cfg(test)]
    pub(crate) fn test_send_recording(self: &Arc<Self>, m4a: &[u8]) -> anyhow::Result<()> {
        let target = self
            .compose_target()
            .ok_or_else(|| anyhow::anyhow!("no chat"))?;
        self.send_recording(target, m4a, vec![0.5; BARS], 3_000)
    }

    /// Puts a recorded message in the outbox. The pending row's card points at a local key whose
    /// recording and waveform are already in the media cache, so it plays without a fetch. A
    /// reply's `quote` (its quote block and `qtdMsgs` property) goes before the card in the
    /// item's html and in `reply_to`, where the outbox finds it when it sends.
    pub(super) fn queue_voice(
        &self,
        target: String,
        m4a: &[u8],
        peaks: Vec<f32>,
        duration_ms: u64,
        quote: Option<(String, String)>,
    ) -> anyhow::Result<()> {
        let (quote_html, qtd_msgs) = quote.unzip();
        let item = self.new_outbox_item(
            target,
            OutboxKind::Voice,
            String::new(),
            None,
            qtd_msgs,
            None,
        );
        let key = format!("local-{}", item.client_message_id);
        let card = serde_json::json!([{
            "contentType": teams_proto::voice::AUDIO_CARD,
            "content": {
                "duration": teams_proto::voice::iso_seconds(duration_ms),
                "media": [{ "url": teams_proto::voice::audio_url(&key) }],
            },
        }]);
        let html = format!(
            "{}{}",
            quote_html.unwrap_or_default(),
            teams_proto::cards::attachments_html(&card).unwrap_or_default()
        );
        if let (Some(media), Some(wave)) = (media_path(&key), wave_path(&key)) {
            if let Some(dir) = media.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&media, m4a)?;
            let wave_json = serde_json::to_vec(&Waveform { peaks, duration_ms })?;
            std::fs::write(wave, wave_json)?;
        }
        let dir = super::cache::current_account_dir()
            .ok_or_else(|| anyhow::anyhow!("no cache directory"))?
            .join("outbox")
            .join(&item.client_message_id);
        let path = dir.join("voice-message.m4a");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(&path, m4a)?;
        let item = store::OutboxItem {
            html,
            payload_path: Some(path.to_string_lossy().into_owned()),
            ..item
        };
        self.enqueue(item)
    }

    /// Draws the player and the recorder every [`TICK`] while either runs, then once more.
    fn voice_tick(self: &Arc<Self>) {
        if std::mem::replace(&mut self.voice.lock().unwrap().ticking, true) {
            return;
        }
        let e = self.clone();
        tokio::spawn(async move {
            loop {
                e.mic_lost_check();
                let (player, recorder, busy) = e.voice_views();
                e.ui.voice_player(player);
                e.ui.voice_recorder(recorder);
                if !busy {
                    e.voice.lock().unwrap().ticking = false;
                    return;
                }
                tokio::time::sleep(TICK).await;
            }
        });
    }

    /// A microphone that stopped delivering audio (unplugged) during a recording: the recording
    /// pauses with what it has, which the bar shows as a paused clip to send or delete, and the
    /// user is told once in plain words.
    fn mic_lost_check(self: &Arc<Self>) {
        let lost = {
            let mut st = self.voice.lock().unwrap();
            let kept = (st.rec_state == "recording")
                .then(|| st.recorder.as_ref().filter(|r| r.failed()))
                .flatten()
                .map(|r| {
                    r.pause();
                    Arc::new(r.snapshot())
                });
            kept.map(|clip| {
                st.preview = Some(clip);
                st.rec_state = "paused";
            })
            .is_some()
        };
        if lost {
            tracing::warn!(
                "voice: the microphone stopped during a recording; what was recorded is kept"
            );
            self.ui.banner(voice::MIC_STOPPED.into());
        }
    }

    /// What to draw now, and whether anything still moves.
    fn voice_views(&self) -> (PlayerView, RecorderView, bool) {
        let st = self.voice.lock().unwrap();
        let state = st.player.as_ref().map(voice::Player::state);
        let ms = |d: Duration| d.as_millis().min(i32::MAX as u128) as i32;
        let previewing = state
            .as_ref()
            .is_some_and(|s| s.key.as_deref() == Some(PREVIEW_KEY));
        let player = match (&state, previewing) {
            (Some(s), false) => PlayerView {
                key: s.key.clone().unwrap_or_default(),
                playing: s.playing,
                position_ms: ms(s.position),
                loading_key: st.loading.clone(),
                speed: st.speed,
            },
            _ => PlayerView {
                loading_key: st.loading.clone(),
                speed: st.speed,
                ..PlayerView::default()
            },
        };
        let recorder = match st.recorder.as_ref() {
            Some(r) => RecorderView {
                state: st.rec_state,
                elapsed_ms: ms(r.elapsed()),
                levels: match &st.preview {
                    Some(clip) => voice::peaks(clip, LIVE_BARS),
                    None => r.levels(LIVE_BARS),
                },
                preview_playing: previewing && state.as_ref().is_some_and(|s| s.playing),
                preview_ms: if previewing {
                    state.as_ref().map_or(0, |s| ms(s.position))
                } else {
                    0
                },
                problem: st.problem.clone(),
            },
            None => RecorderView {
                state: st.rec_state,
                problem: st.problem.clone(),
                ..RecorderView::default()
            },
        };
        let busy = st.recorder.is_some()
            || !st.loading.is_empty()
            || matches!(st.rec_state, "starting" | "sending")
            || state.as_ref().is_some_and(|s| s.playing);
        (player, recorder, busy)
    }
}

/// Stops listening back to the recording, if that is what plays.
fn stop_preview(st: &mut State) {
    if let Some(p) = st.player.as_mut()
        && p.state().key.as_deref() == Some(PREVIEW_KEY)
    {
        p.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview(checked_ms: i64, rechecked: bool, cues: &[(i64, &str)]) -> TeamsPreview {
        TeamsPreview {
            v: TEAMS_CACHE_VERSION,
            checked_ms,
            rechecked,
            cues: cues
                .iter()
                .map(|(start_ms, text)| TeamsCue {
                    start_ms: *start_ms,
                    text: (*text).into(),
                })
                .collect(),
        }
    }

    fn refused() -> teams_proto::Error {
        teams_proto::Error::status("download", 403, "")
    }

    #[tokio::test]
    async fn a_refused_download_is_asked_again_and_the_later_answer_is_taken() {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let waits = [Duration::from_millis(1); 3];
        let got = retry_refused(&waits, |_| async {
            if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 2 {
                Err(refused())
            } else {
                Ok(7)
            }
        })
        .await;
        assert_eq!(got.unwrap(), 7);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn a_download_that_stays_refused_stops_after_the_waits() {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let waits = [Duration::from_millis(1); 3];
        let got: Result<u8, _> = retry_refused(&waits, |_| async {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(refused())
        })
        .await;
        assert!(is_refused(&got.unwrap_err()));
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            4,
            "once, then each wait"
        );
    }

    #[tokio::test]
    async fn other_failures_are_not_asked_again() {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let waits = [Duration::from_millis(1); 3];
        let got: Result<u8, _> = retry_refused(&waits, |_| async {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(teams_proto::Error::status("download", 404, ""))
        })
        .await;
        assert!(got.is_err());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn the_log_names_the_host_and_nothing_after_it() {
        assert_eq!(
            host_of("https://us-api.asm.skype.com/v1/objects/0-x/views/audio?a=b"),
            "us-api.asm.skype.com"
        );
        assert_eq!(host_of("nonsense"), "");
    }

    #[test]
    fn teams_is_asked_once_and_a_no_once_more_an_hour_later() {
        let now = 10 * TEAMS_RECHECK_MS;
        assert!(teams_due(None, now), "never asked");
        let text = preview(now - 2 * TEAMS_RECHECK_MS, false, &[(0, "Hello.")]);
        assert!(!teams_due(Some(&text), now), "a transcript is kept");
        let fresh_no = preview(now - TEAMS_RECHECK_MS + 1, false, &[]);
        assert!(!teams_due(Some(&fresh_no), now), "a no is not an hour old");
        let old_no = preview(now - TEAMS_RECHECK_MS, false, &[]);
        assert!(teams_due(Some(&old_no), now), "a no an hour old");
        let second_no = preview(now - 5 * TEAMS_RECHECK_MS, true, &[]);
        assert!(!teams_due(Some(&second_no), now), "asked twice already");
    }

    #[test]
    fn a_second_answer_is_marked_rechecked() {
        let cue = |start_ms, text: &str| Cue {
            start_ms,
            speaker: String::new(),
            text: text.into(),
        };
        let first = teams_answer(None, vec![], 1_000);
        assert_eq!(first, preview(1_000, false, &[]));
        let second = teams_answer(Some(&first), vec![cue(1_500, "Hello.")], 9_000);
        assert_eq!(second, preview(9_000, true, &[(1_500, "Hello.")]));
    }

    #[test]
    fn the_cache_file_has_the_designed_shape() {
        let p = preview(1_795_000_000_000, false, &[(0, "The build is green.")]);
        let json: serde_json::Value = serde_json::to_value(&p).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "v": 1,
                "checked_ms": 1_795_000_000_000_i64,
                "rechecked": false,
                "cues": [{ "start_ms": 0, "text": "The build is green." }],
            })
        );
        let back: TeamsPreview = serde_json::from_value(json).unwrap();
        assert_eq!(back, p);
    }

    #[test]
    fn a_deleted_row_gets_no_teams_text_and_a_kept_one_gets_every_cue() {
        let p = preview(0, false, &[(0, "First."), (2_400, "Second.")]);
        assert!(teams_segments(Some(&p), true).is_empty());
        assert!(teams_segments(None, false).is_empty());
        assert_eq!(
            teams_segments(Some(&p), false),
            [
                SegmentData {
                    text: "First.".into(),
                    low: false,
                    t0_ms: 0
                },
                SegmentData {
                    text: "Second.".into(),
                    low: false,
                    t0_ms: 2_400
                },
            ]
        );
    }

    #[test]
    fn a_message_being_sent_is_local() {
        assert!(is_local("local-1795000000000"));
        assert!(!is_local("0-eus-d1-b83a"));
    }

    #[test]
    fn placeholder_bars_are_calm_and_stable() {
        let a = placeholder("0-x", BARS);
        assert_eq!(a.len(), BARS);
        assert!(a.iter().all(|v| (0.15..=0.45).contains(v)), "{a:?}");
        assert_eq!(a, placeholder("0-x", BARS));
        assert_ne!(a, placeholder("0-y", BARS));
    }

    #[test]
    fn a_recording_starts_in_the_starting_state_with_its_target() {
        let mut st = State {
            problem: "old".into(),
            ..State::default()
        };
        begin_start(&mut st, "chat-1".into());
        assert_eq!(st.rec_state, "starting");
        assert_eq!(st.recording_for.as_deref(), Some("chat-1"));
        assert!(st.problem.is_empty());
        assert!(st.recorder.is_none(), "no microphone yet");
    }

    #[test]
    fn the_speed_button_cycles() {
        assert_eq!(next_speed(1.0), 1.5);
        assert_eq!(next_speed(1.5), 2.0);
        assert_eq!(next_speed(2.0), 1.0);
        assert_eq!(next_speed(0.7), 1.0);
    }

    #[test]
    fn the_played_list_keeps_the_most_recent() {
        let mut list = Vec::new();
        assert!(mark_played(&mut list, "a"));
        assert!(!mark_played(&mut list, "a"));
        for i in 0..PLAYED_MAX {
            mark_played(&mut list, &i.to_string());
        }
        assert_eq!(list.len(), PLAYED_MAX);
        assert_eq!(list.first().map(String::as_str), Some("0"));
        assert_eq!(
            list.last().map(String::as_str),
            Some(&*(PLAYED_MAX - 1).to_string())
        );
    }
}
