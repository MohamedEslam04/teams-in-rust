//! Whether IronTeams was updated after this server started. An AI app keeps the server it started
//! until its session ends, so after an update it still runs the old code, without the tools and
//! fixes added since, and nothing says so. The server notes the installed file (the AppImage file
//! when `APPIMAGE` is set, else its own program file) when it starts and compares it again later.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What every draft and list says once the installed file changed.
pub const UPDATED: &str = "Note: IronTeams was updated after this MCP server started, so this server still runs the old version and tools or fixes added since are missing. Tell the user to end this AI app session and start a new one (and to reopen IronTeams) to use the new version.";

/// The installed file and how it looked when the server started.
#[derive(Debug)]
pub struct Install {
    path: Option<PathBuf>,
    at_start: Option<(SystemTime, u64)>,
}

impl Install {
    /// This process's install: the AppImage file, or the program file.
    pub fn this() -> Install {
        let appimage = std::env::var_os("APPIMAGE")
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty());
        Install::at(appimage.or_else(|| std::env::current_exe().ok()))
    }

    pub fn at(path: Option<PathBuf>) -> Install {
        let at_start = path.as_deref().and_then(stamp);
        Install { path, at_start }
    }

    /// True when the file is now another one (time or size changed). A file that cannot be read
    /// now, or could not be at the start, says nothing.
    pub fn replaced(&self) -> bool {
        match (self.at_start, self.path.as_deref().and_then(stamp)) {
            (Some(then), Some(now)) => then != now,
            _ => false,
        }
    }

    /// [`UPDATED`] when the install was replaced.
    pub fn note(&self) -> Option<&'static str> {
        self.replaced().then_some(UPDATED)
    }
}

fn stamp(p: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replaced_file_is_noticed_and_an_unchanged_or_missing_one_is_not() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("IronTeams.AppImage");
        std::fs::write(&f, b"old").unwrap();
        let i = Install::at(Some(f.clone()));
        assert!(!i.replaced());
        assert_eq!(i.note(), None);
        std::fs::write(&f, b"newer build").unwrap();
        assert!(i.replaced());
        assert_eq!(i.note(), Some(UPDATED));
        // Gone for a moment (an updater swapping it): no note.
        std::fs::remove_file(&f).unwrap();
        assert!(!i.replaced());
        assert!(!Install::at(None).replaced());
        assert!(!Install::at(Some(d.path().join("never"))).replaced());
    }
}
