//! The file viewer's disk cache: the bytes of opened files (and the PDFs Graph made of Office
//! files), so opening a file again is instant and costs no memory while the viewer is closed.
//!
//! The files live in the account's media cache (`media/viewer/`), so Settings > Storage counts
//! them and "Clear media cache" empties them. A file is named for its drive, item, modified
//! time and variant ([`key`]): a changed file gets a new name and the old one ages out. The
//! folder stays under [`CAP_BYTES`] by deleting the least recently used files ([`to_evict`]);
//! a read touches the file's modified time. Files over `MAX_OPEN_BYTES` are never kept.
//!
//! The disk functions block: call them from `spawn_blocking`.

use super::{DriveItem, MAX_OPEN_BYTES};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What the viewer's files may take on disk together.
pub(super) const CAP_BYTES: u64 = 300 * 1024 * 1024;
/// The file as stored in the drive.
pub(super) const FILE: &str = "file";
/// The PDF Graph made of an Office file.
pub(super) const PDF: &str = "pdf";
/// The folder, in the account's media cache.
const DIR: &str = "viewer";

/// The cache name of one version of an item: a hash, so no id or name reaches the disk. `None`
/// when the item cannot be told apart from another version of itself (no ids, no modified
/// time).
pub(super) fn key(
    drive_id: &str,
    item_id: &str,
    modified_ms: i64,
    variant: &str,
) -> Option<String> {
    if item_id.is_empty() || modified_ms <= 0 {
        return None;
    }
    let digest = Sha256::digest(format!(
        "{drive_id}\u{1f}{item_id}\u{1f}{modified_ms}\u{1f}{variant}"
    ));
    Some(digest.iter().map(|b| format!("{b:02x}")).collect())
}

/// Whether a file of `len` bytes is kept.
pub(super) fn cacheable(len: u64) -> bool {
    len > 0 && len <= MAX_OPEN_BYTES
}

/// A file of the cache: its name, size and last use.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Entry {
    pub name: String,
    pub len: u64,
    pub used: SystemTime,
}

/// The files to delete so the rest fits in `cap`: the least recently used first. `keep` (the
/// file just written) always stays.
pub(super) fn to_evict(entries: &[Entry], cap: u64, keep: &str) -> Vec<String> {
    let mut total: u64 = entries.iter().map(|e| e.len).sum();
    let mut oldest: Vec<&Entry> = entries.iter().filter(|e| e.name != keep).collect();
    oldest.sort_by_key(|e| e.used);
    let mut out = Vec::new();
    for e in oldest {
        if total <= cap {
            break;
        }
        total -= e.len;
        out.push(e.name.clone());
    }
    out
}

/// The cache folder of the running account and the name of `item` in it, or `None` when the
/// item cannot be cached (see [`key`]) or there is no cache folder.
pub(super) fn place(item: &DriveItem, variant: &str) -> Option<(PathBuf, String)> {
    let key = key(&item.drive_id, &item.id, item.modified_ms, variant)?;
    let account = crate::backend::cache::current_account_dir()?;
    Some((crate::backend::cache::media_dir(&account).join(DIR), key))
}

/// The kept bytes of `key`, its last use set to now.
pub(super) fn read(dir: &Path, key: &str) -> Option<Vec<u8>> {
    let path = dir.join(key);
    let len = fs::metadata(&path).ok()?.len();
    if !cacheable(len) {
        let _ = fs::remove_file(&path);
        return None;
    }
    let bytes = fs::read(&path).ok()?;
    // Best effort: a read-only cache is still a cache.
    if let Ok(file) = fs::File::options().write(true).open(&path) {
        let _ = file.set_modified(SystemTime::now());
    }
    Some(bytes)
}

/// Keeps `bytes` as `key` (written beside and renamed, so a reader never sees half a file),
/// then trims the folder to [`CAP_BYTES`]. A file that cannot be written is only logged.
pub(super) fn store(dir: &Path, key: &str, bytes: &[u8]) {
    if !cacheable(bytes.len() as u64) {
        return;
    }
    if let Err(err) = write(dir, key, bytes) {
        tracing::debug!(kind = ?err.kind(), bytes = bytes.len(), "viewer: file not cached");
        return;
    }
    let gone = to_evict(&list(dir), CAP_BYTES, key);
    let freed = gone
        .iter()
        .filter_map(|name| {
            let path = dir.join(name);
            let len = fs::metadata(&path).ok()?.len();
            fs::remove_file(&path).ok().map(|()| len)
        })
        .sum::<u64>();
    if freed > 0 {
        tracing::debug!(files = gone.len(), freed, "viewer: cache trimmed");
    }
}

fn write(dir: &Path, key: &str, bytes: &[u8]) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let path = dir.join(key);
    let tmp = path.with_extension("part");
    let mut file = fs::File::create(&tmp)?;
    let written = file.write_all(bytes).and_then(|()| file.flush());
    drop(file);
    match written.and_then(|()| fs::rename(&tmp, &path)) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            Err(err)
        }
    }
}

fn list(dir: &Path) -> Vec<Entry> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok().filter(fs::Metadata::is_file)?;
            Some(Entry {
                name: e.file_name().to_string_lossy().into_owned(),
                len: meta.len(),
                used: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_new_version_of_a_file_gets_a_new_name() {
        let a = key("b!d", "item1", 1_700_000_000_000, FILE).unwrap();
        assert_eq!(a.len(), 64, "a sha256 in hex");
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(
            key("b!d", "item1", 1_700_000_000_000, FILE),
            Some(a.clone())
        );
        assert_ne!(
            key("b!d", "item1", 1_700_000_000_001, FILE),
            Some(a.clone())
        );
        assert_ne!(key("b!d", "item1", 1_700_000_000_000, PDF), Some(a.clone()));
        assert_ne!(key("b!x", "item1", 1_700_000_000_000, FILE), Some(a));
        // Without an id or a modified time a stale copy could not be told from a fresh one.
        assert_eq!(key("b!d", "", 1_700_000_000_000, FILE), None);
        assert_eq!(key("b!d", "item1", 0, FILE), None);
    }

    #[test]
    fn only_files_up_to_the_open_limit_are_kept() {
        assert!(cacheable(1));
        assert!(cacheable(MAX_OPEN_BYTES));
        assert!(!cacheable(MAX_OPEN_BYTES + 1));
        assert!(!cacheable(0));
    }

    fn entry(name: &str, len: u64, age_s: u64) -> Entry {
        Entry {
            name: name.into(),
            len,
            used: SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 - age_s),
        }
    }

    #[test]
    fn the_least_recently_used_files_go_until_the_rest_fits() {
        let files = [
            entry("new", 40, 1),
            entry("old", 30, 100),
            entry("older", 20, 200),
            entry("mid", 10, 50),
        ];
        assert!(to_evict(&files, 100, "").is_empty(), "100 bytes fit");
        assert_eq!(to_evict(&files, 70, ""), ["older", "old"]);
        assert_eq!(to_evict(&files, 0, "new"), ["older", "old", "mid"]);
        assert!(to_evict(&[], 0, "").is_empty());
    }

    #[test]
    fn a_file_is_kept_read_back_and_trimmed_away_when_old() {
        let dir =
            std::env::temp_dir().join(format!("ironteams-viewer-cache-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        store(&dir, "a", b"hello");
        assert_eq!(read(&dir, "a").as_deref(), Some(&b"hello"[..]));
        assert_eq!(read(&dir, "missing"), None);
        assert!(!dir.join("a.part").exists(), "no half-written file stays");
        store(&dir, "empty", b"");
        assert!(!dir.join("empty").exists(), "nothing to keep");
        fs::remove_dir_all(&dir).unwrap();
    }
}
