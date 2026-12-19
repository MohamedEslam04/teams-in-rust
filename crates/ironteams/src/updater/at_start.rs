//! Applying a downloaded update at the start of the app, before any window.
//!
//! An update is downloaded in the background and, until now, applied only on "Restart to update"
//! or a clean quit. A tray-resident copy that is never quit stayed on its old version, and a
//! Windows logoff or a kill never reached the quit step. So a start applies an update an earlier
//! run left (Velopack's own start-up step does the swap and restarts the app with the same
//! arguments); this module decides whether it may.
//!
//! It must not when:
//! - the start is not a plain start of the app: a window of its own, the card host, the MCP
//!   server, a self-check (their parent app keeps running from the files the update replaces);
//! - another process of this account runs already (the start only hands over to it);
//! - the update is not newer, or is the version the user went back from (`guard::skip_in`);
//! - the crash-loop guard would pause updates for this start;
//! - the same update was tried at an earlier start (`TRIED_FILE`): a swap that does not work
//!   (a read-only folder) must not make the app vanish at every start.

use super::{Known, guard, installed};
use std::path::Path;

/// The version of the update the last start handed to the updater, in the data dir.
const TRIED_FILE: &str = "update-tried-at-start";

/// A plain start: only flags that keep the whole app (`--hidden`, `--reset-theme`, `--reset-look`,
/// `--account`), and links.
fn plain_start(args: &[String]) -> bool {
    args.iter().all(|a| {
        !a.starts_with("--")
            || matches!(
                    a.as_str(),
                    "--hidden" | "--reset-theme" | "--reset-look" | "--account"
                )
            || a.starts_with("--account=")
    })
}

/// What `decide` weighs.
struct Facts<'a> {
    pending: &'a str,
    current: &'a str,
    skip: Option<&'a str>,
    paused: bool,
    tried: Option<&'a str>,
}

fn decide(f: &Facts) -> bool {
    super::is_newer(f.pending, f.current)
        && Known {
            skip: f.skip.map(String::from),
            ready: None,
        }
        .wanted(f.pending)
        && !f.paused
        && f.tried != Some(f.pending)
}

/// Whether Velopack's start-up step applies the update it finds (`main`, before anything else
/// runs). Remembers the attempt first, so a failing swap is tried once.
pub fn apply_at_start(args: &[String]) -> bool {
    if !plain_start(args) || compat::var_os("IRONTEAMS_DEMO").is_some() {
        return false;
    }
    let Some(pending) = installed::pending_version() else {
        return false;
    };
    let Ok(paths) = session::Paths::new() else {
        return false;
    };
    let dir = &paths.data_dir;
    let key = crate::relaunch::start_key(&paths, args);
    if crate::instance::is_held(&crate::instance::account_dir(dir, &key)) {
        return false;
    }
    let current = env!("CARGO_PKG_VERSION");
    let tried = std::fs::read_to_string(dir.join(TRIED_FILE)).ok();
    let skip = guard::skip_in(dir);
    let go = decide(&Facts {
        pending: &pending,
        current,
        skip: skip.as_deref(),
        paused: guard::would_pause_in(dir, current),
        tried: tried.as_deref().map(str::trim),
    });
    if go {
        remember_attempt(dir, &pending);
    }
    go
}

fn remember_attempt(dir: &Path, version: &str) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(dir.join(TRIED_FILE), version);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(pending: &str) -> Facts<'_> {
        Facts {
            pending,
            current: "0.2.18",
            skip: None,
            paused: false,
            tried: None,
        }
    }

    #[test]
    fn a_newer_downloaded_update_is_applied_at_the_start() {
        assert!(decide(&facts("0.2.22")));
        assert!(decide(&facts("0.3.0-beta.1")));
    }

    #[test]
    fn nothing_older_or_equal_is_applied() {
        assert!(!decide(&facts("0.2.18")));
        assert!(!decide(&facts("0.2.17")));
        assert!(!decide(&facts("0.2.18-beta.4")));
    }

    #[test]
    fn a_crash_loop_a_skipped_version_or_an_earlier_try_keeps_it_from_applying() {
        let paused = Facts {
            paused: true,
            ..facts("0.2.22")
        };
        assert!(!decide(&paused), "the guard paused updates");
        let skipped = Facts {
            skip: Some("0.2.22"),
            ..facts("0.2.22")
        };
        assert!(!decide(&skipped), "the version gone back from");
        let older = Facts {
            skip: Some("0.2.23"),
            ..facts("0.2.22")
        };
        assert!(!decide(&older));
        let newer = Facts {
            skip: Some("0.2.21"),
            ..facts("0.2.22")
        };
        assert!(decide(&newer), "newer than the one gone back from");
        let tried = Facts {
            tried: Some("0.2.22"),
            ..facts("0.2.22")
        };
        assert!(!decide(&tried), "tried at the last start, it did not take");
        let tried_older = Facts {
            tried: Some("0.2.21"),
            ..facts("0.2.22")
        };
        assert!(decide(&tried_older), "a newer update is a new try");
    }

    #[test]
    fn only_a_plain_start_of_the_app_applies_an_update() {
        let a = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(plain_start(&a(&[])));
        assert!(plain_start(&a(&["--hidden"])));
        assert!(plain_start(&a(&["--hidden", "--account", "work@t1"])));
        assert!(plain_start(&a(&["--reset-theme", "--reset-look"])));
        assert!(plain_start(&a(&["--account=work", "msteams:/l/chat/0/0"])));
        assert!(!plain_start(&a(&["--account", "work", "--window"])));
        assert!(!plain_start(&a(&["--self-check"])));
        assert!(!plain_start(&a(&["--mcp-serve", "--account", "work"])));
        assert!(!plain_start(&a(&["--report-problem"])));
        assert!(!plain_start(&a(&["--veloapp-updated", "0.2.22"])));
        assert!(!plain_start(&a(&["--call-demo"])));
    }
}
