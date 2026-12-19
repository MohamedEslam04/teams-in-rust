# updater

## Overview
Self-update plumbing for Velopack installs: the update state machine and `Source` trait (`mod.rs`), the decision to apply an update at the start (`at_start.rs`), data backup on version change (`backup.rs`), crash-loop guard (`guard.rs`), the real Velopack/GitHub source (`installed.rs`), the choice of which release feed an update check reads (`feed.rs`), the download's progress numbers (`progress.rs`), the download's retry rules (`fetch.rs`) and the `--self-check` smoke test (`self_check.rs`).

Files:
- `mod.rs`: Update state machine (Core/Phase/Event/Failure), Source trait with `Report`/`Trouble`, blocking run_cycle/run_rollback steps (the check and find_version bounded by CHECK_TIMEOUT; the download is waited for however long it takes, its byte reports turned into throttled `Progress`/`Waiting` events through `progress::Meter`), `Known` (versions not worth downloading: skipped and ready), semver `is_newer`, `slept` (wake detection from the wall clock), feed URL check (https + github.com only), 45 s first check / 1 h interval / 15 min after a failed download / nudges 10 min apart, on the wall clock.
- `progress.rs`: pure `Meter` (bytes, 4 s moving-average speed recomputed once a second, time left, `waiting` after 10 s without bytes or after a failed attempt, `due` = at most 4 UI updates a second) and `Transfer` (done, total, per_sec, secs_left, percent).
- `fetch.rs`: pure `with_retries(attempt, report, wait)`: network failures wait 5 s doubling to 60 s (reset by any new byte), 15 attempts in a row without a new byte end it as `Trouble::Network`; a damaged download starts over at once, 3 in a row end it; any other trouble ends it.
- `at_start.rs`: `apply_at_start(args)`, called by `main` before Velopack's start-up step: whether that step applies an update an earlier run downloaded (pure `decide` + `plain_start`; remembers the attempt in `update-tried-at-start`).
- `backup.rs`: On version change copies *.sqlite(-wal/-shm) and config files to backup-<old version>/, keeps newest 2, restores an older version's backup on downgrade; tracks last version in `last-version`.
- `guard.rs`: Crash-loop guard: launch.json marker set at start, cleared when healthy (after 60 s, and on every clean exit); 3 unclean runs of one version pause auto-updates and offer previous version; process-global Verdict; `skip-version` file: the version a rollback went back from.
- `installed.rs`: Real Source over Velopack UpdateManager + `GithubReleases` (our `UpdateSource`, REPO_URL, no token; replaces Velopack's `GithubSource`), shared with the `Package` through `Shared(Arc<GithubReleases>)`; system() returns None for non-Velopack installs; pending_version() (newest downloaded package, no network); status() for --self-check. `Velopack::download` downloads the full package itself (`backend::pinned_download` through `fetch::with_retries`) to `<packages>/<FileName>.ironteams.part`, checked into `<FileName>.ironteams`, then `download_updates` with the full package only, whose `download_release_entry` call is answered by renaming that file (`handover`); `.ironteams-download.lock` keeps other IronTeams processes off the same files.
- `feed.rs`: pure part of the GitHub source over the parsed releases list: `Release`, `eligible` (pre-release filter, newest first by `published_at`), `newest_feed` (feed of the newest release that has `releases.<channel>.json`, next release only when a feed cannot be fetched/parsed/is empty), `all_feeds` (every feed, in parallel, for a rollback), `find_asset_url`, `releases_api_url`; tests use a fake `fetch`.
- `self_check.rs`: `--self-check [--packaged]` smoke test in a temp home: config, preferences, store migrations, backup, launch marker, Velopack status; no window/network.

## Interface
- `[mod.rs:backup/guard/self_check]` pub mods; `installed` is private
- `[mod.rs:system]` pub use installed::system: fn() -> Option<Arc<dyn Source>>; None in cfg(test) or when not a Velopack install
- `[mod.rs:REPO_URL]` pub const &str GitHub repo URL carrying update feeds
- `[mod.rs:FIRST_CHECK]` pub const Duration 45 s
- `[mod.rs:INTERVAL]` pub const Duration 1 h (one list + one feed request an hour)
- `[mod.rs:RETRY_SOON]` pub const Duration 15 min; the next check after a download that ended without the package
- `[mod.rs:NUDGE_GAP]` pub const Duration 10 min; a wake or returning connection checks unless a check ran this recently
- `[mod.rs:SLEPT_AFTER]` pub const Duration 2 min; `slept(last_tick, now, tick)` is true when the wall clock moved on tick + this
- `[mod.rs:CHECK_TIMEOUT]` pub const Duration 30 s; how long `Source::check` (and `find_version`) may take before the step is reported failed
- `[mod.rs:FAILING_AFTER]` pub const u32 3; automatic checks failing in a row before Settings says so
- `[mod.rs:Known]` pub struct {skip: Option<String>, ready: Option<String>}, Default; `wanted(version)` is true when newer than both
- `[mod.rs:is_newer]` pub(crate) fn(&str,&str)->bool; semver order incl. pre-releases; unreadable = any difference
- `[mod.rs:apply_at_start]` pub fn(&[String]) -> bool (`at_start.rs`); the value for `VelopackApp::set_auto_apply_on_startup`
- `[mod.rs:checked_feed_url]` pub fn(&str) -> Result<&str,String>; accepts only https://github.com/...
- `[mod.rs:Found]` pub struct {version: String, downgrade: bool, pub(crate) package: Option<Arc<installed::Package>>}; Clone, Debug, PartialEq on version+downgrade only
- `[mod.rs:Found::new]` pub fn(impl Into<String>) -> Found (no package, not downgrade)
- `[mod.rs:Source]` pub trait Send+Sync: check(beta)->Result<Option<Found>,String>, download(&Found,&(dyn Fn(Report)+Sync))->Result<(),Trouble> (returns only when ready or it cannot go on; waits for the network itself), apply_on_exit(&Found,restart:bool)->Result<(),String>, find_version(&str)->Result<Option<Found>,String>, pending()->Option<Found>; all blocking
- `[mod.rs:Report]` pub enum {Bytes{done,total}, NoNetwork, Damaged, Verifying}: what a download tells the cycle
- `[mod.rs:Trouble]` pub enum {Network, Damaged, NoSpace, Disk, Other(String)}: why a download ended without the package
- `[mod.rs:Phase]` pub enum {Idle, Checking, UpToDate, Downloading(Transfer), WaitingForNetwork(Transfer), Verifying, Ready(String), Failed}
- `[mod.rs:Failure]` pub enum {Check, Download(Trouble), Apply}; `Core::failure()` while Failed
- `[mod.rs:Event]` pub enum {Checked(Result<Option<Found>,String>), Progress(Transfer), Waiting(Transfer), Damaged, Verifying, Downloaded(Found,Result<(),Trouble>)}
- `[progress.rs:Meter]` pub struct; new(Instant), bytes(now,done,total), no_network(), waiting(now)->bool, transfer(now)->Transfer, due(now)->bool; consts SPEED_WINDOW 4 s, SPEED_EVERY 1 s, NETWORK_WAIT 10 s, UI_EVERY 250 ms
- `[progress.rs:Transfer]` pub struct {done, total, per_sec (0 unknown), secs_left: Option<u64>}, Copy+Eq+Default; percent()->u8
- `[fetch.rs:with_retries]` pub(crate) fn(impl FnMut()->Tried, &dyn Fn(Report), &mut dyn FnMut(Duration))->Result<(),Trouble>; `Tried {outcome: Attempt{Done,Network,Damaged,Failed(Trouble)}, gained: bool}`; consts FIRST_WAIT 5 s, LONGEST_WAIT 60 s, QUIET_ATTEMPTS 15, DAMAGED_ATTEMPTS 3
- `[mod.rs:Core]` pub struct with pub phase: Phase; UI-thread state and schedule
- `[mod.rs:Core::new]` pub fn(SystemTime) -> Core
- `[mod.rs:Core::due]` pub fn(&self, now: SystemTime, auto, paused) -> bool; wall clock, a clock set back counts as due
- `[mod.rs:Core::checks_keep_failing]` pub fn(&self) -> bool; FAILING_AFTER check failures in a row and Failed still the phase
- `[mod.rs:Core::busy]` pub fn(&self) -> bool (Checking, Downloading, WaitingForNetwork or Verifying)
- `[mod.rs:Core::due_on_nudge]` pub fn(&self, now, auto, paused) -> bool; as `due`, but once the last check is NUDGE_GAP old (the first check still waits for FIRST_CHECK)
- `[mod.rs:Core::failure_shown]` pub fn(&self) -> bool; Apply always; a Download failure only when the run was by hand (or "Check now" was clicked while it ran); a Check failure when by hand or the checks keep failing
- `[mod.rs:Core::damaged]` pub fn(&self) -> bool; the running download was damaged and started over
- `[mod.rs:Core::version]` pub fn(&self) -> Option<&str>; the ready version, else the one downloading
- `[mod.rs:Core::begin]` pub fn(&mut self, now: SystemTime) -> bool; starts a check, false if busy/applying (an update being ready does not stop it); bumps the run generation
- `[mod.rs:Core::begin_by_hand]` pub fn(&mut self, now: SystemTime) -> bool; same, for a check the user asked for (a failure is then shown in About); also false while an update is ready; while a check or download runs it starts nothing but marks the running one as the user's
- `[mod.rs:Core::generation]` pub fn(&self) -> u64; the run the latest begin started
- `[mod.rs:Core::event_for]` pub fn(&mut self, generation, Event) -> bool; event() unless the event is of an earlier run (then dropped, false)
- `[mod.rs:Core::check_failed_by_hand]` pub fn(&self) -> bool; Failed after a by-hand check failed or timed out (not an automatic check, not a failed download)
- `[mod.rs:Core::event]` pub fn(&mut self, Event) applies a background result
- `[mod.rs:Core::restore_pending]` pub fn(&mut self, Found) sets Ready from an earlier run's download
- `[mod.rs:Core::ready]` pub fn(&self) -> Option<&Found>
- `[mod.rs:Core::take_for_apply]` pub fn(&mut self) -> Option<Found>; hands the ready update out once
- `[mod.rs:Core::apply_failed]` pub fn(&mut self, &str) resets ready/applying, phase Failed
- `[mod.rs:run_cycle]` pub fn(Arc<dyn Source>, beta, &Known, &dyn Fn(Event)) blocking check (on its own thread, CHECK_TIMEOUT), then download of a found version that is `Known::wanted` (else Checked(Ok(None)))
- `[mod.rs:run_rollback]` pub fn(Arc<dyn Source>, version, &dyn Fn(Event)) blocking find_version (CHECK_TIMEOUT) then download
- `[backup.rs:MARKER]` pub const "last-version"; [backup.rs:KEEP] pub const usize 2
- `[backup.rs:Outcome]` pub enum {Nothing, BackedUp(PathBuf), Restored(PathBuf)}
- `[backup.rs:back_up]` pub fn(&session::Paths, version) -> io::Result<PathBuf> copies caches+config to backup-<version>, prunes to KEEP
- `[backup.rs:on_start]` pub fn(&session::Paths, version) -> io::Result<Outcome>; run before store/config open
- `[guard.rs:healthy_in]` also called by `relaunch::run_if_requested` before the new process is spawned, so an intentional relaunch (account switch, restart) never counts as an unclean run; a real crash still does
- `[guard.rs:skip_in/set_skip_in/clear_skip_in]` pub fns on the `skip-version` file in the data dir: the version a rollback left
- `[guard.rs:would_pause_in]` pub fn(&Path,&str)->bool; whether a start of that version now would be a crash loop, nothing written
- `[feed.rs:parse_releases]` pub(super) fn(&str) -> Result<Vec<Release>,String>; the GitHub releases list (tag_name, name, prerelease, published_at, assets[name, browser_download_url])
- `[feed.rs:eligible]` pub(super) fn(Vec<Release>, beta) -> Vec<Release>; the releases an update may come from, newest first by `published_at`, pre-releases only when beta (GithubSource's rule)
- `[feed.rs:find_asset_url]` pub(super) fn(&[Release], file_name) -> Option<&str>; the github.com download address of a file (name compared without case) in the first release that has it; no network. Run it on the list `eligible` returned and `checked_feed_url` the result before requesting it
- `[feed.rs:Release::asset_url]` pub(super) fn(&self, file_name) -> Option<&str>; the same for one release (the package files of a feed are in the release the feed was read from, or an older one for the previous full package)
- `[feed.rs:newest_feed]` pub(super) fn(&[Release], channel, &mut dyn FnMut(&str)->Result<String,String>) -> Result<Option<Chosen>,String>; `Ok(None)` when no release has the channel feed, `Err` (last error) when some had one and every read failed; `Chosen {release, feed, skipped}`
- `[installed.rs:pending_version]` pub fn() -> Option<String>
- `[guard.rs:LIMIT/HEALTHY_AFTER]` pub consts: 3 unclean runs; 60 s
- `[guard.rs:Guard]` pub struct {version, previous: Option<String>, starting, unclean} serde; methods launch(self,&str), healthy(self), crash_loop(&self)
- `[guard.rs:Verdict]` pub struct {paused: bool, previous: Option<String>, updated_from: Option<String>}, Default; verdict() -> Verdict (default if start not run)
- `[guard.rs:start_in/healthy_in/start]` pub fns: start_in(&Path,&str)->Verdict, healthy_in(&Path), start(&Path,&str) sets process-global VERDICT
- `[self_check.rs:run_in/run]` pub fn run_in(&Path,packaged)->anyhow::Result<Vec<String>>; pub fn run(packaged)->anyhow::Result<()> prints lines then 'self-check: ok'
- `[installed.rs:status]` pub fn() -> Result<String,String> app id, version, channel, portable flag

## Invariants
- `[mod.rs:checked_feed_url]` feeds must be https and host exactly github.com, checked before any request: `installed.rs:manager` on REPO_URL (the releases list address is derived from it by `feed::releases_api_url`, on api.github.com), `GithubReleases::read` and `download_release_entry` on every feed and package address
- `[installed.rs:GithubReleases::get_release_feed]` an update check makes one list request plus one feed request (the newest release with `releases.<channel>.json`; Velopack's GithubSource made one per release, 15 s for the 10 Windows feeds, past CHECK_TIMEOUT on a slow network); the next release only when that feed fails; releases without the channel feed are skipped unread; pre-releases only when beta. One INFO line per check: channel, release, skipped, took_ms. Each request has a 10 s timeout (`REQUEST_TIMEOUT_MS`) so list + feed + one fallback fit CHECK_TIMEOUT
- `[installed.rs:GithubReleases::download_release_entry]` downloads nothing: it renames the file `Velopack::download` downloaded and checked (`handover`) to where Velopack wants it, and fails when there is none. The package address is looked up in the list the check kept (`address_of`; a fresh list only when it is not there)
- `[installed.rs:Velopack::download]` the full package only (`full_only`: no BaseRelease, no deltas); our files end in `.ironteams.part` / `.ironteams`, which Velopack's cleanup globs (`*.nupkg`, `*.partial`, `*-full.nupkg`) never match; left-overs of other versions are deleted (`sweep_stale`); a finished `<FileName>` or checked `.ironteams` is not downloaded again; the package is checked twice (pinned_download while writing, Velopack's verify_package_checksum at the hand-over); pinned_download's 30 s connect / 60 s read timeouts end a dead connection, `fetch` retries
- `[installed.rs:take_lock]` `.ironteams-download.lock` (File::try_lock) is held for the whole download and hand-over; a second process mirrors the first one's `.part` size as its progress and takes the finished package when it appears
- `[installed.rs:Velopack::find_version]` the rollback manager (`all_feeds`) reads every release feed at once on threads, so the wait is the slowest request (10 s at most), not the sum
- `[mod.rs:Core::applying/take_for_apply]` a ready update is handed to the updater at most once; begin/due refuse while applying
- `[mod.rs:Core::due/begin]` one check at a time; no checks while applying or paused by the guard; checks go on while an update is ready (a newer release replaces it; the ready one stays ready after a check that finds nothing or fails, or a failed download of the newer one); first check 45 s after start, then 6 h after last_check by the wall clock
- `[mod.rs:run_cycle/check_within]` Velopack has no HTTP timeout and its check cannot be cancelled, so the check runs on a named thread and the cycle waits with recv_timeout; on timeout it sends Checked(Err("timed out")) (warn "update-check timed out") and returns, so nothing is ever downloaded for it; the abandoned thread finishes on its own and its answer goes nowhere
- `[mod.rs:download]` the download runs on its own thread and reports to the waiting cycle over a channel; the cycle is never abandoned (one download at a time: Core is busy until Downloaded). It ticks every UI_EVERY, sends Progress/Waiting at most 4 a second and only when changed, Damaged and Verifying as they come, and logs INFO every 10 % (done, total, per_sec) and each change between waiting and moving
- `[at_start.rs:decide]` an update is applied at the start only when it is newer than this version, not the skipped version or older, the guard would not pause, and it was not already tried at the last start; `plain_start` allows only `--hidden`, `--reset-theme`, `--reset-look`, `--account` and links; not when another process of the account holds the instance lock
- `[guard.rs:skip_in]` the skip is its own file so an older version rewriting launch.json cannot drop it; `ui/settings/updates.rs` clears it when a release newer than it is found
- `[mod.rs:Core::event_for]` a late event of an abandoned run never changes the phase of a newer run
- `[mod.rs:Core::apply_failed]` after a failed apply ready is dropped, phase Failed, and the next check starts over
- `[mod.rs:Core::event]` Progress/Waiting/Damaged/Verifying apply only while Downloading or WaitingForNetwork (no step back from Verifying); a failed download keeps nothing new as ready, records Failure::Download and makes the next check due after RETRY_SOON
- `[guard.rs:Verdict::updated_from]` Some(old) only at the first start of a version newer than the one launch.json had; `ui/settings/updates.rs` shows "Updated to IronTeams X" with "What's new" once
- `[mod.rs:Source]` all Source methods block and must run on a thread, not the UI thread; Core itself runs on the UI thread
- `[backup.rs:on_start]` must run before the store or config opens, since schema migrations only go forward
- `[backup.rs:back_up/KEEP]` only the newest KEEP=2 backups are kept, ordered by the `seq` file (missing seq = 0); an existing backup dir of the same version is replaced
- `[backup.rs:on_start]` writes `last-version` even when the backup failed (the error is returned after it), so a full disk or an uncopyable file is not retried, and copied again, at every start; `back_up` removes the folder it was filling when it fails, so a partial backup is never restored by a later downgrade. No free-space check (no cheap cross-platform call reachable from here); the backup stays before the store opens because migrations only go forward
- `[backup.rs:on_start/restore]` restore only when version is older than last AND backup-<version> exists; newer data is backed up first and stale .sqlite/-wal/-shm files are deleted before restore
- `[backup.rs:is_db_file]` backup of the data dir includes only .sqlite, .sqlite-wal, .sqlite-shm files, never the `transcripts*` files (a downgrade's restore neither deletes nor replaces them); config dir files are all copied (non-recursive, regular files only)
- `[mod.rs:Core::event]` three failed checks in a row (`FAILING_AFTER`) log a warning; an answer resets the count
- `[guard.rs:Guard::launch]` a new version resets unclean to 0; previous is kept while the same version loops; same version with starting still set increments unclean; crash_loop at unclean >= LIMIT (3)
- `[guard.rs:VERDICT]` OnceLock set at most once per process; a corrupt/missing launch.json is treated as a first start, never a crash loop; write is atomic via .tmp + rename

## Side Effects
- `[backup.rs:back_up]` creates/removes backup-<version> dirs and copies SQLite and config files in the data dir; prunes old backups with remove_dir_all
- `[backup.rs:restore]` deletes *.sqlite/-wal/-shm in the data dir and overwrites data and config files from the backup
- `[backup.rs:on_start]` reads and writes `last-version` in the data dir at every start
- `[guard.rs:set_skip_in]` writes `skip-version` in the data dir (clear removes it)
- `[at_start.rs:apply_at_start]` writes `update-tried-at-start` in the data dir before telling Velopack to apply
- `[guard.rs:save]` writes launch.json (via launch.json.tmp + rename) in the data dir; logs a warning on failure
- `[guard.rs:start]` sets process-global static VERDICT (OnceLock)
- `[installed.rs:Velopack::check/find_version/pending]` network reads of the GitHub releases list and feeds through `GithubReleases` (find_version: one thread per feed)
- `[installed.rs:Velopack::download]` downloads the full package over HTTPS into Velopack's packages folder (`.ironteams.part`, `.ironteams`, `.ironteams-download.lock`), deletes our left-overs of other versions, runs a current-thread tokio runtime for the request, and calls Velopack's download_updates (which moves the package into place, extracts Update.exe on Windows and deletes older packages)
- `[installed.rs:Velopack::apply_on_exit]` wait_exit_then_apply_updates starts the Velopack updater process that applies the update after this process exits (restarting if requested)
- `[self_check.rs:run]` creates and removes ironteams-self-check-<pid> in the OS temp dir, opens the store (migrations), writes config/preferences, prints to stdout
- `[mod.rs:Core::event/apply_failed + installed.rs:system]` tracing logs (warn/info/debug)

## Verification
- Run: `cargo test -p ironteams`
