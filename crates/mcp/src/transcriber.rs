//! `transcribe_voice`'s job inside the server process: the engine the user chose in IronTeams
//! Settings, picked by the rule the app's Transcribe button follows (`transcribe::select`), run
//! through the dispatch the app shares (`transcribe::Engine::transcribe`), then stored in the
//! account's transcripts file so the desktop app shows the text too.
//!
//! - **One job at a time** per process: a second call waits for the first, then finds its
//!   transcript stored if it was the same message.
//! - **Nothing is downloaded to set an engine up.** An engine that is not ready is
//!   [`Transcription::NotReady`] before the recording is even fetched.
//! - **The ElevenLabs key** is read from the keyring (`session::stt_key`) only when ElevenLabs is
//!   the saved choice, kept in memory for the one job, and never logged, put in an error or
//!   returned. With ElevenLabs the recording goes to ElevenLabs, as it does from the app.
//! - **Caps:** a recording longer than [`MAX_TRANSCRIBE_MS`] is not transcribed, and a job that
//!   runs past [`TIMEOUT`] is stopped (the Whisper helper is killed, the ElevenLabs request
//!   dropped). Every failure is a fixed text (`transcribe::JobError::text`).
//! - **The transcripts file** is opened read-write per job (`stt::db::TranscriptDb::open_rw`:
//!   WAL, a 5 s busy timeout, so a write waits for the app's and never corrupts it; a file from a
//!   newer IronTeams is not written). The transcript is still returned when it cannot be stored.
//!
//! No Teams client here: the gateway's backend hands in the download.

use crate::gateway::{BResult, Transcription};
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use stt::db::{Stored, TranscriptDb};
use transcribe::elevenlabs::Cloud;
use transcribe::{Engine, Input, Setup};

/// The longest recording `transcribe_voice` transcribes: 40 minutes, the speech that fits the
/// transcript cap a tool returns (`server::text::MAX_TRANSCRIPT`, 20 000 characters).
pub const MAX_TRANSCRIBE_MS: u64 = 40 * 60 * 1000;
/// How long one job may run, the download included, before it is stopped.
pub const TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// What a job that passed [`TIMEOUT`] answers.
pub const TIMED_OUT: &str = "Transcription took too long and was stopped.";

/// Reads the ElevenLabs key.
type ReadKey = Arc<dyn Fn() -> Option<String> + Send + Sync>;

pub struct Transcriber {
    config_dir: PathBuf,
    data_dir: PathBuf,
    /// The account's transcripts file; `None` stores nothing.
    transcripts: Option<PathBuf>,
    read_key: ReadKey,
    /// The ElevenLabs client, made on first use (its cool-off lasts for the process).
    cloud: OnceLock<Arc<Cloud>>,
    one: tokio::sync::Mutex<()>,
    timeout: Duration,
}

impl Transcriber {
    /// The server's: the app's folders, the system keyring.
    pub fn new(
        config_dir: PathBuf,
        data_dir: PathBuf,
        transcripts: Option<PathBuf>,
    ) -> Transcriber {
        Transcriber {
            config_dir,
            data_dir,
            transcripts,
            read_key: Arc::new(|| session::stt_key(&session::SystemKeyring)),
            cloud: OnceLock::new(),
            one: tokio::sync::Mutex::new(()),
            timeout: TIMEOUT,
        }
    }

    /// Tests: the key from `read_key` and the requests to `cloud`.
    #[cfg(test)]
    pub fn for_tests(
        config_dir: PathBuf,
        data_dir: PathBuf,
        transcripts: Option<PathBuf>,
        read_key: ReadKey,
        cloud: Cloud,
    ) -> Transcriber {
        let t = Transcriber {
            read_key,
            ..Transcriber::new(config_dir, data_dir, transcripts)
        };
        let _ = t.cloud.set(Arc::new(cloud));
        t
    }

    fn cloud(&self) -> Arc<Cloud> {
        self.cloud
            .get_or_init(|| {
                // Demo mode sends nothing, as in the app.
                Arc::new(Cloud::new(std::env::var_os("IRONTEAMS_DEMO").is_some()))
            })
            .clone()
    }

    /// The transcript of `object_id`: the stored one when a job that ran meanwhile made it, else
    /// the engine of Settings on the recording `download` fetches. `Err` only when the download
    /// failed.
    pub async fn run<F, Fut>(&self, object_id: &str, download: F) -> BResult<Transcription>
    where
        F: FnOnce() -> Fut + Send,
        Fut: Future<Output = BResult<Vec<u8>>> + Send,
    {
        let _one = self.one.lock().await;
        if let Some(t) = self.stored(object_id).await {
            tracing::info!("mcp: transcribe: a transcript was stored meanwhile");
            return Ok(Transcription::Done(t));
        }
        let engine = match self.engine().await {
            Ok(engine) => engine,
            Err(n) => {
                tracing::info!(not_ready = ?n, "mcp: transcribe: the engine is not set up");
                return Ok(Transcription::NotReady(n));
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let job = async {
            let bytes = download().await?;
            let input = Input {
                object_id,
                bytes: &bytes,
                audio_ms: None,
                max_ms: Some(MAX_TRANSCRIBE_MS),
            };
            Ok::<_, crate::gateway::ServiceError>(
                engine
                    .transcribe(input, cancel.clone(), transcribe::quiet())
                    .await,
            )
        };
        let started = std::time::Instant::now();
        let ended = match tokio::time::timeout(self.timeout, job).await {
            Ok(ended) => ended?,
            Err(_) => {
                // Kills the helper; dropping the future dropped the request.
                cancel.store(true, Ordering::SeqCst);
                tracing::warn!(
                    engine = engine.stored_name(),
                    "mcp: transcribe: the job passed its time limit and was stopped"
                );
                return Ok(Transcription::Failed(TIMED_OUT));
            }
        };
        let elapsed_ms = started.elapsed().as_millis() as u64;
        match ended {
            Ok(t) => {
                tracing::info!(
                    engine = engine.stored_name(),
                    audio_ms = t.audio_ms,
                    segments = t.segments.len(),
                    elapsed_ms,
                    "mcp: transcribe: done"
                );
                self.store(&t).await;
                Ok(Transcription::Done(t))
            }
            Err(err) => {
                // The error is a fixed class; it holds no text.
                tracing::info!(
                    engine = engine.stored_name(),
                    ?err,
                    elapsed_ms,
                    "mcp: transcribe: no transcript"
                );
                Ok(Transcription::Failed(err.text()))
            }
        }
    }

    /// The engine of Settings (blocking reads: `general.json`, maybe the keyring, the files).
    async fn engine(&self) -> Result<Engine, transcribe::NotReady> {
        let (config, data) = (self.config_dir.clone(), self.data_dir.clone());
        let (read_key, cloud) = (self.read_key.clone(), self.cloud());
        let threads = stt::runner::threads_for(
            std::thread::available_parallelism().map_or(1, |n| n.get()),
            false,
        );
        tokio::task::spawn_blocking(move || {
            transcribe::select(Setup {
                config_dir: &config,
                data_dir: &data,
                read_key: &*read_key,
                threads,
                cloud,
            })
        })
        .await
        .unwrap_or_else(|err| {
            tracing::warn!(%err, "mcp: transcribe: choosing the engine failed");
            Err(transcribe::NotReady::Whisper)
        })
    }

    /// The stored transcript of `object_id`, if any (read-only).
    async fn stored(&self, object_id: &str) -> Option<Stored> {
        let path = self.transcripts.clone()?;
        let id = object_id.to_string();
        tokio::task::spawn_blocking(move || crate::gateway::read_transcript(&path, &id))
            .await
            .ok()
            .flatten()
    }

    /// Stores `t` in the account's transcripts file. A failure is logged (never the text) and
    /// the transcript is still returned.
    async fn store(&self, t: &Stored) {
        let Some(path) = self.transcripts.clone() else {
            return;
        };
        let t = t.clone();
        let stored =
            tokio::task::spawn_blocking(move || TranscriptDb::open_rw(&path)?.put(&t)).await;
        match stored {
            Ok(Ok(())) => tracing::info!("mcp: transcribe: transcript stored"),
            Ok(Err(err)) => {
                eprintln!("ironteams mcp: could not store a transcript: {err}");
                tracing::warn!(%err, "mcp: transcribe: could not store the transcript");
            }
            Err(err) => tracing::warn!(%err, "mcp: transcribe: the store task failed"),
        }
    }
}

#[cfg(test)]
mod tests;
