//! The local log of what the MCP server did, in `<data dir>/mcp-audit.jsonl`: one JSON line per
//! line of the file, and never any message text, title or preview.
//!
//! Four kinds of line share the file:
//! - an **access line** for every tool call, allowed or refused: time, account, tool, `decision`,
//!   the policy `generation` the call saw, the server version, and a count plus truncated
//!   SHA-256 hashes of the conversation ids involved;
//! - a **write line** for every send attempt (the format the file always had): the kind of write,
//!   its target, the draft id and the outcome;
//! - an **attachment line** for every `read_attachment` call that got past its access line: the
//!   kind of attachment, how many bytes were read from Teams, truncated SHA-256 hashes of the chat
//!   and message ids, and the outcome. Never the attachment, its name or its text;
//! - a **reply line** for every `auto_reply` and `hold_reply` past its access line (a sent reply
//!   has two: `attempt`, then `sent` or `failed`): the kind, a hash of the chat's id, the id of the
//!   answered message, the outcome, what the AI said its source was, or why it held the reply.
//!   Never the text of the reply. `source` and `reason` are the AI's own words, so the diagnostics
//!   bundle leaves them out ([`crate::summary`]).
//!
//! A read is refused when its access line or its attachment line cannot be written (fail closed).
//! A reply is not sent when its `attempt` line cannot be written.
//! A write line is best effort: it never blocks the send, which was already allowed by its access
//! line.

use crate::access_log::{AUDIT_FILE, hash_id};
use crate::policy::Decision;
use serde::Serialize;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const FILE: &str = AUDIT_FILE;

#[derive(Serialize)]
struct AccessLine<'a> {
    time: String,
    account: &'a str,
    tool: &'a str,
    decision: &'a str,
    generation: u64,
    server: &'a str,
    count: usize,
    hashes: Vec<String>,
}

#[derive(Serialize)]
struct WriteLine<'a> {
    time: String,
    account: &'a str,
    write: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<&'a str>,
    draft: &'a str,
    outcome: &'a str,
}

#[derive(Serialize)]
struct AttachmentLine<'a> {
    time: String,
    account: &'a str,
    attachment: &'a str,
    size: usize,
    chat: String,
    message: String,
    outcome: &'a str,
}

#[derive(Serialize)]
struct ReplyLine<'a> {
    time: String,
    account: &'a str,
    chat: String,
    #[serde(flatten)]
    note: &'a ReplyNote<'a>,
}

/// What a reply line says besides the time, the account and the chat.
#[derive(Debug, Clone, Serialize)]
pub struct ReplyNote<'a> {
    /// `auto_reply` or `hold_reply`.
    pub kind: &'a str,
    /// The id of the answered message.
    pub message: &'a str,
    /// `attempt`, `sent`, `failed`, `refused` or `held`.
    pub outcome: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_kind: Option<&'a str>,
    /// Checked for secrets and on one line, or left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'a str>,
}

pub struct Audit {
    path: PathBuf,
    account: String,
    version: String,
}

impl Audit {
    pub fn new(data_dir: &Path, account: &str, server_version: &str) -> Audit {
        Audit {
            path: data_dir.join(FILE),
            account: account.to_string(),
            version: server_version.to_string(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// An access line, without the newline. `ids` are conversation keys; only their hashes are
    /// written.
    pub fn access_line(
        &self,
        time_ms: i64,
        tool: &str,
        decision: Decision,
        generation: u64,
        ids: &[String],
    ) -> String {
        serde_json::to_string(&AccessLine {
            time: calendar::format_iso_ms(time_ms),
            account: &self.account,
            tool,
            decision: decision.audit_name(),
            generation,
            server: &self.version,
            count: ids.len(),
            hashes: ids.iter().map(|i| hash_id(i)).collect(),
        })
        .unwrap_or_else(|err| {
            tracing::warn!(%err, "mcp: an access log line could not be built");
            String::new()
        })
    }

    /// Appends an access line. An error means the call must be refused.
    pub fn record_access(
        &self,
        time_ms: i64,
        tool: &str,
        decision: Decision,
        generation: u64,
        ids: &[String],
    ) -> std::io::Result<()> {
        self.append(&self.access_line(time_ms, tool, decision, generation, ids))
    }

    /// An attachment line, without the newline. `kind` is `image`, `file` or `voice`; `size` is
    /// the bytes read from Teams (0 when nothing was read); `chat` and `message` are ids, of which
    /// only the hashes are written.
    pub fn attachment_line(
        &self,
        time_ms: i64,
        kind: &str,
        size: usize,
        chat: &str,
        message: &str,
        outcome: &str,
    ) -> String {
        serde_json::to_string(&AttachmentLine {
            time: calendar::format_iso_ms(time_ms),
            account: &self.account,
            attachment: kind,
            size,
            chat: hash_id(chat),
            message: hash_id(message),
            outcome,
        })
        .unwrap_or_else(|err| {
            tracing::warn!(%err, "mcp: an attachment log line could not be built");
            String::new()
        })
    }

    /// Appends an attachment line. An error means the call must be refused.
    pub fn record_attachment(
        &self,
        time_ms: i64,
        kind: &str,
        size: usize,
        chat: &str,
        message: &str,
        outcome: &str,
    ) -> std::io::Result<()> {
        self.append(&self.attachment_line(time_ms, kind, size, chat, message, outcome))
    }

    /// A reply line, without the newline. `chat` is the chat's id, of which only the hash is
    /// written.
    pub fn reply_line(&self, time_ms: i64, chat: &str, note: &ReplyNote<'_>) -> String {
        serde_json::to_string(&ReplyLine {
            time: calendar::format_iso_ms(time_ms),
            account: &self.account,
            chat: hash_id(chat),
            note,
        })
        .unwrap_or_else(|err| {
            tracing::warn!(%err, "mcp: a reply log line could not be built");
            String::new()
        })
    }

    /// Appends a reply line. An error means the reply must not be sent.
    pub fn record_reply(
        &self,
        time_ms: i64,
        chat: &str,
        note: &ReplyNote<'_>,
    ) -> std::io::Result<()> {
        self.append(&self.reply_line(time_ms, chat, note))
    }

    /// A write line, without the newline.
    pub fn line(
        &self,
        time_ms: i64,
        write: &str,
        target: Option<&str>,
        draft: &str,
        outcome: &str,
    ) -> String {
        serde_json::to_string(&WriteLine {
            time: calendar::format_iso_ms(time_ms),
            account: &self.account,
            write,
            target,
            draft,
            outcome,
        })
        .unwrap_or_else(|err| {
            tracing::warn!(%err, "mcp: a write log line could not be built");
            String::new()
        })
    }

    /// Appends a write line. A log that cannot be written is reported on stderr (the MCP client
    /// shows it in its server log); it does not undo or block the write.
    pub fn record(
        &self,
        time_ms: i64,
        write: &str,
        target: Option<&str>,
        draft: &str,
        outcome: &str,
    ) {
        if let Err(e) = self.append(&self.line(time_ms, write, target, draft, outcome)) {
            eprintln!(
                "ironteams mcp: could not write {}: {e}",
                self.path.display()
            );
            tracing::warn!(err = %e, "mcp: could not write the write log");
        }
    }

    fn append(&self, line: &str) -> std::io::Result<()> {
        std::fs::create_dir_all(self.path.parent().unwrap_or(Path::new(".")))?;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        writeln!(f, "{line}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn audit() -> Audit {
        Audit::new(Path::new("/nowhere"), "personal", "9.9.9")
    }

    #[test]
    fn a_write_line_names_the_write_but_holds_no_text() {
        let line = audit().line(0, "message", Some("48:notes"), "draft-1-1", "sent");
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["time"], "1970-01-01T00:00:00.000Z");
        assert_eq!(v["account"], "personal");
        assert_eq!(v["write"], "message");
        assert_eq!(v["target"], "48:notes");
        assert_eq!(v["draft"], "draft-1-1");
        assert_eq!(v["outcome"], "sent");
        assert_eq!(
            v.as_object().unwrap().len(),
            6,
            "no other field, no content"
        );
        let no_target = audit().line(0, "presence", None, "d", "declined");
        assert!(!no_target.contains("target"));
    }

    #[test]
    fn an_access_line_has_exactly_the_documented_fields_and_only_hashes() {
        let ids = vec!["19:abc@thread.v2".to_string(), "48:notes".to_string()];
        let line = audit().access_line(0, "read_chat", Decision::Allowed, 42, &ids);
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "time": "1970-01-01T00:00:00.000Z",
                "account": "personal",
                "tool": "read_chat",
                "decision": "allowed",
                "generation": 42,
                "server": "9.9.9",
                "count": 2,
                "hashes": [hash_id("19:abc@thread.v2"), hash_id("48:notes")],
            })
        );
        assert!(
            !line.contains("19:abc"),
            "an id is never written, only its hash"
        );
        assert!(!line.contains("notes"));
    }

    #[test]
    fn every_decision_has_its_own_name_in_the_line() {
        for (d, name) in [
            (Decision::Allowed, "allowed"),
            (Decision::Blocked, "blocked"),
            (Decision::MasterPaused, "master_paused"),
            (Decision::AccountPaused, "account_paused"),
            (Decision::SettingsUnreadable, "settings_unreadable"),
        ] {
            let line = audit().access_line(0, "t", d, 0, &[]);
            let v: serde_json::Value = serde_json::from_str(&line).unwrap();
            assert_eq!(v["decision"], name);
            assert_eq!(v["count"], 0);
            assert_eq!(v["hashes"], serde_json::json!([]));
        }
    }

    #[test]
    fn an_attachment_line_has_exactly_the_documented_fields_and_only_hashes() {
        let line = audit().attachment_line(
            0,
            "image",
            2048,
            "19:abc@thread.v2",
            "1700000000000",
            "returned",
        );
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "time": "1970-01-01T00:00:00.000Z",
                "account": "personal",
                "attachment": "image",
                "size": 2048,
                "chat": hash_id("19:abc@thread.v2"),
                "message": hash_id("1700000000000"),
                "outcome": "returned",
            })
        );
        assert!(!line.contains("19:abc"), "only the chat's hash");
        assert!(!line.contains("1700000000000"), "only the message's hash");
        // Not an access line: the desktop app's "last read" never counts it twice.
        assert!(v.get("tool").is_none() && v.get("decision").is_none());
    }

    #[test]
    fn a_reply_line_has_exactly_the_documented_fields_and_no_tool() {
        let note = ReplyNote {
            kind: "auto_reply",
            message: "1700000000000",
            outcome: "sent",
            source_kind: Some("file"),
            source: Some("the release notes"),
            reason: None,
        };
        let line = audit().reply_line(0, "19:abc@thread.v2", &note);
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "time": "1970-01-01T00:00:00.000Z",
                "account": "personal",
                "kind": "auto_reply",
                "chat": hash_id("19:abc@thread.v2"),
                "message": "1700000000000",
                "outcome": "sent",
                "source_kind": "file",
                "source": "the release notes",
            }),
            "no `tool`, so it is never taken for a read"
        );
        assert!(!line.contains("19:abc"), "only the chat's hash");
        let blocked = tempfile::tempdir().unwrap();
        std::fs::create_dir(blocked.path().join(FILE)).unwrap();
        let b = Audit::new(blocked.path(), "personal", "1");
        assert!(b.record_reply(0, "19:a@thread.v2", &note).is_err());
    }

    #[test]
    fn a_failed_attachment_write_is_an_error() {
        let blocked = tempfile::tempdir().unwrap();
        std::fs::create_dir(blocked.path().join(FILE)).unwrap();
        let b = Audit::new(blocked.path(), "personal", "1");
        assert!(
            b.record_attachment(0, "image", 0, "19:a@thread.v2", "1", "missing")
                .is_err()
        );
    }

    #[test]
    fn lines_append_and_a_failed_access_write_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let a = Audit::new(dir.path(), "personal", "1");
        a.record_access(0, "read_chat", Decision::Allowed, 1, &["x".into()])
            .unwrap();
        a.record(1, "reaction", Some("48:notes"), "d2", "failed");
        let text = std::fs::read_to_string(a.path()).unwrap();
        assert_eq!(text.lines().count(), 2);
        // A directory where the log should be: the write fails, and the caller must refuse.
        let blocked = tempfile::tempdir().unwrap();
        std::fs::create_dir(blocked.path().join(FILE)).unwrap();
        let b = Audit::new(blocked.path(), "personal", "1");
        assert!(
            b.record_access(0, "read_chat", Decision::Allowed, 1, &[])
                .is_err()
        );
    }
}
