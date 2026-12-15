//! Automatic updates for the copies Velopack installed: Setup.exe on Windows, the .pkg on macOS
//! and the AppImage on Linux. Other installs (Flatpak, RPM, AUR, tar.gz, MSI, cargo, dev builds)
//! cannot replace themselves; their package manager updates them, and Settings keeps the opt-in
//! "a new version is available" notice of `update_check` for them.
//!
//! How an update goes:
//! - About 45 s after the start, then every 6 hours, IronTeams asks the GitHub releases for a newer
//!   version on its channel (`win`, `osx-arm64`, `osx-x64`, `linux`); pre-releases only with
//!   "Get beta updates" on. The check reads the releases list once and the feed of the newest
//!   release that has one for the channel (`feed`), not the feed of every release.
//! - A newer version is downloaded in the background: always the full package (the delta of
//!   0.2.25 was 88 MB of a 93 MB full one, and Velopack reported its progress only per delta file).
//!   IronTeams downloads it itself (`installed`, `fetch`): bytes, speed and time left for Settings
//!   (`progress`), a resume with HTTP Range from the bytes kept, a wait for the network when no
//!   bytes come, and a check of size and SHA-256 against the feed. Velopack then moves the checked
//!   file into its packages folder (checking it once more) and applies it later.
//! - It is never applied while IronTeams is in use: when the user clicks "Restart to update", when
//!   IronTeams quits, or at the next start (`apply_at_start`: a copy that stays in the tray for
//!   weeks, or is killed at a logoff, still gets there). A failure at any step is logged, the
//!   current version keeps running and the next check tries again. The checks go on while an
//!   update is ready: a newer release replaces it.
//!
//! A check that gets no answer within [`CHECK_TIMEOUT`] is a failed check ("timed out"), so the
//! button works again; its late answer is dropped and never starts a download. A download is
//! never abandoned: one runs at a time, and a check (automatic or "Check now") while it runs
//! starts nothing. It waits for the network as long as bytes still come; only a long stretch
//! without a single byte (`fetch::QUIET_ATTEMPTS`) ends it, and the next check, [`RETRY_SOON`]
//! later, goes on from the bytes kept.
//!
//! [`Core`] is the state and the schedule, [`run_cycle`] and [`run_rollback`] the blocking steps
//! (run on a thread), both pure over the small [`Source`] trait so tests use a fake one.

mod at_start;
pub mod backup;
mod feed;
mod fetch;
pub mod guard;
mod installed;
pub mod progress;
pub mod self_check;

pub use at_start::apply_at_start;
pub use installed::system;

use progress::{Meter, Transfer};
use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant, SystemTime};

/// The repository whose releases carry the update feeds. GitHub redirects the old name.
pub const REPO_URL: &str = "https://github.com/MohamedEslam04/teams-in-rust";

/// The first automatic check after the start, once the app has settled.
pub const FIRST_CHECK: Duration = Duration::from_secs(45);
/// The automatic checks after that: one releases list and one feed request an hour, well inside
/// GitHub's 60 unauthenticated requests an hour (0.2.25 came out at 18:50 and a copy checking
/// every 6 h saw it at 00:38).
pub const INTERVAL: Duration = Duration::from_secs(60 * 60);
/// A nudge (the computer woke up, the connection came back) checks at once, unless a check ran
/// within this long.
pub const NUDGE_GAP: Duration = Duration::from_secs(10 * 60);
/// The wall clock moved on this much more than a timer tick: the computer slept.
pub const SLEPT_AFTER: Duration = Duration::from_secs(2 * 60);
/// How long a check may take before it counts as failed. Velopack's HTTP client has no timeout
/// of its own (a connect to a stalled address hangs for minutes; `installed.rs` sets one on each
/// request) and its call cannot be cancelled, so the check runs on a thread of its own and is
/// abandoned after this.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// The next automatic check after a download that ended without the package (no network for a
/// long while, say): it goes on from the bytes kept.
pub const RETRY_SOON: Duration = Duration::from_secs(15 * 60);

/// Automatic checks that fail in a row before Settings says so (about 18 h at the 6 h interval).
/// The Velopack source reads the GitHub API without a token (60 requests an hour for an address,
/// so an office behind one NAT can be refused); one failure is a bad moment, not a reason to
/// tell the user.
pub const FAILING_AFTER: u32 = 3;

/// Feeds are only read over HTTPS from GitHub; anything else is refused before any request.
pub fn checked_feed_url(url: &str) -> Result<&str, String> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| format!("the update feed must use https: {url}"))?;
    if rest.split('/').next() != Some("github.com") {
        return Err(format!("the update feed must be on github.com: {url}"));
    }
    Ok(url)
}

/// An update on the feed (or a downloaded one waiting to be applied).
#[derive(Clone)]
pub struct Found {
    pub version: String,
    /// An older version, asked for after a crash loop.
    pub downgrade: bool,
    /// What the real source needs to download and apply it; `None` from a fake source.
    pub(crate) package: Option<Arc<installed::Package>>,
}

impl Found {
    pub fn new(version: impl Into<String>) -> Found {
        Found {
            version: version.into(),
            downgrade: false,
            package: None,
        }
    }
}

impl std::fmt::Debug for Found {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Found")
            .field("version", &self.version)
            .field("downgrade", &self.downgrade)
            .finish()
    }
}

impl PartialEq for Found {
    fn eq(&self, other: &Self) -> bool {
        self.version == other.version && self.downgrade == other.downgrade
    }
}

/// What a running download tells the cycle that waits for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    /// `done` of `total` bytes are on disk.
    Bytes { done: u64, total: u64 },
    /// An attempt failed for want of a network; the next one waits.
    NoNetwork,
    /// The bytes were not the package (deleted): the download starts over.
    Damaged,
    /// Every byte is here; the package is being checked.
    Verifying,
}

/// Why a download ended without a verified package; Settings says it in plain words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// No connection to the update server for a long while; the bytes kept are used next time.
    Network,
    /// The bytes were not the package the feed describes, again and again.
    Damaged,
    /// Not enough free disk space for the package.
    NoSpace,
    /// The package could not be written or read.
    Disk,
    /// Anything else (the log has the details).
    Other(String),
}

/// Where updates come from: Velopack and the GitHub releases (`installed`), or a fake in tests.
/// Every call blocks; the UI calls them from a thread.
pub trait Source: Send + Sync {
    /// A newer version on the feed; pre-releases too when `beta`.
    fn check(&self, beta: bool) -> Result<Option<Found>, String>;
    /// Downloads and verifies `found`, reporting what happens. Returns only when the package is
    /// ready or the download cannot go on: it waits for the network itself.
    fn download(&self, found: &Found, report: &(dyn Fn(Report) + Sync)) -> Result<(), Trouble>;
    /// Starts the updater, which waits for this process to exit, applies `found` and starts the
    /// new version when `restart`. The caller then quits normally.
    fn apply_on_exit(&self, found: &Found, restart: bool) -> Result<(), String>;
    /// The full package of an earlier `version`, for going back after a crash loop.
    fn find_version(&self, version: &str) -> Result<Option<Found>, String>;
    /// An update an earlier run downloaded and did not apply.
    fn pending(&self) -> Option<Found>;
}

/// Where the update stands, for the About page and the top bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Checking,
    UpToDate,
    Downloading(Transfer),
    /// No bytes for a while ([`progress::NETWORK_WAIT`]): the download waits and goes on.
    WaitingForNetwork(Transfer),
    /// Every byte is here; the package is being checked and handed to Velopack.
    Verifying,
    /// Downloaded and verified: applied on restart, quit or the next start.
    Ready(String),
    /// The last check, download or apply failed ([`Core::failure`]); the next check tries again.
    Failed,
}

/// What failed last, for Settings' line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Check,
    Download(Trouble),
    /// The updater could not be started ("Restart to update").
    Apply,
}

/// What a background step reports back to the UI thread.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Checked(Result<Option<Found>, String>),
    /// The download moves (at most 4 a second).
    Progress(Transfer),
    /// The download has had no bytes for a while.
    Waiting(Transfer),
    /// The download was damaged and starts over.
    Damaged,
    Verifying,
    Downloaded(Found, Result<(), Trouble>),
}

/// The update state and schedule. Runs on the UI thread; the slow steps run in [`run_cycle`].
pub struct Core {
    pub phase: Phase,
    ready: Option<Found>,
    started: SystemTime,
    last_check: Option<SystemTime>,
    /// The ready update was handed to the updater (restart or quit): never twice.
    applying: bool,
    /// Counts the runs [`Core::begin`] started: an event of an earlier run is stale.
    generation: u64,
    /// The running (or last) check was started by the user ("Check now", the top bar menu).
    by_hand: bool,
    /// The last check failed and the user had started it: About says so.
    failed_by_hand: bool,
    /// Checks that failed in a row since the last one that got an answer.
    check_failures: u32,
    /// What failed last; `None` once a new run begins.
    failure: Option<Failure>,
    /// The running download was damaged once and started over.
    damaged: bool,
    /// The last download ended without the package: the next check is due after [`RETRY_SOON`].
    retry_soon: bool,
    /// The version the running (or last) download is for.
    downloading_version: Option<String>,
}

impl Core {
    pub fn new(now: SystemTime) -> Core {
        Core {
            phase: Phase::Idle,
            ready: None,
            started: now,
            last_check: None,
            applying: false,
            generation: 0,
            by_hand: false,
            failed_by_hand: false,
            check_failures: 0,
            failure: None,
            damaged: false,
            retry_soon: false,
            downloading_version: None,
        }
    }

    /// Whether the automatic check is due: automatic updates on, not paused by the crash-loop
    /// guard, nothing running or being applied, and 45 s after the start or 6 h after the last
    /// check ([`RETRY_SOON`] after a download that ended without the package). It is due while
    /// an update is ready too: a newer release replaces it.
    /// The times are wall-clock ones: a monotonic clock stops while the computer sleeps, so a
    /// laptop closed overnight would wait another 6 h after waking. A clock set back counts as
    /// due (never a wait of days).
    pub fn due(&self, now: SystemTime, auto: bool, paused: bool) -> bool {
        if !auto || paused || self.busy() || self.applying {
            return false;
        }
        let every = if self.retry_soon {
            RETRY_SOON
        } else {
            INTERVAL
        };
        match self.last_check {
            None => now.duration_since(self.started).unwrap_or(FIRST_CHECK) >= FIRST_CHECK,
            Some(t) => now.duration_since(t).unwrap_or(every) >= every,
        }
    }

    /// Whether a nudge (the computer woke up, the connection came back) should check now: as
    /// [`Core::due`], but already when the last check is [`NUDGE_GAP`] old, so a laptop opened
    /// after an hour of sleep looks at once and a flapping network checks at most every 10 min.
    pub fn due_on_nudge(&self, now: SystemTime, auto: bool, paused: bool) -> bool {
        if !auto || paused || self.busy() || self.applying {
            return false;
        }
        match self.last_check {
            None => self.due(now, auto, paused),
            Some(t) => now.duration_since(t).unwrap_or(NUDGE_GAP) >= NUDGE_GAP,
        }
    }

    /// A check or a download runs: nothing else starts.
    pub fn busy(&self) -> bool {
        matches!(
            self.phase,
            Phase::Checking
                | Phase::Downloading(_)
                | Phase::WaitingForNetwork(_)
                | Phase::Verifying
        )
    }

    /// The package is on its way (bytes or a wait for the network), not checked yet.
    fn downloading(&self) -> bool {
        matches!(
            self.phase,
            Phase::Downloading(_) | Phase::WaitingForNetwork(_)
        )
    }

    /// Starts a check (automatic or "Check now"). `false` when one is running (a download
    /// included: one at a time) or an update is being applied.
    pub fn begin(&mut self, now: SystemTime) -> bool {
        self.begin_as(now, false)
    }

    /// [`Core::begin`] for a check the user asked for: if it fails, About says so. `false` too
    /// when an update is ready already: "Restart to update" is what the button offers then.
    /// While a check or download runs nothing new starts; the running one is the user's from
    /// then on, so its failure is shown too.
    pub fn begin_by_hand(&mut self, now: SystemTime) -> bool {
        self.begin_as(now, true)
    }

    fn begin_as(&mut self, now: SystemTime, by_hand: bool) -> bool {
        if self.busy() && by_hand && !self.by_hand {
            tracing::info!(
                "update: Check now while a check or download runs; it goes on, nothing new starts"
            );
            self.by_hand = true;
        }
        if self.busy() || self.applying || (by_hand && self.ready.is_some()) {
            return false;
        }
        self.last_check = Some(now);
        self.phase = Phase::Checking;
        self.generation += 1;
        self.by_hand = by_hand;
        self.failed_by_hand = false;
        self.failure = None;
        self.damaged = false;
        self.retry_soon = false;
        true
    }

    /// The run the latest [`Core::begin`] started; its events carry it to [`Core::event_for`].
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Whether the last check failed or timed out after the user started it (not an automatic
    /// one, not a failed download).
    pub fn check_failed_by_hand(&self) -> bool {
        self.phase == Phase::Failed && self.failed_by_hand
    }

    /// What failed, while the phase is [`Phase::Failed`].
    pub fn failure(&self) -> Option<&Failure> {
        self.failure
            .as_ref()
            .filter(|_| self.phase == Phase::Failed)
    }

    /// Whether the failure is shown (Settings' line, and "Update failed" in the top bar for a
    /// download or apply): an apply always (the user clicked), a download or check only when the
    /// user started the run or clicked "Check now" while it ran. An automatic run that fails is
    /// logged and nothing more; the next check tries again. Checks that keep failing
    /// ([`Core::checks_keep_failing`]) are said in Settings too.
    pub fn failure_shown(&self) -> bool {
        match self.failure() {
            Some(Failure::Apply) => true,
            Some(Failure::Download(_)) => self.by_hand,
            Some(Failure::Check) => self.failed_by_hand || self.checks_keep_failing(),
            None => false,
        }
    }

    /// The running download was damaged and started over.
    pub fn damaged(&self) -> bool {
        self.damaged && self.busy()
    }

    /// Whether the checks keep failing: [`FAILING_AFTER`] in a row, the last one still the state.
    /// Settings says so then, whoever started the check.
    pub fn checks_keep_failing(&self) -> bool {
        self.check_failures >= FAILING_AFTER && self.phase == Phase::Failed
    }

    /// [`Core::event`] for an event of run `generation`; one of an earlier run (an abandoned
    /// check answering late) is dropped. `false` when dropped.
    pub fn event_for(&mut self, generation: u64, e: Event) -> bool {
        if generation != self.generation {
            tracing::debug!(?e, "update: dropped an event of an earlier run");
            return false;
        }
        self.event(e);
        true
    }

    /// Applies what a background step reported.
    pub fn event(&mut self, e: Event) {
        self.failed_by_hand = false;
        match e {
            Event::Checked(Ok(Some(found))) => {
                self.check_failures = 0;
                tracing::info!(version = %found.version, downgrade = found.downgrade, "update: found, downloading");
                self.phase = Phase::Downloading(Transfer::default());
                self.damaged = false;
                self.downloading_version = Some(found.version.clone());
            }
            Event::Checked(Ok(None)) => {
                self.check_failures = 0;
                tracing::info!("update: up to date");
                self.phase = self.resting(Phase::UpToDate);
            }
            Event::Checked(Err(err)) => {
                self.check_failures += 1;
                tracing::warn!(error = %err, in_a_row = self.check_failures, "update check failed");
                if self.check_failures == FAILING_AFTER {
                    tracing::warn!(
                        "update checks keep failing: Settings now says so (a 403 means GitHub refused this address for too many requests)"
                    );
                }
                self.phase = self.resting(Phase::Failed);
                self.failed_by_hand = self.by_hand;
                self.failure = Some(Failure::Check);
            }
            Event::Progress(t) => {
                if self.downloading() {
                    self.phase = Phase::Downloading(t);
                }
            }
            Event::Waiting(t) => {
                if self.downloading() {
                    self.phase = Phase::WaitingForNetwork(t);
                }
            }
            Event::Damaged => {
                if self.downloading() {
                    self.damaged = true;
                }
            }
            Event::Verifying => {
                if self.downloading() {
                    self.phase = Phase::Verifying;
                }
            }
            Event::Downloaded(found, Ok(())) => {
                tracing::info!(version = %found.version, "update: downloaded and checked, ready to apply");
                self.phase = Phase::Ready(found.version.clone());
                self.ready = Some(found);
                self.damaged = false;
            }
            Event::Downloaded(found, Err(trouble)) => {
                tracing::warn!(?trouble, version = %found.version, "update download failed");
                self.phase = self.resting(Phase::Failed);
                self.failure = Some(Failure::Download(trouble));
                self.damaged = false;
                self.retry_soon = true;
            }
        }
    }

    /// Where the phase settles after a step that found nothing to do or failed: an update that is
    /// ready stays ready (a refresh of the feed does not take it away), else `otherwise`.
    fn resting(&self, otherwise: Phase) -> Phase {
        match &self.ready {
            Some(f) => Phase::Ready(f.version.clone()),
            None => otherwise,
        }
    }

    /// An update downloaded by an earlier run: ready at once.
    pub fn restore_pending(&mut self, found: Found) {
        self.phase = Phase::Ready(found.version.clone());
        self.ready = Some(found);
    }

    /// The version Settings names: the ready one, else the one downloading.
    pub fn version(&self) -> Option<&str> {
        self.ready
            .as_ref()
            .map(|f| f.version.as_str())
            .or(self.downloading_version.as_deref())
    }

    pub fn ready(&self) -> Option<&Found> {
        self.ready.as_ref()
    }

    /// The ready update, handed out once, to apply on "Restart to update" or on quit.
    pub fn take_for_apply(&mut self) -> Option<Found> {
        if self.applying {
            return None;
        }
        let found = self.ready.clone()?;
        tracing::info!(version = %found.version, "update: handing over to the updater");
        self.applying = true;
        Some(found)
    }

    /// The updater could not be started: keep running this version and try again later.
    pub fn apply_failed(&mut self, err: &str) {
        tracing::warn!(error = %err, "could not start the update");
        self.applying = false;
        self.ready = None;
        self.failed_by_hand = false;
        self.failure = Some(Failure::Apply);
        self.phase = Phase::Failed;
    }
}

/// Whether the computer slept between two timer ticks `tick` apart: the wall clock moved on
/// [`SLEPT_AFTER`] more than the tick (a monotonic timer stands still during a sleep).
pub fn slept(last_tick: SystemTime, now: SystemTime, tick: Duration) -> bool {
    now.duration_since(last_tick)
        .is_ok_and(|gone| gone >= tick + SLEPT_AFTER)
}

/// `a` is a newer version than `b` (semantic versioning, pre-releases included: `1.0.0-beta.2` is
/// older than `1.0.0-beta.10` and than `1.0.0`). When one cannot be read, any difference counts.
pub(crate) fn is_newer(a: &str, b: &str) -> bool {
    use std::cmp::Ordering;
    fn parse(v: &str) -> Option<([u64; 3], Option<Vec<&str>>)> {
        let v = v.trim().trim_start_matches('v');
        let v = v.split('+').next()?;
        let (core, pre) = match v.split_once('-') {
            Some((c, p)) => (c, Some(p.split('.').collect())),
            None => (v, None),
        };
        let mut nums = [0u64; 3];
        for (n, part) in core.split('.').enumerate() {
            *nums.get_mut(n)? = part.parse().ok()?;
        }
        Some((nums, pre))
    }
    let (Some((an, ap)), Some((bn, bp))) = (parse(a), parse(b)) else {
        return a != b;
    };
    let order = an.cmp(&bn).then_with(|| match (ap, bp) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(ap), Some(bp)) => {
            let ident = |x: &str, y: &str| match (x.parse::<u64>(), y.parse::<u64>()) {
                (Ok(x), Ok(y)) => x.cmp(&y),
                (Ok(_), Err(_)) => Ordering::Less,
                (Err(_), Ok(_)) => Ordering::Greater,
                (Err(_), Err(_)) => x.cmp(y),
            };
            ap.iter()
                .zip(&bp)
                .map(|(x, y)| ident(x, y))
                .find(|o| o.is_ne())
                .unwrap_or_else(|| ap.len().cmp(&bp.len()))
        }
    });
    order == Ordering::Greater
}

/// Versions that need no download: the one the user went back from (and anything older), and the
/// update that is downloaded already.
#[derive(Debug, Clone, Default)]
pub struct Known {
    pub skip: Option<String>,
    pub ready: Option<String>,
}

impl Known {
    /// Whether `version` is worth downloading: newer than every known one.
    pub fn wanted(&self, version: &str) -> bool {
        [&self.skip, &self.ready]
            .into_iter()
            .flatten()
            .all(|known| is_newer(version, known))
    }
}

/// `job` on a thread of its own, given up after `limit`. The abandoned call runs on until the
/// network gives up; its answer goes nowhere.
fn within<T: Send + 'static>(
    name: &str,
    limit: Duration,
    job: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = channel();
    let spawned = std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let _ = tx.send(job());
        });
    if let Err(e) = spawned {
        return Err(format!("could not start the {name}: {e}"));
    }
    match rx.recv_timeout(limit) {
        Ok(answer) => answer,
        Err(RecvTimeoutError::Timeout) => {
            tracing::warn!(seconds = limit.as_secs_f32(), "{name} timed out");
            Err("timed out".into())
        }
        Err(RecvTimeoutError::Disconnected) => Err(format!("the {name} stopped unexpectedly")),
    }
}

/// `source.check(beta)`, given up after `limit`.
fn check_within(
    source: Arc<dyn Source>,
    beta: bool,
    limit: Duration,
) -> Result<Option<Found>, String> {
    within("update-check", limit, move || source.check(beta))
}

/// Check, then download what was found. Blocking; reports every step through `send`. The check
/// is bounded by [`CHECK_TIMEOUT`]; the download runs until the package is ready or cannot come.
pub fn run_cycle(source: Arc<dyn Source>, beta: bool, known: &Known, send: &dyn Fn(Event)) {
    run_cycle_within(source, beta, known, CHECK_TIMEOUT, send);
}

fn run_cycle_within(
    source: Arc<dyn Source>,
    beta: bool,
    known: &Known,
    limit: Duration,
    send: &dyn Fn(Event),
) {
    let checked = check_within(source.clone(), beta, limit).map(|found| {
        found.filter(|f| {
            let wanted = known.wanted(&f.version);
            if !wanted {
                tracing::info!(version = %f.version, ?known, "update: not wanted, nothing to download");
            }
            wanted
        })
    });
    let next = match &checked {
        Ok(Some(found)) => Some(found.clone()),
        _ => None,
    };
    send(Event::Checked(checked));
    if let Some(found) = next {
        download(source, found, send);
    }
}

/// Finds and downloads the full package of `version` (after a crash loop, on the user's click).
pub fn run_rollback(source: Arc<dyn Source>, version: &str, send: &dyn Fn(Event)) {
    run_rollback_within(source, version, CHECK_TIMEOUT, send);
}

fn run_rollback_within(
    source: Arc<dyn Source>,
    version: &str,
    limit: Duration,
    send: &dyn Fn(Event),
) {
    let wanted = version.to_string();
    let looked = within("update-find", limit, {
        let source = source.clone();
        move || source.find_version(&wanted)
    });
    let found = match looked {
        Ok(Some(f)) => f,
        Ok(None) => {
            send(Event::Checked(Err(format!(
                "version {version} is no longer on the feed"
            ))));
            return;
        }
        Err(e) => {
            send(Event::Checked(Err(e)));
            return;
        }
    };
    send(Event::Checked(Ok(Some(found.clone()))));
    download(source, found, send);
}

/// What the download thread reports to the one waiting for it.
enum Step {
    Report(Report),
    Done(Result<(), Trouble>),
}

/// `source.download` on a thread of its own; this thread turns its byte counts into [`Event`]s
/// for the window: at most 4 a second ([`progress::UI_EVERY`]), with the speed and the time
/// left, `Waiting` once no bytes came for [`progress::NETWORK_WAIT`], and an INFO line every
/// 10 %. It waits for the download however long it takes: the source gives up on its own.
fn download(source: Arc<dyn Source>, found: Found, send: &dyn Fn(Event)) {
    let (tx, rx) = channel();
    let job = found.clone();
    let spawned = std::thread::Builder::new()
        .name("update-download".into())
        .spawn(move || {
            let r = source.download(&job, &|rep| {
                let _ = tx.send(Step::Report(rep));
            });
            let _ = tx.send(Step::Done(r));
        });
    if let Err(e) = spawned {
        send(Event::Downloaded(
            found,
            Err(Trouble::Other(format!("could not start the download: {e}"))),
        ));
        return;
    }
    let mut meter = Meter::new(Instant::now());
    let mut shown: Option<Event> = None;
    let mut verifying = false;
    let mut logged_tenth: Option<u8> = None;
    let ended = loop {
        let step = rx.recv_timeout(progress::UI_EVERY);
        let now = Instant::now();
        match step {
            Ok(Step::Report(Report::Bytes { done, total })) => meter.bytes(now, done, total),
            Ok(Step::Report(Report::NoNetwork)) => meter.no_network(),
            Ok(Step::Report(Report::Damaged)) => send(Event::Damaged),
            Ok(Step::Report(Report::Verifying)) => {
                verifying = true;
                send(Event::Verifying);
            }
            Ok(Step::Done(r)) => break r,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                break Err(Trouble::Other("the download stopped unexpectedly".into()));
            }
        }
        if verifying || !meter.due(now) {
            continue;
        }
        let t = meter.transfer(now);
        let waiting = meter.waiting(now);
        let was_waiting = matches!(shown, Some(Event::Waiting(_)));
        if waiting && !was_waiting {
            tracing::info!(version = %found.version, done = t.done, total = t.total, "update download: waiting for the network");
        } else if was_waiting && !waiting {
            tracing::info!(version = %found.version, done = t.done, "update download: bytes are coming again");
        }
        let tenth = t.percent() / 10;
        match logged_tenth {
            None => logged_tenth = Some(tenth),
            Some(last) if tenth > last => {
                logged_tenth = Some(tenth);
                tracing::info!(
                    version = %found.version,
                    done = t.done,
                    total = t.total,
                    per_sec = t.per_sec,
                    "update download: {} %",
                    u32::from(tenth) * 10
                );
            }
            Some(_) => {}
        }
        let e = if waiting {
            Event::Waiting(t)
        } else {
            Event::Progress(t)
        };
        if shown.as_ref() != Some(&e) {
            send(e.clone());
            shown = Some(e);
        }
    };
    send(Event::Downloaded(found, ended));
}

#[cfg(test)]
pub mod fake {
    use super::*;
    use std::sync::Mutex;

    /// A source with canned answers that records every call.
    #[derive(Default)]
    pub struct FakeSource {
        pub latest: Mutex<Option<String>>,
        pub fail_check: Mutex<bool>,
        /// `check` sleeps this long before it answers, as a connect that never completes.
        pub hang_check: Mutex<Option<Duration>>,
        /// `find_version` sleeps this long before it answers.
        pub hang_find: Mutex<Option<Duration>>,
        /// `download` loses the network halfway and gets it back after this long.
        pub quiet_download: Mutex<Option<Duration>>,
        /// `download` reports 10 to 100 % with this pause before each report.
        pub drip_download: Mutex<Option<Duration>>,
        /// `download` is damaged once and starts over.
        pub damaged_once: Mutex<bool>,
        pub fail_download: Mutex<bool>,
        pub fail_apply: Mutex<bool>,
        pub pending: Mutex<Option<String>>,
        pub versions: Mutex<Vec<String>>,
        pub calls: Mutex<Vec<String>>,
    }

    impl FakeSource {
        pub fn with_latest(v: &str) -> FakeSource {
            let s = FakeSource::default();
            *s.latest.lock().unwrap() = Some(v.into());
            s
        }

        pub fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }

        fn log(&self, c: String) {
            self.calls.lock().unwrap().push(c);
        }
    }

    impl Source for FakeSource {
        fn check(&self, beta: bool) -> Result<Option<Found>, String> {
            self.log(format!("check beta={beta}"));
            let hang = *self.hang_check.lock().unwrap();
            if let Some(d) = hang {
                std::thread::sleep(d);
            }
            if *self.fail_check.lock().unwrap() {
                return Err("offline".into());
            }
            Ok(self.latest.lock().unwrap().clone().map(Found::new))
        }

        fn download(&self, found: &Found, report: &(dyn Fn(Report) + Sync)) -> Result<(), Trouble> {
            self.log(format!("download {}", found.version));
            let bytes = |percent: u64| Report::Bytes {
                done: percent * 1000,
                total: 100_000,
            };
            let drip = *self.drip_download.lock().unwrap();
            if let Some(d) = drip {
                for p in (10..=100).step_by(10) {
                    std::thread::sleep(d);
                    report(bytes(p));
                }
                return Ok(());
            }
            report(bytes(0));
            if *self.damaged_once.lock().unwrap() {
                report(bytes(40));
                report(Report::Damaged);
                report(bytes(0));
            }
            report(bytes(50));
            let quiet = *self.quiet_download.lock().unwrap();
            if let Some(d) = quiet {
                report(Report::NoNetwork);
                std::thread::sleep(d);
            }
            if *self.fail_download.lock().unwrap() {
                return Err(Trouble::Damaged);
            }
            report(bytes(100));
            report(Report::Verifying);
            Ok(())
        }

        fn apply_on_exit(&self, found: &Found, restart: bool) -> Result<(), String> {
            self.log(format!("apply {} restart={restart}", found.version));
            if *self.fail_apply.lock().unwrap() {
                return Err("no updater".into());
            }
            Ok(())
        }

        fn find_version(&self, version: &str) -> Result<Option<Found>, String> {
            self.log(format!("find {version}"));
            let hang = *self.hang_find.lock().unwrap();
            if let Some(d) = hang {
                std::thread::sleep(d);
            }
            Ok(self
                .versions
                .lock()
                .unwrap()
                .iter()
                .any(|v| v == version)
                .then(|| Found {
                    downgrade: true,
                    ..Found::new(version)
                }))
        }

        fn pending(&self) -> Option<Found> {
            self.pending.lock().unwrap().clone().map(Found::new)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeSource;
    use super::*;
    use std::cell::RefCell;

    fn collect(f: impl FnOnce(&dyn Fn(Event))) -> Vec<Event> {
        let out = RefCell::new(vec![]);
        f(&|e: Event| out.borrow_mut().push(e));
        out.into_inner()
    }

    fn drive(core: &mut Core, events: Vec<Event>) {
        for e in events {
            core.event(e);
        }
    }

    #[test]
    fn the_first_check_is_45_seconds_after_the_start_then_every_hour() {
        let t0 = SystemTime::now();
        let mut c = Core::new(t0);
        assert!(!c.due(t0, true, false));
        assert!(!c.due(t0 + Duration::from_secs(44), true, false));
        assert!(c.due(t0 + FIRST_CHECK, true, false));
        let t1 = t0 + Duration::from_secs(60);
        assert!(c.begin(t1));
        c.event(Event::Checked(Ok(None)));
        assert_eq!(c.phase, Phase::UpToDate);
        assert_eq!(INTERVAL, Duration::from_secs(3600));
        assert!(!c.due(t1 + Duration::from_secs(1800), true, false));
        assert!(!c.due(t1 + INTERVAL - Duration::from_secs(1), true, false));
        assert!(c.due(t1 + INTERVAL, true, false));
    }

    #[test]
    fn the_schedule_follows_the_wall_clock_across_a_sleep() {
        // A laptop closed for 7 h: the clock moved on while a monotonic timer stood still.
        let t0 = SystemTime::now();
        let mut c = Core::new(t0);
        assert!(c.begin(t0));
        c.event(Event::Checked(Ok(None)));
        let woke = t0 + Duration::from_secs(7 * 60 * 60);
        assert!(c.due(woke, true, false), "7 h passed on the clock");
        // A clock set back before the last check never waits days for the next one.
        assert!(c.due(t0 - Duration::from_secs(3600), true, false));
        let fresh = Core::new(t0);
        assert!(fresh.due(t0 - Duration::from_secs(3600), true, false));
    }

    #[test]
    fn nothing_is_due_when_off_paused_busy_or_ready() {
        let t0 = SystemTime::now();
        let later = t0 + INTERVAL;
        let mut c = Core::new(t0);
        assert!(!c.due(later, false, false), "automatic updates off");
        assert!(!c.due(later, true, true), "paused by the crash-loop guard");
        assert!(c.begin(t0));
        assert!(!c.due(later, true, false), "a check is running");
        assert!(!c.begin(t0), "one at a time");
        c.event(Event::Checked(Ok(Some(Found::new("9.0.0")))));
        assert_eq!(c.phase, Phase::Downloading(Transfer::default()));
        assert!(!c.due(later + INTERVAL, true, false), "downloading");
        c.event(Event::Downloaded(Found::new("9.0.0"), Ok(())));
        assert!(
            c.due(later + INTERVAL, true, false),
            "ready: a newer release may still replace it"
        );
        assert!(
            !c.begin_by_hand(later),
            "Check now has nothing to do: Restart to update is what is offered"
        );
        assert!(c.begin(later), "the schedule's own check goes on");
    }

    #[test]
    fn a_newer_release_replaces_the_ready_update_and_a_failed_refresh_keeps_it() {
        let t0 = SystemTime::now();
        let mut c = Core::new(t0);
        c.restore_pending(Found::new("9.1.0"));
        assert!(c.due(t0 + INTERVAL, true, false));

        // Nothing newer, or no answer: the ready update stays ready.
        assert!(c.begin(t0));
        c.event(Event::Checked(Ok(None)));
        assert_eq!(c.phase, Phase::Ready("9.1.0".into()));
        assert!(c.begin(t0));
        c.event(Event::Checked(Err("offline".into())));
        assert_eq!(c.phase, Phase::Ready("9.1.0".into()));
        assert_eq!(c.ready(), Some(&Found::new("9.1.0")));

        // A newer one is downloaded; if that fails the old one is still there.
        assert!(c.begin(t0));
        c.event(Event::Checked(Ok(Some(Found::new("9.2.0")))));
        assert_eq!(c.phase, Phase::Downloading(Transfer::default()));
        assert_eq!(
            c.ready(),
            Some(&Found::new("9.1.0")),
            "until it has arrived"
        );
        c.event(Event::Downloaded(
            Found::new("9.2.0"),
            Err(Trouble::Network),
        ));
        assert_eq!(c.phase, Phase::Ready("9.1.0".into()));
        assert!(c.begin(t0));
        c.event(Event::Checked(Ok(Some(Found::new("9.2.0")))));
        c.event(Event::Downloaded(Found::new("9.2.0"), Ok(())));
        assert_eq!(c.phase, Phase::Ready("9.2.0".into()));
        assert_eq!(c.take_for_apply(), Some(Found::new("9.2.0")));
    }

    #[test]
    fn the_update_that_is_ready_is_not_downloaded_again() {
        let src = Arc::new(FakeSource::with_latest("9.1.0"));
        let known = Known {
            ready: Some("9.1.0".into()),
            ..Known::default()
        };
        let events = collect(|send| run_cycle(src.clone(), false, &known, send));
        assert_eq!(events, [Event::Checked(Ok(None))]);
        assert_eq!(src.calls(), ["check beta=false"]);
        *src.latest.lock().unwrap() = Some("9.2.0".into());
        let events = collect(|send| run_cycle(src.clone(), false, &known, send));
        assert_eq!(
            events.last(),
            Some(&Event::Downloaded(Found::new("9.2.0"), Ok(())))
        );
    }

    #[test]
    fn a_cycle_checks_downloads_with_progress_and_ends_ready() {
        let src = Arc::new(FakeSource::with_latest("9.1.0"));
        let events = collect(|send| run_cycle(src.clone(), false, &Known::default(), send));
        assert_eq!(
            events.first(),
            Some(&Event::Checked(Ok(Some(Found::new("9.1.0")))))
        );
        assert_eq!(
            events.last(),
            Some(&Event::Downloaded(Found::new("9.1.0"), Ok(())))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::Progress(t) if t.total == 100_000)),
            "the bytes and the size are shown: {events:?}"
        );
        assert!(events.contains(&Event::Verifying));
        assert_eq!(src.calls(), ["check beta=false", "download 9.1.0"]);
        let mut c = Core::new(SystemTime::now());
        assert!(c.begin(SystemTime::now()));
        for e in events {
            c.event(e);
        }
        assert_eq!(c.phase, Phase::Ready("9.1.0".into()));
        assert_eq!(c.ready(), Some(&Found::new("9.1.0")));
    }

    #[test]
    fn the_phase_follows_the_download_through_a_network_wait_and_the_check() {
        let mut c = Core::new(SystemTime::now());
        assert!(c.begin(SystemTime::now()));
        c.event(Event::Checked(Ok(Some(Found::new("9.1.0")))));
        let t = |done| Transfer {
            done,
            total: 88,
            ..Transfer::default()
        };
        c.event(Event::Progress(t(10)));
        assert_eq!(c.phase, Phase::Downloading(t(10)));
        c.event(Event::Waiting(t(10)));
        assert_eq!(c.phase, Phase::WaitingForNetwork(t(10)));
        assert!(c.busy(), "a wait is still the download");
        c.event(Event::Progress(t(40)));
        assert_eq!(c.phase, Phase::Downloading(t(40)), "back when bytes come");
        assert!(!c.damaged());
        c.event(Event::Damaged);
        assert!(c.damaged(), "\"The download was damaged; trying again\"");
        c.event(Event::Verifying);
        assert_eq!(c.phase, Phase::Verifying);
        assert!(c.busy());
        c.event(Event::Progress(t(88)));
        assert_eq!(c.phase, Phase::Verifying, "no step back once checking");
        c.event(Event::Downloaded(Found::new("9.1.0"), Ok(())));
        assert_eq!(c.phase, Phase::Ready("9.1.0".into()));
        assert!(!c.damaged());
    }

    #[test]
    fn a_check_during_a_download_starts_nothing_and_check_now_makes_its_failure_shown() {
        let t0 = SystemTime::now();
        let mut c = Core::new(t0);
        assert!(c.begin(t0), "the automatic check");
        let run = c.generation();
        c.event(Event::Checked(Ok(Some(Found::new("9.1.0")))));
        assert!(!c.begin(t0), "the schedule again: one download at a time");
        assert!(!c.due(t0 + INTERVAL, true, false));
        assert!(!c.begin_by_hand(t0), "Check now: the same");
        assert_eq!(c.generation(), run, "the running download is the one");
        assert_eq!(c.phase, Phase::Downloading(Transfer::default()));
        c.event(Event::Downloaded(
            Found::new("9.1.0"),
            Err(Trouble::Network),
        ));
        assert_eq!(c.failure(), Some(&Failure::Download(Trouble::Network)));
        assert!(c.failure_shown(), "the user asked while it ran");
    }

    #[test]
    fn an_automatic_download_that_fails_stays_quiet_and_is_tried_again_soon() {
        let t0 = SystemTime::now();
        let mut c = Core::new(t0);
        assert!(c.begin(t0));
        c.event(Event::Checked(Ok(Some(Found::new("9.1.0")))));
        c.event(Event::Downloaded(
            Found::new("9.1.0"),
            Err(Trouble::Network),
        ));
        assert_eq!(c.phase, Phase::Failed);
        assert!(!c.failure_shown(), "log only");
        assert!(!c.due(t0 + RETRY_SOON - Duration::from_secs(1), true, false));
        assert!(
            c.due(t0 + RETRY_SOON, true, false),
            "goes on from the bytes kept"
        );
        assert!(c.begin(t0 + RETRY_SOON));
        c.event(Event::Checked(Ok(None)));
        assert!(
            !c.due(t0 + RETRY_SOON + RETRY_SOON, true, false),
            "back to the hourly checks"
        );

        // The same failure of a check the user started says so.
        assert!(c.begin_by_hand(t0 + INTERVAL * 2));
        c.event(Event::Checked(Ok(Some(Found::new("9.1.0")))));
        c.event(Event::Downloaded(
            Found::new("9.1.0"),
            Err(Trouble::NoSpace),
        ));
        assert_eq!(c.failure(), Some(&Failure::Download(Trouble::NoSpace)));
        assert!(c.failure_shown());
    }

    #[test]
    fn a_wake_or_a_new_connection_checks_at_once_but_at_most_every_10_minutes() {
        let t0 = SystemTime::now();
        let mut c = Core::new(t0);
        assert!(
            !c.due_on_nudge(t0, true, false),
            "not before the first check"
        );
        assert!(c.begin(t0 + FIRST_CHECK));
        c.event(Event::Checked(Ok(None)));
        let t1 = t0 + FIRST_CHECK;
        assert!(!c.due_on_nudge(t1 + Duration::from_secs(9 * 60), true, false));
        assert!(c.due_on_nudge(t1 + NUDGE_GAP, true, false));
        assert!(
            !c.due(t1 + NUDGE_GAP, true, false),
            "the hourly one is not due yet"
        );
        assert!(!c.due_on_nudge(t1 + NUDGE_GAP, false, false), "updates off");
        assert!(!c.due_on_nudge(t1 + NUDGE_GAP, true, true), "paused");
        assert!(c.begin(t1 + NUDGE_GAP));
        assert!(!c.due_on_nudge(t1 + NUDGE_GAP * 2, true, false), "busy");
    }

    #[test]
    fn a_jump_of_the_wall_clock_between_ticks_is_a_sleep() {
        let t0 = SystemTime::now();
        let tick = Duration::from_secs(30);
        assert!(!slept(t0, t0 + tick, tick));
        assert!(
            !slept(t0, t0 + tick + Duration::from_secs(60), tick),
            "a slow tick"
        );
        assert!(slept(t0, t0 + tick + SLEPT_AFTER, tick));
        assert!(slept(t0, t0 + Duration::from_secs(8 * 3600), tick));
        assert!(
            !slept(t0, t0 - Duration::from_secs(3600), tick),
            "a clock set back"
        );
    }

    #[test]
    fn a_damaged_download_says_so_and_still_ends_ready() {
        let src = Arc::new(FakeSource::with_latest("9.1.0"));
        *src.damaged_once.lock().unwrap() = true;
        let events = collect(|send| run_cycle(src.clone(), false, &Known::default(), send));
        assert!(events.contains(&Event::Damaged));
        assert_eq!(
            events.last(),
            Some(&Event::Downloaded(Found::new("9.1.0"), Ok(())))
        );
    }

    #[test]
    fn up_to_date_downloads_nothing_and_beta_is_passed_on() {
        let src = Arc::new(FakeSource::default());
        let events = collect(|send| run_cycle(src.clone(), true, &Known::default(), send));
        assert_eq!(events, [Event::Checked(Ok(None))]);
        assert_eq!(src.calls(), ["check beta=true"]);
    }

    #[test]
    fn a_failed_check_or_download_keeps_this_version_and_retries_at_the_next_check() {
        let t0 = SystemTime::now();
        let src = Arc::new(FakeSource::with_latest("9.1.0"));
        *src.fail_download.lock().unwrap() = true;
        let mut c = Core::new(t0);
        assert!(c.begin(t0));
        drive(
            &mut c,
            collect(|send| run_cycle(src.clone(), false, &Known::default(), send)),
        );
        assert_eq!(c.phase, Phase::Failed);
        assert_eq!(c.ready(), None, "nothing half-downloaded is kept");
        assert!(c.due(t0 + INTERVAL, true, false), "tried again later");

        *src.fail_download.lock().unwrap() = false;
        *src.fail_check.lock().unwrap() = true;
        assert!(c.begin(t0 + INTERVAL));
        drive(
            &mut c,
            collect(|send| run_cycle(src.clone(), false, &Known::default(), send)),
        );
        assert_eq!(c.phase, Phase::Failed);
        assert!(c.begin(t0 + INTERVAL), "Check now may try again at once");
    }

    #[test]
    fn the_ready_update_is_applied_once_and_a_failed_apply_keeps_running() {
        let mut c = Core::new(SystemTime::now());
        assert_eq!(c.take_for_apply(), None, "nothing ready");
        c.restore_pending(Found::new("9.2.0"));
        assert_eq!(c.phase, Phase::Ready("9.2.0".into()));
        assert_eq!(c.take_for_apply(), Some(Found::new("9.2.0")));
        assert_eq!(c.take_for_apply(), None, "restart then quit: applied once");
        assert!(!c.begin(SystemTime::now()), "no checks while applying");

        let mut c = Core::new(SystemTime::now());
        c.restore_pending(Found::new("9.2.0"));
        assert!(c.take_for_apply().is_some());
        c.apply_failed("no updater");
        assert_eq!(c.phase, Phase::Failed);
        assert_eq!(c.take_for_apply(), None);
        assert!(c.begin(SystemTime::now()), "the next check starts over");
    }

    #[test]
    fn going_back_downloads_the_full_older_package() {
        let src = Arc::new(FakeSource::default());
        src.versions.lock().unwrap().push("1.0.0".into());
        let events = collect(|send| run_rollback(src.clone(), "1.0.0", send));
        let old = Found {
            downgrade: true,
            ..Found::new("1.0.0")
        };
        assert_eq!(events.first(), Some(&Event::Checked(Ok(Some(old.clone())))));
        assert_eq!(events.last(), Some(&Event::Downloaded(old, Ok(()))));
        let events = collect(|send| run_rollback(src.clone(), "0.9.0", send));
        assert!(matches!(events.as_slice(), [Event::Checked(Err(_))]));
    }

    /// A source whose check answers `latest` only after `hang`.
    fn hanging(hang_ms: u64, latest: &str) -> Arc<FakeSource> {
        let src = Arc::new(FakeSource::with_latest(latest));
        *src.hang_check.lock().unwrap() = Some(Duration::from_millis(hang_ms));
        src
    }

    #[test]
    fn a_check_with_no_answer_times_out_and_the_next_check_can_start() {
        let t0 = SystemTime::now();
        let src = hanging(400, "9.1.0");
        let mut c = Core::new(t0);
        assert!(c.begin(t0));
        let started = std::time::Instant::now();
        let events = collect(|send| {
            run_cycle_within(
                src.clone(),
                false,
                &Known::default(),
                Duration::from_millis(30),
                send,
            )
        });
        assert!(
            started.elapsed() < Duration::from_millis(300),
            "gave up long before the source answered"
        );
        assert_eq!(events, [Event::Checked(Err("timed out".into()))]);
        drive(&mut c, events);
        assert_eq!(c.phase, Phase::Failed);
        assert!(!c.busy());
        assert!(c.begin(t0), "Check now works again");
        assert_eq!(c.phase, Phase::Checking);

        // The abandoned check answers (an update!) and nothing is downloaded.
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(src.calls(), ["check beta=false"]);
    }

    #[test]
    fn a_check_that_answers_in_time_is_not_cut_short() {
        let src = hanging(20, "9.1.0");
        let events = collect(|send| {
            run_cycle_within(
                src.clone(),
                false,
                &Known::default(),
                Duration::from_secs(10),
                send,
            )
        });
        assert_eq!(
            events.first(),
            Some(&Event::Checked(Ok(Some(Found::new("9.1.0")))))
        );
        assert_eq!(src.calls(), ["check beta=false", "download 9.1.0"]);
    }

    #[test]
    fn a_download_that_loses_the_network_waits_for_it_and_is_not_abandoned() {
        let t0 = SystemTime::now();
        let src = Arc::new(FakeSource::with_latest("9.1.0"));
        // Longer than two ticks of the waiting cycle, so it sees the wait.
        *src.quiet_download.lock().unwrap() = Some(Duration::from_millis(800));
        let mut c = Core::new(t0);
        assert!(c.begin(t0));
        let events = collect(|send| {
            run_cycle_within(
                src.clone(),
                false,
                &Known::default(),
                Duration::from_secs(10),
                send,
            )
        });
        let waited = events
            .iter()
            .position(|e| matches!(e, Event::Waiting(t) if t.done == 50_000))
            .expect("Waiting for the network, with the bytes so far");
        assert!(
            events[..waited]
                .iter()
                .any(|e| matches!(e, Event::Progress(_))),
            "it was moving before: {events:?}"
        );
        assert_eq!(
            events.last(),
            Some(&Event::Downloaded(Found::new("9.1.0"), Ok(()))),
            "the same download went on"
        );
        assert_eq!(src.calls(), ["check beta=false", "download 9.1.0"]);
        let mut phases = vec![];
        for e in events {
            c.event(e);
            phases.push(c.phase.clone());
        }
        assert!(
            phases
                .iter()
                .any(|p| matches!(p, Phase::WaitingForNetwork(_)))
        );
        assert_eq!(c.phase, Phase::Ready("9.1.0".into()));
    }

    #[test]
    fn a_slow_download_reaches_the_window_at_most_four_times_a_second() {
        let src = Arc::new(FakeSource::with_latest("9.1.0"));
        // 10 reports 30 ms apart: 300 ms in all.
        *src.drip_download.lock().unwrap() = Some(Duration::from_millis(30));
        let events = collect(|send| run_cycle(src.clone(), false, &Known::default(), send));
        let shown = events
            .iter()
            .filter(|e| matches!(e, Event::Progress(_) | Event::Waiting(_)))
            .count();
        assert!((1..10).contains(&shown), "{shown} updates for 10 reports");
        assert_eq!(
            events.last(),
            Some(&Event::Downloaded(Found::new("9.1.0"), Ok(())))
        );
    }

    #[test]
    fn going_back_gives_up_on_a_feed_that_does_not_answer() {
        let src = Arc::new(FakeSource::default());
        src.versions.lock().unwrap().push("1.0.0".into());
        *src.hang_find.lock().unwrap() = Some(Duration::from_millis(400));
        let events = collect(|send| {
            run_rollback_within(src.clone(), "1.0.0", Duration::from_millis(30), send)
        });
        assert_eq!(events, [Event::Checked(Err("timed out".into()))]);
    }

    #[test]
    fn a_late_event_of_an_abandoned_check_is_ignored() {
        let t0 = SystemTime::now();
        let mut c = Core::new(t0);
        assert!(c.begin_by_hand(t0));
        let old = c.generation();
        assert!(c.event_for(old, Event::Checked(Err("timed out".into()))));
        assert_eq!(c.phase, Phase::Failed);

        assert!(c.begin_by_hand(t0));
        assert_ne!(c.generation(), old);
        assert!(!c.event_for(old, Event::Checked(Ok(Some(Found::new("9.9.9"))))));
        assert!(!c.event_for(old, Event::Checked(Err("late".into()))));
        assert_eq!(c.phase, Phase::Checking, "the new check is untouched");
        assert!(c.event_for(c.generation(), Event::Checked(Ok(None))));
        assert_eq!(c.phase, Phase::UpToDate);
    }

    #[test]
    fn checks_that_keep_failing_are_reported_and_an_answer_ends_it() {
        let t0 = SystemTime::now();
        let mut c = Core::new(t0);
        for n in 1..=FAILING_AFTER {
            assert!(!c.checks_keep_failing(), "{n} in a row is a bad moment");
            assert!(c.begin(t0));
            c.event(Event::Checked(Err("403".into())));
            assert_eq!(c.phase, Phase::Failed);
        }
        assert!(
            c.checks_keep_failing(),
            "automatic checks too, not only by hand"
        );
        assert!(!c.check_failed_by_hand());
        // One that gets an answer starts the count over.
        assert!(c.begin(t0));
        c.event(Event::Checked(Ok(None)));
        assert!(!c.checks_keep_failing());
        for _ in 0..FAILING_AFTER - 1 {
            assert!(c.begin(t0));
            c.event(Event::Checked(Err("403".into())));
        }
        assert!(!c.checks_keep_failing(), "the count started over");
    }

    #[test]
    fn only_a_check_the_user_started_reports_its_failure() {
        let t0 = SystemTime::now();
        let mut c = Core::new(t0);
        assert!(c.begin(t0));
        c.event(Event::Checked(Err("timed out".into())));
        assert_eq!(c.phase, Phase::Failed);
        assert!(!c.check_failed_by_hand(), "an automatic check stays silent");

        assert!(c.begin_by_hand(t0));
        assert!(!c.check_failed_by_hand(), "not while it is running");
        c.event(Event::Checked(Err("offline".into())));
        assert!(c.check_failed_by_hand());

        assert!(c.begin_by_hand(t0));
        assert!(!c.check_failed_by_hand(), "a new check clears it");
        c.event(Event::Checked(Ok(Some(Found::new("9.1.0")))));
        c.event(Event::Downloaded(
            Found::new("9.1.0"),
            Err(Trouble::Damaged),
        ));
        assert_eq!(c.phase, Phase::Failed);
        assert!(
            !c.check_failed_by_hand(),
            "a failed download is not a failed check"
        );
    }

    #[test]
    fn versions_compare_like_semver() {
        assert!(is_newer("0.2.23", "0.2.22"));
        assert!(!is_newer("0.2.22", "0.2.22"));
        assert!(!is_newer("0.2.9", "0.2.10"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(
            is_newer("1.0.0", "1.0.0-beta.3"),
            "a release beats its betas"
        );
        assert!(is_newer("1.0.0-beta.10", "1.0.0-beta.2"));
        assert!(!is_newer("1.0.0-beta.2", "1.0.0-beta.10"));
        assert!(is_newer("1.0.0-beta.2", "1.0.0-alpha.9"));
        assert!(is_newer("1.0.0-beta.2.1", "1.0.0-beta.2"));
        assert!(is_newer("v1.1.0", "1.0.0+build5"));
        assert!(
            is_newer("garbage", "1.0.0"),
            "unreadable: any difference counts"
        );
        assert!(!is_newer("garbage", "garbage"));
    }

    #[test]
    fn a_version_gone_back_from_is_not_downloaded_again() {
        let src = Arc::new(FakeSource::with_latest("0.2.23"));
        let known = Known {
            skip: Some("0.2.23".into()),
            ..Known::default()
        };
        let events = collect(|send| run_cycle(src.clone(), false, &known, send));
        assert_eq!(
            events,
            [Event::Checked(Ok(None))],
            "up to date, nothing fetched"
        );
        assert_eq!(src.calls(), ["check beta=false"]);

        // Anything older than it is skipped too; a newer release is wanted.
        assert!(!known.wanted("0.2.22"));
        assert!(known.wanted("0.2.24"));
        *src.latest.lock().unwrap() = Some("0.2.24".into());
        let events = collect(|send| run_cycle(src.clone(), false, &known, send));
        assert_eq!(
            events.last(),
            Some(&Event::Downloaded(Found::new("0.2.24"), Ok(())))
        );
    }

    #[test]
    fn only_https_github_feeds_are_used() {
        assert_eq!(checked_feed_url(REPO_URL), Ok(REPO_URL));
        assert!(checked_feed_url("http://github.com/a/b").is_err());
        assert!(checked_feed_url("https://github.com.evil.invalid/a/b").is_err());
        assert!(checked_feed_url("https://example.invalid/releases").is_err());
        assert!(checked_feed_url("file:///tmp/releases").is_err());
    }
}
