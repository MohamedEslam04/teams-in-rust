//! Settings > Speech to text: the setup check, the download and install of the helper and the
//! models, and the speed test (docs/designs/speech-to-text.md, Technical Plan sections 2 and 3).
//!
//! - **Stage 1** is a gate, not an estimate: `stt::speed::stage1` on the CPU's instruction sets,
//!   the free disk space (the missing files plus 10%) and whether a helper is pinned for this
//!   system. Nothing is downloaded before the click.
//! - **Download**, in order: the helper builds of this target, the VAD model, the model, each
//!   through `pinned_download` (resume, SHA-256, size). A helper archive is unpacked right after
//!   its download: the one `ironteams-whisper` entry goes to a temporary file, is made
//!   executable (and loses `com.apple.quarantine` on macOS), must print
//!   `ironteams-whisper <HELPER_VERSION>` (a GPU build must also answer `--list-devices`), and is
//!   renamed into `<data dir>/tools/ironteams-whisper-<version>/<build>/`. A build that fails the
//!   check is dropped. Once one passes, the folders of other helper versions are deleted.
//! - **Stage 2**, after the download: every (build, device) runs on the first 5 s and on the whole
//!   bundled clip; `stage2` picks the fastest per length, and `choice.json` keeps it in
//!   `<data dir>/models/whisper/`. A complete install without a valid `choice.json` runs the test
//!   when the page opens.
//! - **Remove** deletes the helper folders and the models folder; transcripts stay.
//!
//! One download or speed test runs at a time (`RUNNING`). The files are shared by all accounts and
//! live outside the media cache, so "Clear media cache" never deletes them.

use super::Engine;
use super::ffmpeg_tool;
use super::pinned_download::{self, DownloadEnv, DownloadError, PinnedFile};
use super::speech_key::{self, KeyView};
use crate::ui_api::SpeechView;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};
use stt::pins::{self, Build, HelperPin, Pin, Target};
use stt::runner::{self, Device, Event, JobSpec, Runner};
use stt::speed::{self, Band, Choice, Gate, MachineFacts, Reason, Trial};

/// The helper's file name in its build folder and in its archive.
const PROGRAM: &str = if cfg!(windows) {
    "ironteams-whisper.exe"
} else {
    "ironteams-whisper"
};
/// Prefix of a helper version's folder in `<data dir>/tools`.
const HELPER_DIR_PREFIX: &str = "ironteams-whisper-";
/// Extra free space asked for on top of the missing files, in percent (design section 3).
const SPACE_MARGIN_PERCENT: u64 = 10;
/// The "short" input of the speed test.
const SHORT_TRIAL_MS: u64 = 5_000;
/// Samples per second of what the helper reads.
const RATE: u64 = 16_000;
/// The speed a trial's deadline assumes, in seconds per second of audio: well beyond "too slow"
/// (40 s per 30 s), so only a hung helper reaches it.
const TRIAL_SPEED: f32 = 4.0;

/// The stage 1 sentence for a supported computer (design section 3).
pub(super) const SUPPORTED_DETAIL: &str = "On a 12-thread laptop CPU this takes about 15 s per 30-second message; your speed is measured after the download.";
const NOT_AVAILABLE: &str = "Not available on this system yet";
const NO_HELPER_RUNS: &str =
    "The helper program could not start on this computer, so speech to text cannot run here.";
const TEST_FAILED: &str = "The speed test could not time the helper on this computer.";
const TEST_STOPPED: &str = "The speed test was stopped. Run it again to use speech to text.";

/// A download or a speed test runs (one at a time).
static RUNNING: AtomicBool = AtomicBool::new(false);

/// A download or a speed test runs: dictation waits for it (one model at a time).
pub(super) fn setup_running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

/// What the page shows.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum SpeechStatus {
    /// No helper is published for this system.
    NotAvailable,
    /// Stage 1 said no; the reason.
    NotSupported(String),
    NotInstalled,
    Downloading {
        done: u64,
        total: u64,
    },
    Testing,
    Ready(Choice),
    /// A download or speed test failed; why. Memory only.
    Failed(String),
}

/// The install's part of `speech::State`.
#[derive(Default)]
pub(super) struct Install {
    /// What the disk said last: the setup check, the files and `choice.json`.
    disk: Option<SpeechStatus>,
    /// Every file is in place.
    installed: bool,
    /// While a download or speed test runs, its progress; after one failed, why.
    live: Option<SpeechStatus>,
    /// Set by Cancel and Remove; each run takes a fresh one.
    cancel: Arc<AtomicBool>,
    /// Stored transcripts of this account, read when the page opens.
    transcripts: u64,
}

impl Install {
    /// Every file is in place, so a voice message can be transcribed.
    pub(super) fn installed(&self) -> bool {
        self.installed
    }

    #[cfg(test)]
    pub(super) fn set_installed(&mut self, installed: bool) {
        self.installed = installed;
    }

    fn shown(&self) -> SpeechStatus {
        self.live
            .clone()
            .or_else(|| self.disk.clone())
            .unwrap_or(SpeechStatus::NotAvailable)
    }
}

/// Where the files go: shared by all accounts, outside the media cache.
#[derive(Debug, Clone)]
pub(super) struct Layout {
    data_dir: PathBuf,
}

impl Layout {
    pub(super) fn new(data_dir: PathBuf) -> Layout {
        Layout { data_dir }
    }

    fn tools(&self) -> PathBuf {
        self.data_dir.join("tools")
    }

    /// `<data dir>/tools/ironteams-whisper-<version>`.
    fn helper_root(&self) -> PathBuf {
        self.tools()
            .join(format!("{HELPER_DIR_PREFIX}{}", pins::HELPER_VERSION))
    }

    /// The program of one build.
    pub(super) fn helper(&self, build: Build) -> PathBuf {
        self.helper_root().join(build_name(build)).join(PROGRAM)
    }

    /// Where a build's archive is downloaded (its `.part` next to it).
    fn archive(&self, build: Build) -> PathBuf {
        self.tools().join(format!(
            ".{HELPER_DIR_PREFIX}{}-{}.tar.xz",
            pins::HELPER_VERSION,
            build_name(build)
        ))
    }

    /// `<data dir>/models/whisper`: the models and `choice.json`.
    pub(super) fn models(&self) -> PathBuf {
        self.data_dir.join("models").join("whisper")
    }

    pub(super) fn model_file(&self, pin: &Pin) -> PathBuf {
        self.models().join(pin.name)
    }
}

/// A build's folder name, as `choice.json` names it too.
fn build_name(b: Build) -> &'static str {
    match b {
        Build::Cpu => "cpu",
        Build::Vulkan => "vulkan",
        Build::Metal => "metal",
    }
}

/// The helper builds pinned for this system.
fn helpers_here() -> Vec<&'static HelperPin> {
    Target::here()
        .map(|t| pins::helpers_for(t).collect())
        .unwrap_or_default()
}

/// What is on disk.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Files {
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
    pub(super) fn read(layout: &Layout, helpers: &[&HelperPin], model: &Pin, vad: &Pin) -> Files {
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

    pub(super) fn complete(&self) -> bool {
        self.model && self.vad_model && !self.builds.is_empty()
    }
}

/// What stage 1 is told: the free space must cover the missing files plus 10%.
pub(super) fn facts(
    missing_instructions: Vec<&'static str>,
    free_disk: u64,
    missing_bytes: u64,
    helpers_pinned: bool,
) -> MachineFacts {
    MachineFacts {
        missing_instructions,
        free_disk,
        needed_disk: missing_bytes + missing_bytes * SPACE_MARGIN_PERCENT / 100,
        helpers_pinned,
    }
}

/// The page's state from the gate, the files and the stored choice. An installed computer is
/// past the disk gate (its files fill the disk it measured), but not past a missing instruction
/// set or an empty helper list.
pub(super) fn status_of(gate: &Gate, files: &Files, choice: Option<Choice>) -> SpeechStatus {
    match gate {
        Gate::NotAvailable => SpeechStatus::NotAvailable,
        Gate::NotSupported(r @ Reason::Instructions(_)) => {
            SpeechStatus::NotSupported(reason_text(r))
        }
        _ if files.complete() => choice.map_or(SpeechStatus::Testing, SpeechStatus::Ready),
        Gate::NotSupported(r) => SpeechStatus::NotSupported(reason_text(r)),
        Gate::Supported => SpeechStatus::NotInstalled,
    }
}

/// Why stage 1 said no, as the page says it.
pub(super) fn reason_text(r: &Reason) -> String {
    match r {
        Reason::Instructions(missing) => format!(
            "This computer's processor lacks {}, which the speech recognizer needs.",
            missing
                .iter()
                .map(|i| i.to_uppercase())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Reason::Disk { free, needed } => format!(
            "Not enough free disk space: the download needs {} and {} is free.",
            size_label(*needed),
            size_label(*free)
        ),
    }
}

fn size_label(bytes: u64) -> String {
    super::drive::state::size_label(bytes)
}

/// What the page shows for `status`, and for the ElevenLabs key and the engine (`keys`).
pub(super) fn view(
    status: &SpeechStatus,
    installed: bool,
    transcripts: u64,
    keys: &KeyView,
) -> SpeechView {
    let mut v = SpeechView {
        progress: -1,
        installed,
        transcript_count: i32::try_from(transcripts).unwrap_or(i32::MAX),
        ..SpeechView::default()
    };
    speech_key::fill(&mut v, keys);
    match status {
        SpeechStatus::NotAvailable => v.status = NOT_AVAILABLE.into(),
        SpeechStatus::NotSupported(why) => {
            v.status = "Not supported".into();
            v.detail = why.clone();
        }
        SpeechStatus::NotInstalled => {
            v.status = "Supported".into();
            v.detail = SUPPORTED_DETAIL.into();
            v.can_download = true;
        }
        SpeechStatus::Downloading { done, total } => {
            let pct = ffmpeg_tool::percent(*done, *total);
            v.status = format!("Downloading… {pct}%");
            v.detail = format!("{} of {}", size_label(*done), size_label(*total));
            v.progress = i32::from(pct);
            v.busy = true;
        }
        SpeechStatus::Testing => {
            v.status = "Measuring the speed…".into();
            v.detail =
                "Each helper build transcribes a short recording. This can take a few minutes."
                    .into();
            v.busy = true;
        }
        SpeechStatus::Ready(c) => {
            v.status = "Ready".into();
            v.detail = speed_text(c);
        }
        SpeechStatus::Failed(why) => {
            v.status = "Setup failed".into();
            v.detail = why.clone();
            v.can_download = !installed;
        }
    }
    v
}

/// "About 12 s per 30-second message (usable)." and the GPU's state.
pub(super) fn speed_text(c: &Choice) -> String {
    let band = match speed::band(c.secs_per_30s) {
        Band::Usable => "usable",
        Band::Slow => "slow",
        Band::TooSlow => "too slow",
    };
    let mut text = format!(
        "About {} s per 30-second message ({band}).",
        c.secs_per_30s.round() as u32
    );
    if c.gpu_off {
        text.push_str(" The GPU stopped working, so the CPU is used. Run the speed test again to try the GPU.");
    }
    text
}

/// The page's state from the disk, and whether every file is in place (blocking).
fn disk_status(layout: &Layout) -> (SpeechStatus, bool) {
    let helpers = helpers_here();
    let files = Files::read(layout, &helpers, &pins::MODEL, &pins::VAD_MODEL);
    let free = pinned_download::free_space(&layout.data_dir).unwrap_or_else(|err| {
        tracing::debug!(%err, "speech: free disk space unknown");
        u64::MAX
    });
    let gate = speed::stage1(&facts(
        speed::missing_instructions(),
        free,
        files.missing_bytes,
        !helpers.is_empty(),
    ));
    let choice = if files.complete() {
        speed::load_choice(&layout.models())
    } else {
        None
    };
    (status_of(&gate, &files, choice), files.complete())
}

/// Removes every helper version's folder in `tools` but the current one.
fn remove_other_versions(tools: &Path) {
    let current = format!("{HELPER_DIR_PREFIX}{}", pins::HELPER_VERSION);
    let Ok(entries) = std::fs::read_dir(tools) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(HELPER_DIR_PREFIX)
            && name != current
            && entry.file_type().is_ok_and(|t| t.is_dir())
            && let Err(err) = std::fs::remove_dir_all(entry.path())
        {
            tracing::warn!(%err, %name, "speech: could not delete an old helper version");
        }
    }
}

/// Steps 3 to 5 of a helper install: makes `tmp` executable (and drops the macOS quarantine),
/// asks `works` whether it runs, and renames it to `target`. Only then are the other helper
/// versions' folders in `tools` deleted. A build that does not run is deleted; `Ok(false)`.
pub(super) fn adopt_helper(
    tmp: &Path,
    target: &Path,
    tools: &Path,
    works: impl FnOnce(&Path) -> bool,
) -> std::io::Result<bool> {
    ffmpeg_tool::make_executable(tmp)?;
    unquarantine(tmp);
    if !works(tmp) {
        let _ = std::fs::remove_file(tmp);
        return Ok(false);
    }
    std::fs::rename(tmp, target)?;
    remove_other_versions(tools);
    Ok(true)
}

/// macOS marks a downloaded file `com.apple.quarantine`, and Gatekeeper then blocks it.
#[cfg(target_os = "macos")]
fn unquarantine(path: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let Ok(p) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return;
    };
    // SAFETY: both arguments are valid NUL-terminated strings; the call only reads them.
    let rc = unsafe { libc::removexattr(p.as_ptr(), c"com.apple.quarantine".as_ptr(), 0) };
    if rc != 0 {
        tracing::debug!("speech: no quarantine attribute removed");
    }
}

#[cfg(not(target_os = "macos"))]
fn unquarantine(_: &Path) {}

/// Step 4: the program prints `ironteams-whisper <HELPER_VERSION>`, and a GPU build answers
/// `--list-devices`. Tried up to three times: a file just written can be "busy" for a moment.
fn helper_works(program: &Path, build: Build) -> bool {
    let want = format!("ironteams-whisper {}", pins::HELPER_VERSION);
    let mut tries = 0;
    let version = loop {
        tries += 1;
        let v = runner::version(program);
        if v.is_ok() || tries == 3 {
            break v;
        }
        std::thread::sleep(Duration::from_millis(300));
    };
    match version {
        Ok(v) if v == want => {}
        Ok(v) => {
            tracing::warn!(got = %v, "speech: the helper is another version");
            return false;
        }
        Err(err) => {
            tracing::warn!(%err, ?build, "speech: the helper does not start");
            return false;
        }
    }
    if build != Build::Cpu
        && let Err(err) = runner::list_devices(program)
    {
        tracing::warn!(%err, ?build, "speech: the GPU build cannot list its devices");
        return false;
    }
    true
}

/// Unpacks the program of a downloaded and checked build `archive` and installs it (blocking).
/// `Ok(false)` when the build does not run here.
fn install_helper(layout: &Layout, build: Build, archive: &Path) -> Result<bool, String> {
    let target = layout.helper(build);
    let dir = target.parent().ok_or_else(|| DISK.to_string())?;
    std::fs::create_dir_all(dir).map_err(disk)?;
    let tmp = dir.join(format!(".new-{PROGRAM}"));
    let _ = std::fs::remove_file(&tmp);
    let file = std::fs::File::open(archive).map_err(disk)?;
    let xz = lzma_rust2::XzReader::new(std::io::BufReader::new(file), false);
    if let Err(problem) = ffmpeg_tool::extract_entry(xz, PROGRAM, &tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(match problem {
            ffmpeg_tool::Problem::Disk => DISK.into(),
            _ => DAMAGED.into(),
        });
    }
    let done = adopt_helper(&tmp, &target, &layout.tools(), |p| helper_works(p, build));
    let _ = std::fs::remove_file(&tmp);
    done.map_err(disk)
}

/// Deletes every helper version and the models folder (`choice.json` with it). Transcripts and
/// the other tools (ffmpeg) stay (blocking).
pub(super) fn remove_files(layout: &Layout) -> std::io::Result<()> {
    if let Ok(entries) = std::fs::read_dir(layout.tools()) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let helper = name.starts_with(HELPER_DIR_PREFIX)
                || name.starts_with(&format!(".{HELPER_DIR_PREFIX}"));
            if !helper {
                continue;
            }
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                std::fs::remove_dir_all(entry.path())?;
            } else {
                std::fs::remove_file(entry.path())?;
            }
        }
    }
    match std::fs::remove_dir_all(layout.models()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

const DISK: &str =
    "Couldn't save the files on this computer. Check that there is free disk space and try again.";
const DAMAGED: &str =
    "A downloaded file wasn't the expected one, so IronTeams deleted it. Try again later.";

fn disk(err: std::io::Error) -> String {
    tracing::warn!(%err, "speech: could not write");
    DISK.into()
}

/// Why a download did not finish.
enum Stop {
    Cancelled,
    Failed(String),
}

impl From<DownloadError> for Stop {
    fn from(err: DownloadError) -> Stop {
        let why = match err {
            DownloadError::Cancelled => return Stop::Cancelled,
            DownloadError::Network => "Couldn't download the files. Check the internet connection and try again; the download goes on from where it stopped.".into(),
            DownloadError::Damaged => DAMAGED.into(),
            DownloadError::Disk => DISK.into(),
            DownloadError::NoSpace { free, needed } => reason_text(&Reason::Disk { free, needed }),
        };
        Stop::Failed(why)
    }
}

/// The downloader's view of a pin.
fn pinned(pin: &Pin) -> PinnedFile<'_> {
    PinnedFile {
        url: pin.url,
        sha256: pin.sha256,
        bytes: pin.bytes,
    }
}

/// The (build, device) pairs the speed test runs: the CPU build on the CPU, each GPU build on each
/// device its `--list-devices` reported, and, where no CPU build is pinned (macOS arm64), the Metal
/// build with `--cpu`.
pub(super) fn trial_plan(builds: &[(Build, Vec<u32>)]) -> Vec<(Build, Device)> {
    let mut plan = Vec::new();
    for (build, gpus) in builds {
        match build {
            Build::Cpu => plan.push((Build::Cpu, Device::Cpu)),
            gpu => plan.extend(gpus.iter().map(|i| (*gpu, Device::Gpu(*i)))),
        }
    }
    if !builds.iter().any(|(b, _)| *b == Build::Cpu)
        && builds.iter().any(|(b, _)| *b == Build::Metal)
    {
        plan.push((Build::Metal, Device::Cpu));
    }
    plan
}

/// One timed job: whole-job time to `done` and the model load. `None` when it failed, ran past
/// its deadline or was cancelled.
fn time_job(spec: &JobSpec, pcm: Vec<f32>, cancel: &AtomicBool) -> Option<(u64, u64)> {
    let audio_ms = pcm.len() as u64 * 1000 / RATE;
    let start = Instant::now();
    let limit = start + runner::deadline(audio_ms, TRIAL_SPEED);
    let mut job = match Runner::start(spec, pcm) {
        Ok(job) => job,
        Err(err) => {
            tracing::warn!(%err, "speech test: the helper did not start");
            return None;
        }
    };
    let mut load_ms = 0;
    loop {
        if cancel.load(Ordering::Relaxed) || Instant::now() >= limit {
            job.cancel();
            return None;
        }
        match job.recv_timeout(Duration::from_millis(200)) {
            Ok(Event::Ready { load_ms: ms }) => load_ms = ms,
            Ok(Event::Done { .. }) => {
                let wall = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
                return Some((wall, load_ms));
            }
            Ok(Event::Error { code, .. }) => {
                tracing::warn!(%code, "speech test: the helper failed");
                return None;
            }
            Ok(Event::Exited(code)) => {
                tracing::warn!(?code, "speech test: the helper ended early");
                return None;
            }
            Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
}

/// Stage 2 (blocking): times every installed build on the bundled clip and stores the choice.
fn speed_test(layout: &Layout, builds: &[Build], cancel: &AtomicBool) -> Result<Choice, String> {
    let clip = voice::decode(stt::SPEED_TEST_CLIP).map_err(|err| {
        tracing::warn!(%err, "speech test: the bundled clip does not decode");
        TEST_FAILED.to_string()
    })?;
    let long = stt::audio::to_16k(&clip.samples, clip.sample_rate);
    let short = long[..long.len().min((SHORT_TRIAL_MS * RATE / 1000) as usize)].to_vec();
    let with_devices: Vec<(Build, Vec<u32>)> = builds
        .iter()
        .map(|b| {
            let gpus = match b {
                Build::Cpu => Vec::new(),
                _ => runner::list_devices(&layout.helper(*b))
                    .map(|d| d.iter().map(|g| g.index).collect())
                    .unwrap_or_default(),
            };
            (*b, gpus)
        })
        .collect();
    let logical = std::thread::available_parallelism().map_or(1, |n| n.get());
    let threads = runner::threads_for(logical, false);
    let mut trials = Vec::new();
    for (build, device) in trial_plan(&with_devices) {
        for input in [&short, &long] {
            let spec = JobSpec {
                helper: layout.helper(build),
                model: layout.model_file(&pins::MODEL),
                vad_model: layout.model_file(&pins::VAD_MODEL),
                device,
                threads,
                beam_size: None,
            };
            let audio_ms = input.len() as u64 * 1000 / RATE;
            let timed = time_job(&spec, input.clone(), cancel);
            if cancel.load(Ordering::Relaxed) {
                return Err(TEST_STOPPED.into());
            }
            if let Some((wall_ms, load_ms)) = timed {
                tracing::info!(?build, ?device, audio_ms, wall_ms, load_ms, "speech test");
                trials.push(Trial {
                    build,
                    device,
                    audio_ms,
                    wall_ms,
                    load_ms,
                });
            }
        }
    }
    let choice = speed::stage2(&trials).ok_or_else(|| TEST_FAILED.to_string())?;
    speed::save_choice(&layout.models(), &choice).map_err(disk)?;
    Ok(choice)
}

impl Engine {
    pub(super) fn speech_layout(&self) -> Option<Layout> {
        self.cache_paths().map(|p| Layout::new(p.data_dir))
    }

    /// Draws the page from the state, and tells the voice-message rows whether they can
    /// transcribe: with Whisper installed, or with ElevenLabs chosen and a key saved.
    pub(super) fn push_speech(&self) {
        let (v, installed, cloud) = {
            let st = self.speech.lock().unwrap();
            let i = &st.install;
            let keys = st.keys.view();
            let v = view(&i.shown(), i.installed, i.transcripts, &keys);
            let cloud = keys.engine == appearance::general::SttEngine::ElevenLabs;
            (v, i.installed, cloud)
        };
        self.ui.settings_speech(v);
        self.ui.speech_installed(installed);
        self.ui.speech_cloud(cloud);
    }

    /// At start: whether every file is in place, for the rows' Transcribe button. The page reads
    /// the rest when it opens.
    pub(super) async fn speech_read_installed(self: &Arc<Self>) {
        let Some(layout) = self.speech_layout() else {
            return;
        };
        let complete = tokio::task::spawn_blocking(move || {
            Files::read(&layout, &helpers_here(), &pins::MODEL, &pins::VAD_MODEL).complete()
        })
        .await
        .unwrap_or(false);
        self.speech.lock().unwrap().install.installed = complete;
        self.ui.speech_installed(complete);
    }

    fn set_live(&self, live: Option<SpeechStatus>) {
        self.speech.lock().unwrap().install.live = live;
        self.push_speech();
    }

    /// The page opened, or a run ended: checks the computer, reads the files, `choice.json` and
    /// the transcripts count, and draws the page. A complete install without a choice starts the
    /// speed test, unless one failed this session (the page then offers to run it again).
    pub(super) async fn speech_load_status(self: &Arc<Self>) {
        self.stt_load().await;
        let transcripts = self.count_transcripts().await;
        let read = match self.speech_layout() {
            Some(layout) => tokio::task::spawn_blocking(move || disk_status(&layout))
                .await
                .ok(),
            None => None,
        };
        let start_test = {
            let mut st = self.speech.lock().unwrap();
            let i = &mut st.install;
            i.transcripts = transcripts;
            if let Some((status, installed)) = read {
                i.disk = Some(status);
                i.installed = installed;
            }
            i.disk == Some(SpeechStatus::Testing)
                && i.live.is_none()
                && !RUNNING.load(Ordering::SeqCst)
        };
        self.push_speech();
        if start_test {
            self.speech_start_test();
        }
    }

    /// Takes the one run and a fresh cancel flag, showing `live`. `None` when one runs already.
    fn speech_begin(&self, live: SpeechStatus) -> Option<Arc<AtomicBool>> {
        // Dictation holds the Whisper slot: the speed test would load a second model.
        if self.dictating() {
            self.ui
                .settings_notice("Stop dictation first: it is using the speech model.".into());
            return None;
        }
        if RUNNING.swap(true, Ordering::SeqCst) {
            return None;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut st = self.speech.lock().unwrap();
            st.install.cancel = cancel.clone();
            st.install.live = Some(live);
        }
        self.push_speech();
        Some(cancel)
    }

    /// Ends the run: `failed` stays on the page, then the disk is read again.
    async fn speech_end(self: &Arc<Self>, failed: Option<String>) {
        self.speech.lock().unwrap().install.live = failed.map(SpeechStatus::Failed);
        RUNNING.store(false, Ordering::SeqCst);
        self.speech_load_status().await;
    }

    /// "Download": the missing files, then the speed test, in the background.
    pub(super) fn speech_download(self: &Arc<Self>) {
        if crate::external::suppressed() {
            tracing::info!("speech: nothing downloaded (demo mode or test)");
            return;
        }
        let Some(layout) = self.speech_layout() else {
            return;
        };
        let Some(cancel) = self.speech_begin(SpeechStatus::Downloading { done: 0, total: 0 })
        else {
            return;
        };
        let e = self.clone();
        tokio::spawn(async move {
            let failed = match e.speech_fetch(&layout, &cancel).await {
                Ok(builds) => {
                    e.set_live(Some(SpeechStatus::Testing));
                    e.speech_test(layout, builds, cancel).await
                }
                Err(Stop::Cancelled) => None,
                Err(Stop::Failed(why)) => Some(why),
            };
            e.speech_end(failed).await;
        });
    }

    /// Downloads and installs what is missing; the builds that run here.
    async fn speech_fetch(
        self: &Arc<Self>,
        layout: &Layout,
        cancel: &AtomicBool,
    ) -> Result<Vec<Build>, Stop> {
        let helpers = helpers_here();
        let files = {
            let (l, h) = (layout.clone(), helpers.clone());
            tokio::task::spawn_blocking(move || Files::read(&l, &h, &pins::MODEL, &pins::VAD_MODEL))
                .await
                .map_err(|_| Stop::Failed(DISK.into()))?
        };
        // Stage 1 again: the button may have been drawn before the disk filled up.
        let gate = speed::stage1(&facts(
            speed::missing_instructions(),
            pinned_download::free_space(&layout.data_dir).unwrap_or(u64::MAX),
            files.missing_bytes,
            !helpers.is_empty(),
        ));
        match gate {
            Gate::Supported => {}
            Gate::NotAvailable => return Err(Stop::Failed(NOT_AVAILABLE.into())),
            Gate::NotSupported(r) => return Err(Stop::Failed(reason_text(&r))),
        }
        let total = files.missing_bytes;
        let mut offset = 0u64;
        let shown = AtomicU8::new(u8::MAX);
        let report = |offset: u64| {
            let shown = &shown;
            move |got: u64, _: u64| {
                let done = offset + got;
                let pct = ffmpeg_tool::percent(done, total);
                if shown.swap(pct, Ordering::Relaxed) != pct {
                    self.set_live(Some(SpeechStatus::Downloading { done, total }));
                }
            }
        };
        for h in helpers.iter().filter(|h| !files.builds.contains(&h.build)) {
            let archive = layout.archive(h.build);
            pinned_download::download(
                &pinned(&h.pin),
                &archive,
                report(offset),
                cancel,
                &DownloadEnv::real(),
            )
            .await?;
            offset += h.pin.bytes;
            let (l, build, a) = (layout.clone(), h.build, archive.clone());
            let ran = tokio::task::spawn_blocking(move || install_helper(&l, build, &a))
                .await
                .unwrap_or_else(|_| Err(DISK.into()));
            let _ = std::fs::remove_file(&archive);
            match ran {
                Ok(true) => tracing::info!(build = build_name(h.build), "speech: helper installed"),
                Ok(false) => tracing::warn!(build = build_name(h.build), "speech: helper dropped"),
                Err(why) => return Err(Stop::Failed(why)),
            }
        }
        for (pin, have) in [
            (&pins::VAD_MODEL, files.vad_model),
            (&pins::MODEL, files.model),
        ] {
            if have {
                continue;
            }
            pinned_download::download(
                &pinned(pin),
                &layout.model_file(pin),
                report(offset),
                cancel,
                &DownloadEnv::real(),
            )
            .await?;
            offset += pin.bytes;
        }
        let builds: Vec<Build> = helpers
            .iter()
            .map(|h| h.build)
            .filter(|b| layout.helper(*b).is_file())
            .collect();
        if builds.is_empty() {
            return Err(Stop::Failed(NO_HELPER_RUNS.into()));
        }
        Ok(builds)
    }

    /// Runs stage 2 for `builds`; the failure to show, if any.
    async fn speech_test(
        self: &Arc<Self>,
        layout: Layout,
        builds: Vec<Build>,
        cancel: Arc<AtomicBool>,
    ) -> Option<String> {
        tokio::task::spawn_blocking(move || speed_test(&layout, &builds, &cancel))
            .await
            .unwrap_or_else(|_| Err(TEST_FAILED.into()))
            .err()
    }

    /// "Run the speed test again" (and a complete install without a choice): in the background.
    pub(super) fn speech_start_test(self: &Arc<Self>) {
        let Some(layout) = self.speech_layout() else {
            return;
        };
        let Some(cancel) = self.speech_begin(SpeechStatus::Testing) else {
            return;
        };
        let e = self.clone();
        tokio::spawn(async move {
            let builds = {
                let l = layout.clone();
                tokio::task::spawn_blocking(move || {
                    Files::read(&l, &helpers_here(), &pins::MODEL, &pins::VAD_MODEL)
                })
                .await
                .unwrap_or_default()
            };
            let failed = if builds.complete() {
                e.speech_test(layout, builds.builds, cancel).await
            } else {
                None
            };
            e.speech_end(failed).await;
        });
    }

    /// "Cancel": stops the download or speed test that runs.
    pub(super) fn speech_cancel(&self) {
        self.speech
            .lock()
            .unwrap()
            .install
            .cancel
            .store(true, Ordering::SeqCst);
    }

    /// "Remove": stops a run, then deletes the helper folders, the models and `choice.json`.
    pub(super) async fn speech_remove(self: &Arc<Self>) {
        let Some(layout) = self.speech_layout() else {
            return;
        };
        self.speech_cancel();
        // Take the run, so no download starts while the files go.
        let mut took = false;
        for _ in 0..100 {
            if !RUNNING.swap(true, Ordering::SeqCst) {
                took = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if !took {
            self.ui
                .settings_notice("Still stopping the download. Try Remove again.".into());
            return;
        }
        let done = tokio::task::spawn_blocking(move || remove_files(&layout))
            .await
            .unwrap_or_else(|e| Err(std::io::Error::other(e)));
        match done {
            Ok(()) => self.ui.settings_notice(
                "Removed the speech model and the helper program. Transcripts stay.".into(),
            ),
            Err(err) => {
                tracing::warn!(%err, "speech: could not remove the files");
                self.ui
                    .settings_notice(format!("Could not remove all the files: {err}"));
            }
        }
        self.speech_end(None).await;
    }
}

#[cfg(test)]
mod tests;
