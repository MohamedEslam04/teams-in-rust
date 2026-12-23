//! The chat list beyond Favorites / Chats / Teams: sections (plan 8.1), the chat item menu (8.2),
//! filters and list options (8.3) and the channel menu (8.5).
//!
//! Sections of the account are read from Teams (`conversationFolders`) and shown in Teams' order.
//! What the user changes in them is written back (`teams_proto::sections::FolderOp`): a new,
//! renamed or deleted section, an item put in or taken out of a section or Favorites, and which
//! sections are open (the fixed ones too: Favorites, Chats, Meetings, Muted, Teams and channels).
//! The list changes at once and the write follows; when the account refuses, the change is taken
//! back and the error is shown. Writes go one at a time in the order they were made
//! (`State::folder_turn`). The wire format is ported from rusty-teams and UNVERIFIED live, see
//! `docs/protocol.md`, "Chat list sections". Offline (the demo) the same changes stay on this
//! computer, as do the sections made here before the writes existed (`Local::sections`, sent to
//! Teams by "Send to Teams" in the settings) and the rest of the local state: which chats are
//! hidden and the list options. Where an item was moved before the writes existed
//! (`Local::assign`) is settled with the account after a read of its sections
//! (`Engine::lists_settle`): the account's own place wins, else the move is sent.
//!
//! The "Muted" and "Meeting chats" sections are switched on and off in the account
//! (`teams_proto::chat_sections`): muted chats and meeting chats get a section of their own while
//! their switch is on, and the switch is written to Teams.
//!
//! Mute, hide and the channel items (hide, notifications) are real Teams settings: they are
//! written to the account (`teams_proto::actions` and `teams_proto::teams`) and mirrored here.
//! Teams' mute is on or off with no end time (see `docs/protocol.md`), so "Mute for 1 hour" and
//! the like keep the end time here and turn the Teams mute off when it passes.

use super::Engine;
use crate::data::ChatData;
use crate::lists_data::{ChannelMenuData, ChoiceData, ListOptions, SectionData};
use crate::lists_sort::{SortBy, SortKey, sort_items};
use chrono::{Duration as Days, NaiveTime, TimeZone};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use store::ConvKind;
use teams_proto::chat_sections::{self, ChatSection, ChatSectionSettings};
use teams_proto::sections::{FolderKind, FolderOp, Folders};
use teams_proto::teams::{ChannelKind, ChannelNotify, ChannelRef, NotifyLevel, TeamEntry};
use teams_proto::time::now_ms;

/// Key of the saved state in the store's key/value table.
const KV_KEY: &str = "lists";
/// Key of the account's sections and favorites as last read from Teams: the list draws them at
/// start-up, before `conversationFolders` answers.
const KV_SERVER: &str = "lists-server";
/// Key of the "Muted" and "Meeting chats" section switches as last read from Teams.
const KV_SWITCHES: &str = "lists-switches";
/// The id "Move to section" uses for Favorites.
pub(super) const FAVORITES: &str = "favorites";
/// The account's lists are fetched again at most this often.
const REFRESH_EVERY_MS: i64 = 60_000;
/// Longest section name.
const NAME_MAX: usize = 64;
/// How often the timed mutes are looked at.
const MUTE_TICK_EVERY: std::time::Duration = std::time::Duration::from_secs(15);
/// The hour "until tomorrow" means for a mute.
const MUTE_MORNING: (u32, u32) = (8, 0);

/// What "Manage apps" says: IronTeams knows no read of the apps installed in one chat.
pub const MANAGE_APPS_NOTE: &str =
    "Managing a chat's apps isn't available in IronTeams yet. Use Teams to add or remove them.";

/// Commands of the list UI (`ListStore.command(name, argument)`).
#[derive(Debug, Clone, PartialEq)]
pub enum ListsCmd {
    /// A section made here; the chat is moved into it when given.
    NewSection {
        move_chat: Option<String>,
        name: String,
    },
    RenameSection(String, String),
    DeleteSection(String),
    ToggleSection(String),
    CollapseAll,
    /// Move an item to a section (`favorites` or a section id).
    Move(String, String),
    RemoveFromSection(String),
    Mute(String),
    /// Mute a chat for a while (`1h`, `8h`, `tomorrow`, `week`; see [`mute_until_for`]).
    MuteFor(String, String),
    Unmute(String),
    CopyLink(String),
    Hide(String),
    /// The chat header's "Remove chat history": the messages so far are gone for this user.
    RemoveHistory(String),
    /// The chat item menu's "Manage apps": no read of a chat's installed apps is known, so it
    /// says so (see `MANAGE_APPS_NOTE`).
    ManageApps(String),
    /// The chat item menu's "Notify when available" (or "Turn off notifications") for the person
    /// of a 1:1 chat, by their MRI (see `notify_available`).
    NotifyWhenAvailable(String, bool),
    /// `previews`, `times`, `combined` or `compact`, on or off.
    Option(String, bool),
    /// Turns the "Muted" or "Meeting chats" section on or off, here and in Teams.
    ChatSection(ChatSection, bool),
    /// One of the fixed sections (`favorites`, `chats`, `meetings`, `muted`, `channels`) was
    /// opened or closed in the list: Teams keeps it with the section.
    FixedOpen(String, bool),
    /// Sends the sections made here, before sections were written to Teams, to Teams.
    PushLocalSections,
    /// "Sort by" of a section: `favorites`, `chats`, `channels` or a section id.
    Sort(String, SortBy),
    ChannelMenu(String),
    ChannelShow(String),
    ChannelHide(String),
    ChannelNotify(String, String),
    ChannelLink(String),
    ChannelTeam(String),
    ChannelLeave(String),
    /// Opens or closes a team's "N hidden channels" row in the Teams view (the team's id).
    ToggleHiddenChannels(String),
    /// Opens or closes the "Hidden teams" group at the end of the Teams view.
    ToggleHiddenTeams,
}

impl ListsCmd {
    pub fn parse(name: &str, arg: &str) -> Option<ListsCmd> {
        let (a, b) = arg.split_once('\t').unwrap_or((arg, ""));
        let (a, b) = (a.to_string(), b.to_string());
        Some(match name {
            "new-section" => ListsCmd::NewSection {
                move_chat: (!a.is_empty()).then_some(a),
                name: b,
            },
            "rename-section" => ListsCmd::RenameSection(a, b),
            "delete-section" => ListsCmd::DeleteSection(a),
            "section-toggle" => ListsCmd::ToggleSection(a),
            "collapse-all" => ListsCmd::CollapseAll,
            "move" => ListsCmd::Move(a, b),
            "remove-section" => ListsCmd::RemoveFromSection(a),
            "mute" => ListsCmd::Mute(a),
            "mute-for" => ListsCmd::MuteFor(a, b),
            "unmute" => ListsCmd::Unmute(a),
            "copy-link" => ListsCmd::CopyLink(a),
            "hide" => ListsCmd::Hide(a),
            "remove-history" => ListsCmd::RemoveHistory(a),
            "manage-apps" => ListsCmd::ManageApps(a),
            "notify-available" => ListsCmd::NotifyWhenAvailable(a, true),
            "notify-available-off" => ListsCmd::NotifyWhenAvailable(a, false),
            "option" => ListsCmd::Option(a, b == "on"),
            "chat-section" => ListsCmd::ChatSection(ChatSection::from_slug(&a)?, b == "on"),
            "fixed-open" => ListsCmd::FixedOpen(a, b == "on"),
            "push-local-sections" => ListsCmd::PushLocalSections,
            "sort" => ListsCmd::Sort(a, SortBy::parse(&b)?),
            "channel-menu" => ListsCmd::ChannelMenu(a),
            "channel-show" => ListsCmd::ChannelShow(a),
            "channel-hide" => ListsCmd::ChannelHide(a),
            "channel-notify" => ListsCmd::ChannelNotify(a, b),
            "channel-link" => ListsCmd::ChannelLink(a),
            "channel-team" => ListsCmd::ChannelTeam(a),
            "channel-leave" => ListsCmd::ChannelLeave(a),
            "hidden-channels-toggle" => ListsCmd::ToggleHiddenChannels(a),
            "hidden-teams-toggle" => ListsCmd::ToggleHiddenTeams,
            _ => return None,
        })
    }
}

/// What the user changed on this computer. Saved as JSON in the store.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Local {
    /// Sections made here: `(id, name)`, in creation order.
    pub sections: Vec<(String, String)>,
    /// Where an item was moved to on this computer only: a section id, or `""` for "removed from
    /// its section". Offline, into a section made here, or from before moves were written to
    /// Teams; the last kind is settled by `Engine::lists_settle`.
    pub assign: HashMap<String, String>,
    /// Whether a section is open, when the user chose.
    pub expanded: HashMap<String, bool>,
    /// Chats hidden from the list until they get a newer message: id, time of hiding.
    pub hidden: HashMap<String, i64>,
    /// People to notify when they turn Available (`notify_available`), by MRI.
    pub watched: BTreeSet<String>,
    /// Chats muted for a while: id, time the mute ends. Teams only knows muted or not.
    pub mute_until: HashMap<String, i64>,
    pub opts: ListOptions,
    /// How a section is ordered, by `favorites`, `chats`, `channels` or section id. A section
    /// that is not here keeps the recent-activity order.
    pub sort: HashMap<String, SortBy>,
}

impl Local {
    pub(super) fn to_json(&self) -> Value {
        // Recent activity is the default, so it is not stored.
        let sort: HashMap<&str, &str> = self
            .sort
            .iter()
            .filter(|(_, by)| **by != SortBy::Recent)
            .map(|(id, by)| (id.as_str(), by.name()))
            .collect();
        json!({
            "sections": self.sections.iter().map(|(i, n)| json!([i, n])).collect::<Vec<_>>(),
            "assign": self.assign,
            "expanded": self.expanded,
            "hidden": self.hidden,
            "watched": self.watched,
            "mute_until": self.mute_until,
            "opts": {"previews": self.opts.previews, "times": self.opts.times, "combined": self.opts.combined, "compact": self.opts.compact},
            "sort": sort,
        })
    }

    pub(super) fn from_json(v: &Value) -> Local {
        let map = |k: &str| -> Vec<(String, Value)> {
            v.get(k)
                .and_then(Value::as_object)
                .map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default()
        };
        let flag = |k: &str, default: bool| {
            v.pointer(&format!("/opts/{k}"))
                .and_then(Value::as_bool)
                .unwrap_or(default)
        };
        Local {
            sections: v
                .get("sections")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|p| {
                    Some((
                        p.get(0)?.as_str()?.to_string(),
                        p.get(1)?.as_str()?.to_string(),
                    ))
                })
                .collect(),
            assign: map("assign")
                .into_iter()
                .filter_map(|(k, v)| Some((k, v.as_str()?.to_string())))
                .collect(),
            expanded: map("expanded")
                .into_iter()
                .filter_map(|(k, v)| Some((k, v.as_bool()?)))
                .collect(),
            hidden: map("hidden")
                .into_iter()
                .filter_map(|(k, v)| Some((k, v.as_i64()?)))
                .collect(),
            mute_until: map("mute_until")
                .into_iter()
                .filter_map(|(k, v)| Some((k, v.as_i64()?)))
                .collect(),
            watched: v
                .get("watched")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|m| m.as_str().map(str::to_owned))
                .collect(),
            opts: ListOptions {
                previews: flag("previews", true),
                times: flag("times", true),
                combined: flag("combined", false),
                compact: flag("compact", false),
            },
            sort: map("sort")
                .into_iter()
                .filter_map(|(k, v)| Some((k, SortBy::parse(v.as_str()?)?)))
                .filter(|(_, by)| *by != SortBy::Recent)
                .collect(),
        }
    }
}

/// A section of the account, as read from Teams.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ServerSection {
    pub id: String,
    pub name: String,
    pub expanded: bool,
    pub items: Vec<String>,
}

/// The account's sections and favorites as saved for the next start.
fn server_to_json(sections: &[ServerSection], favs: &HashSet<String>) -> Value {
    let mut favs: Vec<&String> = favs.iter().collect();
    favs.sort();
    json!({
        "sections": sections
            .iter()
            .map(|s| json!({"id": s.id, "name": s.name, "expanded": s.expanded, "items": s.items}))
            .collect::<Vec<_>>(),
        "favorites": favs,
    })
}

/// The saved sections and favorites; anything unreadable is left out.
fn server_from_json(v: &Value) -> (Vec<ServerSection>, HashSet<String>) {
    let strings = |v: Option<&Value>| -> Vec<String> {
        v.and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect()
    };
    let sections = v
        .get("sections")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|s| {
            Some(ServerSection {
                id: s.get("id")?.as_str()?.to_string(),
                name: s.get("name")?.as_str()?.to_string(),
                expanded: s.get("expanded").and_then(Value::as_bool).unwrap_or(true),
                items: strings(s.get("items")),
            })
        })
        .collect();
    (sections, strings(v.get("favorites")).into_iter().collect())
}

/// What IronTeams knows about a channel (from the aggregator).
#[derive(Debug, Clone)]
pub(super) struct ChannelInfo {
    pub team_id: String,
    pub group_id: String,
    pub name: String,
    pub kind: ChannelKind,
    pub shown: bool,
    pub general: bool,
    pub notify: Option<NotifyLevel>,
}

/// Engine state of the list pieces.
#[derive(Default)]
pub(super) struct State {
    local: Local,
    loaded: bool,
    server: Vec<ServerSection>,
    server_favs: HashSet<String>,
    /// `server` and `server_favs` came from Teams in this run (not from the saved copy).
    server_known: bool,
    muted: HashSet<String>,
    /// The "Muted" and "Meeting chats" section switches of the account.
    switches: ChatSectionSettings,
    /// `switches` came from Teams in this run (not from the saved copy) or from the user.
    switches_known: bool,
    /// Switch changes being written to Teams.
    switch_writes: u32,
    channels: HashMap<String, ChannelInfo>,
    last_refresh_ms: i64,
    /// The Favorites section's id, as Teams has it.
    fav_id: Option<String>,
    /// The fixed sections as Teams has them: key of `FIXED_SECTIONS` -> (folder id, open).
    fixed: HashMap<&'static str, (String, bool)>,
    /// Section writes in flight or waiting. While there are any, a read of the sections is not
    /// shown: it may be from before them.
    folder_writes: u32,
    /// Section writes go one at a time in the order made: the hierarchy version they carry is
    /// that of the read before them.
    folder_turn: Arc<tokio::sync::Mutex<()>>,
    /// Counts the changes made to the sections here; a rollback that finds it moved on does not
    /// undo (it would undo the later changes too) and reads the account again instead.
    epoch: u64,
    /// The sections were read and the moves in `Local::assign` were not settled against that read
    /// yet (`Engine::lists_settle`).
    settle_due: bool,
    /// A write failed while others were waiting: the sections are read again once all are done.
    reread: bool,
    /// The "Teams did not save that a section is open or closed" notice was shown in this run.
    expand_warned: bool,
}

/// The fixed sections of the list and the Teams folder each one is: (key, `folderType`).
const FIXED_SECTIONS: [(&str, &str); 5] = [
    ("favorites", "Favorites"),
    ("chats", "RecentChats"),
    ("meetings", "MeetingChats"),
    ("muted", "MutedChats"),
    ("channels", "TeamsAndChannels"),
];

/// The parts of the list state a change to the sections touches, to put back when Teams refuses it.
struct Snapshot {
    server: Vec<ServerSection>,
    server_favs: HashSet<String>,
    assign: HashMap<String, String>,
    expanded: HashMap<String, bool>,
    sort: HashMap<String, SortBy>,
    epoch: u64,
}

/// A change to the sections being made: what takes it back, and its place in the queue of writes.
struct Change {
    snap: Snapshot,
    turn: Arc<tokio::sync::Mutex<()>>,
}

/// What `push_local` did: the local sections sent with what Teams has afterwards, or the ones sent
/// before it failed with the error.
type PushResult = Result<(Vec<String>, Folders), (Vec<String>, teams_proto::Error)>;

/// What becomes of a move in `Local::assign` once the account's sections are known.
#[derive(Debug, PartialEq, Eq)]
enum Leftover {
    /// The account's own place counts, or the target is gone.
    Drop,
    /// It stays on this computer.
    Keep,
    /// The account has the item nowhere: it goes to this folder of the account.
    Send(String),
}

/// Start of the id a new section has in the list until Teams gives it a real one.
const PENDING: &str = "pending-";

impl State {
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            server: self.server.clone(),
            server_favs: self.server_favs.clone(),
            assign: self.local.assign.clone(),
            expanded: self.local.expanded.clone(),
            sort: self.local.sort.clone(),
            epoch: self.epoch,
        }
    }

    /// Puts a snapshot back, unless another change was made since.
    fn restore(&mut self, snap: Snapshot) -> bool {
        if self.epoch != snap.epoch {
            return false;
        }
        self.server = snap.server;
        self.server_favs = snap.server_favs;
        self.local.assign = snap.assign;
        self.local.expanded = snap.expanded;
        self.local.sort = snap.sort;
        true
    }

    /// Takes an item out of every section of the account, Favorites included, and forgets where
    /// the user moved it on this computer: what the account says is shown.
    fn take_out(&mut self, conv: &str) {
        for s in &mut self.server {
            s.items.retain(|i| i != conv);
        }
        self.server_favs.remove(conv);
        self.local.assign.remove(conv);
    }

    /// What to do with the move of `conv` to `to` (a value of `Local::assign`).
    fn leftover(&self, conv: &str, to: &str) -> Leftover {
        // "Send to Teams" sends the sections made here with their chats.
        if self.local.sections.iter().any(|(i, _)| i == to) {
            return Leftover::Keep;
        }
        let placed = self.server_favs.contains(conv)
            || self
                .server
                .iter()
                .any(|s| s.items.iter().any(|i| i == conv));
        if placed || to.is_empty() {
            return Leftover::Drop;
        }
        if to == FAVORITES {
            return self.fav_id.clone().map_or(Leftover::Keep, Leftover::Send);
        }
        if self.server.iter().any(|s| s.id == to) {
            return Leftover::Send(to.to_string());
        }
        Leftover::Drop
    }

    /// Puts an item in a section of the account (`FAVORITES` or a section id).
    fn put_in(&mut self, conv: &str, to: &str) {
        self.take_out(conv);
        if to == FAVORITES {
            self.server_favs.insert(conv.to_string());
        } else if let Some(s) = self.server.iter_mut().find(|s| s.id == to) {
            s.items.push(conv.to_string());
        }
    }

    /// A section the account does not have yet, holding `conv` when given.
    fn add_section(&mut self, id: &str, name: &str, conv: Option<&str>) {
        if let Some(c) = conv {
            self.take_out(c);
        }
        self.server.push(ServerSection {
            id: id.to_string(),
            name: name.to_string(),
            expanded: true,
            items: conv.map(str::to_owned).into_iter().collect(),
        });
    }

    /// Takes a section away: its items go back to the chat list.
    fn remove_section(&mut self, id: &str) {
        self.server.retain(|s| s.id != id);
        self.local.assign.retain(|_, s| s != id);
        self.local.expanded.remove(id);
        self.local.sort.remove(id);
    }

    /// Whether a section is open as the list draws it: the user's choice made here, else Teams'.
    fn section_open(&self, id: &str) -> bool {
        self.local
            .expanded
            .get(id)
            .copied()
            .or_else(|| self.server.iter().find(|s| s.id == id).map(|s| s.expanded))
            .unwrap_or(true)
    }

    /// What the account has for the fixed sections, from a read of the sections.
    fn fixed_from(f: &Folders) -> HashMap<&'static str, (String, bool)> {
        FIXED_SECTIONS
            .iter()
            .filter_map(|(key, ty)| {
                let folder = if *ty == "Favorites" {
                    f.favorites()
                } else {
                    f.system(ty)
                }?;
                Some((*key, (folder.id.clone(), folder.expanded)))
            })
            .collect()
    }
}

/// Where an item sits in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Placement {
    /// Chats, or Teams and channels.
    Default,
    Favorites,
    Section(String),
}

/// A snapshot of the list state for one render.
pub(super) struct Overlay {
    local: Local,
    server_of: HashMap<String, String>,
    server_favs: HashSet<String>,
    muted: HashSet<String>,
    switches: ChatSectionSettings,
    hidden_channels: HashSet<String>,
    unknown_sections: HashSet<String>,
}

impl Overlay {
    /// Whether the account has the "Muted" or the "Meeting chats" section turned on.
    pub(super) fn section_on(&self, section: ChatSection) -> bool {
        self.switches.enabled(section)
    }

    pub(super) fn is_muted(&self, id: &str) -> bool {
        self.muted.contains(id)
    }

    /// When a timed mute of the chat ends, as Unix milliseconds.
    pub(super) fn mute_ends(&self, id: &str) -> Option<i64> {
        self.local.mute_until.get(id).copied()
    }

    /// Whether the chat list leaves the row out. A chat hidden by the user stays hidden until it
    /// gets a newer message. A channel hidden in Teams' team list stays out of the plain Chats and
    /// Channels sections, but a favorite or sectioned one is still drawn, as Teams does (the Teams
    /// view lists it dimmed under "hidden channels").
    pub(super) fn is_hidden(&self, id: &str, last_activity_ms: i64, starred: bool) -> bool {
        self.local
            .hidden
            .get(id)
            .is_some_and(|at| last_activity_ms <= *at)
            || (self.hidden_channels.contains(id)
                && self.placement(id, starred) == Placement::Default)
    }

    /// The person is on the "Notify when available" list.
    pub(super) fn is_watching(&self, person: &str) -> bool {
        self.local.watched.contains(person)
    }

    /// The group Teams-and-channels rows belong to when the user chose to combine them.
    pub(super) fn combined(&self) -> bool {
        self.local.opts.combined
    }

    /// How a section is ordered (`favorites`, `chats`, `channels` or a section id).
    pub(super) fn sort_of(&self, id: &str) -> SortBy {
        self.local.sort.get(id).copied().unwrap_or_default()
    }

    /// Where `id` goes. A move made here wins; then the account's sections; then Favorites.
    pub(super) fn placement(&self, id: &str, starred: bool) -> Placement {
        let known = |s: &str| {
            !self.unknown_sections.contains(s)
                && (s == FAVORITES
                    || self.local.sections.iter().any(|(i, _)| i == s)
                    || self.server_of.values().any(|v| v == s))
        };
        match self.local.assign.get(id).map(String::as_str) {
            Some("") => return Placement::Default,
            Some(FAVORITES) => return Placement::Favorites,
            Some(s) if known(s) => return Placement::Section(s.to_string()),
            _ => {}
        }
        if let Some(s) = self.server_of.get(id) {
            return Placement::Section(s.clone());
        }
        if starred || self.server_favs.contains(id) {
            return Placement::Favorites;
        }
        Placement::Default
    }
}

/// Which of the list's fixed sections a chat is drawn in: `favorites`, `channels`, `muted`,
/// `meetings` or `chats`. A chat the user put in a section of their own is placed before this.
/// A channel never goes to `muted`, and a muted meeting chat goes to `muted` while that section is
/// on. `apart` is false where the list is a filter or a search: there every chat stays among the
/// chats.
pub(super) fn fixed_section(
    kind: ConvKind,
    favorite: bool,
    muted: bool,
    combined: bool,
    apart: bool,
    on: impl Fn(ChatSection) -> bool,
) -> &'static str {
    match kind {
        _ if favorite => "favorites",
        ConvKind::Channel if !combined => "channels",
        ConvKind::Channel => "chats",
        _ if apart && muted && on(ChatSection::Muted) => "muted",
        ConvKind::Meeting if apart && on(ChatSection::Meeting) => "meetings",
        _ => "chats",
    }
}

/// The saved switches: a key the account does not have is `null`.
fn switches_to_json(s: &ChatSectionSettings) -> Value {
    json!({"muted": s.muted, "meeting": s.meeting})
}

fn switches_from_json(v: &Value) -> ChatSectionSettings {
    ChatSectionSettings {
        muted: v.get("muted").and_then(Value::as_bool),
        meeting: v.get("meeting").and_then(Value::as_bool),
    }
}

/// Orders the rows of one section; `activity` holds the last message time of each chat.
pub(super) fn sort_chats(items: &mut [ChatData], by: SortBy, activity: &HashMap<String, i64>) {
    sort_items(items, by, |c| SortKey {
        title: c.title.clone(),
        unread: c.unread,
        activity_ms: activity.get(&c.id).copied().unwrap_or(0),
    });
}

/// Percent-encodes everything but letters, digits and `-_.~`.
fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `https://teams.microsoft.com/l/chat/<id>/0`
pub(super) fn chat_link(conversation_id: &str) -> String {
    format!(
        "https://teams.microsoft.com/l/chat/{}/0",
        enc(conversation_id)
    )
}

/// `https://teams.microsoft.com/l/channel/<id>/<name>?groupId=<group>&tenantId=<tenant>`
pub(super) fn channel_link(
    channel_id: &str,
    name: &str,
    group_id: &str,
    tenant_id: &str,
) -> String {
    let mut link = format!(
        "https://teams.microsoft.com/l/channel/{}/{}",
        enc(channel_id),
        enc(name)
    );
    let mut query = Vec::new();
    if !group_id.is_empty() {
        query.push(format!("groupId={}", enc(group_id)));
    }
    if !tenant_id.is_empty() {
        query.push(format!("tenantId={}", enc(tenant_id)));
    }
    if !query.is_empty() {
        link.push('?');
        link.push_str(&query.join("&"));
    }
    link
}

fn notify_level(s: &str) -> Option<NotifyLevel> {
    Some(match s {
        "all" => NotifyLevel::BannerAndFeed,
        "feed" => NotifyLevel::Feed,
        "off" => NotifyLevel::Off,
        _ => return None,
    })
}

fn level_name(l: NotifyLevel) -> &'static str {
    match l {
        NotifyLevel::BannerAndFeed => "all",
        NotifyLevel::Feed => "feed",
        NotifyLevel::Off => "off",
    }
}

fn plural_sections(n: usize) -> String {
    if n == 1 {
        "1 section".to_string()
    } else {
        format!("{n} sections")
    }
}

/// A usable section name: trimmed, not empty, not too long.
pub(super) fn clean_name(name: &str) -> Option<String> {
    let n = name.trim();
    (!n.is_empty() && n.chars().count() <= NAME_MAX).then(|| n.to_string())
}

/// When a mute for `kind` (`1h`, `8h`, `tomorrow`, `week`) started at `now_ms` ends, as Unix
/// milliseconds: the hours and the week count from now, `tomorrow` is 08:00 the next local day.
/// `None` for any other name.
pub(crate) fn mute_until_for<Tz: TimeZone>(kind: &str, now_ms: i64, tz: &Tz) -> Option<i64> {
    let hours = |h: i64| Some(now_ms + h * 3_600_000);
    match kind {
        "1h" => hours(1),
        "8h" => hours(8),
        "week" => hours(7 * 24),
        "tomorrow" => {
            let day = tz.timestamp_millis_opt(now_ms).single()?.date_naive() + Days::days(1);
            let (h, m) = MUTE_MORNING;
            let t = day.and_time(NaiveTime::from_hms_opt(h, m, 0)?);
            // 08:00 can fall in a clock change; the first valid time after it will do.
            (0..=3)
                .find_map(|i| tz.from_local_datetime(&(t + Days::hours(i))).earliest())
                .map(|d| d.timestamp_millis())
        }
        _ => None,
    }
}

/// The chats whose timed mute has ended at `now_ms`, in id order.
pub(crate) fn expired_mutes(mute_until: &HashMap<String, i64>, now_ms: i64) -> Vec<String> {
    let mut ids: Vec<_> = mute_until
        .iter()
        .filter(|(_, until)| **until <= now_ms)
        .map(|(id, _)| id.clone())
        .collect();
    ids.sort();
    ids
}

/// The end of a mute as the menu and the banner say it: the time when it is today ("14:30"),
/// else the day too ("Tomorrow 08:00").
pub(crate) fn until_label<Tz: TimeZone>(until_ms: i64, now_ms: i64, tz: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let (Some(until), Some(now)) = (
        tz.timestamp_millis_opt(until_ms).single(),
        tz.timestamp_millis_opt(now_ms).single(),
    ) else {
        return String::new();
    };
    if until.date_naive() == now.date_naive() {
        appearance::formats::time_of(&until)
    } else {
        super::remind::when_label(until_ms, now_ms, tz)
    }
}

/// The reason a write to the sections failed, for a banner or the log.
fn why(err: &teams_proto::error::Error) -> String {
    match err {
        teams_proto::error::Error::Status { status, .. } => format!("HTTP {status}"),
        other => other.to_string(),
    }
}

/// Sets the star (the local Favorites flag) of a chat to what the account has.
fn keep_star(store: &store::Store, conv: &str, on: bool) {
    if let Err(err) = store.set_favorite(conv, on) {
        tracing::warn!(%err, "saving a chat's star failed");
    }
}

impl Engine {
    /// Loads the saved state once, and tells the UI the options.
    fn lists_load(&self) {
        if self.lists.lock().unwrap().loaded {
            return;
        }
        // Read before taking the lists' lock: the sync and the Teams view take the lists' lock
        // while they hold the store's, so taking them the other way round could deadlock both.
        let (saved, last, last_switches) = {
            let store = self.store.lock().unwrap();
            let read = |key: &str| {
                store
                    .get_kv(key)
                    .ok()
                    .flatten()
                    .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            };
            (read(KV_KEY), read(KV_SERVER), read(KV_SWITCHES))
        };
        let fresh = {
            let mut st = self.lists.lock().unwrap();
            if st.loaded {
                return;
            }
            st.loaded = true;
            if let Some(v) = saved {
                st.local = Local::from_json(&v);
            }
            // The sections Teams had last time show at once; the refresh replaces them.
            if !st.server_known
                && let Some(v) = last
            {
                (st.server, st.server_favs) = server_from_json(&v);
            }
            // The switches Teams had last time, until the refresh reads them again.
            if !st.switches_known
                && let Some(v) = last_switches
            {
                st.switches = switches_from_json(&v);
            }
            (st.local.opts, st.switches)
        };
        self.ui.list_options(fresh.0);
        self.ui.chat_sections_on(fresh.1);
    }

    fn lists_save(&self) {
        let json = self.lists.lock().unwrap().local.to_json().to_string();
        if let Err(err) = self.store.lock().unwrap().set_kv(KV_KEY, &json) {
            tracing::warn!(%err, "saving the list state failed");
        }
    }

    /// "Notify when available" was turned on or off for a person. Saved with the list state; a
    /// person turned on is looked up at once, so the first status is known before it changes.
    fn set_watching(&self, person: &str, on: bool) -> anyhow::Result<()> {
        if on && !super::notify_available::can_watch(person, &self.me) {
            return Ok(());
        }
        let changed = {
            let mut st = self.lists.lock().unwrap();
            if on {
                st.local.watched.insert(person.to_string())
            } else {
                st.local.watched.remove(person)
            }
        };
        if !changed {
            return Ok(());
        }
        self.lists_save();
        if on {
            super::people_presence::want(person);
        }
        self.mark(|d| d.chats = true);
        Ok(())
    }

    /// Whether the person is on the "Notify when available" list.
    pub(super) fn is_watching(&self, person: &str) -> bool {
        self.lists_load();
        self.lists.lock().unwrap().local.watched.contains(person)
    }

    /// Everyone on the "Notify when available" list.
    pub(super) fn watched_people(&self) -> Vec<String> {
        self.lists_load();
        self.lists
            .lock()
            .unwrap()
            .local
            .watched
            .iter()
            .cloned()
            .collect()
    }

    /// A snapshot for rendering the chat list.
    pub(super) fn lists_overlay(&self) -> Overlay {
        self.lists_load();
        let st = self.lists.lock().unwrap();
        let mut server_of = HashMap::new();
        for s in &st.server {
            for item in &s.items {
                server_of
                    .entry(item.clone())
                    .or_insert_with(|| s.id.clone());
            }
        }
        Overlay {
            local: st.local.clone(),
            server_of,
            server_favs: st.server_favs.clone(),
            muted: st.muted.clone(),
            switches: st.switches,
            hidden_channels: st
                .channels
                .iter()
                .filter(|(_, c)| !c.shown)
                .map(|(id, _)| id.clone())
                .collect(),
            unknown_sections: HashSet::new(),
        }
    }

    /// True when a new message in this chat or channel must not pop a notification.
    pub(super) fn lists_silenced(&self, conversation_id: &str) -> bool {
        // A snoozed chat is silent until it comes back.
        if self.remind_is_snoozed(conversation_id) {
            return true;
        }
        let st = self.lists.lock().unwrap();
        st.muted.contains(conversation_id)
            || st
                .channels
                .get(conversation_id)
                .is_some_and(|c| c.notify == Some(NotifyLevel::Off))
    }

    /// The sections for the UI: the account's, then the ones made here, with their rows.
    pub(super) fn push_sections(
        &self,
        mut by_section: HashMap<String, Vec<ChatData>>,
        activity: &HashMap<String, i64>,
    ) {
        // Sections of the account can be renamed and deleted here when changes reach Teams.
        let editable = self.writes_to_teams();
        let st = self.lists.lock().unwrap();
        let local_count = st.local.sections.len() as i32;
        let mut sections = Vec::new();
        let mut choices = vec![ChoiceData {
            id: FAVORITES.into(),
            name: "Favorites".into(),
        }];
        let rows: Vec<(String, String, bool, bool)> = st
            .server
            .iter()
            .map(|s| (s.id.clone(), s.name.clone(), s.expanded, editable))
            .chain(
                st.local
                    .sections
                    .iter()
                    .map(|(i, n)| (i.clone(), n.clone(), true, true)),
            )
            .collect();
        for (id, name, server_expanded, local) in rows {
            let mut items = by_section.remove(&id).unwrap_or_default();
            // A section of the account keeps Teams' own order; the rest stay newest first.
            if let Some(s) = st.server.iter().find(|s| s.id == id) {
                items.sort_by_key(|c| {
                    s.items
                        .iter()
                        .position(|x| *x == c.id)
                        .unwrap_or(usize::MAX)
                });
            }
            let sort = st.local.sort.get(&id).copied().unwrap_or_default();
            sort_chats(&mut items, sort, activity);
            choices.push(ChoiceData {
                id: id.clone(),
                name: name.clone(),
            });
            sections.push(SectionData {
                sort: sort.name(),
                expanded: st
                    .local
                    .expanded
                    .get(&id)
                    .copied()
                    .unwrap_or(server_expanded),
                unread: items.iter().filter(|c| c.unread).count() as i32,
                id,
                name,
                local,
                items,
            });
        }
        drop(st);
        self.ui.sections(sections, choices);
        self.ui.local_sections(local_count);
    }

    /// Reads the mute flags of the chats the aggregator listed.
    pub(super) fn lists_note_chats(&self, chats: &[teams_proto::csa::ChatMeta]) {
        let mut st = self.lists.lock().unwrap();
        for c in chats {
            if c.muted_by.contains(&self.me) {
                st.muted.insert(c.id.clone());
            } else {
                st.muted.remove(&c.id);
            }
        }
    }

    /// Fetches the account's sections and channel state (best effort, at most once a minute).
    pub(super) async fn lists_refresh(self: &Arc<Self>) {
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        {
            let mut st = self.lists.lock().unwrap();
            let now = now_ms();
            if now - st.last_refresh_ms < REFRESH_EVERY_MS {
                return;
            }
            st.last_refresh_ms = now;
        }
        match self.client.conversation_folders().await {
            Ok(f) => {
                // Not while a write is on its way: this read may be from before it, and the
                // write's own answer shows its result.
                if self.lists.lock().unwrap().folder_writes == 0 {
                    self.lists_read(&f);
                }
            }
            Err(err) => tracing::warn!(%err, "reading the chat list sections failed"),
        }
        // The start reads the team list from the sidebar sync, here and on the management page:
        // one request serves all three.
        match self.client.teams_and_channels_recent().await {
            Ok(t) => self.lists_apply_teams(&t),
            Err(err) => tracing::warn!(%err, "reading the channel state failed"),
        }
        // Under the settings lock, so a switch being written is not read back from before.
        let read = {
            let _turn = self.settings_writes.lock().await;
            chat_sections::read(&self.client).await
        };
        match read {
            Ok(r) => self.lists_apply_switches(r),
            Err(err) => tracing::warn!(%err, "reading the chat list switches failed"),
        }
        self.mark(|d| {
            d.chats = true;
            d.teams = true;
        });
    }

    /// The sections as a read of them gave: shown, and the moves from before can be settled. A
    /// chat that left the account's Favorites since the last read (on the phone, say) loses its
    /// star here too; a star the account never had stays.
    fn lists_read(&self, f: &Folders) {
        self.lists_load();
        let left: Vec<String> = match f.favorites() {
            Some(fav) => {
                let st = self.lists.lock().unwrap();
                let now: HashSet<&str> = fav
                    .items
                    .iter()
                    .map(|i| i.conversation_id.as_str())
                    .collect();
                let gone = |c: &&String| !now.contains(c.as_str());
                st.server_favs.iter().filter(gone).cloned().collect()
            }
            None => vec![],
        };
        self.lists_apply_folders(f);
        if !left.is_empty() {
            let store = self.store.lock().unwrap();
            for conv in &left {
                keep_star(&store, conv, false);
            }
        }
        self.lists.lock().unwrap().settle_due = true;
    }

    pub(super) fn lists_apply_folders(&self, f: &Folders) {
        let mut st = self.lists.lock().unwrap();
        st.server_known = true;
        st.server = f
            .folders
            .iter()
            .filter(|x| x.kind == FolderKind::User)
            .map(|x| ServerSection {
                id: x.id.clone(),
                name: x.name.clone(),
                expanded: x.expanded,
                items: x.items.iter().map(|i| i.conversation_id.clone()).collect(),
            })
            .collect();
        st.server_favs = f
            .favorites()
            .map(|x| x.items.iter().map(|i| i.conversation_id.clone()).collect())
            .unwrap_or_default();
        st.fav_id = f.favorites().map(|x| x.id.clone());
        let fixed = State::fixed_from(f);
        // The fixed sections whose open state in Teams is new to the list: shown, after they are
        // known, so the list's own echo of it (`FixedOpen`) finds nothing to write.
        let shown: Vec<(&'static str, bool)> = fixed
            .iter()
            .filter(|(key, (_, open))| st.fixed.get(*key).map(|(_, was)| was) != Some(open))
            .map(|(key, (_, open))| (*key, *open))
            .collect();
        st.fixed = fixed;
        let json = server_to_json(&st.server, &st.server_favs).to_string();
        drop(st);
        for (key, open) in shown {
            self.ui.fixed_section_open(key, open);
        }
        if let Err(err) = self.store.lock().unwrap().set_kv(KV_SERVER, &json) {
            tracing::warn!(%err, "saving the chat list sections failed");
        }
    }

    /// The "Muted" and "Meeting chats" switches as Teams has them now: saved for the next start and
    /// shown in the settings; the list is drawn again when one changed. Not while a switch is
    /// being written: the read may be from before it.
    pub(super) fn lists_apply_switches(&self, read: ChatSectionSettings) {
        let changed = {
            let mut st = self.lists.lock().unwrap();
            if st.switch_writes > 0 {
                return;
            }
            st.switches_known = true;
            std::mem::replace(&mut st.switches, read) != read
        };
        if changed {
            self.show_switches(read);
        }
    }

    /// Saves the switches, shows them in the settings and draws the list again.
    fn show_switches(&self, s: ChatSectionSettings) {
        let json = switches_to_json(&s).to_string();
        if let Err(err) = self.store.lock().unwrap().set_kv(KV_SWITCHES, &json) {
            tracing::warn!(%err, "saving the chat list switches failed");
        }
        self.ui.chat_sections_on(s);
        self.mark(|d| d.chats = true);
    }

    /// Turns the "Muted" or "Meeting chats" section on or off. The list changes at once; Teams is
    /// written next (read, merge, write, read back, see `teams_proto::chat_sections`). When Teams
    /// does not take it the switch goes back and the error is shown.
    async fn set_chat_section(
        self: &Arc<Self>,
        section: ChatSection,
        on: bool,
    ) -> anyhow::Result<()> {
        self.lists_load();
        let (was, now) = {
            let mut st = self.lists.lock().unwrap();
            let was = st.switches.get(section);
            st.switches.set(section, Some(on));
            st.switches_known = true;
            st.switch_writes += 1;
            (was, st.switches)
        };
        self.ui.chat_sections_on(now);
        self.mark(|d| d.chats = true);
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            self.lists.lock().unwrap().switch_writes -= 1;
            return Ok(());
        }
        let wrote = {
            let _turn = self.settings_writes.lock().await;
            chat_sections::write(&self.client, section, on).await
        };
        let mut st = self.lists.lock().unwrap();
        st.switch_writes -= 1;
        match wrote {
            Ok(read) => {
                // What Teams has now, unless another change is still being written: that one
                // shows its own answer.
                if st.switch_writes == 0 {
                    st.switches = read;
                }
                let shown = st.switches;
                drop(st);
                self.show_switches(shown);
                Ok(())
            }
            Err(err) => {
                // Teams refused: put the old switch back.
                st.switches.set(section, was);
                let back = st.switches;
                drop(st);
                self.show_switches(back);
                let name = match section {
                    ChatSection::Muted => "Muted",
                    ChatSection::Meeting => "Meeting chats",
                };
                Err(anyhow::anyhow!(
                    "Teams did not take the change to the {name} section: {err}"
                ))
            }
        }
    }

    pub(super) fn lists_apply_teams(&self, teams: &[TeamEntry]) {
        let (renames, now) = (self.renames_now(), std::time::Instant::now());
        let mut st = self.lists.lock().unwrap();
        st.channels.clear();
        let mut names = Vec::new();
        for t in teams.iter().filter(|t| !t.is_archived && !t.is_deleted) {
            for c in t.channels.iter().filter(|c| !c.is_deleted) {
                if c.is_muted {
                    st.muted.insert(c.id.clone());
                }
                // The answer can be from before a rename that arrived live.
                let name = renames.pick(&c.id, &[Some(&c.name)], now);
                let name = name.unwrap_or_default().to_owned();
                names.push((c.id.clone(), name.clone()));
                st.channels.insert(
                    c.id.clone(),
                    ChannelInfo {
                        team_id: t.id.clone(),
                        group_id: t.group_id.clone(),
                        name,
                        kind: c.kind,
                        shown: c.is_shown,
                        general: c.is_general,
                        notify: None,
                    },
                );
            }
        }
        drop(st);
        // The stored titles come from the sync, which may have had no name for a channel (a
        // private one) and stored a stand-in: the names of this list correct them.
        if let Err(err) = self.store.lock().unwrap().set_channel_titles(&names) {
            tracing::warn!(%err, "correcting the channel titles failed");
        }
    }

    /// The Graph group id of a channel's team, when the aggregator listed the channel.
    pub(super) fn lists_channel_group(&self, id: &str) -> Option<String> {
        self.lists
            .lock()
            .unwrap()
            .channels
            .get(id)
            .map(|c| c.group_id.clone())
            .filter(|g| !g.is_empty())
    }

    /// Whether the channel is a private one (the Teams view draws a lock after its name).
    pub(super) fn lists_channel_private(&self, id: &str) -> bool {
        self.lists
            .lock()
            .unwrap()
            .channels
            .get(id)
            .is_some_and(|c| c.kind == ChannelKind::Private)
    }

    /// Whether the Teams view should draw this channel dimmed (hidden in Teams).
    pub(super) fn lists_channel_hidden(&self, id: &str) -> bool {
        self.lists
            .lock()
            .unwrap()
            .channels
            .get(id)
            .is_some_and(|c| !c.shown)
    }

    pub(super) async fn lists_cmd(self: &Arc<Self>, cmd: ListsCmd) -> anyhow::Result<()> {
        self.lists_load();
        match cmd {
            ListsCmd::NewSection { move_chat, name } => self.new_section(move_chat, &name).await,
            ListsCmd::RenameSection(id, name) => self.rename_section(&id, &name).await,
            ListsCmd::DeleteSection(id) => self.delete_section(&id).await,
            ListsCmd::ToggleSection(id) => self.toggle_section(&id).await,
            ListsCmd::CollapseAll => self.collapse_all().await,
            ListsCmd::Move(conv, to) => self.move_item(&conv, &to).await,
            ListsCmd::RemoveFromSection(conv) => self.move_item(&conv, "").await,
            ListsCmd::Mute(conv) => self.set_mute(&conv, true, None).await,
            ListsCmd::MuteFor(conv, kind) => {
                let now = now_ms();
                let Some(until) = mute_until_for(&kind, now, &chrono::Local) else {
                    return Ok(());
                };
                self.set_mute(&conv, true, Some(until)).await?;
                self.banner(&format!(
                    "Chat muted until {}",
                    until_label(until, now, &chrono::Local)
                ));
                Ok(())
            }
            ListsCmd::Unmute(conv) => self.set_mute(&conv, false, None).await,
            ListsCmd::CopyLink(conv) => self.copy_text(&chat_link(&conv), "Chat link copied"),
            ListsCmd::Hide(conv) => self.hide_chat(&conv).await,
            ListsCmd::RemoveHistory(conv) => self.remove_history(&conv).await,
            ListsCmd::ManageApps(_) => {
                self.ui.banner(MANAGE_APPS_NOTE.into());
                Ok(())
            }
            ListsCmd::NotifyWhenAvailable(person, on) => self.set_watching(&person, on),
            ListsCmd::Option(name, on) => self.set_option(&name, on),
            ListsCmd::ChatSection(section, on) => self.set_chat_section(section, on).await,
            ListsCmd::FixedOpen(key, open) => self.set_fixed_open(&key, open).await,
            ListsCmd::PushLocalSections => self.push_local_sections().await,
            ListsCmd::Sort(id, by) => self.set_sort(&id, by),
            ListsCmd::ChannelMenu(id) => self.channel_menu(&id).await,
            ListsCmd::ChannelShow(id) => self.set_channel_shown(&id, true).await,
            ListsCmd::ChannelHide(id) => self.set_channel_shown(&id, false).await,
            ListsCmd::ChannelNotify(id, level) => self.set_channel_notify(&id, &level).await,
            ListsCmd::ChannelLink(id) => self.copy_channel_link(&id).await,
            ListsCmd::ChannelTeam(id) => {
                self.go_to_team(&id);
                Ok(())
            }
            ListsCmd::ChannelLeave(id) => self.leave_channel(&id).await,
            ListsCmd::ToggleHiddenChannels(team) => {
                self.toggle_hidden_channels(&team);
                Ok(())
            }
            ListsCmd::ToggleHiddenTeams => {
                self.toggle_hidden_teams();
                Ok(())
            }
        }
    }

    fn banner(&self, text: &str) {
        if !self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            self.ui.banner(text.to_string());
        }
    }

    fn copy_text(&self, text: &str, done: &str) -> anyhow::Result<()> {
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            self.ui.banner(done.to_string());
            return Ok(());
        }
        arboard::Clipboard::new()?.set_text(text.to_string())?;
        self.ui.banner(done.to_string());
        Ok(())
    }

    fn dirty_lists(&self) {
        self.mark(|d| {
            d.chats = true;
            d.teams = true;
        });
    }

    // ---- sections ----

    fn section_names(&self) -> Vec<String> {
        let st = self.lists.lock().unwrap();
        st.server
            .iter()
            .map(|s| s.name.clone())
            .chain(st.local.sections.iter().map(|(_, n)| n.clone()))
            .collect()
    }

    /// Whether changes to the sections are written to Teams (not in the demo).
    fn writes_to_teams(&self) -> bool {
        !self.offline.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// A section made here before sections were written to Teams (`Local::sections`).
    fn is_local_section(&self, id: &str) -> bool {
        self.lists
            .lock()
            .unwrap()
            .local
            .sections
            .iter()
            .any(|(i, _)| i == id)
    }

    /// A section Teams has not answered for yet: nothing can be done to it until it does.
    fn still_being_created(&self, id: &str) -> bool {
        if !id.starts_with(PENDING) {
            return false;
        }
        self.banner("That section is still being created. Try again in a moment.");
        true
    }

    /// Starts a change to the sections of the account: `apply` changes the list now, and the
    /// result is `Change`, which holds what is needed to take it back and the turn in the queue of
    /// writes. The caller takes its turn, writes, then calls `finish_change`.
    fn begin_change(&self, apply: impl FnOnce(&mut State)) -> Change {
        let mut st = self.lists.lock().unwrap();
        let mut snap = st.snapshot();
        apply(&mut st);
        st.epoch += 1;
        snap.epoch = st.epoch;
        st.folder_writes += 1;
        let turn = st.folder_turn.clone();
        drop(st);
        self.lists_save();
        self.dirty_lists();
        Change { snap, turn }
    }

    /// Ends a change to the sections with the answer of the write. When Teams took it, its
    /// sections are shown once no other write is waiting. When it did not, the list goes back to
    /// what it was, or, if another change was made meanwhile, to what Teams has once the queue is
    /// empty. The error is the reason, in words for a banner.
    async fn finish_change(
        self: &Arc<Self>,
        change: Change,
        wrote: teams_proto::error::Result<Folders>,
    ) -> Result<(), String> {
        // The state is touched in this block only: its guard must not live across the await.
        let (idle, reread) = {
            let mut st = self.lists.lock().unwrap();
            st.folder_writes -= 1;
            let idle = st.folder_writes == 0;
            match &wrote {
                Ok(_) => {
                    if idle {
                        st.reread = false;
                    }
                    (idle, false)
                }
                Err(_) => {
                    if !st.restore(change.snap) {
                        st.reread = true;
                    }
                    (idle, idle && std::mem::take(&mut st.reread))
                }
            }
        };
        match wrote {
            Ok(f) => {
                if idle {
                    self.lists_apply_folders(&f);
                    self.dirty_lists();
                }
                Ok(())
            }
            Err(err) => {
                self.lists_save();
                self.dirty_lists();
                if reread {
                    self.lists.lock().unwrap().last_refresh_ms = 0;
                    self.lists_refresh().await;
                }
                Err(why(&err))
            }
        }
    }

    /// One write of `op` in its turn, then `finish_change`.
    async fn write_change(self: &Arc<Self>, change: Change, op: FolderOp) -> Result<(), String> {
        let wrote = {
            let _turn = change.turn.clone().lock_owned().await;
            self.client.write_folders(&op).await
        };
        self.finish_change(change, wrote).await
    }

    /// The error of a refused change, for the banner.
    fn refused(what: &str, why: String) -> anyhow::Error {
        anyhow::anyhow!("Teams did not take {what}: {why}")
    }

    /// The star of a chat, which is local (`conversation.favorite`).
    fn set_star(&self, conv: &str, on: bool) -> anyhow::Result<()> {
        self.store.lock().unwrap().set_favorite(conv, on)?;
        Ok(())
    }

    fn star_of(&self, conv: &str) -> bool {
        self.store
            .lock()
            .unwrap()
            .conversation(conv)
            .ok()
            .flatten()
            .is_some_and(|c| c.favorite)
    }

    async fn new_section(
        self: &Arc<Self>,
        move_chat: Option<String>,
        name: &str,
    ) -> anyhow::Result<()> {
        let Some(name) = clean_name(name) else {
            self.banner("Give the section a name of up to 64 characters");
            return Ok(());
        };
        if self
            .section_names()
            .iter()
            .any(|n| n.eq_ignore_ascii_case(&name))
            || name.eq_ignore_ascii_case("favorites")
        {
            self.banner("A section with that name already exists");
            return Ok(());
        }
        if !self.writes_to_teams() {
            let id = format!("local-{}", now_ms());
            self.lists
                .lock()
                .unwrap()
                .local
                .sections
                .push((id.clone(), name));
            if let Some(conv) = move_chat {
                self.move_local(&conv, &id)?;
            } else {
                self.lists_save();
                self.dirty_lists();
            }
            return Ok(());
        }
        // Shown at once under a stand-in id; Teams' answer replaces it with the real one.
        let tmp = format!("{PENDING}{}", now_ms());
        let was_star = move_chat.as_deref().map(|c| self.star_of(c));
        let change = self.begin_change(|st| st.add_section(&tmp, &name, move_chat.as_deref()));
        if let Some(conv) = &move_chat {
            self.set_star(conv, false)?;
        }
        let wrote = {
            let _turn = change.turn.clone().lock_owned().await;
            self.create_section(&name, move_chat.as_deref()).await
        };
        match self.finish_change(change, wrote).await {
            Ok(()) => Ok(()),
            Err(why) => {
                if let (Some(conv), Some(true)) = (&move_chat, was_star) {
                    self.set_star(conv, true)?;
                    self.dirty_lists();
                }
                Err(Self::refused("the new section", why))
            }
        }
    }

    /// Creates the section in Teams and puts the chat in it, when there is one.
    async fn create_section(
        &self,
        name: &str,
        conv: Option<&str>,
    ) -> teams_proto::error::Result<Folders> {
        let f = self
            .client
            .write_folders(&FolderOp::Create {
                name: name.to_string(),
            })
            .await?;
        let Some(conv) = conv else {
            return Ok(f);
        };
        // The new one is the last section of that name (names are checked to be new).
        let id = f
            .user_sections()
            .filter(|s| s.name.eq_ignore_ascii_case(name))
            .last()
            .map(|s| s.id.clone())
            .ok_or_else(|| {
                teams_proto::error::Error::Protocol("the new section is not in the answer".into())
            })?;
        self.client
            .write_folders(&FolderOp::Place {
                conversation_id: conv.to_string(),
                folder_id: id,
            })
            .await
    }

    async fn rename_section(self: &Arc<Self>, id: &str, name: &str) -> anyhow::Result<()> {
        let Some(name) = clean_name(name) else {
            self.banner("Give the section a name of up to 64 characters");
            return Ok(());
        };
        if self.is_local_section(id) {
            {
                let mut st = self.lists.lock().unwrap();
                if let Some(s) = st.local.sections.iter_mut().find(|(i, _)| i == id) {
                    s.1 = name;
                }
            }
            self.lists_save();
            self.dirty_lists();
            return Ok(());
        }
        if !self.writes_to_teams() {
            self.banner("Sections made in Teams are renamed in Teams");
            return Ok(());
        }
        if self.still_being_created(id) {
            return Ok(());
        }
        let change = self.begin_change(|st| {
            if let Some(s) = st.server.iter_mut().find(|s| s.id == id) {
                s.name = name.clone();
            }
        });
        let op = FolderOp::Rename {
            id: id.to_string(),
            name,
        };
        self.write_change(change, op)
            .await
            .map_err(|why| Self::refused("the new name of the section", why))
    }

    async fn delete_section(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        if self.is_local_section(id) {
            {
                let mut st = self.lists.lock().unwrap();
                st.local.sections.retain(|(i, _)| i != id);
                // Its items go back to Chats and channels.
                st.local.assign.retain(|_, s| s != id);
                st.local.expanded.remove(id);
                st.local.sort.remove(id);
            }
            self.lists_save();
            self.dirty_lists();
            return Ok(());
        }
        if !self.writes_to_teams() {
            self.banner("Sections made in Teams are deleted in Teams");
            return Ok(());
        }
        if self.still_being_created(id) {
            return Ok(());
        }
        let change = self.begin_change(|st| st.remove_section(id));
        let op = FolderOp::Delete { id: id.to_string() };
        self.write_change(change, op)
            .await
            .map_err(|why| Self::refused("the deleted section", why))
    }

    async fn toggle_section(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        if self.is_local_section(id) || !self.writes_to_teams() {
            {
                let mut st = self.lists.lock().unwrap();
                let open = st.section_open(id);
                st.local.expanded.insert(id.to_string(), !open);
            }
            self.lists_save();
            self.mark(|d| d.chats = true);
            return Ok(());
        }
        if self.still_being_created(id) {
            return Ok(());
        }
        let open = self.lists.lock().unwrap().section_open(id);
        self.set_section_open(id, !open).await
    }

    /// Opens or closes a section of the account. Teams keeps it with the section; when Teams does
    /// not take it the section stays as the user set it, here, and the notice says so once.
    async fn set_section_open(self: &Arc<Self>, id: &str, open: bool) -> anyhow::Result<()> {
        let change = self.begin_change(|st| {
            // The user's choice made here is over; Teams' flag is the one.
            st.local.expanded.remove(id);
            if let Some(s) = st.server.iter_mut().find(|s| s.id == id) {
                s.expanded = open;
            }
        });
        let op = FolderOp::SetExpanded {
            id: id.to_string(),
            expanded: open,
        };
        match self.write_change(change, op).await {
            Ok(()) => Ok(()),
            Err(why) => {
                self.lists
                    .lock()
                    .unwrap()
                    .local
                    .expanded
                    .insert(id.to_string(), open);
                self.lists_save();
                self.mark(|d| d.chats = true);
                self.expand_refused(why)
            }
        }
    }

    /// Teams did not take an open or closed section. Said once per run: the section stays as set
    /// here, so it is not worth a notice at every click.
    fn expand_refused(&self, why: String) -> anyhow::Result<()> {
        tracing::warn!(%why, "Teams did not take that a section is open or closed");
        let first = !std::mem::replace(&mut self.lists.lock().unwrap().expand_warned, true);
        if first {
            return Err(anyhow::anyhow!(
                "Teams did not save that a section is open or closed ({why}). It stays as you set it here."
            ));
        }
        Ok(())
    }

    /// A fixed section of the list (Favorites, Chats, Meetings, Muted, Teams and channels) was
    /// opened or closed in the list. The list shows it already; Teams keeps it with the folder.
    async fn set_fixed_open(self: &Arc<Self>, key: &str, open: bool) -> anyhow::Result<()> {
        if !self.writes_to_teams() {
            return Ok(());
        }
        let Some(&(name, _)) = FIXED_SECTIONS.iter().find(|(k, _)| *k == key) else {
            return Ok(());
        };
        let (id, known) = match self.lists.lock().unwrap().fixed.get(name) {
            Some((id, known)) => (id.clone(), *known),
            // Not read from Teams yet: the list's own state is all there is.
            None => return Ok(()),
        };
        // What the list was told by a read of Teams comes back here as a change: nothing to write.
        if known == open {
            return Ok(());
        }
        let change = self.begin_change(|st| {
            if let Some(f) = st.fixed.get_mut(name) {
                f.1 = open;
            }
        });
        let op = FolderOp::SetExpanded { id, expanded: open };
        match self.write_change(change, op).await {
            Ok(()) => Ok(()),
            Err(why) => {
                if let Some(f) = self.lists.lock().unwrap().fixed.get_mut(name) {
                    f.1 = known;
                }
                self.expand_refused(why)
            }
        }
    }

    /// "Collapse all sections" (Alt+Q).
    async fn collapse_all(self: &Arc<Self>) -> anyhow::Result<()> {
        let to_write: Vec<String> = {
            let mut st = self.lists.lock().unwrap();
            let local_ids: Vec<String> = st.local.sections.iter().map(|(i, _)| i.clone()).collect();
            for id in local_ids {
                st.local.expanded.insert(id, false);
            }
            if self.writes_to_teams() {
                st.server
                    .iter()
                    .filter(|s| !s.id.starts_with(PENDING) && st.section_open(&s.id))
                    .map(|s| s.id.clone())
                    .collect()
            } else {
                let ids: Vec<String> = st.server.iter().map(|s| s.id.clone()).collect();
                for id in ids {
                    st.local.expanded.insert(id, false);
                }
                Vec::new()
            }
        };
        // The fixed sections follow the list's own state: each reports its change as `FixedOpen`.
        self.ui.fixed_sections_open(false);
        self.lists_save();
        self.mark(|d| d.chats = true);
        for id in to_write {
            self.set_section_open(&id, false).await?;
        }
        Ok(())
    }

    /// Moves an item: `to` is `favorites`, a section id, or `""` for "Remove from section".
    async fn move_item(self: &Arc<Self>, conv: &str, to: &str) -> anyhow::Result<()> {
        if !self.writes_to_teams() || (!to.is_empty() && self.is_local_section(to)) {
            return self.move_local(conv, to);
        }
        if self.still_being_created(to) {
            return Ok(());
        }
        let op = if to.is_empty() {
            FolderOp::Unplace {
                conversation_id: conv.to_string(),
            }
        } else {
            let folder_id = if to == FAVORITES {
                match self.lists.lock().unwrap().fav_id.clone() {
                    Some(id) => id,
                    None => {
                        self.banner("Your Favorites are not loaded from Teams yet");
                        return Ok(());
                    }
                }
            } else {
                to.to_string()
            };
            FolderOp::Place {
                conversation_id: conv.to_string(),
                folder_id,
            }
        };
        let was_star = self.star_of(conv);
        let change = self.begin_change(|st| {
            if to.is_empty() {
                st.take_out(conv);
            } else {
                st.put_in(conv, to);
            }
        });
        // The star is the local Favorites flag; it follows the move.
        self.set_star(conv, to == FAVORITES)?;
        match self.write_change(change, op).await {
            Ok(()) => Ok(()),
            Err(why) => {
                self.set_star(conv, was_star)?;
                self.dirty_lists();
                Err(Self::refused("the move", why))
            }
        }
    }

    /// A move kept on this computer: in the demo, and into a section made here.
    fn move_local(&self, conv: &str, to: &str) -> anyhow::Result<()> {
        {
            let st = self.store.lock().unwrap();
            // The star is the local Favorites flag; it follows the move.
            st.set_favorite(conv, to == FAVORITES)?;
        }
        {
            let mut st = self.lists.lock().unwrap();
            st.local.assign.insert(conv.to_string(), to.to_string());
        }
        self.lists_save();
        self.dirty_lists();
        Ok(())
    }

    /// The star of a chat in the list: Favorites in Teams. Teams has the chat in Favorites or not.
    pub(super) async fn toggle_favorite(self: &Arc<Self>, conv: &str) -> anyhow::Result<()> {
        self.lists_load();
        let fav = self.star_of(conv) || self.lists.lock().unwrap().server_favs.contains(conv);
        if !self.writes_to_teams() {
            self.set_star(conv, !fav)?;
            self.lists_clear_assign(conv);
            self.mark(|d| d.chats = true);
            return Ok(());
        }
        self.move_item(conv, if fav { "" } else { FAVORITES }).await
    }

    /// "Send to Teams": the sections made here before sections were written to Teams are made in
    /// Teams, with their chats, and then dropped here. A section Teams already has by that name
    /// takes the chats instead. What fails stays here and is tried again by the next press.
    async fn push_local_sections(self: &Arc<Self>) -> anyhow::Result<()> {
        if !self.writes_to_teams() {
            return Ok(());
        }
        let (sections, assign) = {
            let st = self.lists.lock().unwrap();
            (st.local.sections.clone(), st.local.assign.clone())
        };
        if sections.is_empty() {
            return Ok(());
        }
        let change = self.begin_change(|_| {});
        let wrote = {
            let _turn = change.turn.clone().lock_owned().await;
            self.push_local(&sections, &assign).await
        };
        let done = match &wrote {
            Ok((done, _)) => done.clone(),
            Err((done, _)) => done.clone(),
        };
        let wrote = wrote.map(|(_, f)| f).map_err(|(_, e)| e);
        let r = self.finish_change(change, wrote).await;
        // What was sent is no longer local.
        {
            let mut st = self.lists.lock().unwrap();
            st.local.sections.retain(|(i, _)| !done.contains(i));
            st.local.assign.retain(|_, s| !done.contains(s));
            st.local.expanded.retain(|i, _| !done.contains(i));
            st.local.sort.retain(|i, _| !done.contains(i));
        }
        self.lists_save();
        self.dirty_lists();
        match r {
            Ok(()) => {
                self.banner(&format!("Sent {} to Teams", plural_sections(done.len())));
                Ok(())
            }
            Err(why) => Err(Self::refused("the sections made here", why)),
        }
    }

    /// Makes each local section in Teams and puts its chats in it. Returns the ids that are done
    /// with what Teams has afterwards, or the ids done so far with the error.
    async fn push_local(
        &self,
        sections: &[(String, String)],
        assign: &HashMap<String, String>,
    ) -> PushResult {
        let mut done = Vec::new();
        let mut last = Folders::default();
        for (local_id, name) in sections {
            let step = async {
                let mut f = self.client.conversation_folders().await?;
                let found = |f: &Folders| {
                    f.user_sections()
                        .find(|s| s.name.eq_ignore_ascii_case(name))
                        .map(|s| s.id.clone())
                };
                let id = match found(&f) {
                    Some(id) => id,
                    None => {
                        f = self
                            .client
                            .write_folders(&FolderOp::Create { name: name.clone() })
                            .await?;
                        found(&f).ok_or_else(|| {
                            teams_proto::error::Error::Protocol(
                                "the new section is not in the answer".into(),
                            )
                        })?
                    }
                };
                let mut chats: Vec<&String> = assign
                    .iter()
                    .filter(|(_, s)| *s == local_id)
                    .map(|(c, _)| c)
                    .collect();
                chats.sort();
                for conv in chats {
                    f = self
                        .client
                        .write_folders(&FolderOp::Place {
                            conversation_id: conv.clone(),
                            folder_id: id.clone(),
                        })
                        .await?;
                }
                Ok::<_, teams_proto::error::Error>(f)
            };
            match step.await {
                Ok(f) => {
                    last = f;
                    done.push(local_id.clone());
                }
                Err(e) => return Err((done, e)),
            }
        }
        Ok((done, last))
    }

    /// Settles the moves made here before moves were written to Teams (`Local::assign`) with the
    /// account, once after each read of its sections: a chat the account has in a section or in
    /// Favorites stays there, and a move of a chat it has nowhere is sent. A move Teams refuses
    /// stays here and is tried again after the next read.
    pub(super) async fn lists_settle(self: &Arc<Self>) {
        self.settle_with(|op| {
            let client = self.client.clone();
            async move { client.write_folders(&op).await }
        })
        .await;
    }

    /// [`Engine::lists_settle`] with `write` doing one change in Teams.
    async fn settle_with<F, W>(self: &Arc<Self>, write: F)
    where
        F: Fn(FolderOp) -> W,
        W: Future<Output = teams_proto::error::Result<Folders>>,
    {
        if !self.writes_to_teams() {
            return;
        }
        self.lists_load();
        let (dropped, to_send) = {
            // The store's lock first, as everywhere both are held: the star changes with the move.
            let store = self.store.lock().unwrap();
            let mut st = self.lists.lock().unwrap();
            // While a change of the user is on its way the list is ahead of the account: later.
            if st.folder_writes > 0 || !std::mem::take(&mut st.settle_due) {
                return;
            }
            let mut moves: Vec<(String, String)> = st.local.assign.clone().into_iter().collect();
            moves.sort();
            let all = moves.len();
            moves.retain(|(conv, to)| match st.leftover(conv, to) {
                Leftover::Drop => {
                    st.local.assign.remove(conv);
                    keep_star(&store, conv, st.server_favs.contains(conv));
                    false
                }
                Leftover::Keep => false,
                Leftover::Send(_) => true,
            });
            (st.local.assign.len() < all, moves)
        };
        if dropped {
            self.lists_save();
            self.dirty_lists();
        }
        let mut reread = false;
        for (conv, to) in to_send {
            let turn = self.lists.lock().unwrap().folder_turn.clone();
            let _turn = turn.lock_owned().await;
            let op = {
                let mut st = self.lists.lock().unwrap();
                // Moved by the user while this waited: that move is the one that counts.
                if st.local.assign.get(&conv) != Some(&to) {
                    continue;
                }
                let Leftover::Send(folder_id) = st.leftover(&conv, &to) else {
                    continue;
                };
                st.folder_writes += 1;
                FolderOp::Place {
                    conversation_id: conv.clone(),
                    folder_id,
                }
            };
            let ids = op.short_ids();
            let wrote = write(op).await;
            let idle = {
                let store = self.store.lock().unwrap();
                let mut st = self.lists.lock().unwrap();
                st.folder_writes -= 1;
                let idle = st.folder_writes == 0;
                if wrote.is_ok() && st.local.assign.get(&conv) == Some(&to) {
                    st.put_in(&conv, &to);
                    keep_star(&store, &conv, to == FAVORITES);
                }
                if idle {
                    // The read-back of this write is that read; without one it is made below.
                    reread = std::mem::take(&mut st.reread) && wrote.is_err();
                }
                idle
            };
            match wrote {
                Ok(f) => {
                    if idle {
                        self.lists_apply_folders(&f);
                    }
                    self.lists_save();
                    self.dirty_lists();
                }
                Err(err) => tracing::warn!(
                    %ids,
                    why = %why(&err),
                    "an earlier move did not reach Teams: kept here until the next read"
                ),
            }
        }
        if reread {
            self.lists.lock().unwrap().last_refresh_ms = 0;
            self.lists_refresh().await;
        }
    }

    /// The star toggled: a move made here would hide the change, so it is dropped.
    pub(super) fn lists_clear_assign(&self, conv: &str) {
        self.lists_load();
        let removed = self
            .lists
            .lock()
            .unwrap()
            .local
            .assign
            .remove(conv)
            .is_some();
        if removed {
            self.lists_save();
        }
    }

    // ---- chat item menu ----

    /// Turns the Teams mute of a chat on or off. `until` is when a mute ends (`None`: it lasts
    /// until the user turns it off); it is kept here, as Teams has no end time.
    async fn set_mute(
        self: &Arc<Self>,
        conv: &str,
        muted: bool,
        until: Option<i64>,
    ) -> anyhow::Result<()> {
        let until = until.filter(|_| muted);
        let (was, was_until) = {
            let mut st = self.lists.lock().unwrap();
            let was = st.muted.contains(conv);
            let was_until = st.local.mute_until.get(conv).copied();
            if muted {
                st.muted.insert(conv.to_string());
            } else {
                st.muted.remove(conv);
            }
            match until {
                Some(t) => st.local.mute_until.insert(conv.to_string(), t),
                None => st.local.mute_until.remove(conv),
            };
            (was, was_until)
        };
        if was_until != until {
            self.lists_save();
        }
        // The chat header's "More chat options" shows Mute or Unmute too.
        self.mark(|d| {
            d.chats = true;
            d.header = true;
        });
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(());
        }
        if let Err(err) = self.client.set_muted(conv, muted).await {
            // The account refused: put the old state back.
            let mut st = self.lists.lock().unwrap();
            if was {
                st.muted.insert(conv.to_string());
            } else {
                st.muted.remove(conv);
            }
            match was_until {
                Some(t) => st.local.mute_until.insert(conv.to_string(), t),
                None => st.local.mute_until.remove(conv),
            };
            drop(st);
            if was_until != until {
                self.lists_save();
            }
            self.mark(|d| {
                d.chats = true;
                d.header = true;
            });
            return Err(err.into());
        }
        Ok(())
    }

    /// Unmutes the chats whose timed mute has ended at `now`, the way the user's Unmute does. One
    /// the account refuses keeps its end time and is tried again at the next tick.
    pub(super) async fn lists_expire_mutes(self: &Arc<Self>, now: i64) {
        self.lists_load();
        let ended = expired_mutes(&self.lists.lock().unwrap().local.mute_until, now);
        for conv in ended {
            if let Err(err) = self.set_mute(&conv, false, None).await {
                tracing::warn!(%err, "unmuting a chat whose timed mute ended failed");
            }
        }
    }

    /// Looks at the timed mutes now (those that ended while the app was closed) and then on a
    /// timer. Not while offline: the account's mute could not be turned off.
    pub(super) fn start_mute_expiry(self: &Arc<Self>) {
        let e = self.clone();
        tokio::spawn(async move {
            loop {
                if !e.offline.load(std::sync::atomic::Ordering::Relaxed) {
                    e.lists_expire_mutes(now_ms()).await;
                }
                tokio::time::sleep(MUTE_TICK_EVERY).await;
            }
        });
    }

    async fn hide_chat(self: &Arc<Self>, conv: &str) -> anyhow::Result<()> {
        let at = now_ms();
        self.lists
            .lock()
            .unwrap()
            .local
            .hidden
            .insert(conv.to_string(), at);
        self.lists_save();
        self.mark(|d| d.chats = true);
        // "Chat hidden" with an Undo; the chat comes back with its next message anyway.
        self.offer_undo(
            super::undo::Undo::Hide {
                conv: conv.to_string(),
            },
            "Chat hidden",
        );
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(());
        }
        // Best effort: Teams hides the chat for this account too.
        if let Err(err) = self.client.set_hidden(conv, true).await {
            tracing::warn!(%err, "hiding the chat in Teams failed");
        }
        Ok(())
    }

    /// Undo of "Hide chat": the chat is in the list again, here and (best effort) in Teams, where
    /// both times that hiding wrote are cleared.
    pub(super) async fn show_chat_again(self: &Arc<Self>, conv: &str) {
        self.lists.lock().unwrap().local.hidden.remove(conv);
        self.lists_save();
        self.mark(|d| d.chats = true);
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        if let Err(err) = self.client.set_hidden(conv, false).await {
            tracing::warn!(%err, "showing the chat in Teams again failed");
        }
    }

    /// "Remove chat history" (chat header, "More chat options"): Teams clears the history up to
    /// now for this user only. Here the cached messages and draft go, and the chat leaves the
    /// list until a newer message arrives. The account is written first; when it refuses,
    /// nothing changes here.
    async fn remove_history(self: &Arc<Self>, conv: &str) -> anyhow::Result<()> {
        let at = now_ms();
        if !self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            self.client.clear_history(conv, at).await?;
        }
        self.store.lock().unwrap().delete_conversation(conv)?;
        self.lists
            .lock()
            .unwrap()
            .local
            .hidden
            .insert(conv.to_string(), at);
        self.lists_save();
        let was_open = {
            let mut v = self.view.lock().unwrap();
            let open = v.current.as_deref() == Some(conv);
            if open {
                v.current = None;
                v.thread_root = None;
            }
            open
        };
        self.mark(|d| {
            d.chats = true;
            d.header = true;
            d.messages = true;
        });
        if was_open {
            self.banner("Chat history removed");
        }
        Ok(())
    }

    // ---- filters and options ----

    /// The previews and times options (tests of the command order).
    #[cfg(test)]
    pub(super) fn list_options_for_test(&self) -> (bool, bool) {
        let st = self.lists.lock().unwrap();
        (st.local.opts.previews, st.local.opts.times)
    }

    fn set_option(&self, name: &str, on: bool) -> anyhow::Result<()> {
        let opts = {
            let mut st = self.lists.lock().unwrap();
            match name {
                "previews" => st.local.opts.previews = on,
                "times" => st.local.opts.times = on,
                "combined" => st.local.opts.combined = on,
                "compact" => st.local.opts.compact = on,
                _ => return Ok(()),
            }
            st.local.opts
        };
        self.lists_save();
        self.ui.list_options(opts);
        self.mark(|d| d.chats = true);
        Ok(())
    }

    /// "Sort by" in a section's menu. Saved here; the account has no such setting.
    fn set_sort(&self, id: &str, by: SortBy) -> anyhow::Result<()> {
        if id.is_empty() {
            return Ok(());
        }
        {
            let mut st = self.lists.lock().unwrap();
            if by == SortBy::Recent {
                st.local.sort.remove(id);
            } else {
                st.local.sort.insert(id.to_string(), by);
            }
        }
        self.lists_save();
        self.mark(|d| d.chats = true);
        Ok(())
    }

    // ---- channel menu ----

    pub(super) fn channel_info(&self, id: &str) -> Option<ChannelInfo> {
        self.lists.lock().unwrap().channels.get(id).cloned()
    }

    /// A channel got a new name: the list the next sync reads names from has it too.
    pub(super) fn lists_channel_renamed(&self, id: &str, name: &str) {
        if let Some(c) = self.lists.lock().unwrap().channels.get_mut(id) {
            c.name = name.to_owned();
        }
    }

    fn push_channel_menu(&self, id: &str) {
        let (info, level) = {
            let st = self.lists.lock().unwrap();
            let info = st.channels.get(id).cloned();
            let level = info
                .as_ref()
                .and_then(|c| c.notify)
                .map_or("feed", level_name);
            (info, level)
        };
        self.ui.channel_menu(ChannelMenuData {
            level,
            private: info
                .as_ref()
                .is_some_and(|c| c.kind == ChannelKind::Private),
            hidden: info.as_ref().is_some_and(|c| !c.shown),
            pinned: self.pinned_ids().iter().any(|p| p == id),
        });
    }

    async fn channel_menu(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        self.push_channel_menu(id);
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(());
        }
        // The notification level is read when the menu opens.
        if let Ok(n) = self.client.channel_notifications(id).await {
            if let Some(c) = self.lists.lock().unwrap().channels.get_mut(id) {
                c.notify = Some(n.level);
            }
            self.push_channel_menu(id);
        }
        Ok(())
    }

    /// Records that a channel is shown or hidden in the list state and on the management page,
    /// which both feed the Teams view's hidden channels.
    pub(super) fn note_channel_shown(&self, id: &str, shown: bool) {
        if let Some(c) = self.lists.lock().unwrap().channels.get_mut(id) {
            c.shown = shown;
        }
        self.manage_note_channel_shown(id, shown);
    }

    async fn set_channel_shown(self: &Arc<Self>, id: &str, shown: bool) -> anyhow::Result<()> {
        let Some(info) = self.channel_info(id) else {
            self.banner("That channel is not in your team list");
            return Ok(());
        };
        self.note_channel_shown(id, shown);
        self.dirty_lists();
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(());
        }
        let r = ChannelRef {
            id: id.to_string(),
            kind: info.kind,
        };
        if let Err(err) = self.client.set_channel_shown(&r, info.general, shown).await {
            self.note_channel_shown(id, !shown);
            self.dirty_lists();
            return Err(err.into());
        }
        Ok(())
    }

    async fn set_channel_notify(self: &Arc<Self>, id: &str, level: &str) -> anyhow::Result<()> {
        let Some(l) = notify_level(level) else {
            return Ok(());
        };
        // Shown at once, so the menu opened right after has it; put back when the service
        // refuses, unless another choice came meanwhile.
        let before = self
            .lists
            .lock()
            .unwrap()
            .channels
            .get_mut(id)
            .and_then(|c| c.notify.replace(l));
        self.push_channel_menu(id);
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(());
        }
        let answer = self
            .client
            .set_channel_notifications(
                id,
                ChannelNotify {
                    level: l,
                    include_replies: false,
                },
            )
            .await;
        if let Err(err) = answer {
            if let Some(c) = self.lists.lock().unwrap().channels.get_mut(id)
                && c.notify == Some(l)
            {
                c.notify = before;
            }
            self.push_channel_menu(id);
            return Err(err.into());
        }
        Ok(())
    }

    async fn copy_channel_link(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        let info = self.channel_info(id);
        let (name, group) = info
            .map(|c| (c.name, c.group_id))
            .unwrap_or_else(|| (String::new(), String::new()));
        let tenant = if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            String::new()
        } else {
            self.client.tenant_id().await.unwrap_or_default()
        };
        self.copy_text(
            &channel_link(id, &name, &group, &tenant),
            "Channel link copied",
        )
    }

    /// The Teams view's "N hidden channels" row of a team opens or closes.
    pub(super) fn toggle_hidden_channels(&self, team: &str) {
        let mut v = self.view.lock().unwrap();
        if !v.hidden_channels_open.remove(team) {
            v.hidden_channels_open.insert(team.to_string());
        }
        drop(v);
        self.mark(|d| d.teams = true);
    }

    /// The Teams view's "Hidden teams" group opens or closes.
    pub(super) fn toggle_hidden_teams(&self) {
        let mut v = self.view.lock().unwrap();
        v.hidden_teams_open = !v.hidden_teams_open;
        drop(v);
        self.mark(|d| d.teams = true);
    }

    /// "Go to team": the Teams view with the channel's team open.
    fn go_to_team(&self, channel_id: &str) {
        let team = self.channel_info(channel_id).map(|c| c.team_id);
        if let Some(t) = team {
            self.view.lock().unwrap().collapsed_teams.remove(&t);
        }
        self.mark(|d| d.teams = true);
        self.ui.show_view("teams");
    }

    /// Leaves a private channel (the confirmation was answered in the UI).
    async fn leave_channel(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        let Some(info) = self
            .channel_info(id)
            .filter(|c| c.kind == ChannelKind::Private)
        else {
            self.banner("Only private channels can be left from here");
            return Ok(());
        };
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(());
        }
        let team = teams_proto::teams::TeamRef {
            thread_id: info.team_id.clone(),
            group_id: info.group_id.clone(),
        };
        let r = ChannelRef {
            id: id.to_string(),
            kind: info.kind,
        };
        // Off the list at once (a second Leave or the channel menu finds it gone); back when the
        // service refuses. The chat's messages are deleted only once the service agreed.
        let kept = self.lists.lock().unwrap().channels.remove(id);
        self.dirty_lists();
        if let Err(err) = self
            .client
            .remove_private_channel_member(&team, &r, &self.me)
            .await
        {
            if let Some(c) = kept {
                self.lists
                    .lock()
                    .unwrap()
                    .channels
                    .insert(id.to_string(), c);
            }
            self.dirty_lists();
            return Err(err.into());
        }
        self.store.lock().unwrap().delete_conversation(id)?;
        self.dirty_lists();
        self.banner("You left the channel");
        Ok(())
    }

    // ---- tests ----

    #[cfg(test)]
    pub(crate) fn test_lists(&self) -> (Local, Vec<ServerSection>) {
        let st = self.lists.lock().unwrap();
        (st.local.clone(), st.server.clone())
    }

    #[cfg(test)]
    pub(crate) fn test_set_folders(&self, f: &Folders) {
        self.lists_apply_folders(f);
    }

    /// The people to notify when available as saved in the store (what the next start reads).
    #[cfg(test)]
    pub(crate) fn test_saved_watchers(&self) -> Vec<String> {
        let saved = self.store.lock().unwrap().get_kv(KV_KEY).ok().flatten();
        saved
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .map(|v| Local::from_json(&v).watched.into_iter().collect())
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn test_set_teams(&self, teams: &[TeamEntry]) {
        self.lists_apply_teams(teams);
        self.mark(|d| d.teams = true);
    }

    #[cfg(test)]
    pub(crate) fn test_touch_conversation(&self, id: &str, ms: i64) {
        self.store
            .lock()
            .unwrap()
            .touch_conversation(id, ms, "new message", true)
            .unwrap();
        self.mark(|d| d.chats = true);
    }

    #[cfg(test)]
    pub(crate) fn test_silenced(&self, id: &str) -> bool {
        self.lists_silenced(id)
    }

    /// The chat is muted (the header's menu offers Unmute).
    pub(super) fn is_muted(&self, id: &str) -> bool {
        self.lists.lock().unwrap().muted.contains(id)
    }

    #[cfg(test)]
    pub(crate) fn test_is_muted(&self, id: &str) -> bool {
        self.is_muted(id)
    }

    #[cfg(test)]
    pub(crate) fn test_mute_until(&self, id: &str) -> Option<i64> {
        self.lists.lock().unwrap().local.mute_until.get(id).copied()
    }

    #[cfg(test)]
    pub(crate) fn test_expire_mutes(self: &Arc<Self>, now: i64) {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(self.lists_expire_mutes(now));
    }

    #[cfg(test)]
    pub(crate) fn test_is_hidden(&self, id: &str) -> bool {
        self.lists.lock().unwrap().local.hidden.contains_key(id)
    }

    #[cfg(test)]
    pub(crate) fn test_channel_shown(&self, id: &str) -> Option<bool> {
        self.channel_info(id).map(|c| c.shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overlay() -> Overlay {
        let mut local = Local::default();
        local.sections.push(("local-1".into(), "Ops".into()));
        let mut server_of = HashMap::new();
        server_of.insert("c-server".to_string(), "srv-1".to_string());
        server_of.insert("c-both".to_string(), "srv-1".to_string());
        Overlay {
            local,
            server_of,
            server_favs: ["c-fav".to_string()].into(),
            muted: HashSet::new(),
            switches: ChatSectionSettings::default(),
            hidden_channels: ["chan-hidden".to_string()].into(),
            unknown_sections: HashSet::new(),
        }
    }

    fn both_on(_: ChatSection) -> bool {
        true
    }

    fn only_meeting(s: ChatSection) -> bool {
        s == ChatSection::Meeting
    }

    fn state_with(sections: &[(&str, &[&str])], favs: &[&str]) -> State {
        State {
            server: sections
                .iter()
                .map(|(id, items)| ServerSection {
                    id: (*id).into(),
                    name: format!("name-{id}"),
                    expanded: true,
                    items: items.iter().map(|i| (*i).to_string()).collect(),
                })
                .collect(),
            server_favs: favs.iter().map(|f| (*f).to_string()).collect(),
            ..State::default()
        }
    }

    #[test]
    fn an_item_is_in_one_section_at_a_time() {
        let mut st = state_with(&[("a", &["x", "y"]), ("b", &[])], &["f"]);
        st.local.assign.insert("x".into(), "local-1".into());
        st.put_in("x", "b");
        assert_eq!(st.server[0].items, ["y"]);
        assert_eq!(st.server[1].items, ["x"]);
        assert!(
            !st.local.assign.contains_key("x"),
            "what Teams says is shown, not an older move made here"
        );
        st.put_in("x", FAVORITES);
        assert!(st.server[1].items.is_empty());
        assert!(st.server_favs.contains("x") && st.server_favs.contains("f"));
        st.take_out("f");
        assert!(!st.server_favs.contains("f"));
    }

    #[test]
    fn a_new_section_takes_the_chat_out_of_where_it_was_and_a_removed_one_drops_its_state() {
        let mut st = state_with(&[("a", &["x"])], &[]);
        st.add_section("pending-1", "Later", Some("x"));
        assert!(st.server[0].items.is_empty());
        assert_eq!(st.server[1].items, ["x"]);
        st.local.sort.insert("pending-1".into(), SortBy::Alpha);
        st.local.expanded.insert("pending-1".into(), false);
        st.local.assign.insert("z".into(), "pending-1".into());
        st.remove_section("pending-1");
        assert_eq!(st.server.len(), 1);
        assert!(st.local.sort.is_empty() && st.local.expanded.is_empty());
        assert!(st.local.assign.is_empty());
    }

    #[test]
    fn a_refused_change_is_undone_unless_another_was_made_since() {
        let mut st = state_with(&[("a", &["x"]), ("b", &[])], &[]);
        let mut snap = st.snapshot();
        st.put_in("x", "b");
        st.epoch += 1;
        snap.epoch = st.epoch;
        assert!(st.restore(snap), "nothing else changed: put back");
        assert_eq!(st.server[0].items, ["x"]);

        let mut first = st.snapshot();
        st.put_in("x", "b");
        st.epoch += 1;
        first.epoch = st.epoch;
        // A second change while the first is still being written.
        st.add_section("pending-2", "N", None);
        st.epoch += 1;
        assert!(!st.restore(first), "a rollback would undo the second too");
        assert_eq!(st.server.len(), 3);
    }

    #[test]
    fn a_section_is_open_by_what_the_user_set_here_then_what_teams_has() {
        let mut st = state_with(&[("a", &[])], &[]);
        assert!(st.section_open("a"));
        st.server[0].expanded = false;
        assert!(!st.section_open("a"));
        st.local.expanded.insert("a".into(), true);
        assert!(st.section_open("a"));
        assert!(st.section_open("unknown"));
    }

    #[test]
    fn the_fixed_sections_are_found_by_their_teams_folder_type() {
        use teams_proto::sections::parse_folders;
        let f = parse_folders(&json!({
            "folderHierarchyVersion": 1,
            "conversationFolders": [
                {"id": "fav", "folderType": "Favorites", "isExpanded": false},
                {"id": "rc", "folderType": "RecentChats", "isExpanded": true},
                {"id": "mu", "folderType": "MutedChats", "isExpanded": false},
                {"id": "u", "name": "Mine", "folderType": "UserCreated"}
            ]
        }));
        let fixed = State::fixed_from(&f);
        assert_eq!(fixed.get("favorites"), Some(&("fav".to_string(), false)));
        assert_eq!(fixed.get("chats"), Some(&("rc".to_string(), true)));
        assert_eq!(fixed.get("muted"), Some(&("mu".to_string(), false)));
        assert!(!fixed.contains_key("meetings") && !fixed.contains_key("channels"));
    }

    #[test]
    fn the_new_commands_parse() {
        assert_eq!(
            ListsCmd::parse("fixed-open", "muted\ton"),
            Some(ListsCmd::FixedOpen("muted".into(), true))
        );
        assert_eq!(
            ListsCmd::parse("fixed-open", "chats\toff"),
            Some(ListsCmd::FixedOpen("chats".into(), false))
        );
        assert_eq!(
            ListsCmd::parse("push-local-sections", ""),
            Some(ListsCmd::PushLocalSections)
        );
    }

    #[test]
    fn a_section_count_reads_in_words() {
        assert_eq!(plural_sections(1), "1 section");
        assert_eq!(plural_sections(3), "3 sections");
    }

    #[test]
    fn a_muted_chat_goes_to_the_muted_section_only_when_it_is_on() {
        let muted = |on: fn(ChatSection) -> bool| {
            fixed_section(ConvKind::Group, false, true, false, true, on)
        };
        assert_eq!(muted(both_on), "muted");
        assert_eq!(muted(only_meeting), "chats");
        // An unmuted chat stays among the chats.
        assert_eq!(
            fixed_section(ConvKind::OneOnOne, false, false, false, true, both_on),
            "chats"
        );
    }

    #[test]
    fn muted_is_where_a_muted_meeting_chat_goes_and_meetings_take_the_rest() {
        let meeting = |muted: bool, on: fn(ChatSection) -> bool| {
            fixed_section(ConvKind::Meeting, false, muted, false, true, on)
        };
        assert_eq!(meeting(true, both_on), "muted");
        assert_eq!(meeting(false, both_on), "meetings");
        // Muted section off: a muted meeting chat is still a meeting chat.
        assert_eq!(meeting(true, only_meeting), "meetings");
        // Meeting section off: it is a plain chat, muted or not.
        assert_eq!(meeting(false, |s| s == ChatSection::Muted), "chats");
        assert_eq!(meeting(true, |_| false), "chats");
    }

    #[test]
    fn favorites_and_channels_never_go_to_muted_or_meetings() {
        assert_eq!(
            fixed_section(ConvKind::Group, true, true, false, true, both_on),
            "favorites"
        );
        assert_eq!(
            fixed_section(ConvKind::Meeting, true, false, false, true, both_on),
            "favorites"
        );
        assert_eq!(
            fixed_section(ConvKind::Channel, false, true, false, true, both_on),
            "channels"
        );
        // Chats and channels together: a channel is a plain chat row.
        assert_eq!(
            fixed_section(ConvKind::Channel, false, true, true, true, both_on),
            "chats"
        );
    }

    #[test]
    fn a_filter_or_a_search_keeps_every_chat_among_the_chats() {
        for kind in [ConvKind::Group, ConvKind::Meeting, ConvKind::OneOnOne] {
            assert_eq!(
                fixed_section(kind, false, true, false, false, both_on),
                "chats"
            );
        }
    }

    #[test]
    fn the_section_switches_start_as_ironteams_drew_the_list_before_and_follow_the_account() {
        let none = Overlay {
            switches: ChatSectionSettings::default(),
            ..overlay()
        };
        assert!(!none.section_on(ChatSection::Muted));
        assert!(none.section_on(ChatSection::Meeting));
        let set = Overlay {
            switches: ChatSectionSettings {
                muted: Some(true),
                meeting: Some(false),
            },
            ..overlay()
        };
        assert!(set.section_on(ChatSection::Muted));
        assert!(!set.section_on(ChatSection::Meeting));
    }

    #[test]
    fn the_saved_switches_keep_a_key_the_account_does_not_have_unset() {
        for s in [
            ChatSectionSettings::default(),
            ChatSectionSettings {
                muted: Some(true),
                meeting: None,
            },
            ChatSectionSettings {
                muted: Some(false),
                meeting: Some(true),
            },
        ] {
            assert_eq!(switches_from_json(&switches_to_json(&s)), s);
        }
        assert_eq!(
            switches_from_json(&json!({"muted": "yes"})),
            ChatSectionSettings::default()
        );
    }

    #[test]
    fn parses_the_section_switch_command() {
        assert_eq!(
            ListsCmd::parse("chat-section", "muted\ton"),
            Some(ListsCmd::ChatSection(ChatSection::Muted, true))
        );
        assert_eq!(
            ListsCmd::parse("chat-section", "meeting\toff"),
            Some(ListsCmd::ChatSection(ChatSection::Meeting, false))
        );
        assert_eq!(ListsCmd::parse("chat-section", "sideways\ton"), None);
    }

    #[test]
    fn parses_manage_apps() {
        assert_eq!(
            ListsCmd::parse("manage-apps", "19:x"),
            Some(ListsCmd::ManageApps("19:x".into()))
        );
    }

    #[test]
    fn parses_notify_when_available_on_and_off() {
        assert_eq!(
            ListsCmd::parse("notify-available", "8:orgid:a"),
            Some(ListsCmd::NotifyWhenAvailable("8:orgid:a".into(), true))
        );
        assert_eq!(
            ListsCmd::parse("notify-available-off", "8:orgid:a"),
            Some(ListsCmd::NotifyWhenAvailable("8:orgid:a".into(), false))
        );
    }

    #[test]
    fn the_people_to_notify_survive_a_round_trip_and_an_old_save_has_none() {
        let mut l = Local::default();
        l.watched.insert("8:orgid:b".into());
        l.watched.insert("8:orgid:a".into());
        let back = Local::from_json(&l.to_json());
        assert_eq!(
            back.watched.iter().collect::<Vec<_>>(),
            ["8:orgid:a", "8:orgid:b"]
        );
        // A list saved before the feature existed has no such key.
        assert!(
            Local::from_json(&json!({"sections": []}))
                .watched
                .is_empty()
        );
        let mut o = overlay();
        assert!(!o.is_watching("8:orgid:a"));
        o.local.watched.insert("8:orgid:a".into());
        assert!(o.is_watching("8:orgid:a"));
    }

    #[test]
    fn parses_remove_history() {
        assert_eq!(
            ListsCmd::parse("remove-history", "19:x"),
            Some(ListsCmd::RemoveHistory("19:x".into()))
        );
    }

    #[test]
    fn parses_commands_with_one_or_two_arguments() {
        assert_eq!(
            ListsCmd::parse("new-section", "19:x\tOps"),
            Some(ListsCmd::NewSection {
                move_chat: Some("19:x".into()),
                name: "Ops".into()
            })
        );
        assert_eq!(
            ListsCmd::parse("new-section", "\tOps"),
            Some(ListsCmd::NewSection {
                move_chat: None,
                name: "Ops".into()
            })
        );
        assert_eq!(
            ListsCmd::parse("move", "19:x\tlocal-1"),
            Some(ListsCmd::Move("19:x".into(), "local-1".into()))
        );
        assert_eq!(
            ListsCmd::parse("option", "previews\toff"),
            Some(ListsCmd::Option("previews".into(), false))
        );
        assert_eq!(ListsCmd::parse("nope", ""), None);
    }

    #[test]
    fn local_state_survives_a_round_trip() {
        let mut l = Local::default();
        l.sections.push(("local-1".into(), "Ops".into()));
        l.assign.insert("c1".into(), "local-1".into());
        l.assign.insert("c2".into(), "".into());
        l.expanded.insert("local-1".into(), false);
        l.hidden.insert("c3".into(), 99);
        l.opts.previews = false;
        l.opts.combined = true;
        l.opts.compact = true;
        l.sort.insert("chats".into(), SortBy::Alpha);
        l.sort.insert("local-1".into(), SortBy::Unread);
        assert_eq!(Local::from_json(&l.to_json()), l);
        // Garbage or an empty value gives the defaults.
        assert_eq!(Local::from_json(&json!({})), Local::default());
        assert!(Local::default().opts.previews && Local::default().opts.times);
    }

    #[test]
    fn compact_rows_are_off_by_default_and_an_old_save_without_them_loads() {
        assert!(!Local::default().opts.compact);
        let old = json!({"opts": {"previews": false, "times": true, "combined": false}});
        assert!(!Local::from_json(&old).opts.compact);
        let on = json!({"opts": {"compact": true}});
        assert!(Local::from_json(&on).opts.compact);
        // A value of the wrong type reads as the default.
        assert!(
            !Local::from_json(&json!({"opts": {"compact": "yes"}}))
                .opts
                .compact
        );
    }

    fn utc() -> chrono::FixedOffset {
        chrono::FixedOffset::east_opt(0).unwrap()
    }

    fn at(tz: &chrono::FixedOffset, d: u32, h: u32, m: u32) -> i64 {
        tz.with_ymd_and_hms(2026, 11, d, h, m, 0)
            .unwrap()
            .timestamp_millis()
    }

    #[test]
    fn parses_a_timed_mute() {
        assert_eq!(
            ListsCmd::parse("mute-for", "c\t8h"),
            Some(ListsCmd::MuteFor("c".into(), "8h".into()))
        );
    }

    #[test]
    fn mute_durations_count_from_now_and_tomorrow_is_eight_the_next_local_day() {
        let tz = utc();
        let now = at(&tz, 20, 10, 0);
        assert_eq!(mute_until_for("1h", now, &tz), Some(now + 3_600_000));
        assert_eq!(mute_until_for("8h", now, &tz), Some(now + 8 * 3_600_000));
        assert_eq!(mute_until_for("week", now, &tz), Some(at(&tz, 27, 10, 0)));
        assert_eq!(
            mute_until_for("tomorrow", now, &tz),
            Some(at(&tz, 21, 8, 0))
        );
        // Late in the evening, tomorrow is still the next calendar day, in the local zone.
        let tz = chrono::FixedOffset::east_opt(2 * 3600).unwrap();
        assert_eq!(
            mute_until_for("tomorrow", at(&tz, 20, 23, 50), &tz),
            Some(at(&tz, 21, 8, 0))
        );
        // Just after midnight it is not "later this morning" but the next day.
        assert_eq!(
            mute_until_for("tomorrow", at(&tz, 21, 0, 10), &tz),
            Some(at(&tz, 22, 8, 0))
        );
        // Anything else is no duration (the forever mute has no end time).
        assert_eq!(mute_until_for("", now, &tz), None);
        assert_eq!(mute_until_for("2h", now, &tz), None);
    }

    #[test]
    fn a_mute_has_ended_at_its_time_and_not_before() {
        let until: HashMap<String, i64> =
            [("b".into(), 1000), ("a".into(), 1000), ("c".into(), 2000)].into();
        assert!(expired_mutes(&until, 999).is_empty());
        assert_eq!(expired_mutes(&until, 1000), ["a", "b"]);
        assert_eq!(expired_mutes(&until, 5000), ["a", "b", "c"]);
        assert!(expired_mutes(&HashMap::new(), 5000).is_empty());
    }

    #[test]
    fn the_end_of_a_mute_says_the_time_today_and_the_day_after() {
        let tz = utc();
        let now = at(&tz, 20, 10, 0);
        assert_eq!(
            until_label(at(&tz, 20, 14, 30), now, &tz),
            appearance::formats::clock(14 * 60 + 30)
        );
        assert_eq!(
            until_label(at(&tz, 21, 8, 0), now, &tz),
            format!("Tomorrow {}", appearance::formats::clock(8 * 60))
        );
    }

    #[test]
    fn mute_end_times_survive_a_round_trip_and_an_old_save_has_none() {
        let mut l = Local::default();
        l.mute_until.insert("c1".into(), 1234);
        assert_eq!(Local::from_json(&l.to_json()), l);
        assert!(
            Local::from_json(&json!({"hidden": {"c": 1}}))
                .mute_until
                .is_empty()
        );
    }

    #[test]
    fn an_old_save_without_sort_loads_with_every_section_on_recent_activity() {
        let old = json!({
            "sections": [["local-1", "Ops"]],
            "opts": {"previews": false},
        });
        let l = Local::from_json(&old);
        assert!(l.sort.is_empty());
        assert_eq!(l.sections.len(), 1);
        let mut o = overlay();
        o.local = l;
        assert_eq!(o.sort_of("favorites"), SortBy::Recent);
        assert_eq!(o.sort_of("local-1"), SortBy::Recent);
    }

    #[test]
    fn saved_sorts_drop_unknown_names_and_recent_is_not_stored() {
        let saved = json!({"sort": {"chats": "alpha", "favorites": "newest", "channels": "recent", "s1": 7}});
        let l = Local::from_json(&saved);
        assert_eq!(
            l.sort,
            HashMap::from([("chats".to_string(), SortBy::Alpha)])
        );
        let mut l = Local::default();
        l.sort.insert("a".into(), SortBy::Recent);
        l.sort.insert("b".into(), SortBy::Unread);
        assert_eq!(l.to_json()["sort"], json!({"b": "unread"}));
    }

    #[test]
    fn parses_sort_with_a_known_order_only() {
        assert_eq!(
            ListsCmd::parse("sort", "chats\talpha"),
            Some(ListsCmd::Sort("chats".into(), SortBy::Alpha))
        );
        assert_eq!(
            ListsCmd::parse("sort", "s1\tunread"),
            Some(ListsCmd::Sort("s1".into(), SortBy::Unread))
        );
        assert_eq!(ListsCmd::parse("sort", "chats\tbogus"), None);
        assert_eq!(ListsCmd::parse("sort", "chats"), None);
    }

    #[test]
    fn a_move_made_here_wins_over_teams_and_the_star() {
        let mut o = overlay();
        assert_eq!(
            o.placement("c-server", false),
            Placement::Section("srv-1".into())
        );
        assert_eq!(
            o.placement("c-fav", false),
            Placement::Favorites,
            "Teams' Favorites"
        );
        assert_eq!(
            o.placement("c-star", true),
            Placement::Favorites,
            "the local star"
        );
        assert_eq!(o.placement("plain", false), Placement::Default);
        o.local.assign.insert("c-server".into(), "local-1".into());
        assert_eq!(
            o.placement("c-server", false),
            Placement::Section("local-1".into())
        );
        o.local.assign.insert("c-both".into(), "".into());
        assert_eq!(
            o.placement("c-both", false),
            Placement::Default,
            "removed from its section"
        );
        o.local.assign.insert("c-fav".into(), FAVORITES.into());
        assert_eq!(o.placement("c-fav", false), Placement::Favorites);
        // A move to a section that no longer exists falls back to where Teams has the item.
        o.local
            .assign
            .insert("c-server".into(), "local-gone".into());
        assert_eq!(
            o.placement("c-server", false),
            Placement::Section("srv-1".into())
        );
    }

    /// Teams' side of the section writes: Favorites (`fav`) and the sections `s1` and `s2`, with
    /// the folder each item is in.
    #[derive(Default)]
    struct FakeTeams {
        placed: std::sync::Mutex<std::collections::BTreeMap<String, String>>,
        writes: std::sync::Mutex<Vec<(String, String)>>,
        refuse: std::sync::atomic::AtomicBool,
    }

    impl FakeTeams {
        fn with(placed: &[(&str, &str)]) -> FakeTeams {
            let t = FakeTeams::default();
            for (conv, folder) in placed {
                t.place(conv, folder);
            }
            t
        }

        fn place(&self, conv: &str, folder: &str) {
            self.placed
                .lock()
                .unwrap()
                .insert(conv.into(), folder.into());
        }

        fn folders(&self) -> Folders {
            let placed = self.placed.lock().unwrap();
            let folder = |id: &str, ty: &str| {
                let items: Vec<Value> = placed
                    .iter()
                    .filter(|(_, f)| *f == id)
                    .map(|(c, _)| json!({"conversationId": c, "threadType": "chat"}))
                    .collect();
                json!({"id": id, "name": id, "folderType": ty, "conversationFolderItems": items})
            };
            teams_proto::sections::parse_folders(&json!({
                "folderHierarchyVersion": 1,
                "conversationFolders": [
                    folder("fav", "Favorites"),
                    folder("s1", "UserCreated"),
                    folder("s2", "UserCreated"),
                ]
            }))
        }

        fn write(&self, op: FolderOp) -> teams_proto::error::Result<Folders> {
            let FolderOp::Place {
                conversation_id,
                folder_id,
            } = op
            else {
                panic!("only moves are sent: {op:?}");
            };
            self.writes
                .lock()
                .unwrap()
                .push((conversation_id.clone(), folder_id.clone()));
            if self.refuse.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(teams_proto::error::Error::status("sections", 500, ""));
            }
            self.place(&conversation_id, &folder_id);
            Ok(self.folders())
        }

        fn written(&self) -> Vec<(String, String)> {
            self.writes.lock().unwrap().clone()
        }
    }

    /// An engine of an account, with the moves an earlier version left on this computer saved in
    /// its store, and a star on each chat moved to Favorites.
    fn engine_with_moves(
        window: &crate::AppWindow,
        sections: &[(&str, &str)],
        moves: &[(&str, &str)],
    ) -> Arc<Engine> {
        let st = store::Store::open_in_memory().unwrap();
        let pairs = |p: &[(&str, &str)]| -> Vec<(String, String)> {
            p.iter().map(|(a, b)| ((*a).into(), (*b).into())).collect()
        };
        for (conv, to) in moves {
            st.upsert_conversation(&store::ConversationRow {
                id: (*conv).into(),
                kind: ConvKind::Group,
                title: "Chat".into(),
                team_id: None,
                team_name: None,
                last_activity_ms: 1,
                last_preview: String::new(),
                unread: false,
                favorite: false,
                read_horizon_ms: 0,
            })
            .unwrap();
            st.set_favorite(conv, *to == FAVORITES).unwrap();
        }
        let local = Local {
            sections: pairs(sections),
            assign: pairs(moves).into_iter().collect(),
            ..Local::default()
        };
        st.set_kv(KV_KEY, &local.to_json().to_string()).unwrap();
        Engine::new(
            teams_proto::Client::offline("test").unwrap(),
            st,
            session::Config::default(),
            crate::ui_api::UiHandle::new(slint::ComponentHandle::as_weak(window)),
            "8:me".into(),
            "Me".into(),
        )
    }

    fn test_window() -> crate::AppWindow {
        i_slint_backend_testing::init_no_event_loop();
        crate::AppWindow::new().unwrap()
    }

    fn block_on<T>(f: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(f)
    }

    /// The moves are settled against `teams`, without a new read of its sections.
    fn settle(e: &Arc<Engine>, teams: &FakeTeams) {
        block_on(e.settle_with(|op| std::future::ready(teams.write(op))));
    }

    /// The sections are read from `teams`, then the moves settled.
    fn read_and_settle(e: &Arc<Engine>, teams: &FakeTeams) {
        e.lists_read(&teams.folders());
        settle(e, teams);
    }

    /// The moves left on this computer, as the next start reads them.
    fn saved_moves(e: &Engine) -> Vec<(String, String)> {
        let t = e.store.lock().unwrap().get_kv(KV_KEY).unwrap().unwrap();
        let saved = Local::from_json(&serde_json::from_str(&t).unwrap()).assign;
        assert_eq!(saved, e.lists.lock().unwrap().local.assign, "saved");
        let mut v: Vec<_> = saved.into_iter().collect();
        v.sort();
        v
    }

    fn placed(e: &Engine, conv: &str) -> Placement {
        e.lists_overlay().placement(conv, e.star_of(conv))
    }

    fn pair(a: &str, b: &str) -> (String, String) {
        (a.into(), b.into())
    }

    #[test]
    fn an_old_move_of_a_chat_teams_has_nowhere_is_sent_once() {
        let window = test_window();
        let e = engine_with_moves(&window, &[], &[("c1", "s1"), ("c2", FAVORITES)]);
        let teams = FakeTeams::default();
        read_and_settle(&e, &teams);
        assert_eq!(teams.written(), [pair("c1", "s1"), pair("c2", "fav")]);
        assert!(saved_moves(&e).is_empty());
        assert_eq!(placed(&e, "c1"), Placement::Section("s1".into()));
        assert_eq!(placed(&e, "c2"), Placement::Favorites);
        assert!(!e.star_of("c1") && e.star_of("c2"));
        assert_eq!(e.lists.lock().unwrap().folder_writes, 0);
        read_and_settle(&e, &teams);
        assert_eq!(teams.written().len(), 2, "nothing is left to send");
    }

    #[test]
    fn a_chat_teams_already_has_in_a_section_stays_where_teams_has_it() {
        let window = test_window();
        let e = engine_with_moves(
            &window,
            &[],
            &[
                ("same", "s1"),
                ("other", "s1"),
                ("unstarred", FAVORITES),
                ("starred", "s1"),
                ("taken-out", ""),
                ("nowhere", ""),
            ],
        );
        let teams = FakeTeams::with(&[
            ("same", "s1"),
            ("other", "s2"),
            ("unstarred", "s2"),
            ("starred", "fav"),
            ("taken-out", "s1"),
        ]);
        read_and_settle(&e, &teams);
        assert!(teams.written().is_empty(), "the account is not changed");
        assert!(saved_moves(&e).is_empty());
        assert_eq!(placed(&e, "same"), Placement::Section("s1".into()));
        assert_eq!(placed(&e, "other"), Placement::Section("s2".into()));
        assert_eq!(placed(&e, "unstarred"), Placement::Section("s2".into()));
        assert_eq!(placed(&e, "starred"), Placement::Favorites);
        assert_eq!(placed(&e, "taken-out"), Placement::Section("s1".into()));
        assert_eq!(placed(&e, "nowhere"), Placement::Default);
        assert!(e.star_of("starred") && !e.star_of("unstarred"));
    }

    #[test]
    fn a_chat_taken_out_of_favorites_on_the_phone_leaves_them_here() {
        let window = test_window();
        let e = engine_with_moves(&window, &[], &[("c1", FAVORITES), ("own", "")]);
        let teams = FakeTeams::with(&[("c1", "fav")]);
        read_and_settle(&e, &teams);
        e.set_star("own", true).unwrap();
        assert_eq!(placed(&e, "c1"), Placement::Favorites);
        teams.placed.lock().unwrap().remove("c1");
        read_and_settle(&e, &teams);
        assert_eq!(placed(&e, "c1"), Placement::Default);
        assert!(!e.star_of("c1"));
        assert!(e.star_of("own"), "a star Teams never had is kept");
        assert!(teams.written().is_empty());
    }

    #[test]
    fn a_phone_move_is_respected_once_settled() {
        let window = test_window();
        let e = engine_with_moves(&window, &[], &[("c1", "s1")]);
        let teams = FakeTeams::default();
        read_and_settle(&e, &teams);
        teams.place("c1", "s2");
        read_and_settle(&e, &teams);
        assert_eq!(placed(&e, "c1"), Placement::Section("s2".into()));
        assert_eq!(teams.written().len(), 1);
    }

    #[test]
    fn a_move_to_a_section_made_here_stays_and_one_to_a_lost_section_goes() {
        let window = test_window();
        let e = engine_with_moves(
            &window,
            &[("local-1", "Ops")],
            &[("here", "local-1"), ("lost", "gone")],
        );
        let teams = FakeTeams::with(&[("here", "s2")]);
        read_and_settle(&e, &teams);
        assert!(teams.written().is_empty());
        assert_eq!(saved_moves(&e), [pair("here", "local-1")]);
        assert_eq!(placed(&e, "here"), Placement::Section("local-1".into()));
        assert_eq!(placed(&e, "lost"), Placement::Default);
    }

    #[test]
    fn a_failed_write_is_retried_on_the_next_read() {
        let window = test_window();
        let e = engine_with_moves(&window, &[], &[("c1", "s1"), ("c2", "s2")]);
        // Both sections have a chat: one with none is not in the list to show the move in.
        let teams = FakeTeams::with(&[("a", "s1"), ("b", "s2")]);
        teams
            .refuse
            .store(true, std::sync::atomic::Ordering::Relaxed);
        read_and_settle(&e, &teams);
        assert_eq!(teams.written().len(), 2, "each is tried once");
        assert_eq!(saved_moves(&e), [pair("c1", "s1"), pair("c2", "s2")]);
        assert_eq!(
            placed(&e, "c1"),
            Placement::Section("s1".into()),
            "still shown where it was"
        );
        assert_eq!(e.lists.lock().unwrap().folder_writes, 0);
        // Not again before the sections are read again.
        settle(&e, &teams);
        assert_eq!(teams.written().len(), 2);
        teams
            .refuse
            .store(false, std::sync::atomic::Ordering::Relaxed);
        read_and_settle(&e, &teams);
        assert_eq!(teams.written().len(), 4);
        assert!(saved_moves(&e).is_empty());
    }

    #[test]
    fn nothing_is_sent_offline_or_before_the_sections_were_read() {
        let window = test_window();
        let e = engine_with_moves(&window, &[], &[("c1", "s1"), ("c2", "")]);
        let teams = FakeTeams::default();
        // The sections of the last run are known, but not read in this one.
        settle(&e, &teams);
        e.offline.store(true, std::sync::atomic::Ordering::Relaxed);
        read_and_settle(&e, &teams);
        assert!(teams.written().is_empty());
        assert_eq!(saved_moves(&e), [pair("c1", "s1"), pair("c2", "")]);
    }

    #[test]
    fn a_change_the_user_makes_meanwhile_is_the_one_that_counts() {
        let window = test_window();
        let e = engine_with_moves(&window, &[], &[("c1", "s1"), ("c2", "s1")]);
        let teams = FakeTeams::default();
        e.lists_read(&teams.folders());
        // A change is on its way: nothing is settled yet, and it is not forgotten.
        e.lists.lock().unwrap().folder_writes = 1;
        settle(&e, &teams);
        assert!(teams.written().is_empty());
        e.lists.lock().unwrap().folder_writes = 0;
        // The user moves c2 while c1 is being written.
        block_on(e.settle_with(|op| {
            drop(e.begin_change(|st| st.put_in("c2", "s2")));
            std::future::ready(teams.write(op))
        }));
        assert_eq!(teams.written(), [pair("c1", "s1")], "c2 is the user's");
        assert!(saved_moves(&e).is_empty());
        assert_eq!(placed(&e, "c1"), Placement::Section("s1".into()));
        assert_eq!(placed(&e, "c2"), Placement::Section("s2".into()));
        assert_eq!(
            e.lists.lock().unwrap().folder_writes,
            1,
            "the user's write is still waiting for its turn"
        );
    }

    #[test]
    fn a_chat_the_user_moves_while_its_old_move_is_written_keeps_the_users_place() {
        let window = test_window();
        let e = engine_with_moves(&window, &[], &[("c1", "s1")]);
        let teams = FakeTeams::default();
        e.lists_read(&teams.folders());
        block_on(e.settle_with(|op| {
            drop(e.begin_change(|st| st.put_in("c1", FAVORITES)));
            e.set_star("c1", true).unwrap();
            std::future::ready(teams.write(op))
        }));
        assert_eq!(placed(&e, "c1"), Placement::Favorites);
        assert!(e.star_of("c1"));
        assert!(saved_moves(&e).is_empty());
    }

    #[test]
    fn hidden_chats_return_with_newer_activity_and_hidden_channels_stay_out() {
        let mut o = overlay();
        o.local.hidden.insert("chat".into(), 1000);
        assert!(o.is_hidden("chat", 1000, false));
        assert!(o.is_hidden("chat", 500, false));
        assert!(
            !o.is_hidden("chat", 1001, false),
            "a newer message brings it back"
        );
        assert!(o.is_hidden("chan-hidden", i64::MAX, false));
        assert!(!o.is_hidden("other", 0, false));
    }

    #[test]
    fn a_channel_hidden_in_teams_is_drawn_when_favorited_or_sectioned() {
        let mut o = overlay();
        assert!(o.is_hidden("chan-hidden", 1000, false), "plain: stays out");
        // Starred in the conversation row, as the phone app does.
        assert!(!o.is_hidden("chan-hidden", 1000, true));
        // In Teams' Favorites folder.
        o.server_favs.insert("chan-hidden".into());
        assert!(!o.is_hidden("chan-hidden", 1000, false));
        o.server_favs.clear();
        // In a server section.
        o.server_of.insert("chan-hidden".into(), "srv-1".into());
        assert!(!o.is_hidden("chan-hidden", 1000, false));
        o.server_of.clear();
        // Moved to a user section or to Favorites here.
        o.local
            .assign
            .insert("chan-hidden".into(), "local-1".into());
        assert!(!o.is_hidden("chan-hidden", 1000, false));
        o.local
            .assign
            .insert("chan-hidden".into(), FAVORITES.into());
        assert!(!o.is_hidden("chan-hidden", 1000, false));
        // The user's own "hide chat" still wins until a newer message.
        o.local.hidden.insert("chan-hidden".into(), 1000);
        assert!(o.is_hidden("chan-hidden", 1000, false));
        assert!(!o.is_hidden("chan-hidden", 1001, false));
    }

    #[test]
    fn links() {
        assert_eq!(
            chat_link("19:abc@thread.v2"),
            "https://teams.microsoft.com/l/chat/19%3Aabc%40thread.v2/0"
        );
        assert_eq!(
            channel_link("19:c@thread.tacv2", "Release plans", "g-1", "t-1"),
            "https://teams.microsoft.com/l/channel/19%3Ac%40thread.tacv2/Release%20plans?groupId=g-1&tenantId=t-1"
        );
        assert_eq!(
            channel_link("19:c@thread.tacv2", "x", "", ""),
            "https://teams.microsoft.com/l/channel/19%3Ac%40thread.tacv2/x"
        );
    }

    #[test]
    fn section_names_are_cleaned() {
        assert_eq!(clean_name("  Ops  ").as_deref(), Some("Ops"));
        assert_eq!(clean_name("   "), None);
        assert_eq!(clean_name(&"x".repeat(65)), None);
        assert!(clean_name(&"x".repeat(64)).is_some());
    }

    #[test]
    fn notify_names_map_both_ways() {
        for n in ["all", "feed", "off"] {
            assert_eq!(level_name(notify_level(n).unwrap()), n);
        }
        assert_eq!(notify_level("loud"), None);
    }

    /// The sync and the Teams view take the lists' lock while they hold the store's (a channel's
    /// name, its team's picture). The first load of the lists read the store while it held the
    /// lists' lock, the other way round: the two could deadlock each other, and with them every
    /// task and the window waiting on the store. Waiting for the store, it must hold nothing.
    #[test]
    fn loading_the_lists_holds_no_lock_while_it_waits_for_the_store() {
        i_slint_backend_testing::init_no_event_loop();
        let window = crate::AppWindow::new().unwrap();
        let ui = crate::ui_api::UiHandle::new(slint::ComponentHandle::as_weak(&window));
        let e = Engine::new(
            teams_proto::Client::offline("test").unwrap(),
            store::Store::open_in_memory().unwrap(),
            session::Config::default(),
            ui,
            "8:me".into(),
            "Me".into(),
        );
        assert!(!e.lists.lock().unwrap().loaded, "not loaded yet");
        // Something else (the sync) holds the store.
        let store = e.store.lock().unwrap();
        let loading = {
            let e = e.clone();
            std::thread::spawn(move || e.lists_load())
        };
        std::thread::sleep(std::time::Duration::from_millis(300));
        let lists_free = e.lists.try_lock().is_ok();
        drop(store);
        loading.join().unwrap();
        assert!(
            lists_free,
            "the lists' lock was held while waiting for the store's"
        );
        assert!(
            e.lists.lock().unwrap().loaded,
            "loaded once the store is free"
        );
    }

    /// A chat muted for a while is unmuted, the way Unmute does it, once its time has come, and
    /// the end time is gone from what the next start reads.
    #[test]
    fn a_timed_mute_is_lifted_when_its_time_comes() {
        i_slint_backend_testing::init_no_event_loop();
        let window = crate::AppWindow::new().unwrap();
        let ui = crate::ui_api::UiHandle::new(slint::ComponentHandle::as_weak(&window));
        let e = Engine::new(
            teams_proto::Client::offline("test").unwrap(),
            store::Store::open_in_memory().unwrap(),
            session::Config::default(),
            ui,
            "8:me".into(),
            "Me".into(),
        );
        e.offline.store(true, std::sync::atomic::Ordering::Relaxed);
        let run = |cmd| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(e.lists_cmd(cmd))
                .unwrap()
        };
        let saved_until = |e: &Arc<Engine>| {
            let t = e.store.lock().unwrap().get_kv(KV_KEY).unwrap().unwrap();
            Local::from_json(&serde_json::from_str(&t).unwrap()).mute_until
        };
        run(ListsCmd::MuteFor("c1".into(), "1h".into()));
        run(ListsCmd::Mute("c2".into()));
        let until = e.test_mute_until("c1").expect("an end time");
        assert!(e.is_muted("c1") && e.is_muted("c2"));
        assert_eq!(
            e.test_mute_until("c2"),
            None,
            "no end time for a plain mute"
        );
        assert_eq!(
            saved_until(&e).get("c1"),
            Some(&until),
            "saved for the next start"
        );
        // Not yet: nothing changes.
        e.test_expire_mutes(until - 1);
        assert!(e.is_muted("c1"));
        // Its time: c1 is unmuted, the mute with no end stays.
        e.test_expire_mutes(until);
        assert!(!e.is_muted("c1") && e.is_muted("c2"));
        assert_eq!(e.test_mute_until("c1"), None);
        assert!(saved_until(&e).is_empty());
        // Muting again with "until I turn it off" drops an earlier end time.
        run(ListsCmd::MuteFor("c1".into(), "8h".into()));
        run(ListsCmd::Mute("c1".into()));
        assert_eq!(e.test_mute_until("c1"), None);
    }
}
