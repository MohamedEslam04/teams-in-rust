//! The pre-join screen's mic and camera switches, as the user last left them. The next meeting's
//! pre-join screen starts from them (someone who joins muted keeps joining muted), and they
//! survive a restart in the config dir. "Don't use audio" and "Add this device" turn the mic off
//! for one join only, so they are not kept as the mic choice.

use std::path::Path;

use serde::{Deserialize, Serialize};

const FILE: &str = "prejoin.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrejoinPrefs {
    /// The pre-join "Microphone" switch.
    pub mic: bool,
    /// The pre-join "Camera" switch.
    pub camera: bool,
}

impl Default for PrejoinPrefs {
    /// Teams' own first-time default: the mic on, the camera off.
    fn default() -> Self {
        PrejoinPrefs {
            mic: true,
            camera: false,
        }
    }
}

impl PrejoinPrefs {
    /// From `dir` (the config dir); defaults when the file is missing or broken.
    pub fn load(dir: &Path) -> Self {
        crate::backend::settings::read_json(&dir.join(FILE))
    }

    pub fn save(&self, dir: &Path) -> anyhow::Result<()> {
        Ok(crate::backend::settings::write_json(
            &dir.join(FILE),
            &serde_json::to_value(self)?,
        )?)
    }

    /// The saved choice, from the config dir (defaults in tests).
    pub(super) fn saved() -> Self {
        #[cfg(not(test))]
        if let Ok(p) = session::Paths::new() {
            return Self::load(&p.config_dir);
        }
        Self::default()
    }

    /// Keeps the choice in the config dir (not in tests).
    pub(super) fn keep(&self) {
        #[cfg(not(test))]
        if let Ok(p) = session::Paths::new()
            && let Err(e) = self.save(&p.config_dir)
        {
            tracing::warn!(%e, "pre-join: mic and camera choice not saved");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_gives_the_mic_on_and_the_camera_off() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(PrejoinPrefs::load(dir.path()), PrejoinPrefs::default());
        assert!(PrejoinPrefs::default().mic);
        assert!(!PrejoinPrefs::default().camera);
    }

    #[test]
    fn the_choice_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let p = PrejoinPrefs {
            mic: false,
            camera: true,
        };
        p.save(dir.path()).unwrap();
        assert_eq!(PrejoinPrefs::load(dir.path()), p);
    }
}
