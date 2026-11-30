//! Speech to text (docs/designs/speech-to-text.md): the commands of Settings > Speech to text and
//! the state behind them. The install, the setup check and the speed test are in
//! `speech_install.rs`; this module dispatches and owns the transcripts file.

use super::Engine;
use super::speech_install;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Commands of Settings > Speech to text.
#[derive(Debug, Clone)]
pub enum SpeechCmd {
    /// The page opened: check the computer, read the installed files and `choice.json`.
    LoadStatus,
    /// Download the helper builds, the VAD model and the model, then run the speed test.
    Download,
    /// Stop a running download or speed test; the partial file stays, so Download resumes.
    CancelDownload,
    /// Delete the helper folders, the models and `choice.json`; transcripts stay.
    Remove,
    RunSpeedTest,
    /// Delete this account's transcripts file.
    DeleteTranscripts,
}

/// The engine's speech-to-text state (`Engine.speech`).
#[derive(Default)]
pub(super) struct State {
    pub install: speech_install::Install,
}

/// Deletes a SQLite file with its `-wal` and `-shm` files; missing ones are fine.
pub(super) fn delete_db_files(path: &Path) -> std::io::Result<()> {
    for suffix in ["", "-wal", "-shm"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        if let Err(e) = std::fs::remove_file(PathBuf::from(name))
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(e);
        }
    }
    Ok(())
}

impl Engine {
    pub(super) async fn speech_cmd(self: &Arc<Self>, c: SpeechCmd) -> anyhow::Result<()> {
        match c {
            SpeechCmd::LoadStatus => self.speech_load_status().await,
            SpeechCmd::Download => self.speech_download(),
            SpeechCmd::CancelDownload => self.speech_cancel(),
            SpeechCmd::Remove => self.speech_remove().await,
            SpeechCmd::RunSpeedTest => self.speech_start_test(),
            SpeechCmd::DeleteTranscripts => self.speech_delete_transcripts().await,
        }
        Ok(())
    }

    /// This account's transcripts file (`transcripts[-<label>[-<tenant>]].sqlite`).
    pub(super) fn transcripts_path(&self) -> Option<PathBuf> {
        let paths = self.cache_paths()?;
        Some(paths.transcripts_path_for(&self.cfg.lock().unwrap()))
    }

    /// How many transcripts are stored; 0 when the file is missing or unreadable.
    pub(super) async fn count_transcripts(&self) -> u64 {
        let Some(path) = self.transcripts_path() else {
            return 0;
        };
        tokio::task::spawn_blocking(move || {
            stt::db::TranscriptDb::open_ro(&path).and_then(|db| match db {
                Some(db) => db.count_by_status().map(|(done, none)| done + none),
                None => Ok(0),
            })
        })
        .await
        .unwrap_or(Ok(0))
        .unwrap_or_else(|err| {
            tracing::warn!(%err, "speech: could not count the transcripts");
            0
        })
    }

    /// "Delete transcripts": the file and its `-wal` and `-shm`; the next transcript creates it
    /// again.
    async fn speech_delete_transcripts(self: &Arc<Self>) {
        let Some(path) = self.transcripts_path() else {
            return;
        };
        let done = tokio::task::spawn_blocking(move || delete_db_files(&path))
            .await
            .unwrap_or_else(|e| Err(std::io::Error::other(e)));
        match done {
            Ok(()) => self.ui.settings_notice("Deleted the transcripts.".into()),
            Err(err) => {
                tracing::warn!(%err, "speech: could not delete the transcripts");
                self.ui
                    .settings_notice(format!("Could not delete the transcripts: {err}"));
            }
        }
        self.speech_load_status().await;
    }
}
