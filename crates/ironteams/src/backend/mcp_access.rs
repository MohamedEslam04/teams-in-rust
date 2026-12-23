//! Per-conversation AI access (docs/mcp-access-control design): what the AI apps connected through
//! the MCP server may read and draft, set from the chat's own screen.
//!
//! The setting is local only and never sent to Teams, like `Local.hidden` in `lists`. It lives in
//! `<config dir>/mcp-access.json`, which this module is the only writer of (one [`PolicyWriter`],
//! held by the engine); the MCP server re-reads it on every tool call. Every conversation is
//! Blocked unless the file says otherwise, so nothing here ever enables anything by itself: the
//! first time the user sets something above Blocked, a one-time explainer comes first
//! (`mcp_ai_explainer_seen` in the account's store).
//!
//! A chat or channel the AI can read also has an "AI may open attachments" switch (images, files, voice
//! messages and, on a meeting chat, the meeting's transcript; docs/designs/
//! mcp-attachments-and-transcripts.md). It never gives a level: it is offered only above Blocked,
//! turning it on for a Blocked chat changes nothing, and blocking a chat turns it off.
//!
//! A channel takes the same levels as a chat: at "Can read and draft" the AI may draft a new post,
//! a reply in a thread or a reaction there, each sent only after the user approves it in the AI
//! app. It has the same attachments switch as a chat (off by default; the policy decides it the
//! same way). The
//! Team menu's "Let AI read all channels…" sets "Can read" on the team's channels that are Blocked
//! when the user confirms (a snapshot: channels made later stay Blocked) and keeps one undo of it.
//!
//! A chat (not a channel, not the user's own notes) also has "Can read and reply by itself"
//! (docs/designs/mcp-auto-reply.md): the AI sends there without asking. The first time it is picked
//! an explanation of its own comes first (`mcp_ai_auto_reply_explainer_seen`), after the general
//! one when neither was answered. The replies the AI was not sure of are in `held_replies`.
//!
//! The UI talks to this module through the `AiAccessStore` commands (`McpAccessCmd::parse`) and
//! gets the whole view back as one plain [`AiAccessData`] after every change.

use super::Engine;
use crate::mcp_access_data::{AiAccessData, AiAccessRow, BLOCKED, READ, READ_DRAFT, READ_REPLY};
use mcp::{
    Decision, Level, Master, Need, Policy, PolicyReader, PolicyWriter, Resource, Scope, ScopeId,
};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use teams_proto::model::{ConversationKind, conversation_kind};
use teams_proto::teams::TeamEntry;

/// Store key of the "the first-time explainer was answered" flag.
const KV_EXPLAINER: &str = "mcp_ai_explainer_seen";
/// Store key of the same flag for the explanation of "Can read and reply by itself".
const KV_REPLY_EXPLAINER: &str = "mcp_ai_auto_reply_explainer_seen";

const NO_TEAM_CHANNELS: &str = "The channels of this team are not known yet.";
const NO_ACCOUNT: &str = "AI access is not available for this account.";
const NOT_SAVED: &str = "AI access could not be saved. Update IronTeams and try again.";

/// The one notice of the first start after the old allowlist was moved away.
const MIGRATED_NOTICE: &str = "AI access changed: IronTeams' MCP server no longer uses the old account allowlist. Nothing is enabled; choose what the AI may read in each chat.";

/// Commands of the AI access UI (`AiAccessStore.command(name, argument)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpAccessCmd {
    /// A list row's menu: make this conversation the one the controls talk about.
    Open(String),
    /// The calendar event view: the meeting chat its AI access control talks about. Kept apart
    /// from `Open`, so the open chat's chip never takes a meeting's level.
    OpenMeeting(String),
    /// A conversation's level; `None` is Blocked.
    SetLevel(String, Option<Level>),
    /// A chat's "AI may open attachments" switch: true is on.
    SetAttachments(String, bool),
    /// The master switch: true is Paused.
    Master(bool),
    /// This account's pause switch: true is Paused.
    AccountPause(bool),
    /// The "Calendar and people" switch.
    CalendarPeople(bool),
    /// The overview's one-click Block.
    Block(String),
    BlockAll,
    /// The overview and the connect dialog open: their data is refreshed.
    Overview,
    Connect,
    /// The connect dialog's "Set up Claude Code" and "Set up Claude Desktop" (run off the lane,
    /// `ai_app_setup`).
    ConnectSetup,
    ConnectSetupDesktop,
    /// The first-time explainer's answer.
    ExplainerConfirm,
    ExplainerCancel,
    /// The answer of the explanation of "Can read and reply by itself".
    AutoExplainerConfirm,
    AutoExplainerCancel,
    /// The Team menu's "Let AI read all channels…" for this team id: snapshots the team's
    /// channels that are Blocked now and asks the user.
    TeamChannels(String),
    /// The answer of that confirmation.
    TeamChannelsConfirm,
    TeamChannelsCancel,
    /// Puts the channels the last bulk change set back to what they were.
    TeamChannelsUndo,
}

impl McpAccessCmd {
    /// `None` for an unknown name or an argument that does not fit it.
    pub fn parse(name: &str, arg: &str) -> Option<McpAccessCmd> {
        let id = || (!arg.is_empty()).then(|| arg.to_string());
        let on = || match arg {
            "on" => Some(true),
            "off" => Some(false),
            _ => None,
        };
        Some(match name {
            "open" => McpAccessCmd::Open(id()?),
            "open-meeting" => McpAccessCmd::OpenMeeting(id()?),
            "set-level" => {
                let (id, level) = arg.split_once('\t')?;
                if id.is_empty() {
                    return None;
                }
                let level = match level {
                    BLOCKED => None,
                    READ => Some(Level::Read),
                    READ_DRAFT => Some(Level::ReadDraft),
                    READ_REPLY => Some(Level::ReadReply),
                    _ => return None,
                };
                McpAccessCmd::SetLevel(id.to_string(), level)
            }
            "set-attachments" => {
                let (id, on) = arg.split_once('\t')?;
                if id.is_empty() {
                    return None;
                }
                let on = match on {
                    "on" => true,
                    "off" => false,
                    _ => return None,
                };
                McpAccessCmd::SetAttachments(id.to_string(), on)
            }
            "master" => McpAccessCmd::Master(match arg {
                "paused" => true,
                "active" => false,
                _ => return None,
            }),
            "account-pause" => McpAccessCmd::AccountPause(on()?),
            "calendar-people" => McpAccessCmd::CalendarPeople(on()?),
            "block" => McpAccessCmd::Block(id()?),
            "block-all" => McpAccessCmd::BlockAll,
            "overview" => McpAccessCmd::Overview,
            "connect" => McpAccessCmd::Connect,
            "connect-setup" => McpAccessCmd::ConnectSetup,
            "connect-setup-desktop" => McpAccessCmd::ConnectSetupDesktop,
            "explainer-confirm" => McpAccessCmd::ExplainerConfirm,
            "explainer-cancel" => McpAccessCmd::ExplainerCancel,
            "auto-explainer-confirm" => McpAccessCmd::AutoExplainerConfirm,
            "auto-explainer-cancel" => McpAccessCmd::AutoExplainerCancel,
            "team-channels" => McpAccessCmd::TeamChannels(id()?),
            "team-channels-confirm" => McpAccessCmd::TeamChannelsConfirm,
            "team-channels-cancel" => McpAccessCmd::TeamChannelsCancel,
            "team-channels-undo" => McpAccessCmd::TeamChannelsUndo,
            _ => return None,
        })
    }
}

/// What the conversations a bulk change set were before it, by key: its undo.
type Undo = Vec<(String, Option<Level>)>;

/// One edit of the state file.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Change {
    /// A conversation's key and its level (`None` removes the entry and the attachments switch).
    Level(String, Option<Level>),
    /// A conversation's key and its attachments switch (on only takes for a key with a level).
    Attachments(String, bool),
    /// The bulk "Can read" on these channel keys of a team (named for the notice): only the
    /// ones still Blocked change.
    ReadChannels {
        team: String,
        keys: Vec<String>,
    },
    /// The undo of the last bulk change.
    Restore(Undo),
    CalendarPeople(bool),
    AccountPaused(bool),
    Master(bool),
    BlockAll,
}

impl Change {
    /// Everything but the master switch lives in the account's scope.
    fn needs_scope(&self) -> bool {
        !matches!(self, Change::Master(_))
    }

    /// Whether this change gives the AI more than it had: the first one asks the user first.
    fn widens(&self) -> bool {
        match self {
            Change::Level(_, level) => level.is_some(),
            Change::Attachments(_, on) => *on,
            Change::ReadChannels { keys, .. } => !keys.is_empty(),
            Change::Restore(undo) => undo.iter().any(|(_, level)| level.is_some()),
            Change::CalendarPeople(on) => *on,
            Change::AccountPaused(_) | Change::Master(_) | Change::BlockAll => false,
        }
    }

    /// Whether this change lets the AI answer without asking: it has an explanation of its own.
    fn replies_by_itself(&self) -> bool {
        matches!(self, Change::Level(_, Some(Level::ReadReply)))
    }

    /// Edits the policy. The bulk change returns its undo.
    fn apply(&self, policy: &mut Policy, scope: Option<&ScopeId>) -> Option<Undo> {
        match (self, scope) {
            (Change::Master(paused), _) => {
                policy.master = if *paused {
                    Master::Paused
                } else {
                    Master::Active
                };
            }
            (Change::Level(key, level), Some(s)) => {
                // The key is already canonical, so this cannot fail.
                let _ = policy.scope_entry(s).set_conversation(key, *level);
            }
            (Change::Attachments(key, on), Some(s)) => {
                // Canonical already; on for a Blocked key changes nothing.
                let _ = policy.scope_entry(s).set_attachments(key, *on);
            }
            (Change::ReadChannels { keys, .. }, Some(s)) => {
                return Some(allow_read(policy.scope_entry(s), keys));
            }
            (Change::Restore(undo), Some(s)) => restore(policy.scope_entry(s), undo),
            (Change::CalendarPeople(on), Some(s)) => policy.scope_entry(s).calendar_people = *on,
            (Change::AccountPaused(on), Some(s)) => policy.scope_entry(s).paused = *on,
            (Change::BlockAll, Some(s)) => policy.scope_entry(s).block_all(),
            (_, None) => {}
        }
        None
    }
}

/// The current channels of a team for the bulk change, as (key, name): every channel that is not
/// deleted, General first, then by name. An id that is not a channel's is left out.
fn team_channels(team: &TeamEntry) -> Vec<(String, String)> {
    let mut out: Vec<(bool, String, String)> = team
        .channels
        .iter()
        .filter(|c| !c.is_deleted)
        .filter_map(|c| match Resource::from_conversation_id(&c.id) {
            Ok(Resource::Channel(key)) => Some((!c.is_general, key, c.name.clone())),
            _ => None,
        })
        .collect();
    out.sort_by_cached_key(|(later, key, name)| (*later, name.to_lowercase(), key.clone()));
    out.into_iter().map(|(_, key, name)| (key, name)).collect()
}

/// The channels the AI cannot read yet in this scope (no scope: all of them): what the bulk
/// change would set.
fn still_blocked(scope: Option<&Scope>, channels: Vec<(String, String)>) -> Vec<(String, String)> {
    channels
        .into_iter()
        .filter(|(key, _)| scope.is_none_or(|s| !s.conversations.contains_key(key)))
        .collect()
}

/// Sets "Can read" on each key that is still Blocked and returns what each one it changed was
/// before. A key that already has a level keeps it and is not in the undo.
fn allow_read(scope: &mut Scope, keys: &[String]) -> Undo {
    let mut undo = Undo::new();
    for key in keys {
        let before = scope.conversations.get(key).copied();
        if before.is_none() && scope.set_conversation(key, Some(Level::Read)).is_ok() {
            undo.push((key.clone(), before));
        }
    }
    undo
}

/// Puts each conversation of an undo back to the level it had.
fn restore(scope: &mut Scope, undo: &[(String, Option<Level>)]) {
    for (key, level) in undo {
        let _ = scope.set_conversation(key, *level);
    }
}

/// The notice after the bulk change.
fn read_channels_notice(n: usize, team: &str) -> String {
    let what = if n == 1 {
        "1 channel".to_string()
    } else {
        format!("{n} channels")
    };
    format!("The AI can now read {what} of {team}. To undo it, open AI access: review.")
}

/// The state file's reader and writer for the directories in use. One per engine: the writer's
/// lock is what orders the app's own writes.
struct Files {
    paths: session::Paths,
    writer: PolicyWriter,
    reader: PolicyReader,
}

#[derive(Default)]
pub(super) struct State {
    files: Option<Arc<Files>>,
    /// The conversation the chip and popover talk about: the open chat, or the row whose menu
    /// was opened.
    target: Option<String>,
    /// The meeting chat the calendar event view's control talks about.
    meeting: Option<String>,
    /// The chat that was open when the header was last drawn (it moves `target` when it changes).
    opened: Option<String>,
    /// A change waiting for the answer of the first-time explainer, or of the explanation of
    /// "Can read and reply by itself".
    pending: Option<Change>,
    /// The Team menu's bulk change waiting for the user's confirmation.
    bulk: Option<Bulk>,
    /// The undo of the last bulk change that was written (one level).
    undo: Option<Undo>,
    /// The AI apps as last looked at (`ai_apps_refresh`); `None` before the first look.
    apps: Option<super::ai_app_setup::AppStatus>,
    /// "Set up Claude Code" is running, and the answer of the last one.
    pub(super) setup_busy: bool,
    pub(super) setup_result: Option<super::ai_app_setup::SetupResult>,
    /// Tests: the directories to use instead of the user's.
    #[cfg(test)]
    paths: Option<session::Paths>,
}

/// A team's channels the bulk change asks about: the team's name and its channels that were
/// Blocked when the user chose it, as (key, name).
#[derive(Debug)]
struct Bulk {
    team: String,
    channels: Vec<(String, String)>,
}

#[cfg(not(test))]
fn resolve_paths(_: &State) -> Option<session::Paths> {
    session::Paths::new().ok()
}

#[cfg(test)]
fn resolve_paths(st: &State) -> Option<session::Paths> {
    st.paths.clone()
}

impl Engine {
    /// Runs one command of the AI access UI. Quick and local: it runs to its end in its lane.
    pub(super) fn mcp_access_cmd(&self, cmd: McpAccessCmd) {
        match cmd {
            McpAccessCmd::Open(id) => {
                self.mcp_access.lock().unwrap().target = Some(id);
                self.push_ai_access();
            }
            McpAccessCmd::OpenMeeting(id) => {
                self.mcp_access.lock().unwrap().meeting = Some(id);
                self.push_ai_access();
            }
            // Replying by itself is for chats with other people only.
            McpAccessCmd::SetLevel(id, Some(Level::ReadReply)) => {
                if let Some(key) = reply_key(&id) {
                    self.mcp_request(Change::Level(key, Some(Level::ReadReply)));
                }
            }
            // A chat and a channel take every other level (a thread's id is its channel's).
            McpAccessCmd::SetLevel(id, Some(level)) => {
                if let Ok(Resource::Chat(key) | Resource::Channel(key)) =
                    Resource::from_conversation_id(&id)
                {
                    self.mcp_request(Change::Level(key, Some(level)));
                }
            }
            // Taking a level away is always fine, for any id that has a key.
            McpAccessCmd::SetLevel(id, None) | McpAccessCmd::Block(id) => {
                if let Ok(key) = mcp::canonical_key(&id) {
                    self.mcp_request(Change::Level(key, None));
                }
            }
            // A chat and a channel have the switch (a thread's is its channel's); turning it off
            // is always fine.
            McpAccessCmd::SetAttachments(id, true) => {
                if let Ok(Resource::Chat(key) | Resource::Channel(key)) =
                    Resource::from_conversation_id(&id)
                {
                    self.mcp_request(Change::Attachments(key, true));
                }
            }
            McpAccessCmd::SetAttachments(id, false) => {
                if let Ok(key) = mcp::canonical_key(&id) {
                    self.mcp_request(Change::Attachments(key, false));
                }
            }
            McpAccessCmd::Master(paused) => self.mcp_request(Change::Master(paused)),
            McpAccessCmd::AccountPause(paused) => self.mcp_request(Change::AccountPaused(paused)),
            McpAccessCmd::CalendarPeople(on) => self.mcp_request(Change::CalendarPeople(on)),
            McpAccessCmd::BlockAll => self.mcp_request(Change::BlockAll),
            // Opening them is when the AI apps' files are read again.
            McpAccessCmd::Overview | McpAccessCmd::Connect => self.ai_apps_refresh(),
            // Dispatched off the lane (`Engine::handle_inner`); a direct call only shows the view.
            McpAccessCmd::ConnectSetup | McpAccessCmd::ConnectSetupDesktop => self.push_ai_access(),
            McpAccessCmd::ExplainerConfirm => {
                self.explainer_answered(KV_EXPLAINER);
                let pending = self.mcp_access.lock().unwrap().pending.take();
                match pending {
                    Some(change) => self.mcp_explained(change),
                    None => self.push_ai_access(),
                }
            }
            McpAccessCmd::AutoExplainerConfirm => {
                self.explainer_answered(KV_REPLY_EXPLAINER);
                let pending = self.mcp_access.lock().unwrap().pending.take();
                match pending {
                    Some(change) => self.mcp_write(change),
                    None => self.push_ai_access(),
                }
            }
            McpAccessCmd::ExplainerCancel | McpAccessCmd::AutoExplainerCancel => {
                self.mcp_access.lock().unwrap().pending = None;
                self.push_ai_access();
            }
            McpAccessCmd::TeamChannels(team) => self.mcp_bulk_ask(&team),
            McpAccessCmd::TeamChannelsConfirm => {
                let bulk = self.mcp_access.lock().unwrap().bulk.take();
                match bulk {
                    Some(b) => self.mcp_request(Change::ReadChannels {
                        team: b.team,
                        keys: b.channels.into_iter().map(|(key, _)| key).collect(),
                    }),
                    None => self.push_ai_access(),
                }
            }
            McpAccessCmd::TeamChannelsCancel => {
                self.mcp_access.lock().unwrap().bulk = None;
                self.push_ai_access();
            }
            McpAccessCmd::TeamChannelsUndo => {
                let undo = self.mcp_access.lock().unwrap().undo.clone();
                if let Some(undo) = undo {
                    self.mcp_request(Change::Restore(undo));
                }
            }
        }
    }

    /// The Team menu's "Let AI read all channels…": snapshots the team's channels that are
    /// Blocked now and opens the confirmation. Channels made later are not in it, so they stay
    /// Blocked.
    fn mcp_bulk_ask(&self, team_id: &str) {
        let team = {
            let manage = self.manage.lock().unwrap();
            manage
                .page
                .team(team_id)
                .filter(|t| !t.is_deleted)
                .map(|t| (t.name.clone(), team_channels(t)))
        };
        let Some((team, channels)) = team.filter(|(_, c)| !c.is_empty()) else {
            self.ui.banner(NO_TEAM_CHANNELS.into());
            return;
        };
        let policy = mcp_policy(self.mcp_view_files().as_ref());
        let scope = self.mcp_scope();
        let channels = still_blocked(scope.as_ref().and_then(|s| policy.scope(s)), channels);
        if channels.is_empty() {
            self.ui
                .info(format!("The AI can already read every channel of {team}."));
            return;
        }
        self.mcp_access.lock().unwrap().bulk = Some(Bulk { team, channels });
        self.push_ai_access();
        self.ui.ai_access_bulk();
    }

    /// The header was drawn: when the open chat is another one than before, the controls talk
    /// about it.
    pub(super) fn mcp_header_changed(&self, current: Option<&str>) {
        {
            let mut st = self.mcp_access.lock().unwrap();
            if st.opened.as_deref() == current {
                return;
            }
            st.opened = current.map(str::to_string);
            st.target = st.opened.clone();
        }
        self.push_ai_access();
    }

    /// Start-up: fills the store and tells, once, that the old allowlist was moved away.
    pub(super) fn mcp_access_start(&self) {
        if let Some(labels) = take_migrated() {
            tracing::info!(
                accounts = labels.len(),
                "the old MCP allowlist was moved away"
            );
            self.ui.info(MIGRATED_NOTICE.into());
        }
        self.ai_apps_refresh();
    }

    /// Looks at the AI apps of this computer again, then shows the view.
    pub(super) fn ai_apps_refresh(&self) {
        // The UI tests run a real engine: what they show must not depend on the AI apps of the
        // machine that runs them, so they set the status themselves.
        if cfg!(test) {
            self.push_ai_access();
            return;
        }
        let data_dir = self.mcp_view_files().map(|f| f.paths.data_dir.clone());
        let status = super::ai_app_setup::look(data_dir.as_deref());
        self.mcp_access.lock().unwrap().apps = Some(status);
        self.push_ai_access();
    }

    /// A change the user asked for: held for the first-time explainer when it gives the AI more
    /// than it had and the explainer was not answered yet, else written.
    fn mcp_request(&self, change: Change) {
        if change.widens() && !self.explainer_seen(KV_EXPLAINER) {
            self.mcp_access.lock().unwrap().pending = Some(change);
            self.ui.ai_access_explainer();
            return;
        }
        self.mcp_explained(change);
    }

    /// The general explainer is behind this change: "Can read and reply by itself" still waits
    /// for its own the first time, the rest is written.
    fn mcp_explained(&self, change: Change) {
        if change.replies_by_itself() && !self.explainer_seen(KV_REPLY_EXPLAINER) {
            self.mcp_access.lock().unwrap().pending = Some(change);
            self.ui.ai_access_reply_explainer();
            return;
        }
        self.mcp_write(change);
    }

    /// Whether the explainer of this store key was answered with yes on this account.
    fn explainer_seen(&self, key: &str) -> bool {
        let seen = self.store.lock().unwrap().get_kv(key);
        matches!(seen, Ok(Some(v)) if v == "1")
    }

    fn explainer_answered(&self, key: &str) {
        if let Err(err) = self.store.lock().unwrap().set_kv(key, "1") {
            tracing::warn!(%err, "saving the AI access explainer answer failed");
        }
    }

    /// Where the MCP server leaves the replies it held back, and the scope whose replies are this
    /// account's. `None` in demo mode and for an account with no scope.
    pub(super) fn held_replies_place(&self) -> Option<(PathBuf, ScopeId)> {
        let files = self.mcp_view_files()?;
        Some((files.paths.data_dir.clone(), self.mcp_scope()?))
    }

    /// What the settings say now about the AI answering in this chat without asking.
    pub(super) fn may_reply_by_itself(&self, scope: &ScopeId, chat: &str) -> Decision {
        let policy = mcp_policy(self.mcp_view_files().as_ref());
        match Resource::from_conversation_id(chat) {
            Ok(resource) => mcp::decide(&policy, scope, &resource, Need::Reply),
            Err(_) => Decision::Blocked,
        }
    }

    /// Writes one change to the state file and shows the result. Demo mode writes nothing.
    fn mcp_write(&self, change: Change) {
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let scope = self.mcp_scope();
        if scope.is_none() && change.needs_scope() {
            self.ui.banner(NO_ACCOUNT.into());
            return;
        }
        let Some(files) = self.mcp_files() else {
            self.ui.banner(NOT_SAVED.into());
            return;
        };
        let mut undo = None;
        let written = files
            .writer
            .update(|p| undo = change.apply(p, scope.as_ref()));
        match written {
            Ok(_) => self.mcp_written(&change, undo),
            Err(err) => {
                tracing::warn!(%err, "saving the AI access settings failed");
                self.ui.banner(NOT_SAVED.into());
            }
        }
        self.push_ai_access();
    }

    /// After a write: a bulk change keeps its undo in place of the one before and says what it
    /// did; an undo is used up.
    fn mcp_written(&self, change: &Change, undo: Option<Undo>) {
        match change {
            Change::ReadChannels { team, .. } => {
                let undo = undo.filter(|u| !u.is_empty());
                if let Some(u) = &undo {
                    self.ui.info(read_channels_notice(u.len(), team));
                }
                self.mcp_access.lock().unwrap().undo = undo;
            }
            Change::Restore(_) => self.mcp_access.lock().unwrap().undo = None,
            _ => {}
        }
    }

    /// The scope of the account this engine runs, when it has one (only work and school accounts
    /// do: their MRI holds the object id).
    fn mcp_scope(&self) -> Option<ScopeId> {
        let cfg = self.cfg.lock().unwrap();
        ScopeId::from_identity(&cfg.account, &cfg.tenant, &self.me)
    }

    /// The reader and writer of the state file, made on first use. `None` without a home.
    fn mcp_files(&self) -> Option<Arc<Files>> {
        let mut st = self.mcp_access.lock().unwrap();
        if let Some(f) = &st.files {
            return Some(f.clone());
        }
        let paths = resolve_paths(&st)?;
        let path = mcp::file_path(&paths.config_dir);
        let files = Arc::new(Files {
            writer: PolicyWriter::new(path.clone()),
            reader: PolicyReader::new(path),
            paths,
        });
        st.files = Some(files.clone());
        Some(files)
    }

    /// The files the view reads. None in demo mode, which shows the defaults and never reads the
    /// user's real files.
    fn mcp_view_files(&self) -> Option<Arc<Files>> {
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            None
        } else {
            self.mcp_files()
        }
    }

    /// The status the MCP server reset after sending a message for the user: the availability it
    /// was (`BeRightBack`, `Away`), from the note the server left a moment ago, once.
    pub(super) fn take_mcp_status_reset(&self) -> Option<String> {
        let files = self.mcp_view_files()?;
        mcp::take_status_reset(&files.paths.data_dir, teams_proto::time::now_ms())
    }

    /// Builds the whole view and hands it to the UI.
    pub(super) fn push_ai_access(&self) {
        let (target, meeting, bulk, can_undo_bulk, apps, setup_busy, setup_result) = {
            let st = self.mcp_access.lock().unwrap();
            let bulk = st.bulk.as_ref().map(|b| {
                let names: Vec<String> = b.channels.iter().map(|(_, n)| n.clone()).collect();
                (b.team.clone(), names)
            });
            (
                st.target.clone(),
                st.meeting.clone(),
                bulk,
                st.undo.is_some(),
                st.apps.clone(),
                st.setup_busy,
                st.setup_result.clone(),
            )
        };
        let (label, scope) = {
            let cfg = self.cfg.lock().unwrap();
            (
                cfg.account.clone(),
                ScopeId::from_identity(&cfg.account, &cfg.tenant, &self.me),
            )
        };
        let files = self.mcp_view_files();
        let policy = mcp_policy(files.as_ref());
        let reads = files
            .as_ref()
            .map(|f| mcp::last_reads(&f.paths.data_dir))
            .unwrap_or_default();
        // A channel is named with its team: "General" alone could be any team's.
        let titles = |key: &str| {
            let row = self
                .store
                .lock()
                .unwrap()
                .conversation(key)
                .ok()
                .flatten()?;
            Some(match row.team_name {
                Some(team)
                    if row.kind == store::ConvKind::Channel
                        && !team.is_empty()
                        && !row.title.is_empty() =>
                {
                    format!("{team} › {}", row.title)
                }
                _ => row.title,
            })
        };
        let mut data = view_data(
            &policy,
            scope.as_ref(),
            target.as_deref(),
            titles,
            &reads,
            teams_proto::time::now_ms(),
        );
        (data.meeting_id, data.meeting_level) =
            meeting_view(&policy, scope.as_ref(), meeting.as_deref());
        data.meeting_attachments = attachments_shown(
            scope.as_ref().and_then(|s| policy.scope(s)),
            &data.meeting_id,
        );
        data.account_label = label.clone();
        if let Some(f) = &files {
            data.connect_text = connect_text(&label, &f.paths);
        }
        if let Some((team, names)) = bulk {
            data.bulk_team = team;
            data.bulk_count = names.len();
            data.bulk_names = names;
        }
        data.can_undo_bulk = can_undo_bulk;
        // Before the first look the state stays "" (unknown): nothing is said about AI apps.
        if let Some(apps) = &apps {
            data.app_state = apps.state().into();
            data.app_names = apps.names();
            data.app_used = apps.used_ago(std::time::SystemTime::now());
            data.can_setup = apps.claude.is_some();
            data.can_setup_desktop = !apps.desktop.is_empty();
        }
        data.setup_prompt = mcp::apps::setup_prompt(&mcp::command_for_this_install(), &label);
        data.setup_busy = setup_busy;
        if let Some(r) = setup_result {
            data.setup_ok = r.ok;
            data.setup_result = r.text;
        }
        self.ui.ai_access(data);
    }

    /// Tests: works in these directories instead of the user's.
    #[cfg(test)]
    pub(crate) fn test_set_mcp_paths(&self, paths: session::Paths) {
        let mut st = self.mcp_access.lock().unwrap();
        st.paths = Some(paths);
        st.files = None;
    }
}

/// The key of a chat (also meetings' chats and the notes): what a meeting's setting is given to.
/// A channel or an id of an unknown kind has none.
fn chat_key(id: &str) -> Option<String> {
    match Resource::from_conversation_id(id) {
        Ok(Resource::Chat(key)) => Some(key),
        _ => None,
    }
}

/// The key of a chat the AI may be allowed to answer by itself: not a channel, and not the user's
/// own notes, where there is nobody to answer.
fn reply_key(id: &str) -> Option<String> {
    chat_key(id).filter(|key| conversation_kind(key, None) != ConversationKind::Notes)
}

/// The key of a conversation the chip talks about: a chat or a channel (a channel thread is its
/// channel). An id of an unknown kind has none.
fn conversation_key(id: &str) -> Option<String> {
    match Resource::from_conversation_id(id) {
        Ok(Resource::Chat(key) | Resource::Channel(key)) => Some(key),
        _ => None,
    }
}

/// The policy the view shows: the state file's, or the defaults without one.
fn mcp_policy(files: Option<&Arc<Files>>) -> Arc<Policy> {
    files.map_or_else(|| Arc::new(Policy::default()), |f| f.reader.snapshot())
}

/// What a conversation is called when the store does not know its title.
fn kind_name(key: &str) -> &'static str {
    match conversation_kind(key, None) {
        ConversationKind::OneOnOne => "Chat",
        ConversationKind::Group => "Group chat",
        ConversationKind::Meeting => "Meeting chat",
        ConversationKind::Notes => "Notes",
        ConversationKind::Channel => "Channel",
        ConversationKind::Other => "Conversation",
    }
}

/// Whether a conversation's attachments switch shows as on: on in the scope, and the
/// conversation has a level (a switch alone opens nothing). No scope, or an empty key, is off.
fn attachments_shown(scope: Option<&Scope>, key: &str) -> bool {
    scope.is_some_and(|s| s.conversations.contains_key(key) && s.attachments_on(key))
}

fn level_name(level: Level) -> &'static str {
    match level {
        Level::Read => READ,
        Level::ReadDraft => READ_DRAFT,
        Level::ReadReply => READ_REPLY,
    }
}

/// "last read by AI: today 14:30" from the access log's UTC time, in the chosen time zone. Empty
/// for a time that cannot be read.
fn last_read_text(iso: &str, now_ms: i64) -> String {
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(iso) else {
        return String::new();
    };
    let (Some(at), Some(now)) = (
        appearance::formats::local(at.timestamp_millis()),
        appearance::formats::local(now_ms),
    ) else {
        return String::new();
    };
    let time = appearance::formats::time_of(&at);
    if at.date() == now.date() {
        format!("last read by AI: today {time}")
    } else {
        format!("last read by AI: {} {time}", at.format("%a %-d %b"))
    }
}

/// The view of the controls, from one snapshot of the policy. Without the connect text and the
/// account label, which the engine adds.
fn view_data(
    policy: &Policy,
    scope: Option<&ScopeId>,
    target: Option<&str>,
    title_of: impl Fn(&str) -> Option<String>,
    last_reads: &BTreeMap<String, String>,
    now_ms: i64,
) -> AiAccessData {
    let scope: Option<&Scope> = scope.and_then(|s| policy.scope(s));
    let mut rows: Vec<AiAccessRow> = scope
        .map(|s| {
            s.conversations
                .iter()
                .map(|(key, level)| AiAccessRow {
                    id: key.clone(),
                    title: title_of(key)
                        .filter(|t| !t.is_empty())
                        .unwrap_or_else(|| kind_name(key).to_string()),
                    level: level_name(*level).into(),
                    last_read: last_reads
                        .get(&mcp::hash_id(key))
                        .map(|iso| last_read_text(iso, now_ms))
                        .unwrap_or_default(),
                    attachments: s.attachments_on(key),
                    channel: conversation_kind(key, None) == ConversationKind::Channel,
                })
                .collect()
        })
        .unwrap_or_default();
    rows.sort_by_cached_key(|r| (r.title.to_lowercase(), r.id.clone()));
    // An unknown kind cannot be set: the chip has nothing to talk about.
    let target_key = target.and_then(conversation_key);
    let target_level = target_key
        .as_ref()
        .and_then(|k| scope?.conversations.get(k))
        .map_or(BLOCKED, |l| level_name(*l));
    let target_attachments = target_key
        .as_deref()
        .is_some_and(|k| attachments_shown(scope, k));
    AiAccessData {
        master_paused: policy.master == Master::Paused,
        account_paused: scope.is_some_and(|s| s.paused),
        calendar_people: scope.is_some_and(|s| s.calendar_people),
        target_id: target_key.unwrap_or_default(),
        target_level: target_level.into(),
        target_attachments,
        rows,
        // The meeting, the connect text, the account label and the bulk change are the engine's.
        ..AiAccessData::default()
    }
}

/// The meeting chat the calendar event view's control talks about and its level: the setting of a
/// meeting is its chat's. A channel or an unknown id has no key, so no chat to talk about.
fn meeting_view(
    policy: &Policy,
    scope: Option<&ScopeId>,
    meeting: Option<&str>,
) -> (String, String) {
    let key = meeting.and_then(chat_key);
    let level = key
        .as_ref()
        .and_then(|k| policy.scope(scope?)?.conversations.get(k))
        .map_or(BLOCKED, |l| level_name(*l));
    (key.unwrap_or_default(), level.into())
}

/// The text of the copy-only connect dialog, for this running binary: its command is the one that
/// survives updates for how it was installed (the AppImage file, `flatpak run`, the binary).
fn connect_text(label: &str, paths: &session::Paths) -> String {
    mcp::setup_text_for(
        &mcp::command_for_this_install(),
        label,
        &paths.data_dir.to_string_lossy(),
    )
}

/// Removing or signing out of an account deletes its AI access settings, so a later account of
/// the same name starts Blocked. A failure is logged and never stops the removal.
pub(crate) fn purge_ai_access(paths: &session::Paths, label: &str) {
    let writer = PolicyWriter::new(mcp::file_path(&paths.config_dir));
    if let Err(err) = writer.purge_scope(label) {
        tracing::warn!(%err, "removing the account's AI access settings failed");
    }
}

/// The accounts whose old MCP allowlist was moved away at start, until the engine says so.
struct Migrated(Mutex<Option<Vec<String>>>);

impl Migrated {
    const fn new() -> Migrated {
        Migrated(Mutex::new(None))
    }

    fn set(&self, labels: Vec<String>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(labels);
    }

    /// The labels, once: a second call finds nothing.
    fn take(&self) -> Option<Vec<String>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

static MIGRATED: Migrated = Migrated::new();

/// `main` moved an old allowlist away: the engine shows the notice when it starts.
pub(crate) fn set_migrated(labels: Vec<String>) {
    MIGRATED.set(labels);
}

fn take_migrated() -> Option<Vec<String>> {
    MIGRATED.take()
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::{ComponentHandle, Model};
    use std::sync::atomic::Ordering;

    const CHAT: &str = "19:abc_def@unq.gbl.spaces";
    const GROUP: &str = "19:ghi@thread.v2";
    const CHANNEL: &str = "19:jkl@thread.tacv2";
    const OID: &str = "11111111-2222-3333-4444-555555555555";

    fn scope() -> ScopeId {
        ScopeId::new("work", "tenant-1", OID)
    }

    // ---- commands ----

    #[test]
    fn commands_parse_the_names_of_the_ai_access_store() {
        use McpAccessCmd as C;
        let p = C::parse;
        assert_eq!(p("open", "19:x"), Some(C::Open("19:x".into())));
        assert_eq!(
            p("open-meeting", "19:meeting_x@thread.v2"),
            Some(C::OpenMeeting("19:meeting_x@thread.v2".into()))
        );
        assert_eq!(
            p("set-level", "19:x\tread"),
            Some(C::SetLevel("19:x".into(), Some(Level::Read)))
        );
        assert_eq!(
            p("set-level", "19:x\tread_draft"),
            Some(C::SetLevel("19:x".into(), Some(Level::ReadDraft)))
        );
        assert_eq!(
            p("set-level", "19:x\tblocked"),
            Some(C::SetLevel("19:x".into(), None))
        );
        assert_eq!(
            p("set-attachments", "19:x\ton"),
            Some(C::SetAttachments("19:x".into(), true))
        );
        assert_eq!(
            p("set-attachments", "19:x\toff"),
            Some(C::SetAttachments("19:x".into(), false))
        );
        assert_eq!(p("master", "paused"), Some(C::Master(true)));
        assert_eq!(p("master", "active"), Some(C::Master(false)));
        assert_eq!(p("account-pause", "on"), Some(C::AccountPause(true)));
        assert_eq!(p("account-pause", "off"), Some(C::AccountPause(false)));
        assert_eq!(p("calendar-people", "on"), Some(C::CalendarPeople(true)));
        assert_eq!(p("calendar-people", "off"), Some(C::CalendarPeople(false)));
        assert_eq!(p("block", "19:x"), Some(C::Block("19:x".into())));
        assert_eq!(p("block-all", ""), Some(C::BlockAll));
        assert_eq!(p("overview", ""), Some(C::Overview));
        assert_eq!(p("connect", ""), Some(C::Connect));
        assert_eq!(p("connect-setup", ""), Some(C::ConnectSetup));
        assert_eq!(p("connect-setup-desktop", ""), Some(C::ConnectSetupDesktop));
        assert_eq!(p("explainer-confirm", ""), Some(C::ExplainerConfirm));
        assert_eq!(p("explainer-cancel", ""), Some(C::ExplainerCancel));
        assert_eq!(
            p("auto-explainer-confirm", ""),
            Some(C::AutoExplainerConfirm)
        );
        assert_eq!(p("auto-explainer-cancel", ""), Some(C::AutoExplainerCancel));
        assert_eq!(
            p("set-level", &format!("{CHAT}\tread_reply")),
            Some(C::SetLevel(CHAT.into(), Some(Level::ReadReply)))
        );
        assert_eq!(p("team-channels", TEAM), Some(C::TeamChannels(TEAM.into())));
        assert_eq!(p("team-channels-confirm", ""), Some(C::TeamChannelsConfirm));
        assert_eq!(p("team-channels-cancel", ""), Some(C::TeamChannelsCancel));
        assert_eq!(p("team-channels-undo", ""), Some(C::TeamChannelsUndo));
    }

    #[test]
    fn unknown_or_malformed_commands_parse_to_nothing() {
        let p = McpAccessCmd::parse;
        assert_eq!(p("nope", ""), None);
        assert_eq!(p("open", ""), None);
        assert_eq!(p("open-meeting", ""), None);
        assert_eq!(p("block", ""), None);
        assert_eq!(p("team-channels", ""), None, "no team");
        assert_eq!(p("set-level", "19:x"), None, "no level");
        assert_eq!(p("set-level", "19:x\tfull"), None, "unknown level");
        assert_eq!(p("set-level", "\tread"), None, "no id");
        assert_eq!(p("set-attachments", "19:x"), None, "no state");
        assert_eq!(p("set-attachments", "19:x\tyes"), None, "unknown state");
        assert_eq!(p("set-attachments", "\ton"), None, "no id");
        assert_eq!(p("master", "on"), None);
        assert_eq!(p("account-pause", "paused"), None);
        assert_eq!(p("calendar-people", ""), None);
    }

    // ---- changes ----

    #[test]
    fn a_level_change_sets_and_removes_the_entry_in_the_scope() {
        let mut policy = Policy::default();
        let s = scope();
        Change::Level(CHAT.into(), Some(Level::ReadDraft)).apply(&mut policy, Some(&s));
        assert_eq!(
            policy.scope(&s).unwrap().conversations.get(CHAT),
            Some(&Level::ReadDraft)
        );
        Change::Level(CHAT.into(), None).apply(&mut policy, Some(&s));
        assert!(policy.scope(&s).unwrap().conversations.is_empty());
    }

    #[test]
    fn the_attachments_switch_needs_a_level_and_blocking_turns_it_off() {
        let mut policy = Policy::default();
        let s = scope();
        // A Blocked chat: on changes nothing.
        Change::Attachments(CHAT.into(), true).apply(&mut policy, Some(&s));
        assert!(policy.scope(&s).unwrap().attachments.is_empty());
        Change::Level(CHAT.into(), Some(Level::Read)).apply(&mut policy, Some(&s));
        Change::Attachments(CHAT.into(), true).apply(&mut policy, Some(&s));
        assert!(policy.scope(&s).unwrap().attachments_on(CHAT));
        // Another level keeps it; off and Blocked take it away.
        Change::Level(CHAT.into(), Some(Level::ReadDraft)).apply(&mut policy, Some(&s));
        assert!(policy.scope(&s).unwrap().attachments_on(CHAT));
        Change::Attachments(CHAT.into(), false).apply(&mut policy, Some(&s));
        assert!(!policy.scope(&s).unwrap().attachments_on(CHAT));
        Change::Attachments(CHAT.into(), true).apply(&mut policy, Some(&s));
        Change::Level(CHAT.into(), None).apply(&mut policy, Some(&s));
        assert!(policy.scope(&s).unwrap().attachments.is_empty());
        // Block all takes every switch.
        Change::Level(GROUP.into(), Some(Level::Read)).apply(&mut policy, Some(&s));
        Change::Attachments(GROUP.into(), true).apply(&mut policy, Some(&s));
        Change::BlockAll.apply(&mut policy, Some(&s));
        assert!(policy.scope(&s).unwrap().attachments.is_empty());
        // No scope: nothing.
        let mut empty = Policy::default();
        Change::Attachments(CHAT.into(), true).apply(&mut empty, None);
        assert!(empty.scopes.is_empty());
        assert!(Change::Attachments(CHAT.into(), false).needs_scope());
    }

    #[test]
    fn switches_and_block_all_change_only_what_they_name() {
        let mut policy = Policy::default();
        let s = scope();
        Change::Level(CHAT.into(), Some(Level::Read)).apply(&mut policy, Some(&s));
        Change::Level(GROUP.into(), Some(Level::Read)).apply(&mut policy, Some(&s));
        Change::CalendarPeople(true).apply(&mut policy, Some(&s));
        Change::AccountPaused(true).apply(&mut policy, Some(&s));
        Change::Master(true).apply(&mut policy, None);
        assert_eq!(policy.master, Master::Paused);
        let sc = policy.scope(&s).unwrap();
        assert!(sc.calendar_people && sc.paused);
        Change::BlockAll.apply(&mut policy, Some(&s));
        let sc = policy.scope(&s).unwrap();
        assert!(sc.conversations.is_empty());
        assert!(
            sc.calendar_people && sc.paused,
            "block all keeps the switches"
        );
        Change::Master(false).apply(&mut policy, None);
        assert_eq!(policy.master, Master::Active);
    }

    #[test]
    fn only_the_master_switch_works_without_a_scope() {
        let mut policy = Policy::default();
        Change::Level(CHAT.into(), Some(Level::Read)).apply(&mut policy, None);
        Change::CalendarPeople(true).apply(&mut policy, None);
        assert!(policy.scopes.is_empty());
        assert!(!Change::Master(true).needs_scope());
        assert!(Change::BlockAll.needs_scope());
        assert!(Change::Level(CHAT.into(), None).needs_scope());
    }

    #[test]
    fn only_a_change_that_gives_the_ai_more_asks_for_the_explainer() {
        assert!(Change::Level(CHAT.into(), Some(Level::Read)).widens());
        assert!(Change::CalendarPeople(true).widens());
        assert!(Change::Attachments(CHAT.into(), true).widens());
        assert!(!Change::Attachments(CHAT.into(), false).widens());
        assert!(!Change::Level(CHAT.into(), None).widens());
        assert!(!Change::CalendarPeople(false).widens());
        assert!(!Change::Master(false).widens());
        assert!(!Change::AccountPaused(false).widens());
        assert!(!Change::BlockAll.widens());
        let read_all = |keys: Vec<String>| Change::ReadChannels {
            team: "Zebra".into(),
            keys,
        };
        assert!(read_all(vec![CHANNEL.into()]).widens());
        assert!(!read_all(vec![]).widens(), "nothing to set");
        assert!(!Change::Restore(vec![(CHANNEL.into(), None)]).widens());
        assert!(Change::Restore(vec![(CHANNEL.into(), Some(Level::Read))]).widens());
    }

    #[test]
    fn only_chats_have_a_key_to_set() {
        assert_eq!(chat_key(CHAT).as_deref(), Some(CHAT));
        assert_eq!(chat_key(GROUP).as_deref(), Some(GROUP));
        assert_eq!(chat_key("48:notes").as_deref(), Some("48:notes"));
        assert_eq!(chat_key(CHANNEL), None, "a channel");
        assert_eq!(chat_key("48:calllogs"), None, "an unknown kind");
        assert_eq!(chat_key(""), None);
    }

    #[test]
    fn chats_and_channels_have_a_key_the_chip_talks_about() {
        assert_eq!(conversation_key(CHAT).as_deref(), Some(CHAT));
        assert_eq!(conversation_key("48:notes").as_deref(), Some("48:notes"));
        assert_eq!(conversation_key(CHANNEL).as_deref(), Some(CHANNEL));
        let thread = format!("{CHANNEL};messageid=1");
        assert_eq!(
            conversation_key(&thread).as_deref(),
            Some(CHANNEL),
            "a channel thread is its channel"
        );
        assert_eq!(conversation_key("48:calllogs"), None, "an unknown kind");
        assert_eq!(conversation_key(""), None);
    }

    // ---- the Team menu's bulk change ----

    const TEAM: &str = "19:zebra@thread.tacv2";
    const ROADMAP: &str = "19:roadmap@thread.tacv2";
    const GONE: &str = "19:gone@thread.tacv2";

    fn channel(id: &str, name: &str) -> teams_proto::teams::ChannelEntry {
        use teams_proto::teams::{ChannelEntry, ChannelKind, Role};
        ChannelEntry {
            id: id.into(),
            name: name.into(),
            kind: ChannelKind::Standard,
            is_general: name == "General",
            is_shown: true,
            is_pinned: false,
            is_muted: false,
            is_archived: false,
            is_deleted: false,
            is_member: true,
            is_moderator: false,
            role: Role::Member,
            created_ms: 0,
        }
    }

    fn team(id: &str, name: &str, channels: Vec<teams_proto::teams::ChannelEntry>) -> TeamEntry {
        use teams_proto::teams::{Access, Role};
        TeamEntry {
            id: id.into(),
            group_id: format!("g-{id}"),
            name: name.into(),
            description: String::new(),
            access: Access::Private,
            is_org_wide: false,
            is_shown: true,
            is_collapsed: false,
            is_archived: false,
            is_deleted: false,
            role: Role::Member,
            member_count: 3,
            owner_count: 1,
            email: String::new(),
            channels,
        }
    }

    /// Zebra: General, Roadmap, a deleted channel and an id that is not a channel's.
    fn zebra() -> TeamEntry {
        let mut gone = channel(GONE, "Gone");
        gone.is_deleted = true;
        team(
            TEAM,
            "Zebra",
            vec![
                channel(ROADMAP, "Roadmap"),
                gone,
                channel(TEAM, "General"),
                channel("48:calllogs", "Not a channel"),
            ],
        )
    }

    fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter()
            .map(|(k, n)| (k.to_string(), n.to_string()))
            .collect()
    }

    #[test]
    fn a_teams_channels_are_the_live_ones_general_first() {
        assert_eq!(
            team_channels(&zebra()),
            pairs(&[(TEAM, "General"), (ROADMAP, "Roadmap")])
        );
        assert!(team_channels(&team(TEAM, "Empty", vec![])).is_empty());
    }

    #[test]
    fn the_bulk_change_asks_only_about_the_channels_still_blocked() {
        let all = team_channels(&zebra());
        let mut s = Scope::new(OID);
        assert_eq!(still_blocked(Some(&s), all.clone()), all);
        assert_eq!(still_blocked(None, all.clone()), all, "no scope: all");
        s.conversations.insert(ROADMAP.into(), Level::Read);
        assert_eq!(still_blocked(Some(&s), all), pairs(&[(TEAM, "General")]));
    }

    #[test]
    fn allow_read_sets_only_blocked_channels_and_its_undo_puts_them_back() {
        let mut s = Scope::new(OID);
        s.conversations.insert(ROADMAP.into(), Level::ReadDraft);
        s.conversations.insert(CHAT.into(), Level::Read);
        let before = s.clone();
        let keys = [TEAM.to_string(), ROADMAP.to_string(), TEAM.to_string()];
        let undo = allow_read(&mut s, &keys);
        // Only General changed, once; Roadmap keeps its level and is not in the undo.
        assert_eq!(undo, vec![(TEAM.to_string(), None)]);
        assert_eq!(s.conversations.get(TEAM), Some(&Level::Read));
        assert_eq!(s.conversations.get(ROADMAP), Some(&Level::ReadDraft));
        restore(&mut s, &undo);
        assert_eq!(s, before, "the exact state from before");
        // Nothing left to set: an empty undo.
        let mut all_read = before;
        all_read.conversations.insert(TEAM.into(), Level::Read);
        assert!(allow_read(&mut all_read, &[TEAM.to_string()]).is_empty());
    }

    #[test]
    fn the_bulk_change_returns_its_undo_and_needs_a_scope() {
        let mut policy = Policy::default();
        let s = scope();
        let change = Change::ReadChannels {
            team: "Zebra".into(),
            keys: vec![TEAM.into(), ROADMAP.into()],
        };
        assert_eq!(change.apply(&mut policy, None), None);
        assert!(policy.scopes.is_empty());
        let undo = change.apply(&mut policy, Some(&s)).unwrap();
        assert_eq!(undo.len(), 2);
        assert_eq!(
            policy.scope(&s).unwrap().conversations.get(ROADMAP),
            Some(&Level::Read)
        );
        assert_eq!(Change::Restore(undo).apply(&mut policy, Some(&s)), None);
        assert!(policy.scope(&s).unwrap().conversations.is_empty());
    }

    #[test]
    fn the_notice_counts_the_channels() {
        assert_eq!(
            read_channels_notice(1, "Zebra"),
            "The AI can now read 1 channel of Zebra. To undo it, open AI access: review."
        );
        assert!(read_channels_notice(3, "Zebra").starts_with("The AI can now read 3 channels of"));
    }

    // ---- the view ----

    fn titles(key: &str) -> Option<String> {
        match key {
            CHAT => Some("Zoe".into()),
            GROUP => Some("alpha team".into()),
            _ => None,
        }
    }

    fn policy_with(f: impl FnOnce(&mut Scope)) -> Policy {
        let mut policy = Policy::default();
        f(policy.scope_entry(&scope()));
        policy
    }

    #[test]
    fn the_view_lists_the_enabled_conversations_by_title() {
        let policy = policy_with(|s| {
            s.conversations.insert(CHAT.into(), Level::Read);
            s.conversations.insert(GROUP.into(), Level::ReadDraft);
            s.conversations.insert("48:notes".into(), Level::Read);
            s.calendar_people = true;
        });
        let d = view_data(&policy, Some(&scope()), None, titles, &BTreeMap::new(), 0);
        let rows: Vec<_> = d
            .rows
            .iter()
            .map(|r| (r.title.as_str(), r.level.as_str()))
            .collect();
        // Case-insensitive by title; a chat the store does not know is named by its kind.
        assert_eq!(
            rows,
            [("alpha team", READ_DRAFT), ("Notes", READ), ("Zoe", READ)]
        );
        assert!(d.calendar_people && !d.account_paused && !d.master_paused);
        assert_eq!(d.target_id, "");
        assert_eq!(d.target_level, BLOCKED);
    }

    #[test]
    fn the_view_follows_the_switches_and_the_target() {
        let mut policy = policy_with(|s| {
            s.paused = true;
            s.conversations.insert(CHAT.into(), Level::ReadDraft);
        });
        policy.master = Master::Paused;
        let d = view_data(
            &policy,
            Some(&scope()),
            Some(CHAT),
            titles,
            &BTreeMap::new(),
            0,
        );
        assert!(d.master_paused && d.account_paused);
        assert_eq!(
            (d.target_id.as_str(), d.target_level.as_str()),
            (CHAT, READ_DRAFT)
        );
        // A chat with no entry is Blocked; an id with a thread suffix is its chat.
        let thread = format!("{GROUP};messageid=1");
        let d = view_data(
            &policy,
            Some(&scope()),
            Some(thread.as_str()),
            titles,
            &BTreeMap::new(),
            0,
        );
        assert_eq!(
            (d.target_id.as_str(), d.target_level.as_str()),
            (GROUP, BLOCKED)
        );
    }

    #[test]
    fn the_view_shows_the_attachments_switch_only_with_a_level() {
        let policy = policy_with(|s| {
            s.conversations.insert(CHAT.into(), Level::Read);
            s.conversations.insert(GROUP.into(), Level::ReadDraft);
            s.conversations.insert(CHANNEL.into(), Level::Read);
            s.attachments.insert(CHAT.into());
            // A switch with no level (a hand-edited file) shows as off.
            s.attachments.insert("19:nolevel@thread.v2".into());
        });
        let view = |target: &str| {
            view_data(
                &policy,
                Some(&scope()),
                Some(target),
                titles,
                &BTreeMap::new(),
                0,
            )
        };
        assert!(view(CHAT).target_attachments);
        assert!(!view(GROUP).target_attachments);
        assert!(!view("19:nolevel@thread.v2").target_attachments);
        let d = view(CHAT);
        let row = |id: &str| d.rows.iter().find(|r| r.id == id).unwrap().clone();
        assert!(row(CHAT).attachments && !row(CHAT).channel);
        assert!(!row(GROUP).attachments && !row(GROUP).channel);
        assert!(!row(CHANNEL).attachments && row(CHANNEL).channel);
        assert_eq!(d.rows.len(), 3, "a switch alone is no row");
        // Another user's scope shows it off.
        let other = ScopeId::new("work", "tenant-1", "someone-else");
        let d = view_data(
            &policy,
            Some(&other),
            Some(CHAT),
            titles,
            &BTreeMap::new(),
            0,
        );
        assert!(!d.target_attachments);
        // The shown state of any key, as the meeting control uses it.
        let sc = policy.scope(&scope());
        assert!(attachments_shown(sc, CHAT));
        assert!(!attachments_shown(sc, GROUP));
        assert!(!attachments_shown(sc, ""));
        assert!(!attachments_shown(None, CHAT));
    }

    #[test]
    fn the_meeting_view_is_the_level_of_the_meeting_chat() {
        const MEETING: &str = "19:meeting_abc@thread.v2";
        let policy = policy_with(|s| {
            s.conversations.insert(MEETING.into(), Level::ReadDraft);
            s.conversations.insert(CHAT.into(), Level::Read);
        });
        let view = |who: Option<&ScopeId>, id: Option<&str>| meeting_view(&policy, who, id);
        let s = scope();
        assert_eq!(
            view(Some(&s), Some(MEETING)),
            (MEETING.to_string(), READ_DRAFT.to_string())
        );
        // A thread suffix names the chat; a chat with no entry is Blocked.
        let thread = format!("{MEETING};messageid=1");
        assert_eq!(
            view(Some(&s), Some(thread.as_str())),
            (MEETING.to_string(), READ_DRAFT.to_string())
        );
        assert_eq!(
            view(Some(&s), Some(GROUP)),
            (GROUP.to_string(), BLOCKED.to_string())
        );
        // Nothing to talk about: no meeting, a channel, an unknown id, another user's scope.
        let blocked = (String::new(), BLOCKED.to_string());
        assert_eq!(view(Some(&s), None), blocked);
        assert_eq!(view(Some(&s), Some(CHANNEL)), blocked);
        assert_eq!(view(Some(&s), Some("48:calllogs")), blocked);
        let other = ScopeId::new("work", "tenant-1", "someone-else");
        assert_eq!(
            view(Some(&other), Some(MEETING)),
            (MEETING.to_string(), BLOCKED.to_string())
        );
        assert_eq!(
            view(None, Some(MEETING)),
            (MEETING.to_string(), BLOCKED.to_string())
        );
    }

    #[test]
    fn a_channel_is_a_target_and_its_thread_is_the_channel() {
        let policy = policy_with(|s| {
            s.conversations.insert(CHANNEL.into(), Level::Read);
        });
        let thread = format!("{CHANNEL};messageid=1");
        for id in [CHANNEL, thread.as_str()] {
            let d = view_data(
                &policy,
                Some(&scope()),
                Some(id),
                titles,
                &BTreeMap::new(),
                0,
            );
            assert_eq!(
                (d.target_id.as_str(), d.target_level.as_str()),
                (CHANNEL, READ)
            );
        }
    }

    #[test]
    fn an_unknown_id_is_no_target() {
        let policy = policy_with(|s| {
            s.conversations.insert(CHAT.into(), Level::Read);
        });
        for id in ["48:calllogs", ""] {
            let d = view_data(
                &policy,
                Some(&scope()),
                Some(id),
                titles,
                &BTreeMap::new(),
                0,
            );
            assert_eq!(
                (d.target_id.as_str(), d.target_level.as_str()),
                ("", BLOCKED)
            );
        }
    }

    #[test]
    fn another_users_scope_or_none_shows_nothing_enabled() {
        let policy = policy_with(|s| {
            s.conversations.insert(CHAT.into(), Level::Read);
        });
        let other = ScopeId::new("work", "tenant-1", "someone-else");
        for who in [Some(&other), None] {
            let d = view_data(&policy, who, Some(CHAT), titles, &BTreeMap::new(), 0);
            assert!(d.rows.is_empty());
            assert_eq!(d.target_level, BLOCKED);
        }
    }

    #[test]
    fn a_row_says_when_the_ai_last_read_it() {
        let policy = policy_with(|s| {
            s.conversations.insert(CHAT.into(), Level::Read);
            s.conversations.insert(GROUP.into(), Level::Read);
        });
        let reads = BTreeMap::from([(mcp::hash_id(CHAT), "2026-11-18T09:30:00.000Z".to_string())]);
        let d = view_data(&policy, Some(&scope()), None, titles, &reads, 0);
        let read = d.rows.iter().find(|r| r.id == CHAT).unwrap();
        let never = d.rows.iter().find(|r| r.id == GROUP).unwrap();
        assert!(read.last_read.starts_with("last read by AI: "), "{read:?}");
        assert_eq!(never.last_read, "");
    }

    #[test]
    fn the_last_read_time_says_today_or_the_day() {
        let iso = "2026-11-18T09:30:00.000Z";
        let ms = chrono::DateTime::parse_from_rfc3339(iso)
            .unwrap()
            .timestamp_millis();
        assert!(last_read_text(iso, ms).starts_with("last read by AI: today "));
        let later = last_read_text(iso, ms + 3 * 86_400_000);
        assert!(later.starts_with("last read by AI: ") && !later.contains("today"));
        assert_eq!(last_read_text("not a time", ms), "");
        assert_eq!(last_read_text("", ms), "");
    }

    // ---- the account's lifecycle ----

    #[test]
    fn purging_an_account_removes_its_scopes_and_keeps_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let paths = session::Paths {
            config_dir: dir.path().join("config"),
            data_dir: dir.path().join("data"),
            cache_dir: dir.path().join("cache"),
        };
        let file = mcp::file_path(&paths.config_dir);
        let writer = PolicyWriter::new(file.clone());
        let (work, home) = (scope(), ScopeId::new("home", "tenant-2", OID));
        writer
            .update(|p| {
                for s in [&work, &home] {
                    let _ = p.scope_entry(s).set_conversation(CHAT, Some(Level::Read));
                }
            })
            .unwrap();
        purge_ai_access(&paths, "work");
        let policy = PolicyReader::new(file).snapshot();
        assert!(policy.scope(&work).is_none(), "work is gone");
        assert!(policy.scope(&home).is_some(), "home stays");
    }

    #[test]
    fn purging_with_no_file_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let paths = session::Paths {
            config_dir: dir.path().join("config"),
            data_dir: dir.path().join("data"),
            cache_dir: dir.path().join("cache"),
        };
        purge_ai_access(&paths, "work");
        assert!(!mcp::file_path(&paths.config_dir).exists());
    }

    // ---- the migration notice ----

    #[test]
    fn the_migration_labels_are_taken_once() {
        let m = Migrated::new();
        assert_eq!(m.take(), None, "nothing was migrated");
        m.set(vec!["work".into()]);
        assert_eq!(m.take(), Some(vec!["work".to_string()]));
        assert_eq!(m.take(), None, "the notice is shown once");
    }

    // ---- the engine ----

    /// An engine on a work account (`me` is an `8:orgid:` MRI, so it has a scope), its window and
    /// the directories it writes in.
    fn engine(me: &str) -> (Arc<Engine>, crate::AppWindow, tempfile::TempDir) {
        // The testing platform is set once per thread; a test may build two engines.
        thread_local! { static INIT: std::sync::Once = const { std::sync::Once::new() }; }
        INIT.with(|once| once.call_once(i_slint_backend_testing::init_no_event_loop));
        let window = crate::AppWindow::new().unwrap();
        let ui = crate::ui_api::UiHandle::new(slint::ComponentHandle::as_weak(&window));
        let e = Engine::new(
            teams_proto::Client::offline("test").unwrap(),
            store::Store::open_in_memory().unwrap(),
            session::Config::default(),
            ui,
            me.into(),
            "Me".into(),
        );
        let dir = tempfile::tempdir().unwrap();
        e.test_set_mcp_paths(session::Paths {
            config_dir: dir.path().join("config"),
            data_dir: dir.path().join("data"),
            cache_dir: dir.path().join("cache"),
        });
        (e, window, dir)
    }

    fn work_engine() -> (Arc<Engine>, crate::AppWindow, tempfile::TempDir) {
        engine(&format!("8:orgid:{OID}"))
    }

    /// The state file as the MCP server would read it, and the scope of this engine.
    fn on_disk(e: &Engine) -> (Arc<Policy>, ScopeId) {
        let files = e.mcp_files().unwrap();
        let cfg = e.config();
        let id = ScopeId::from_identity(&cfg.account, &cfg.tenant, &e.me).unwrap();
        (
            PolicyReader::new(mcp::file_path(&files.paths.config_dir)).snapshot(),
            id,
        )
    }

    fn level_of(e: &Engine, id: &str) -> Option<Level> {
        let (policy, scope) = on_disk(e);
        policy.scope(&scope)?.conversations.get(id).copied()
    }

    fn see_explainer(e: &Engine) {
        e.store.lock().unwrap().set_kv(KV_EXPLAINER, "1").unwrap();
    }

    fn set(e: &Engine, id: &str, level: Option<Level>) {
        e.mcp_access_cmd(McpAccessCmd::SetLevel(id.into(), level));
    }

    fn ai_store(w: &crate::AppWindow) -> crate::AiAccessStore<'_> {
        w.global::<crate::AiAccessStore>()
    }

    #[test]
    fn a_level_is_written_to_the_state_file_and_shown() {
        let (e, w, _dir) = work_engine();
        see_explainer(&e);
        set(&e, CHAT, Some(Level::Read));
        assert_eq!(level_of(&e, CHAT), Some(Level::Read));
        assert_eq!(ai_store(&w).get_rows().row_count(), 1);
        set(&e, CHAT, Some(Level::ReadDraft));
        assert_eq!(level_of(&e, CHAT), Some(Level::ReadDraft));
        set(&e, CHAT, None);
        assert_eq!(level_of(&e, CHAT), None, "blocked removes the entry");
        assert_eq!(ai_store(&w).get_rows().row_count(), 0);
    }

    fn attachments_of(e: &Engine, id: &str) -> bool {
        let (policy, scope) = on_disk(e);
        policy.scope(&scope).is_some_and(|s| s.attachments_on(id))
    }

    fn attach(e: &Engine, id: &str, on: bool) {
        e.mcp_access_cmd(McpAccessCmd::SetAttachments(id.into(), on));
    }

    #[test]
    fn the_attachments_switch_is_written_to_the_state_file_and_shown() {
        let (e, w, _dir) = work_engine();
        see_explainer(&e);
        e.mcp_header_changed(Some(CHAT));
        set(&e, CHAT, Some(Level::Read));
        assert!(!ai_store(&w).get_target_attachments(), "off by default");
        attach(&e, CHAT, true);
        assert!(attachments_of(&e, CHAT));
        assert!(ai_store(&w).get_target_attachments());
        assert!(ai_store(&w).get_rows().row_data(0).unwrap().attachments);
        // The server decides it from the file.
        let (policy, id) = on_disk(&e);
        let chat = Resource::Chat(CHAT.into());
        assert_eq!(
            mcp::decide(&policy, &id, &chat, mcp::Need::Attachments),
            mcp::Decision::Allowed
        );
        attach(&e, CHAT, false);
        assert!(!attachments_of(&e, CHAT));
        assert!(!ai_store(&w).get_target_attachments());
        // Blocking the chat turns it off, and allowing it again keeps it off.
        attach(&e, CHAT, true);
        set(&e, CHAT, None);
        assert!(!attachments_of(&e, CHAT));
        set(&e, CHAT, Some(Level::Read));
        assert!(!attachments_of(&e, CHAT));
        assert!(!ai_store(&w).get_target_attachments());
    }

    #[test]
    fn the_attachments_switch_of_a_blocked_chat_or_channel_stays_off() {
        let (e, _w, _dir) = work_engine();
        see_explainer(&e);
        attach(&e, CHAT, true);
        assert!(!attachments_of(&e, CHAT), "a Blocked chat");
        attach(&e, CHANNEL, true);
        assert!(!attachments_of(&e, CHANNEL), "a Blocked channel");
    }

    #[test]
    fn a_channel_has_the_attachments_switch_off_by_default_and_a_thread_is_its_channel() {
        let (e, w, _dir) = work_engine();
        see_explainer(&e);
        let thread = format!("{CHANNEL};messageid=1700000000000");
        e.mcp_header_changed(Some(&thread));
        set(&e, CHANNEL, Some(Level::Read));
        assert!(!attachments_of(&e, CHANNEL), "off by default");
        assert!(!ai_store(&w).get_target_attachments());
        attach(&e, &thread, true);
        assert!(
            attachments_of(&e, CHANNEL),
            "a thread sets its channel's switch"
        );
        assert!(ai_store(&w).get_target_attachments());
        assert!(ai_store(&w).get_rows().row_data(0).unwrap().attachments);
        // The server decides it from the file.
        let (policy, id) = on_disk(&e);
        let channel = Resource::Channel(CHANNEL.into());
        assert_eq!(
            mcp::decide(&policy, &id, &channel, mcp::Need::Attachments),
            mcp::Decision::Allowed
        );
        // Blocking the channel turns the switch off.
        set(&e, CHANNEL, None);
        assert!(!attachments_of(&e, CHANNEL));
    }

    #[test]
    fn turning_the_attachments_switch_on_asks_first_and_off_never_does() {
        let (e, w, _dir) = work_engine();
        see_explainer(&e);
        set(&e, CHAT, Some(Level::Read));
        e.store.lock().unwrap().set_kv(KV_EXPLAINER, "0").unwrap();
        attach(&e, CHAT, true);
        assert!(ai_store(&w).get_explainer_open());
        assert!(!attachments_of(&e, CHAT), "nothing is written yet");
        e.mcp_access_cmd(McpAccessCmd::ExplainerConfirm);
        assert!(attachments_of(&e, CHAT));
        ai_store(&w).set_explainer_open(false);
        e.store.lock().unwrap().set_kv(KV_EXPLAINER, "0").unwrap();
        attach(&e, CHAT, false);
        assert!(!attachments_of(&e, CHAT));
        assert!(!ai_store(&w).get_explainer_open());
    }

    #[test]
    fn block_all_turns_every_attachments_switch_off() {
        let (e, _w, _dir) = work_engine();
        see_explainer(&e);
        set(&e, CHAT, Some(Level::Read));
        set(&e, GROUP, Some(Level::ReadDraft));
        attach(&e, CHAT, true);
        attach(&e, GROUP, true);
        e.mcp_access_cmd(McpAccessCmd::BlockAll);
        assert!(!attachments_of(&e, CHAT) && !attachments_of(&e, GROUP));
    }

    #[test]
    fn the_meeting_control_shows_its_chats_attachments_switch() {
        let (e, w, _dir) = work_engine();
        see_explainer(&e);
        set(&e, GROUP, Some(Level::Read));
        e.mcp_access_cmd(McpAccessCmd::OpenMeeting(GROUP.into()));
        assert!(!ai_store(&w).get_meeting_attachments());
        attach(&e, GROUP, true);
        assert!(ai_store(&w).get_meeting_attachments());
        set(&e, GROUP, None);
        assert!(!ai_store(&w).get_meeting_attachments());
    }

    #[test]
    fn the_first_level_waits_for_the_explainer_and_confirm_applies_it() {
        let (e, w, _dir) = work_engine();
        set(&e, CHAT, Some(Level::Read));
        assert_eq!(level_of(&e, CHAT), None, "nothing is written yet");
        assert!(ai_store(&w).get_explainer_open());
        e.mcp_access_cmd(McpAccessCmd::ExplainerConfirm);
        assert_eq!(level_of(&e, CHAT), Some(Level::Read));
        assert!(e.explainer_seen(KV_EXPLAINER));
        // Answered: the next change is written at once.
        ai_store(&w).set_explainer_open(false);
        set(&e, GROUP, Some(Level::ReadDraft));
        assert_eq!(level_of(&e, GROUP), Some(Level::ReadDraft));
        assert!(!ai_store(&w).get_explainer_open());
    }

    #[test]
    fn cancelling_the_explainer_drops_the_change_and_asks_again_next_time() {
        let (e, w, _dir) = work_engine();
        set(&e, CHAT, Some(Level::Read));
        e.mcp_access_cmd(McpAccessCmd::ExplainerCancel);
        assert!(!e.explainer_seen(KV_EXPLAINER));
        assert_eq!(level_of(&e, CHAT), None);
        ai_store(&w).set_explainer_open(false);
        set(&e, CHAT, Some(Level::Read));
        assert!(ai_store(&w).get_explainer_open(), "asked again");
    }

    #[test]
    fn replying_by_itself_has_an_explanation_of_its_own() {
        let (e, w, _d) = work_engine();
        see_explainer(&e);
        set(&e, CHAT, Some(Level::ReadReply));
        assert_eq!(level_of(&e, CHAT), None, "nothing before the answer");
        assert!(ai_store(&w).get_reply_explainer_open());
        assert!(!ai_store(&w).get_explainer_open());
        // Cancel changes nothing, and the next pick asks again.
        ai_store(&w).set_reply_explainer_open(false);
        e.mcp_access_cmd(McpAccessCmd::AutoExplainerCancel);
        assert_eq!(level_of(&e, CHAT), None);
        e.mcp_access_cmd(McpAccessCmd::AutoExplainerConfirm);
        assert_eq!(level_of(&e, CHAT), None, "the change was dropped");
    }

    #[test]
    fn turning_on_replies_writes_the_level_and_asks_only_once() {
        let (e, w, _d) = work_engine();
        see_explainer(&e);
        set(&e, CHAT, Some(Level::ReadReply));
        ai_store(&w).set_reply_explainer_open(false);
        e.mcp_access_cmd(McpAccessCmd::AutoExplainerConfirm);
        assert_eq!(level_of(&e, CHAT), Some(Level::ReadReply));
        set(&e, GROUP, Some(Level::ReadReply));
        assert_eq!(level_of(&e, GROUP), Some(Level::ReadReply));
        assert!(!ai_store(&w).get_reply_explainer_open(), "answered once");
        // The controls name it.
        e.mcp_access_cmd(McpAccessCmd::Open(CHAT.into()));
        assert_eq!(ai_store(&w).get_target_level(), READ_REPLY);
    }

    #[test]
    fn the_general_explainer_comes_before_the_one_about_replies() {
        let (e, w, _d) = work_engine();
        set(&e, CHAT, Some(Level::ReadReply));
        assert!(ai_store(&w).get_explainer_open());
        assert!(!ai_store(&w).get_reply_explainer_open());
        ai_store(&w).set_explainer_open(false);
        e.mcp_access_cmd(McpAccessCmd::ExplainerConfirm);
        assert!(ai_store(&w).get_reply_explainer_open());
        assert_eq!(level_of(&e, CHAT), None, "the second one is still open");
        e.mcp_access_cmd(McpAccessCmd::AutoExplainerConfirm);
        assert_eq!(level_of(&e, CHAT), Some(Level::ReadReply));
    }

    #[test]
    fn cancelling_the_general_explainer_drops_a_reply_level_too() {
        let (e, w, _d) = work_engine();
        set(&e, CHAT, Some(Level::ReadReply));
        e.mcp_access_cmd(McpAccessCmd::ExplainerCancel);
        assert!(!ai_store(&w).get_reply_explainer_open());
        assert_eq!(level_of(&e, CHAT), None);
    }

    #[test]
    fn the_other_levels_never_ask_about_replies() {
        let (e, w, _d) = work_engine();
        see_explainer(&e);
        for level in [Some(Level::Read), Some(Level::ReadDraft), None] {
            set(&e, CHAT, level);
            assert_eq!(level_of(&e, CHAT), level);
        }
        assert!(!ai_store(&w).get_reply_explainer_open());
    }

    #[test]
    fn a_channel_and_the_notes_never_take_the_reply_level() {
        let (e, w, _d) = work_engine();
        see_explainer(&e);
        let thread = format!("{CHANNEL};messageid=1");
        for id in [CHANNEL, thread.as_str(), "48:notes"] {
            set(&e, id, Some(Level::ReadReply));
            assert_eq!(level_of(&e, id), None, "{id}");
        }
        assert!(!ai_store(&w).get_reply_explainer_open(), "not even asked");
        // A meeting's chat is a chat.
        assert!(reply_key("19:meeting_abc@thread.v2").is_some());
    }

    #[test]
    fn a_confirm_with_nothing_pending_writes_nothing() {
        let (e, _w, _dir) = work_engine();
        e.mcp_access_cmd(McpAccessCmd::ExplainerConfirm);
        assert!(e.explainer_seen(KV_EXPLAINER));
        assert!(!mcp::file_path(&e.mcp_files().unwrap().paths.config_dir).exists());
    }

    #[test]
    fn taking_access_away_needs_no_explainer() {
        let (e, w, _dir) = work_engine();
        see_explainer(&e);
        set(&e, CHAT, Some(Level::Read));
        e.store.lock().unwrap().set_kv(KV_EXPLAINER, "0").unwrap();
        e.mcp_access_cmd(McpAccessCmd::Block(CHAT.into()));
        assert_eq!(level_of(&e, CHAT), None);
        assert!(!ai_store(&w).get_explainer_open());
    }

    #[test]
    fn a_channel_takes_every_level_like_a_chat() {
        let (e, _w, _dir) = work_engine();
        see_explainer(&e);
        set(&e, CHANNEL, Some(Level::ReadDraft));
        assert_eq!(level_of(&e, CHANNEL), Some(Level::ReadDraft));
        set(&e, CHANNEL, Some(Level::Read));
        assert_eq!(level_of(&e, CHANNEL), Some(Level::Read));
        // A thread's id is its channel's.
        set(
            &e,
            &format!("{CHANNEL};messageid=1"),
            Some(Level::ReadDraft),
        );
        assert_eq!(level_of(&e, CHANNEL), Some(Level::ReadDraft));
        set(&e, &format!("{CHANNEL};messageid=1"), None);
        assert_eq!(level_of(&e, CHANNEL), None);
    }

    #[test]
    fn the_first_channel_level_waits_for_the_explainer_too() {
        let (e, w, _dir) = work_engine();
        set(&e, CHANNEL, Some(Level::Read));
        assert!(ai_store(&w).get_explainer_open());
        assert_eq!(level_of(&e, CHANNEL), None);
        e.mcp_access_cmd(McpAccessCmd::ExplainerConfirm);
        assert_eq!(level_of(&e, CHANNEL), Some(Level::Read));
    }

    /// A work engine that knows the team Zebra (and Alpha, a second team).
    fn team_engine() -> (Arc<Engine>, crate::AppWindow, tempfile::TempDir) {
        let (e, w, dir) = work_engine();
        e.manage_set_entries(vec![
            zebra(),
            team(ALPHA, "Alpha", vec![channel(ALPHA, "General")]),
        ]);
        (e, w, dir)
    }

    const ALPHA: &str = "19:alpha@thread.tacv2";

    fn bulk(e: &Engine, team: &str) {
        e.mcp_access_cmd(McpAccessCmd::TeamChannels(team.into()));
    }

    fn bulk_names(w: &crate::AppWindow) -> Vec<String> {
        ai_store(w)
            .get_bulk_names()
            .iter()
            .map(|n| n.to_string())
            .collect()
    }

    #[test]
    fn the_team_bulk_asks_about_the_blocked_channels_and_confirm_lets_the_ai_read_them() {
        let (e, w, _dir) = team_engine();
        see_explainer(&e);
        set(&e, ROADMAP, Some(Level::Read));
        bulk(&e, TEAM);
        let s = ai_store(&w);
        assert!(s.get_bulk_open());
        assert_eq!(s.get_bulk_team().as_str(), "Zebra");
        assert_eq!(s.get_bulk_count(), 1, "Roadmap can be read already");
        assert_eq!(bulk_names(&w), ["General"]);
        assert_eq!(
            level_of(&e, TEAM),
            None,
            "nothing is written before the answer"
        );

        e.mcp_access_cmd(McpAccessCmd::TeamChannelsConfirm);
        assert_eq!(level_of(&e, TEAM), Some(Level::Read));
        assert_eq!(level_of(&e, ROADMAP), Some(Level::Read));
        assert_eq!(level_of(&e, GONE), None, "a deleted channel stays Blocked");
        assert!(s.get_can_undo_bulk());
        assert_eq!(s.get_bulk_count(), 0, "the snapshot is used up");
        assert_eq!(w.get_banner().as_str(), read_channels_notice(1, "Zebra"));

        // The undo puts back only what the bulk change set.
        e.mcp_access_cmd(McpAccessCmd::TeamChannelsUndo);
        assert_eq!(level_of(&e, TEAM), None);
        assert_eq!(level_of(&e, ROADMAP), Some(Level::Read));
        assert!(!s.get_can_undo_bulk(), "one undo");
        // A second undo has nothing to do.
        e.mcp_access_cmd(McpAccessCmd::TeamChannelsUndo);
        assert_eq!(level_of(&e, ROADMAP), Some(Level::Read));
    }

    #[test]
    fn the_team_bulk_waits_for_the_first_time_explainer() {
        let (e, w, _dir) = team_engine();
        bulk(&e, TEAM);
        e.mcp_access_cmd(McpAccessCmd::TeamChannelsConfirm);
        assert!(ai_store(&w).get_explainer_open());
        assert_eq!(level_of(&e, TEAM), None);
        e.mcp_access_cmd(McpAccessCmd::ExplainerConfirm);
        assert_eq!(level_of(&e, TEAM), Some(Level::Read));
        assert_eq!(level_of(&e, ROADMAP), Some(Level::Read));
        assert!(ai_store(&w).get_can_undo_bulk());
    }

    #[test]
    fn cancelling_the_team_bulk_writes_nothing() {
        let (e, w, _dir) = team_engine();
        see_explainer(&e);
        bulk(&e, TEAM);
        e.mcp_access_cmd(McpAccessCmd::TeamChannelsCancel);
        assert_eq!(ai_store(&w).get_bulk_count(), 0);
        assert!(bulk_names(&w).is_empty());
        e.mcp_access_cmd(McpAccessCmd::TeamChannelsConfirm);
        assert!(
            !mcp::file_path(&e.mcp_files().unwrap().paths.config_dir).exists(),
            "a confirm after the cancel has nothing to write"
        );
        assert!(!ai_store(&w).get_can_undo_bulk());
    }

    #[test]
    fn a_new_bulk_change_replaces_the_undo_and_later_channels_stay_blocked() {
        let (e, _w, _dir) = team_engine();
        see_explainer(&e);
        bulk(&e, TEAM);
        e.mcp_access_cmd(McpAccessCmd::TeamChannelsConfirm);
        // A channel made after the bulk change is Blocked.
        const LATER: &str = "19:later@thread.tacv2";
        let mut z = zebra();
        z.channels.push(channel(LATER, "Later"));
        e.manage_set_entries(vec![
            z,
            team(ALPHA, "Alpha", vec![channel(ALPHA, "General")]),
        ]);
        assert_eq!(level_of(&e, LATER), None);
        // Alpha's bulk change is the one undo: Zebra's channels keep "Can read".
        bulk(&e, ALPHA);
        e.mcp_access_cmd(McpAccessCmd::TeamChannelsConfirm);
        assert_eq!(level_of(&e, ALPHA), Some(Level::Read));
        e.mcp_access_cmd(McpAccessCmd::TeamChannelsUndo);
        assert_eq!(level_of(&e, ALPHA), None);
        assert_eq!(level_of(&e, TEAM), Some(Level::Read));
        assert_eq!(level_of(&e, ROADMAP), Some(Level::Read));
        assert_eq!(level_of(&e, LATER), None);
    }

    #[test]
    fn an_unknown_team_or_one_the_ai_can_read_already_opens_nothing() {
        let (e, w, _dir) = team_engine();
        see_explainer(&e);
        bulk(&e, "19:unknown@thread.tacv2");
        assert_eq!(w.get_banner().as_str(), NO_TEAM_CHANNELS);
        assert!(!ai_store(&w).get_bulk_open());
        set(&e, ALPHA, Some(Level::Read));
        bulk(&e, ALPHA);
        assert_eq!(
            w.get_banner().as_str(),
            "The AI can already read every channel of Alpha."
        );
        assert!(!ai_store(&w).get_bulk_open());
    }

    #[test]
    fn the_switches_and_block_all_are_written() {
        let (e, w, _dir) = work_engine();
        see_explainer(&e);
        set(&e, CHAT, Some(Level::Read));
        set(&e, GROUP, Some(Level::Read));
        e.mcp_access_cmd(McpAccessCmd::Master(true));
        e.mcp_access_cmd(McpAccessCmd::AccountPause(true));
        e.mcp_access_cmd(McpAccessCmd::CalendarPeople(true));
        let (policy, id) = on_disk(&e);
        assert_eq!(policy.master, Master::Paused);
        assert!(policy.scope(&id).unwrap().paused && policy.scope(&id).unwrap().calendar_people);
        let s = ai_store(&w);
        assert!(s.get_master_paused() && s.get_account_paused() && s.get_calendar_people());
        e.mcp_access_cmd(McpAccessCmd::BlockAll);
        assert_eq!(level_of(&e, CHAT), None);
        assert_eq!(level_of(&e, GROUP), None);
        assert!(on_disk(&e).0.scope(&id).unwrap().calendar_people);
        e.mcp_access_cmd(McpAccessCmd::Master(false));
        assert_eq!(on_disk(&e).0.master, Master::Active);
    }

    #[test]
    fn turning_the_calendar_switch_on_asks_first_too() {
        let (e, w, _dir) = work_engine();
        e.mcp_access_cmd(McpAccessCmd::CalendarPeople(true));
        assert!(ai_store(&w).get_explainer_open());
        assert!(!ai_store(&w).get_calendar_people());
        e.mcp_access_cmd(McpAccessCmd::ExplainerConfirm);
        assert!(ai_store(&w).get_calendar_people());
    }

    #[test]
    fn an_account_with_no_object_id_gets_a_notice_and_no_write() {
        let (e, w, _dir) = engine("8:live:someone");
        see_explainer(&e);
        set(&e, CHAT, Some(Level::Read));
        assert_eq!(w.get_banner().as_str(), NO_ACCOUNT);
        assert!(!mcp::file_path(&e.mcp_files().unwrap().paths.config_dir).exists());
        // The master switch has no scope to need.
        e.mcp_access_cmd(McpAccessCmd::Master(true));
        assert_eq!(on_disk_master(&e), Master::Paused);
    }

    fn on_disk_master(e: &Engine) -> Master {
        let files = e.mcp_files().unwrap();
        PolicyReader::new(mcp::file_path(&files.paths.config_dir))
            .snapshot()
            .master
    }

    #[test]
    fn demo_mode_writes_nothing() {
        let (e, _w, _dir) = work_engine();
        e.offline.store(true, Ordering::Relaxed);
        see_explainer(&e);
        set(&e, CHAT, Some(Level::Read));
        e.mcp_access_cmd(McpAccessCmd::Master(true));
        assert!(!mcp::file_path(&e.mcp_files().unwrap().paths.config_dir).exists());
    }

    #[test]
    fn a_state_file_from_a_newer_app_is_not_overwritten_and_says_so() {
        let (e, w, _dir) = work_engine();
        see_explainer(&e);
        let path = mcp::file_path(&e.mcp_files().unwrap().paths.config_dir);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let newer = r#"{"format_version": 99}"#;
        std::fs::write(&path, newer).unwrap();
        set(&e, CHAT, Some(Level::Read));
        assert_eq!(w.get_banner().as_str(), NOT_SAVED);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), newer);
    }

    #[test]
    fn open_and_the_header_choose_what_the_controls_talk_about() {
        let (e, w, _dir) = work_engine();
        see_explainer(&e);
        set(&e, GROUP, Some(Level::Read));
        e.mcp_header_changed(Some(CHAT));
        assert_eq!(ai_store(&w).get_target_id().as_str(), CHAT);
        assert_eq!(ai_store(&w).get_target_level().as_str(), BLOCKED);
        // A list row's menu picks another conversation; redrawing the same header keeps it.
        e.mcp_access_cmd(McpAccessCmd::Open(GROUP.into()));
        e.mcp_header_changed(Some(CHAT));
        assert_eq!(ai_store(&w).get_target_id().as_str(), GROUP);
        assert_eq!(ai_store(&w).get_target_level().as_str(), READ);
        // A channel opens: the controls follow it too.
        e.mcp_header_changed(Some(CHANNEL));
        assert_eq!(ai_store(&w).get_target_id().as_str(), CHANNEL);
        assert_eq!(ai_store(&w).get_target_level().as_str(), BLOCKED);
        e.mcp_header_changed(None);
        assert_eq!(ai_store(&w).get_target_id().as_str(), "");
        assert_eq!(ai_store(&w).get_target_level().as_str(), BLOCKED);
    }

    #[test]
    fn opening_a_meeting_shows_its_chats_level_and_leaves_the_header_target_alone() {
        let (e, w, _dir) = work_engine();
        see_explainer(&e);
        set(&e, GROUP, Some(Level::ReadDraft));
        e.mcp_header_changed(Some(CHAT));
        e.mcp_access_cmd(McpAccessCmd::OpenMeeting(GROUP.into()));
        let s = ai_store(&w);
        assert_eq!(s.get_meeting_id().as_str(), GROUP);
        assert_eq!(s.get_meeting_level().as_str(), READ_DRAFT);
        // The open chat's chip still talks about the open chat.
        assert_eq!(s.get_target_id().as_str(), CHAT);
        assert_eq!(s.get_target_level().as_str(), BLOCKED);
        // The same set-level command sets the meeting chat, and the view follows.
        set(&e, GROUP, None);
        assert_eq!(s.get_meeting_level().as_str(), BLOCKED);
    }

    #[test]
    fn connect_and_overview_refresh_the_view_with_the_connect_text() {
        let (e, w, _dir) = work_engine();
        e.mcp_access_cmd(McpAccessCmd::Connect);
        assert_eq!(ai_store(&w).get_account_label().as_str(), "default");
        assert!(
            ai_store(&w)
                .get_connect_text()
                .contains("--mcp-serve --account default")
        );
        e.mcp_access_cmd(McpAccessCmd::Overview);
        assert_eq!(ai_store(&w).get_rows().row_count(), 0);
    }
}
