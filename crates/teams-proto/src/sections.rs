//! Chat list sections ("conversation folders"): Favorites, the sections the user made, and the
//! system ones (Recent chats, Teams and channels, Meeting chats, Muted chats).
//!
//! Read: `GET csa/api/v1/teams/users/me/conversationFolders?supportsAdditionalSystemGeneratedFolders=true&supportsSliceItems=true`
//! (checked live 2026-11-19).
//!
//! Writes (`Client::write_folders`, [`FolderOp`]): the wire format is ported from rusty-teams
//! (MIT, `chatsvc/src/pins/folders.rs`, which runs them in its own app). IronTeams has not seen
//! any of them live, so every one is UNVERIFIED here. The body of each is the lock
//! `{folderHierarchyVersion, supportsAdditionalSystemGeneratedFolders: true, supportsSliceItems:
//! true}` plus
//!
//! | Operation | Request | Extra body fields |
//! |---|---|---|
//! | create | `POST /conversationFolders` | `folderName`, `actions: [{action: "AddFolder"}]` |
//! | rename | `PUT /conversationFolders/{id}` | `folderName` |
//! | delete | `DELETE /conversationFolders/{id}` | none |
//! | open or close | `PUT /conversationFolders/{id}` | `isExpanded` (docs/protocol.md names `PATCH batchUpdateExpandedState` for the web client; its body was never captured, so it is not sent) |
//! | put an item in a section or Favorites | `POST /conversationFolders` | `actions: [{action: "AddItem", folderId, itemId}, {action: "RemoveItem", folderId: <where it was>, itemId}]` |
//! | take an item out | `POST /conversationFolders` | `actions: [{action: "RemoveItem", folderId, itemId}]` |
//!
//! A `412` means the hierarchy version moved: the sections are read again and the write is tried
//! once more. A `400` whose error code is `ConversationAlreadyLinkedWithFolder` or
//! `ItemNotFound` already holds what the write wanted and counts as done. After every write the
//! sections are read back and returned. A reorder of folders or items (`ReorderFolders`,
//! `ReorderItems`) is not sent: IronTeams has no drag and drop yet.

use crate::client::Client;
use crate::endpoints::Endpoint;
use crate::error::{Error, Result};
use reqwest::Method;
use serde_json::{Value, json};

const BASE: &str = "https://teams.microsoft.com/api/csa/api/v1/teams/users/me/conversationFolders";
const QUERY: &str = "supportsAdditionalSystemGeneratedFolders=true&supportsSliceItems=true";
/// Error codes of a `400` that mean the write already holds.
const NO_OP_CODES: [&str; 2] = ["ConversationAlreadyLinkedWithFolder", "ItemNotFound"];

/// What kind of section a folder is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderKind {
    /// The Favorites section.
    Favorites,
    /// A section the user made.
    User,
    /// Recent chats, Teams and channels, Meeting chats, Muted chats, Quick views, Communities.
    System,
}

/// One item of a section: a chat, a meeting chat or a channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderItem {
    pub conversation_id: String,
    /// `chat`, `meeting`, `space` (a channel's team), `topic` (a channel), `streamofnotes`.
    pub thread_type: String,
}

/// A section of the chat list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub kind: FolderKind,
    /// The wire `folderType` (`Favorites`, `UserCreated`, `RecentChats`, ...).
    pub folder_type: String,
    pub expanded: bool,
    pub items: Vec<FolderItem>,
}

/// All sections, in the order Teams shows them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Folders {
    pub folders: Vec<Folder>,
    /// Every folder id in display order, system folders included: a reorder must send them all.
    pub order: Vec<String>,
    /// The lock every write carries (`folderHierarchyVersion`); `None` when the answer had none.
    pub hierarchy_version: Option<i64>,
}

impl Folders {
    /// Favorites first, then the user's sections, in Teams' order.
    pub fn user_sections(&self) -> impl Iterator<Item = &Folder> {
        self.folders.iter().filter(|f| f.kind == FolderKind::User)
    }

    pub fn favorites(&self) -> Option<&Folder> {
        self.folders
            .iter()
            .find(|f| f.kind == FolderKind::Favorites)
    }

    /// A folder by id.
    pub fn find(&self, id: &str) -> Option<&Folder> {
        self.folders.iter().find(|f| f.id == id)
    }

    /// A system folder by its wire `folderType` (`MutedChats`, `MeetingChats`, ...).
    pub fn system(&self, folder_type: &str) -> Option<&Folder> {
        self.folders
            .iter()
            .find(|f| f.kind == FolderKind::System && f.folder_type == folder_type)
    }

    /// The Favorites or user section that holds the item, if any: an item is in one of them.
    pub fn containing(&self, conversation_id: &str) -> Option<&Folder> {
        self.folders.iter().find(|f| {
            matches!(f.kind, FolderKind::Favorites | FolderKind::User)
                && f.items.iter().any(|i| i.conversation_id == conversation_id)
        })
    }
}

/// `folderHierarchyVersion` as a number; the service has sent it as an integer, a string and an
/// integral float (rusty-teams fix 6b00b5a9).
fn hierarchy_version(v: &Value) -> Option<i64> {
    match v.get("folderHierarchyVersion")? {
        Value::Number(n) => n.as_i64().or_else(|| {
            n.as_f64()
                .filter(|f| f.is_finite() && f.fract() == 0.0 && f.abs() < i64::MAX as f64)
                .map(|f| f as i64)
        }),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// Parses the `conversationFolders` answer. Deleted folders are dropped and the order follows
/// `conversationFolderOrder` (folders missing from it keep the response order, after it).
pub fn parse_folders(root: &Value) -> Folders {
    let v = root.get("conversationFolderResponse").unwrap_or(root);
    let order: Vec<&str> = v
        .get("conversationFolderOrder")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut folders: Vec<Folder> = v
        .get("conversationFolders")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|f| f.get("isDeleted").and_then(Value::as_bool) != Some(true))
        .filter_map(|f| {
            let folder_type = f.get("folderType")?.as_str()?.to_string();
            let kind = match folder_type.as_str() {
                "Favorites" => FolderKind::Favorites,
                "UserCreated" => FolderKind::User,
                _ => FolderKind::System,
            };
            Some(Folder {
                id: f.get("id")?.as_str()?.to_string(),
                name: f
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                kind,
                folder_type,
                expanded: f.get("isExpanded").and_then(Value::as_bool).unwrap_or(true),
                items: f
                    .get("conversationFolderItems")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|i| {
                        Some(FolderItem {
                            conversation_id: i.get("conversationId")?.as_str()?.to_string(),
                            thread_type: i
                                .get("threadType")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                        })
                    })
                    .collect(),
            })
        })
        .collect();
    // Stable: ids in `order` first (by position), the rest after them in response order.
    folders.sort_by_key(|f| order.iter().position(|o| *o == f.id).unwrap_or(usize::MAX));
    // The order a reorder would send: the service's own, with any folder it left out after it.
    let mut full: Vec<String> = order.iter().map(|o| (*o).to_owned()).collect();
    for f in &folders {
        if !full.contains(&f.id) {
            full.push(f.id.clone());
        }
    }
    Folders {
        folders,
        order: full,
        hierarchy_version: hierarchy_version(v).or_else(|| hierarchy_version(root)),
    }
}

/// One change to the sections, as the user made it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderOp {
    /// A new section.
    Create {
        name: String,
    },
    Rename {
        id: String,
        name: String,
    },
    /// Deletes a section the user made; its items go back to the chat list.
    Delete {
        id: String,
    },
    /// Opens or closes a section, user or system.
    SetExpanded {
        id: String,
        expanded: bool,
    },
    /// Puts an item in Favorites or a user section, taking it out of the one it was in.
    Place {
        conversation_id: String,
        folder_id: String,
    },
    /// Takes an item out of Favorites or a user section.
    Unplace {
        conversation_id: String,
    },
}

/// A folder or conversation id as a log line names it: its first eight characters after `19:`.
fn short(id: &str) -> String {
    id.strip_prefix("19:")
        .unwrap_or(id)
        .chars()
        .take(8)
        .collect()
}

impl FolderOp {
    /// The operation's name in the log.
    pub fn name(&self) -> &'static str {
        match self {
            FolderOp::Create { .. } => "create section",
            FolderOp::Rename { .. } => "rename section",
            FolderOp::Delete { .. } => "delete section",
            FolderOp::SetExpanded { .. } => "open or close section",
            FolderOp::Place { .. } => "put item in section",
            FolderOp::Unplace { .. } => "take item out of section",
        }
    }

    /// The ids the operation touches, shortened for the log.
    pub fn short_ids(&self) -> String {
        match self {
            FolderOp::Create { .. } => String::new(),
            FolderOp::Rename { id, .. }
            | FolderOp::Delete { id }
            | FolderOp::SetExpanded { id, .. } => format!("section={}", short(id)),
            FolderOp::Place {
                conversation_id,
                folder_id,
            } => format!(
                "item={} section={}",
                short(conversation_id),
                short(folder_id)
            ),
            FolderOp::Unplace { conversation_id } => format!("item={}", short(conversation_id)),
        }
    }
}

/// A request that changes the sections, before the lock is added to its body.
#[derive(Debug, Clone, PartialEq)]
pub struct FolderWrite {
    pub method: Method,
    /// The folder the request addresses (`/conversationFolders/{id}`); `None` is the collection.
    pub folder_id: Option<String>,
    /// The body fields besides the lock.
    pub fields: Value,
}

impl FolderWrite {
    pub fn url(&self) -> Result<String> {
        Ok(match &self.folder_id {
            None => format!("{BASE}?{QUERY}"),
            Some(id) => {
                if id.is_empty()
                    || !id
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '~'))
                {
                    return Err(Error::Protocol(format!("not a section id: {}", short(id))));
                }
                format!("{BASE}/{id}?{QUERY}")
            }
        })
    }

    /// The lock plus the fields.
    pub fn body(&self, hierarchy_version: i64) -> Value {
        let mut body = json!({
            "folderHierarchyVersion": hierarchy_version,
            "supportsAdditionalSystemGeneratedFolders": true,
            "supportsSliceItems": true,
        });
        if let (Some(target), Some(fields)) = (body.as_object_mut(), self.fields.as_object()) {
            target.extend(fields.clone());
        }
        body
    }

    fn actions(actions: Vec<Value>) -> Self {
        FolderWrite {
            method: Method::POST,
            folder_id: None,
            fields: json!({ "actions": actions }),
        }
    }
}

fn user_section<'a>(state: &'a Folders, id: &str) -> Result<&'a Folder> {
    match state.find(id) {
        Some(f) if f.kind == FolderKind::User => Ok(f),
        Some(_) => Err(Error::Protocol(format!(
            "section {} is a system section",
            short(id)
        ))),
        None => Err(Error::Protocol(format!("no section {}", short(id)))),
    }
}

/// The request that does `op` against the sections as they are now; `None` when they already
/// hold what the operation wants.
pub fn plan(op: &FolderOp, state: &Folders) -> Result<Option<FolderWrite>> {
    Ok(match op {
        FolderOp::Create { name } => Some(FolderWrite {
            method: Method::POST,
            folder_id: None,
            fields: json!({"folderName": name, "actions": [{"action": "AddFolder"}]}),
        }),
        FolderOp::Rename { id, name } => {
            if user_section(state, id)?.name == *name {
                return Ok(None);
            }
            Some(FolderWrite {
                method: Method::PUT,
                folder_id: Some(id.clone()),
                fields: json!({ "folderName": name }),
            })
        }
        FolderOp::Delete { id } => {
            // Already gone is what the user wanted.
            if state.find(id).is_none() {
                return Ok(None);
            }
            user_section(state, id)?;
            Some(FolderWrite {
                method: Method::DELETE,
                folder_id: Some(id.clone()),
                fields: json!({}),
            })
        }
        FolderOp::SetExpanded { id, expanded } => {
            if state.find(id).is_some_and(|f| f.expanded == *expanded) {
                return Ok(None);
            }
            Some(FolderWrite {
                method: Method::PUT,
                folder_id: Some(id.clone()),
                fields: json!({ "isExpanded": expanded }),
            })
        }
        FolderOp::Place {
            conversation_id,
            folder_id,
        } => {
            let target = state
                .find(folder_id)
                .filter(|f| matches!(f.kind, FolderKind::Favorites | FolderKind::User))
                .ok_or_else(|| Error::Protocol(format!("no section {}", short(folder_id))))?;
            if target
                .items
                .iter()
                .any(|i| i.conversation_id == *conversation_id)
            {
                return Ok(None);
            }
            let mut actions = vec![
                json!({"action": "AddItem", "folderId": folder_id, "itemId": conversation_id}),
            ];
            if let Some(current) = state.containing(conversation_id) {
                actions.push(
                    json!({"action": "RemoveItem", "folderId": current.id, "itemId": conversation_id}),
                );
            }
            Some(FolderWrite::actions(actions))
        }
        FolderOp::Unplace { conversation_id } => {
            let Some(current) = state.containing(conversation_id) else {
                return Ok(None);
            };
            Some(FolderWrite::actions(vec![
                json!({"action": "RemoveItem", "folderId": current.id, "itemId": conversation_id}),
            ]))
        }
    })
}

/// What an answer to a write means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteAnswer {
    Done,
    /// `412`: the hierarchy version moved.
    Conflict,
    /// A `400` saying the sections already hold what the write wanted.
    NoOp,
    Failed,
}

/// The error code of an answer body, from `error.errorCode` or `error.code`.
fn error_code(body: &Value) -> Option<&str> {
    body.pointer("/error/errorCode")
        .or_else(|| body.pointer("/error/code"))
        .and_then(Value::as_str)
}

pub fn classify(status: u16, body: &Value) -> WriteAnswer {
    match status {
        200..=299 => WriteAnswer::Done,
        412 => WriteAnswer::Conflict,
        400 if error_code(body).is_some_and(|c| NO_OP_CODES.contains(&c)) => WriteAnswer::NoOp,
        _ => WriteAnswer::Failed,
    }
}

impl Client {
    /// The chat list sections of this account.
    pub async fn conversation_folders(&self) -> Result<Folders> {
        let v = self
            .json(
                Endpoint::CsaGetConversationFolders,
                Method::GET,
                &format!("{BASE}?{QUERY}"),
                None,
            )
            .await?;
        Ok(parse_folders(&v))
    }

    /// Does one change to the sections: reads them, plans the request against what they are now,
    /// sends it with the hierarchy version, retries once after a `412` against a fresh read, and
    /// returns the sections read back. The caller serializes writes (one at a time, in the order
    /// the user made them). Logged at INFO with the operation, short ids and the HTTP outcome.
    pub async fn write_folders(&self, op: &FolderOp) -> Result<Folders> {
        let mut state = self.conversation_folders().await?;
        for attempt in 0..2 {
            let Some(write) = plan(op, &state)? else {
                tracing::info!(
                    operation = op.name(),
                    ids = %op.short_ids(),
                    "chat list section write skipped: the account already has it"
                );
                return Ok(state);
            };
            let version = state
                .hierarchy_version
                .ok_or_else(|| Error::Protocol("folderHierarchyVersion missing".into()))?;
            let (status, text) = self
                .request(
                    write.method.clone(),
                    &write.url()?,
                    Some(&write.body(version)),
                    &[],
                )
                .await?;
            let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            let answer = classify(status, &body);
            tracing::info!(
                operation = op.name(),
                ids = %op.short_ids(),
                attempt,
                http = status,
                outcome = ?answer,
                "chat list section write"
            );
            match answer {
                WriteAnswer::Done | WriteAnswer::NoOp => return self.conversation_folders().await,
                WriteAnswer::Conflict if attempt == 0 => {
                    state = self.conversation_folders().await?;
                }
                WriteAnswer::Conflict | WriteAnswer::Failed => {
                    return Err(Error::status("chat list section write", status, &text));
                }
            }
        }
        Err(Error::status("chat list section write", 412, ""))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Value {
        json!({
            "conversationFolderOrder": ["b", "fav", "gone", "a"],
            "conversationFolders": [
                {"id": "a", "name": "Ops", "folderType": "UserCreated", "isExpanded": false,
                 "conversationFolderItems": [
                    {"conversationId": "19:x@thread.v2", "threadType": "chat"},
                    {"conversationId": "19:m@thread.v2", "threadType": "meeting"},
                    {"threadType": "chat"}
                 ]},
                {"id": "fav", "name": "Favorites", "folderType": "Favorites", "isExpanded": true,
                 "conversationFolderItems": [
                    {"conversationId": "48:notes", "threadType": "streamofnotes"},
                    {"conversationId": "19:c@thread.tacv2", "threadType": "topic"}
                 ]},
                {"id": "b", "name": "Dev", "folderType": "UserCreated"},
                {"id": "gone", "name": "Old", "folderType": "UserCreated", "isDeleted": true},
                {"id": "rc", "name": "Recent chats", "folderType": "RecentChats"}
            ]
        })
    }

    #[test]
    fn parses_folders_in_teams_order() {
        let f = parse_folders(&sample());
        let ids: Vec<&str> = f.folders.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(
            ids,
            ["b", "fav", "a", "rc"],
            "deleted dropped, order applied"
        );
        let ops = f.user_sections().nth(1).unwrap();
        assert_eq!(ops.name, "Ops");
        assert!(!ops.expanded);
        assert_eq!(
            ops.items.len(),
            2,
            "an item without a conversation id is skipped"
        );
        assert_eq!(ops.items[1].thread_type, "meeting");
        assert_eq!(f.favorites().unwrap().items[0].conversation_id, "48:notes");
        assert_eq!(f.folders[3].kind, FolderKind::System);
    }

    #[test]
    fn reads_the_v2_envelope_and_tolerates_empty() {
        let f = parse_folders(&json!({"conversationFolderResponse": sample()}));
        assert_eq!(f.folders.len(), 4);
        assert!(parse_folders(&json!({})).folders.is_empty());
    }

    fn state() -> Folders {
        parse_folders(&json!({
            "folderHierarchyVersion": 7,
            "conversationFolderOrder": ["fav", "a", "rc", "mu"],
            "conversationFolders": [
                {"id": "a", "name": "Ops", "folderType": "UserCreated", "isExpanded": true,
                 "conversationFolderItems": [{"conversationId": "19:x@thread.v2", "threadType": "chat"}]},
                {"id": "fav", "name": "Favorites", "folderType": "Favorites", "isExpanded": true,
                 "conversationFolderItems": [{"conversationId": "19:f@thread.v2", "threadType": "chat"}]},
                {"id": "rc", "name": "Recent chats", "folderType": "RecentChats"},
                {"id": "mu", "name": "Muted", "folderType": "MutedChats", "isExpanded": false},
                {"id": "q", "name": "Quick", "folderType": "QuickViews"}
            ]
        }))
    }

    #[test]
    fn the_hierarchy_version_and_the_full_order_are_read() {
        let f = state();
        assert_eq!(f.hierarchy_version, Some(7));
        // "q" is not in the service's order: it follows the ones that are.
        assert_eq!(f.order, ["fav", "a", "rc", "mu", "q"]);
        assert_eq!(f.system("MutedChats").unwrap().id, "mu");
        assert!(!f.system("MutedChats").unwrap().expanded);
        assert!(f.system("UserCreated").is_none());
    }

    #[test]
    fn the_hierarchy_version_may_be_an_integer_a_string_or_a_whole_float() {
        for v in [json!(5), json!("5"), json!(" 5 "), json!(5.0)] {
            let f = parse_folders(&json!({"folderHierarchyVersion": v}));
            assert_eq!(f.hierarchy_version, Some(5), "{v}");
        }
        for v in [json!(1.5), json!("x"), json!({}), json!(null)] {
            assert_eq!(
                parse_folders(&json!({"folderHierarchyVersion": v})).hierarchy_version,
                None
            );
        }
        assert_eq!(parse_folders(&json!({})).hierarchy_version, None);
        // The v2 envelope: the version may sit outside it.
        let v2 = json!({"folderHierarchyVersion": 9, "conversationFolderResponse": {}});
        assert_eq!(parse_folders(&v2).hierarchy_version, Some(9));
    }

    fn write(op: FolderOp) -> FolderWrite {
        plan(&op, &state()).unwrap().expect("a request")
    }

    #[test]
    fn every_body_starts_with_the_lock() {
        let w = write(FolderOp::Rename {
            id: "a".into(),
            name: "Platform".into(),
        });
        assert_eq!(w.method, Method::PUT);
        assert!(w.url().unwrap().ends_with("/conversationFolders/a?supportsAdditionalSystemGeneratedFolders=true&supportsSliceItems=true"));
        assert_eq!(
            w.body(3),
            json!({
                "folderHierarchyVersion": 3,
                "supportsAdditionalSystemGeneratedFolders": true,
                "supportsSliceItems": true,
                "folderName": "Platform",
            })
        );
    }

    #[test]
    fn create_posts_a_name_and_add_folder() {
        let w = write(FolderOp::Create {
            name: "Later".into(),
        });
        assert_eq!(w.method, Method::POST);
        assert_eq!(w.folder_id, None);
        assert_eq!(
            w.fields,
            json!({"folderName": "Later", "actions": [{"action": "AddFolder"}]})
        );
    }

    #[test]
    fn delete_is_a_delete_of_a_user_section_only() {
        let w = write(FolderOp::Delete { id: "a".into() });
        assert_eq!(
            (w.method, w.folder_id.as_deref()),
            (Method::DELETE, Some("a"))
        );
        for id in ["fav", "rc"] {
            assert!(
                plan(&FolderOp::Delete { id: id.into() }, &state()).is_err(),
                "{id}"
            );
        }
        // Gone already: nothing to send.
        assert_eq!(
            plan(&FolderOp::Delete { id: "zz".into() }, &state()).unwrap(),
            None
        );
    }

    #[test]
    fn rename_to_the_same_name_or_a_system_section_sends_nothing_or_fails() {
        let same = FolderOp::Rename {
            id: "a".into(),
            name: "Ops".into(),
        };
        assert_eq!(plan(&same, &state()).unwrap(), None);
        let system = FolderOp::Rename {
            id: "rc".into(),
            name: "x".into(),
        };
        assert!(plan(&system, &state()).is_err());
    }

    #[test]
    fn open_or_close_sends_only_the_flag_and_skips_what_the_account_has() {
        let w = write(FolderOp::SetExpanded {
            id: "mu".into(),
            expanded: true,
        });
        assert_eq!(
            (w.method, w.fields),
            (Method::PUT, json!({"isExpanded": true}))
        );
        let same = FolderOp::SetExpanded {
            id: "a".into(),
            expanded: true,
        };
        assert_eq!(plan(&same, &state()).unwrap(), None);
    }

    #[test]
    fn moving_an_item_adds_it_then_removes_it_from_where_it_was() {
        let w = write(FolderOp::Place {
            conversation_id: "19:f@thread.v2".into(),
            folder_id: "a".into(),
        });
        assert_eq!(w.method, Method::POST);
        assert_eq!(
            w.fields,
            json!({"actions": [
                {"action": "AddItem", "folderId": "a", "itemId": "19:f@thread.v2"},
                {"action": "RemoveItem", "folderId": "fav", "itemId": "19:f@thread.v2"},
            ]})
        );
        // An item that is in no section is only added.
        let w = write(FolderOp::Place {
            conversation_id: "19:new@thread.v2".into(),
            folder_id: "fav".into(),
        });
        assert_eq!(w.fields["actions"].as_array().unwrap().len(), 1);
        // Already there: nothing.
        let same = FolderOp::Place {
            conversation_id: "19:x@thread.v2".into(),
            folder_id: "a".into(),
        };
        assert_eq!(plan(&same, &state()).unwrap(), None);
        // A system section takes no items.
        let sys = FolderOp::Place {
            conversation_id: "19:x@thread.v2".into(),
            folder_id: "mu".into(),
        };
        assert!(plan(&sys, &state()).is_err());
    }

    #[test]
    fn taking_an_item_out_removes_it_from_its_section() {
        let w = write(FolderOp::Unplace {
            conversation_id: "19:x@thread.v2".into(),
        });
        assert_eq!(
            w.fields,
            json!({"actions": [{"action": "RemoveItem", "folderId": "a", "itemId": "19:x@thread.v2"}]})
        );
        let none = FolderOp::Unplace {
            conversation_id: "19:nowhere@thread.v2".into(),
        };
        assert_eq!(plan(&none, &state()).unwrap(), None);
    }

    #[test]
    fn a_section_id_that_is_not_a_guid_is_never_put_in_a_url() {
        let w = FolderWrite {
            method: Method::PUT,
            folder_id: Some("a/../b?x".into()),
            fields: json!({}),
        };
        assert!(w.url().is_err());
    }

    #[test]
    fn the_favorites_id_with_its_tenant_and_tildes_is_a_section_id() {
        // Favorites is `<tenantId>~<userId>~Favorites`; opening or closing it was refused with
        // "not a section id" (seen live 2026-12-04, for a guest of another organization).
        let id =
            "07c57c49-0000-4000-8000-000000000001~8c1d0000-0000-4000-8000-000000000002~Favorites";
        let w = FolderWrite {
            method: Method::PUT,
            folder_id: Some(id.into()),
            fields: json!({}),
        };
        assert!(
            w.url()
                .unwrap()
                .contains(&format!("/conversationFolders/{id}?"))
        );
        let bad = FolderWrite {
            method: Method::PUT,
            folder_id: Some("a~b/c".into()),
            fields: json!({}),
        };
        assert!(bad.url().is_err());
    }

    #[test]
    fn answers_are_told_apart() {
        let none = json!(null);
        assert_eq!(classify(200, &none), WriteAnswer::Done);
        assert_eq!(classify(204, &none), WriteAnswer::Done);
        assert_eq!(classify(412, &none), WriteAnswer::Conflict);
        assert_eq!(classify(500, &none), WriteAnswer::Failed);
        assert_eq!(classify(400, &none), WriteAnswer::Failed);
        for code in ["ConversationAlreadyLinkedWithFolder", "ItemNotFound"] {
            assert_eq!(
                classify(400, &json!({"error": {"errorCode": code}})),
                WriteAnswer::NoOp
            );
            assert_eq!(
                classify(400, &json!({"error": {"code": code}})),
                WriteAnswer::NoOp
            );
        }
        assert_eq!(
            classify(400, &json!({"error": {"errorCode": "Other"}})),
            WriteAnswer::Failed
        );
    }

    #[test]
    fn the_log_names_ids_short() {
        let op = FolderOp::Place {
            conversation_id: "19:abcdefghijklmnop@thread.v2".into(),
            folder_id: "0123456789-abcdef".into(),
        };
        assert_eq!(op.short_ids(), "item=abcdefgh section=01234567");
    }
}
