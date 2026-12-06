//! Whisper on this computer (docs/designs/speech-to-text.md, sections 2 to 5): where the helper
//! and the models are installed, the pick of a build for a message, the helper's job loop, and
//! [`Whisper`], the engine the desktop app's Transcribe queue and the MCP server's
//! `transcribe_voice` both run.
//!
//! A job decodes the recording (`voice::decode`), resamples it to 16 kHz (`stt::audio::to_16k`)
//! and runs one helper process (`stt::runner::Runner`) on the build and device `choice.json`
//! picks for its length, with the caller's thread count and one deadline for the whole job. A GPU
//! failure runs the job again on the CPU and counts the failure in `choice.json`. Nothing is
//! downloaded here: the app's Settings page installs the files.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use stt::db::{Status, Stored, StoredSegment};
use stt::pins::{self, Build, HelperPin, Pin, Target};
use stt::runner::{self, Device, Event, JobSpec, Runner, Segment};
use stt::speed::{self, Choice, Pick};

use crate::{Input, JobError, Seen, Watch};

/// The helper's file name in its build folder and in its archive.
pub const PROGRAM: &str = if cfg!(windows) {
    "ironteams-whisper.exe"
} else {
    "ironteams-whisper"
};
/// Prefix of a helper version's folder in `<data dir>/tools`.
pub const HELPER_DIR_PREFIX: &str = "ironteams-whisper-";

/// How often a job's loop looks at the cancel flag and the deadline.
const POLL: Duration = Duration::from_millis(100);
/// Samples per second of what the helper reads.
pub const RATE: u64 = 16_000;
/// The speed a job's deadline assumes, in seconds per second of audio, while no speed test has
/// measured one: well beyond "too slow", so only a hung helper reaches it.
pub const UNMEASURED_SPEED: f32 = 4.0;
/// GPU jobs failing in a row before the GPU is switched off (`Choice::gpu_off`).
const GPU_FAILURES_OFF: u32 = 3;

/// Where the files go: shared by all accounts, outside the media cache.
#[derive(Debug, Clone)]
pub struct Layout {
    data_dir: PathBuf,
}

impl Layout {
    pub fn new(data_dir: PathBuf) -> Layout {
        Layout { data_dir }
    }

    /// The data directory the files are under.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn tools(&self) -> PathBuf {
        self.data_dir.join("tools")
    }

    /// `<data dir>/tools/ironteams-whisper-<version>`.
    pub fn helper_root(&self) -> PathBuf {
        self.tools()
            .join(format!("{HELPER_DIR_PREFIX}{}", pins::HELPER_VERSION))
    }

    /// The program of one build.
    pub fn helper(&self, build: Build) -> PathBuf {
        self.helper_root().join(build_name(build)).join(PROGRAM)
    }

    /// Where a build's archive is downloaded (its `.part` next to it).
    pub fn archive(&self, build: Build) -> PathBuf {
        self.tools().join(format!(
            ".{HELPER_DIR_PREFIX}{}-{}.tar.xz",
            pins::HELPER_VERSION,
            build_name(build)
        ))
    }

    /// `<data dir>/models/whisper`: the models and `choice.json`.
    pub fn models(&self) -> PathBuf {
        self.data_dir.join("models").join("whisper")
    }

    pub fn model_file(&self, pin: &Pin) -> PathBuf {
        self.models().join(pin.name)
    }
}

/// A build's folder name, as `choice.json` names it too.
pub fn build_name(b: Build) -> &'static str {
    match b {
        Build::Cpu => "cpu",
        Build::Vulkan => "vulkan",
        Build::Metal => "metal",
    }
}

/// The helper builds pinned for this system.
pub fn helpers_here() -> Vec<&'static HelperPin> {
    Target::here()
        .map(|t| pins::helpers_for(t).collect())
        .unwrap_or_default()
}

/// What is on disk.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Files {
    /// The pinned builds whose program is in place.
    pub builds: Vec<Build>,
    /// The model and the VAD model, each at its exact size.
    pub model: bool,
    pub vad_model: bool,
    /// What is still to download, in bytes.
    pub missing_bytes: u64,
}

impl Files {
    /// Reads the folders for the pinned `helpers`, `model` and `vad`. Only renamed files count: a
    /// download is checked before it gets its name, so the size is checked, not the hash.
    pub fn read(layout: &Layout, helpers: &[&HelperPin], model: &Pin, vad: &Pin) -> Files {
        let exact = |path: PathBuf, bytes: u64| {
            std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == bytes)
        };
        let mut files = Files::default();
        for h in helpers {
            if layout.helper(h.build).is_file() {
                files.builds.push(h.build);
            } else {
                files.missing_bytes += h.pin.bytes;
            }
        }
        files.model = exact(layout.model_file(model), model.bytes);
        if !files.model {
            files.missing_bytes += model.bytes;
        }
        files.vad_model = exact(layout.model_file(vad), vad.bytes);
        if !files.vad_model {
            files.missing_bytes += vad.bytes;
        }
        files
    }

    pub fn complete(&self) -> bool {
        self.model && self.vad_model && !self.builds.is_empty()
    }
}

/// Whether Whisper can run here: a helper build of this system, the model and the VAD model are
/// all in place (blocking: it reads the folders).
pub fn installed(layout: &Layout) -> bool {
    Files::read(layout, &helpers_here(), &pins::MODEL, &pins::VAD_MODEL).complete()
}

/// What a job loop reads: the helper's events (`stt::runner::Job`), or a test's list.
pub trait JobEvents {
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
pub struct Done {
    pub segments: Vec<Segment>,
    /// 0 when VAD found no speech.
    pub speech_ms: i64,
    pub mean_p: f32,
}

/// How a job ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Done(Done),
    Cancelled,
    /// The deadline passed; the helper was killed.
    TooLong,
    /// The helper reported an error, did not start, or ended without `done`; why, for the log.
    Failed(String),
}

/// Reads `job` until it ends. The `cancel` flag and `limit` kill it. Every segment and progress
/// goes to `seen` as it comes.
pub fn drive(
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
pub fn run_plan<J: JobEvents>(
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
pub struct Plan {
    pub first: Pick,
    pub retry: Option<Pick>,
}

/// The pick of `choice.json` for a message of `audio_ms` among the installed `builds`: the short
/// or the long pick, the CPU when the GPU is off or the picked build is gone, and the CPU build
/// (or the picked build with `--cpu` where no CPU build exists) without a stored choice. `None`
/// when no build is installed.
pub fn plan(choice: Option<&Choice>, audio_ms: u64, builds: &[Build]) -> Option<Plan> {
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
pub fn count_gpu(c: &mut Choice, failed: bool) -> bool {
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
pub fn stored(key: &str, done: Done, audio_ms: i64, wall_ms: i64, created_ms: i64) -> Stored {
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

/// What a job needs from the disk and the recording.
struct Prepared {
    pcm: Vec<f32>,
    choice: Option<Choice>,
    builds: Vec<Build>,
}

/// Decodes and resamples the recording, and reads the installed builds and `choice.json`
/// (blocking).
fn prepare(layout: &Layout, bytes: &[u8]) -> Result<Prepared, JobError> {
    let clip = voice::decode(bytes).map_err(|err| {
        tracing::info!(%err, "speech: the voice message does not decode");
        JobError::NoAudio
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

pub fn spec(layout: &Layout, pick: Pick, threads: usize) -> JobSpec {
    JobSpec {
        helper: layout.helper(pick.build),
        model: layout.model_file(&pins::MODEL),
        vad_model: layout.model_file(&pins::VAD_MODEL),
        device: pick.device,
        threads,
        beam_size: None,
    }
}

/// The Whisper engine: the installed files and the threads a job may use
/// (`runner::threads_for`; the app halves them during a call).
#[derive(Debug, Clone)]
pub struct Whisper {
    pub layout: Layout,
    pub threads: usize,
}

impl Whisper {
    /// One voice message: decode and resample it, then the helper on the pick of `choice.json`
    /// for its length, under one deadline. `watch` gets each segment and progress as they come,
    /// and `Seen::Retry` when a GPU run failed and the CPU starts over. Setting `cancel` kills the
    /// helper. A GPU job's result is counted in `choice.json`.
    pub async fn transcribe(
        &self,
        input: Input<'_>,
        cancel: Arc<AtomicBool>,
        watch: Watch,
    ) -> Result<Stored, JobError> {
        let started = Instant::now();
        let prepared = {
            let (layout, bytes) = (self.layout.clone(), input.bytes.to_vec());
            tokio::task::spawn_blocking(move || prepare(&layout, &bytes))
                .await
                .map_err(|_| JobError::Failed)??
        };
        if cancel.load(Ordering::SeqCst) {
            return Err(JobError::Cancelled);
        }
        let audio_ms = prepared.pcm.len() as u64 * 1000 / RATE;
        if input.max_ms.is_some_and(|max| audio_ms > max) {
            tracing::info!(audio_ms, "speech: the voice message is over the length cap");
            return Err(JobError::ClipTooLong);
        }
        let Some(plan) = plan(prepared.choice.as_ref(), audio_ms, &prepared.builds) else {
            tracing::warn!("speech: no helper build is installed");
            return Err(JobError::Failed);
        };
        let threads = self.threads;
        let speed = prepared
            .choice
            .as_ref()
            .map_or(UNMEASURED_SPEED, |c| c.secs_per_30s / 30.0);
        let specs: Vec<JobSpec> = std::iter::once(plan.first)
            .chain(plan.retry)
            .map(|p| spec(&self.layout, p, threads))
            .collect();
        tracing::info!(audio_ms, threads, pick = ?plan.first, "speech: transcribing a voice message");
        let (pcm, stop) = (prepared.pcm, cancel.clone());
        let (outcome, gpu_failed) = tokio::task::spawn_blocking(move || {
            let limit = Instant::now() + runner::deadline(audio_ms, speed);
            run_plan(&specs, pcm, limit, &stop, Runner::start, &mut |s| watch(s))
        })
        .await
        .map_err(|_| JobError::Failed)?;
        let decided = gpu_failed || matches!(outcome, Outcome::Done(_));
        if plan.first.device != Device::Cpu
            && decided
            && let Some(mut choice) = prepared.choice
            && count_gpu(&mut choice, gpu_failed)
        {
            let dir = self.layout.models();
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
                Ok(stored(
                    input.object_id,
                    done,
                    audio_ms as i64,
                    wall_ms,
                    teams_proto::time::now_ms(),
                ))
            }
            Outcome::Cancelled => Err(JobError::Cancelled),
            Outcome::TooLong => {
                tracing::warn!(audio_ms, "speech: the job passed its deadline");
                Err(JobError::TooLong)
            }
            Outcome::Failed(why) => {
                tracing::warn!(%why, "speech: the job failed");
                Err(JobError::Failed)
            }
        }
    }
}
