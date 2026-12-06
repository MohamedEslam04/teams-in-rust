//! Transcribing one voice message with the speech-to-text engine the user chose in IronTeams
//! Settings. The desktop app's Transcribe queue and the MCP server's `transcribe_voice` tool both
//! run an [`Engine`] through [`Engine::transcribe`], so they share one dispatch path:
//!
//! - [`whisper::Whisper`]: the `ironteams-whisper` helper on this computer (the files the app's
//!   Settings page installed; nothing is downloaded here);
//! - [`elevenlabs::ElevenLabs`]: ElevenLabs' batch API with the user's own key (the audio leaves
//!   the computer).
//!
//! A new engine is one more [`Engine`] variant, its module, and one arm in [`select`]; callers
//! that take the engine from [`select`] (the MCP server) need no change.
//!
//! [`select`] reads the same setting as the app's Transcribe button (`general.json`'s
//! `stt_engine`, see [`in_use`]); the key is read from the keyring only when ElevenLabs is the
//! saved choice, and only through the caller's closure. This crate never depends on `store`
//! (scripts/check-stt-layers.sh), so the MCP server can use it.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use appearance::GeneralPrefs;
use appearance::general::SttEngine;
use stt::db::Stored;
use stt::runner::Segment;

pub mod elevenlabs;
pub mod whisper;

/// The texts a failed job shows (the app's row, the MCP tool's answer).
pub const NO_AUDIO: &str = "Couldn't load the voice message.";
pub const TOO_LONG: &str = "Transcription took too long";
pub const FAILED: &str = "Transcription failed.";
pub const CLIP_TOO_LONG: &str = "The voice message is too long to transcribe.";

/// What an engine is asked to transcribe.
#[derive(Debug, Clone, Copy)]
pub struct Input<'a> {
    /// The AMS object id: the key of the stored transcript.
    pub object_id: &'a str,
    /// The recording as Teams stores it (AAC in MP4).
    pub bytes: &'a [u8],
    /// Its length when the caller knows it (the app's waveform); else it is decoded when needed.
    pub audio_ms: Option<u64>,
    /// A longer recording is not transcribed ([`JobError::ClipTooLong`]).
    pub max_ms: Option<u64>,
}

/// What a running job passes on while it runs.
#[derive(Debug, PartialEq)]
pub enum Seen<'a> {
    /// A Whisper segment, as the helper prints it.
    Segment(&'a Segment),
    /// Whisper's share of the audio done, 0 to 100.
    Progress(u8),
    /// The GPU run failed and the job starts again on the CPU: what was shown goes.
    Retry,
    /// The share of the recording sent to a cloud engine, 0 to 100; at 100 it works on it.
    Upload(u8),
}

/// Where a job reports what it [`Seen`]s. [`quiet`] ignores everything.
pub type Watch = Arc<dyn Fn(Seen<'_>) + Send + Sync>;

/// A [`Watch`] that ignores everything (the MCP server shows no progress).
pub fn quiet() -> Watch {
    Arc::new(|_: Seen<'_>| {})
}

/// Why a job gave no transcript. Every [`JobError::text`] is a fixed sentence: no error text of a
/// process, a server or the network ever reaches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobError {
    /// The recording does not decode.
    NoAudio,
    /// The recording is longer than [`Input::max_ms`].
    ClipTooLong,
    /// The job's deadline passed.
    TooLong,
    /// The helper failed, did not start, or no build is installed.
    Failed,
    /// The cancel flag was set: nothing to show.
    Cancelled,
    /// ElevenLabs gave no transcript, and why.
    Cloud(elevenlabs::Failure),
}

impl JobError {
    pub fn text(self) -> &'static str {
        match self {
            JobError::NoAudio => NO_AUDIO,
            JobError::ClipTooLong => CLIP_TOO_LONG,
            JobError::TooLong => TOO_LONG,
            JobError::Failed => FAILED,
            JobError::Cancelled => elevenlabs::Failure::Cancelled.text(),
            JobError::Cloud(f) => f.text(),
        }
    }
}

/// A speech-to-text engine, ready to run.
pub enum Engine {
    Whisper(whisper::Whisper),
    ElevenLabs(elevenlabs::ElevenLabs),
}

impl Engine {
    /// The `engine` value its transcripts are stored with (`stt::db`).
    pub fn stored_name(&self) -> &'static str {
        match self {
            Engine::Whisper(_) => stt::db::ENGINE_WHISPER,
            Engine::ElevenLabs(_) => stt::db::ENGINE_ELEVENLABS,
        }
    }

    /// Transcribes one voice message. The result is the transcript to store, with this engine's
    /// name; storing it is the caller's.
    pub async fn transcribe(
        &self,
        input: Input<'_>,
        cancel: Arc<AtomicBool>,
        watch: Watch,
    ) -> Result<Stored, JobError> {
        match self {
            Engine::Whisper(w) => w.transcribe(input, cancel, watch).await,
            Engine::ElevenLabs(e) => e.transcribe(input, cancel, watch).await,
        }
    }
}

/// The engine voice messages use: the saved choice, except that ElevenLabs needs a saved key
/// (without one it is Whisper). The app's Settings and Transcribe button and [`select`] all ask
/// here.
pub fn in_use(chosen: SttEngine, has_key: bool) -> SttEngine {
    match chosen {
        SttEngine::ElevenLabs if has_key => SttEngine::ElevenLabs,
        _ => SttEngine::Whisper,
    }
}

/// What must be set up in IronTeams Settings › Speech to text before the chosen engine can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotReady {
    /// Whisper is the engine and its files are not installed.
    Whisper,
    /// ElevenLabs was chosen but no key is saved, and Whisper (the engine then) is not installed.
    ElevenLabsKey,
}

impl NotReady {
    /// What to set up, as a sentence can name it.
    pub fn what(self) -> &'static str {
        match self {
            NotReady::Whisper => "Whisper (Download in Settings › Speech to text)",
            NotReady::ElevenLabsKey => "the ElevenLabs key (Settings › Speech to text)",
        }
    }
}

/// Where [`select`] reads the setting and the files, and what it builds the engine with.
pub struct Setup<'a> {
    /// The app's config folder: `general.json`.
    pub config_dir: &'a Path,
    /// The app's data folder: `tools/` and `models/whisper/`.
    pub data_dir: &'a Path,
    /// Reads the ElevenLabs key (the keyring). Called only when ElevenLabs is the saved choice.
    pub read_key: &'a dyn Fn() -> Option<String>,
    /// Threads for a Whisper job.
    pub threads: usize,
    /// The process's ElevenLabs client (its cool-off is shared).
    pub cloud: Arc<elevenlabs::Cloud>,
}

/// The engine of the user's setting, as the app's Transcribe button would run it, or what must be
/// set up first. Blocking: it reads `general.json`, maybe the keyring, and the installed files.
/// Nothing is downloaded.
pub fn select(s: Setup<'_>) -> Result<Engine, NotReady> {
    let prefs = GeneralPrefs::load_from(&s.config_dir.join(appearance::general::FILE_NAME));
    let chosen = prefs.stt_engine;
    let key = match chosen {
        SttEngine::ElevenLabs => (s.read_key)(),
        SttEngine::Whisper => None,
    };
    let engine = in_use(chosen, key.is_some());
    tracing::info!(
        chosen = chosen.slug(),
        engine = engine.slug(),
        "speech: engine selected"
    );
    match (engine, key) {
        (SttEngine::ElevenLabs, Some(key)) => Ok(Engine::ElevenLabs(elevenlabs::ElevenLabs::new(
            s.cloud,
            key,
            prefs.elevenlabs_host,
        ))),
        _ => {
            let layout = whisper::Layout::new(s.data_dir.to_path_buf());
            if whisper::installed(&layout) {
                Ok(Engine::Whisper(whisper::Whisper {
                    layout,
                    threads: s.threads,
                }))
            } else if chosen == SttEngine::ElevenLabs {
                Err(NotReady::ElevenLabsKey)
            } else {
                Err(NotReady::Whisper)
            }
        }
    }
}

/// The length of a recording in milliseconds, decoded off the async threads.
async fn length_ms(bytes: &[u8]) -> Result<u64, JobError> {
    let owned = bytes.to_vec();
    tokio::task::spawn_blocking(move || {
        voice::decode(&owned)
            .ok()
            .map(|clip| u64::try_from(clip.duration().as_millis()).unwrap_or(u64::MAX))
    })
    .await
    .ok()
    .flatten()
    .ok_or_else(|| {
        tracing::info!("speech: the voice message does not decode");
        JobError::NoAudio
    })
}

#[cfg(test)]
mod tests;
