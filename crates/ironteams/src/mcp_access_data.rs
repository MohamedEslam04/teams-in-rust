//! The plain view data of the AI access feature (docs/designs/mcp-access-control.md): what the
//! backend (`backend::mcp_access`) hands to the UI (`ui::mcp_access`, the `AiAccessStore` global
//! in `ui/organisms/ai_access.slint`). No Slint types, so the backend can build it without the UI.

/// A conversation's level as the UI names it: `blocked`, `read`, `read_draft` or `read_reply`.
pub const BLOCKED: &str = "blocked";
pub const READ: &str = "read";
pub const READ_DRAFT: &str = "read_draft";
/// The AI also answers there without asking (chats only, docs/designs/mcp-auto-reply.md).
pub const READ_REPLY: &str = "read_reply";

/// What the message boxes of a chat did with a held reply (`UiHandle::held_reply`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeldBox {
    /// Every box that shows the chat was empty and holds the text now.
    Placed,
    /// A box that shows the chat has text or the keyboard: nothing was touched.
    InUse,
    /// No box shows the chat.
    NotShown,
}

/// One conversation above Blocked, for the overview.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AiAccessRow {
    pub id: String,
    pub title: String,
    /// `read`, `read_draft` or `read_reply`.
    pub level: String,
    /// "last read by AI: <time>" text, empty when the log has no read of it.
    pub last_read: String,
    /// Its "AI may open attachments" switch is on.
    pub attachments: bool,
    /// A channel: the same levels and attachments switch as a chat.
    pub channel: bool,
}

/// Everything the AI access controls show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AiAccessData {
    pub master_paused: bool,
    pub account_paused: bool,
    pub calendar_people: bool,
    /// The conversation the chip and popover talk about (the open chat or channel, or the row
    /// whose menu was opened), and its level (`blocked`, `read`, `read_draft`, `read_reply`; a
    /// channel is never `read_reply`).
    pub target_id: String,
    pub target_level: String,
    /// The target's "AI may open attachments" switch is on (only ever with a level).
    pub target_attachments: bool,
    /// The meeting chat the calendar event view's control talks about, its level and its
    /// attachments switch (which a meeting's transcript also needs).
    pub meeting_id: String,
    pub meeting_level: String,
    pub meeting_attachments: bool,
    /// Conversations above Blocked, for the overview.
    pub rows: Vec<AiAccessRow>,
    /// The text of the copy-only connect dialog.
    pub connect_text: String,
    pub account_label: String,
    /// The Team menu's "Let AI read all channels…" waiting for its confirmation: the team's
    /// name, and the names and number of its channels that are still Blocked (empty and 0 when
    /// nothing waits).
    pub bulk_team: String,
    pub bulk_names: Vec<String>,
    pub bulk_count: usize,
    /// The last bulk change can be undone.
    pub can_undo_bulk: bool,
    /// Is an AI app set up on this computer: `none`, `set-up` (an app's configuration names the
    /// server) or `used` (the server has been used); the apps in words ("Claude Code"), and how
    /// long ago it was last used ("5 minutes ago", "" when never).
    pub app_state: String,
    pub app_names: String,
    pub app_used: String,
    /// `claude` was found, so "Set up Claude Code" can run it; Claude Desktop was found, so
    /// "Set up Claude Desktop" can write its settings.
    pub can_setup: bool,
    pub can_setup_desktop: bool,
    /// The prompt that lets Claude Code set the server up itself.
    pub setup_prompt: String,
    /// "Set up Claude Code" is running; the answer of the last one (`setup_result` empty when
    /// none) and whether it worked.
    pub setup_busy: bool,
    pub setup_ok: bool,
    pub setup_result: String,
}
