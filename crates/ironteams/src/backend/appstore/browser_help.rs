//! When a web host window cannot open because no Chromium-family browser was found.
//!
//! The user is never sent to a terminal or an environment variable (`IRONTEAMS_BROWSER` stays an
//! override for people who know it). The notice over the conversation says what is missing in
//! plain words and has two buttons, drawn by `NoticeBanner`: "Choose browser…" (a file picker; the
//! choice is kept in `general.json` and tried by the web host right after the override, before
//! detection) and "Get Chrome" (the download page, in the default browser).
//!
//! Both buttons come back as `AppsStore.command("browser-choose" | "browser-get")`. In demo mode
//! and in tests the picker does not open: `browser-picker` is recorded in `Apps::opened`.

use super::Engine;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What the notice says. The web host owns the wording; the window shows its own translated copy.
pub(super) const NO_BROWSER: &str = webhost::NO_BROWSER_MESSAGE;
/// Where "Get Chrome" goes.
pub(super) const GET_CHROME_URL: &str = "https://www.google.com/chrome/";
const SAVED: &str = "Browser saved. Open the app again.";
const NOT_A_BROWSER: &str =
    "That file cannot open Teams apps. Choose Chrome, Edge or another Chromium browser.";
const NOT_SAVED: &str = "The browser could not be saved. Try again.";

/// The browser the user chose earlier, for `webhost::WebOptions::saved_browser`. The web host
/// checks that it still exists and can run.
pub(super) fn saved_browser() -> Option<PathBuf> {
    crate::support::quiet::load_prefs()
        .browser_path
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

/// The program to keep for a file the user picked, or the line shown instead.
pub(super) fn check_choice(picked: &Path) -> Result<PathBuf, &'static str> {
    webhost::browser::chosen_executable(picked).ok_or(NOT_A_BROWSER)
}

impl Engine {
    /// Shows the notice with its two buttons (it stays until closed).
    pub(super) fn browser_help(&self) {
        self.ui.banner_browser_help(NO_BROWSER.into());
    }

    /// "Get Chrome".
    pub(super) fn browser_get(&self) {
        self.apps_open_link(GET_CHROME_URL);
    }

    /// "Choose browser…": the user picks the program; it is kept for the next window.
    pub(super) async fn browser_choose(self: &Arc<Self>) {
        if self.apps_offline() || crate::external::suppressed() {
            self.apps
                .lock()
                .unwrap()
                .opened
                .push("browser-picker".into());
            return;
        }
        let Some(file) = rfd::AsyncFileDialog::new()
            .set_title("Choose a browser")
            .pick_file()
            .await
        else {
            return;
        };
        match check_choice(file.path()) {
            Ok(exe) => match crate::support::quiet::persist_browser(Some(&exe)) {
                Ok(()) => {
                    tracing::info!(browser = %exe.display(), "browser chosen for Teams apps");
                    self.ui.info(SAVED.into());
                }
                Err(err) => {
                    tracing::warn!(%err, "could not save the chosen browser");
                    self.ui.banner(NOT_SAVED.into());
                }
            },
            Err(line) => {
                tracing::info!(picked = %file.path().display(), "not a browser the web host can run");
                self.ui.banner(line.into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn executable(dir: &Path, name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[test]
    fn the_notice_is_plain_language_and_goes_to_chrome() {
        assert_eq!(
            NO_BROWSER,
            "Teams apps open in Chrome, Edge or another Chromium browser, and none was found on this computer."
        );
        assert_eq!(GET_CHROME_URL, "https://www.google.com/chrome/");
        for line in [NO_BROWSER, SAVED, NOT_A_BROWSER, NOT_SAVED] {
            assert!(
                !line.contains("IRONTEAMS") && !line.contains("terminal"),
                "{line}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn only_a_program_that_can_run_is_kept() {
        let d = tempfile::tempdir().unwrap();
        let chrome = executable(d.path(), "chrome");
        assert_eq!(check_choice(&chrome), Ok(chrome.clone()));
        std::fs::write(d.path().join("readme.txt"), "text").unwrap();
        assert_eq!(
            check_choice(&d.path().join("readme.txt")),
            Err(NOT_A_BROWSER)
        );
        assert_eq!(check_choice(&d.path().join("gone")), Err(NOT_A_BROWSER));
    }
}
