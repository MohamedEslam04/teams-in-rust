//! Where "Save as" starts: the folder the user saved to last, else the Downloads folder.
//!
//! The folder is kept in a one-line file next to the preferences (`last_save_folder`), so every
//! save dialog of the app (a file card, a picture, a OneDrive file, a calendar file) opens in the
//! place the user chose the time before.

use std::path::{Path, PathBuf};

/// The file in the config folder that holds the last folder saved to.
const FILE: &str = "last_save_folder";

/// The folder a save dialog opens in.
pub(crate) fn start_dir() -> PathBuf {
    let config = session::Paths::new().ok().map(|p| p.config_dir);
    start_dir_in(config.as_deref())
}

/// A save dialog for `name`, opened in [`start_dir`]. The caller says what it saved with
/// [`remember`] once the user has picked a place.
pub(crate) fn dialog(name: &str) -> rfd::AsyncFileDialog {
    rfd::AsyncFileDialog::new()
        .set_directory(start_dir())
        .set_file_name(name)
}

/// Asks where to save `name`: the native Save dialog, opened in [`start_dir`], with the name
/// filled in. `None` when the user cancels. The folder chosen is kept for the next dialog. Demo
/// mode and tests have no dialog and answer `None`.
pub(crate) async fn ask(name: &str) -> Option<PathBuf> {
    if crate::external::suppressed() {
        return None;
    }
    let path = dialog(name).save_file().await?.path().to_path_buf();
    remember(&path);
    Some(path)
}

/// Keeps the folder of `saved` (a file the user chose) for the next dialog. A failure only means
/// the next dialog opens in Downloads again.
pub(crate) fn remember(saved: &Path) {
    if let Some(folder) = saved.parent() {
        remember_folder(folder);
    }
}

/// Keeps `folder` (one the user picked to save several files into) for the next dialog.
pub(crate) fn remember_folder(folder: &Path) {
    if let Ok(paths) = session::Paths::new() {
        remember_in(&paths.config_dir, folder);
    }
}

/// The remembered folder if it still exists, else the Downloads folder.
fn start_dir_in(config: Option<&Path>) -> PathBuf {
    config
        .and_then(|c| std::fs::read_to_string(c.join(FILE)).ok())
        .map(|s| PathBuf::from(s.trim()))
        .filter(|p| !p.as_os_str().is_empty() && p.is_dir())
        .unwrap_or_else(diag::default_output_dir)
}

fn remember_in(config: &Path, folder: &Path) {
    if folder.as_os_str().is_empty() {
        return;
    }
    let result = std::fs::create_dir_all(config)
        .and_then(|()| std::fs::write(config.join(FILE), folder.to_string_lossy().as_bytes()));
    if let Err(err) = result {
        tracing::debug!(%err, "could not remember the save folder");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ironteams-save-as-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn nothing_remembered_starts_in_downloads() {
        let config = temp("none");
        assert_eq!(start_dir_in(Some(&config)), diag::default_output_dir());
        assert_eq!(start_dir_in(None), diag::default_output_dir());
        let _ = std::fs::remove_dir_all(&config);
    }

    #[test]
    fn the_folder_saved_to_last_is_where_the_next_dialog_starts() {
        let config = temp("kept-config");
        let chosen = temp("kept-folder");
        remember_in(&config, &chosen);
        assert_eq!(start_dir_in(Some(&config)), chosen);
        let other = temp("kept-other");
        remember_in(&config, &other);
        assert_eq!(start_dir_in(Some(&config)), other);
        for d in [config, chosen, other] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_folder_that_is_gone_falls_back_to_downloads() {
        let config = temp("gone-config");
        let chosen = temp("gone-folder");
        remember_in(&config, &chosen);
        std::fs::remove_dir_all(&chosen).unwrap();
        assert_eq!(start_dir_in(Some(&config)), diag::default_output_dir());
        let _ = std::fs::remove_dir_all(&config);
    }

    #[test]
    fn a_damaged_file_falls_back_to_downloads() {
        let config = temp("bad");
        std::fs::write(config.join(FILE), "\n").unwrap();
        assert_eq!(start_dir_in(Some(&config)), diag::default_output_dir());
        let _ = std::fs::remove_dir_all(&config);
    }
}
