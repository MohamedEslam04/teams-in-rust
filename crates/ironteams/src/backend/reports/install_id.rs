//! The install id: 32 random hex characters, made once a month per install.
//!
//! It links the reports of one install within a calendar month and nothing else: it is not
//! tied to an account, and a new month gives a new one. It lives in
//! `<data_dir>/reports/install-id-<YYYY-MM>` (mode 0600 on unix). Every account window of the
//! app is its own process and they share `<data_dir>`, so the file is made with `create_new`:
//! when two of them reach a new month together exactly one wins and the other reads its file.
//! The files of other months are deleted.
//!
//! These calls use files and may sleep a few milliseconds: not for a runtime thread.

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

use teams_proto::time::{iso_utc, now_ms};

use crate::backend::util::private_open_options;

const PREFIX: &str = "install-id-";
/// How many times a file another process just made is read while it is still empty.
const READ_TRIES: u32 = 5;
const READ_WAIT: Duration = Duration::from_millis(20);

/// The current month as `YYYY-MM` (UTC).
pub fn this_month() -> String {
    iso_utc(now_ms())[..7].to_owned()
}

/// A new id: a version 4 UUID without its hyphens (so it does not look like a GUID).
fn new_id() -> String {
    teams_proto::client::new_epid().replace('-', "")
}

/// Whether `id` is 32 lowercase hex characters.
fn is_valid(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The install id for `year_month` (`2026-12`): the one in `<data_dir>/reports` if it is there,
/// otherwise a new one that is saved first. If the file cannot be used the id is made fresh and
/// not saved, so a report is never held back for it; the next call tries again.
pub fn current(data_dir: &Path, year_month: &str) -> String {
    let dir = data_dir.join("reports");
    let name = format!("{PREFIX}{year_month}");
    match read_or_create(&dir, &dir.join(&name)) {
        Ok(id) => {
            remove_other_months(&dir, &name);
            id
        }
        Err(err) => {
            tracing::warn!(%err, "reports: the install id file is not usable");
            new_id()
        }
    }
}

fn read_or_create(dir: &Path, path: &Path) -> io::Result<String> {
    fs::create_dir_all(dir)?;
    let fresh = new_id();
    match private_open_options()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(mut file) => {
            file.write_all(fresh.as_bytes())?;
            Ok(fresh)
        }
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => read_existing(path, &fresh),
        Err(err) => Err(err),
    }
}

/// The id in a file that exists. Another process may have made it a moment ago and not written
/// yet, so an empty file is read again a few times; a file that stays unusable is overwritten
/// with `fresh`.
fn read_existing(path: &Path, fresh: &str) -> io::Result<String> {
    for attempt in 0..READ_TRIES {
        if let Ok(text) = fs::read_to_string(path) {
            let id = text.trim();
            if is_valid(id) {
                return Ok(id.to_owned());
            }
        }
        if attempt + 1 < READ_TRIES {
            std::thread::sleep(READ_WAIT);
        }
    }
    private_open_options()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?
        .write_all(fresh.as_bytes())?;
    Ok(fresh.to_owned())
}

/// Deletes every install id file except `keep`.
fn remove_other_months(dir: &Path, keep: &str) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let file = entry.file_name();
        let Some(file) = file.to_str() else {
            continue;
        };
        if file.starts_with(PREFIX) && file != keep {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_id_is_32_lowercase_hex_characters() {
        let tmp = tempfile::tempdir().unwrap();
        let id = current(tmp.path(), "2026-12");
        assert!(is_valid(&id), "{id}");
        assert!(!id.contains('-'));
    }

    #[test]
    fn two_calls_in_the_same_month_give_one_id() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(
            current(tmp.path(), "2026-12"),
            current(tmp.path(), "2026-12")
        );
    }

    #[test]
    fn a_new_month_gives_a_new_id_and_deletes_the_old_file() {
        let tmp = tempfile::tempdir().unwrap();
        let december = current(tmp.path(), "2026-12");
        let january = current(tmp.path(), "2027-01");
        assert_ne!(december, january);
        let dir = tmp.path().join("reports");
        assert!(!dir.join("install-id-2026-12").exists());
        assert_eq!(
            fs::read_to_string(dir.join("install-id-2027-01")).unwrap(),
            january
        );
    }

    #[test]
    fn a_file_another_window_made_is_read_not_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("reports");
        fs::create_dir_all(&dir).unwrap();
        let theirs = "f".repeat(32);
        fs::write(dir.join("install-id-2026-12"), &theirs).unwrap();
        assert_eq!(current(tmp.path(), "2026-12"), theirs);
    }

    #[test]
    fn a_file_with_nothing_usable_in_it_is_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("reports");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("install-id-2026-12"), "not an id").unwrap();
        let id = current(tmp.path(), "2026-12");
        assert!(is_valid(&id));
        assert_eq!(current(tmp.path(), "2026-12"), id);
    }

    #[test]
    fn other_files_in_the_folder_stay() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("reports");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("other.txt"), "x").unwrap();
        current(tmp.path(), "2026-12");
        assert!(dir.join("other.txt").exists());
    }

    #[test]
    fn this_month_looks_like_year_dash_month() {
        let month = this_month();
        let b = month.as_bytes();
        assert_eq!(b.len(), 7, "{month}");
        assert_eq!(b[4], b'-');
        assert!(
            b.iter()
                .enumerate()
                .all(|(i, c)| i == 4 || c.is_ascii_digit())
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        current(tmp.path(), "2026-12");
        let mode = fs::metadata(tmp.path().join("reports/install-id-2026-12"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
