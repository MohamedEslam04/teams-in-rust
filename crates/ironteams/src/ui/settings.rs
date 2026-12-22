//! UI-thread side of Settings and the profile menu: fills the `SettingsStore` global, applies the
//! appearance and accessibility preferences to the `Theme` global (live, including desktop portal
//! changes), saves local preferences, and turns Teams changes into dry runs.
//!
//! Nothing here talks to Teams. Reads go through the engine (`SettingsCmd::Load`); every Teams
//! write is built as a `PlannedRequest` and sent by the engine (`SettingsCmd::Apply`), which then
//! reads the settings again. Without an engine (tests) a write stays a dry run, logged and shown.
//!
//! Commands from `SettingsStore.command(name, argument)`:
//! open, close, page, query, profile, theme, theme-pick, theme-mode, theme-slot, theme-time,
//! reset-theme, look-pick, look-set, look-keep, look-revert, look-reset, look-save-as, look-rename,
//! look-delete, look-use-theme, look-sheet-close (`look.rs`), font-code, font-ui, theme-new, theme-edit, theme-import, theme-copy, theme-rename, theme-delete,
//! editor-hex, editor-lch, editor-name, editor-keep, editor-save, editor-cancel (`themes.rs`),
//! accent, show-avatars, show-timestamps, show-reactions,
//! font-step, font-scale, skin-tone,
//! language, date-format, time-format, time-zone, startup, renderer, high-contrast, reduced-motion,
//! larger-text, a11y, rail-move, rail-show, rail-auto, notify, pause, test-notification, privacy, unblock, priority-remove,
//! speaker, mic, camera, noise-level (auto/high/low/off), noise-suppression, echo-cancellation, all-devices, test-sound, mic-test,
//! call-feedback, push-to-talk, ringtone, ringtone-preview, ringtone-file, message-sound, message-sound-preview,
//! message-sound-file, urgent-sound, urgent-sound-preview, teams-sounds, open-files, perm, switch-account, switch-org, switch-confirm, switch-cancel, add-account-start, add-account-cancel, add-account-open-url, add-account-copy-code, add-account-switch, remove-account,
//! refresh-license, restart, sign-out, view-account, report-problem, check-now,
//! release-notes, status, work-location, status-note, notification-style, banner-photo, banner-actions, notify-sound,
//! meeting-chat, check-spelling, spell-language-add, spell-language-remove, enter-shows,
//! confirm-leave, prayer-on, prayer-city, prayer-start, prayer-lasts, desktop-call-window, desktop-call-place, dictation, quiet-on, quiet-day, quiet-start, quiet-end, focus,
//! focus-duration, keyword-add, keyword-remove, open-chat-at, jump-in-list, link-previews, photo-change,
//! photo-remove, check-updates-menu, beta-updates, crash-reports, restart-update,
//! media-cache-limit, clear-media-cache, clear-all-cache, delete-update-backups, call-rule
//! (`call_rules.rs`).

use super::{UiHandle, emoji_model, model, rgba};
use crate::backend::Cmd;
use crate::backend::call_feedback::Ask;
use crate::backend::expiry;
use crate::backend::people_presence;
use crate::backend::prayer::{self, PrayerPrefs, cities};
use crate::backend::ringtone::RingtoneChoice;
use crate::backend::settings::{
    self as st, DeviceLists, Local, Look, Oof, OofForm, OpenFilesIn, ServerData, SettingsCmd,
};
use crate::backend::sounds::teams_assets::Slot;
use crate::backend::sounds::{self, Kind as SoundKind};
use crate::update_check::{self, Release};
use crate::updater::{self, Event, Phase};
use crate::{
    AppWindow, AppsStore, RailFixed, ReportSentRow, SAccount, SAdjusted, SAppPerm, SBaseRow,
    SDevice, SEntry, SFind, SNotify, SOption, SOrg, SPairRow, SPerson, SPrayer, STheme, SToggle,
    SettingsStore, Theme,
};
use app_store::DevicePermission;
use appearance::{PortalChange, PortalSettings, Rgb};
use session::OpenChatAt;
use slint::{ComponentHandle, ModelRc, SharedString};
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use teams_proto::user_settings::{
    ContactList, Delivery, Kind, MeetingChatMode, NotificationSettings, PrivacyFlag, SoundField,
};

mod hooks;
pub use hooks::*;
mod install;
pub use install::*;
mod push;
pub(super) use push::*;
// The UI tests play desktop portal changes.
#[cfg(test)]
pub(crate) use push::portal_changed;
#[cfg(test)]
pub(crate) use push::{apply_look, size_tokens_read};
mod issue;
mod misc;
use misc::*;
mod updates;
pub use updates::*;
mod command;
use command::*;
mod call_rules;
use call_rules::*;
mod add;
mod fonts;
mod look;
mod switch;
mod themes;
pub use themes::route_theme_preview;

/// Polls a running microphone test; `None` when there is no new reading.
pub type MicPoll = Box<dyn FnMut() -> Option<f32>>;

/// Opens a microphone (`None`: the default one) for the level meter. Blocking (it asks the sound
/// server): it runs on the meter's worker thread, never on the UI thread.
pub type OpenMic = Arc<dyn Fn(Option<&str>) -> Result<MicPoll, String> + Send + Sync>;

struct Ctl {
    env: SettingsEnv,
    local: Local,
    portal: Option<PortalSettings>,
    server: Option<ServerData>,
    tx: Option<tokio::sync::mpsc::UnboundedSender<Cmd>>,
    last_load: Option<Instant>,
    dry_runs: Vec<String>,
    lists: Option<DeviceLists>,
    listing: bool,
    mic: Option<slint::Timer>,
    /// The worker that listens to the microphone while `mic` runs.
    mic_probe: crate::support::meter::Probe,
    /// An update check is running.
    checking: bool,
    /// The one automatic check of this start has been made.
    update_auto_done: bool,
    /// The release page of the newer version found, for "Release notes".
    update_url: Option<String>,
    /// Self-updates (Velopack installs): the state and the schedule.
    updater: updater::Core,
    /// Runs the automatic update checks (kept alive here).
    _update_timer: Option<slint::Timer>,
    /// When the download behind the top bar chip started, or the apply that failed: an update
    /// attempt that "Update failed" may report (`updates::push_update_chip`). `None` for a check.
    update_dl_since: Option<Instant>,
    /// The failed update has been shown in the top bar already.
    update_failed_shown: bool,
    /// Shows a download that has lasted a second, or hides "Update failed" after 10 s.
    update_chip_timer: slint::Timer,
    /// What the button of the banner does.
    banner_action: BannerAction,
    /// "When I open a chat take me to", as the engine has it.
    open_chat_at: OpenChatAt,
    /// The status picked here with an end ("Reset status after"): `(availability, end ms)`, for
    /// the "Until 3:45 PM" line while the service still reports that status.
    status_until: Option<(String, i64)>,
    /// What the menu showed before a status pick (presence, activity, its "Until" line), put back
    /// when the service refuses the change.
    status_before: Option<(String, String, String)>,
    /// The account switch being decided (`switch`).
    switching: Option<switch::Pending>,
    /// The "Add account" sign-in being shown (`add`).
    adding: Option<add::Adding>,
    /// The live unread counts of the other accounts and organizations
    /// (`backend::other_accounts`), shown over the counts saved in the config.
    others: Vec<crate::backend::other_accounts::Badge>,
    /// The last look applied to the windows (`look_changed`), `None` before the first.
    last_look: Option<Look>,
    /// The active account's label (`session::Config.account`): its own theme wins over the app
    /// choice. Known at start; switching accounts restarts IronTeams.
    account: Option<String>,
    /// The theme and style fallbacks already logged, so each is logged once.
    logged_fallbacks: HashSet<appearance::Fallback>,
    /// The style clamps already logged (role, from, to), so each is logged once.
    logged_clamps: HashSet<(&'static str, i32, i32)>,
    /// Runs `look_changed` once a minute while a schedule picks the theme.
    schedule_timer: Option<slint::Timer>,
    /// The custom theme being edited or previewed (`themes.rs`).
    editor: Option<themes::Editor>,
    /// The count of a look being tried (`look.rs`).
    trial: look::Trial,
}

/// What the button of the banner does, for the banners Settings shows.
#[derive(Debug, Clone, PartialEq, Eq)]
enum BannerAction {
    None,
    ReleaseNotes,
    GoBack(String),
    /// Download ffmpeg (Linux, `backend::ffmpeg_tool`).
    DownloadFfmpeg,
    /// Undo the delete or hide that the notice with this number offers (`backend::undo`).
    Undo(u64),
    /// A call link's chat offers the call (`backend::deep_link`): the button places it.
    #[cfg(feature = "calls")]
    Dial(crate::backend::DirectCallCmd),
}

type Shared = Rc<RefCell<Ctl>>;

thread_local! {
    static CTL: RefCell<Option<Shared>> = const { RefCell::new(None) };
}

fn ctl() -> Option<Shared> {
    CTL.with(|c| c.borrow().clone())
}

/// How many theme fallbacks were logged (each one once).
#[cfg(test)]
pub(crate) fn logged_fallback_count() -> usize {
    ctl().map_or(0, |c| c.borrow().logged_fallbacks.len())
}

fn s(v: impl Into<SharedString>) -> SharedString {
    v.into()
}
