//! The ledger of replies by itself (docs/designs/mcp-auto-reply.md), in
//! `<data dir>/auto-replies.json`: which messages the AI already answered, or held an answer to,
//! without asking the user. Every server process of this computer shares it, so two AI sessions
//! never answer the same message twice and the limits hold for all of them together.
//!
//! A slot is taken before the send and stays taken when the send fails, because the message may
//! have arrived. The file holds hashes of chats, message ids and times, never any text. Whatever
//! goes wrong with it refuses the reply. The calls block (a lock, file reads and writes): run them
//! off the async threads.

use crate::held::write_private;
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// The ledger's name, in the data directory.
pub const FILE: &str = "auto-replies.json";
/// The file every process locks around a read and write of [`FILE`]. It is never removed; the
/// system frees the lock when its process ends.
const LOCK_FILE: &str = "auto-replies.lock";
const VERSION: u32 = 1;

/// The most replies by itself, and the most held ones, in one chat per hour.
pub const PER_CHAT: usize = 6;
/// The most replies by itself of one account per hour, all chats together.
pub const PER_ACCOUNT: usize = 20;
const HOUR_MS: i64 = 60 * 60 * 1000;
/// How long an entry is kept, and how old an unreadable ledger must be to be replaced.
const KEEP_MS: i64 = 24 * HOUR_MS;
/// A slot that is not done and younger than this is a reply on its way: the chat waits for it.
const IN_FLIGHT_MS: i64 = 30 * 1000;
/// How long to wait for another process that holds the lock.
const LOCK_WAIT: Duration = Duration::from_secs(2);

/// What a slot was taken for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Reply,
    Hold,
}

/// The message a slot is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    /// `label@tenant_id`.
    pub scope: String,
    /// The hash of the chat's id (`access_log::hash_id`).
    pub chat: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    scope: String,
    chat: String,
    message: String,
    at_ms: i64,
    kind: Kind,
    done: bool,
}

impl Entry {
    fn is(&self, s: &Slot) -> bool {
        self.scope == s.scope && self.chat == s.chat && self.message == s.message
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Ledger {
    version: u32,
    entries: Vec<Entry>,
}

/// Why a slot was not given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// This message already has a reply or a held one.
    AlreadyTaken,
    /// Another reply is on its way to this chat, or another process holds the ledger.
    Busy,
    ChatLimit,
    AccountLimit,
    /// The ledger cannot be read or written.
    Unusable,
}

impl Refused {
    /// The fixed text the AI gets.
    pub fn text(self) -> &'static str {
        match self {
            Refused::AlreadyTaken => {
                "This message was already answered, or an answer to it was already held or tried. It gets no second one by itself; use draft_message and ask the user."
            }
            Refused::Busy => {
                "Another reply is being sent in this chat right now, so nothing was sent. Read the chat again before you try once more."
            }
            Refused::ChatLimit => {
                "The limit for this chat is reached (6 in an hour), so nothing was sent. Use draft_message and ask the user."
            }
            Refused::AccountLimit => {
                "The limit of replies by itself is reached (20 in an hour), so nothing was sent. Use draft_message and ask the user."
            }
            Refused::Unusable => {
                "The record of replies by itself could not be used, so nothing was sent. Use draft_message and ask the user."
            }
        }
    }
}

/// Takes the one slot of a message, or says why not. The caller marks it done with [`finish`] once
/// the reply went out, failed or was given up.
pub fn take(data_dir: &Path, slot: &Slot, kind: Kind, now_ms: i64) -> Result<(), Refused> {
    let _lock = lock(data_dir)?;
    let path = data_dir.join(FILE);
    let mut ledger = load(&path)?;
    ledger
        .entries
        .retain(|e| now_ms.saturating_sub(e.at_ms) <= KEEP_MS);
    room(&ledger.entries, slot, kind, now_ms)?;
    ledger.entries.push(Entry {
        scope: slot.scope.clone(),
        chat: slot.chat.clone(),
        message: slot.message.clone(),
        at_ms: now_ms,
        kind,
        done: false,
    });
    save(&path, &ledger)
}

/// Marks a taken slot done, so the chat takes its next reply. A failure only means that the chat
/// waits [`IN_FLIGHT_MS`]; the slot stays taken either way.
pub fn finish(data_dir: &Path, slot: &Slot) {
    let marked = lock(data_dir).and_then(|_lock| {
        let path = data_dir.join(FILE);
        let mut ledger = load(&path)?;
        for e in ledger.entries.iter_mut().filter(|e| e.is(slot)) {
            e.done = true;
        }
        save(&path, &ledger)
    });
    if marked.is_err() {
        tracing::warn!("mcp: a finished reply by itself could not be marked in the ledger");
    }
}

/// Whether `entries` leave room for one more slot. A time in the future (the clock was set back)
/// counts as now.
fn room(entries: &[Entry], slot: &Slot, kind: Kind, now_ms: i64) -> Result<(), Refused> {
    if entries.iter().any(|e| e.is(slot)) {
        return Err(Refused::AlreadyTaken);
    }
    let younger = |e: &Entry, ms: i64| now_ms.saturating_sub(e.at_ms) < ms;
    let account: Vec<&Entry> = entries.iter().filter(|e| e.scope == slot.scope).collect();
    let chat: Vec<&Entry> = account
        .iter()
        .copied()
        .filter(|e| e.chat == slot.chat)
        .collect();
    if chat.iter().any(|e| !e.done && younger(e, IN_FLIGHT_MS)) {
        return Err(Refused::Busy);
    }
    let this_hour = |all: &[&Entry]| {
        all.iter()
            .filter(|e| e.kind == kind && younger(e, HOUR_MS))
            .count()
    };
    if this_hour(&chat) >= PER_CHAT {
        return Err(Refused::ChatLimit);
    }
    if kind == Kind::Reply && this_hour(&account) >= PER_ACCOUNT {
        return Err(Refused::AccountLimit);
    }
    Ok(())
}

/// The lock of the ledger, held until the file is dropped.
fn lock(data_dir: &Path) -> Result<File, Refused> {
    let open = || {
        std::fs::create_dir_all(data_dir)?;
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(data_dir.join(LOCK_FILE))
    };
    let file = open().map_err(unusable)?;
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if started.elapsed() < LOCK_WAIT => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(TryLockError::WouldBlock) => {
                tracing::warn!("mcp: another process holds the ledger of replies by itself");
                return Err(Refused::Busy);
            }
            Err(TryLockError::Error(e)) => return Err(unusable(e)),
        }
    }
}

fn unusable(e: std::io::Error) -> Refused {
    tracing::warn!(err = %e, "mcp: the ledger of replies by itself cannot be used");
    Refused::Unusable
}

/// The ledger; empty when there is none. One that cannot be understood refuses, until it is older
/// than [`KEEP_MS`]: nothing it could have held counts any more.
fn load(path: &Path) -> Result<Ledger, Refused> {
    let empty = Ledger {
        version: VERSION,
        entries: Vec::new(),
    };
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(empty),
        Err(e) => return Err(unusable(e)),
    };
    match serde_json::from_slice::<Ledger>(&bytes) {
        Ok(l) if l.version == VERSION => Ok(l),
        _ => {
            let age = std::fs::metadata(path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|m| SystemTime::now().duration_since(m).ok());
            let stale = age.is_some_and(|a| a > Duration::from_millis(KEEP_MS as u64));
            tracing::warn!(
                stale,
                "mcp: the ledger of replies by itself is not readable"
            );
            if stale {
                Ok(empty)
            } else {
                Err(Refused::Unusable)
            }
        }
    }
}

/// Temporary file, then a rename. Only the holder of the lock calls it.
fn save(path: &Path, ledger: &Ledger) -> Result<(), Refused> {
    let tmp: PathBuf = path.with_extension("json.tmp");
    let json = serde_json::to_vec(ledger).map_err(|_| Refused::Unusable)?;
    write_private(&tmp, &json)
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(unusable)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn slot(chat: &str, message: &str) -> Slot {
        Slot {
            scope: "work@tenant-1".into(),
            chat: chat.into(),
            message: message.into(),
        }
    }

    /// Takes a slot and marks it done.
    fn use_up(dir: &Path, s: &Slot, kind: Kind, now: i64) -> Result<(), Refused> {
        take(dir, s, kind, now)?;
        finish(dir, s);
        Ok(())
    }

    #[test]
    fn a_message_gets_one_slot_whatever_it_was_taken_for() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        use_up(d, &slot("a", "1"), Kind::Hold, NOW).unwrap();
        for kind in [Kind::Reply, Kind::Hold] {
            assert_eq!(
                take(d, &slot("a", "1"), kind, NOW + 1),
                Err(Refused::AlreadyTaken)
            );
        }
        // The same id in another chat, or for another account, is another message.
        take(d, &slot("b", "1"), Kind::Reply, NOW + 1).unwrap();
        let other = Slot {
            scope: "home@tenant-2".into(),
            ..slot("a", "1")
        };
        take(d, &other, Kind::Reply, NOW + 1).unwrap();
    }

    #[test]
    fn a_slot_on_its_way_stops_its_chat_for_thirty_seconds() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        take(d, &slot("a", "1"), Kind::Reply, NOW).unwrap();
        assert_eq!(
            take(d, &slot("a", "2"), Kind::Reply, NOW + 1_000),
            Err(Refused::Busy)
        );
        take(d, &slot("b", "2"), Kind::Reply, NOW + 1_000).unwrap();
        // Its process died: the chat goes on, the message stays taken.
        take(d, &slot("a", "2"), Kind::Reply, NOW + IN_FLIGHT_MS).unwrap();
        assert_eq!(
            take(d, &slot("a", "1"), Kind::Reply, NOW + IN_FLIGHT_MS),
            Err(Refused::AlreadyTaken)
        );
    }

    #[test]
    fn six_an_hour_in_a_chat_counted_apart_for_replies_and_held_ones() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        for n in 0..PER_CHAT {
            use_up(d, &slot("a", &n.to_string()), Kind::Reply, NOW).unwrap();
        }
        let next = slot("a", "next");
        assert_eq!(
            take(d, &next, Kind::Reply, NOW + HOUR_MS - 1),
            Err(Refused::ChatLimit)
        );
        use_up(d, &slot("a", "held"), Kind::Hold, NOW + 1).unwrap();
        use_up(d, &next, Kind::Reply, NOW + HOUR_MS).unwrap();
    }

    #[test]
    fn twenty_an_hour_in_an_account() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        for n in 0..PER_ACCOUNT {
            let s = slot(&format!("chat{}", n / PER_CHAT), &n.to_string());
            use_up(d, &s, Kind::Reply, NOW).unwrap();
        }
        let next = slot("another", "next");
        assert_eq!(
            take(d, &next, Kind::Reply, NOW + 1),
            Err(Refused::AccountLimit)
        );
        // Another account has its own count, and holding is not limited by it.
        let other = Slot {
            scope: "home@tenant-2".into(),
            ..next.clone()
        };
        use_up(d, &other, Kind::Reply, NOW + 1).unwrap();
        use_up(d, &next, Kind::Hold, NOW + 1).unwrap();
    }

    #[test]
    fn a_day_old_entry_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        use_up(d, &slot("a", "1"), Kind::Reply, NOW).unwrap();
        use_up(d, &slot("a", "2"), Kind::Reply, NOW + KEEP_MS + 1).unwrap();
        let l = load(&d.join(FILE)).unwrap();
        assert_eq!(l.entries.len(), 1);
        assert_eq!(l.entries[0].message, "2");
    }

    #[test]
    fn an_unreadable_ledger_refuses_until_it_is_a_day_old() {
        for text in ["{half", r#"{"version":2,"entries":[]}"#] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(FILE);
            std::fs::write(&path, text).unwrap();
            let s = slot("a", "1");
            assert_eq!(
                take(dir.path(), &s, Kind::Reply, NOW),
                Err(Refused::Unusable)
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text, "left alone");
            let old = SystemTime::now() - Duration::from_secs(25 * 60 * 60);
            let f = OpenOptions::new().write(true).open(&path).unwrap();
            f.set_modified(old).unwrap();
            drop(f);
            take(dir.path(), &s, Kind::Reply, NOW).unwrap();
        }
    }

    #[test]
    fn a_lock_held_by_someone_else_refuses_after_a_short_wait() {
        let dir = tempfile::tempdir().unwrap();
        let held = lock(dir.path()).unwrap();
        assert_eq!(
            take(dir.path(), &slot("a", "1"), Kind::Reply, NOW),
            Err(Refused::Busy)
        );
        drop(held);
        take(dir.path(), &slot("a", "1"), Kind::Reply, NOW).unwrap();
    }

    #[test]
    fn many_takers_at_once_give_one_slot() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let given = std::thread::scope(|s| {
            let all: Vec<_> = (0..8)
                .map(|_| s.spawn(|| take(d, &slot("a", "1"), Kind::Reply, NOW).is_ok()))
                .collect();
            all.into_iter()
                .map(|h| h.join().unwrap())
                .filter(|ok| *ok)
                .count()
        });
        assert_eq!(given, 1);
    }
}
