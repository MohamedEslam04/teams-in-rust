//! The access rules as plain data and one pure function. No I/O and no MCP types: the desktop app
//! uses this crate to write the policy, the server uses it to decide on every tool call.
//!
//! The rules (docs/designs/mcp-access-control.md):
//! - Absence means Blocked. A conversation with no entry, a scope that does not exist, or a scope
//!   of another user all decide Blocked.
//! - The master switch and the account switch, when Paused, block everything and keep the
//!   settings.
//! - `Level::Read` satisfies only `Need::Read`; `Level::ReadDraft` also `Need::Draft`;
//!   `Level::ReadReply` also `Need::Reply` (the AI answers by itself, without asking the user:
//!   docs/designs/mcp-auto-reply.md), and only in a chat, never in a channel or on a meeting.
//! - `Need::Attachments` needs a level (any) AND the conversation's attachments switch; no level
//!   alone satisfies it ([`conversation_allows`]).
//! - Calendar, people and the user's own status hang off one on/off switch of the scope.
//! - A meeting needs both that switch and its meeting chat's level ([`meeting_allows`]).
//! - A channel decides like a chat: `Read` reads it, `ReadDraft` also drafts a new post, a thread
//!   reply or a reaction there; a channel thread takes its channel's entry
//!   ([`conversation_allows`]).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use teams_proto::model::{ConversationKind, conversation_kind, split_thread};

/// The `format_version` this build writes. A file with a bigger number was written by a newer app
/// and is read as "everything Blocked".
///
/// 2 added the per-conversation attachments switch (`Scope::attachments`). The bump makes an app
/// that only knows 1 read a new file as "written by a newer IronTeams": everything Blocked, and its
/// writer refuses to overwrite the file, where it would otherwise call the unknown field corrupt and
/// replace the user's settings with an empty policy.
///
/// 3 added the level `read_reply` ([`Level::ReadReply`]), for the same reason.
pub const FORMAT_VERSION: u32 = 3;

/// The oldest `format_version` this build still reads. A version 1 file has no attachments switch,
/// which means off for every conversation; the next write stores it as [`FORMAT_VERSION`].
pub const OLDEST_FORMAT_VERSION: u32 = 1;

/// Open question in the design: may the AI draft status changes when the calendar and people
/// switch is on? Until that is decided, no.
const SELF_STATUS_ALLOWED: bool = false;

/// The longest conversation id a key may have. Real ids are far shorter.
const MAX_ID_LEN: usize = 512;

/// How much the AI may do in one conversation. Absence of a level means Blocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Read,
    ReadDraft,
    /// Everything `ReadDraft` allows, and in a chat the AI may also send an answer by itself
    /// (`auto_reply`), without asking the user first.
    ReadReply,
}

impl Level {
    /// True when this level satisfies `need`.
    pub fn allows(self, need: Need) -> bool {
        match (self, need) {
            (_, Need::Read)
            | (Level::ReadDraft | Level::ReadReply, Need::Draft)
            | (Level::ReadReply, Need::Reply) => true,
            (Level::Read, Need::Draft) | (Level::Read | Level::ReadDraft, Need::Reply) => false,
            // A level alone never opens attachments: the conversation's switch must be on too,
            // which only `decide` can see.
            (_, Need::Attachments) => false,
        }
    }
}

/// What a tool needs from a resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    Read,
    Draft,
    /// Open the images, files and voice messages of a conversation (and, on a meeting, its
    /// transcript): a level of at least `Read` AND the conversation's attachments switch.
    Attachments,
    /// Send an answer without asking the user first. Only a chat at `Level::ReadReply` has it;
    /// a channel, a meeting and everything else never do ([`decide`]).
    Reply,
}

/// The master switch: "AI access: Active / Paused".
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Master {
    #[default]
    Active,
    Paused,
}

/// Something a tool touches. A closed enum: a new tool must pick one of these.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resource {
    /// A 1:1, group or meeting chat or the user's notes, by canonical key.
    Chat(String),
    /// A team channel, by canonical key (a thread resolves to its channel). Its level decides
    /// like a chat's: only `ReadDraft` lets the AI draft a post, thread reply or reaction there.
    Channel(String),
    /// A calendar meeting, by the canonical key of its meeting chat (`19:meeting_…@thread.v2`):
    /// its setting is the setting of that chat, and it also needs the calendar switch.
    Meeting(String),
    /// The calendar (agenda, free time, meeting answers).
    Calendar,
    /// People and presence.
    Directory,
    /// The user's own status and status message.
    SelfStatus,
}

/// The kind of a [`Resource`], without its key: what `TOOL_GATES` and the refusal texts use. A
/// `Chat` gate also serves a `Channel` (the conversation tools take both); `decide` gives a
/// channel the same levels as a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    Chat,
    Channel,
    Meeting,
    Calendar,
    Directory,
    SelfStatus,
}

impl Resource {
    pub fn kind(&self) -> ResourceKind {
        match self {
            Resource::Chat(_) => ResourceKind::Chat,
            Resource::Channel(_) => ResourceKind::Channel,
            Resource::Meeting(_) => ResourceKind::Meeting,
            Resource::Calendar => ResourceKind::Calendar,
            Resource::Directory => ResourceKind::Directory,
            Resource::SelfStatus => ResourceKind::SelfStatus,
        }
    }

    /// The resource a conversation id names: a chat or a channel (a channel thread resolves to
    /// its channel). An id of an unknown kind, or a malformed one, is an error: the caller gives
    /// the same refusal as for a blocked conversation.
    pub fn from_conversation_id(id: &str) -> Result<Resource, KeyError> {
        let key = canonical_key(id)?;
        match conversation_kind(&key, None) {
            ConversationKind::Channel => Ok(Resource::Channel(key)),
            ConversationKind::OneOnOne
            | ConversationKind::Group
            | ConversationKind::Meeting
            | ConversationKind::Notes => Ok(Resource::Chat(key)),
            ConversationKind::Other => Err(KeyError::Unknown),
        }
    }

    /// The meeting whose chat is `thread_id` (the thread of its join link): the same canonical
    /// key as the chat. Only a chat can be a meeting chat; a channel or an unknown kind is an
    /// error, which the caller treats like an event with no chat.
    pub fn meeting(thread_id: &str) -> Result<Resource, KeyError> {
        match Resource::from_conversation_id(thread_id)? {
            Resource::Chat(key) => Ok(Resource::Meeting(key)),
            _ => Err(KeyError::Unknown),
        }
    }
}

/// Why an id cannot be a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyError {
    /// Empty, or only a thread suffix.
    Empty,
    /// Characters or length no conversation id has.
    Malformed,
    /// A well-formed id of a kind the tools do not serve (calls log, system threads).
    Unknown,
}

impl std::fmt::Display for KeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            KeyError::Empty => "empty conversation id",
            KeyError::Malformed => "malformed conversation id",
            KeyError::Unknown => "unknown kind of conversation id",
        })
    }
}

impl std::error::Error for KeyError {}

/// The key a conversation is stored under: the id trimmed, with a `;messageid=...` thread suffix
/// cut off (a channel thread maps to its channel). Case is kept exactly as Teams sends it: two
/// ids that differ only by case are two keys, and the second one is simply Blocked.
///
/// Refuses ids that are empty or hold anything but printable ASCII, a `;` (after the suffix), a
/// `/` or a `\`, or that are longer than any real id.
pub fn canonical_key(id: &str) -> Result<String, KeyError> {
    let (root, _thread) = split_thread(id.trim());
    if root.is_empty() {
        return Err(KeyError::Empty);
    }
    let fine = |c: char| c.is_ascii_graphic() && !matches!(c, ';' | '/' | '\\');
    if root.len() > MAX_ID_LEN || !root.chars().all(fine) {
        return Err(KeyError::Malformed);
    }
    Ok(root)
}

/// The settings of one signed-in account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    /// The object id of the signed-in user. A scope only counts for that user.
    pub user_oid: String,
    /// The per-account pause switch.
    pub paused: bool,
    /// The one "Calendar and people" switch.
    pub calendar_people: bool,
    /// Sparse: a conversation with no entry is Blocked.
    pub conversations: BTreeMap<String, Level>,
    /// The canonical keys of the conversations whose "AI may open attachments" switch is on.
    /// Absent (a version 1 file) or empty means off everywhere. The switch never implies a level:
    /// a key here opens attachments only while it also has an entry in `conversations`.
    #[serde(default)]
    pub attachments: BTreeSet<String>,
}

impl Scope {
    /// An empty scope: nothing enabled, not paused.
    pub fn new(user_oid: &str) -> Scope {
        Scope {
            user_oid: user_oid.to_string(),
            paused: false,
            calendar_people: false,
            conversations: BTreeMap::new(),
            attachments: BTreeSet::new(),
        }
    }

    /// Sets the level of a conversation (`None` blocks it again, and turns its attachments switch
    /// off, so allowing it later starts with the switch off). The id is stored under its canonical
    /// key; an id that has none changes nothing.
    pub fn set_conversation(&mut self, id: &str, level: Option<Level>) -> Result<(), KeyError> {
        let key = canonical_key(id)?;
        match level {
            Some(l) => {
                self.conversations.insert(key, l);
            }
            None => {
                self.conversations.remove(&key);
                self.attachments.remove(&key);
            }
        }
        Ok(())
    }

    /// Turns a conversation's attachments switch on or off, under its canonical key. On needs the
    /// conversation to have a level: for a Blocked one it changes nothing and returns false. True
    /// when the switch is now as asked.
    pub fn set_attachments(&mut self, id: &str, on: bool) -> Result<bool, KeyError> {
        let key = canonical_key(id)?;
        if !on {
            self.attachments.remove(&key);
            return Ok(true);
        }
        if !self.conversations.contains_key(&key) {
            return Ok(false);
        }
        self.attachments.insert(key);
        Ok(true)
    }

    /// Whether the attachments switch of this canonical key is on (whatever its level).
    pub fn attachments_on(&self, key: &str) -> bool {
        self.attachments.contains(key)
    }

    /// Blocks every conversation and turns every attachments switch off; the switches of the
    /// scope stay.
    pub fn block_all(&mut self) {
        self.conversations.clear();
        self.attachments.clear();
    }
}

/// Which scope a call runs in: the account label and tenant, and the signed-in user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeId {
    /// `label@tenant_id`, the key in the state file.
    pub key: String,
    pub user_oid: String,
}

impl ScopeId {
    pub fn new(label: &str, tenant_id: &str, user_oid: &str) -> ScopeId {
        ScopeId {
            key: format!("{label}@{tenant_id}"),
            user_oid: user_oid.to_string(),
        }
    }
}

impl ScopeId {
    /// The scope of the signed-in account: its label, the tenant it works in, and the user's
    /// object id taken from their MRI (`8:orgid:<oid>`). `None` for any other MRI: the server
    /// then does not start, because no scope can be named.
    pub fn from_identity(label: &str, tenant: &str, self_mri: &str) -> Option<ScopeId> {
        let oid = self_mri
            .strip_prefix("8:orgid:")
            .filter(|o| !o.is_empty())?;
        Some(ScopeId::new(label, tenant, oid))
    }
}

/// The parsed state file, or the all-blocked stand-in for one that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub format_version: u32,
    /// +1 on every write, so the access log can say which policy a call saw.
    pub generation: u64,
    pub master: Master,
    pub migrated_legacy_allowlist: bool,
    /// By `label@tenant_id`.
    pub scopes: BTreeMap<String, Scope>,
    /// Set (never read from the file) when the file could not be used: everything is Blocked and
    /// the refusal says the settings could not be read.
    #[serde(skip)]
    unreadable: Option<String>,
    /// Set (never read from the file) with `unreadable` when the file was written by a newer
    /// IronTeams: the refusal then says so, instead of "could not be read".
    #[serde(skip)]
    newer: bool,
}

impl Default for Policy {
    /// What a missing file means: Active, and nothing enabled.
    fn default() -> Policy {
        Policy {
            format_version: FORMAT_VERSION,
            generation: 0,
            master: Master::Active,
            migrated_legacy_allowlist: false,
            scopes: BTreeMap::new(),
            unreadable: None,
            newer: false,
        }
    }
}

impl Policy {
    /// A policy that blocks everything because the file could not be used (`reason` is for logs,
    /// never for the model).
    pub fn deny_all(reason: impl Into<String>) -> Policy {
        Policy {
            unreadable: Some(reason.into()),
            ..Policy::default()
        }
    }

    /// Like [`Policy::deny_all`], for a file a newer IronTeams wrote: the refusal says to update.
    pub fn deny_newer(reason: impl Into<String>) -> Policy {
        Policy {
            newer: true,
            ..Policy::deny_all(reason)
        }
    }

    /// The decision that stops every call when the file could not be used, if it could not.
    fn unusable(&self) -> Option<Decision> {
        self.unreadable.as_ref().map(|_| {
            if self.newer {
                Decision::SettingsNewer
            } else {
                Decision::SettingsUnreadable
            }
        })
    }

    /// Why the file could not be used, if it could not.
    pub fn unreadable_reason(&self) -> Option<&str> {
        self.unreadable.as_deref()
    }

    /// The scope of `id`, if it exists and belongs to the same signed-in user.
    pub fn scope(&self, id: &ScopeId) -> Option<&Scope> {
        self.scopes
            .get(&id.key)
            .filter(|s| s.user_oid == id.user_oid)
    }

    /// The scope of `id` for editing. A scope of another user under the same key (a label that
    /// was removed and recreated) is replaced by an empty one.
    pub fn scope_entry(&mut self, id: &ScopeId) -> &mut Scope {
        let s = self
            .scopes
            .entry(id.key.clone())
            .or_insert_with(|| Scope::new(&id.user_oid));
        if s.user_oid != id.user_oid {
            *s = Scope::new(&id.user_oid);
        }
        s
    }

    /// Removes every scope of an account label (all its tenants). False when there was none.
    /// Labels cannot contain `@`, so a key belongs to `label` when it starts with `label@`.
    pub fn purge_label(&mut self, label: &str) -> bool {
        let prefix = format!("{label}@");
        let before = self.scopes.len();
        self.scopes.retain(|key, _| !key.starts_with(&prefix));
        self.scopes.len() != before
    }
}

/// What a call may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allowed,
    /// No entry, too low a level, or a switch that is off.
    Blocked,
    MasterPaused,
    AccountPaused,
    /// The state file has no usable meaning: corrupt or unreadable.
    SettingsUnreadable,
    /// The state file was written by a newer IronTeams than this server: the same refusal of
    /// everything, with its own text and log name.
    SettingsNewer,
}

impl Decision {
    pub fn is_allowed(self) -> bool {
        self == Decision::Allowed
    }

    /// The `decision` field of the access log.
    pub fn audit_name(self) -> &'static str {
        match self {
            Decision::Allowed => "allowed",
            Decision::Blocked => "blocked",
            Decision::MasterPaused => "master_paused",
            Decision::AccountPaused => "account_paused",
            Decision::SettingsUnreadable => "settings_unreadable",
            Decision::SettingsNewer => "settings_newer",
        }
    }

    /// The fixed text a refused call returns, or `None` when it is allowed. A blocked
    /// conversation gets the same text as an unknown one.
    pub fn refusal(self, kind: ResourceKind) -> Option<&'static str> {
        Some(match self {
            Decision::Allowed => return None,
            Decision::MasterPaused => REFUSAL_MASTER_PAUSED,
            Decision::AccountPaused => REFUSAL_ACCOUNT_PAUSED,
            Decision::SettingsUnreadable => REFUSAL_UNREADABLE,
            Decision::SettingsNewer => REFUSAL_NEWER,
            Decision::Blocked => match kind {
                ResourceKind::Chat | ResourceKind::Channel => REFUSAL,
                ResourceKind::Meeting => REFUSAL_MEETING,
                ResourceKind::Calendar | ResourceKind::Directory => REFUSAL_CALENDAR_PEOPLE,
                ResourceKind::SelfStatus => REFUSAL_SELF_STATUS,
            },
        })
    }
}

/// Decides whether a call that needs `need` on `resource` may go ahead, in the account `scope`.
/// Pure: the same inputs always give the same answer.
pub fn decide(policy: &Policy, scope: &ScopeId, resource: &Resource, need: Need) -> Decision {
    if let Some(d) = policy.unusable() {
        return d;
    }
    if policy.master == Master::Paused {
        return Decision::MasterPaused;
    }
    let Some(s) = policy.scope(scope) else {
        return Decision::Blocked;
    };
    if s.paused {
        return Decision::AccountPaused;
    }
    let allowed = match resource {
        Resource::Chat(key) => conversation_allows(s, key, need),
        // Only a chat can be answered without asking, whatever the file says.
        _ if need == Need::Reply => false,
        Resource::Channel(key) => conversation_allows(s, key, need),
        Resource::Meeting(key) => meeting_allows(s, key, need),
        Resource::Calendar | Resource::Directory => s.calendar_people,
        Resource::SelfStatus => SELF_STATUS_ALLOWED && s.calendar_people,
    };
    if allowed {
        Decision::Allowed
    } else {
        Decision::Blocked
    }
}

/// How a conversation's entry decides. A chat and a channel decide alike: `Read` reads it,
/// `ReadDraft` also lets the AI draft there (in a channel: a new post, a reply in one of its
/// threads, or a reaction), and no entry is Blocked. A draft is still only sent by `send_draft`,
/// after the user approved it, which decides `Need::Draft` again. Only `auto_reply`
/// (`Need::Reply`) sends without that approval.
///
/// | conversation | its entry   | `Need::Read` | `Need::Draft` |
/// |--------------|-------------|--------------|---------------|
/// | chat         | none        | Blocked      | Blocked       |
/// | chat         | `Read`      | Allowed      | Blocked       |
/// | chat         | `ReadDraft` | Allowed      | Allowed       |
/// | channel      | none        | Blocked      | Blocked       |
/// | channel      | `Read`      | Allowed      | Blocked       |
/// | channel      | `ReadDraft` | Allowed      | Allowed       |
///
/// `Need::Attachments` is a read: chats and channels alike, it is Allowed only when the entry has
/// a level (any) AND the attachments switch of the same key is on. The switch without a level, or
/// a level without the switch, is Blocked.
///
/// `ReadReply` decides like `ReadDraft` for these needs. `Need::Reply` is Allowed only for a chat
/// whose entry is `ReadReply`; [`decide`] refuses it for a channel before it gets here.
///
/// A channel thread has no entry of its own: its id resolves to its channel's key
/// ([`Resource::from_conversation_id`]), so it decides by the channel's entry.
fn conversation_allows(s: &Scope, key: &str, need: Need) -> bool {
    let Some(level) = s.conversations.get(key) else {
        return false;
    };
    match need {
        Need::Read | Need::Draft | Need::Reply => level.allows(need),
        Need::Attachments => level.allows(Need::Read) && s.attachments_on(key),
    }
}

/// How a meeting's access is composed. A meeting is allowed only when BOTH hold:
///
/// | `calendar_people` | the meeting chat's level | `Need::Read` | `Need::Draft` |
/// |-------------------|--------------------------|--------------|---------------|
/// | off               | any, or none             | Blocked      | Blocked       |
/// | on                | none                     | Blocked      | Blocked       |
/// | on                | `Read`                   | Allowed      | Blocked       |
/// | on                | `ReadDraft`              | Allowed      | Allowed       |
///
/// `Need::Attachments` (a meeting's transcript) also needs both, and the meeting chat's
/// attachments switch on top: a transcript is the whole spoken content, so it takes the same
/// switch as the chat's files, not the plain read level.
///
/// The level is the entry of the meeting chat's key in `conversations`: the setting of a meeting
/// is the setting of its chat, so the AI cannot learn the invitation text of a meeting whose chat
/// it may not read. The pause switches and an unreadable file are decided before this.
fn meeting_allows(s: &Scope, key: &str, need: Need) -> bool {
    s.calendar_people && conversation_allows(s, key, need)
}

/// The decision for a call that touches no resource of its own (a tool that only needs a live
/// session, such as `discard_draft`): the unreadable-policy check and the two pause switches.
pub fn decide_session(policy: &Policy, scope: &ScopeId) -> Decision {
    if let Some(d) = policy.unusable() {
        return d;
    }
    if policy.master == Master::Paused {
        return Decision::MasterPaused;
    }
    if policy.scope(scope).is_some_and(|s| s.paused) {
        return Decision::AccountPaused;
    }
    Decision::Allowed
}

/// What a tool needs before it may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// The resource kind it works on, and what it needs from it.
    Resource { kind: ResourceKind, need: Need },
    /// `send_draft`: the resource the draft froze, with `Need::Draft`, checked again at send time.
    FromDraft,
    /// Only a live session (not paused, settings readable).
    Session,
}

/// One row of [`TOOL_GATES`].
#[derive(Debug, Clone, Copy)]
pub struct ToolGate {
    pub tool: &'static str,
    pub gate: Gate,
}

const fn row(tool: &'static str, kind: ResourceKind, need: Need) -> ToolGate {
    ToolGate {
        tool,
        gate: Gate::Resource { kind, need },
    }
}

/// The one table that says what every MCP tool needs. A test lists the tools the routers
/// register and fails when one is missing here, or listed here and not registered.
pub const TOOL_GATES: &[ToolGate] = &[
    row("list_chats", ResourceKind::Chat, Need::Read),
    row("read_chat", ResourceKind::Chat, Need::Read),
    row("catch_up", ResourceKind::Chat, Need::Read),
    // What the user did since a time, in the chats and channels shared with AI: each conversation,
    // and each call by its chat, is decided before its content is returned (`Gateway::calls`).
    row("my_day", ResourceKind::Chat, Need::Read),
    // The shared chats and channels whose last message waits on the user's reply (the app's
    // "Waiting on me" rule): the account's list filtered first, then only allowed ones are read.
    row("waiting_on_me", ResourceKind::Chat, Need::Read),
    row("search_messages", ResourceKind::Chat, Need::Read),
    // Opens an image or voice message of a chat or channel message: the conversation's level AND
    // its attachments switch (`Gateway::attachments_conversation`); a channel thread is its channel.
    row("read_attachment", ResourceKind::Chat, Need::Attachments),
    // Transcribes a voice message of a chat message with the engine of Settings when no transcript
    // is stored: the same gate as opening it (`Gateway::attachments_conversation`).
    row("transcribe_voice", ResourceKind::Chat, Need::Attachments),
    // Teams' transcript of a meeting recording announced in a chat, meeting chat or channel: the
    // conversation's own level, as `read_chat` (the recording notice is one of its messages).
    row("read_meeting_transcript", ResourceKind::Chat, Need::Read),
    // Follows a chat, meeting chat or channel (a channel thread is its channel): every new message
    // there is pushed to the session. Every poll is checked again (`Gateway::watch_check`).
    row("watch_conversation", ResourceKind::Chat, Need::Read),
    row("find_people", ResourceKind::Directory, Need::Read),
    row("get_presence", ResourceKind::Directory, Need::Read),
    row("calendar_agenda", ResourceKind::Calendar, Need::Read),
    row("meeting_detail", ResourceKind::Meeting, Need::Read),
    row("find_free_time", ResourceKind::Calendar, Need::Read),
    row("draft_message", ResourceKind::Chat, Need::Draft),
    row("draft_edit_message", ResourceKind::Chat, Need::Draft),
    row("draft_delete_message", ResourceKind::Chat, Need::Draft),
    row("draft_undelete_message", ResourceKind::Chat, Need::Draft),
    row("draft_reaction", ResourceKind::Chat, Need::Draft),
    // Both conversations (the one the message is in, the one it goes to) need the same level.
    row("draft_forward", ResourceKind::Chat, Need::Draft),
    // Chats only: a channel is refused with its own text (the pin bar API is for chats).
    row("draft_pin_message", ResourceKind::Chat, Need::Draft),
    row("draft_save_message", ResourceKind::Chat, Need::Draft),
    row("draft_mark_read", ResourceKind::Chat, Need::Draft),
    row("draft_mark_unread", ResourceKind::Chat, Need::Draft),
    row("list_scheduled", ResourceKind::Chat, Need::Read),
    row("draft_cancel_scheduled", ResourceKind::Chat, Need::Draft),
    row("draft_presence", ResourceKind::SelfStatus, Need::Draft),
    row("draft_status_note", ResourceKind::SelfStatus, Need::Draft),
    row("draft_meeting_response", ResourceKind::Meeting, Need::Draft),
    // Send an answer, or leave one for the user, without asking first: chats only, at the level
    // `ReadReply` (docs/designs/mcp-auto-reply.md).
    row("auto_reply", ResourceKind::Chat, Need::Reply),
    row("hold_reply", ResourceKind::Chat, Need::Reply),
    ToolGate {
        tool: "send_draft",
        gate: Gate::FromDraft,
    },
    ToolGate {
        tool: "discard_draft",
        gate: Gate::Session,
    },
    // Stopping a watch and listing the watches touch no conversation's content: the session only.
    ToolGate {
        tool: "unwatch_conversation",
        gate: Gate::Session,
    },
    ToolGate {
        tool: "list_watches",
        gate: Gate::Session,
    },
];

/// The gate of a tool, if it is in the table.
pub fn gate_of(tool: &str) -> Option<Gate> {
    TOOL_GATES.iter().find(|t| t.tool == tool).map(|t| t.gate)
}

// The refusal and footer texts are part of the security surface: tests pin every word. A text
// about a conversation never holds its id, title or anything else about it.

/// A blocked, unknown or malformed conversation id (a bad thread suffix too): one text for all
/// of them, chats and channels alike.
pub const REFUSAL: &str = "Conversation not available: it does not exist, or the user has not allowed AI to use it in IronTeams.";
/// `auto_reply` and `hold_reply` in a chat the AI may read but not answer by itself. Only for a
/// chat it can read already, so it tells nothing about any other: those keep [`REFUSAL`].
pub const REFUSAL_REPLY: &str =
    "The user has not allowed replies by itself in this chat. Use draft_message and ask the user.";
/// A meeting that is blocked, or that has no Teams chat to take its setting from: one text for
/// both, so it says nothing about the meeting.
pub const REFUSAL_MEETING: &str = "Meeting not available: it is not shared with AI in IronTeams, or it has no Teams chat the user can share.";
pub const REFUSAL_CALENDAR_PEOPLE: &str =
    "The user has not allowed AI to use the calendar and people in IronTeams.";
pub const REFUSAL_SELF_STATUS: &str =
    "AI may not change the user's status or status message in this version of IronTeams.";
pub const REFUSAL_MASTER_PAUSED: &str =
    "AI access is paused in IronTeams. Ask the user to resume it.";
pub const REFUSAL_ACCOUNT_PAUSED: &str =
    "AI access is paused for this account in IronTeams. Ask the user to resume it.";
pub const REFUSAL_UNREADABLE: &str =
    "The AI access settings could not be read. Ask the user to open IronTeams and check them.";

/// The state file has a `format_version` this build does not know. It says why and what to do,
/// and nothing about any conversation.
pub const REFUSAL_NEWER: &str = "The AI access settings were saved by a newer version of IronTeams than this MCP server understands, so every request is refused. Ask the user to update IronTeams (this MCP server is part of the app) and restart it.";

/// The sentence every list-shaped result ends with: how many conversations of the account are not
/// shared. `n` is account-wide and never depends on a query; `at_least` is for a list that was
/// capped.
pub fn footer(n: usize, at_least: bool) -> String {
    let lead = if at_least { "At least " } else { "" };
    if n == 1 {
        format!(
            "{lead}1 other conversation is not shared with AI; the user can allow it in IronTeams."
        )
    } else {
        format!(
            "{lead}{n} other conversations are not shared with AI; the user can allow them in IronTeams."
        )
    }
}

#[cfg(test)]
mod tests;
