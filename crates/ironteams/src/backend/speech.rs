//! Speech to text (docs/designs/speech-to-text.md): the commands of Settings > Speech to text and
//! of a voice message's Transcribe button, and the state behind them. The install, the setup
//! check and the speed test are in `speech_install.rs`; this module dispatches, runs the
//! transcription queue and owns the transcripts file.
//!
//! The queue (design section 5): one running job and a first-in, first-out list of waiting ones,
//! in memory only. A job fetches the recording (`voice_bytes`), decodes it (`voice::decode`),
//! resamples it to 16 kHz (`stt::audio::to_16k`) and runs one helper process
//! (`stt::runner::Runner`) on the build and device `choice.json` picks for its length, with
//! `threads_for(logical, in a call)` threads and one deadline for the whole job. A GPU failure
//! runs the job again on the CPU and counts the failure in `choice.json`. Segments and progress
//! stream into the running job's state, and every one redraws the rows. Only `Done` and
//! `NoSpeech` are stored (`stt::db`); a failure stays in memory with its error text.

use super::Engine;
use super::speech_install::{self, Layout};
use crate::data::SegmentData;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};
use stt::db::{DbError, Status, Stored, StoredSegment, TranscriptDb};
use stt::pins::{self, Build};
use stt::runner::{self, Device, Event, JobSpec, Runner, Segment};
use stt::speed::{self, Choice, Pick};

/// An API key on its way to the keyring. `Debug` prints no characters, so a command that is
/// formatted into a log line cannot leak it.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretKey(String);

impl SecretKey {
    pub fn new(key: impl Into<String>) -> SecretKey {
        SecretKey(key.into())
    }

    /// The key, for the one place that stores it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretKey(<hidden>)")
    }
}

/// Commands of Settings > Speech to text and of the voice-message rows.
#[derive(Debug, Clone)]
pub enum SpeechCmd {
    /// The page opened: check the computer, read the installed files and `choice.json`.
    LoadStatus,
    /// Download the helper builds, the VAD model and the model, then run the speed test.
    Download,
    /// Stop a running download or speed test; the partial file stays, so Download resumes.
    CancelDownload,
    /// Delete the helper folders, the models and `choice.json`; transcripts stay.
    Remove,
    RunSpeedTest,
    /// Delete this account's transcripts file.
    DeleteTranscripts,
    /// A row's Transcribe (or Try again): queue the voice message `key` (its AMS `url`).
    Transcribe {
        key: String,
        url: String,
    },
    /// A row's Cancel: drop the waiting job of `key`, or stop the running one.
    CancelJob {
        key: String,
    },
    /// "Save key": the ElevenLabs key goes to the system keyring (`speech_key.rs`). The key is
    /// never logged, echoed or sent back to the page.
    SaveKey(SecretKey),
    /// "Remove key": out of the keyring; the engine goes back to Whisper.
    RemoveKey,
    /// The engine picked on the page. ElevenLabs needs a saved key and the accepted notice;
    /// Whisper also answers the notice's Cancel.
    SetEngine(appearance::general::SttEngine),
    /// The notice's Accept: remembers `speech_key::NOTICE_VERSION` and switches to ElevenLabs.
    AcceptNotice,
}

/// The row's text while a job fails, by why.
const NO_AUDIO: &str = "Couldn't load the voice message.";
const TOO_LONG: &str = "Transcription took too long";
const FAILED: &str = "Transcription failed.";
/// How often a job's loop looks at the cancel flag and the deadline.
const POLL: Duration = Duration::from_millis(100);
/// Samples per second of what the helper reads.
const RATE: u64 = 16_000;
/// The speed a job's deadline assumes, in seconds per second of audio, while no speed test has
/// measured one: well beyond "too slow", so only a hung helper reaches it.
const UNMEASURED_SPEED: f32 = 4.0;
/// GPU jobs failing in a row before the GPU is switched off (`Choice::gpu_off`).
const GPU_FAILURES_OFF: u32 = 3;

/// The running job: the segments received so far and the share of the audio done.
pub(super) struct Running {
    key: String,
    /// Its media URL, to queue it again when dictation takes the Whisper slot.
    url: String,
    segments: Vec<Segment>,
    progress: u8,
    /// Set by Cancel and at quit; the job's loop then kills the helper.
    job_cancel: Arc<AtomicBool>,
}

/// One running job and the waiting ones, first in, first out. In memory only.
#[derive(Default)]
pub(super) struct Queue {
    running: Option<Running>,
    waiting: VecDeque<(String, String)>,
}

impl Queue {
    /// The running job of `key`, unless it was cancelled and is only being stopped.
    fn running(&self, key: &str) -> Option<&Running> {
        self.running
            .as_ref()
            .filter(|r| r.key == key && !r.job_cancel.load(Ordering::SeqCst))
    }

    fn is_waiting(&self, key: &str) -> bool {
        self.waiting.iter().any(|(k, _)| k == key)
    }

    /// A click on Transcribe. Ignored (false) for a message still being sent (`local-…`), and
    /// for one already waiting or running.
    pub(super) fn push(&mut self, key: &str, url: &str) -> bool {
        if key.is_empty()
            || key.starts_with("local-")
            || self.running(key).is_some()
            || self.is_waiting(key)
        {
            return false;
        }
        self.waiting.push_back((key.to_owned(), url.to_owned()));
        true
    }

    /// When nothing runs, the first waiting job becomes the running one: its key, URL and cancel
    /// flag.
    pub(super) fn start_next(&mut self) -> Option<(String, String, Arc<AtomicBool>)> {
        if self.running.is_some() {
            return None;
        }
        let (key, url) = self.waiting.pop_front()?;
        let cancel = Arc::new(AtomicBool::new(false));
        self.running = Some(Running {
            key: key.clone(),
            url: url.clone(),
            segments: Vec::new(),
            progress: 0,
            job_cancel: cancel.clone(),
        });
        Some((key, url, cancel))
    }

    /// Cancel: a waiting `key` leaves the list; the running one is told to stop (its helper is
    /// killed). Whether there was a job of `key`.
    pub(super) fn cancel(&mut self, key: &str) -> bool {
        if let Some(i) = self.waiting.iter().position(|(k, _)| k == key) {
            self.waiting.remove(i);
            return true;
        }
        match self.running(key) {
            Some(r) => {
                r.job_cancel.store(true, Ordering::SeqCst);
                true
            }
            None => false,
        }
    }

    /// Dictation takes the Whisper slot: the running job is stopped (its helper is killed) and
    /// goes back to the front of the waiting list, so it runs first once dictation ends. A stop is
    /// not a failure: nothing is stored and no GPU failure is counted. Whether one was running.
    pub(super) fn preempt(&mut self) -> bool {
        let Some(r) = self.running.as_ref() else {
            return false;
        };
        // Already being stopped by its Cancel: it is not put back.
        if r.job_cancel.swap(true, Ordering::SeqCst) {
            return false;
        }
        if !self.is_waiting(&r.key) {
            self.waiting.push_front((r.key.clone(), r.url.clone()));
        }
        true
    }

    /// The running job of `key` ended.
    pub(super) fn finish(&mut self, key: &str) {
        if self.running.as_ref().is_some_and(|r| r.key == key) {
            self.running = None;
        }
    }

    /// Quitting: nothing more starts and the running job is stopped.
    fn stop_all(&mut self) {
        self.waiting.clear();
        if let Some(r) = &self.running {
            r.job_cancel.store(true, Ordering::SeqCst);
        }
    }
}

/// What a voice row shows of its transcription (`VoiceData`'s `stt_*` fields and `whisper`).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct RowState {
    /// `none`, `queued`, `running`, `done`, `no-speech` or `failed`.
    pub state: &'static str,
    pub whisper: Vec<SegmentData>,
    pub warn: bool,
    /// 0 to 100 while running.
    pub progress: i32,
    pub error: String,
}

impl Default for RowState {
    fn default() -> RowState {
        RowState {
            state: "none",
            whisper: Vec::new(),
            warn: false,
            progress: 0,
            error: String::new(),
        }
    }
}

fn segment_data(text: &str, low: bool, t0_ms: i64) -> SegmentData {
    SegmentData {
        text: text.to_owned(),
        low,
        t0_ms: t0_ms.clamp(0, i64::from(i32::MAX)) as i32,
    }
}

/// The row of a stored transcript: its text with the marks and the warning, or no speech. The
/// marks and the warning are Whisper's confidence rules, so they apply only when the transcript's
/// engine is Whisper (`whisper_rules`); another engine's text shows neither.
fn stored_row(t: &Stored) -> RowState {
    let rules = stt::db::whisper_rules(&t.engine);
    match t.status {
        Status::Done => RowState {
            state: "done",
            whisper: t
                .segments
                .iter()
                .map(|s| segment_data(&s.text, rules && s.low, s.t0_ms))
                .collect(),
            warn: rules && stt::warn(t.mean_p),
            ..RowState::default()
        },
        Status::NoSpeech => RowState {
            state: "no-speech",
            ..RowState::default()
        },
    }
}

/// The engine's speech-to-text state (`Engine.speech`).
#[derive(Default)]
pub(super) struct State {
    pub install: speech_install::Install,
    /// The account's transcripts file, opened on first use; dropped by "Delete transcripts".
    db: Option<TranscriptDb>,
    /// The file was written by a newer IronTeams: it is treated as absent and never written.
    db_newer: bool,
    /// The files of accounts no longer in the config were deleted this session.
    swept: bool,
    /// Transcripts read or made this session, by key; `None` is "none stored". A job's text is
    /// kept here even when the file cannot take it, so the row still shows it.
    stored: HashMap<String, Option<Stored>>,
    queue: Queue,
    /// Keys whose last job failed, with the row's error text. Memory only.
    failed: HashMap<String, String>,
    /// Dictation holds the Whisper slot: no transcript job starts (`backend/dictation.rs`).
    dictating: bool,
    /// The ElevenLabs key and the engine choice (`speech_key.rs`).
    pub(super) keys: super::speech_key::Keys,
    // shared with the Transcribe wiring (feat/elevenlabs-wire): the one ElevenLabs client of the
    // engine, built on first use (`Engine::cloud`). Dictation (backend/dictation/cloud.rs) uses it.
    cloud: std::sync::OnceLock<Arc<super::cloud_stt::Cloud>>,
}

impl State {
    /// What the row of `key` shows: the running job, a waiting one, a failure, else the stored
    /// transcript.
    pub(super) fn row(&self, key: &str, stored: Option<&Stored>) -> RowState {
        if let Some(r) = self.queue.running(key) {
            return RowState {
                state: "running",
                whisper: r
                    .segments
                    .iter()
                    .map(|s| segment_data(&s.text, stt::rules::low(s), s.t0_ms))
                    .collect(),
                progress: i32::from(r.progress),
                ..RowState::default()
            };
        }
        if self.queue.is_waiting(key) {
            return RowState {
                state: "queued",
                ..RowState::default()
            };
        }
        if let Some(error) = self.failed.get(key) {
            return RowState {
                state: "failed",
                error: error.clone(),
                ..RowState::default()
            };
        }
        stored.map_or_else(RowState::default, stored_row)
    }

    /// The transcripts file at `path`, opened read-write when needed. A missing file is opened
    /// (and so created) only when `create`.
    fn open(&mut self, path: &Path, create: bool) -> Option<&TranscriptDb> {
        if self.db.is_none() && !self.db_newer && (create || path.exists()) {
            match TranscriptDb::open_rw(path) {
                Ok(db) => self.db = Some(db),
                Err(DbError::Newer(version)) => {
                    tracing::warn!(
                        version,
                        "speech: the transcripts file is from a newer IronTeams; nothing is stored"
                    );
                    self.db_newer = true;
                }
                Err(err) => tracing::warn!(%err, "speech: could not open the transcripts file"),
            }
        }
        self.db.as_ref()
    }

    /// Closes the file and forgets what was read, before "Delete transcripts" deletes it.
    fn close_db(&mut self) {
        self.db = None;
        self.db_newer = false;
        self.stored.clear();
    }
}

/// What a job loop reads: the helper's events (`stt::runner::Job`), or a test's list.
pub(super) trait JobEvents {
    fn next_event(&mut self, wait: Duration) -> Result<Event, RecvTimeoutError>;
    fn kill(&mut self);
}

impl JobEvents for runner::Job {
    fn next_event(&mut self, wait: Duration) -> Result<Event, RecvTimeoutError> {
        self.recv_timeout(wait)
    }

    fn kill(&mut self) {
        self.cancel();
    }
}

/// A finished job's facts.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Done {
    pub segments: Vec<Segment>,
    /// 0 when VAD found no speech.
    pub speech_ms: i64,
    pub mean_p: f32,
}

/// How a job ended.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Outcome {
    Done(Done),
    Cancelled,
    /// The deadline passed; the helper was killed.
    TooLong,
    /// The helper reported an error, did not start, or ended without `done`; why, for the log.
    Failed(String),
}

/// What a job's loop passes on while it runs.
#[derive(Debug, PartialEq)]
pub(super) enum Seen<'a> {
    Segment(&'a Segment),
    Progress(u8),
    /// The GPU run failed and the job starts again on the CPU: what was shown goes.
    Retry,
}

/// Reads `job` until it ends. The `cancel` flag and `limit` kill it. Every segment and progress
/// goes to `seen` as it comes.
pub(super) fn drive(
    job: &mut impl JobEvents,
    limit: Instant,
    cancel: &AtomicBool,
    seen: &mut dyn FnMut(Seen<'_>),
) -> Outcome {
    let mut segments = Vec::new();
    loop {
        if cancel.load(Ordering::SeqCst) {
            job.kill();
            return Outcome::Cancelled;
        }
        if Instant::now() >= limit {
            job.kill();
            return Outcome::TooLong;
        }
        match job.next_event(POLL) {
            Ok(Event::Segment(s)) => {
                seen(Seen::Segment(&s));
                segments.push(s);
            }
            Ok(Event::Progress(p)) => seen(Seen::Progress(p)),
            Ok(Event::Done { speech_ms, mean_p }) => {
                return Outcome::Done(Done {
                    segments,
                    speech_ms,
                    mean_p,
                });
            }
            Ok(Event::Error { code, msg }) => {
                job.kill();
                return Outcome::Failed(format!("{code}: {msg}"));
            }
            Ok(Event::Exited(code)) => {
                return Outcome::Failed(format!("the helper ended early ({code:?})"));
            }
            Ok(Event::Ready { .. }) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Outcome::Failed("the helper's output closed".into());
            }
        }
    }
}

/// Runs `pcm` with each spec in turn while a GPU run fails: the pick, then the CPU. `start`
/// spawns the helper (`Runner::start`; a test's script). One `limit` covers every run. The second
/// value: a GPU run failed.
pub(super) fn run_plan<J: JobEvents>(
    specs: &[JobSpec],
    mut pcm: Vec<f32>,
    limit: Instant,
    cancel: &AtomicBool,
    mut start: impl FnMut(&JobSpec, Vec<f32>) -> Result<J, runner::RunError>,
    seen: &mut dyn FnMut(Seen<'_>),
) -> (Outcome, bool) {
    let mut gpu_failed = false;
    let mut outcome = Outcome::Failed("nothing to run".into());
    for (n, spec) in specs.iter().enumerate() {
        if n > 0 {
            seen(Seen::Retry);
        }
        let last = n + 1 == specs.len();
        let input = if last {
            std::mem::take(&mut pcm)
        } else {
            pcm.clone()
        };
        outcome = match start(spec, input) {
            Ok(mut job) => drive(&mut job, limit, cancel, seen),
            Err(err) => Outcome::Failed(format!("the helper did not start: {err}")),
        };
        match &outcome {
            Outcome::Failed(why) if spec.device != Device::Cpu => {
                tracing::warn!(%why, "speech: the GPU job failed");
                gpu_failed = true;
            }
            _ => break,
        }
    }
    (outcome, gpu_failed)
}

/// Where a job runs first, and where it runs again after a GPU failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Plan {
    pub first: Pick,
    pub retry: Option<Pick>,
}

/// The pick of `choice.json` for a message of `audio_ms` among the installed `builds`: the short
/// or the long pick, the CPU when the GPU is off or the picked build is gone, and the CPU build
/// (or the picked build with `--cpu` where no CPU build exists) without a stored choice. `None`
/// when no build is installed.
pub(super) fn plan(choice: Option<&Choice>, audio_ms: u64, builds: &[Build]) -> Option<Plan> {
    let any = *builds.first()?;
    let cpu = |build: Build| Pick {
        build: if builds.contains(&Build::Cpu) {
            Build::Cpu
        } else {
            build
        },
        device: Device::Cpu,
    };
    let first = match choice {
        Some(c) => {
            let p = if audio_ms <= speed::SHORT_MAX_MS {
                c.short
            } else {
                c.long
            };
            if !builds.contains(&p.build) {
                cpu(any)
            } else if c.gpu_off && p.device != Device::Cpu {
                cpu(p.build)
            } else {
                p
            }
        }
        None => cpu(any),
    };
    let retry = (first.device != Device::Cpu).then(|| cpu(first.build));
    Some(Plan { first, retry })
}

/// Counts a GPU job in the choice: a failure adds one and switches the GPU off at 3 in a row; a
/// success starts the count again. Whether it changed.
pub(super) fn count_gpu(c: &mut Choice, failed: bool) -> bool {
    if failed {
        c.gpu_failures += 1;
        if c.gpu_failures >= GPU_FAILURES_OFF {
            c.gpu_off = true;
        }
        true
    } else if c.gpu_failures != 0 {
        c.gpu_failures = 0;
        true
    } else {
        false
    }
}

/// The transcript to store for a finished job: each segment marked by `stt::rules::low`, and no
/// speech when VAD found none.
pub(super) fn stored(
    key: &str,
    done: Done,
    audio_ms: i64,
    wall_ms: i64,
    created_ms: i64,
) -> Stored {
    Stored {
        object_id: key.to_owned(),
        status: if done.speech_ms > 0 {
            Status::Done
        } else {
            Status::NoSpeech
        },
        model: pins::MODEL.name.to_owned(),
        helper_version: pins::HELPER_VERSION.to_owned(),
        created_ms,
        audio_ms,
        speech_ms: done.speech_ms,
        mean_p: done.mean_p,
        wall_ms,
        engine: stt::db::ENGINE_WHISPER.to_owned(),
        segments: done
            .segments
            .iter()
            .enumerate()
            .map(|(idx, s)| StoredSegment {
                idx: u32::try_from(idx).unwrap_or(u32::MAX),
                t0_ms: s.t0_ms,
                t1_ms: s.t1_ms,
                text: s.text.clone(),
                p: s.p,
                no_speech: s.no_speech,
                low: stt::rules::low(s),
            })
            .collect(),
    }
}

/// A file name without its SQLite `-wal` or `-shm` suffix.
fn db_base(name: &str) -> &str {
    name.strip_suffix("-wal")
        .or_else(|| name.strip_suffix("-shm"))
        .unwrap_or(name)
}

/// A tenant id: a GUID.
fn is_tenant_id(s: &str) -> bool {
    s.len() == 36 && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// `name` (with or without `-wal`/`-shm`) is a transcripts file of the account `label`: its own
/// (`transcripts.sqlite` for `default`, else `transcripts-<label>.sqlite`) or one of a guest
/// tenant (`transcripts-<label>-<tenant id>.sqlite`).
pub(super) fn belongs_to(label: &str, name: &str) -> bool {
    let Some(stem) = db_base(name).strip_suffix(".sqlite") else {
        return false;
    };
    let own = if label == "default" {
        "transcripts".to_owned()
    } else {
        format!("transcripts-{label}")
    };
    stem == own
        || stem
            .strip_prefix(&format!("transcripts-{label}-"))
            .is_some_and(is_tenant_id)
}

/// `name` is a transcripts file of some account.
fn is_transcripts_file(name: &str) -> bool {
    db_base(name)
        .strip_suffix(".sqlite")
        .is_some_and(|stem| stem == "transcripts" || stem.starts_with("transcripts-"))
}

/// The files in `dir` that `delete` picks, deleted; a failure is logged.
fn delete_in(dir: &Path, delete: impl Fn(&str) -> bool) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if delete(&name)
            && let Err(err) = std::fs::remove_file(entry.path())
            && err.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%err, %name, "speech: could not delete a transcripts file");
        }
    }
}

/// Deletes the transcripts files in `data_dir` of accounts whose label is not in `labels`: an
/// account removed while it ran (Windows kept its file open). Nothing when `labels` is empty.
pub(super) fn sweep_orphans(data_dir: &Path, labels: &[String]) {
    if labels.is_empty() {
        return;
    }
    delete_in(data_dir, |name| {
        is_transcripts_file(name) && !labels.iter().any(|l| belongs_to(l, name))
    });
}

/// Account removal: deletes the removed account's transcripts files in `data_dir` (its own and
/// every guest tenant's, each with `-wal` and `-shm`), except `keep`, the file the account active
/// afterwards uses (removing the only account leaves a fresh `default`).
pub(crate) fn remove_account_transcripts(data_dir: &Path, label: &str, keep: Option<&str>) {
    delete_in(data_dir, |name| {
        belongs_to(label, name) && keep.is_none_or(|k| db_base(name) != k)
    });
}

/// Deletes a SQLite file with its `-wal` and `-shm` files; missing ones are fine.
pub(super) fn delete_db_files(path: &Path) -> std::io::Result<()> {
    for suffix in ["", "-wal", "-shm"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        if let Err(e) = std::fs::remove_file(PathBuf::from(name))
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(e);
        }
    }
    Ok(())
}

/// What a job needs from the disk and the recording.
struct Prepared {
    pcm: Vec<f32>,
    choice: Option<Choice>,
    builds: Vec<Build>,
}

/// Decodes and resamples the recording, and reads the installed builds and `choice.json`
/// (blocking).
fn prepare(layout: &Layout, bytes: &[u8]) -> Result<Prepared, String> {
    let clip = voice::decode(bytes).map_err(|err| {
        tracing::info!(%err, "speech: the voice message does not decode");
        NO_AUDIO.to_string()
    })?;
    let pcm = stt::audio::to_16k(&clip.samples, clip.sample_rate);
    let builds = [Build::Cpu, Build::Vulkan, Build::Metal]
        .into_iter()
        .filter(|b| layout.helper(*b).is_file())
        .collect();
    Ok(Prepared {
        pcm,
        choice: speed::load_choice(&layout.models()),
        builds,
    })
}

pub(super) fn spec(layout: &Layout, pick: Pick, threads: usize) -> JobSpec {
    JobSpec {
        helper: layout.helper(pick.build),
        model: layout.model_file(&pins::MODEL),
        vad_model: layout.model_file(&pins::VAD_MODEL),
        device: pick.device,
        threads,
        beam_size: None,
    }
}

impl Engine {
    pub(super) async fn speech_cmd(self: &Arc<Self>, c: SpeechCmd) -> anyhow::Result<()> {
        match c {
            SpeechCmd::LoadStatus => self.speech_load_status().await,
            SpeechCmd::Download => self.speech_download(),
            SpeechCmd::CancelDownload => self.speech_cancel(),
            SpeechCmd::Remove => self.speech_remove().await,
            SpeechCmd::RunSpeedTest => self.speech_start_test(),
            SpeechCmd::DeleteTranscripts => self.speech_delete_transcripts().await,
            SpeechCmd::Transcribe { key, url } => self.speech_transcribe(key, url),
            SpeechCmd::CancelJob { key } => self.speech_cancel_job(&key),
            SpeechCmd::SaveKey(key) => self.stt_save_key(key.expose()).await,
            SpeechCmd::RemoveKey => self.stt_remove_key().await,
            SpeechCmd::SetEngine(engine) => self.stt_set_engine(engine).await,
            SpeechCmd::AcceptNotice => self.stt_accept_notice().await,
        }
        Ok(())
    }

    /// This account's transcripts file (`transcripts[-<label>[-<tenant>]].sqlite`).
    pub(super) fn transcripts_path(&self) -> Option<PathBuf> {
        let paths = self.cache_paths()?;
        Some(paths.transcripts_path_for(&self.cfg.lock().unwrap()))
    }

    /// At start: deletes the transcripts files of removed accounts and reads whether speech to
    /// text is installed, for the rows' button.
    pub(super) fn speech_start(self: &Arc<Self>) {
        let e = self.clone();
        tokio::spawn(async move {
            let s = e.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let mut st = s.speech.lock().unwrap();
                s.speech_sweep_once(&mut st);
            })
            .await;
            e.speech_read_installed().await;
        });
    }

    /// Once a session, before the transcripts file is first opened: the files of accounts no
    /// longer in the config go.
    fn speech_sweep_once(&self, st: &mut State) {
        if st.swept {
            return;
        }
        st.swept = true;
        let Some(paths) = self.cache_paths() else {
            return;
        };
        let Ok(cfg) = paths.load_config() else {
            return;
        };
        let mut labels: Vec<String> = cfg.accounts.iter().map(|a| a.label.clone()).collect();
        labels.push(cfg.account);
        sweep_orphans(&paths.data_dir, &labels);
    }

    /// The open transcripts file of the account (`create` makes it).
    fn speech_open<'a>(&self, st: &'a mut State, create: bool) -> Option<&'a TranscriptDb> {
        self.speech_sweep_once(st);
        let path = self.transcripts_path()?;
        st.open(&path, create)
    }

    /// What the row of `key` shows (`voice_rows`): the queue's state, else the stored
    /// transcript, read once a session.
    pub(super) fn speech_row(&self, key: &str) -> RowState {
        let mut st = self.speech.lock().unwrap();
        if !st.stored.contains_key(key) {
            let found = self
                .speech_open(&mut st, false)
                .and_then(|db| match db.get(key) {
                    Ok(t) => t,
                    Err(err) => {
                        tracing::warn!(%err, "speech: could not read a transcript");
                        None
                    }
                });
            st.stored.insert(key.to_owned(), found);
        }
        let stored = st.stored.get(key).and_then(Option::as_ref);
        st.row(key, stored)
    }

    /// Transcribe: queues `key` when speech to text is installed (the button opened Settings
    /// otherwise) and starts it when nothing runs.
    fn speech_transcribe(self: &Arc<Self>, key: String, url: String) {
        let queued = {
            let mut st = self.speech.lock().unwrap();
            if !st.install.installed() {
                return;
            }
            st.failed.remove(&key);
            st.queue.push(&key, &url)
        };
        if queued {
            self.mark(|d| d.messages = true);
            self.speech_next();
        }
    }

    fn speech_cancel_job(&self, key: &str) {
        if self.speech.lock().unwrap().queue.cancel(key) {
            self.mark(|d| d.messages = true);
        }
    }

    /// Quitting: no job starts and the running helper is killed.
    pub(super) fn speech_quit(&self) {
        self.speech.lock().unwrap().queue.stop_all();
    }

    /// Starts the next waiting job when none runs and dictation does not hold the Whisper slot;
    /// when it ends, the one after.
    fn speech_next(self: &Arc<Self>) {
        let next = {
            let mut st = self.speech.lock().unwrap();
            if st.dictating {
                None
            } else {
                st.queue.start_next()
            }
        };
        let Some((key, url, cancel)) = next else {
            return;
        };
        self.mark(|d| d.messages = true);
        let e = self.clone();
        tokio::spawn(async move {
            let result = e.speech_job(&key, &url, cancel).await;
            let f = e.clone();
            let _ = tokio::task::spawn_blocking(move || f.speech_finish(&key, result)).await;
            e.speech_next();
        });
    }

    /// One job: the stored transcript, `None` when cancelled, or the row's error text.
    async fn speech_job(
        self: &Arc<Self>,
        key: &str,
        url: &str,
        cancel: Arc<AtomicBool>,
    ) -> Result<Option<Stored>, String> {
        let started = Instant::now();
        let layout = self.speech_layout().ok_or_else(|| FAILED.to_string())?;
        let bytes = self.voice_bytes(key, url).await.map_err(|err| {
            tracing::info!(%err, "speech: the voice message did not load");
            NO_AUDIO.to_string()
        })?;
        let prepared = {
            let layout = layout.clone();
            tokio::task::spawn_blocking(move || prepare(&layout, &bytes))
                .await
                .map_err(|_| FAILED.to_string())??
        };
        if cancel.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let audio_ms = prepared.pcm.len() as u64 * 1000 / RATE;
        let Some(plan) = plan(prepared.choice.as_ref(), audio_ms, &prepared.builds) else {
            tracing::warn!("speech: no helper build is installed");
            return Err(FAILED.into());
        };
        let logical = std::thread::available_parallelism().map_or(1, |n| n.get());
        #[cfg(feature = "calls")]
        let in_call = self.calls.in_call();
        #[cfg(not(feature = "calls"))]
        let in_call = false;
        let threads = runner::threads_for(logical, in_call);
        let speed = prepared
            .choice
            .as_ref()
            .map_or(UNMEASURED_SPEED, |c| c.secs_per_30s / 30.0);
        let specs: Vec<JobSpec> = std::iter::once(plan.first)
            .chain(plan.retry)
            .map(|p| spec(&layout, p, threads))
            .collect();
        tracing::info!(audio_ms, threads, in_call, pick = ?plan.first, "speech: transcribing a voice message");
        let (e, k, pcm) = (self.clone(), key.to_owned(), prepared.pcm);
        let (outcome, gpu_failed) = tokio::task::spawn_blocking(move || {
            let limit = Instant::now() + runner::deadline(audio_ms, speed);
            run_plan(&specs, pcm, limit, &cancel, Runner::start, &mut |s| {
                e.speech_seen(&k, s)
            })
        })
        .await
        .map_err(|_| FAILED.to_string())?;
        let decided = gpu_failed || matches!(outcome, Outcome::Done(_));
        if plan.first.device != Device::Cpu
            && decided
            && let Some(mut choice) = prepared.choice
            && count_gpu(&mut choice, gpu_failed)
        {
            let dir = layout.models();
            let saved =
                tokio::task::spawn_blocking(move || speed::save_choice(&dir, &choice)).await;
            if !matches!(saved, Ok(Ok(()))) {
                tracing::warn!("speech: could not count the GPU job in choice.json");
            }
        }
        let wall_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
        match outcome {
            Outcome::Done(done) => {
                tracing::info!(
                    audio_ms,
                    wall_ms,
                    speech_ms = done.speech_ms,
                    "speech: done"
                );
                Ok(Some(stored(
                    key,
                    done,
                    audio_ms as i64,
                    wall_ms,
                    teams_proto::time::now_ms(),
                )))
            }
            Outcome::Cancelled => Ok(None),
            Outcome::TooLong => {
                tracing::warn!(audio_ms, "speech: the job passed its deadline");
                Err(TOO_LONG.into())
            }
            Outcome::Failed(why) => {
                tracing::warn!(%why, "speech: the job failed");
                Err(FAILED.into())
            }
        }
    }

    /// A segment or progress of the running job of `key`: kept, and the rows redrawn.
    fn speech_seen(&self, key: &str, s: Seen<'_>) {
        {
            let mut st = self.speech.lock().unwrap();
            let Some(r) = st.queue.running.as_mut().filter(|r| r.key == key) else {
                return;
            };
            match s {
                Seen::Segment(seg) => r.segments.push(seg.clone()),
                Seen::Progress(p) => r.progress = p.min(100),
                Seen::Retry => {
                    r.segments.clear();
                    r.progress = 0;
                }
            }
        }
        self.mark(|d| d.messages = true);
    }

    /// A job of `key` ended (blocking): a transcript is stored and kept for the rows, an error is
    /// kept in memory; then the queue moves on.
    fn speech_finish(&self, key: &str, result: Result<Option<Stored>, String>) {
        {
            let mut st = self.speech.lock().unwrap();
            match result {
                Ok(Some(t)) => {
                    if let Some(db) = self.speech_open(&mut st, true)
                        && let Err(err) = db.put(&t)
                    {
                        tracing::warn!(%err, "speech: could not store a transcript");
                    }
                    st.stored.insert(key.to_owned(), Some(t));
                }
                Ok(None) => {}
                Err(why) => {
                    st.failed.insert(key.to_owned(), why);
                }
            }
            st.queue.finish(key);
        }
        self.mark(|d| d.messages = true);
    }

    /// Dictation takes the Whisper slot, so one model runs at a time: no transcript job starts
    /// until it ends, and the running one stops and waits at the front of the queue.
    pub(super) fn speech_hold_for_dictation(&self) {
        let preempted = {
            let mut st = self.speech.lock().unwrap();
            st.dictating = true;
            st.queue.preempt()
        };
        if preempted {
            tracing::info!("speech: a transcript job waits for dictation");
            self.mark(|d| d.messages = true);
        }
    }

    /// Dictation ended: the queue goes on.
    pub(super) fn speech_release_from_dictation(self: &Arc<Self>) {
        self.speech.lock().unwrap().dictating = false;
        self.speech_next();
    }

    /// A transcript job's helper still runs (a stopped one until it has ended).
    pub(super) fn speech_job_running(&self) -> bool {
        self.speech.lock().unwrap().queue.running.is_some()
    }

    // shared with the Transcribe wiring (feat/elevenlabs-wire): the engine's ElevenLabs client.
    pub(super) fn cloud(&self) -> Arc<super::cloud_stt::Cloud> {
        self.speech
            .lock()
            .unwrap()
            .cloud
            .get_or_init(|| Arc::new(super::cloud_stt::Cloud::new()))
            .clone()
    }

    /// Every file of speech to text is in place.
    pub(super) fn speech_installed(&self) -> bool {
        self.speech.lock().unwrap().install.installed()
    }

    /// How many transcripts are stored; 0 when the file is missing or unreadable.
    pub(super) async fn count_transcripts(&self) -> u64 {
        let Some(path) = self.transcripts_path() else {
            return 0;
        };
        tokio::task::spawn_blocking(move || {
            stt::db::TranscriptDb::open_ro(&path).and_then(|db| match db {
                Some(db) => db.count_by_status().map(|(done, none)| done + none),
                None => Ok(0),
            })
        })
        .await
        .unwrap_or(Ok(0))
        .unwrap_or_else(|err| {
            tracing::warn!(%err, "speech: could not count the transcripts");
            0
        })
    }

    /// "Delete transcripts": the file and its `-wal` and `-shm`, after closing it; the next
    /// transcript creates it again.
    async fn speech_delete_transcripts(self: &Arc<Self>) {
        let Some(path) = self.transcripts_path() else {
            return;
        };
        self.speech.lock().unwrap().close_db();
        let done = tokio::task::spawn_blocking(move || delete_db_files(&path))
            .await
            .unwrap_or_else(|e| Err(std::io::Error::other(e)));
        match done {
            Ok(()) => self.ui.settings_notice("Deleted the transcripts.".into()),
            Err(err) => {
                tracing::warn!(%err, "speech: could not delete the transcripts");
                self.ui
                    .settings_notice(format!("Could not delete the transcripts: {err}"));
            }
        }
        self.mark(|d| d.messages = true);
        self.speech_load_status().await;
    }
}

/// Tests: the transcription state of a row, set as the queue and the file would.
#[cfg(test)]
impl Engine {
    /// `key` waits in the queue.
    pub(crate) fn test_speech_queued(&self, key: &str, url: &str) {
        let mut st = self.speech.lock().unwrap();
        st.queue.waiting.push_back((key.into(), url.into()));
    }

    /// `key` runs, `progress` percent done, with these `(t0_ms, t1_ms, text)` segments so far.
    pub(crate) fn test_speech_running(
        &self,
        key: &str,
        progress: u8,
        segments: &[(i64, i64, &str)],
    ) {
        let mut st = self.speech.lock().unwrap();
        st.queue.running = Some(Running {
            key: key.into(),
            url: String::new(),
            segments: segments
                .iter()
                .enumerate()
                .map(|(i, (t0_ms, t1_ms, text))| Segment {
                    i: i as u32,
                    t0_ms: *t0_ms,
                    t1_ms: *t1_ms,
                    text: (*text).into(),
                    p: 0.9,
                    no_speech: 0.0,
                })
                .collect(),
            progress,
            job_cancel: Arc::new(AtomicBool::new(false)),
        });
    }

    /// `key` has a stored transcript: `(t0_ms, text, low)` segments, no speech when empty.
    pub(crate) fn test_speech_stored(
        &self,
        key: &str,
        mean_p: f32,
        segments: &[(i64, &str, bool)],
    ) {
        let t = Stored {
            object_id: key.into(),
            status: if segments.is_empty() {
                Status::NoSpeech
            } else {
                Status::Done
            },
            model: pins::MODEL.name.into(),
            helper_version: pins::HELPER_VERSION.into(),
            created_ms: 0,
            audio_ms: 13_000,
            speech_ms: if segments.is_empty() { 0 } else { 13_000 },
            mean_p,
            wall_ms: 4_000,
            engine: stt::db::ENGINE_WHISPER.into(),
            segments: segments
                .iter()
                .enumerate()
                .map(|(i, (t0_ms, text, low))| StoredSegment {
                    idx: i as u32,
                    t0_ms: *t0_ms,
                    t1_ms: *t0_ms + 1_000,
                    text: (*text).into(),
                    p: 0.9,
                    no_speech: 0.0,
                    low: *low,
                })
                .collect(),
        };
        self.speech
            .lock()
            .unwrap()
            .stored
            .insert(key.into(), Some(t));
    }

    /// The last job of `key` failed with `error`.
    pub(crate) fn test_speech_failed(&self, key: &str, error: &str) {
        let mut st = self.speech.lock().unwrap();
        st.failed.insert(key.into(), error.into());
    }

    /// Speech to text is installed (or not), as the start-up read says.
    pub(crate) fn test_speech_installed(&self, installed: bool) {
        self.speech.lock().unwrap().install.set_installed(installed);
        self.ui.speech_installed(installed);
    }

    /// The keys waiting, in order, and the running one.
    pub(crate) fn test_speech_queue(&self) -> (Vec<String>, Option<String>) {
        let st = self.speech.lock().unwrap();
        (
            st.queue.waiting.iter().map(|(k, _)| k.clone()).collect(),
            st.queue.running.as_ref().map(|r| r.key.clone()),
        )
    }
}

#[cfg(test)]
pub(super) mod tests;
