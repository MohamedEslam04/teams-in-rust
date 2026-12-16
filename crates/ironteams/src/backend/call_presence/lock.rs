//! One call at a time across the account windows of the user.
//!
//! Each account runs in its own process (`instance.rs`), so two windows could both be in a call,
//! or ring over each other. While a call is connected the window holds an exclusive advisory lock
//! on `call.lock` in the data folder (shared by every account); another window that finds the
//! lock held knows the user is busy, rings a new call as call waiting (the toast can only decline
//! it) and places none. The lock goes with the process, so a crash frees it by itself.
//!
//! An account whose window is not open cannot ring at all: it has no calling connection. The
//! missed call is in that account's call log and chat, which show it the next time it opens.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;
use std::sync::Mutex;

const LOCK_FILE: &str = "call.lock";

/// This process's hold on the lock file.
pub struct CallLock {
    held: Mutex<Option<File>>,
}

impl Default for CallLock {
    fn default() -> Self {
        Self::new()
    }
}

impl CallLock {
    pub const fn new() -> Self {
        Self {
            held: Mutex::new(None),
        }
    }

    /// Takes the lock at `path`. False when another process holds it (two windows connected at
    /// once; this one carries on without) or the file cannot be opened.
    pub fn hold(&self, path: &Path) -> bool {
        let mut held = self.held.lock().unwrap();
        if held.is_some() {
            return true;
        }
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let Ok(file) = super::super::util::private_open_options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
        else {
            return false;
        };
        match file.try_lock() {
            Ok(()) => {
                *held = Some(file);
                true
            }
            Err(_) => false,
        }
    }

    /// Lets the lock go.
    pub fn release(&self) {
        if let Some(file) = self.held.lock().unwrap().take() {
            let _ = file.unlock();
        }
    }

    /// Whether another process holds the lock at `path`. Reads only: a missing file is not held,
    /// and a lock found free is let go at once. This process's own hold is not "elsewhere".
    #[cfg_attr(not(feature = "calls"), allow(dead_code))]
    pub fn held_elsewhere(&self, path: &Path) -> bool {
        if self.held.lock().unwrap().is_some() {
            return false;
        }
        let Ok(file) = OpenOptions::new().read(true).write(true).open(path) else {
            return false;
        };
        match file.try_lock() {
            Ok(()) => {
                let _ = file.unlock();
                false
            }
            Err(TryLockError::WouldBlock) => true,
            Err(TryLockError::Error(_)) => false,
        }
    }
}

#[cfg(not(test))]
static LOCK: CallLock = CallLock::new();

/// The lock file of the data folder every account window shares.
#[cfg(not(test))]
fn path() -> Option<std::path::PathBuf> {
    session::Paths::new()
        .ok()
        .map(|p| p.data_dir.join(LOCK_FILE))
}

/// A call is connected here (`busy`) or over.
#[cfg(not(test))]
pub fn set_busy(busy: bool) {
    if !busy {
        LOCK.release();
    } else if let Some(p) = path() {
        LOCK.hold(&p);
    }
}

/// Tests never touch the data folder.
#[cfg(test)]
pub fn set_busy(_busy: bool) {}

/// Whether the user is in a call in another account window.
#[cfg(all(feature = "calls", not(test)))]
pub fn busy_elsewhere() -> bool {
    path().is_some_and(|p| LOCK.held_elsewhere(&p))
}

#[cfg(all(feature = "calls", test))]
pub fn busy_elsewhere() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_in_a_call_makes_the_other_window_busy_elsewhere() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("data").join(LOCK_FILE);
        // Two locks in one process stand for two windows: an open file has its own lock.
        let (a, b) = (CallLock::new(), CallLock::new());
        assert!(!b.held_elsewhere(&file), "no file: nobody is in a call");
        assert!(a.hold(&file));
        assert!(b.held_elsewhere(&file));
        assert!(!a.held_elsewhere(&file), "its own call is not elsewhere");
        // The busy window holds it once, however often it is told.
        assert!(a.hold(&file));
        a.release();
        assert!(!b.held_elsewhere(&file), "the call ended");
        assert!(b.hold(&file));
        assert!(a.held_elsewhere(&file));
    }

    #[test]
    fn a_second_window_cannot_take_a_held_lock() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(LOCK_FILE);
        let (a, b) = (CallLock::new(), CallLock::new());
        assert!(a.hold(&file));
        assert!(!b.hold(&file));
        assert!(!b.held_elsewhere(&dir.path().join("none")));
    }
}
