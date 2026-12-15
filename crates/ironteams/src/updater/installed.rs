//! The real [`Source`]: Velopack's `UpdateManager` over the GitHub releases of [`REPO_URL`], read
//! by [`GithubReleases`] (an update check reads the feed of the newest release only; see `feed`).
//!
//! The package is downloaded here, not by Velopack: Velopack 1.2.161 reports a delta download's
//! progress only per delta file (0, 70, 100 %) and its call cannot be cancelled. [`Velopack`]
//! downloads the full package named by the feed (`TargetFullRelease`; deltas are never used)
//! with `pinned_download` into `<packages>/<FileName>.ironteams.part`, resuming with HTTP Range,
//! checking size and SHA-256 against the feed and renaming it to `<FileName>.ironteams`; `fetch`
//! retries. Velopack's `download_updates` then asks the source for the file
//! (`download_release_entry`), which hands it over by a rename; Velopack checks it again, moves it
//! to `<FileName>`, keeps `Update.exe` current on Windows and deletes older packages. Applying it
//! stays Velopack's (`apply_on_exit`).
//!
//! Only a copy Velopack installed has the files it needs next to the executable (`Update.exe`
//! one level up on Windows, `UpdateMac` in the bundle, `UpdateNix` in the AppImage); for every
//! other copy `UpdateManager::new` fails and [`system`] answers `None`. The channel is the one the
//! package was built for, so each system and architecture reads its own feed.

use super::feed::{self, Release};
use super::fetch::{self, Attempt, Tried};
use super::{Found, REPO_URL, Report, Source, Trouble, checked_feed_url};
use crate::backend::pinned_download::{self, DownloadEnv, DownloadError, PinnedFile};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use velopack::bundle::Manifest;
use velopack::download::download_url_as_string;
use velopack::sources::{NoneSource, UpdateSource};
use velopack::{
    HttpHeader, HttpOptions, UpdateCheck, UpdateInfo, UpdateManager, UpdateOptions, VelopackAsset,
    VelopackAssetFeed,
};

/// How long the releases list, and one feed, may take before that request fails. Velopack's HTTP
/// client has no timeout of its own; the check as a whole is bounded by `CHECK_TIMEOUT` (30 s),
/// which a list, a feed and one fallback feed fit in.
const REQUEST_TIMEOUT_MS: u64 = 10_000;

/// The lock file that keeps a second IronTeams process (an account in a window of its own) from
/// writing the same partial file; next to Velopack's own `.velopack_lock`.
const LOCK_FILE: &str = ".ironteams-download.lock";
/// How often a process that waits for another one's download looks at it.
const OTHER_PROCESS_EVERY: Duration = Duration::from_secs(1);

/// What downloading and applying one update needs.
pub(crate) struct Package {
    manager: UpdateManager,
    info: UpdateInfo,
    /// The source inside `manager`: where the package file is, and the hand-over of the file
    /// downloaded here.
    source: Arc<GithubReleases>,
}

/// The Velopack source when this copy can update itself; `None` for every other install.
pub fn system() -> Option<Arc<dyn Source>> {
    if cfg!(test) {
        return None;
    }
    match UpdateManager::new(NoneSource {}, None, None) {
        Ok(m) => {
            tracing::info!(version = %m.get_current_version_as_string(), "updates: Velopack install");
            Some(Arc::new(Velopack::default()))
        }
        Err(e) => {
            tracing::debug!(error = %e, "updates: not a Velopack install, no self-update");
            None
        }
    }
}

/// The version of an update an earlier run downloaded and did not apply (the newest full package
/// in Velopack's packages folder that is newer than this install), without a source or network.
/// `None` for a copy that cannot update itself.
pub fn pending_version() -> Option<String> {
    let m = UpdateManager::new(NoneSource {}, None, None).ok()?;
    m.get_update_pending_restart().map(|a| a.Version)
}

/// The installed version, app id and portability as Velopack sees them (`--self-check`).
pub fn status() -> Result<String, String> {
    let m = UpdateManager::new(NoneSource {}, None, None).map_err(|e| e.to_string())?;
    let channel = velopack::locator::auto_locate_app_manifest(
        velopack::locator::LocationContext::FromCurrentExe,
    )
    .map(|l| l.get_manifest_channel())
    .unwrap_or_default();
    Ok(format!(
        "{} {} channel {channel}{}",
        m.get_app_id(),
        m.get_current_version_as_string(),
        if m.get_is_portable() {
            " (portable)"
        } else {
            ""
        }
    ))
}

/// The real source. One download at a time is the updater's (`Core::busy`); [`LOCK_FILE`] keeps
/// other IronTeams processes off the same files.
#[derive(Default)]
struct Velopack;

/// The GitHub releases as an update source. Velopack's `GithubSource` reads the feed of each of
/// the 10 newest releases one after the other (15 s measured for the Windows feeds, so a check on a
/// slower network always hit `CHECK_TIMEOUT` and never found an update). This reads the list once
/// and, for an update check, only the feed of the newest release that has one for the channel; a
/// rollback (`all_feeds`) needs older versions and reads them all at the same time. The list is
/// kept for `download_release_entry`, which finds the package file in it without another request.
struct GithubReleases {
    repo: String,
    beta: bool,
    all_feeds: bool,
    list: Mutex<Option<Arc<Vec<Release>>>>,
    /// The checked package file `download_release_entry` hands to Velopack.
    handover: Mutex<Option<PathBuf>>,
}

impl GithubReleases {
    fn new(repo: &str, beta: bool, all_feeds: bool) -> GithubReleases {
        GithubReleases {
            repo: repo.to_string(),
            beta,
            all_feeds,
            list: Mutex::new(None),
            handover: Mutex::new(None),
        }
    }

    fn options(accept: &str, timeout_ms: u64) -> HttpOptions {
        HttpOptions {
            Headers: vec![HttpHeader {
                Name: "Accept".to_string(),
                Value: accept.to_string(),
            }],
            TimeoutMilliseconds: timeout_ms,
        }
    }

    /// The releases an update may come from, newest first; replaces the kept list.
    fn fetch_releases(&self) -> Result<Arc<Vec<Release>>, String> {
        let address = feed::releases_api_url(&self.repo)?;
        let json = download_url_as_string(
            &address,
            Some(&Self::options(
                "application/vnd.github.v3+json",
                REQUEST_TIMEOUT_MS,
            )),
        )
        .map_err(|e| e.to_string())?;
        let list = Arc::new(feed::eligible(feed::parse_releases(&json)?, self.beta));
        *self.list.lock().unwrap_or_else(|e| e.into_inner()) = Some(list.clone());
        Ok(list)
    }

    /// The text at a release asset address (always github.com over https).
    fn read(address: &str) -> Result<String, String> {
        let address = checked_feed_url(address)?;
        download_url_as_string(
            address,
            Some(&Self::options(
                "application/octet-stream",
                REQUEST_TIMEOUT_MS,
            )),
        )
        .map_err(|e| e.to_string())
    }

    /// Where the package file `name` is: in the list the check read, else in a fresh one.
    fn address_of(&self, name: &str) -> Result<String, String> {
        let kept = self.list.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(url) = kept.as_deref().and_then(|l| feed::find_asset_url(l, name)) {
            return Ok(url.to_string());
        }
        feed::find_asset_url(&self.fetch_releases()?, name)
            .map(str::to_string)
            .ok_or_else(|| format!("the file {name} is in none of the releases"))
    }
}

impl UpdateSource for GithubReleases {
    fn get_release_feed(
        &self,
        channel: &str,
        _app: &Manifest,
        _staged_user_id: &str,
    ) -> Result<VelopackAssetFeed, velopack::Error> {
        let started = Instant::now();
        let releases = self.fetch_releases().map_err(velopack::Error::Other)?;
        if self.all_feeds {
            let feed = feed::all_feeds(&releases, channel, &Self::read);
            tracing::info!(
                channel,
                releases = releases.len(),
                packages = feed.Assets.len(),
                took_ms = started.elapsed().as_millis() as u64,
                "updates: read every release feed"
            );
            return Ok(feed);
        }
        let chosen = feed::newest_feed(&releases, channel, &mut Self::read)
            .map_err(velopack::Error::Other)?;
        let took_ms = started.elapsed().as_millis() as u64;
        Ok(match chosen {
            Some(c) => {
                tracing::info!(
                    channel,
                    release = %c.release,
                    skipped = c.skipped,
                    took_ms,
                    "updates: read the newest release feed"
                );
                c.feed
            }
            None => {
                tracing::info!(
                    channel,
                    skipped = releases.len(),
                    took_ms,
                    "updates: no release has a feed for the channel"
                );
                VelopackAssetFeed::default()
            }
        })
    }

    /// Velopack asks for the package: the file [`Velopack::download`] downloaded and checked is
    /// moved to where it wants it. Nothing is downloaded here.
    fn download_release_entry(
        &self,
        asset: &VelopackAsset,
        local_file: &Path,
        _progress_sender: Option<Sender<i16>>,
    ) -> Result<(), velopack::Error> {
        let file = self
            .handover
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let Some(file) = file else {
            return Err(velopack::Error::Other(format!(
                "{} was not downloaded by IronTeams first",
                asset.FileName
            )));
        };
        std::fs::rename(&file, local_file)?;
        Ok(())
    }
}

/// [`GithubReleases`] shared with the [`Package`] that needs it after the check.
struct Shared(Arc<GithubReleases>);

impl UpdateSource for Shared {
    fn get_release_feed(
        &self,
        channel: &str,
        app: &Manifest,
        staged_user_id: &str,
    ) -> Result<VelopackAssetFeed, velopack::Error> {
        self.0.get_release_feed(channel, app, staged_user_id)
    }

    fn download_release_entry(
        &self,
        asset: &VelopackAsset,
        local_file: &Path,
        progress_sender: Option<Sender<i16>>,
    ) -> Result<(), velopack::Error> {
        self.0
            .download_release_entry(asset, local_file, progress_sender)
    }
}

/// Velopack's packages folder of this install.
fn packages_dir() -> Result<PathBuf, String> {
    velopack::locator::auto_locate_app_manifest(velopack::locator::LocationContext::FromCurrentExe)
        .map(|l| l.get_packages_dir())
        .map_err(|e| e.to_string())
}

/// The checked package waiting for Velopack, and the partial file it grows in.
fn our_files(dir: &Path, file_name: &str) -> (PathBuf, PathBuf) {
    (
        dir.join(format!("{file_name}.ironteams")),
        dir.join(format!("{file_name}.ironteams.part")),
    )
}

/// Deletes what earlier downloads of other versions left of ours in `dir` (never Velopack's
/// files): a newer release replaced the one they were for.
fn sweep_stale(dir: &Path, file_name: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let ours = name.ends_with(".ironteams") || name.ends_with(".ironteams.part");
        if ours && !name.starts_with(&format!("{file_name}.")) {
            tracing::info!(file = %name, "update download: deleting a left-over of an older download");
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Velopack is given only the full package: no delta is downloaded or applied.
fn full_only(info: &UpdateInfo) -> UpdateInfo {
    UpdateInfo {
        TargetFullRelease: info.TargetFullRelease.clone(),
        BaseRelease: None,
        DeltasToTarget: Vec::new(),
        IsDowngrade: info.IsDowngrade,
    }
}

/// Holds [`LOCK_FILE`] while this process downloads; another process's download is mirrored
/// (its partial file's size) until it ends or the lock is free.
fn take_lock(
    dir: &Path,
    finished: &Path,
    part: &Path,
    total: u64,
    report: &(dyn Fn(Report) + Sync),
) -> Result<Option<std::fs::File>, Trouble> {
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK_FILE))
        .map_err(|e| {
            tracing::warn!(error = %e, "update download: no lock file");
            Trouble::Disk
        })?;
    let mut told = false;
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(Some(lock)),
            Err(std::fs::TryLockError::WouldBlock) => {}
            Err(std::fs::TryLockError::Error(e)) => {
                tracing::warn!(error = %e, "update download: could not lock");
                return Err(Trouble::Disk);
            }
        }
        if finished.exists() {
            return Ok(None);
        }
        if !told {
            tracing::info!("update download: another IronTeams window downloads it; waiting");
            told = true;
        }
        if let Ok(m) = std::fs::metadata(part) {
            report(Report::Bytes {
                done: m.len(),
                total,
            });
        }
        std::thread::sleep(OTHER_PROCESS_EVERY);
    }
}

/// Downloads `asset` from `url` to `dest` (checked), attempt after attempt (`fetch`).
fn fetch_package(
    version: &str,
    url: &str,
    asset: &VelopackAsset,
    dest: &Path,
    part: &Path,
    report: &(dyn Fn(Report) + Sync),
) -> Result<(), Trouble> {
    let sha256 = asset.SHA256.to_ascii_lowercase();
    if sha256.is_empty() {
        return Err(Trouble::Other(
            "the feed has no SHA-256 for the package".into(),
        ));
    }
    let pin = PinnedFile {
        url,
        sha256: &sha256,
        bytes: asset.Size,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Trouble::Other(format!("no runtime for the download: {e}")))?;
    let env = DownloadEnv::real();
    let cancel = AtomicBool::new(false);
    let best = AtomicU64::new(0);
    let from = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    tracing::info!(
        version,
        file = %asset.FileName,
        size = asset.Size,
        resume_from = from,
        "update download: starting"
    );
    fetch::with_retries(
        || {
            let before = best.load(Ordering::Relaxed);
            let got = runtime.block_on(pinned_download::download(
                &pin,
                dest,
                |done, total| {
                    best.fetch_max(done, Ordering::Relaxed);
                    report(Report::Bytes { done, total });
                },
                &cancel,
                &env,
            ));
            let outcome = match got {
                Ok(_) => Attempt::Done,
                Err(DownloadError::Network | DownloadError::Cancelled) => Attempt::Network,
                Err(DownloadError::Damaged) => Attempt::Damaged,
                Err(DownloadError::Disk) => Attempt::Failed(Trouble::Disk),
                Err(DownloadError::NoSpace { free, needed }) => {
                    tracing::warn!(free, needed, "update download: not enough free disk space");
                    Attempt::Failed(Trouble::NoSpace)
                }
            };
            Tried {
                outcome,
                gained: best.load(Ordering::Relaxed) > before,
            }
        },
        report,
        &mut std::thread::sleep,
    )
}

/// `downgrade`: read every release feed (for a rollback), not only the newest one.
fn manager(beta: bool, downgrade: bool) -> Result<(UpdateManager, Arc<GithubReleases>), String> {
    let repo = checked_feed_url(REPO_URL)?;
    let options = UpdateOptions {
        AllowVersionDowngrade: downgrade,
        ..Default::default()
    };
    let source = Arc::new(GithubReleases::new(repo, beta, downgrade));
    let manager = UpdateManager::new(Shared(source.clone()), Some(options), None)
        .map_err(|e| e.to_string())?;
    Ok((manager, source))
}

fn found((manager, source): (UpdateManager, Arc<GithubReleases>), info: UpdateInfo) -> Found {
    let version = info.TargetFullRelease.Version.clone();
    Found {
        downgrade: info.IsDowngrade,
        package: Some(Arc::new(Package {
            manager,
            info,
            source,
        })),
        ..Found::new(version)
    }
}

fn package(f: &Found) -> Result<&Package, String> {
    f.package
        .as_deref()
        .ok_or_else(|| "the update has no package".to_string())
}

impl Source for Velopack {
    fn check(&self, beta: bool) -> Result<Option<Found>, String> {
        let m = manager(beta, false)?;
        match m.0.check_for_updates().map_err(|e| e.to_string())? {
            UpdateCheck::UpdateAvailable(info) => Ok(Some(found(m, *info))),
            UpdateCheck::NoUpdateAvailable | UpdateCheck::RemoteIsEmpty => Ok(None),
        }
    }

    fn download(&self, f: &Found, report: &(dyn Fn(Report) + Sync)) -> Result<(), Trouble> {
        let p = package(f).map_err(Trouble::Other)?;
        let asset = &p.info.TargetFullRelease;
        let dir = packages_dir().map_err(Trouble::Other)?;
        std::fs::create_dir_all(&dir).map_err(|e| {
            tracing::warn!(error = %e, "update download: no packages folder");
            Trouble::Disk
        })?;
        let finished = dir.join(&asset.FileName);
        let (checked, part) = our_files(&dir, &asset.FileName);
        let _lock = take_lock(&dir, &finished, &part, asset.Size, report)?;
        sweep_stale(&dir, &asset.FileName);
        if finished.exists() {
            tracing::info!(file = %asset.FileName, "update download: the package is here already");
        } else if checked.exists() {
            tracing::info!(file = %asset.FileName, "update download: the checked package is here already");
        } else {
            let url = p
                .source
                .address_of(&asset.FileName)
                .map_err(Trouble::Other)?;
            let url = checked_feed_url(&url).map_err(Trouble::Other)?;
            fetch_package(&f.version, url, asset, &checked, &part, report)?;
            tracing::info!(version = %f.version, size = asset.Size, "update download: complete, size and SHA-256 match the feed");
        }
        report(Report::Verifying);
        if !finished.exists() {
            *p.source.handover.lock().unwrap_or_else(|e| e.into_inner()) = Some(checked.clone());
        }
        // Velopack checks the file again, moves it into place and deletes older packages; with
        // the file already in place it returns at once.
        let handed = p.manager.download_updates(&full_only(&p.info), None);
        p.source
            .handover
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        match handed {
            Ok(()) => {
                tracing::info!(version = %f.version, "update download: Velopack checked the package and has it");
                Ok(())
            }
            Err(e) => {
                tracing::warn!(error = %e, version = %f.version, "update download: Velopack did not take the package");
                Err(Trouble::Other(e.to_string()))
            }
        }
    }

    fn apply_on_exit(&self, f: &Found, restart: bool) -> Result<(), String> {
        let p = package(f)?;
        // On quit the updater works silently; on "Restart to update" it may show its progress.
        p.manager
            .wait_exit_then_apply_updates(&p.info, !restart, restart, Vec::<String>::new())
            .map_err(|e| e.to_string())
    }

    fn find_version(&self, version: &str) -> Result<Option<Found>, String> {
        // Betas too: the version to go back to may have been one.
        let m = manager(true, true)?;
        let feed = m.0.get_release_feed().map_err(|e| e.to_string())?;
        let Some(asset) = feed
            .Assets
            .into_iter()
            .find(|a| a.Type.eq_ignore_ascii_case("Full") && a.Version == version)
        else {
            return Ok(None);
        };
        let info = UpdateInfo {
            TargetFullRelease: asset,
            BaseRelease: None,
            DeltasToTarget: Vec::new(),
            IsDowngrade: true,
        };
        Ok(Some(found(m, info)))
    }

    fn pending(&self) -> Option<Found> {
        let m = manager(false, false).ok()?;
        let asset = m.0.get_update_pending_restart()?;
        let info = UpdateInfo {
            TargetFullRelease: asset,
            ..Default::default()
        };
        Some(found(m, info))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("ironteams-installed-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn asset(name: &str) -> VelopackAsset {
        VelopackAsset {
            FileName: name.into(),
            Type: "Full".into(),
            ..VelopackAsset::default()
        }
    }

    #[test]
    fn velopack_gets_the_full_package_only() {
        let info = UpdateInfo {
            TargetFullRelease: asset("IronTeams-0.2.25-linux-full.nupkg"),
            BaseRelease: Some(asset("IronTeams-0.2.24-linux-full.nupkg")),
            DeltasToTarget: vec![asset("IronTeams-0.2.25-linux-delta.nupkg")],
            IsDowngrade: false,
        };
        let full = full_only(&info);
        assert_eq!(
            full.TargetFullRelease.FileName,
            "IronTeams-0.2.25-linux-full.nupkg"
        );
        assert!(full.BaseRelease.is_none());
        assert!(full.DeltasToTarget.is_empty());
    }

    #[test]
    fn the_checked_file_is_handed_to_velopack_by_a_rename_once() {
        let dir = temp_dir("handover");
        let name = "IronTeams-9.0.0-linux-full.nupkg";
        let (checked, part) = our_files(&dir, name);
        assert_eq!(
            checked.file_name().unwrap(),
            "IronTeams-9.0.0-linux-full.nupkg.ironteams"
        );
        assert_eq!(
            part.file_name().unwrap(),
            "IronTeams-9.0.0-linux-full.nupkg.ironteams.part"
        );
        std::fs::write(&checked, b"package").unwrap();
        let source = GithubReleases::new(REPO_URL, false, false);
        *source.handover.lock().unwrap() = Some(checked.clone());
        let velopack_partial = dir.join("IronTeams-9.0.0-linux-full.partial");
        source
            .download_release_entry(&asset(name), &velopack_partial, None)
            .expect("handed over");
        assert_eq!(std::fs::read(&velopack_partial).unwrap(), b"package");
        assert!(!checked.exists());
        assert!(
            source
                .download_release_entry(&asset(name), &velopack_partial, None)
                .is_err(),
            "nothing is downloaded behind IronTeams' back"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn left_overs_of_other_versions_go_and_velopack_files_stay() {
        let dir = temp_dir("sweep");
        let keep = "IronTeams-9.1.0-linux-full.nupkg";
        let files = [
            "IronTeams-9.0.0-linux-full.nupkg.ironteams.part",
            "IronTeams-9.0.0-linux-full.nupkg.ironteams",
            "IronTeams-9.1.0-linux-full.nupkg.ironteams.part",
            "IronTeams-9.0.0-linux-full.nupkg",
            "IronTeams-9.1.0-linux-delta.partial",
            ".velopack_lock",
        ];
        for f in files {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        sweep_stale(&dir, keep);
        let mut left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                ".velopack_lock",
                "IronTeams-9.0.0-linux-full.nupkg",
                "IronTeams-9.1.0-linux-delta.partial",
                "IronTeams-9.1.0-linux-full.nupkg.ironteams.part",
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_second_process_waits_for_the_first_and_takes_its_finished_package() {
        let dir = temp_dir("lock");
        let finished = dir.join("IronTeams-9.1.0-linux-full.nupkg");
        let part = dir.join("IronTeams-9.1.0-linux-full.nupkg.ironteams.part");
        let first = take_lock(&dir, &finished, &part, 10, &|_| {})
            .unwrap()
            .expect("the lock is free");
        std::fs::write(&part, b"12345").unwrap();
        let seen = Mutex::new(vec![]);
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(1500));
                std::fs::write(&finished, b"done").unwrap();
            });
            let second = take_lock(&dir, &finished, &part, 10, &|r| {
                seen.lock().unwrap().push(r)
            })
            .unwrap();
            assert!(second.is_none(), "the other one's package is here");
        });
        assert!(
            seen.lock()
                .unwrap()
                .contains(&Report::Bytes { done: 5, total: 10 }),
            "its progress is shown meanwhile"
        );
        drop(first);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
