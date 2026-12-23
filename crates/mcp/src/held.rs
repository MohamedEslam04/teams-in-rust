//! Held replies: a proposed answer the AI was not sure of, left by the MCP server for the desktop
//! app to put in that chat's message box (docs/designs/mcp-auto-reply.md). One file per reply in
//! `<data dir>/held-replies/`, readable by the user only. Nothing here sends anything. It is not
//! behind the `server` feature: the desktop app reads the files in every build.

use crate::access_log::hash_id;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The folder of the held replies, in the data directory.
pub const HELD_DIR: &str = "held-replies";

/// How long a held reply is worth showing; an older file is only removed.
pub const HELD_MAX_AGE_MS: i64 = 60 * 60 * 1000;

/// The `version` this build writes and reads.
pub const HELD_VERSION: u32 = 1;

/// One proposed reply that waits for the user.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeldReply {
    /// [`HELD_VERSION`].
    pub version: u32,
    /// The account it belongs to: `label@tenant_id`, the key of its scope in the state file.
    pub scope: String,
    /// The object id of the signed-in user.
    pub user_oid: String,
    pub chat_id: String,
    /// The message the text answers.
    pub answers_message_id: String,
    /// The proposed text, in Markdown.
    pub text: String,
    /// Why the AI did not send it.
    pub reason: String,
    pub at_ms: i64,
}

/// The file name: when, and a hash of what it answers (`1700000000000-0123456789ab.json`).
fn file_name(r: &HeldReply) -> String {
    let what = format!("{}|{}|{}", r.scope, r.chat_id, r.answers_message_id);
    format!("{}-{}.json", r.at_ms.max(0), hash_id(&what))
}

/// Whether a file name is one [`file_name`] makes: anything else in the folder is not ours.
fn is_ours(name: &str) -> bool {
    name.strip_suffix(".json")
        .and_then(|n| n.split_once('-'))
        .is_some_and(|(at, hash)| {
            !at.is_empty()
                && at.bytes().all(|b| b.is_ascii_digit())
                && hash.len() == 12
                && hash.bytes().all(|b| b.is_ascii_hexdigit())
        })
}

/// Leaves one held reply for the app: a temporary file, then a rename, so the app never reads half
/// a file.
pub fn write_held(data_dir: &Path, r: &HeldReply) -> std::io::Result<()> {
    let dir = data_dir.join(HELD_DIR);
    std::fs::create_dir_all(&dir)?;
    let name = file_name(r);
    let tmp = dir.join(format!("{name}.tmp-{}", std::process::id()));
    let json = serde_json::to_vec(r)?;
    let written = write_private(&tmp, &json).and_then(|()| std::fs::rename(&tmp, dir.join(name)));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Writes a file only the user can read (on Windows the data directory's own rights apply).
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut f = options.open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// The held replies that wait, oldest first. A file that cannot be read, has another `version` or
/// a name this module does not make is left out. A missing folder is an empty list.
pub fn list_held(data_dir: &Path) -> Vec<(PathBuf, HeldReply)> {
    let Ok(entries) = std::fs::read_dir(data_dir.join(HELD_DIR)) else {
        return Vec::new();
    };
    let mut out: Vec<(PathBuf, HeldReply)> = entries
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(is_ours))
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let bytes = std::fs::read(e.path()).ok()?;
            let r: HeldReply = serde_json::from_slice(&bytes).ok()?;
            (r.version == HELD_VERSION).then(|| (e.path(), r))
        })
        .collect();
    out.sort_by(|(a_path, a), (b_path, b)| (a.at_ms, a_path).cmp(&(b.at_ms, b_path)));
    out
}

/// Removes a held reply the app has dealt with. A file already gone is fine.
pub fn remove_held(path: &Path) {
    if let Err(e) = std::fs::remove_file(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(err = %e, "mcp: a held reply was not removed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(message: &str, at_ms: i64) -> HeldReply {
        HeldReply {
            version: HELD_VERSION,
            scope: "work@tenant-1".into(),
            user_oid: "oid-1".into(),
            chat_id: "19:abc@thread.v2".into(),
            answers_message_id: message.into(),
            text: "The build is green".into(),
            reason: "not sure which build".into(),
            at_ms,
        }
    }

    #[test]
    fn held_replies_come_back_oldest_first_and_are_removed_one_by_one() {
        let dir = tempfile::tempdir().unwrap();
        assert!(list_held(dir.path()).is_empty(), "no folder yet");
        // As text, "9-..." sorts after "10-...": the time decides, not the name.
        write_held(dir.path(), &held("2", 10)).unwrap();
        write_held(dir.path(), &held("1", 9)).unwrap();
        let all = list_held(dir.path());
        let ids: Vec<_> = all.iter().map(|(_, r)| &r.answers_message_id).collect();
        assert_eq!(ids, ["1", "2"]);
        assert_eq!(all[0].1, held("1", 9));
        remove_held(&all[0].0);
        remove_held(&all[0].0);
        assert_eq!(list_held(dir.path()).len(), 1);
    }

    #[test]
    fn unreadable_files_and_foreign_names_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        write_held(dir.path(), &held("1", 5)).unwrap();
        let folder = dir.path().join(HELD_DIR);
        let good = serde_json::to_string(&held("2", 6)).unwrap();
        let newer = serde_json::to_string(&HeldReply {
            version: HELD_VERSION + 1,
            ..held("3", 7)
        })
        .unwrap();
        for (name, text) in [
            ("notes.json", good.as_str()),
            ("6-0123456789ab.json.tmp-1", good.as_str()),
            ("6-short.json", good.as_str()),
            ("-0123456789ab.json", good.as_str()),
            ("6-0123456789ab.json", "{half"),
            ("7-0123456789ab.json", newer.as_str()),
        ] {
            std::fs::write(folder.join(name), text).unwrap();
        }
        std::fs::create_dir(folder.join("8-0123456789ab.json")).unwrap();
        let all = list_held(dir.path());
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].1.answers_message_id, "1");
    }

    #[test]
    fn writing_leaves_one_file_and_no_temporary_one() {
        let dir = tempfile::tempdir().unwrap();
        write_held(dir.path(), &held("1", 5)).unwrap();
        write_held(dir.path(), &held("1", 5)).unwrap();
        assert_eq!(
            std::fs::read_dir(dir.path().join(HELD_DIR))
                .unwrap()
                .count(),
            1
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_held_reply_is_readable_by_the_user_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        write_held(dir.path(), &held("1", 5)).unwrap();
        let (path, _) = &list_held(dir.path())[0];
        let mode = std::fs::metadata(path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
