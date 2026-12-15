//! The real [`Source`]: Velopack's `UpdateManager` over the GitHub releases of [`REPO_URL`], read
//! by [`GithubReleases`] (an update check reads the feed of the newest release only; see `feed`).
//!
//! Only a copy Velopack installed has the files it needs next to the executable (`Update.exe`
//! one level up on Windows, `UpdateMac` in the bundle, `UpdateNix` in the AppImage); for every
//! other copy `UpdateManager::new` fails and [`system`] answers `None`. The channel is the one the
//! package was built for, so each system and architecture reads its own feed.

use super::feed::{self, Release};
use super::{Found, REPO_URL, Source, checked_feed_url};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use velopack::bundle::Manifest;
use velopack::download::{download_url_as_string, download_url_to_file};
use velopack::sources::{NoneSource, UpdateSource};
use velopack::{
    HttpHeader, HttpOptions, UpdateCheck, UpdateInfo, UpdateManager, UpdateOptions, VelopackAsset,
    VelopackAssetFeed,
};

/// How long the releases list, and one feed, may take before that request fails. Velopack's HTTP
/// client has no timeout of its own; the check as a whole is bounded by `CHECK_TIMEOUT` (30 s),
/// which a list, a feed and one fallback feed fit in.
const REQUEST_TIMEOUT_MS: u64 = 10_000;

/// What downloading and applying one update needs.
pub(crate) struct Package {
    manager: UpdateManager,
    info: UpdateInfo,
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

/// The real source. `downloading` is set while a download runs: an abandoned (stalled) one keeps
/// running after the updater gave up on it, and a new one must not write the same `.partial`.
#[derive(Default)]
struct Velopack {
    downloading: AtomicBool,
}

/// Holds `flag` set until dropped; `None` when it was set already.
struct InFlight<'a>(&'a AtomicBool);

impl<'a> InFlight<'a> {
    fn take(flag: &'a AtomicBool) -> Option<InFlight<'a>> {
        flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
            .then_some(InFlight(flag))
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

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
}

impl GithubReleases {
    fn new(repo: &str, beta: bool, all_feeds: bool) -> GithubReleases {
        GithubReleases {
            repo: repo.to_string(),
            beta,
            all_feeds,
            list: Mutex::new(None),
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

    fn download_release_entry(
        &self,
        asset: &VelopackAsset,
        local_file: &Path,
        progress_sender: Option<Sender<i16>>,
    ) -> Result<(), velopack::Error> {
        let address = self
            .address_of(&asset.FileName)
            .map_err(velopack::Error::Other)?;
        let address = checked_feed_url(&address).map_err(velopack::Error::Other)?;
        tracing::info!(file = %asset.FileName, "updates: downloading the package");
        // No timeout: the package is large, and `DOWNLOAD_STALL` ends one that goes quiet.
        download_url_to_file(
            address,
            local_file,
            Some(&Self::options("application/octet-stream", 0)),
            move |p| {
                if let Some(tx) = &progress_sender {
                    let _ = tx.send(p);
                }
            },
        )
    }
}

/// `all_feeds`: read every release feed (for a rollback), not only the newest one.
fn manager(beta: bool, downgrade: bool) -> Result<UpdateManager, String> {
    let repo = checked_feed_url(REPO_URL)?;
    let options = UpdateOptions {
        AllowVersionDowngrade: downgrade,
        ..Default::default()
    };
    UpdateManager::new(
        GithubReleases::new(repo, beta, downgrade),
        Some(options),
        None,
    )
    .map_err(|e| e.to_string())
}

fn found(manager: UpdateManager, info: UpdateInfo) -> Found {
    let version = info.TargetFullRelease.Version.clone();
    Found {
        downgrade: info.IsDowngrade,
        package: Some(Arc::new(Package { manager, info })),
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
        match m.check_for_updates().map_err(|e| e.to_string())? {
            UpdateCheck::UpdateAvailable(info) => Ok(Some(found(m, *info))),
            UpdateCheck::NoUpdateAvailable | UpdateCheck::RemoteIsEmpty => Ok(None),
        }
    }

    fn download(&self, f: &Found, progress: &dyn Fn(u8)) -> Result<(), String> {
        let p = package(f)?;
        let Some(_running) = InFlight::take(&self.downloading) else {
            return Err("an earlier download is still running".into());
        };
        let (tx, rx) = std::sync::mpsc::channel::<i16>();
        // Velopack reports progress on a channel while it downloads; it closes when it returns.
        std::thread::scope(|s| {
            let job = s.spawn(|| p.manager.download_updates(&p.info, Some(tx)));
            for pct in rx {
                progress(pct.clamp(0, 100) as u8);
            }
            match job.join() {
                Ok(r) => r.map_err(|e| e.to_string()),
                Err(_) => Err("the download stopped unexpectedly".into()),
            }
        })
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
        let feed = m.get_release_feed().map_err(|e| e.to_string())?;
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
        let asset = m.get_update_pending_restart()?;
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

    #[test]
    fn a_second_download_is_refused_while_the_first_runs() {
        let flag = AtomicBool::new(false);
        let first = InFlight::take(&flag).expect("free");
        assert!(InFlight::take(&flag).is_none(), "one at a time");
        drop(first);
        assert!(InFlight::take(&flag).is_some(), "free again once it ended");
    }
}
