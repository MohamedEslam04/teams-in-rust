//! Where preferences live and how they are read and written.

use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// Same app name `session` uses for `directories::ProjectDirs`.
const APP: &str = "ironteams";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no home directory to keep preferences in")]
    NoHome,
    #[error("could not write preferences: {0}")]
    Io(#[from] std::io::Error),
    #[error("could not encode preferences: {0}")]
    Encode(#[from] serde_json::Error),
}

/// The app config directory (`~/.config/ironteams`). `IRONTEAMS_HOME` overrides it, exactly as
/// `session::Paths` does, so tests and the other crates agree on the location.
pub fn config_dir() -> Result<PathBuf, Error> {
    if let Ok(home) = compat::var("IRONTEAMS_HOME") {
        return Ok(PathBuf::from(home).join("config"));
    }
    compat::migrate_legacy_dirs();
    let d = directories::ProjectDirs::from("", "", APP).ok_or(Error::NoHome)?;
    Ok(d.config_dir().to_path_buf())
}

/// Reads a JSON preferences file. A missing or corrupt file gives the defaults.
pub(crate) fn load_json<T: DeserializeOwned + Default>(path: &Path) -> T {
    let file = path.file_name().and_then(|n| n.to_str()).unwrap_or("prefs");
    // A save not on disk yet is what the file holds (`deferred`).
    let bytes = match crate::deferred::read_file(path) {
        Ok(bytes) => bytes,
        Err(err) => {
            if err.kind() == std::io::ErrorKind::NotFound {
                tracing::debug!(
                    file,
                    "appearance: no preferences file yet, using the defaults"
                );
            } else {
                tracing::warn!(%err, file, "appearance: cannot read the preferences file, using the defaults");
            }
            return T::default();
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(value) => {
            tracing::debug!(file, "appearance: preferences loaded");
            value
        }
        Err(err) => {
            tracing::warn!(%err, file, "appearance: the preferences file is corrupt, using the defaults");
            T::default()
        }
    }
}

/// The largest file [`read_object_or_bad`] takes: 1 MiB.
pub(crate) const MAX_OBJECT_BYTES: usize = 1024 * 1024;

/// What a loader dropped, for the caller to log.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LoadNote {
    /// Custom entries left out (unreadable, a bad id or name, a repeated id, or over the limit).
    pub skipped: usize,
    /// The file was over 1 MiB or not a JSON object and was renamed `<name>.bad`.
    pub renamed_bad: bool,
}

/// The JSON object a file holds, for a loader that checks each field and entry itself
/// (`themes.json`, `styles.json`). A missing or unreadable file gives `None` and is left alone; a
/// file over 1 MiB or not a JSON object is renamed `<name>.bad` (replacing an older one), so what
/// it held is never overwritten, and gives `None`.
pub(crate) fn read_object_or_bad(path: &Path) -> (Option<Map<String, Value>>, LoadNote) {
    let mut note = LoadNote::default();
    let file = path.file_name().and_then(|n| n.to_str()).unwrap_or("prefs");
    // A save not on disk yet is what the file holds (`deferred`).
    let bytes = match crate::deferred::read_file(path) {
        Ok(bytes) => bytes,
        Err(err) => {
            if err.kind() == std::io::ErrorKind::NotFound {
                tracing::debug!(file, "appearance: no file yet, using the defaults");
            } else {
                tracing::warn!(%err, file, "appearance: cannot read the file, using the defaults");
            }
            return (None, note);
        }
    };
    let object = if bytes.len() > MAX_OBJECT_BYTES {
        None
    } else {
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(Value::Object(obj)) => Some(obj),
            _ => None,
        }
    };
    if object.is_some() {
        return (object, note);
    }
    let mut bad = path.as_os_str().to_owned();
    bad.push(".bad");
    match std::fs::rename(path, bad) {
        Ok(()) => {
            note.renamed_bad = true;
            tracing::warn!(
                file,
                size = bytes.len(),
                "appearance: the file is over 1 MiB or not a JSON object, kept as <file>.bad"
            );
        }
        Err(err) => tracing::warn!(
            %err,
            file,
            "appearance: the file is over 1 MiB or not a JSON object and could not be renamed"
        ),
    }
    (None, note)
}

/// Writes JSON atomically: a temp file in the same directory, flushed, then renamed over the
/// target; in the app on the writer thread, so the caller never waits for the disk (`deferred`).
pub(crate) fn save_json<T: Serialize>(path: &Path, value: &T) -> Result<(), Error> {
    let mut body = serde_json::to_vec_pretty(value)?;
    body.push(b'\n');
    Ok(crate::deferred::write_file(path, body)?)
}

/// A field that falls back to its default when the stored value has the wrong shape, so one
/// bad field (a value from a newer or older version) does not throw away the rest of the file.
pub(crate) fn lenient<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(T::deserialize(v).unwrap_or_else(|err| {
        // Only the category: the message can quote the stored value.
        tracing::warn!(
            category = ?err.classify(),
            "appearance: a stored preference has the wrong shape, using its default"
        );
        T::default()
    }))
}

/// Adds `path`, `load`, `load_from`, `save` and `save_to` to a preferences type that is
/// `Default + Serialize + DeserializeOwned`, kept in `$file` in the config dir.
macro_rules! prefs_file {
    ($ty:ty, $file:expr) => {
        impl $ty {
            /// Where the file lives (in the app config dir).
            pub fn path() -> Result<std::path::PathBuf, $crate::store::Error> {
                Ok($crate::store::config_dir()?.join($file))
            }

            /// Loads the preferences; a missing or corrupt file, or no home, gives the defaults.
            pub fn load() -> Self {
                Self::path()
                    .map(|p| Self::load_from(&p))
                    .unwrap_or_else(|err| {
                        tracing::warn!(%err, "appearance: no preferences folder, using the defaults");
                        Self::default()
                    })
            }

            pub fn load_from(path: &std::path::Path) -> Self {
                $crate::store::load_json(path)
            }

            /// Saves atomically (temp file, then rename).
            pub fn save(&self) -> Result<(), $crate::store::Error> {
                self.save_to(&Self::path()?)
            }

            pub fn save_to(&self, path: &std::path::Path) -> Result<(), $crate::store::Error> {
                $crate::store::save_json(path, self)
            }
        }
    };
}
pub(crate) use prefs_file;

#[cfg(test)]
mod tests {
    use super::*;

    /// A JSON object of exactly `len` bytes: `{"a":"xxx…"}`.
    fn object_of(len: usize) -> Vec<u8> {
        let mut body = br#"{"a":""#.to_vec();
        body.resize(len - 2, b'x');
        body.extend_from_slice(br#""}"#);
        assert_eq!(body.len(), len);
        body
    }

    #[test]
    fn a_file_of_exactly_1_mib_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("styles.json");
        std::fs::write(&path, object_of(MAX_OBJECT_BYTES)).unwrap();
        let (obj, note) = read_object_or_bad(&path);
        let obj = obj.expect("read");
        assert_eq!(obj["a"].as_str().map(str::len), Some(MAX_OBJECT_BYTES - 8));
        assert_eq!(note, LoadNote::default());
        assert!(path.exists());
    }

    #[test]
    fn one_byte_more_is_renamed_bad() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("styles.json");
        let body = object_of(MAX_OBJECT_BYTES + 1);
        std::fs::write(&path, &body).unwrap();
        let (obj, note) = read_object_or_bad(&path);
        assert_eq!(obj, None);
        assert!(note.renamed_bad);
        assert_eq!(note.skipped, 0);
        assert!(!path.exists());
        assert_eq!(
            std::fs::read(dir.path().join("styles.json.bad")).unwrap(),
            body
        );
    }

    #[test]
    fn a_missing_file_gives_none_and_no_note() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("styles.json");
        let (obj, note) = read_object_or_bad(&path);
        assert_eq!(obj, None);
        assert_eq!(note, LoadNote::default());
        assert!(!dir.path().join("styles.json.bad").exists());
    }

    #[test]
    fn a_file_that_is_not_an_object_is_renamed_bad() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("styles.json");
        let bodies: [&[u8]; 3] = [b"{ not json", b"[1, 2]", b"\"text\""];
        for body in bodies {
            std::fs::write(&path, body).unwrap();
            let (obj, note) = read_object_or_bad(&path);
            assert_eq!(obj, None);
            assert!(note.renamed_bad);
            assert_eq!(
                std::fs::read(dir.path().join("styles.json.bad")).unwrap(),
                body
            );
        }
    }
}
