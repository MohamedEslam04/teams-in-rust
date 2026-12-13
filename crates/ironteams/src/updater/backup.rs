//! A copy of the message caches and the settings before a new version touches them.
//!
//! `last-version` in the data dir names the version that ran last. When a different version
//! starts, before anything opens the store (whose schema migrations only go forward) or the
//! config, the SQLite files of the data dir and the files of the config dir are copied to
//! `backup-<old version>/` in the data dir. Only the two newest backups are kept. Going back to
//! an older version (after a crash loop) restores that version's backup when there is one, so it
//! does not meet a schema it cannot read.

use std::io;
use std::path::{Path, PathBuf};

/// The file naming the version that ran last.
pub const MARKER: &str = "last-version";
const PREFIX: &str = "backup-";
/// Backups kept, newest first.
pub const KEEP: usize = 2;
const SEQ: &str = "seq";

/// What [`on_start`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Same version as last time, or the first start.
    Nothing,
    /// The data of the version before was copied here.
    BackedUp(PathBuf),
    /// An older version started: its backup was put back (the newer data was backed up first).
    Restored(PathBuf),
}

/// Files of the data dir that belong in a backup: the caches and their WAL and SHM files.
/// A message cache to back up and restore. The transcripts files are left out: a downgrade keeps
/// them (an older IronTeams ignores them), and they are slow to rebuild.
fn is_db_file(name: &str) -> bool {
    !name.starts_with("transcripts")
        && (name.ends_with(".sqlite")
            || name.ends_with(".sqlite-wal")
            || name.ends_with(".sqlite-shm"))
}

fn files(dir: &Path, keep: impl Fn(&str) -> bool) -> io::Result<Vec<PathBuf>> {
    let mut out = vec![];
    match std::fs::read_dir(dir) {
        Ok(rd) => {
            for e in rd {
                let e = e?;
                let name = e.file_name().to_string_lossy().into_owned();
                if e.file_type()?.is_file() && keep(&name) {
                    out.push(e.path());
                }
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    out.sort();
    Ok(out)
}

fn copy_into(files: &[PathBuf], to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for f in files {
        if let Some(name) = f.file_name() {
            std::fs::copy(f, to.join(name))?;
        }
    }
    Ok(())
}

/// `backup-*` folders with their sequence numbers, newest first.
fn backups(data_dir: &Path) -> io::Result<Vec<(u64, PathBuf)>> {
    let mut out = vec![];
    let Ok(rd) = std::fs::read_dir(data_dir) else {
        return Ok(out);
    };
    for e in rd {
        let e = e?;
        if e.file_type()?.is_dir() && e.file_name().to_string_lossy().starts_with(PREFIX) {
            let seq = std::fs::read_to_string(e.path().join(SEQ))
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0);
            out.push((seq, e.path()));
        }
    }
    out.sort();
    out.reverse();
    Ok(out)
}

/// Copies the caches and the config to `backup-<version>` and keeps only the newest [`KEEP`].
/// A copy that fails half way (the disk is full) is removed again: a partial backup must never be
/// taken for a good one by a later downgrade.
pub fn back_up(paths: &session::Paths, version: &str) -> io::Result<PathBuf> {
    let dir = paths.data_dir.join(format!("{PREFIX}{version}"));
    let copied = copy_backup(paths, &dir);
    if copied.is_err() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    copied.map(|()| dir)
}

fn copy_backup(paths: &session::Paths, dir: &Path) -> io::Result<()> {
    let existing = backups(&paths.data_dir)?;
    let seq = existing.first().map_or(1, |(s, _)| s + 1);
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    copy_into(&files(&paths.data_dir, is_db_file)?, &dir.join("data"))?;
    copy_into(&files(&paths.config_dir, |_| true)?, &dir.join("config"))?;
    std::fs::write(dir.join(SEQ), seq.to_string())?;
    for (_, old) in backups(&paths.data_dir)?.into_iter().skip(KEEP) {
        std::fs::remove_dir_all(old)?;
    }
    Ok(())
}

/// Puts the caches and the config of `backup` back in place of the current ones.
fn restore(paths: &session::Paths, backup: &Path) -> io::Result<()> {
    // A WAL or SHM file of the newer cache must not meet the older database.
    for f in files(&paths.data_dir, is_db_file)? {
        std::fs::remove_file(f)?;
    }
    copy_into(&files(&backup.join("data"), |_| true)?, &paths.data_dir)?;
    copy_into(&files(&backup.join("config"), |_| true)?, &paths.config_dir)
}

fn older(a: &str, b: &str) -> bool {
    crate::update_check::is_newer(a, b)
}

/// Runs at every start, before the store or the config is opened: backs up (or, going back to
/// an older version, restores) when the version changed, then records `version` as the last.
///
/// The marker is written even when the backup failed (the error is returned after it): a disk
/// that is full or a file that cannot be copied would otherwise fail the same way, and copy the
/// same files again, at every start before the window shows. The backup stays before the store
/// opens because the store's schema migrations only go forward.
pub fn on_start(paths: &session::Paths, version: &str) -> io::Result<Outcome> {
    let marker = paths.data_dir.join(MARKER);
    let last = std::fs::read_to_string(&marker)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let outcome = match last {
        // The first start (or the first of a version that knows about backups): nothing to
        // compare with.
        None => Ok(Outcome::Nothing),
        Some(last) if last == version => Ok(Outcome::Nothing),
        Some(last) => switch_version(paths, version, &last),
    };
    let marked =
        std::fs::create_dir_all(&paths.data_dir).and_then(|()| std::fs::write(&marker, version));
    let outcome = outcome?;
    marked?;
    Ok(outcome)
}

fn switch_version(paths: &session::Paths, version: &str, last: &str) -> io::Result<Outcome> {
    let own = paths.data_dir.join(format!("{PREFIX}{version}"));
    // Going back: keep the newer data first, then put this version's back.
    let saved = back_up(paths, last)?;
    if older(version, last) && own.is_dir() {
        restore(paths, &own)?;
        Ok(Outcome::Restored(own))
    } else {
        Ok(Outcome::BackedUp(saved))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Home(PathBuf);

    impl Home {
        fn new(tag: &str) -> Home {
            let d = std::env::temp_dir().join(format!(
                "ironteams-backup-{tag}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&d);
            Home(d)
        }

        fn paths(&self) -> session::Paths {
            session::Paths {
                config_dir: self.0.join("config"),
                data_dir: self.0.join("data"),
                cache_dir: self.0.join("cache"),
            }
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write(dir: &Path, name: &str, body: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), body).unwrap();
    }

    fn read(p: PathBuf) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    fn backup_names(p: &session::Paths) -> Vec<String> {
        let mut v: Vec<String> = backups(&p.data_dir)
            .unwrap()
            .into_iter()
            .map(|(_, d)| d.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn the_first_start_and_the_same_version_back_up_nothing() {
        let h = Home::new("first");
        let p = h.paths();
        write(&p.data_dir, "cache.sqlite", "v1 data");
        assert_eq!(on_start(&p, "1.0.0").unwrap(), Outcome::Nothing);
        assert_eq!(read(p.data_dir.join(MARKER)), "1.0.0");
        assert_eq!(on_start(&p, "1.0.0").unwrap(), Outcome::Nothing);
        assert!(backup_names(&p).is_empty());
    }

    #[test]
    fn a_new_version_copies_the_caches_and_config_of_the_old_one_first() {
        let h = Home::new("upgrade");
        let p = h.paths();
        on_start(&p, "1.0.0").unwrap();
        write(&p.data_dir, "cache.sqlite", "v1 data");
        write(&p.data_dir, "cache.sqlite-wal", "v1 wal");
        write(&p.data_dir, "cache-work.sqlite", "work data");
        write(&p.data_dir, "launch.json", "not a cache");
        write(&p.config_dir, "config.json", "v1 config");
        write(&p.config_dir, "general.json", "{}");

        let dir = p.data_dir.join("backup-1.0.0");
        assert_eq!(
            on_start(&p, "1.1.0").unwrap(),
            Outcome::BackedUp(dir.clone())
        );
        assert_eq!(read(dir.join("data/cache.sqlite")), "v1 data");
        assert_eq!(read(dir.join("data/cache.sqlite-wal")), "v1 wal");
        assert_eq!(read(dir.join("data/cache-work.sqlite")), "work data");
        assert!(!dir.join("data/launch.json").exists(), "only the caches");
        assert_eq!(read(dir.join("config/config.json")), "v1 config");
        assert!(dir.join("config/general.json").exists());
        assert_eq!(read(p.data_dir.join(MARKER)), "1.1.0");
        // The originals stay where they are.
        assert_eq!(read(p.data_dir.join("cache.sqlite")), "v1 data");
    }

    #[test]
    fn only_the_last_two_backups_are_kept() {
        let h = Home::new("keep");
        let p = h.paths();
        write(&p.data_dir, "cache.sqlite", "data");
        for v in ["1.0.0", "1.1.0", "1.2.0", "1.3.0"] {
            on_start(&p, v).unwrap();
        }
        assert_eq!(backup_names(&p), ["backup-1.1.0", "backup-1.2.0"]);
        on_start(&p, "1.4.0").unwrap();
        assert_eq!(backup_names(&p), ["backup-1.2.0", "backup-1.3.0"]);
    }

    #[test]
    fn going_back_restores_that_versions_backup_after_saving_the_newer_data() {
        let h = Home::new("downgrade");
        let p = h.paths();
        write(&p.data_dir, "cache.sqlite", "v1 schema");
        write(&p.config_dir, "config.json", "v1 config");
        on_start(&p, "1.0.0").unwrap();
        on_start(&p, "1.1.0").unwrap();
        // 1.1.0 migrates the cache and leaves a WAL behind.
        write(&p.data_dir, "cache.sqlite", "v2 schema");
        write(&p.data_dir, "cache.sqlite-wal", "v2 wal");
        write(&p.config_dir, "config.json", "v2 config");

        let own = p.data_dir.join("backup-1.0.0");
        assert_eq!(on_start(&p, "1.0.0").unwrap(), Outcome::Restored(own));
        assert_eq!(read(p.data_dir.join("cache.sqlite")), "v1 schema");
        assert!(!p.data_dir.join("cache.sqlite-wal").exists());
        assert_eq!(read(p.config_dir.join("config.json")), "v1 config");
        let newer = p.data_dir.join("backup-1.1.0");
        assert_eq!(read(newer.join("data/cache.sqlite")), "v2 schema");
        assert_eq!(read(newer.join("config/config.json")), "v2 config");
        assert_eq!(read(p.data_dir.join(MARKER)), "1.0.0");
    }

    #[test]
    fn going_back_without_a_backup_only_saves_the_newer_data() {
        let h = Home::new("downgrade-none");
        let p = h.paths();
        write(&p.data_dir, "cache.sqlite", "v2 schema");
        std::fs::write(p.data_dir.join(MARKER), "2.0.0").unwrap();
        let saved = p.data_dir.join("backup-2.0.0");
        assert_eq!(on_start(&p, "1.0.0").unwrap(), Outcome::BackedUp(saved));
        assert_eq!(read(p.data_dir.join("cache.sqlite")), "v2 schema");
    }

    #[test]
    fn transcripts_files_are_neither_backed_up_nor_deleted_by_a_restore() {
        for name in [
            "transcripts.sqlite",
            "transcripts-work.sqlite-wal",
            "transcripts-work-00000000-0000-0000-0000-000000000001.sqlite-shm",
        ] {
            assert!(!is_db_file(name), "{name}");
        }
        for name in ["cache.sqlite", "cache-work.sqlite-wal", "cache.sqlite-shm"] {
            assert!(is_db_file(name), "{name}");
        }

        let h = Home::new("transcripts");
        let p = h.paths();
        write(&p.data_dir, "cache.sqlite", "v1 schema");
        on_start(&p, "1.0.0").unwrap();
        on_start(&p, "1.1.0").unwrap();
        write(&p.data_dir, "transcripts.sqlite", "made by 1.1.0");
        write(&p.data_dir, "transcripts.sqlite-wal", "its wal");
        let own = p.data_dir.join("backup-1.0.0");
        assert_eq!(on_start(&p, "1.0.0").unwrap(), Outcome::Restored(own));
        let newer = p.data_dir.join("backup-1.1.0/data");
        assert!(newer.join("cache.sqlite").exists());
        assert!(!newer.join("transcripts.sqlite").exists(), "not backed up");
        assert_eq!(read(p.data_dir.join("transcripts.sqlite")), "made by 1.1.0");
        assert_eq!(read(p.data_dir.join("transcripts.sqlite-wal")), "its wal");
    }

    #[test]
    fn a_failed_backup_still_records_the_version_and_is_not_tried_again() {
        let h = Home::new("fail");
        let p = h.paths();
        write(&p.data_dir, "cache.sqlite", "v1 data");
        on_start(&p, "1.0.0").unwrap();
        // The config dir cannot be read (a file stands in its place), after the caches were
        // copied: the backup fails half way.
        std::fs::write(&p.config_dir, "not a folder").unwrap();

        assert!(on_start(&p, "1.1.0").is_err(), "the failure is reported");
        assert_eq!(
            read(p.data_dir.join(MARKER)),
            "1.1.0",
            "marker written anyway"
        );
        assert!(backup_names(&p).is_empty(), "no partial backup is left");

        // The next start of the same version copies nothing.
        assert_eq!(on_start(&p, "1.1.0").unwrap(), Outcome::Nothing);
        assert!(backup_names(&p).is_empty());
    }

    #[test]
    fn a_partial_backup_is_not_restored_by_a_later_downgrade() {
        let h = Home::new("partial");
        let p = h.paths();
        write(&p.data_dir, "cache.sqlite", "v2 data");
        std::fs::write(p.data_dir.join(MARKER), "1.1.0").unwrap();
        std::fs::write(&p.config_dir, "not a folder").unwrap();
        // 1.1.0 -> 1.2.0 fails to back up 1.1.0's data.
        assert!(on_start(&p, "1.2.0").is_err());
        std::fs::remove_file(&p.config_dir).unwrap();
        // Back on 1.1.0: there is no backup of it to restore, and the data stays.
        assert!(matches!(
            on_start(&p, "1.1.0").unwrap(),
            Outcome::BackedUp(_)
        ));
        assert_eq!(read(p.data_dir.join("cache.sqlite")), "v2 data");
    }
}
