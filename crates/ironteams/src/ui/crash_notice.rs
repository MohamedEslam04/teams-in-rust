//! The crash reports notice (docs/designs/crash-reports.md, "Notice"): "IronTeams now sends short
//! crash reports. …" over the conversation, with "Turn off", "Privacy settings" and a close button
//! (`NoticeBanner`'s `crash-notice` mode, wired in `ui/app.slint`).
//!
//! It is due while crash reports are on and `crash_notice` in `general.json` is below
//! [`CRASH_NOTICE`]. Showing it writes [`CRASH_NOTICE`] there at once: from then on the send gate
//! lets reports go, in every account window. Another notice may go over it; when that one closes
//! it is back, until one of its buttons or its close button is pressed. "Turn off" sends the
//! Settings switch's command (`crash-reports` 0).

use std::path::Path;

use appearance::GeneralPrefs;

use crate::AppWindow;
use crate::backend::reports::crash::CRASH_NOTICE;

/// Whether the notice is due with these preferences.
fn due(prefs: &GeneralPrefs) -> bool {
    prefs.crash_reports && prefs.crash_notice < CRASH_NOTICE
}

/// Shows the notice when it is due and records that it was shown in `general.json` under
/// `config_dir`. Returns whether it showed. A record that cannot be written still shows it; the
/// gate then keeps waiting, so nothing is sent before a later start records it.
pub fn show_if_due(w: &AppWindow, config_dir: &Path) -> bool {
    let path = config_dir.join(appearance::general::FILE_NAME);
    let mut prefs = GeneralPrefs::load_from(&path);
    if !due(&prefs) {
        return false;
    }
    prefs.crash_notice = CRASH_NOTICE;
    if let Err(err) = prefs.save_to(&path) {
        tracing::warn!(%err, "crash reports: could not record that the notice was shown");
    } else {
        tracing::info!("crash reports: the notice was shown");
    }
    w.set_crash_notice(true);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notice_is_due_once_and_only_while_crash_reports_are_on() {
        let fresh = GeneralPrefs::default();
        assert!(due(&fresh));
        let shown = GeneralPrefs {
            crash_notice: CRASH_NOTICE,
            ..GeneralPrefs::default()
        };
        assert!(!due(&shown));
        let off = GeneralPrefs {
            crash_reports: false,
            ..GeneralPrefs::default()
        };
        assert!(!due(&off));
    }
}
