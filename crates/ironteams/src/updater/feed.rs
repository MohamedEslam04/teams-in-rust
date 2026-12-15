//! Which GitHub release an update check reads its feed from.
//!
//! Velopack's own `GithubSource` lists the 10 newest releases and then downloads
//! `releases.<channel>.json` from each of them, one after the other: 15 s measured for the Windows
//! feeds, so on a slower network the check ran into `CHECK_TIMEOUT` every time and no update ever
//! arrived. The newest release's feed already lists its own packages and the previous full one, so
//! an update check reads that one and falls back to the next release only when it cannot.
//!
//! Everything here is pure over the parsed releases list and a `fetch` closure; the network is in
//! `installed.rs`, so the choice is tested without it.

use super::checked_feed_url;
use serde::Deserialize;
use velopack::VelopackAssetFeed;

/// One entry of the GitHub releases list (the fields the update check needs).
#[derive(Deserialize, Debug, Clone)]
pub(super) struct Release {
    #[serde(default)]
    pub(super) tag_name: Option<String>,
    #[serde(default)]
    pub(super) name: Option<String>,
    #[serde(default)]
    pub(super) prerelease: bool,
    #[serde(default)]
    pub(super) published_at: Option<String>,
    #[serde(default)]
    pub(super) assets: Vec<ReleaseAsset>,
}

#[derive(Deserialize, Debug, Clone)]
pub(super) struct ReleaseAsset {
    #[serde(default)]
    pub(super) name: Option<String>,
    #[serde(default)]
    pub(super) browser_download_url: Option<String>,
}

impl Release {
    /// The tag, for logs.
    pub(super) fn label(&self) -> &str {
        self.tag_name
            .as_deref()
            .or(self.name.as_deref())
            .unwrap_or("unknown")
    }

    /// The download address of the file `file_name` of this release (name compared without case).
    pub(super) fn asset_url(&self, file_name: &str) -> Option<&str> {
        self.assets
            .iter()
            .find(|a| {
                a.name
                    .as_deref()
                    .is_some_and(|n| n.eq_ignore_ascii_case(file_name))
            })
            .and_then(|a| a.browser_download_url.as_deref())
    }
}

fn feed_file(channel: &str) -> String {
    format!("releases.{channel}.json")
}

/// A feed worth using: parses and lists at least one package.
fn parse_feed(text: &str) -> Result<VelopackAssetFeed, String> {
    let feed: VelopackAssetFeed =
        serde_json::from_str(text).map_err(|e| format!("the release feed is not readable: {e}"))?;
    if feed.Assets.is_empty() {
        return Err("the release feed lists no packages".into());
    }
    Ok(feed)
}

/// The feed an update check chose.
pub(super) struct Chosen {
    /// The release it was read from (its tag).
    pub(super) release: String,
    pub(super) feed: VelopackAssetFeed,
    /// Releases newer than the chosen one that were passed over: no feed for the channel, or a
    /// feed that could not be read.
    pub(super) skipped: usize,
}

/// The releases list as GitHub returns it.
pub(super) fn parse_releases(json: &str) -> Result<Vec<Release>, String> {
    serde_json::from_str(json).map_err(|e| format!("the releases list is not readable: {e}"))
}

/// The API address of the newest releases of `repo`; `repo` must pass `checked_feed_url`.
pub(super) fn releases_api_url(repo: &str) -> Result<String, String> {
    let path = checked_feed_url(repo)?
        .trim_end_matches('/')
        .strip_prefix("https://github.com/")
        .filter(|p| p.split('/').filter(|s| !s.is_empty()).count() == 2)
        .ok_or_else(|| format!("not a GitHub repository address: {repo}"))?;
    Ok(format!(
        "https://api.github.com/repos/{path}/releases?per_page=10&page=1"
    ))
}

/// The releases an update may come from, newest first: pre-releases only when `beta`.
pub(super) fn eligible(mut releases: Vec<Release>, beta: bool) -> Vec<Release> {
    releases.sort_by(|a, b| b.published_at.cmp(&a.published_at));
    if !beta {
        releases.retain(|r| !r.prerelease);
    }
    releases
}

/// The download address of the file `file_name` in any of `releases` (name compared without case).
pub(super) fn find_asset_url<'a>(releases: &'a [Release], file_name: &str) -> Option<&'a str> {
    releases.iter().find_map(|r| r.asset_url(file_name))
}

/// The feed of the newest release (of `releases`, newest first) that has one for `channel`.
/// `fetch` returns the text at an address. A feed that cannot be fetched, parsed or is empty is
/// passed over for the next release. `Ok(None)`: no release has a feed for the channel.
pub(super) fn newest_feed(
    releases: &[Release],
    channel: &str,
    fetch: &mut dyn FnMut(&str) -> Result<String, String>,
) -> Result<Option<Chosen>, String> {
    let file = feed_file(channel);
    let mut skipped = 0;
    let mut last_error = None;
    for release in releases {
        let Some(address) = release.asset_url(&file) else {
            skipped += 1;
            continue;
        };
        let read = fetch(address).and_then(|text| parse_feed(&text));
        match read {
            Ok(feed) => {
                return Ok(Some(Chosen {
                    release: release.label().to_string(),
                    feed,
                    skipped,
                }));
            }
            Err(e) => {
                tracing::warn!(release = release.label(), error = %e, "updates: a release feed could not be read, trying the next");
                last_error = Some(e);
                skipped += 1;
            }
        }
    }
    match last_error {
        Some(e) => Err(e),
        None => Ok(None),
    }
}

/// The assets of every feed for `channel`, newest release first, read in parallel; the ones that
/// cannot be read are left out. For finding an older version (rollback).
pub(super) fn all_feeds(
    releases: &[Release],
    channel: &str,
    fetch: &(dyn Fn(&str) -> Result<String, String> + Sync),
) -> VelopackAssetFeed {
    let file = feed_file(channel);
    let addresses: Vec<&str> = releases.iter().filter_map(|r| r.asset_url(&file)).collect();
    // One thread per feed (at most the 10 releases of the list): the wait is the slowest request,
    // not the sum, so it fits the time limit that reading them one by one did not.
    let read: Vec<Result<VelopackAssetFeed, String>> = std::thread::scope(|s| {
        let jobs: Vec<_> = addresses
            .iter()
            .map(|a| s.spawn(move || fetch(a).and_then(|text| parse_feed(&text))))
            .collect();
        jobs.into_iter()
            .map(|j| {
                j.join()
                    .unwrap_or_else(|_| Err("the read stopped unexpectedly".into()))
            })
            .collect()
    });
    let mut all = VelopackAssetFeed::default();
    for (address, feed) in addresses.iter().zip(read) {
        match feed {
            Ok(f) => all.Assets.extend(f.Assets),
            Err(e) => {
                tracing::debug!(address, error = %e, "updates: a release feed could not be read")
            }
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const WIN: &str = "releases.win.json";

    fn rel(tag: &str, prerelease: bool, published: &str, files: &[&str]) -> Release {
        Release {
            tag_name: Some(tag.into()),
            name: None,
            prerelease,
            published_at: Some(published.into()),
            assets: files
                .iter()
                .map(|f| ReleaseAsset {
                    name: Some((*f).into()),
                    browser_download_url: Some(format!(
                        "https://github.com/MohamedEslam04/teams-in-rust/releases/download/{tag}/{f}"
                    )),
                })
                .collect(),
        }
    }

    fn url(tag: &str, file: &str) -> String {
        format!("https://github.com/MohamedEslam04/teams-in-rust/releases/download/{tag}/{file}")
    }

    /// A feed listing one full package of each of `versions`.
    fn feed(versions: &[&str]) -> String {
        let assets: Vec<String> = versions
            .iter()
            .map(|v| {
                format!(
                    r#"{{"PackageId":"IronTeams","Version":"{v}","Type":"Full","FileName":"IronTeams-{v}-win-full.nupkg","SHA1":"","SHA256":"","Size":1}}"#
                )
            })
            .collect();
        format!(r#"{{"Assets":[{}]}}"#, assets.join(","))
    }

    fn versions(f: &VelopackAssetFeed) -> Vec<String> {
        f.Assets.iter().map(|a| a.Version.clone()).collect()
    }

    /// Serves `feed(...)` for the tags in `ok`, an error for any other; remembers the requests.
    struct Fake {
        ok: Vec<(&'static str, Vec<&'static str>)>,
        asked: Mutex<Vec<String>>,
    }

    impl Fake {
        fn new(ok: Vec<(&'static str, Vec<&'static str>)>) -> Fake {
            Fake {
                ok,
                asked: Mutex::new(Vec::new()),
            }
        }

        fn get(&self, address: &str) -> Result<String, String> {
            self.asked.lock().unwrap().push(address.to_string());
            self.ok
                .iter()
                .find(|(tag, _)| address == url(tag, WIN))
                .map(|(_, v)| feed(v))
                .ok_or_else(|| format!("no answer from {address}"))
        }

        fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap().clone()
        }
    }

    #[test]
    fn only_the_newest_release_feed_is_read() {
        let releases = eligible(
            vec![
                rel("v0.2.23", false, "2026-12-13T10:00:00Z", &[WIN]),
                rel("v0.2.24", false, "2026-12-14T10:00:00Z", &[WIN]),
                rel("v0.2.22", false, "2026-12-12T10:00:00Z", &[WIN]),
            ],
            false,
        );
        let fake = Fake::new(vec![
            ("v0.2.24", vec!["0.2.24", "0.2.23"]),
            ("v0.2.23", vec!["0.2.23", "0.2.22"]),
        ]);
        let got = newest_feed(&releases, "win", &mut |u| fake.get(u))
            .unwrap()
            .expect("a feed");
        assert_eq!(got.release, "v0.2.24");
        assert_eq!(got.skipped, 0);
        assert_eq!(versions(&got.feed), ["0.2.24", "0.2.23"]);
        assert_eq!(
            fake.asked(),
            [url("v0.2.24", WIN)],
            "one request, not one per release"
        );
    }

    #[test]
    fn a_release_without_the_channel_feed_is_skipped_unread() {
        // The newest is Linux-only until its Windows add-on is uploaded.
        let releases = eligible(
            vec![
                rel(
                    "v0.2.25",
                    false,
                    "2026-12-15T10:00:00Z",
                    &["releases.linux.json"],
                ),
                rel(
                    "v0.2.24",
                    false,
                    "2026-12-14T10:00:00Z",
                    &[WIN, "releases.linux.json"],
                ),
            ],
            false,
        );
        let fake = Fake::new(vec![("v0.2.24", vec!["0.2.24", "0.2.23"])]);
        let got = newest_feed(&releases, "win", &mut |u| fake.get(u))
            .unwrap()
            .expect("a feed");
        assert_eq!(got.release, "v0.2.24");
        assert_eq!(got.skipped, 1);
        assert_eq!(fake.asked(), [url("v0.2.24", WIN)]);
    }

    #[test]
    fn the_feed_name_matches_the_channel_exactly() {
        let releases = vec![rel(
            "v0.2.24",
            false,
            "2026-12-14T10:00:00Z",
            &["releases.win.json"],
        )];
        let mut asked = 0;
        let got = newest_feed(&releases, "osx-arm64", &mut |_| {
            asked += 1;
            Ok(feed(&["0.2.24"]))
        })
        .unwrap();
        assert!(got.is_none());
        assert_eq!(asked, 0);
    }

    #[test]
    fn pre_releases_count_only_with_beta() {
        let list = || {
            vec![
                rel("v0.3.0-beta.1", true, "2026-12-15T10:00:00Z", &[WIN]),
                rel("v0.2.24", false, "2026-12-14T10:00:00Z", &[WIN]),
            ]
        };
        let fake = Fake::new(vec![
            ("v0.3.0-beta.1", vec!["0.3.0-beta.1", "0.2.24"]),
            ("v0.2.24", vec!["0.2.24", "0.2.23"]),
        ]);
        let stable = newest_feed(&eligible(list(), false), "win", &mut |u| fake.get(u))
            .unwrap()
            .expect("a feed");
        assert_eq!(stable.release, "v0.2.24");
        let beta = newest_feed(&eligible(list(), true), "win", &mut |u| fake.get(u))
            .unwrap()
            .expect("a feed");
        assert_eq!(beta.release, "v0.3.0-beta.1");
    }

    #[test]
    fn releases_are_ordered_by_publish_time_not_list_order() {
        let sorted = eligible(
            vec![
                rel("old", false, "2026-12-01T00:00:00Z", &[WIN]),
                rel("new", false, "2026-12-14T00:00:00Z", &[WIN]),
                rel("mid", false, "2026-12-07T00:00:00Z", &[WIN]),
            ],
            true,
        );
        let tags: Vec<_> = sorted.iter().map(|r| r.tag_name.clone().unwrap()).collect();
        assert_eq!(tags, ["new", "mid", "old"]);
    }

    #[test]
    fn the_next_release_is_read_when_the_first_feed_fails() {
        let releases = eligible(
            vec![
                rel("v0.2.24", false, "2026-12-14T10:00:00Z", &[WIN]),
                rel("v0.2.23", false, "2026-12-13T10:00:00Z", &[WIN]),
            ],
            false,
        );
        // v0.2.24's download fails (not in `ok`).
        let fake = Fake::new(vec![("v0.2.23", vec!["0.2.23", "0.2.22"])]);
        let got = newest_feed(&releases, "win", &mut |u| fake.get(u))
            .unwrap()
            .expect("a feed");
        assert_eq!(got.release, "v0.2.23");
        assert_eq!(got.skipped, 1);
        assert_eq!(fake.asked(), [url("v0.2.24", WIN), url("v0.2.23", WIN)]);
    }

    #[test]
    fn an_unreadable_or_empty_feed_is_passed_over_too() {
        let releases = eligible(
            vec![
                rel("c", false, "2026-12-14T00:00:00Z", &[WIN]),
                rel("b", false, "2026-12-13T00:00:00Z", &[WIN]),
                rel("a", false, "2026-12-12T00:00:00Z", &[WIN]),
            ],
            false,
        );
        let got = newest_feed(&releases, "win", &mut |u| {
            if u.contains("/c/") {
                Ok("<html>not json</html>".to_string())
            } else if u.contains("/b/") {
                Ok(r#"{"Assets":[]}"#.to_string())
            } else {
                Ok(feed(&["1.0.0"]))
            }
        })
        .unwrap()
        .expect("a feed");
        assert_eq!(got.release, "a");
        assert_eq!(got.skipped, 2);
    }

    #[test]
    fn every_feed_failing_is_an_error_not_an_empty_answer() {
        let releases = eligible(
            vec![rel("v1", false, "2026-12-14T00:00:00Z", &[WIN])],
            false,
        );
        let err = newest_feed(&releases, "win", &mut |_| {
            Err("connection reset".to_string())
        })
        .err()
        .expect("an error");
        assert!(err.contains("connection reset"), "{err}");
    }

    #[test]
    fn no_release_with_a_feed_is_no_answer() {
        let releases = eligible(
            vec![rel(
                "v1",
                false,
                "2026-12-14T00:00:00Z",
                &["IronTeams-1-linux.AppImage"],
            )],
            false,
        );
        let got = newest_feed(&releases, "win", &mut |_| panic!("nothing to fetch")).unwrap();
        assert!(got.is_none());
    }

    #[test]
    fn all_feeds_joins_the_readable_ones_newest_first() {
        let releases = eligible(
            vec![
                rel("v3", false, "2026-12-14T00:00:00Z", &[WIN]),
                rel("v2", false, "2026-12-13T00:00:00Z", &[WIN]),
                rel("v1", false, "2026-12-12T00:00:00Z", &[WIN]),
                rel(
                    "v0",
                    false,
                    "2026-12-11T00:00:00Z",
                    &["releases.linux.json"],
                ),
            ],
            false,
        );
        let fake = Fake::new(vec![("v3", vec!["3.0.0", "2.0.0"]), ("v1", vec!["1.0.0"])]);
        let got = all_feeds(&releases, "win", &|u| fake.get(u));
        assert_eq!(versions(&got), ["3.0.0", "2.0.0", "1.0.0"]);
        assert_eq!(
            fake.asked().len(),
            3,
            "the release without the feed is not asked"
        );
    }

    #[test]
    fn an_asset_is_found_in_any_release_by_name_without_case() {
        let releases = vec![
            rel(
                "v2",
                false,
                "2026-12-14T00:00:00Z",
                &["IronTeams-2-win-full.nupkg"],
            ),
            rel(
                "v1",
                false,
                "2026-12-13T00:00:00Z",
                &["IronTeams-1-win-full.nupkg"],
            ),
        ];
        assert_eq!(
            find_asset_url(&releases, "ironteams-1-WIN-full.nupkg"),
            Some(url("v1", "IronTeams-1-win-full.nupkg").as_str())
        );
        assert_eq!(find_asset_url(&releases, "missing.nupkg"), None);
    }

    #[test]
    fn the_api_address_is_built_from_a_checked_repo_only() {
        assert_eq!(
            releases_api_url("https://github.com/MohamedEslam04/teams-in-rust").unwrap(),
            "https://api.github.com/repos/MohamedEslam04/teams-in-rust/releases?per_page=10&page=1"
        );
        assert!(releases_api_url("http://github.com/a/b").is_err());
        assert!(releases_api_url("https://example.com/a/b").is_err());
        assert!(releases_api_url("https://github.com/").is_err());
    }

    #[test]
    fn the_github_list_parses_and_ignores_what_it_does_not_need() {
        let json = r#"[{"id":1,"tag_name":"v0.2.24","name":"IronTeams 0.2.24","draft":false,"prerelease":false,
            "published_at":"2026-12-14T10:00:00Z",
            "assets":[{"id":9,"name":"releases.win.json","size":3,"url":"https://api.github.com/x",
            "browser_download_url":"https://github.com/o/r/releases/download/v0.2.24/releases.win.json"}]}]"#;
        let list = parse_releases(json).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].tag_name.as_deref(), Some("v0.2.24"));
        assert!(!list[0].prerelease);
        assert_eq!(
            list[0].assets[0].browser_download_url.as_deref(),
            Some("https://github.com/o/r/releases/download/v0.2.24/releases.win.json")
        );
        assert!(parse_releases("not json").is_err());
    }
}
