//! The app engine: sign-in, sync, live events, commands from the UI and rendering.
//!
//! The SQLite store is the source of truth. Network results and live events are written to the
//! store, then marked "dirty"; a render loop rebuilds only the visible view data and pushes it to
//! the UI. This keeps memory small: only the current conversation window is materialized.

use crate::data::Pixels;
use crate::ui_api::UiHandle;
use byte_lru::{AVATAR_BUDGET, ByteLru, IMAGE_BUDGET};
use drafts::reply_preview;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use store::{MessageRow, Store};
use teams_proto::Client;
use teams_proto::delivery::Importance;

mod account_gate;
mod actions;
mod activity;
mod ai_app_setup;
pub(crate) mod appstore;
mod attach;
mod avatar_placeholder;
mod avatar_refresh;
mod away_reads;
mod banner;
#[cfg(target_os = "linux")]
mod banner_reply;
mod byte_lru;
mod cache;
mod cache_ops;
mod cal;
pub(crate) mod call;
#[cfg(feature = "calls")]
pub(crate) mod call_direct;
pub(crate) mod call_feedback;
pub(crate) mod call_presence;
#[cfg(feature = "calls")]
pub(crate) mod calls_page;
mod cards;
mod channel_tabs;
mod channels;
mod chat_note;
mod clip_capture;
mod cloud_stt;
pub(crate) mod composer_apps;
mod deep_link;
mod dial;
mod dictation;
mod dirty_stats;
mod drafts;
pub(crate) mod drift_store;
pub(crate) mod drive;
pub(crate) mod engage;
pub(crate) mod expiry;
pub(crate) mod ffmpeg_tool;
mod find;
mod gifs;
mod group_avatar;
mod held_replies;
mod in_order;
pub(crate) mod inflight;
mod lists;
mod live;
mod loop_paragraph;
mod manage;
mod mcp_access;
mod media;
pub(crate) mod meeting_cards;
mod meeting_options;
mod mentions;
mod msg_memo;
mod my_presence;
mod notify_available;
mod ongoing_call;
mod open_url;
pub(crate) mod other_accounts;
mod outbox;
pub(crate) mod outsider;
mod page_fetch;
mod people;
mod people_card;
#[cfg(test)]
mod people_live;
pub(crate) mod people_presence;
mod photo;
mod picture_window;
pub(crate) mod pinned_download;
pub(crate) mod prayer;
mod quit;
mod remind;
mod render;
pub(crate) mod reports;
pub(crate) mod ringtone;
mod save_choice;
mod scheduled;
mod send;
pub(crate) mod settings;
mod shared;
pub(crate) mod sounds;
mod speech;
mod speech_install;
mod speech_key;
mod status_back;
mod stickers;
pub(crate) mod storyline;
mod sync;
mod sync_gate;
mod team_photo;
#[cfg(feature = "calls")]
pub(crate) mod test_call;
mod tickets;
mod token_save;
mod trail;
pub(crate) mod typing;
mod undo;
mod unread;
pub(crate) mod util;
mod video_clips;
mod visibility;
mod voice_messages;
mod waiting_on_me;

pub use activity::ActivityCmd;
#[cfg(test)]
pub(crate) use activity::{State as ActivityState, row_data as activity_row_data};
pub use appstore::AppsCmd;
pub(crate) use cache::{CacheSizes, migrate_shared_cache, remove_account_dirs};
#[cfg(test)]
pub use cal::{
    AttendeeRow, Ctx, DEFAULT_PREFS, Prefs, ProposalRow, SuggestRow, build, build_split,
    filter_opts, parse_view, peek_data, room_rows, sched_rows,
};
pub use cal::{
    CalCmd, CalData, DetailData, FormFields, FormOpen, Panels, PeekData, PermRow, RoomsPush,
    SchedPush, SchedReq, SlotReq, local_tz, parse_hm, people_lenient, share_roles, slot_for_pick,
    slot_minutes,
};
#[cfg(feature = "calls")]
pub use call_direct::CallCmd as DirectCallCmd;
#[cfg(feature = "calls")]
pub use calls_page::{CallsCmd, CallsData};
pub use channels::ChannelCmd;
pub use composer_apps::ComposerAppsCmd;
pub use dictation::DictationCmd;
pub use drive::{DriveCmd, ViewerCmd};
pub use engage::EngageCmd;
pub use find::FindCmd;
pub use gifs::{GifCmd, GifRow};
pub use inflight::InFlight;
pub use lists::ListsCmd;
#[cfg(test)]
pub use lists::MANAGE_APPS_NOTE;
pub use manage::{
    CommunityData, DeletedData, DialogData, DiscoverData, PersonData as TeamsPersonData, PostData,
    RequestData, SettingData, TagData, TeamRowData, TeamsCmd, TeamsData,
};
pub use mcp_access::McpAccessCmd;
pub(crate) use mcp_access::{purge_ai_access, set_migrated};
pub use media::MediaCmd;
#[cfg(test)]
pub(crate) use media::decode_for_test;
pub use meeting_options::{MeetingOptionsCmd, MeetingOptionsView};
pub use people::PeopleCmd;
pub use quit::{QUIT_WITHIN, QuitDone};
pub use remind::{LaterData, RemindCmd, ReminderData, SnoozedData};
pub use scheduled::ScheduledCmd;
pub(crate) use speech::remove_account_transcripts;
pub use speech::{SecretKey, SpeechCmd};
#[cfg(test)]
pub(crate) use video_clips::RecordedClip;
pub use video_clips::{ClipCamera, ClipCmd, ClipDevices};
pub use voice_messages::VoiceCmd;
pub use waiting_on_me::{WaitingCmd, WaitingData};

/// Commands sent by the UI.
#[derive(Debug, Clone)]
pub enum Cmd {
    RetryLogin,
    SelectChat(String),
    SelectChannel(String, String),
    ToggleTeam(usize),
    ToggleFavorite(String),
    SetFilter(String),
    Search(String),
    Send(String, String),
    /// A reply typed in a notification or a message card: the text for a chat (or a channel
    /// thread), sent without opening it.
    QuickReply(String, String),
    TypingTick,
    LoadOlder,
    /// The list of a window anchored on a message (`Window::Anchored`) nears its newer end: the
    /// next newer rows come in (`Engine::load_newer`).
    LoadNewer,
    /// "Jump to newest" (the button, End): the window goes back to the newest page at once and
    /// the list follows the newest message, without reading through the history in between.
    JumpNewest,
    /// The rows at the top and bottom of the message list or the posts list (ids; the bottom is
    /// empty when the list ends on screen): the pictures around them are decoded.
    RowsShown(String, String),
    React(String, String),
    Reply(String),
    CancelReply,
    /// Edit one of my messages: its row shows an editor with the message's text.
    Edit(String),
    /// Save in that editor: the edit goes out like the composer's, and the editor closes. Ignored
    /// when the edit was dropped meanwhile (Esc, another chat), so it never sends a new message.
    SaveEdit(String),
    Delete(String),
    /// "Undo" on the notice after a delete or a hide: the number the notice carries (`undo`).
    Undo(u64),
    OpenUrl(String),
    /// A Teams link (`msteams:` or an https Teams URL) from a launch or a second launch
    /// (`deep_link`).
    OpenLink(String),
    OpenThread(String),
    CloseThread,
    AttachImage,
    AttachFile,
    CopyLink(String),
    ToggleSave(String),
    /// The composer's "Mark as important" state, sent right before the message it applies to.
    SetImportant(bool),
    /// "Set delivery options" › Urgent, sent right before the message it applies to.
    SetUrgent(bool),
    /// The send button's "Schedule message" and the scheduled messages of the open chat.
    Scheduled(ScheduledCmd),
    Pin(String),
    /// Message menu "Mark as unread": the chat turns unread from this message on.
    MarkUnread(String),
    /// Forward dialog opened for one message, or for the multi-select ticks when `None`.
    ForwardBegin(Option<String>),
    ForwardSearch(String),
    ForwardToggle(String),
    ForwardSend(String),
    ForwardCancel,
    SelectBegin(String),
    ToggleSelect(String),
    SelectCancel,
    /// The list reports whether it sits at the newest message.
    AtBottom(bool),
    /// Failed row: send it again (the row id).
    RetrySend(String),
    /// Failed row: forget it (the row id).
    DiscardSend(String),
    /// Chat list "Mark as unread": the chat turns unread from its newest message on.
    MarkChatUnread(String),
    MarkAllRead,
    Calendar(CalCmd),
    Activity(ActivityCmd),
    Find(FindCmd),
    People(PeopleCmd),
    Teams(TeamsCmd),
    Settings(settings::SettingsCmd),
    Drive(DriveCmd),
    /// The file viewer over every view: close, the pages on screen, download, browser
    /// (`drive/viewer.rs`).
    Viewer(ViewerCmd),
    /// Viva Engage: a community's read-only feed (plan S3.2).
    Engage(EngageCmd),
    Gif(GifCmd),
    /// The chat list: sections, item menu, options, channel menu (plan 8.1 to 8.3, 8.5).
    Lists(ListsCmd),
    /// The channel Posts tab (plan 8.4).
    Channels(ChannelCmd),
    /// The image viewer, Translate and link previews (plan 9.5 to 9.7).
    Media(MediaCmd),
    Apps(AppsCmd),
    /// Reminders on messages and snoozed chats (local to this device).
    Remind(RemindCmd),
    /// "Waiting on me": Done on a row (local to this device), or work the list out again.
    Waiting(WaitingCmd),
    /// Voice messages: the players in chat rows and the recorder (`voice_messages`).
    Voice(VoiceCmd),
    /// Settings > Speech to text: the setup check, the download and the speed test (`speech`).
    Speech(SpeechCmd),
    /// Dictation in the message box: start or stop, and Esc (`dictation`).
    Dictation(DictationCmd),
    /// "Record video clip" and the clip cards in chat rows (`video_clips`).
    Clip(ClipCmd),
    /// A Loop paragraph from the composer, sent as a formatted message (its HTML).
    SendLoop(String),
    /// The call window (pre-join, meeting controls, call ended).
    Call(call::CallCmd),
    /// The Meeting options dialog: opened from the calendar peek now, from the call window's
    /// More menu later (`meeting_options`).
    MeetingOptions(MeetingOptionsCmd),
    /// The composer's "+" apps picker (plan S3.6).
    ComposerApps(ComposerAppsCmd),
    SetEnterSends(bool),
    /// Settings > Storage "Clear media cache": the pictures in memory, the media files on disk
    /// and the stored profile pictures (`cache_ops`).
    ClearMediaCache,
    /// Settings > Storage "Clear all cached data": the media cache and the cached messages,
    /// users and teams; the chat list, drafts, the outbox and saved messages stay.
    ClearAllCache,
    /// The composer text changed.
    DraftEdited(String),
    /// The message box in use changed: `Some(chat)` for the split pane's or the pop-out window's
    /// box (the chat it shows), `None` for the open chat's own box. Drafts, attachments, app
    /// cards, GIFs, voice messages, clips, Loop paragraphs and scheduling write to the chat of the
    /// box in use (`View.compose_to`), so a message typed in one box never goes to the other chat.
    ComposeTo(Option<String>),
    /// The text of the open chat's private note changed (`chat_note`).
    NoteEdited(String),
    /// Per-conversation AI access: the chip, popover, overview and connect dialog (`mcp_access`).
    McpAccess(McpAccessCmd),
    /// IronTeams is quitting: write what is pending, end every live call (a connected one, one
    /// ringing out or being answered) and leave presence, then say so through the token.
    Quit(QuitDone),
    /// Before an account switch: what it would cut short (a call, a recording, unsent messages,
    /// uploads). Answered on the UI thread with `UiHandle::switch_in_flight`.
    InFlight,
    /// An emoji was inserted from the panel or the `:name` popup.
    EmojiUsed(String),
    SetSkinTone(u8),
    /// Ctrl+V: attach the clipboard image, if there is one.
    PasteImage,
    /// A file dropped on the window.
    AddFile(std::path::PathBuf),
    RemoveAttachment(usize),
    /// 1:1 calls: the incoming toast and the outgoing ringing screen.
    #[cfg(feature = "calls")]
    DirectCall(DirectCallCmd),
    /// The Calls page: history, speed dial, voicemail (plans/calls.md K1.1 to K1.3).
    #[cfg(feature = "calls")]
    CallsPage(CallsCmd),
}

#[derive(Default)]
struct View {
    current: Option<String>,
    current_title: String,
    thread_root: Option<String>,
    filter: String,
    search: String,
    /// How many of the newest rows a `Window::Newest` window holds.
    limit: usize,
    /// Which rows of the open chat the list holds: the newest `limit`, or a window anchored on a
    /// message a jump landed on.
    window: Window,
    reply_to: Option<MessageRow>,
    /// How many times the reply target was cancelled or sent, so a held AI reply that is still
    /// being placed does not put it back (`held_replies`).
    reply_gone: u64,
    editing: Option<String>,
    /// The reply and forward quote blocks of the message being edited, as received: they stood
    /// before and after its own text, are not part of the composer text and go back unchanged.
    edit_quotes: (String, String),
    /// The pictures of the message being edited (`render::image_blocks`): its text holds a line
    /// `[image N]` for picture N, which goes back where that line is.
    edit_images: Vec<String>,
    /// Sent messages (client message id, optimistic row) waiting for their echo.
    pending: Vec<(String, MessageRow)>,
    typing: typing::Typing,
    /// Messages that arrived live while their chat was open, and when (they fade in once).
    fresh: HashMap<String, Instant>,
    last_typing_sent: Option<Instant>,
    collapsed_teams: HashSet<String>,
    /// Teams whose "N hidden channels" row is open in the Teams view (closed by default).
    hidden_channels_open: HashSet<String>,
    /// The "Hidden teams" group at the end of the Teams view is open (closed by default).
    hidden_teams_open: bool,
    teams_order: Vec<String>,
    /// Multi-select ticks, in the order they were made (at most `actions::MAX_FORWARD`).
    selected: Vec<String>,
    /// Open forward dialog: what is forwarded, the last search and the picked chats.
    forward: Option<ForwardState>,
    /// Chat marked unread while open; the list shows it until another chat is opened.
    keep_unread: Option<String>,
    /// Read horizon when the open chat was opened, kept so the "New messages" divider stays
    /// where it was while the chat is read.
    unread_marker: Option<i64>,
    /// Where the open chat opens (from the config when it was opened).
    open_at: session::OpenChatAt,
    /// True from opening a chat until its first full render, which may scroll to the divider.
    opening: bool,
    /// Set once the newest page of the opened chat is in the store.
    loaded: bool,
    /// The open chat refused its history because the user is not in it (`open`): it shows a
    /// calm note instead of messages and a composer, and opening it again asks once more.
    not_member: bool,
    /// The list is at (or about to follow) the newest message.
    at_bottom: bool,
    /// The first message shown before an older page was added, for the list to keep in place.
    older_anchor: Option<String>,
    /// What the list reported it shows (`Cmd::RowsShown`): conversation, top and bottom row ids.
    shown: Option<(String, String, String)>,
    /// The row ids of the last render of the open chat, in order, and the rows (indexes) whose
    /// pictures it decoded (`picture_window`).
    shown_order: Vec<String>,
    near: Option<(usize, usize)>,
    /// The server had nothing older than the oldest message shown: scrolling near the top asks
    /// for no more pages (reset when another conversation or thread opens).
    older_done: bool,
    /// The last render of the open chat began with its oldest stored row (`render_messages`).
    holds_first: bool,
    /// What the window last showed as `at-first` ("Jump to first" has nowhere to go).
    at_first: bool,
    /// The last render showed a channel's Posts tab: whether its newest posts are on top (then
    /// its first post is at the list's bottom). `None` for a chat.
    posts_newest_top: Option<bool>,
    /// New messages that arrived while scrolled up; shown on the jump button.
    new_count: usize,
    /// When the chat list was last synced from the service (ms since 1970); 0 = not yet.
    last_sync_ms: i64,
    /// The delivery option of the next message: "Mark as important" or "Set delivery options"
    /// (set by the composer just before a send).
    importance: teams_proto::delivery::Importance,
    /// The scheduled messages of the account, as last read (or made here).
    scheduled: Vec<teams_proto::scheduled::ScheduledMessage>,
    /// When `scheduled` was last read from the account (ms since 1970); 0 = not yet this session.
    scheduled_read_ms: i64,
    /// The open chat was opened before the engine was online, so its reads from the service (its
    /// members, receipts and channel tabs) did not happen: `chat_online_reads` runs them.
    reads_deferred: bool,
    /// The chat of the message box in use when it is a second chat's (the split pane's or the
    /// pop-out window's box, `Cmd::ComposeTo`); `None` while the open chat's own box is in use.
    compose_to: Option<String>,
    /// Latest composer text as the engine knows it: the draft of `draft_conv`.
    draft_text: String,
    /// The chat `draft_text` belongs to (the box that was edited last).
    draft_conv: Option<String>,
    /// `draft_text` (or the reply target) changed since it was last written to the store.
    draft_dirty: bool,
    draft_gen: u64,
    /// Attachments waiting to be sent, by chat.
    attachments: HashMap<String, Vec<attach::Attachment>>,
}

/// Which rows of the open chat the list holds (docs/designs/conversation-navigation.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Window {
    /// The newest `View.limit` rows: the list follows the newest message.
    #[default]
    Newest,
    /// Around a message a jump landed on: up to `before` rows composed before `anchor_ms` and
    /// `after` rows from it on (`Store::messages_around`), never more than [`WINDOW_ROWS`] in all.
    /// The newest rows are not in it, so the list is never at the newest message.
    Anchored {
        anchor_ms: i64,
        before: usize,
        after: usize,
    },
}

impl Window {
    fn is_anchored(&self) -> bool {
        matches!(self, Window::Anchored { .. })
    }
}

impl View {
    /// The chat a message box writes to: `to` (a second chat's box) or the open chat.
    fn box_conv(&self, to: Option<&str>) -> Option<String> {
        to.map(str::to_owned).or_else(|| self.current.clone())
    }

    /// The chat the message box in use writes to: the second chat while its box is in use, else
    /// the open chat. Drafts, attachment chips and app cards are kept by this chat.
    fn compose_conv(&self) -> Option<String> {
        self.box_conv(self.compose_to.as_deref())
    }

    /// Back to the newest page, following the newest message ("Jump to newest", my own message
    /// sent from a window anchored on an older one).
    fn back_to_newest(&mut self) {
        self.window = Window::Newest;
        self.limit = PAGE;
        self.older_done = false;
        self.older_anchor = None;
        self.at_bottom = true;
    }
}

#[derive(Default)]
struct ForwardState {
    ids: Vec<String>,
    query: String,
    picked: Vec<String>,
}

#[derive(Default)]
struct Dirty {
    chats: bool,
    messages: bool,
    teams: bool,
    header: bool,
    scroll: bool,
    activity: bool,
}

impl Dirty {
    /// Sets every part `other` sets.
    fn merge(&mut self, other: &Dirty) {
        self.chats |= other.chats;
        self.messages |= other.messages;
        self.teams |= other.teams;
        self.header |= other.header;
        self.scroll |= other.scroll;
        self.activity |= other.activity;
    }

    /// The parts set, as bits in the order of `dirty_stats::PARTS`.
    fn mask(&self) -> u8 {
        [
            self.chats,
            self.messages,
            self.teams,
            self.header,
            self.scroll,
            self.activity,
        ]
        .iter()
        .enumerate()
        .fold(0, |m, (i, on)| if *on { m | 1 << i } else { m })
    }
}

/// Shared engine state.
pub struct Engine {
    client: Client,
    store: Mutex<Store>,
    cfg: Mutex<session::Config>,
    cal: cal::CalState,
    ui: UiHandle,
    me: String,
    my_name: String,
    view: Mutex<View>,
    dirty: Mutex<Dirty>,
    /// The marks taken while the window was out of sight, drawn when it is shown again.
    held: Mutex<Dirty>,
    /// The main window is on screen and not minimized (`set_visible`).
    visible: tokio::sync::watch::Sender<bool>,
    /// The dirty marks of the last minute, by the line that made them (debug log only).
    mark_stats: Mutex<dirty_stats::MarkStats>,
    /// Signalled on every dirty mark and typing change: the render loop sleeps until then.
    render_wake: tokio::sync::Notify,
    /// The parsed text of the message rows last built (`build_msgs`).
    msg_memo: Mutex<msg_memo::MsgMemo>,
    activity: Mutex<activity::State>,
    /// The syncs pushes started (`sync_gate.rs`).
    pushed_syncs: Mutex<sync_gate::PushedSyncs>,
    people: Mutex<people::State>,
    find: Mutex<find::State>,
    manage: Mutex<manage::State>,
    drive: Mutex<drive::Drive>,
    engage: Mutex<engage::State>,
    lists: Mutex<lists::State>,
    remind: Mutex<remind::State>,
    /// The ticket prefixes learned from Linear links (`tickets`).
    tickets: Mutex<tickets::State>,
    /// "Waiting on me": the last messages, the Done marks and the clock (`waiting_on_me`).
    waiting: Mutex<waiting_on_me::State>,
    chat_note: Mutex<chat_note::State>,
    /// The Undo offered after deleting a message or hiding a chat (`undo`).
    undo: Mutex<undo::State>,
    /// The Meeting options dialog's meeting and draft (`meeting_options`).
    meeting_options: Mutex<meeting_options::State>,
    /// The AI access settings' files and pending change (`mcp_access`).
    mcp_access: Mutex<mcp_access::State>,
    voice: Mutex<voice_messages::State>,
    /// Speech to text: the install and the speed test (`speech`, `speech_install`).
    speech: Mutex<speech::State>,
    /// The dictation running in a message box (`dictation`).
    dictation: Mutex<dictation::State>,
    clips: Mutex<video_clips::State>,
    channels: Mutex<channels::State>,
    /// The open conversation's live-call strip (`ongoing_call`).
    ongoing: Mutex<ongoing_call::State>,
    media: Mutex<media::State>,
    apps: Mutex<appstore::Apps>,
    /// The active call or meeting and the calling signalling.
    pub(crate) calls: call::CallManager,
    /// 1:1 calls: the incoming toast and the outgoing ringing screen.
    #[cfg(feature = "calls")]
    direct_calls: call_direct::Calls,
    /// The Calls page's history, search and voicemail.
    #[cfg(feature = "calls")]
    calls_page: Mutex<calls_page::State>,
    composer_apps: Mutex<composer_apps::State>,
    /// The disk cache sweeps (`cache_ops`).
    upkeep: cache_ops::Upkeep,
    /// Decoded profile pictures by `util::avatar_key`, kept under a byte budget.
    avatars: Mutex<ByteLru<String, Option<Pixels>>>,
    /// The pictures the service sends for people without a photo (shown as initials).
    avatar_placeholders: Mutex<avatar_placeholder::Placeholders>,
    /// When each person's picture was last checked for a change (`avatar_refresh`).
    avatar_checks: Mutex<avatar_refresh::Checks>,
    /// Decoded inline message pictures by URL, kept under a byte budget.
    images: Mutex<ByteLru<String, Option<Pixels>>>,
    /// The window's scale factor in percent: inline pictures are decoded for it
    /// (`set_display_scale`).
    display_scale: std::sync::atomic::AtomicU16,
    /// The size of every inline picture decoded so far, by URL: a row whose pixels were dropped
    /// (off screen, `picture_window`) keeps its picture's size.
    image_dims: Mutex<HashMap<String, (u32, u32)>>,
    /// Reactor MRIs whose profile fetch was already started (tooltip names).
    name_requests: Mutex<HashSet<String>>,
    pub focused: Arc<AtomicBool>,
    /// Demo mode: no network, so network errors are not shown.
    pub offline: AtomicBool,
    /// Writes the rotated refresh token to the keyring when it changed, off the runtime's workers.
    token_saver: token_save::TokenSaver,
    /// The unread total the badges showed last (activity plus unread chats), saved to
    /// `Account.last_unread` when quitting. `u32::MAX` until the first count.
    last_unread: AtomicU32,
    /// My read position per chat, kept back while my status is not Available (`away_reads`).
    held_reads: Mutex<away_reads::Held>,
    /// Tests: the error the next newest-page read of an opened chat answers with.
    #[cfg(test)]
    history_error: Mutex<Option<teams_proto::Error>>,
    /// Tests: how many times the account's scheduled-message list was read.
    #[cfg(test)]
    scheduled_reads: AtomicU32,
    /// The live connection is up; while it is not, the outbox waits.
    connected: AtomicBool,
    /// One outbox flush at a time keeps messages in order.
    flush_lock: tokio::sync::Mutex<()>,
    /// A delayed outbox retry is already scheduled.
    retry_pending: AtomicBool,
    /// Last client message id handed out.
    last_cmid: AtomicI64,
    /// The call commands' lane: they run one at a time, in the order they were sent (`in_order`).
    calls_lane: std::sync::OnceLock<tokio::sync::mpsc::UnboundedSender<Cmd>>,
    /// One lane per store (Find, People, Calendar, ...): each command's ordered part runs in the
    /// order the store's commands were sent (`in_order::store_lane`).
    store_lanes: Mutex<HashMap<&'static str, tokio::sync::mpsc::UnboundedSender<Cmd>>>,
    /// Where the answer of the open save-format menu goes (`save_choice`); `None` while no menu
    /// is waiting.
    save_pick: Mutex<Option<tokio::sync::oneshot::Sender<Option<convert::Format>>>>,
    /// Teams settings writes, one at a time in the order they were made (tokio's mutex is
    /// first come, first served), and the number of the latest settings read.
    settings_writes: tokio::sync::Mutex<()>,
    settings_reads: std::sync::atomic::AtomicU64,
}

const PAGE: usize = 60;
/// How many of a meeting chat's newest rows are searched for its "Meeting started" message.
const MEETING_START_ROWS: usize = 300;
/// A chat paged further back than this many rows goes back to its newest page once the list is
/// at the newest message again (the older rows come back from the store as the user scrolls up),
/// so a long session in one chat does not keep rebuilding hundreds of rows on every update.
const TRIM_ABOVE: usize = PAGE * 4;
/// The most rows a window anchored on a message holds (`Window::Anchored`): as it grows at one
/// end, rows at the other end go, so a jump far back never loads the whole history.
const WINDOW_ROWS: usize = 240;

impl Engine {
    /// A window of `rows` newest rows, as paging back that far leaves it (tests cannot page back
    /// offline).
    #[cfg(test)]
    pub(crate) fn widen_window(&self, rows: usize) {
        self.view.lock().unwrap().limit = rows;
        self.mark(|d| d.messages = true);
    }
}
/// Emoji kept in the panel's recent row.
const RECENT_EMOJI: usize = 16;

/// Today in the chosen time zone (`chat_time` counts days in it).
fn local_day() -> Option<chrono::NaiveDate> {
    appearance::formats::local_now().map(|t| t.date())
}

impl Engine {
    pub fn new(
        client: Client,
        store: Store,
        cfg: session::Config,
        ui: UiHandle,
        me: String,
        my_name: String,
    ) -> Arc<Engine> {
        let avatar_placeholders = avatar_placeholder::Placeholders::load(
            store
                .get_kv(avatar_placeholder::KV_KEY)
                .ok()
                .flatten()
                .as_deref(),
        );
        let activity = activity::State::load(
            store
                .get_kv(&activity::kv_key(&me))
                .ok()
                .flatten()
                .as_deref(),
        );
        // The helpers with no engine at hand (voice, clips, notifications, Drive) use its folder.
        cache::set_active_key(&cfg.active_token_key());
        let upkeep = cache_ops::Upkeep::new(cfg.media_cache_mb);
        let engine = Arc::new(Engine {
            calls: call::CallManager::new(ui.clone(), client.clone(), my_name.clone()),
            client,
            store: Mutex::new(store),
            cal: cal::CalState::new(&cfg),
            cfg: Mutex::new(cfg),
            ui,
            me,
            my_name,
            view: Mutex::new(View {
                collapsed_teams: crate::window_state::collapsed_teams(),
                filter: "all".into(),
                limit: PAGE,
                at_bottom: true,
                ..Default::default()
            }),
            dirty: Mutex::new(Dirty {
                chats: true,
                teams: true,
                ..Default::default()
            }),
            held: Mutex::default(),
            visible: tokio::sync::watch::channel(true).0,
            mark_stats: Mutex::new(dirty_stats::MarkStats::new(Instant::now())),
            render_wake: tokio::sync::Notify::new(),
            msg_memo: Mutex::default(),
            activity: Mutex::new(activity),
            pushed_syncs: Mutex::default(),
            people: Mutex::new(people::State::default()),
            find: Mutex::new(find::State::default()),
            manage: Mutex::new(manage::State::default()),
            drive: Mutex::new(drive::Drive::default()),
            engage: Mutex::new(engage::State::default()),
            lists: Mutex::new(lists::State::default()),
            remind: Mutex::new(remind::State::default()),
            tickets: Mutex::default(),
            waiting: Mutex::default(),
            chat_note: Mutex::default(),
            undo: Mutex::default(),
            meeting_options: Mutex::default(),
            mcp_access: Mutex::default(),
            voice: Mutex::default(),
            speech: Mutex::default(),
            dictation: Mutex::default(),
            clips: Mutex::default(),
            channels: Mutex::new(channels::State::default()),
            ongoing: Mutex::default(),
            media: Mutex::new(media::State::default()),
            apps: Mutex::new(appstore::Apps::default()),
            #[cfg(feature = "calls")]
            direct_calls: call_direct::Calls::default(),
            #[cfg(feature = "calls")]
            calls_page: Mutex::default(),
            composer_apps: Mutex::new(composer_apps::State::default()),
            upkeep,
            avatars: Mutex::new(ByteLru::new(AVATAR_BUDGET)),
            avatar_placeholders: Mutex::new(avatar_placeholders),
            avatar_checks: Mutex::new(avatar_refresh::Checks::new(std::time::Instant::now())),
            images: Mutex::new(ByteLru::new(IMAGE_BUDGET)),
            display_scale: std::sync::atomic::AtomicU16::new(util::DEFAULT_SCALE_PCT),
            image_dims: Mutex::new(HashMap::new()),
            name_requests: Mutex::new(HashSet::new()),
            focused: Arc::new(AtomicBool::new(true)),
            offline: AtomicBool::new(false),
            token_saver: token_save::TokenSaver::default(),
            last_unread: AtomicU32::new(u32::MAX),
            held_reads: Mutex::new(away_reads::Held::default()),
            #[cfg(test)]
            history_error: Mutex::new(None),
            #[cfg(test)]
            scheduled_reads: AtomicU32::new(0),
            connected: AtomicBool::new(true),
            flush_lock: tokio::sync::Mutex::new(()),
            retry_pending: AtomicBool::new(false),
            last_cmid: AtomicI64::new(0),
            calls_lane: std::sync::OnceLock::new(),
            store_lanes: Mutex::default(),
            save_pick: Mutex::new(None),
            settings_writes: tokio::sync::Mutex::new(()),
            settings_reads: std::sync::atomic::AtomicU64::new(0),
        });
        // The call window's photos come from the chat avatar cache. A miss downloads in the
        // background, which needs the runtime; without one only the cache is read.
        let weak = Arc::downgrade(&engine);
        engine.calls.set_photos(move |mri| {
            let e = weak.upgrade()?;
            if tokio::runtime::Handle::try_current().is_ok() {
                e.avatar(mri)
            } else {
                let key = util::avatar_key(mri, util::AVATAR_PX);
                e.avatars.lock().unwrap().get(&*key).cloned().flatten()
            }
        });
        // A meeting's header timer counts from the call's `callStartTime` in its chat's live
        // state (read while the chat is open, `ongoing_call`), else from its "Meeting started"
        // message, which the chat's cached rows hold.
        let weak = Arc::downgrade(&engine);
        engine.calls.set_meeting_start(move |chat| {
            let e = weak.upgrade()?;
            if let Some(start) = e.live_call_start(chat) {
                return Some(start);
            }
            let rows = e
                .store
                .lock()
                .unwrap()
                .messages_before(chat, None, MEETING_START_ROWS)
                .ok()?;
            meeting_cards::live_call_start_ms(&rows)
        });
        // Adding a person to a 1:1 call makes a group chat for it first, as Teams does.
        let weak = Arc::downgrade(&engine);
        engine.calls.set_group_chats(move |members| {
            let weak = weak.clone();
            Box::pin(async move {
                let e = weak
                    .upgrade()
                    .ok_or_else(|| anyhow::anyhow!("signed out"))?;
                e.create_call_group(members).await
            })
        });
        engine
    }

    /// Marks parts of the view for the next render. With debug logging on, the mark is counted
    /// by its caller's line (`dirty_stats`).
    #[track_caller]
    fn mark(&self, f: impl FnOnce(&mut Dirty)) {
        // The closure only ever sets parts, so running it on a blank set tells which ones.
        let mut set = Dirty::default();
        f(&mut set);
        self.dirty.lock().unwrap().merge(&set);
        self.wake_render();
        if tracing::enabled!(tracing::Level::DEBUG) {
            let mut stats = self.mark_stats.lock().unwrap();
            stats.record(std::panic::Location::caller(), set.mask());
            if let Some(summary) = stats.take_due(Instant::now()) {
                tracing::debug!("dirty marks, last minute: {summary}");
            }
        }
    }

    /// Wakes the render loop for a render after its short debounce (a permit is kept when the
    /// loop is busy, so no wake is lost).
    fn wake_render(&self) {
        self.render_wake.notify_one();
    }

    /// The delivery option for the next message: `level` when `on`, else Standard.
    fn set_importance(&self, on: bool, level: Importance) {
        self.view.lock().unwrap().importance = if on { level } else { Importance::Standard };
    }

    /// Starts only the render loop (demo mode: no network).
    pub fn start_offline(self: &Arc<Self>) {
        self.offline.store(true, Ordering::Relaxed);
        self.start_calendar_offline();
        self.push_prefs();
        self.start_people();
        self.start_apps();
        #[cfg(feature = "calls")]
        self.start_calls_demo();
        let e = self.clone();
        tokio::spawn(async move { e.render_loop().await });
    }

    /// Starts background loops: render, live events, periodic token persistence.
    pub fn start(self: &Arc<Self>) {
        self.start_local();
        self.start_online();
    }

    /// Starts from the saved chats, before the session is refreshed: only the render loop and
    /// the saved calendar. This is the start of every account that has run before (the window
    /// paints from its database while the tokens are refreshed in the background), and of a
    /// start that could not reach Microsoft. Sends wait in the outbox, as when the connection
    /// drops later; [`Engine::go_online`] starts the rest once the session is refreshed. A
    /// non-empty `notice` is shown as an info banner (an empty one is a normal start, not a
    /// failure).
    pub fn start_cached(self: &Arc<Self>, notice: &str) {
        self.connected.store(false, Ordering::Relaxed);
        self.ui.connected(false);
        if !notice.is_empty() {
            self.ui.info(notice.into());
        }
        self.start_local();
    }

    /// The session was refreshed after a [`Engine::start_cached`]: saves the (rotated) token and
    /// runs the online start-up (outbox, sync, live connection, ...). What `start_cached`
    /// started (render loop, saved calendar) is not started again: [`Engine::start`] is the
    /// local part followed by the same online part.
    pub async fn go_online(self: &Arc<Self>) {
        let cfg = self.cfg.lock().unwrap().clone();
        self.token_saver.save(&cfg, &self.client).await;
        self.connected.store(true, Ordering::Relaxed);
        self.ui.connected(true);
        self.start_online();
        // The chat restored before the refresh could not read from the service yet.
        self.chat_online_reads();
        // Photos asked for before the refresh were forgotten (`fetch_avatar`): drawing the
        // views again asks for them again.
        self.mark(|d| {
            d.chats = true;
            d.messages = true;
            d.header = true;
        });
        crate::start_timing::mark(crate::start_timing::Stage::Online);
    }

    /// What needs no network: preferences, the render loop and the saved calendar.
    fn start_local(self: &Arc<Self>) {
        crate::support::watchdog::start_runtime();
        self.push_prefs();
        self.mcp_access_start();
        self.speech_start();
        self.load_saved_calendar();
        // The learned ticket ids, before the first message is drawn.
        self.tickets_start();
        let e = self.clone();
        tokio::spawn(async move { e.render_loop().await });
    }

    fn start_online(self: &Arc<Self>) {
        use account_gate::Subsystem as S;
        let personal = self.client.is_personal();
        let on = |s| account_gate::starts(personal, s);
        if personal {
            tracing::info!("personal account: starting the chat subsystems only");
        }
        if on(S::People) {
            self.start_people();
        }
        if on(S::Apps) {
            self.start_apps();
        }
        if on(S::Manage) {
            self.start_manage();
        }
        if on(S::Calls) {
            self.calls.start();
            #[cfg(feature = "calls")]
            self.start_calls();
        }
        if on(S::NotifyPrefs) {
            self.start_notify_prefs();
        }
        if on(S::CacheUpkeep) {
            self.start_cache_upkeep();
        }
        // Teams' original sounds: what is missing is downloaded in the background.
        sounds::fetch_teams_sounds();
        if on(S::MyPhoto) {
            self.start_my_photo();
        }
        if on(S::MyPresence) {
            self.start_my_presence();
            // It sets my status, so it runs where my presence does.
            self.start_prayer_status();
        }
        if on(S::PeoplePresence) {
            self.start_people_presence();
            self.start_status_back();
        }
        if on(S::Reminders) {
            self.start_reminders();
        }
        // "Waiting on me" runs for every account kind (Teams free counts in the default hours).
        self.start_waiting();
        self.start_held_replies();
        if on(S::MuteExpiry) {
            self.start_mute_expiry();
        }
        if on(S::OngoingCalls) {
            self.start_ongoing_calls();
        }
        // The accounts and organizations that are not open: their unread counts and
        // notifications.
        self.start_other_accounts();
        if on(S::Live) {
            let e = self.clone();
            tokio::spawn(async move { e.live_loop().await });
        }
        if on(S::Calendar) {
            self.start_calendar();
        }
        let e = self.clone();
        tokio::spawn(async move {
            let mut day = local_day();
            loop {
                // Shorter than the 300 s refresh margin, so tokens never lapse while idle. A
                // rejected session is not handled here: the client marks it lost, and the app
                // signs in again (`main::run_engine`).
                tokio::time::sleep(Duration::from_secs(240)).await;
                match e.client.ensure_fresh().await {
                    // Written only when the refresh token changed (`token_save`).
                    Ok(()) => {
                        let cfg = e.cfg.lock().unwrap().clone();
                        e.token_saver.save(&cfg, &e.client).await;
                    }
                    Err(err) => tracing::debug!(%err, "periodic token refresh failed"),
                }
                // The Activity badge follows what other Teams clients read, even if the push
                // that says so never reaches us.
                e.on_activity_event();
                // The chat list and the Activity feed name the day of a row ("Yesterday", a
                // weekday): they are drawn again when the day turns, not on every tick.
                let today = local_day();
                if today != day {
                    day = today;
                    e.mark(|d| d.chats = true);
                }
            }
        });
        if on(S::Activity) {
            let e = self.clone();
            tokio::spawn(async move {
                if let Err(err) = e.activity_refresh().await {
                    tracing::warn!(%err, "activity feed load failed");
                }
            });
        }
        let e = self.clone();
        tokio::spawn(async move {
            // Messages left in the outbox by the last run go out first.
            e.flush_outbox(true).await;
            match e.sync_at_start().await {
                Ok(()) => {
                    e.ui.synced();
                    // Once per account: the Linear links already in the cache teach the ticket
                    // ids their workspace.
                    e.tickets_backfill().await;
                    e.probe_saved_list().await;
                }
                Err(err) => {
                    tracing::error!(%err, "initial sync failed");
                    e.ui.banner(format!("Sync failed: {err}"));
                }
            }
        });
    }

    /// Runs a command in the background. Quick local ones run inline, so they stay ordered with the
    /// command that follows them (a draft edit must land before the chat switch that flushes it).
    /// The call commands take their own lane, in order, and each store's commands take the
    /// store's lane (`in_order`).
    pub fn dispatch(self: &Arc<Self>, cmd: Cmd) {
        trail::log(&cmd);
        match cmd {
            Cmd::DraftEdited(text) => self.draft_edited(text),
            Cmd::NoteEdited(text) => self.note_edited(text),
            // Before the command it comes with (an attach, a GIF, a recording from that box).
            Cmd::ComposeTo(to) => self.set_compose_to(to),
            // Only flags change: an Esc right after the key press sees the dictation it started.
            Cmd::Dictation(c) => self.dictation_cmd(c),
            // Only reads, and the switch waits for it: answered at once.
            Cmd::InFlight => self.answer_in_flight(),
            // Its own task: it waits on the calls' hang-ups.
            Cmd::Quit(done) => {
                let e = self.clone();
                tokio::spawn(async move { e.quit(done).await });
            }
            // In order with the Send that follows it.
            Cmd::SetImportant(on) => self.set_importance(on, Importance::Important),
            Cmd::SetUrgent(on) => self.set_importance(on, Importance::Urgent),
            // The call window, the 1:1 ringing flows and the Calls page share the call state.
            // A chat switch changes the view before it waits: every command after it sees the
            // new chat (`in_order::start_now`).
            cmd @ (Cmd::SelectChat(_) | Cmd::SelectChannel(..)) => {
                in_order::start_now(Box::pin(self.clone().handle(cmd)));
            }
            cmd @ Cmd::Call(_) => self.in_order(cmd),
            #[cfg(feature = "calls")]
            cmd @ (Cmd::DirectCall(_) | Cmd::CallsPage(_)) => self.in_order(cmd),
            cmd => match in_order::store_lane(&cmd) {
                Some(lane) => self.in_store_lane(lane, cmd),
                None => {
                    tokio::spawn(self.clone().handle(cmd));
                }
            },
        }
    }

    pub async fn handle(self: Arc<Self>, cmd: Cmd) {
        if let Err(err) = self.clone().handle_inner(cmd).await {
            self.command_failed(err);
        }
    }

    fn command_failed(&self, err: anyhow::Error) {
        tracing::warn!(%err, "command failed");
        if !self.offline.load(Ordering::Relaxed) {
            self.ui
                .banner(crate::support::error_text::shown_error(&err));
        }
    }

    async fn handle_inner(self: Arc<Self>, cmd: Cmd) -> anyhow::Result<()> {
        match cmd {
            Cmd::RetryLogin => {}
            Cmd::SelectChat(id) => self.open(id, None).await?,
            Cmd::SelectChannel(id, title) => self.open(id, Some(title)).await?,
            Cmd::ToggleTeam(i) => {
                let mut v = self.view.lock().unwrap();
                if let Some(id) = v.teams_order.get(i).cloned()
                    && !v.collapsed_teams.remove(&id)
                {
                    v.collapsed_teams.insert(id);
                }
                crate::window_state::remember_collapsed_teams(&v.collapsed_teams);
                drop(v);
                self.mark(|d| d.teams = true);
            }
            Cmd::ToggleFavorite(id) => self.toggle_favorite(&id).await?,
            Cmd::SetFilter(f) => {
                self.view.lock().unwrap().filter = f;
                self.mark(|d| d.chats = true);
            }
            Cmd::Search(q) => {
                self.view.lock().unwrap().search = q;
                self.mark(|d| d.chats = true);
            }
            Cmd::Send(text, subject) => self.send_from(None, text, subject).await?,
            Cmd::QuickReply(target, text) => {
                // The card in the window: its reply box has its own mention picks.
                let picked = self.take_box_mentions(mentions::TOAST_BOX);
                self.quick_reply_with(&target, &text, &picked).await?
            }
            Cmd::TypingTick => {
                let target = {
                    let mut v = self.view.lock().unwrap();
                    let due = v
                        .last_typing_sent
                        .is_none_or(|t| t.elapsed() > Duration::from_secs(15));
                    let target = v.compose_conv().filter(|_| due);
                    if target.is_some() {
                        v.last_typing_sent = Some(Instant::now());
                    }
                    target
                };
                if let Some(c) = target {
                    let _ = self.client.send_typing(&c).await;
                }
            }
            Cmd::LoadOlder => self.load_older().await?,
            Cmd::LoadNewer => self.load_newer().await?,
            Cmd::JumpNewest => {
                let had_new = {
                    let mut v = self.view.lock().unwrap();
                    v.back_to_newest();
                    std::mem::take(&mut v.new_count) > 0
                };
                if had_new {
                    self.ui.new_count(0);
                }
                self.mark(|d| {
                    d.messages = true;
                    d.scroll = true;
                });
            }
            Cmd::RowsShown(top, bottom) => self.rows_shown(top, bottom),
            Cmd::React(id, key) => self.react(&id, &key).await?,
            Cmd::Reply(id) => {
                let row = self.store.lock().unwrap().message(&id)?;
                if let Some(r) = row {
                    self.ui
                        .reply_bar(self.sender_display_name(&r), reply_preview(&r), false);
                    let mut v = self.view.lock().unwrap();
                    if v.editing.take().is_some() {
                        self.ui.inline_edit(String::new(), String::new());
                    }
                    v.reply_to = Some(r);
                    drop(v);
                    self.schedule_draft_save();
                }
                self.ui.focus();
            }
            Cmd::Edit(id) => {
                let row = self.store.lock().unwrap().message(&id)?;
                // A voice message or video clip is not edited (Teams refuses): its editor would
                // hold only the card's fallback text.
                let row = row.filter(|r| !msg_memo::has_clip(&r.content_html));
                if let Some(r) = row.filter(|r| r.sender_mri == self.me) {
                    // Only the author's own text is edited; a forwarded or quoted message is kept.
                    // The text comes back in the composer's own source (bold, lists, links), so
                    // sending it again gives the same message.
                    let split = ::render::split_quote_blocks(&r.content_html);
                    let text = ::render::composer_source(&::render::parse_rich_html(&split.body));
                    let images = ::render::image_blocks(&split.body);
                    let text = self.restore_edit_mentions(&r, text);
                    // The editor is in the message's row; a reply bar over the composer would
                    // be for a reply this edit drops.
                    self.ui.reply_bar(String::new(), String::new(), false);
                    self.ui.inline_edit(r.id.clone(), text);
                    let mut v = self.view.lock().unwrap();
                    v.reply_to = None;
                    v.editing = Some(r.id);
                    v.edit_quotes = (split.before, split.after);
                    v.edit_images = images;
                }
            }
            Cmd::SaveEdit(text) => {
                if self.view.lock().unwrap().editing.is_some() {
                    self.send_from(None, text, String::new()).await?;
                } else {
                    self.ui.inline_edit(String::new(), String::new());
                }
            }
            Cmd::CancelReply => {
                let mut v = self.view.lock().unwrap();
                v.reply_to = None;
                v.reply_gone += 1;
                let was_editing = v.editing.take().is_some();
                drop(v);
                if was_editing {
                    // The composer was left as it was; only the editor in the row goes.
                    self.ui.inline_edit(String::new(), String::new());
                }
                self.ui.reply_bar(String::new(), String::new(), false);
                self.schedule_draft_save();
            }
            Cmd::Delete(id) => {
                let conv = self.current_target();
                if let Some(conv) = conv {
                    // Kept for "Undo": the local row loses its content.
                    let row = self.store.lock().unwrap().message(&id)?;
                    self.client.delete_message(&conv, &id).await?;
                    self.store.lock().unwrap().delete_message_local(&id)?;
                    self.mark(|d| d.messages = true);
                    if let Some(row) = row {
                        self.undo.lock().unwrap().keep(conv.clone(), row.clone());
                        self.offer_undo(
                            undo::Undo::Delete {
                                conv,
                                row: Box::new(row),
                            },
                            "Message deleted",
                        );
                    }
                }
            }
            Cmd::Undo(token) => self.undo_cmd(token).await?,
            Cmd::OpenUrl(url) => self.open_url(&url).await?,
            // Boxed: a link to a message reaches `handle` again through the thread it opens.
            Cmd::OpenLink(raw) => Box::pin(self.open_link(&raw)).await?,
            Cmd::OpenThread(root) => {
                {
                    let mut v = self.view.lock().unwrap();
                    v.thread_root = Some(root.clone());
                    v.limit = PAGE;
                    v.window = Window::Newest;
                    v.older_done = false;
                    v.at_bottom = true;
                }
                self.mark(|d| {
                    d.header = true;
                    d.messages = true;
                    d.scroll = true;
                });
                let conv = self.view.lock().unwrap().current.clone();
                if let Some(c) = conv {
                    let page = self
                        .client
                        .messages(&format!("{c};messageid={root}"), None, 100)
                        .await?;
                    self.store_messages(
                        &page
                            .messages
                            .into_iter()
                            .filter(|m| m.id != root)
                            .collect::<Vec<_>>(),
                        Some(&root),
                    );
                    self.mark(|d| {
                        d.messages = true;
                        d.scroll = true;
                    });
                }
            }
            Cmd::CloseThread => {
                {
                    let mut v = self.view.lock().unwrap();
                    v.thread_root = None;
                    v.at_bottom = true;
                }
                self.mark(|d| {
                    d.header = true;
                    d.messages = true;
                    d.scroll = true;
                });
            }
            Cmd::AttachImage => self.attach_image().await?,
            Cmd::AttachFile => self.attach_file().await?,
            Cmd::CopyLink(id) => self.copy_link(&id)?,
            Cmd::ToggleSave(id) => self.toggle_save(&id).await?,
            Cmd::SetImportant(on) => self.set_importance(on, Importance::Important),
            Cmd::SetUrgent(on) => self.set_importance(on, Importance::Urgent),
            Cmd::Scheduled(c) => self.scheduled_cmd(c).await?,
            Cmd::Pin(id) => self.pin(&id).await?,
            Cmd::MarkUnread(id) => self.mark_unread_from(&id).await?,
            Cmd::ForwardBegin(id) => self.forward_begin(id)?,
            Cmd::ForwardSearch(q) => self.forward_search(q)?,
            Cmd::ForwardToggle(id) => self.forward_toggle(&id)?,
            Cmd::ForwardSend(note) => self.forward_send(&note).await?,
            Cmd::ForwardCancel => {
                self.view.lock().unwrap().forward = None;
                // What was picked for the note goes with the dialog.
                self.take_box_mentions(mentions::FORWARD_BOX);
            }
            Cmd::SelectBegin(id) => self.select_begin(&id),
            Cmd::ToggleSelect(id) => self.toggle_select(&id),
            Cmd::SelectCancel => self.select_cancel(),
            Cmd::AtBottom(at_bottom) => {
                let mut v = self.view.lock().unwrap();
                // The end of a window anchored on an older message is not the newest message: the
                // window is left as it is (only "Jump to newest" or its newer end reaching the
                // newest row turns it back), and messages arriving meanwhile are still counted.
                let at_bottom = at_bottom && !v.window.is_anchored();
                v.at_bottom = at_bottom;
                // Back at the newest message after paging far back: the window shrinks to the
                // newest page (the rows above the view go; the view does not move).
                let trim = at_bottom && v.thread_root.is_none() && v.limit > TRIM_ABOVE;
                if trim {
                    v.limit = PAGE;
                    v.older_done = false;
                }
                let new_count = at_bottom && v.new_count > 0;
                if new_count {
                    v.new_count = 0;
                }
                drop(v);
                if new_count {
                    self.ui.new_count(0);
                }
                if trim {
                    self.mark(|d| d.messages = true);
                }
            }
            Cmd::RetrySend(id) => self.retry_send(&id).await?,
            Cmd::DiscardSend(id) => self.discard_send(&id)?,
            Cmd::MarkChatUnread(id) => self.mark_chat_unread(&id).await?,
            Cmd::MarkAllRead => self.mark_all_read().await?,
            Cmd::Calendar(c) => self.calendar_cmd(c).await?,
            Cmd::Activity(c) => self.activity_cmd(c).await?,
            // Boxed: a search result opens a chat through `handle` again.
            Cmd::Find(c) => Box::pin(self.find_cmd(c)).await?,
            Cmd::People(c) => self.people_cmd(c).await?,
            Cmd::Teams(c) => self.manage_cmd(c).await?,
            // Selection and view changes: no network, so they finish within the lane's first step.
            Cmd::Drive(c) if c.is_instant() => self.drive_instant(c),
            Cmd::Drive(c) => self.drive_cmd(c).await?,
            Cmd::Viewer(c) => self.file_viewer_cmd(c).await,
            Cmd::Settings(c) => self.settings_cmd(c).await?,
            Cmd::Engage(c) => self.engage_cmd(c).await?,
            Cmd::Gif(c) => self.gif_cmd(c).await?,
            Cmd::Lists(c) => self.lists_cmd(c).await?,
            Cmd::Channels(c) => self.channel_cmd(c).await?,
            Cmd::Media(c) => self.media_cmd(c).await?,
            Cmd::Apps(c) => self.apps_cmd(c).await?,
            // Boxed: the notification's "Open" opens a chat through `handle` again.
            Cmd::Remind(c) => Box::pin(self.remind_cmd(c)).await?,
            Cmd::Waiting(c) => self.waiting_cmd(c),
            Cmd::Voice(c) => Box::pin(self.voice_cmd(c)).await?,
            Cmd::Speech(c) => Box::pin(self.speech_cmd(c)).await?,
            Cmd::Dictation(c) => self.dictation_cmd(c),
            Cmd::Clip(c) => Box::pin(self.clip_cmd(c)).await?,
            Cmd::SendLoop(html) => self.send_loop(html).await?,
            Cmd::Call(c) => in_order::finish(self.call_cmd(c)?).await?,
            Cmd::MeetingOptions(c) => self.meeting_options_cmd(c).await,
            #[cfg(feature = "calls")]
            Cmd::DirectCall(c) => self.direct_call_cmd(c)?,
            #[cfg(feature = "calls")]
            Cmd::CallsPage(c) => in_order::finish(self.calls_page_cmd(c)?).await?,
            Cmd::ComposerApps(c) => self.composer_apps_cmd(c).await?,
            Cmd::PasteImage => self.paste_image().await?,
            Cmd::AddFile(path) => self.add_file(path).await?,
            Cmd::RemoveAttachment(i) => self.remove_attachment(i),
            Cmd::DraftEdited(text) => self.draft_edited(text),
            Cmd::NoteEdited(text) => self.note_edited(text),
            Cmd::ComposeTo(to) => self.set_compose_to(to),
            // Starts `claude`: off the lane, so the other AI access commands are not held up.
            Cmd::McpAccess(McpAccessCmd::ConnectSetup) => {
                tokio::spawn(
                    self.clone()
                        .ai_app_setup(ai_app_setup::SetupKind::ClaudeCode),
                );
            }
            Cmd::McpAccess(McpAccessCmd::ConnectSetupDesktop) => {
                tokio::spawn(
                    self.clone()
                        .ai_app_setup(ai_app_setup::SetupKind::ClaudeDesktop),
                );
            }
            Cmd::McpAccess(c) => self.mcp_access_cmd(c),
            Cmd::Quit(done) => self.quit(done).await,
            Cmd::InFlight => self.answer_in_flight(),
            Cmd::SetEnterSends(on) => {
                self.cfg.lock().unwrap().enter_sends = on;
                self.save_cfg();
            }
            Cmd::ClearMediaCache => self.clear_media_cache_cmd().await?,
            Cmd::ClearAllCache => self.clear_all_cache_cmd().await?,
            Cmd::EmojiUsed(ch) => {
                {
                    let mut cfg = self.cfg.lock().unwrap();
                    cfg.recent_emoji.retain(|e| e != &ch);
                    cfg.recent_emoji.insert(0, ch);
                    cfg.recent_emoji.truncate(RECENT_EMOJI);
                }
                self.save_cfg();
                self.push_prefs();
            }
            Cmd::SetSkinTone(tone) => {
                self.cfg.lock().unwrap().skin_tone = tone;
                self.save_cfg();
                self.push_prefs();
            }
        }
        Ok(())
    }

    /// Tells the UI the saved composer preferences.
    fn push_prefs(&self) {
        let cfg = self.cfg.lock().unwrap();
        self.ui
            .prefs(cfg.enter_sends, cfg.skin_tone, cfg.recent_emoji.clone());
    }

    pub(crate) fn config(&self) -> session::Config {
        self.cfg.lock().unwrap().clone()
    }

    pub(crate) fn my_name(&self) -> &str {
        &self.my_name
    }

    /// Refreshes the stored session's tokens (an offline start trying again).
    pub(crate) async fn refresh_session(&self) -> teams_proto::Result<()> {
        self.client.sign_in_stored().await
    }

    /// A new sign-in takes over the session every part of the engine uses.
    pub(crate) async fn adopt_sign_in(&self, client: Client) {
        self.client.adopt(client).await;
    }

    /// True while Microsoft rejects the session the engine runs on (`Client::session_lost`):
    /// any refresh found it, and nothing asks for tokens until a new sign-in is adopted.
    pub(crate) fn session_lost(&self) -> tokio::sync::watch::Receiver<bool> {
        self.client.session_lost()
    }

    /// Saves the refresh token of a sign-in adopted while the app runs, so a restart does not
    /// find the rejected one. Demo mode has no session to save.
    pub(crate) async fn save_session(&self) {
        if self.offline.load(Ordering::Relaxed) {
            return;
        }
        let cfg = self.cfg.lock().unwrap().clone();
        self.token_saver.save(&cfg, &self.client).await;
    }

    /// Writes the config file. Demo mode has no config of its own, so it never touches the real one.
    fn save_cfg(&self) {
        if self.offline.load(Ordering::Relaxed) {
            return;
        }
        let cfg = self.cfg.lock().unwrap().clone();
        let saved = session::Paths::new().and_then(|p| p.save_app_prefs(&cfg));
        if let Err(err) = saved {
            tracing::warn!(%err, "saving config failed");
        }
    }

    /// Conversation id messages are sent to (channel thread aware).
    fn current_target(&self) -> Option<String> {
        let v = self.view.lock().unwrap();
        let c = v.current.clone()?;
        Some(match &v.thread_root {
            Some(r) => format!("{c};messageid={r}"),
            None => c,
        })
    }

    fn current_target_locked(&self, v: &View) -> Option<String> {
        let c = v.current.clone()?;
        Some(match &v.thread_root {
            Some(r) => format!("{c};messageid={r}"),
            None => c,
        })
    }

    /// Where a message box sends: `to` (a second chat's box, never a thread), or the open chat
    /// (in its thread when one is open).
    fn box_target_locked(&self, v: &View, to: Option<&str>) -> Option<String> {
        match to {
            Some(c) => Some(c.to_owned()),
            None => self.current_target_locked(v),
        }
    }

    /// Where the message box in use sends (`View.compose_to`, else the open chat).
    fn compose_target(&self) -> Option<String> {
        let v = self.view.lock().unwrap();
        self.box_target_locked(&v, v.compose_to.as_deref())
    }

    /// The message box in use changed (`Cmd::ComposeTo`): the chips, the images in the text and
    /// the apps picker's cards shown are now those of the chat that box writes to.
    fn set_compose_to(self: &Arc<Self>, to: Option<String>) {
        let thread = {
            let mut v = self.view.lock().unwrap();
            if v.compose_to == to {
                return;
            }
            let old = std::mem::replace(&mut v.compose_to, to);
            old.iter()
                .chain(v.compose_to.iter())
                .any(|c| channels::is_thread_box(c))
        };
        // The send time is chosen in the main window's shared `SendStore`: the thread panel's box
        // and the box it takes over from (or gives back to) never schedule with the other's time.
        if thread {
            self.ui.schedule_choice(None);
        }
        self.push_attachments();
        self.ca_follow_compose();
    }

    /// A second chat's box went away (its pane or window closed, or it shows another chat): the
    /// box in use is the open chat's again if it was that one, or follows it to `next`.
    pub(super) fn second_box_gone(self: &Arc<Self>, conv: &str, next: Option<String>) {
        let was = self.view.lock().unwrap().compose_to.as_deref() == Some(conv);
        if was {
            self.set_compose_to(next);
        }
    }

    #[cfg(test)]
    pub(crate) fn compose_to_for_test(&self) -> Option<String> {
        self.view.lock().unwrap().compose_to.clone()
    }
}
