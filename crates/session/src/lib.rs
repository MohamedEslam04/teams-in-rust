//! Session persistence for ironteams.
//!
//! - The refresh token (the only long-lived secret) lives in the system keyring via the
//!   Secret Service API (KWallet or GNOME Keyring). It is never written to disk by ironteams.
//! - Non-secret settings (tenant, endpoint id) live in `config.json` in the config dir.
//! - Several accounts can be signed in. [`Config::accounts`] lists them and the legacy
//!   `account`/`tenant`/`epid`/`self_mri`/`display_name` fields always mirror the active one, so
//!   code (and older builds) that only knows one account keeps working. Each account has a
//!   keyring entry named by its label; a guest organization of the same account gets its own
//!   entry `label@tenant` once it issued a token.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub mod window_state;

const SERVICE: &str = "ironteams";
/// The keyring service before the rename from kelma. Entries found there are moved to
/// [`SERVICE`] when they are read.
const LEGACY_SERVICE: &str = "kelma";

/// One writer at a time for `config.json` inside this process: every read-modify-write of the
/// file ([`Paths::update_config`], [`Paths::save_app_prefs`]) holds it.
static CONFIG_LOCK: Mutex<()> = Mutex::new(());

/// The account this process runs in a window of its own ("Open in new window"), set once at
/// start ([`set_window_account`]). `None` for the usual process, which runs the account the
/// config names.
static WINDOW_ACCOUNT: OnceLock<String> = OnceLock::new();

/// Makes this process run the account `label` without making it the config's active account:
/// every [`Paths::load_config`] of this process then has `label` active, and every save keeps the
/// active account that is on disk (the main window's). Set once, before anything reads the
/// config; false when it was already set.
pub fn set_window_account(label: &str) -> bool {
    WINDOW_ACCOUNT.set(label.to_owned()).is_ok()
}

/// The account of this process's own window, when it was started as one
/// ([`set_window_account`]).
pub fn window_account() -> Option<&'static str> {
    WINDOW_ACCOUNT.get().map(String::as_str)
}

/// Account labels whose tokens were removed (sign-out, remove account). While a label is in
/// here, [`persist_in`] does not write its token back: the engine saves the rotated token every
/// 240 s, and a save that was already on its way when the tokens were forgotten must not undo
/// the removal. The lock is only held to read or change the set, never across a keyring call
/// (a locked keyring can wait for its unlock prompt for good): a save checks before and after
/// its write ([`persist_session_in`]).
static REVOKED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn revoked() -> std::sync::MutexGuard<'static, BTreeSet<String>> {
    REVOKED.lock().unwrap_or_else(|e| e.into_inner())
}

/// The last six characters of an id or account label, for log lines: enough to tell accounts
/// apart, too little to name one.
pub(crate) fn short(id: &str) -> String {
    let tail: Vec<char> = id.chars().rev().take(6).collect();
    tail.into_iter().rev().collect()
}

/// Whether the tokens of this account label were removed in this process.
pub fn tokens_revoked(label: &str) -> bool {
    revoked().contains(label)
}

/// Lets an account label store tokens again (a new account that reuses a removed label).
pub fn allow_account_tokens(label: &str) {
    revoked().remove(label);
}

/// Errors from session persistence.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("keyring: {0}")]
    Keyring(#[from] keyring::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("config: {0}")]
    Json(#[from] serde_json::Error),
    #[error("no home directory")]
    NoHome,
    #[error("account: {0}")]
    Account(String),
}

impl Error {
    /// What a system keyring that cannot be reached gives (no Secret Service running, a locked or
    /// refused store): for tests of what the app shows when that happens.
    pub fn keyring_unavailable() -> Error {
        Error::Keyring(keyring::Error::NoStorageAccess(
            "the keyring is not available".into(),
        ))
    }
}

/// Result alias.
pub type Result<T> = std::result::Result<T, Error>;

/// Where a chat opens ("When I open a chat, take me to" in Teams settings).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OpenChatAt {
    /// The first unread message (at the "New messages" divider); the newest when all is read.
    #[default]
    FirstUnread,
    /// Always the newest message.
    Newest,
}

/// Local calendar display settings (Calendar settings in the toolbar menu). Every field has a
/// default so config files written before it still load.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CalendarSettings {
    /// First day of the week: 0 for Sunday up to 6 for Saturday (Monday by default).
    pub first_day: u8,
    /// Work hours as minutes after midnight; `None` takes the mailbox's, then 09:00 to 17:00.
    pub work_start_min: Option<u32>,
    pub work_end_min: Option<u32>,
    /// Week and month views include Saturday and Sunday.
    pub show_weekends: bool,
    /// Show week numbers in the toolbar, the mini calendar and the month view.
    pub week_numbers: bool,
    /// A second time column in the day and week views, as a fixed UTC offset in minutes. Older
    /// configs only have this; it is shown until a zone is picked in `second_tz`.
    pub second_tz_min: Option<i32>,
    /// The second time column's zone, a Windows or IANA name, so daylight saving moves it.
    /// Wins over `second_tz_min`.
    pub second_tz: Option<String>,
}

impl Default for CalendarSettings {
    fn default() -> Self {
        CalendarSettings {
            first_day: 1,
            work_start_min: None,
            work_end_min: None,
            show_weekends: true,
            week_numbers: false,
            second_tz_min: None,
            second_tz: None,
        }
    }
}

/// A named calendar view: the view key (`workweek`, `week`, `month`, `day:N`) and time scale.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedView {
    pub name: String,
    pub view: String,
    pub scale: u32,
}

/// One organization (tenant) an account can work in: its home tenant or a guest tenant.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrgRef {
    pub tenant_id: String,
    pub name: String,
    #[serde(default)]
    pub is_home: bool,
}

impl From<&teams_proto::tenants::Tenant> for OrgRef {
    fn from(t: &teams_proto::tenants::Tenant) -> OrgRef {
        OrgRef {
            tenant_id: t.id.clone(),
            name: t.name.clone(),
            is_home: t.is_home,
        }
    }
}

/// A signed-in (or signed-out but remembered) account.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Account {
    /// Keyring label and the name used on the command line.
    pub label: String,
    /// Sign-in name once known.
    #[serde(default)]
    pub upn: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub self_mri: Option<String>,
    /// The account's home tenant id once the org list was read.
    #[serde(default)]
    pub home_tenant: Option<String>,
    /// The tenant segment in use: `organizations`, the home tenant id or a guest tenant id.
    pub tenant: String,
    /// Endpoint id of this account (a UUID reused across runs).
    pub epid: String,
    /// Unix milliseconds of the last time this account was made active.
    #[serde(default)]
    pub last_used_ms: Option<i64>,
    /// The organizations last read from the Teams middle tier.
    #[serde(default)]
    pub orgs: Vec<OrgRef>,
    /// What kind of account this is. A file without the key is a work account. A kind this
    /// build does not know is kept as it is and the account is left alone (see
    /// [`AccountKind::Unknown`]).
    #[serde(default, skip_serializing_if = "AccountKind::is_work")]
    pub kind: AccountKind,
    /// The unread total (activity plus unread chats) when this account last quit; shown for an
    /// account that is not running. `None` until it ran once with a build that saves it.
    #[serde(default)]
    pub last_unread: Option<u32>,
    /// Fields a newer build wrote that this one does not know. They are written back unchanged.
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, serde_json::Value>,
}

/// The kind of an [`Account`]: work (the default) or personal. A build that does not know a kind
/// reads it as [`AccountKind::Unknown`]: the account is skipped (not listed, never started, never
/// removed or rewritten) and its kind is written back as it was.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum AccountKind {
    /// An Entra work or school account (also a guest in another organization).
    #[default]
    Work,
    /// A personal Microsoft account (Teams free). Its own tenant is
    /// [`teams_proto::personal::TENANT`]. It can also be a guest in a work organization (invited by
    /// its email): its `orgs` then list those, and its `tenant` is a guest tenant id while it
    /// works there (docs/accounts/orgs.md).
    Personal,
    /// A kind this build does not understand, with the value found in the file.
    Unknown(String),
}

impl AccountKind {
    /// True for [`AccountKind::Work`].
    pub fn is_work(&self) -> bool {
        matches!(self, AccountKind::Work)
    }

    /// True for [`AccountKind::Personal`].
    pub fn is_personal(&self) -> bool {
        matches!(self, AccountKind::Personal)
    }
}

impl Serialize for AccountKind {
    fn serialize<S: serde::Serializer>(&self, ser: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            AccountKind::Work => ser.serialize_str("work"),
            AccountKind::Personal => ser.serialize_str("personal"),
            AccountKind::Unknown(raw) => ser.serialize_str(raw),
        }
    }
}

impl<'de> Deserialize<'de> for AccountKind {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> std::result::Result<Self, D::Error> {
        // Any value reads: a wrong type from a newer build must not make the whole config fail.
        Ok(match serde_json::Value::deserialize(de)? {
            serde_json::Value::Null => AccountKind::Work,
            serde_json::Value::String(s) if s == "work" => AccountKind::Work,
            serde_json::Value::String(s) if s == "personal" => AccountKind::Personal,
            serde_json::Value::String(s) => AccountKind::Unknown(s),
            other => AccountKind::Unknown(other.to_string()),
        })
    }
}

impl Account {
    /// True when this build can sign in to the account: a work or a personal one.
    pub fn is_usable(&self) -> bool {
        matches!(self.kind, AccountKind::Work | AccountKind::Personal)
    }

    /// True for a personal (Teams free) account.
    pub fn is_personal(&self) -> bool {
        self.kind.is_personal()
    }

    fn fresh(label: &str) -> Account {
        Account {
            label: label.into(),
            upn: None,
            display_name: None,
            self_mri: None,
            home_tenant: None,
            tenant: teams_proto::client_info::DEFAULT_TENANT.into(),
            epid: teams_proto::client::new_epid(),
            last_used_ms: None,
            orgs: Vec::new(),
            kind: AccountKind::Work,
            last_unread: None,
            extra: Default::default(),
        }
    }
}

/// A person on the Calls page's speed dial. The list is kept per account: `owner` is the MRI of
/// the account that added them.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpeedDial {
    pub owner: String,
    pub mri: String,
    pub name: String,
}

/// Non-secret settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Config {
    /// Keyring account label for the refresh token. This is the active account's label.
    pub account: String,
    /// Tenant segment for sign-in (`organizations` or a tenant id).
    pub tenant: String,
    /// Persistent endpoint id.
    pub epid: String,
    /// Our MRI once known.
    #[serde(default)]
    pub self_mri: Option<String>,
    /// Our display name once known.
    #[serde(default)]
    pub display_name: Option<String>,
    /// Where a chat opens. Missing in older config files.
    #[serde(default)]
    pub open_chat_at: OpenChatAt,
    /// The calendar view last used (`workweek`, `week`, `month` or `day:N`).
    #[serde(default)]
    pub calendar_view: Option<String>,
    /// The calendar time scale in minutes (15, 30 or 60).
    #[serde(default)]
    pub calendar_scale: Option<u32>,
    /// First day, work hours, weekends, week numbers and second time zone.
    #[serde(default)]
    pub calendar_settings: CalendarSettings,
    /// Views saved by name.
    #[serde(default)]
    pub calendar_saved_views: Vec<SavedView>,
    /// Composer: Enter sends the message (default). When false, Enter starts a new line and
    /// Ctrl+Enter sends.
    #[serde(default = "default_true")]
    pub enter_sends: bool,
    /// Emoji skin tone: 0 for the default yellow, 1..=5 for light to dark.
    #[serde(default)]
    pub skin_tone: u8,
    /// Recently used emoji, newest first.
    #[serde(default)]
    pub recent_emoji: Vec<String>,
    /// Every account. Empty in a file written before accounts existed; [`Config::normalize`]
    /// then adds the one the legacy fields describe.
    #[serde(default)]
    pub accounts: Vec<Account>,
    /// The Calls page's speed dial, in the order shown, for every account.
    #[serde(default)]
    pub speed_dial: Vec<SpeedDial>,
    /// Calls the user removed from the Calls page's history on this computer (Teams has no
    /// delete), as `owner` U+001F `call id`. The call stays in Teams.
    #[serde(default)]
    pub hidden_calls: Vec<String>,
    /// How many megabytes the media cache on disk (pictures, voice messages, clips) may take;
    /// the oldest files go first. `None` (`null` in the file) is no limit; a file without the
    /// key gets [`DEFAULT_MEDIA_CACHE_MB`].
    #[serde(default = "default_media_cache_mb")]
    pub media_cache_mb: Option<u32>,
}

/// The media cache budget of a config file that does not have one.
pub const DEFAULT_MEDIA_CACHE_MB: u32 = 500;

fn default_media_cache_mb() -> Option<u32> {
    Some(DEFAULT_MEDIA_CACHE_MB)
}

fn default_true() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Config {
            account: "default".into(),
            tenant: teams_proto::client_info::DEFAULT_TENANT.into(),
            epid: teams_proto::client::new_epid(),
            self_mri: None,
            display_name: None,
            open_chat_at: OpenChatAt::default(),
            calendar_view: None,
            calendar_scale: None,
            calendar_settings: CalendarSettings::default(),
            calendar_saved_views: Vec::new(),
            enter_sends: true,
            skin_tone: 0,
            recent_emoji: Vec::new(),
            accounts: Vec::new(),
            speed_dial: Vec::new(),
            hidden_calls: Vec::new(),
            media_cache_mb: default_media_cache_mb(),
        }
    }
}

fn now_ms() -> i64 {
    teams_proto::time::now_ms()
}

fn valid_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 64
        && label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

impl Config {
    /// Makes `accounts` hold the active account, which a config of the one-account era lacks.
    /// Pure and in memory: nothing is written and the keyring is not touched.
    pub fn normalize(&mut self) {
        if self.account_by_label(&self.account).is_none() {
            self.accounts.push(Account {
                label: self.account.clone(),
                upn: None,
                display_name: self.display_name.clone(),
                self_mri: self.self_mri.clone(),
                home_tenant: None,
                tenant: self.tenant.clone(),
                epid: self.epid.clone(),
                last_used_ms: None,
                orgs: Vec::new(),
                kind: AccountKind::Work,
                last_unread: None,
                extra: Default::default(),
            });
        }
        // A build from before personal accounts drops the kind when it saves the file; the
        // tenant segment it keeps still says the account is personal.
        for a in &mut self.accounts {
            if a.kind.is_work() && teams_proto::personal::is_personal_tenant(&a.tenant) {
                a.kind = AccountKind::Personal;
            }
        }
        // This build cannot run an account of another kind: start on the most recently used
        // one it can (or a fresh signed-out one). The other entry stays in the list untouched.
        if self.active_account().is_some_and(|a| !a.is_usable()) {
            let recent = self.most_recent_usable().map(|a| a.label.clone());
            let next = recent.unwrap_or_else(|| {
                let label = self.free_label("default");
                self.accounts.push(Account::fresh(&label));
                label
            });
            self.load_active(&next);
        }
    }

    /// The defaults with whatever can still be read from a `config.json` that does not parse as
    /// a whole: the accounts that parse one by one and the active account's label, tenant and
    /// endpoint id. Nothing for a file that is not even JSON (an empty or cut-short one).
    fn salvage(bytes: &[u8]) -> Config {
        let mut c = Config::default();
        let Ok(serde_json::Value::Object(map)) = serde_json::from_slice(bytes) else {
            return c;
        };
        let text = |key: &str| map.get(key).and_then(|v| v.as_str()).map(str::to_owned);
        if let Some(serde_json::Value::Array(list)) = map.get("accounts") {
            c.accounts = list
                .iter()
                .filter_map(|v| serde_json::from_value::<Account>(v.clone()).ok())
                .filter(|a| valid_label(&a.label))
                .collect();
        }
        if let Some(label) = text("account").filter(|l| valid_label(l)) {
            c.account = label;
            if let Some(a) = c.account_by_label(&c.account).cloned() {
                c.tenant = a.tenant;
                c.epid = a.epid;
            } else {
                c.tenant = text("tenant").unwrap_or(c.tenant);
                c.epid = text("epid").unwrap_or(c.epid);
            }
        } else if let Some(label) = c.accounts.iter().map(|a| a.label.clone()).next() {
            c.account = label;
        }
        c.load_active(&c.account.clone());
        c
    }

    /// The accounts this build can sign in to: every one except those of an unknown kind.
    pub fn usable_accounts(&self) -> impl Iterator<Item = &Account> {
        self.accounts.iter().filter(|a| a.is_usable())
    }

    fn most_recent_usable(&self) -> Option<&Account> {
        self.usable_accounts()
            .max_by_key(|a| a.last_used_ms.unwrap_or(0))
    }

    /// `base`, or `base-2`, `base-3`, ... when that label is taken.
    fn free_label(&self, base: &str) -> String {
        let mut label = base.to_string();
        let mut n = 1;
        while self.account_by_label(&label).is_some() {
            n += 1;
            label = format!("{base}-{n}");
        }
        label
    }

    /// Copies the legacy fields (which callers edit directly) into the active account.
    pub fn sync_active(&mut self) {
        self.normalize();
        let (label, tenant, epid) = (self.account.clone(), self.tenant.clone(), self.epid.clone());
        let (mri, name) = (self.self_mri.clone(), self.display_name.clone());
        if let Some(a) = self.accounts.iter_mut().find(|a| a.label == label) {
            a.tenant = tenant;
            a.epid = epid;
            a.self_mri = mri;
            a.display_name = name;
        }
    }

    /// Sets the legacy fields from the account with this label, which must exist.
    fn load_active(&mut self, label: &str) {
        if let Some(a) = self.account_by_label(label).cloned() {
            self.account = a.label;
            self.tenant = a.tenant;
            self.epid = a.epid;
            self.self_mri = a.self_mri;
            self.display_name = a.display_name;
        }
    }

    pub fn account_by_label(&self, label: &str) -> Option<&Account> {
        self.accounts.iter().find(|a| a.label == label)
    }

    /// The active account (the one `account` names).
    pub fn active_account(&self) -> Option<&Account> {
        self.account_by_label(&self.account)
    }

    /// True when the active account runs as a personal (Teams free) one: a personal account in
    /// its own tenant. A personal account working in an organization it is a guest of runs as a
    /// work account there (the work sign-in and services of that tenant).
    pub fn is_personal(&self) -> bool {
        let personal_tenant = teams_proto::personal::is_personal_tenant(&self.tenant);
        self.active_account()
            .map_or(personal_tenant, |a| a.is_personal() && personal_tenant)
    }

    /// True when the active account is a personal Microsoft account, in whichever tenant it works.
    pub fn is_personal_account(&self) -> bool {
        self.active_account().is_some_and(Account::is_personal)
    }

    /// Adds a signed-out account with its own endpoint id. It does not become active.
    pub fn add_account(&mut self, label: &str) -> Result<&Account> {
        self.push_account(label, AccountKind::Work)
    }

    /// [`Config::add_account`] for a personal Microsoft account (Teams free): its tenant is
    /// [`teams_proto::personal::TENANT`], so its sign-in, its keyring entry (`label@consumers`) and
    /// its cache file are its own.
    pub fn add_personal_account(&mut self, label: &str) -> Result<&Account> {
        self.push_account(label, AccountKind::Personal)
    }

    fn push_account(&mut self, label: &str, kind: AccountKind) -> Result<&Account> {
        self.sync_active();
        if !valid_label(label) {
            return Err(Error::Account(format!(
                "label {label:?} must be 1 to 64 letters, digits, '.', '_' or '-'"
            )));
        }
        if self.account_by_label(label).is_some() {
            return Err(Error::Account(format!("account {label:?} already exists")));
        }
        let mut account = Account::fresh(label);
        if kind.is_personal() {
            account.tenant = teams_proto::personal::TENANT.into();
        }
        let personal = kind.is_personal();
        account.kind = kind;
        self.accounts.push(account);
        tracing::info!(acct = %short(label), accounts = self.accounts.len(), personal, "session: account added");
        Ok(self.accounts.last().expect("just pushed"))
    }

    /// Makes another account active; the legacy fields then hold its values.
    pub fn switch_account(&mut self, label: &str) -> Result<()> {
        self.sync_active();
        if self.account_by_label(label).is_none() {
            return Err(Error::Account(format!("no account {label:?}")));
        }
        self.ensure_usable(label)?;
        if let Some(a) = self.accounts.iter_mut().find(|a| a.label == label) {
            a.last_used_ms = Some(now_ms());
        }
        self.load_active(label);
        tracing::info!(acct = %short(label), "session: account switched");
        Ok(())
    }

    /// Removes an account from the list (its keyring entries go with
    /// [`forget_account_tokens`]). Removing the active one activates the most recently used
    /// other account; removing the only one leaves a fresh signed-out `default`.
    pub fn remove_account(&mut self, label: &str) -> Result<()> {
        self.sync_active();
        if self.account_by_label(label).is_none() {
            return Err(Error::Account(format!("no account {label:?}")));
        }
        self.ensure_usable(label)?;
        self.accounts.retain(|a| a.label != label);
        if self.usable_accounts().next().is_none() {
            let fresh = self.free_label("default");
            self.accounts.push(Account::fresh(&fresh));
        }
        if self.account == label {
            let next = self
                .most_recent_usable()
                .map(|a| a.label.clone())
                .expect("at least one usable account");
            self.load_active(&next);
        }
        tracing::info!(
            acct = %short(label),
            accounts = self.accounts.len(),
            "session: account removed from the config"
        );
        Ok(())
    }

    /// An error unless the account `label` (which must exist) is of a kind this build can use.
    fn ensure_usable(&self, label: &str) -> Result<()> {
        match self.account_by_label(label) {
            Some(a) if !a.is_usable() => Err(Error::Account(format!(
                "account {label:?} is of a kind this version of IronTeams does not support"
            ))),
            _ => Ok(()),
        }
    }

    /// Remembers the unread total an account had when it quit. Fails for an unknown label and
    /// for an account of an unknown kind, which is never rewritten.
    pub fn set_last_unread(&mut self, label: &str, unread: u32) -> Result<()> {
        self.sync_active();
        if self.account_by_label(label).is_none() {
            return Err(Error::Account(format!("no account {label:?}")));
        }
        self.ensure_usable(label)?;
        if let Some(a) = self.accounts.iter_mut().find(|a| a.label == label) {
            a.last_unread = Some(unread);
        }
        Ok(())
    }

    /// Picks the tenant the active account works in (`organizations`, a home or a guest tenant
    /// id). Tokens for it are minted by the next sign-in or refresh. A personal account works in
    /// its own tenant ([`teams_proto::personal::TENANT`]) or in an organization it is a guest of;
    /// it has no `organizations` home, and a work account never takes the personal tenant.
    pub fn switch_tenant(&mut self, tenant: &str) -> Result<()> {
        if tenant.is_empty() {
            return Err(Error::Account("empty tenant".into()));
        }
        let to_personal = teams_proto::personal::is_personal_tenant(tenant);
        let tenant = if self.is_personal_account() {
            if tenant == teams_proto::client_info::DEFAULT_TENANT {
                return Err(Error::Account(
                    "a personal account has no work home organization".into(),
                ));
            }
            // The Microsoft account tenant id and `consumers` are the same place.
            if to_personal {
                teams_proto::personal::TENANT
            } else {
                tenant
            }
        } else {
            if to_personal {
                return Err(Error::Account(
                    "a work account cannot use the personal tenant".into(),
                ));
            }
            tenant
        };
        self.sync_active();
        // Who the account is depends on the organization: a guest has its own `8:orgid:` id in
        // each organization it joins, and a personal account is `8:live:…` in its own tenant.
        // `organizations` and the home tenant id are the same place (the same id). Anywhere else
        // it is read again at the next start, so own messages and mentions stay ours.
        let home = self.active_account().and_then(|a| a.home_tenant.clone());
        let is_home = |t: &str| {
            !self.is_personal_account()
                && (t == teams_proto::client_info::DEFAULT_TENANT || home.as_deref() == Some(t))
        };
        if self.tenant != tenant && !(is_home(&self.tenant) && is_home(tenant)) {
            self.self_mri = None;
        }
        self.tenant = tenant.into();
        self.sync_active();
        tracing::info!(
            acct = %short(&self.account),
            tenant = %short(tenant),
            "session: organization switched"
        );
        Ok(())
    }

    /// Remembers the organizations of the active account and its home tenant.
    pub fn set_orgs(&mut self, orgs: Vec<OrgRef>) {
        let label = self.account.clone();
        self.set_account_orgs(&label, orgs);
    }

    /// Remembers the organizations of the account `label` (and a work account's home tenant). A
    /// personal account keeps only the organizations it is a guest of: its own tenant is not an
    /// organization and nothing is its work home. True when the list changed. An account of an
    /// unknown kind is never rewritten.
    pub fn set_account_orgs(&mut self, label: &str, orgs: Vec<OrgRef>) -> bool {
        self.sync_active();
        let Some(a) = self
            .accounts
            .iter_mut()
            .find(|a| a.label == label && a.is_usable())
        else {
            return false;
        };
        let orgs: Vec<OrgRef> = if a.is_personal() {
            orgs.into_iter()
                .filter(|o| !teams_proto::personal::is_personal_tenant(&o.tenant_id))
                .map(|o| OrgRef {
                    is_home: false,
                    ..o
                })
                .collect()
        } else {
            if let Some(h) = orgs.iter().find(|o| o.is_home) {
                a.home_tenant = Some(h.tenant_id.clone());
            }
            orgs
        };
        let changed = a.orgs != orgs;
        a.orgs = orgs;
        changed
    }

    fn home_tenant(&self) -> Option<&str> {
        self.active_account().and_then(|a| a.home_tenant.as_deref())
    }

    /// The [`token_key`] of the active account in the tenant it works in: the label, or
    /// `label@tenant` in a guest organization. Per-account state is keyed by it.
    pub fn active_token_key(&self) -> String {
        token_key(&self.account, &self.tenant, self.home_tenant())
    }

    /// Copies the settings a running app edits (composer, calendar) from `app` onto `self`.
    /// Who is signed in (`account`, `tenant`, `epid`, the identity and `accounts`) stays as it is
    /// in `self`: those belong to whoever changed them last on disk (Settings), not to the
    /// engine's copy from start-up.
    pub fn take_app_prefs(&mut self, app: &Config) {
        self.open_chat_at = app.open_chat_at;
        self.calendar_view = app.calendar_view.clone();
        self.calendar_scale = app.calendar_scale;
        self.calendar_settings = app.calendar_settings.clone();
        self.calendar_saved_views = app.calendar_saved_views.clone();
        self.enter_sends = app.enter_sends;
        self.skin_tone = app.skin_tone;
        self.recent_emoji = app.recent_emoji.clone();
    }

    /// The file name of this account's message cache in the data dir. The first account
    /// (`default`) keeps the name from before accounts existed; every other account, and every
    /// guest organization, has a cache of its own so chats never mix.
    pub fn db_file_name(&self) -> String {
        self.file_name("cache")
    }

    /// The file name of this account's transcripts database in the data dir: the same three
    /// cases as [`Config::db_file_name`] with the prefix `transcripts`.
    pub fn transcripts_file_name(&self) -> String {
        self.file_name("transcripts")
    }

    fn file_name(&self, prefix: &str) -> String {
        let home = self.home_tenant();
        let guest = self.tenant != teams_proto::client_info::DEFAULT_TENANT
            && Some(self.tenant.as_str()) != home;
        match (self.account.as_str(), guest) {
            ("default", false) => format!("{prefix}.sqlite"),
            (label, false) => format!("{prefix}-{label}.sqlite"),
            (label, true) => format!("{prefix}-{label}-{}.sqlite", self.tenant),
        }
    }
}

/// Standard directories for ironteams.
#[derive(Debug, Clone)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
}

impl Paths {
    /// XDG directories (`~/.config/ironteams`, `~/.local/share/ironteams`, `~/.cache/ironteams`).
    /// `IRONTEAMS_HOME` overrides all three (used by tests).
    pub fn new() -> Result<Paths> {
        if let Ok(home) = compat::var("IRONTEAMS_HOME") {
            let h = PathBuf::from(home);
            return Ok(Paths {
                config_dir: h.join("config"),
                data_dir: h.join("data"),
                cache_dir: h.join("cache"),
            });
        }
        compat::migrate_legacy_dirs();
        let d = directories::ProjectDirs::from("", "", SERVICE).ok_or(Error::NoHome)?;
        Ok(Paths {
            config_dir: d.config_dir().to_path_buf(),
            data_dir: d.data_dir().to_path_buf(),
            cache_dir: d.cache_dir().to_path_buf(),
        })
    }

    /// SQLite cache path.
    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("cache.sqlite")
    }

    fn config_path(&self) -> PathBuf {
        self.config_dir.join("config.json")
    }

    /// Loads the config, creating a default one (with a fresh epid) if none exists. In a process
    /// started for one account's own window ([`window_account`]) that account is the active one.
    pub fn load_config(&self) -> Result<Config> {
        self.load_config_as(window_account())
    }

    /// [`Paths::load_config`] with the window's account given, so tests need no process-wide
    /// state. An unknown or unusable `window` label leaves the config's own choice.
    pub fn load_config_as(&self, window: Option<&str>) -> Result<Config> {
        let mut c = self.read_config()?;
        if let Some(label) = window
            && c.account_by_label(label).is_some_and(Account::is_usable)
        {
            c.load_active(label);
        }
        Ok(c)
    }

    /// The config as it is on disk (the window's account not applied), without creating
    /// anything; `None` when there is no config yet or it cannot be read.
    pub fn config_on_disk(&self) -> Option<Config> {
        let raw = std::fs::read_to_string(self.config_path()).ok()?;
        let mut c: Config = serde_json::from_str(&raw).ok()?;
        c.normalize();
        Some(c)
    }

    /// The label of the active account as it is on disk ([`Paths::config_on_disk`]).
    pub fn active_label_on_disk(&self) -> Option<String> {
        self.config_on_disk().map(|c| c.account)
    }

    fn read_config(&self) -> Result<Config> {
        match std::fs::read(self.config_path()) {
            Ok(bytes) => match serde_json::from_slice::<Config>(&bytes) {
                Ok(mut c) => {
                    c.normalize();
                    Ok(c)
                }
                Err(err) => {
                    // Only the category: the message can quote a value of the file.
                    tracing::warn!(
                        category = ?err.classify(),
                        line = err.line(),
                        column = err.column(),
                        "session: config.json could not be parsed"
                    );
                    self.recover_config(&bytes)
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                tracing::info!("session: no config.json yet, creating the defaults");
                let mut c = Config::default();
                c.normalize();
                self.save_config(&c)?;
                Ok(c)
            }
            Err(e) => {
                tracing::warn!(err = %e, "session: config.json could not be read");
                Err(e.into())
            }
        }
    }

    /// `config.json` is empty, cut short or garbled (a power loss between the write and the disk
    /// has left such files). Sign-in would fail on it at every start and every "Try again", so
    /// the file is set aside as `config.json.corrupt-<ms>` (nothing is deleted) and the app goes
    /// on with what can be read from it (see [`Config::salvage`]) on top of the defaults. The
    /// refresh tokens are in the keyring under the account labels, so an account whose label
    /// survived still signs in.
    fn recover_config(&self, bytes: &[u8]) -> Result<Config> {
        let path = self.config_path();
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(format!(".corrupt-{}", now_ms()));
        let aside = path.with_file_name(name);
        // Another process may have recovered the file in the meantime: never move a good one.
        if std::fs::read(&path).is_ok_and(|now| now == bytes) {
            match std::fs::rename(&path, &aside) {
                Ok(()) => tracing::warn!(
                    bytes = bytes.len(),
                    "session: config.json set aside as config.json.corrupt-<time>"
                ),
                Err(err) => tracing::warn!(%err, "session: config.json could not be set aside"),
            }
        }
        let mut c = Config::salvage(bytes);
        c.normalize();
        self.save_config(&c)?;
        tracing::info!(
            accounts = c.accounts.len(),
            "session: continuing with a config rebuilt from the readable part of the old file"
        );
        Ok(c)
    }

    /// The message cache of the account (and organization) `c` is on.
    pub fn db_path_for(&self, c: &Config) -> PathBuf {
        self.data_dir.join(c.db_file_name())
    }

    /// The transcripts database of the account (and organization) `c` is on.
    pub fn transcripts_path_for(&self, c: &Config) -> PathBuf {
        self.data_dir.join(c.transcripts_file_name())
    }

    /// Reads the config, lets `f` change it and saves it, all under the process-wide config
    /// lock, so two writers (Settings and the engine) cannot overwrite each other. Nothing is
    /// saved when `f` fails.
    ///
    /// Each window of IronTeams is its own process (one per account), so a lock file next to the
    /// config (`config.lock`) also keeps the other processes out while the file is rewritten.
    pub fn update_config<T>(&self, f: impl FnOnce(&mut Config) -> Result<T>) -> Result<T> {
        self.update_config_as(window_account(), f)
    }

    /// [`Paths::update_config`] with the window's account given (tests).
    pub fn update_config_as<T>(
        &self,
        window: Option<&str>,
        f: impl FnOnce(&mut Config) -> Result<T>,
    ) -> Result<T> {
        let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _file = self.lock_config_file();
        let mut c = self.load_config_as(window)?;
        let out = f(&mut c)?;
        self.write_logged(&c, window)?;
        Ok(out)
    }

    /// Takes the lock file shared by every IronTeams process; `None` (and no lock) when the
    /// folder or the file system does not allow it.
    fn lock_config_file(&self) -> Option<std::fs::File> {
        std::fs::create_dir_all(&self.config_dir).ok()?;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.config_dir.join("config.lock"))
            .inspect_err(|e| tracing::debug!(err = %e, "session: no config lock file"))
            .ok()?;
        match file.lock() {
            Ok(()) => Some(file),
            Err(e) => {
                tracing::debug!(err = %e, "session: the config lock is not available");
                None
            }
        }
    }

    /// Saves the settings the running app edits (see [`Config::take_app_prefs`]) onto the file
    /// as it is now, so an account or organization switch made in the meantime survives.
    pub fn save_app_prefs(&self, app: &Config) -> Result<()> {
        self.update_config(|c| {
            c.take_app_prefs(app);
            Ok(())
        })
    }

    /// Saves the config atomically, after copying the legacy fields into the active account.
    /// In a process of one account's own window the active account on disk stays as it is.
    pub fn save_config(&self, c: &Config) -> Result<()> {
        self.write_logged(c, window_account())
    }

    fn write_logged(&self, c: &Config, window: Option<&str>) -> Result<()> {
        let saved = self.write_config(c, window);
        match &saved {
            Ok(()) => tracing::debug!("session: config.json saved"),
            Err(err) => tracing::warn!(%err, "session: saving config.json failed"),
        }
        saved
    }

    fn write_config(&self, c: &Config, window: Option<&str>) -> Result<()> {
        let mut c = c.clone();
        c.sync_active();
        // A window of its own leaves the main window's account active in the file.
        if window.is_some()
            && let Some(disk) = self.active_label_on_disk()
            && disk != c.account
            && c.account_by_label(&disk).is_some()
        {
            c.load_active(&disk);
        }
        std::fs::create_dir_all(&self.config_dir)?;
        let tmp = self.config_path().with_extension("json.tmp");
        // Synced before the rename: otherwise a power loss can leave the new name on an empty or
        // half-written file (NTFS commits the rename first).
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(serde_json::to_string_pretty(&c)?.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(tmp, self.config_path())?;
        Ok(())
    }
}

/// Where refresh tokens are kept. The system keyring in the app; an in-memory map in tests.
pub trait TokenStore: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<String>>;
    fn set(&self, key: &str, token: &str) -> Result<()>;
    fn delete(&self, key: &str) -> Result<()>;
}

/// The system keyring: the Secret Service (KWallet or GNOME Keyring) on Linux, the login Keychain
/// on macOS and the Credential Manager on Windows.
pub struct SystemKeyring;

/// The entries of one keyring service, with no size handling.
struct ServiceEntries(&'static str);

impl TokenStore for ServiceEntries {
    fn get(&self, key: &str) -> Result<Option<String>> {
        let entry = keyring::Entry::new(self.0, key).inspect_err(|err| {
            tracing::warn!(%err, service = self.0, "session: keyring entry could not be opened");
        })?;
        match entry.get_password() {
            Ok(t) => Ok(Some(t)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => {
                tracing::warn!(err = %e, service = self.0, "session: keyring read failed");
                Err(e.into())
            }
        }
    }
    fn set(&self, key: &str, token: &str) -> Result<()> {
        keyring::Entry::new(self.0, key)
            .and_then(|entry| entry.set_password(token))
            .inspect_err(|err| {
                tracing::warn!(%err, service = self.0, "session: keyring write failed");
            })?;
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<()> {
        let entry = keyring::Entry::new(self.0, key).inspect_err(|err| {
            tracing::warn!(%err, service = self.0, "session: keyring entry could not be opened");
        })?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => {
                tracing::warn!(err = %e, service = self.0, "session: keyring delete failed");
                Err(e.into())
            }
        }
    }
}

/// Entries kept under a service `old` that is no longer written: a read that finds nothing in
/// `new` looks in `old`, copies what it finds to `new` and deletes it from `old`, so a sign-in
/// made before the rename from kelma survives it. Writes go to `new` only; a delete removes
/// both. Failures on `old` never fail a read: it is as if there were no old entry.
struct Migrating<'a> {
    new: &'a dyn TokenStore,
    old: &'a dyn TokenStore,
}

impl TokenStore for Migrating<'_> {
    fn get(&self, key: &str) -> Result<Option<String>> {
        if let Some(t) = self.new.get(key)? {
            return Ok(Some(t));
        }
        let Ok(Some(t)) = self.old.get(key) else {
            return Ok(None);
        };
        // Only drop the old entry once the new one is safely written.
        if self.new.set(key, &t).is_ok() {
            tracing::info!(
                "session: a sign-in from the old keyring service was moved to the new one"
            );
            if let Err(err) = self.old.delete(key) {
                tracing::warn!(%err, "session: the old keyring entry could not be removed after the move");
            }
        } else {
            tracing::warn!(
                "session: moving a sign-in from the old keyring service failed, using it as is"
            );
        }
        Ok(Some(t))
    }
    fn set(&self, key: &str, token: &str) -> Result<()> {
        self.new.set(key, token)?;
        // A stale old entry would only come back after a sign-out.
        if let Err(err) = self.old.delete(key) {
            tracing::debug!(%err, "session: the old keyring entry could not be removed");
        }
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<()> {
        self.new.delete(key)?;
        if let Err(err) = self.old.delete(key) {
            tracing::debug!(%err, "session: the old keyring entry could not be removed");
        }
        Ok(())
    }
}

/// The keyring entries of the app, with the ones of the old service migrated on read.
fn keyring_entries() -> Migrating<'static> {
    static NEW: ServiceEntries = ServiceEntries(SERVICE);
    static OLD: ServiceEntries = ServiceEntries(LEGACY_SERVICE);
    Migrating {
        new: &NEW,
        old: &OLD,
    }
}

/// The longest password one entry holds. The Credential Manager keeps at most 2560 bytes of
/// UTF-16 (1280 characters), shorter than some refresh tokens; the other keyrings have no
/// practical limit.
#[cfg(windows)]
const ENTRY_MAX: usize = 1200;
#[cfg(not(windows))]
const ENTRY_MAX: usize = usize::MAX;

impl TokenStore for SystemKeyring {
    fn get(&self, key: &str) -> Result<Option<String>> {
        Chunked::new(&keyring_entries(), ENTRY_MAX).get(key)
    }
    fn set(&self, key: &str, token: &str) -> Result<()> {
        Chunked::new(&keyring_entries(), ENTRY_MAX).set(key, token)
    }
    fn delete(&self, key: &str) -> Result<()> {
        Chunked::new(&keyring_entries(), ENTRY_MAX).delete(key)
    }
}

/// Marks an entry whose token is split over `<key>#0`..`<key>#<n-1>`: the entry holds
/// `ironteams-chunks:<n>` (`kelma-chunks:<n>` before the rename, still read). Tokens are
/// base64url-like and never start with either.
const CHUNKS_PREFIX: &str = "ironteams-chunks:";
const LEGACY_CHUNKS_PREFIX: &str = "kelma-chunks:";

/// The part count of a chunk head, whichever prefix it was written with.
fn chunk_count(head: &str) -> Option<usize> {
    head.strip_prefix(CHUNKS_PREFIX)
        .or_else(|| head.strip_prefix(LEGACY_CHUNKS_PREFIX))?
        .parse()
        .ok()
}

/// A token store that splits values longer than `max` characters over several entries of
/// `inner`. A short value is stored as is, so entries written before chunking existed still read.
struct Chunked<'a, S: TokenStore + ?Sized> {
    inner: &'a S,
    max: usize,
}

impl<'a, S: TokenStore + ?Sized> Chunked<'a, S> {
    fn new(inner: &'a S, max: usize) -> Self {
        Chunked { inner, max }
    }

    fn part_key(key: &str, i: usize) -> String {
        format!("{key}#{i}")
    }

    /// How many parts `key` is split over (0 when it is stored whole or not at all).
    fn parts(&self, key: &str) -> Result<usize> {
        Ok(self
            .inner
            .get(key)?
            .and_then(|v| chunk_count(&v))
            .unwrap_or(0))
    }

    fn delete_parts(&self, key: &str, from: usize, to: usize) -> Result<()> {
        (from..to).try_for_each(|i| self.inner.delete(&Self::part_key(key, i)))
    }
}

impl<S: TokenStore + ?Sized> TokenStore for Chunked<'_, S> {
    fn get(&self, key: &str) -> Result<Option<String>> {
        let Some(head) = self.inner.get(key)? else {
            return Ok(None);
        };
        let Some(n) = chunk_count(&head) else {
            return Ok(Some(head));
        };
        let mut token = String::new();
        for i in 0..n {
            match self.inner.get(&Self::part_key(key, i))? {
                Some(part) => token.push_str(&part),
                // A part went missing: the token is unusable, as if there were none.
                None => {
                    tracing::warn!(
                        part = i,
                        parts = n,
                        "session: a part of a split keyring token is missing, treating it as no sign-in"
                    );
                    return Ok(None);
                }
            }
        }
        Ok(Some(token))
    }

    fn set(&self, key: &str, token: &str) -> Result<()> {
        let old = self.parts(key)?;
        if token.chars().count() <= self.max {
            self.inner.set(key, token)?;
            return self.delete_parts(key, 0, old);
        }
        let chars: Vec<char> = token.chars().collect();
        let parts: Vec<String> = chars.chunks(self.max).map(|c| c.iter().collect()).collect();
        tracing::debug!(
            parts = parts.len(),
            "session: splitting a long token over several keyring entries"
        );
        for (i, part) in parts.iter().enumerate() {
            self.inner.set(&Self::part_key(key, i), part)?;
        }
        self.inner
            .set(key, &format!("{CHUNKS_PREFIX}{}", parts.len()))?;
        self.delete_parts(key, parts.len(), old)
    }

    fn delete(&self, key: &str) -> Result<()> {
        let n = self.parts(key)?;
        self.inner.delete(key)?;
        self.delete_parts(key, 0, n)
    }
}

/// A token store in memory, for tests.
#[derive(Default)]
pub struct MemoryStore(std::sync::Mutex<std::collections::BTreeMap<String, String>>);

impl MemoryStore {
    /// The stored keys, sorted.
    pub fn keys(&self) -> Vec<String> {
        self.0.lock().unwrap().keys().cloned().collect()
    }
}

impl TokenStore for MemoryStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    fn set(&self, key: &str, token: &str) -> Result<()> {
        self.0.lock().unwrap().insert(key.into(), token.into());
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<()> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

/// The keyring key of an account's token for a tenant. The home tenant (the sign-in segment
/// `organizations`, or the home tenant id when known) uses the plain label, as before accounts
/// existed; a guest tenant uses `label@tenant`. Labels cannot contain `@`.
pub fn token_key(label: &str, tenant: &str, home_tenant: Option<&str>) -> String {
    if tenant == teams_proto::client_info::DEFAULT_TENANT || Some(tenant) == home_tenant {
        label.to_string()
    } else {
        format!("{label}@{tenant}")
    }
}

/// Stores a refresh token for an account in a tenant.
pub fn save_token_in(
    store: &dyn TokenStore,
    label: &str,
    tenant: &str,
    home_tenant: Option<&str>,
    token: &str,
) -> Result<()> {
    store.set(&token_key(label, tenant, home_tenant), token)
}

/// Removes every refresh token of an account: the home one and each guest tenant it knows.
///
/// The label is also marked as removed for [`persist_in`], before anything is deleted, so a
/// token save that is already running cannot write the token back.
pub fn forget_account_tokens(store: &dyn TokenStore, account: &Account) -> Result<()> {
    // Marked before the deletes and not held across them (`persist_session_in` checks again
    // after its write).
    revoked().insert(account.label.clone());
    store.delete(&account.label)?;
    // A personal account's own entry, also while it works in an organization it is a guest of.
    let own = account
        .is_personal()
        .then_some(teams_proto::personal::TENANT);
    let tenants = account
        .orgs
        .iter()
        .map(|o| o.tenant_id.as_str())
        .chain(std::iter::once(account.tenant.as_str()))
        .chain(own);
    for t in tenants {
        store.delete(&token_key(
            &account.label,
            t,
            account.home_tenant.as_deref(),
        ))?;
    }
    tracing::info!(
        acct = %short(&account.label),
        tenants = account.orgs.len() + 1,
        "session: the tokens of an account were removed"
    );
    Ok(())
}

/// The keyring entry of the user's ElevenLabs key (service `ironteams`). It holds a `:`, which an
/// account label cannot ([`valid_label`]), so no account's token ever has this name and signing
/// out or removing an account ([`forget_account_tokens`]) leaves the key alone: it belongs to the
/// computer user, not to a Teams account (docs/designs/elevenlabs-stt.md).
pub const STT_KEY_ENTRY: &str = "stt:elevenlabs";

/// The saved ElevenLabs key. A keyring error logs a warning (never the value) and gives `None`:
/// the caller treats it as "no key".
pub fn stt_key(store: &dyn TokenStore) -> Option<String> {
    match store.get(STT_KEY_ENTRY) {
        Ok(key) => key.filter(|k| !k.is_empty()),
        Err(err) => {
            tracing::warn!(%err, "could not read the speech-to-text key from the keyring");
            None
        }
    }
}

/// Saves the ElevenLabs key in the keyring.
pub fn set_stt_key(store: &dyn TokenStore, key: &str) -> Result<()> {
    store.set(STT_KEY_ENTRY, key)
}

/// Removes the ElevenLabs key from the keyring (nothing to remove is fine).
pub fn delete_stt_key(store: &dyn TokenStore) -> Result<()> {
    store.delete(STT_KEY_ENTRY)
}

/// Stores the refresh token in the system keyring.
pub fn save_refresh_token(account: &str, token: &str) -> Result<()> {
    SystemKeyring.set(account, token)
}

/// Loads the refresh token, or `None` if the user has not signed in.
pub fn load_refresh_token(account: &str) -> Result<Option<String>> {
    SystemKeyring.get(account)
}

/// Removes the refresh token (sign out).
pub fn delete_refresh_token(account: &str) -> Result<()> {
    SystemKeyring.delete(account)
}

/// Builds a protocol session from config plus a token store, if signed in. A guest tenant
/// without a token of its own starts from the account's home token, which the first refresh
/// redeems at the guest tenant.
pub fn stored_session_in(
    store: &dyn TokenStore,
    c: &Config,
) -> Result<Option<teams_proto::Session>> {
    let home = c.home_tenant();
    let own = token_key(&c.account, &c.tenant, home);
    let token = match store.get(&own)? {
        Some(t) => Some(t),
        // A personal account never starts from another entry: the plain label is a work
        // account's home token (or nothing), and it must not reach the Teams free services; in an
        // organization it is a guest of, its first sign-in there makes the entry.
        None if own != c.account
            && !teams_proto::personal::is_personal_tenant(&c.tenant)
            && !c.is_personal_account() =>
        {
            tracing::debug!(
                acct = %short(&c.account),
                "session: no token for this organization yet, starting from the home token"
            );
            store.get(&c.account)?
        }
        None => None,
    };
    if token.is_none() {
        tracing::info!(acct = %short(&c.account), "session: no saved sign-in for the account");
    }
    Ok(token.map(|rt| teams_proto::Session {
        tenant: c.tenant.clone(),
        refresh_token: rt,
        epid: c.epid.clone(),
    }))
}

/// Builds a protocol session from config plus keyring, if signed in.
pub fn stored_session(c: &Config) -> Result<Option<teams_proto::Session>> {
    stored_session_in(&SystemKeyring, c)
}

/// Persists the (possibly rotated) refresh token of a live client, under the tenant the
/// client works in.
pub async fn persist_in(
    store: &dyn TokenStore,
    c: &Config,
    client: &teams_proto::Client,
) -> Result<()> {
    persist_session_in(store, c, &client.session().await)
}

/// [`persist_in`] for a session that was already read from the client.
pub fn persist_session_in(
    store: &dyn TokenStore,
    c: &Config,
    s: &teams_proto::Session,
) -> Result<()> {
    // `REVOKED` is not held across the write: a locked keyring can keep it waiting for its unlock
    // prompt, and every `tokens_revoked` would wait with it. A removal marks the account before
    // deleting, so it is checked before the write (and the save is skipped) and after it (and
    // what was written is deleted again); a removal after that deletes it itself.
    let skipped = || {
        tracing::debug!(
            acct = %short(&c.account),
            "session: token not saved, the account was signed out in this run"
        );
    };
    if tokens_revoked(&c.account) {
        skipped();
        return Ok(());
    }
    let r = save_token_in(
        store,
        &c.account,
        &s.tenant,
        c.home_tenant(),
        &s.refresh_token,
    );
    if r.is_ok() && tokens_revoked(&c.account) {
        skipped();
        return store.delete(&token_key(&c.account, &s.tenant, c.home_tenant()));
    }
    match &r {
        Ok(()) => tracing::debug!(acct = %short(&c.account), "session: refresh token saved"),
        Err(err) => tracing::warn!(
            %err,
            acct = %short(&c.account),
            "session: saving the refresh token failed"
        ),
    }
    r
}

/// Persists the (possibly rotated) refresh token of a live client.
pub async fn persist(c: &Config, client: &teams_proto::Client) -> Result<()> {
    persist_in(&SystemKeyring, c, client).await
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- tokens longer than one keyring entry holds ----

    #[test]
    fn a_short_token_is_stored_whole() {
        let mem = MemoryStore::default();
        let store = Chunked::new(&mem, 8);
        store.set("me", "abc").unwrap();
        assert_eq!(mem.keys(), ["me"]);
        assert_eq!(store.get("me").unwrap().as_deref(), Some("abc"));
    }

    #[test]
    fn a_long_token_is_split_and_read_back() {
        let mem = MemoryStore::default();
        let store = Chunked::new(&mem, 4);
        store.set("me", "0123456789").unwrap();
        assert_eq!(mem.keys(), ["me", "me#0", "me#1", "me#2"]);
        assert_eq!(
            mem.get("me").unwrap().as_deref(),
            Some("ironteams-chunks:3")
        );
        assert_eq!(store.get("me").unwrap().as_deref(), Some("0123456789"));
    }

    #[test]
    fn rewriting_a_token_drops_the_parts_it_no_longer_needs() {
        let mem = MemoryStore::default();
        let store = Chunked::new(&mem, 4);
        store.set("me", "0123456789").unwrap();
        store.set("me", "01234").unwrap();
        assert_eq!(mem.keys(), ["me", "me#0", "me#1"]);
        assert_eq!(store.get("me").unwrap().as_deref(), Some("01234"));
        store.set("me", "ab").unwrap();
        assert_eq!(mem.keys(), ["me"]);
        store.delete("me").unwrap();
        assert!(mem.keys().is_empty());
        assert_eq!(store.get("me").unwrap(), None);
    }

    #[test]
    fn deleting_a_split_token_removes_every_part() {
        let mem = MemoryStore::default();
        let store = Chunked::new(&mem, 3);
        store.set("a@t", "abcdefg").unwrap();
        store.set("b", "xyz").unwrap();
        store.delete("a@t").unwrap();
        assert_eq!(mem.keys(), ["b"]);
    }

    #[test]
    fn a_missing_part_reads_as_no_token() {
        let mem = MemoryStore::default();
        let store = Chunked::new(&mem, 4);
        store.set("me", "0123456789").unwrap();
        mem.delete("me#1").unwrap();
        assert_eq!(store.get("me").unwrap(), None);
    }

    // ---- the rename from kelma ----

    #[test]
    fn a_chunk_head_with_either_prefix_reads_back() {
        for head in ["kelma-chunks:2", "ironteams-chunks:2"] {
            let mem = MemoryStore::default();
            mem.set("me", head).unwrap();
            mem.set("me#0", "ab").unwrap();
            mem.set("me#1", "cd").unwrap();
            assert_eq!(
                Chunked::new(&mem, 2).get("me").unwrap().as_deref(),
                Some("abcd")
            );
        }
    }

    #[test]
    fn rewriting_an_old_chunked_token_drops_its_parts() {
        let mem = MemoryStore::default();
        mem.set("me", "kelma-chunks:3").unwrap();
        for i in 0..3 {
            mem.set(&format!("me#{i}"), "xx").unwrap();
        }
        Chunked::new(&mem, 8).set("me", "short").unwrap();
        assert_eq!(mem.keys(), ["me"]);
    }

    #[test]
    fn a_sign_in_under_the_old_service_moves_to_the_new_one_on_read() {
        let (new, old) = (MemoryStore::default(), MemoryStore::default());
        old.set("default", "rt-old").unwrap();
        let m = Migrating {
            new: &new,
            old: &old,
        };
        assert_eq!(m.get("default").unwrap().as_deref(), Some("rt-old"));
        assert_eq!(new.get("default").unwrap().as_deref(), Some("rt-old"));
        assert!(old.keys().is_empty());
        // The second read comes from the new service.
        assert_eq!(m.get("default").unwrap().as_deref(), Some("rt-old"));
    }

    #[test]
    fn the_new_service_wins_over_a_stale_old_entry() {
        let (new, old) = (MemoryStore::default(), MemoryStore::default());
        new.set("default", "rt-new").unwrap();
        old.set("default", "rt-old").unwrap();
        let m = Migrating {
            new: &new,
            old: &old,
        };
        assert_eq!(m.get("default").unwrap().as_deref(), Some("rt-new"));
        assert_eq!(old.get("default").unwrap().as_deref(), Some("rt-old"));
    }

    #[test]
    fn nothing_anywhere_reads_as_no_token_and_writes_go_to_the_new_service() {
        let (new, old) = (MemoryStore::default(), MemoryStore::default());
        let m = Migrating {
            new: &new,
            old: &old,
        };
        assert_eq!(m.get("default").unwrap(), None);
        old.set("default", "stale").unwrap();
        m.set("default", "rt").unwrap();
        assert_eq!(new.get("default").unwrap().as_deref(), Some("rt"));
        assert!(old.keys().is_empty());
        m.delete("default").unwrap();
        assert!(new.keys().is_empty());
    }

    #[test]
    fn an_old_chunked_token_migrates_part_by_part_and_reads_whole() {
        let (new, old) = (MemoryStore::default(), MemoryStore::default());
        old.set("me", "kelma-chunks:2").unwrap();
        old.set("me#0", "ab").unwrap();
        old.set("me#1", "cd").unwrap();
        let m = Migrating {
            new: &new,
            old: &old,
        };
        assert_eq!(
            Chunked::new(&m, 2).get("me").unwrap().as_deref(),
            Some("abcd")
        );
        assert!(old.keys().is_empty());
        assert_eq!(new.keys(), ["me", "me#0", "me#1"]);
        // Deleting through the wrapper clears every part.
        Chunked::new(&m, 2).delete("me").unwrap();
        assert!(new.keys().is_empty());
    }

    // ---- accounts and orgs (X2.1) ----

    const OLD: &str = r#"{"account":"default","tenant":"organizations","epid":"e1","self_mri":"8:orgid:me","display_name":"Me"}"#;

    fn old_config() -> Config {
        let mut c: Config = serde_json::from_str(OLD).unwrap();
        c.normalize();
        c
    }

    #[test]
    fn old_config_migrates_to_one_account_with_the_old_label() {
        let c = old_config();
        assert_eq!(c.accounts.len(), 1);
        let a = &c.accounts[0];
        assert_eq!(a.label, "default");
        assert_eq!(a.epid, "e1");
        assert_eq!(a.tenant, "organizations");
        assert_eq!(a.self_mri.as_deref(), Some("8:orgid:me"));
        assert_eq!(a.display_name.as_deref(), Some("Me"));
        // The legacy fields still hold the active account's values.
        assert_eq!((c.account.as_str(), c.epid.as_str()), ("default", "e1"));
    }

    #[test]
    fn migrated_account_reads_the_old_keyring_entry_without_writes() {
        let store = MemoryStore::default();
        store.set("default", "rt-old").unwrap();
        let c = old_config();
        let s = stored_session_in(&store, &c).unwrap().unwrap();
        assert_eq!(s.refresh_token, "rt-old");
        assert_eq!(s.tenant, "organizations");
        assert_eq!(s.epid, "e1");
        assert_eq!(store.keys(), vec!["default".to_string()], "nothing written");
    }

    #[test]
    fn load_config_of_an_old_file_migrates_in_memory_and_leaves_the_file_alone() {
        let dir =
            std::env::temp_dir().join(format!("ironteams-session-mig-{}", std::process::id()));
        let p = Paths {
            config_dir: dir.join("config"),
            data_dir: dir.join("data"),
            cache_dir: dir.join("cache"),
        };
        std::fs::create_dir_all(&p.config_dir).unwrap();
        std::fs::write(p.config_dir.join("config.json"), OLD).unwrap();
        let c = p.load_config().unwrap();
        assert_eq!(c.accounts.len(), 1);
        assert_eq!(
            std::fs::read_to_string(p.config_dir.join("config.json")).unwrap(),
            OLD
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saved_config_keeps_the_legacy_fields_so_an_older_build_still_reads_it() {
        let mut c = old_config();
        c.add_account("work").unwrap();
        c.switch_account("work").unwrap();
        let json = serde_json::to_value(&c).unwrap();
        assert_eq!(json["account"], "work");
        assert_eq!(json["tenant"], "organizations");
        assert!(json["epid"].as_str().unwrap().len() == 36);
        assert_eq!(json["accounts"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn add_switch_remove_accounts() {
        let mut c = old_config();
        c.add_account("work").unwrap();
        assert!(c.add_account("work").is_err(), "duplicate label");
        assert!(c.add_account("").is_err(), "empty label");
        assert!(c.add_account("a@b").is_err(), "label must not contain @");
        assert_eq!(c.account, "default", "adding does not switch");
        let work_epid = c.account_by_label("work").unwrap().epid.clone();
        assert_ne!(work_epid, "e1", "per-account endpoint id");

        c.switch_account("work").unwrap();
        assert_eq!(
            (c.account.as_str(), c.epid.as_str()),
            ("work", work_epid.as_str())
        );
        assert_eq!(c.self_mri, None, "the new account has no identity yet");
        assert!(c.account_by_label("work").unwrap().last_used_ms.is_some());
        assert!(c.switch_account("nope").is_err());

        // Edits through the legacy fields land on the active account.
        c.self_mri = Some("8:orgid:w".into());
        c.sync_active();
        c.switch_account("default").unwrap();
        assert_eq!(c.self_mri.as_deref(), Some("8:orgid:me"));
        assert_eq!(
            c.account_by_label("work").unwrap().self_mri.as_deref(),
            Some("8:orgid:w")
        );

        c.remove_account("default").unwrap();
        assert_eq!(
            c.account, "work",
            "removing the active account switches to another"
        );
        assert_eq!(c.accounts.len(), 1);
        c.remove_account("work").unwrap();
        assert_eq!(
            c.accounts.len(),
            1,
            "the last account is replaced by a fresh signed-out one"
        );
        assert_eq!(c.account, "default");
        assert_ne!(c.epid, work_epid);
        assert!(c.remove_account("ghost").is_err());
    }

    #[test]
    fn save_config_syncs_legacy_field_edits_into_the_active_account() {
        let dir =
            std::env::temp_dir().join(format!("ironteams-session-sync-{}", std::process::id()));
        let p = Paths {
            config_dir: dir.join("config"),
            data_dir: dir.join("data"),
            cache_dir: dir.join("cache"),
        };
        let mut c = p.load_config().unwrap();
        c.display_name = Some("Someone".into());
        p.save_config(&c).unwrap();
        let back = p.load_config().unwrap();
        assert_eq!(back.accounts[0].display_name.as_deref(), Some("Someone"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tokens_are_per_account_and_per_tenant() {
        let store = MemoryStore::default();
        let mut c = old_config();
        c.add_account("work").unwrap();
        store.set("default", "rt-default").unwrap();
        store.set("work", "rt-work").unwrap();
        c.switch_account("work").unwrap();
        assert_eq!(
            stored_session_in(&store, &c)
                .unwrap()
                .unwrap()
                .refresh_token,
            "rt-work"
        );

        // A guest tenant without its own token re-mints from the home token.
        c.switch_tenant("guest-1").unwrap();
        assert_eq!(c.tenant, "guest-1");
        let s = stored_session_in(&store, &c).unwrap().unwrap();
        assert_eq!(
            (s.tenant.as_str(), s.refresh_token.as_str()),
            ("guest-1", "rt-work")
        );

        // Once the guest tenant issued its own token, that one wins and the home one stays.
        store.set("work@guest-1", "rt-work-guest").unwrap();
        let s = stored_session_in(&store, &c).unwrap().unwrap();
        assert_eq!(s.refresh_token, "rt-work-guest");
        assert_eq!(store.get("work").unwrap().as_deref(), Some("rt-work"));
        assert_eq!(token_key("work", "guest-1", None), "work@guest-1");
        assert_eq!(token_key("work", "organizations", None), "work");
        assert_eq!(token_key("work", "home-id", Some("home-id")), "work");

        // Back to the home tenant.
        c.switch_tenant("organizations").unwrap();
        assert_eq!(
            stored_session_in(&store, &c)
                .unwrap()
                .unwrap()
                .refresh_token,
            "rt-work"
        );
    }

    #[test]
    fn a_work_guest_is_read_again_in_each_organization_but_not_at_home() {
        let mut c = old_config();
        c.set_orgs(vec![
            OrgRef {
                tenant_id: "home-id".into(),
                name: "Home".into(),
                is_home: true,
            },
            OrgRef {
                tenant_id: "guest-1".into(),
                name: "Guest".into(),
                is_home: false,
            },
        ]);
        c.self_mri = Some("8:orgid:home-me".into());
        // `organizations` and the home tenant id are the same organization: the same id.
        c.switch_tenant("home-id").unwrap();
        assert_eq!(c.self_mri.as_deref(), Some("8:orgid:home-me"));
        c.switch_tenant("organizations").unwrap();
        assert_eq!(c.self_mri.as_deref(), Some("8:orgid:home-me"));
        // A guest has another id in the other organization.
        c.switch_tenant("guest-1").unwrap();
        assert_eq!(c.self_mri, None);
        // And the home id is read again on the way back.
        c.self_mri = Some("8:orgid:guest-me".into());
        c.switch_tenant("organizations").unwrap();
        assert_eq!(c.self_mri, None);
        // The same tenant again changes nothing.
        c.self_mri = Some("8:orgid:home-me".into());
        c.switch_tenant("organizations").unwrap();
        assert_eq!(c.self_mri.as_deref(), Some("8:orgid:home-me"));
    }

    #[test]
    fn tenant_choice_is_remembered_per_account() {
        let mut c = old_config();
        c.add_account("work").unwrap();
        c.switch_account("work").unwrap();
        c.switch_tenant("guest-1").unwrap();
        c.switch_account("default").unwrap();
        assert_eq!(c.tenant, "organizations");
        c.switch_account("work").unwrap();
        assert_eq!(c.tenant, "guest-1");
    }

    #[test]
    fn org_list_is_cached_and_names_the_home_tenant() {
        let mut c = old_config();
        c.set_orgs(vec![
            OrgRef {
                tenant_id: "home-id".into(),
                name: "Home".into(),
                is_home: true,
            },
            OrgRef {
                tenant_id: "guest-1".into(),
                name: "Guest".into(),
                is_home: false,
            },
        ]);
        let a = c.active_account().unwrap();
        assert_eq!(a.home_tenant.as_deref(), Some("home-id"));
        assert_eq!(a.orgs.len(), 2);
        // The home tenant id maps to the plain account key.
        let store = MemoryStore::default();
        store.set("default", "rt").unwrap();
        c.switch_tenant("home-id").unwrap();
        assert_eq!(
            stored_session_in(&store, &c)
                .unwrap()
                .unwrap()
                .refresh_token,
            "rt"
        );
    }

    #[test]
    fn org_ref_comes_from_a_parsed_tenant() {
        let t = teams_proto::tenants::parse_tenants(&serde_json::json!([
            {"tenantId":"t1","tenantName":"Home","tenantRelationship":"Default"}
        ]));
        let o = OrgRef::from(&t[0]);
        assert_eq!(
            (o.tenant_id.as_str(), o.name.as_str(), o.is_home),
            ("t1", "Home", true)
        );
    }

    #[test]
    fn persist_and_forget_use_the_matching_keys() {
        let store = MemoryStore::default();
        let mut c = old_config();
        c.set_orgs(vec![OrgRef {
            tenant_id: "guest-1".into(),
            name: "G".into(),
            is_home: false,
        }]);
        save_token_in(
            &store,
            &c.account,
            "guest-1",
            c.active_account().and_then(|a| a.home_tenant.as_deref()),
            "x",
        )
        .unwrap();
        store.set("default", "h").unwrap();
        assert_eq!(
            store.keys(),
            vec!["default".to_string(), "default@guest-1".to_string()]
        );
        forget_account_tokens(&store, c.active_account().unwrap()).unwrap();
        assert!(
            store.keys().is_empty(),
            "sign-out removes the home and every guest token"
        );
    }

    #[test]
    fn config_roundtrip_and_default_epid() {
        let dir =
            std::env::temp_dir().join(format!("ironteams-session-test-{}", std::process::id()));
        let p = Paths {
            config_dir: dir.join("config"),
            data_dir: dir.join("data"),
            cache_dir: dir.join("cache"),
        };
        let c = p.load_config().unwrap();
        assert_eq!(c.tenant, "organizations");
        assert_eq!(c.epid.len(), 36);
        let again = p.load_config().unwrap();
        assert_eq!(c, again, "epid must persist across loads");
        let raw = std::fs::read_to_string(dir.join("config/config.json")).unwrap();
        assert!(!raw.contains("refresh"), "config must not contain tokens");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn open_chat_at_defaults_for_old_config_files_and_roundtrips() {
        let old = r#"{"account":"default","tenant":"organizations","epid":"e"}"#;
        let c: Config = serde_json::from_str(old).unwrap();
        assert_eq!(c.open_chat_at, OpenChatAt::FirstUnread);

        let c: Config =
            serde_json::from_str(&old.replace('}', r#","open_chat_at":"newest"}"#)).unwrap();
        assert_eq!(c.open_chat_at, OpenChatAt::Newest);
        let back: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn media_cache_budget_defaults_to_500_mb_and_null_means_no_limit() {
        let old = r#"{"account":"default","tenant":"organizations","epid":"e"}"#;
        let c: Config = serde_json::from_str(old).unwrap();
        assert_eq!(c.media_cache_mb, Some(500), "a file from before the budget");
        assert_eq!(Config::default().media_cache_mb, Some(500));

        let c: Config =
            serde_json::from_str(&old.replace('}', r#","media_cache_mb":128}"#)).unwrap();
        assert_eq!(c.media_cache_mb, Some(128));

        let unlimited: Config =
            serde_json::from_str(&old.replace('}', r#","media_cache_mb":null}"#)).unwrap();
        assert_eq!(unlimited.media_cache_mb, None);
        let back: Config =
            serde_json::from_str(&serde_json::to_string(&unlimited).unwrap()).unwrap();
        assert_eq!(back.media_cache_mb, None, "no limit survives a save");
    }

    #[test]
    fn config_without_calendar_fields_still_loads() {
        let old = r#"{"account":"default","tenant":"organizations","epid":"e"}"#;
        let c: Config = serde_json::from_str(old).unwrap();
        assert_eq!((c.calendar_view, c.calendar_scale), (None, None));
        let c = Config {
            calendar_view: Some("day:3".into()),
            calendar_scale: Some(15),
            ..c
        };
        let back: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn calendar_settings_and_saved_views_default_for_old_files_and_roundtrip() {
        let old = r#"{"account":"default","tenant":"organizations","epid":"e"}"#;
        let c: Config = serde_json::from_str(old).unwrap();
        assert_eq!(c.calendar_settings, CalendarSettings::default());
        assert_eq!(c.calendar_settings.first_day, 1, "Monday");
        assert!(c.calendar_settings.show_weekends);
        assert!(!c.calendar_settings.week_numbers);
        assert!(c.calendar_saved_views.is_empty());

        // A partial settings object keeps the defaults of what it leaves out.
        let c: Config = serde_json::from_str(&old.replace(
            '}',
            r#","calendar_settings":{"first_day":0,"second_tz_min":-300}}"#,
        ))
        .unwrap();
        assert_eq!(c.calendar_settings.first_day, 0);
        assert_eq!(c.calendar_settings.second_tz_min, Some(-300));
        assert_eq!(
            c.calendar_settings.second_tz, None,
            "no zone yet: the fixed offset shows"
        );
        assert!(c.calendar_settings.show_weekends);

        let mut c = c;
        c.calendar_saved_views.push(SavedView {
            name: "Planning".into(),
            view: "day:3".into(),
            scale: 15,
        });
        let back: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn config_written_before_the_composer_settings_still_loads() {
        let old = r#"{"account":"default","tenant":"organizations","epid":"e"}"#;
        let c: Config = serde_json::from_str(old).unwrap();
        assert!(c.enter_sends, "Enter sends by default");
        assert_eq!(c.skin_tone, 0);
        assert!(c.recent_emoji.is_empty());
        let mut c = c;
        c.enter_sends = false;
        c.skin_tone = 3;
        c.recent_emoji = vec!["👍".into()];
        let back: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, c);
    }

    // ---- one writer for config.json, and removed tokens stay removed (X2.1) ----

    fn temp_paths(tag: &str) -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let p = Paths {
            config_dir: dir.path().join(format!("{tag}-config")),
            data_dir: dir.path().join(format!("{tag}-data")),
            cache_dir: dir.path().join(format!("{tag}-cache")),
        };
        (dir, p)
    }

    #[test]
    fn an_account_switch_survives_an_engine_save() {
        let (_dir, p) = temp_paths("race");
        let mut c = p.load_config().unwrap();
        c.add_account("second").unwrap();
        p.save_config(&c).unwrap();

        // The engine started on `default` and keeps its own copy.
        let mut engine = p.load_config().unwrap();
        assert_eq!(engine.account, "default");

        // Settings switches to `second` and to a guest organization.
        p.update_config(|c| {
            c.switch_account("second")?;
            c.switch_tenant("guest-1")
        })
        .unwrap();

        // The engine then saves a composer preference from its (older) copy.
        engine.enter_sends = false;
        engine.skin_tone = 4;
        engine.calendar_scale = Some(15);
        p.save_app_prefs(&engine).unwrap();

        let back = p.load_config().unwrap();
        assert_eq!(back.account, "second", "the switch was not overwritten");
        assert_eq!(back.tenant, "guest-1");
        assert_eq!(back.epid, p.load_config().unwrap().epid);
        assert_eq!(back.accounts.len(), 2);
        assert!(!back.enter_sends, "the engine's own settings were saved");
        assert_eq!(back.skin_tone, 4);
        assert_eq!(back.calendar_scale, Some(15));
    }

    #[test]
    fn update_config_saves_nothing_when_the_change_fails() {
        let (_dir, p) = temp_paths("fail");
        p.load_config().unwrap();
        let before = std::fs::read_to_string(p.config_path()).unwrap();
        let r = p.update_config(|c| {
            c.switch_tenant("guest-1")?;
            c.switch_account("nope")
        });
        assert!(r.is_err());
        assert_eq!(std::fs::read_to_string(p.config_path()).unwrap(), before);
    }

    fn corrupt_files(p: &Paths) -> Vec<std::path::PathBuf> {
        let mut v: Vec<_> = std::fs::read_dir(&p.config_dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|f| {
                f.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("config.json.corrupt-")
            })
            .collect();
        v.sort();
        v
    }

    #[test]
    fn an_unparsable_config_is_set_aside_and_the_app_goes_on_with_defaults() {
        for (tag, junk) in [
            ("empty", &b""[..]),
            ("cut", &br#"{"account":"work","tenant":"organiz"#[..]),
            ("nuls", &[0u8; 64][..]),
            ("not-utf8", &[0xff, 0xfe, 0x7b, 0xc3][..]),
        ] {
            let (_dir, p) = temp_paths(tag);
            std::fs::create_dir_all(&p.config_dir).unwrap();
            std::fs::write(p.config_path(), junk).unwrap();

            let c = p.load_config_as(None).expect("recovers instead of failing");
            assert_eq!(c.account, "default", "{tag}");
            let aside = corrupt_files(&p);
            assert_eq!(aside.len(), 1, "{tag}: the old file is kept");
            assert_eq!(std::fs::read(&aside[0]).unwrap(), junk, "{tag}");
            // The next load reads a good file and leaves nothing more behind.
            assert_eq!(p.load_config_as(None).unwrap().epid, c.epid, "{tag}");
            assert_eq!(corrupt_files(&p).len(), 1, "{tag}");
        }
    }

    #[test]
    fn a_config_that_is_json_but_not_a_config_keeps_its_readable_accounts() {
        let (_dir, p) = temp_paths("salvage");
        std::fs::create_dir_all(&p.config_dir).unwrap();
        // `epid` is missing and `enter_sends` has the wrong type: the whole file is rejected;
        // `work` parses by itself, `second` has no tenant and is dropped.
        std::fs::write(
            p.config_path(),
            r#"{"account":"work","tenant":"organizations","enter_sends":"yes",
                "accounts":[
                  {"label":"work","tenant":"organizations","epid":"e-1","self_mri":"8:orgid:me"},
                  {"label":"second","epid":"e-2"}]}"#,
        )
        .unwrap();
        let c = p.load_config_as(None).unwrap();
        assert_eq!(c.account, "work");
        assert_eq!(c.epid, "e-1");
        assert_eq!(c.self_mri.as_deref(), Some("8:orgid:me"));
        assert_eq!(
            c.accounts
                .iter()
                .map(|a| a.label.as_str())
                .collect::<Vec<_>>(),
            ["work"]
        );
        assert_eq!(corrupt_files(&p).len(), 1);

        // The token is in the keyring under the label: the account still signs in.
        let keyring = MemoryStore::default();
        save_token_in(&keyring, "work", "organizations", None, "refresh-token").unwrap();
        let s = stored_session_in(&keyring, &c).unwrap().expect("signs in");
        assert_eq!(s.refresh_token, "refresh-token");
    }

    #[test]
    fn a_default_account_still_signs_in_from_the_keyring_after_a_recovery() {
        let (_dir, p) = temp_paths("keyring");
        std::fs::create_dir_all(&p.config_dir).unwrap();
        std::fs::write(p.config_path(), b"").unwrap();
        let keyring = MemoryStore::default();
        save_token_in(&keyring, "default", "organizations", None, "rt").unwrap();
        let c = p.load_config_as(None).unwrap();
        assert!(stored_session_in(&keyring, &c).unwrap().is_some());
    }

    #[test]
    fn a_saved_config_leaves_no_temp_file_and_reads_back() {
        let (_dir, p) = temp_paths("atomic");
        let mut c = p.load_config().unwrap();
        c.skin_tone = 3;
        p.save_config(&c).unwrap();
        assert!(!p.config_path().with_extension("json.tmp").exists());
        assert_eq!(p.load_config().unwrap().skin_tone, 3);
    }

    #[test]
    fn a_token_save_after_sign_out_does_not_write_the_token_back() {
        let store = MemoryStore::default();
        let sess = teams_proto::Session {
            tenant: "organizations".into(),
            refresh_token: "rotated".into(),
            epid: "e".into(),
        };
        let mut c = old_config();
        c.account = "signout-race".into();
        c.normalize();
        store.set("signout-race", "old").unwrap();

        // The saver runs while the account is signed in: it writes.
        persist_session_in(&store, &c, &sess).unwrap();
        assert_eq!(store.keys(), vec!["signout-race".to_string()]);

        // Sign-out forgets the tokens and marks the account.
        let acct = c.active_account().unwrap().clone();
        forget_account_tokens(&store, &acct).unwrap();
        assert!(store.keys().is_empty());
        assert!(tokens_revoked("signout-race"));

        // The saver's next round (or one already in flight) must not bring them back.
        persist_session_in(&store, &c, &sess).unwrap();
        assert!(store.keys().is_empty(), "the removed token stayed removed");

        // A new account that reuses the label can store tokens again.
        allow_account_tokens("signout-race");
        persist_session_in(&store, &c, &sess).unwrap();
        assert_eq!(store.keys(), vec!["signout-race".to_string()]);
    }

    /// A keyring whose writes wait for an unlock prompt, and run `during` while they wait.
    struct SlowStore<'a> {
        inner: &'a MemoryStore,
        during: Box<dyn Fn() + Send + Sync + 'a>,
    }

    impl TokenStore for SlowStore<'_> {
        fn get(&self, key: &str) -> Result<Option<String>> {
            self.inner.get(key)
        }
        fn set(&self, key: &str, token: &str) -> Result<()> {
            (self.during)();
            self.inner.set(key, token)
        }
        fn delete(&self, key: &str) -> Result<()> {
            self.inner.delete(key)
        }
    }

    fn race_config(label: &str) -> (Config, teams_proto::Session) {
        let mut c = old_config();
        c.account = label.into();
        c.normalize();
        let sess = teams_proto::Session {
            tenant: "organizations".into(),
            refresh_token: "rotated".into(),
            epid: "e".into(),
        };
        (c, sess)
    }

    #[test]
    fn a_token_save_waiting_for_the_keyring_does_not_hold_up_the_sign_out_check() {
        let mem = MemoryStore::default();
        let (c, sess) = race_config("locked-keyring");
        // While the write waits for the keyring, another thread (an other-account listener on a
        // runtime worker) asks whether the account was signed out.
        let store = SlowStore {
            inner: &mem,
            during: Box::new(|| {
                let (done, answered) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _ = done.send(tokens_revoked("locked-keyring"));
                });
                assert_eq!(
                    answered.recv_timeout(std::time::Duration::from_secs(5)),
                    Ok(false),
                    "tokens_revoked waited for the keyring write"
                );
            }),
        };
        persist_session_in(&store, &c, &sess).unwrap();
        assert_eq!(mem.keys(), vec!["locked-keyring".to_string()]);
    }

    #[test]
    fn a_sign_out_while_the_token_is_written_still_removes_it() {
        let mem = MemoryStore::default();
        let (c, sess) = race_config("signout-midwrite");
        let acct = c.active_account().unwrap().clone();
        // Sign-out runs (on another thread) while the write waits for the keyring.
        let store = SlowStore {
            inner: &mem,
            during: Box::new(|| {
                let acct = acct.clone();
                std::thread::spawn(move || {
                    forget_account_tokens(&MemoryStore::default(), &acct).unwrap();
                })
                .join()
                .unwrap();
            }),
        };
        persist_session_in(&store, &c, &sess).unwrap();
        assert!(tokens_revoked("signout-midwrite"));
        assert!(mem.keys().is_empty(), "the written token was removed again");
    }

    #[test]
    fn each_account_and_guest_organization_has_its_own_cache_file() {
        let mut c = old_config();
        assert_eq!(
            c.db_file_name(),
            "cache.sqlite",
            "the first account keeps its cache"
        );
        c.add_account("work").unwrap();
        c.switch_account("work").unwrap();
        assert_eq!(c.db_file_name(), "cache-work.sqlite");
        c.switch_tenant("guest-1").unwrap();
        assert_eq!(c.db_file_name(), "cache-work-guest-1.sqlite");
        c.set_orgs(vec![OrgRef {
            tenant_id: "home-id".into(),
            name: "Home".into(),
            is_home: true,
        }]);
        c.switch_tenant("home-id").unwrap();
        assert_eq!(
            c.db_file_name(),
            "cache-work.sqlite",
            "the home tenant id is the home org"
        );
        let p = Paths {
            config_dir: "/c".into(),
            data_dir: "/d".into(),
            cache_dir: "/x".into(),
        };
        assert_eq!(p.db_path_for(&c), PathBuf::from("/d/cache-work.sqlite"));
    }

    #[test]
    fn each_account_and_guest_organization_has_its_own_transcripts_file() {
        let mut c = old_config();
        assert_eq!(c.transcripts_file_name(), "transcripts.sqlite");
        c.add_account("work").unwrap();
        c.switch_account("work").unwrap();
        assert_eq!(c.transcripts_file_name(), "transcripts-work.sqlite");
        c.switch_tenant("guest-1").unwrap();
        assert_eq!(c.transcripts_file_name(), "transcripts-work-guest-1.sqlite");
        let p = Paths {
            config_dir: "/c".into(),
            data_dir: "/d".into(),
            cache_dir: "/x".into(),
        };
        assert_eq!(
            p.transcripts_path_for(&c),
            PathBuf::from("/d/transcripts-work-guest-1.sqlite")
        );
    }

    // ---- account kinds and forward-compatible entries ----

    fn acct(label: &str, kind: Option<&str>, last_used_ms: Option<i64>) -> serde_json::Value {
        let mut v = serde_json::json!({
            "label": label,
            "tenant": "organizations",
            "epid": format!("ep-{label}"),
            "last_used_ms": last_used_ms,
        });
        if let Some(k) = kind {
            v["kind"] = k.into();
        }
        v
    }

    fn config_with(active: &str, accounts: Vec<serde_json::Value>) -> Config {
        let mut c: Config = serde_json::from_value(serde_json::json!({
            "account": active,
            "tenant": "organizations",
            "epid": format!("ep-{active}"),
            "accounts": accounts,
        }))
        .unwrap();
        c.normalize();
        c
    }

    #[test]
    fn a_missing_kind_is_a_work_account_and_is_not_written() {
        let a: Account = serde_json::from_value(acct("work", None, None)).unwrap();
        assert_eq!(a.kind, AccountKind::Work);
        assert!(a.is_usable());
        assert_eq!(a.last_unread, None);
        assert!(a.extra.is_empty());
        let back = serde_json::to_value(&a).unwrap();
        assert!(back.get("kind").is_none(), "{back}");

        // The same for an explicit "work".
        let a: Account = serde_json::from_value(acct("work", Some("work"), None)).unwrap();
        assert_eq!(a.kind, AccountKind::Work);
    }

    #[test]
    fn an_unknown_kind_and_unknown_fields_are_written_back_unchanged() {
        let mut raw = acct("pers", Some("future"), Some(7));
        raw["last_unread"] = 3.into();
        raw["future_field"] = serde_json::json!({"a": [1, 2], "b": null});
        let a: Account = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(a.kind, AccountKind::Unknown("future".into()));
        assert!(!a.is_usable());
        assert_eq!(a.last_unread, Some(3));
        assert_eq!(a.extra.len(), 1);

        let back = serde_json::to_value(&a).unwrap();
        assert_eq!(back["kind"], "future");
        assert_eq!(back["future_field"], raw["future_field"]);
        assert_eq!(back["last_unread"], 3);
        // And it reads the same again.
        assert_eq!(serde_json::from_value::<Account>(back).unwrap(), a);
    }

    #[test]
    fn a_kind_of_the_wrong_type_does_not_break_the_file() {
        let mut raw = acct("odd", None, None);
        raw["kind"] = serde_json::json!({"x": 1});
        let a: Account = serde_json::from_value(raw).unwrap();
        assert!(matches!(a.kind, AccountKind::Unknown(_)));
        let mut raw = acct("nul", None, None);
        raw["kind"] = serde_json::Value::Null;
        assert_eq!(
            serde_json::from_value::<Account>(raw).unwrap().kind,
            AccountKind::Work
        );
    }

    #[test]
    fn an_old_config_without_the_new_fields_loads() {
        let old = r#"{"account":"default","tenant":"organizations","epid":"e",
            "accounts":[{"label":"default","tenant":"organizations","epid":"e"}]}"#;
        let mut c: Config = serde_json::from_str(old).unwrap();
        c.normalize();
        let a = &c.accounts[0];
        assert_eq!(
            (a.kind.clone(), a.last_unread, a.extra.len()),
            (AccountKind::Work, None, 0)
        );
    }

    #[test]
    fn usable_accounts_skips_unknown_kinds() {
        let c = config_with(
            "work",
            vec![
                acct("work", None, Some(1)),
                acct("pers", Some("future"), Some(9)),
                acct("other", Some("work"), None),
            ],
        );
        let labels: Vec<_> = c.usable_accounts().map(|a| a.label.as_str()).collect();
        assert_eq!(labels, ["work", "other"]);
        assert_eq!(c.accounts.len(), 3, "the unknown one stays in the list");
    }

    #[test]
    fn startup_falls_back_when_the_active_account_is_unknown() {
        let (_dir, p) = temp_paths("kind-fallback");
        std::fs::create_dir_all(&p.config_dir).unwrap();
        let mut raw = serde_json::json!({
            "account": "pers",
            "tenant": "t-pers",
            "epid": "ep-pers",
            "self_mri": "8:orgid:pers",
            "accounts": [
                acct("old", None, Some(1)),
                acct("pers", Some("future"), Some(100)),
                acct("recent", None, Some(50)),
            ],
        });
        raw["accounts"][1]["tenant"] = "t-pers".into();
        raw["accounts"][1]["future_field"] = "keep me".into();
        std::fs::write(p.config_path(), raw.to_string()).unwrap();

        let c = p.load_config().unwrap();
        assert_eq!(c.account, "recent", "the most recently used work account");
        assert_eq!(c.epid, "ep-recent");
        assert_eq!(c.tenant, "organizations");
        assert_eq!(
            c.self_mri, None,
            "the legacy fields follow the new active one"
        );

        // Saving keeps the entry it skipped exactly as it was.
        p.save_config(&c).unwrap();
        let written: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(p.config_path()).unwrap()).unwrap();
        assert_eq!(written["account"], "recent");
        let pers = written["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["label"] == "pers")
            .expect("not removed");
        assert_eq!(pers["kind"], "future");
        assert_eq!(pers["future_field"], "keep me");
        assert_eq!(pers["tenant"], "t-pers");
        assert_eq!(pers["epid"], "ep-pers");
        assert_eq!(pers["last_used_ms"], 100);
    }

    #[test]
    fn startup_adds_a_fresh_account_when_none_is_usable() {
        let c = config_with(
            "default",
            vec![
                acct("default", Some("future"), Some(1)),
                acct("pers2", Some("future"), Some(2)),
            ],
        );
        assert_eq!(c.account, "default-2", "a free label, not the unknown one");
        assert_eq!(c.accounts.len(), 3);
        assert!(c.active_account().unwrap().is_usable());
        assert_eq!(
            c.account_by_label("default").unwrap().kind,
            AccountKind::Unknown("future".into())
        );
    }

    #[test]
    fn switching_to_an_unknown_account_is_refused() {
        let mut c = config_with(
            "work",
            vec![
                acct("work", None, Some(1)),
                acct("pers", Some("future"), None),
            ],
        );
        let before = c.clone();
        let err = c.switch_account("pers").unwrap_err().to_string();
        assert!(
            err.contains("pers") && err.contains("does not support"),
            "{err}"
        );
        assert_eq!(c.account, "work");
        assert_eq!(
            c.account_by_label("pers"),
            before.account_by_label("pers"),
            "not rewritten, not even its last_used_ms"
        );
        // A usable one still works.
        c.add_account("second").unwrap();
        c.switch_account("second").unwrap();
        assert_eq!(c.account, "second");
    }

    #[test]
    fn an_unknown_account_is_never_removed() {
        let mut c = config_with(
            "work",
            vec![
                acct("work", None, Some(1)),
                acct("pers", Some("future"), None),
            ],
        );
        assert!(c.remove_account("pers").is_err());
        assert!(c.account_by_label("pers").is_some());

        // Removing the only usable account leaves a fresh signed-out one beside the unknown.
        c.remove_account("work").unwrap();
        assert_eq!(c.account, "default");
        assert!(c.active_account().unwrap().is_usable());
        assert!(c.account_by_label("pers").is_some());
        assert_eq!(c.accounts.len(), 2);
    }

    #[test]
    fn removing_the_active_account_picks_a_usable_one() {
        let mut c = config_with(
            "work",
            vec![
                acct("work", None, Some(1)),
                acct("pers", Some("future"), Some(999)),
                acct("b", None, Some(5)),
            ],
        );
        c.remove_account("work").unwrap();
        assert_eq!(c.account, "b", "never the more recent unknown account");
    }

    #[test]
    fn last_unread_is_saved_per_account_and_survives_a_save() {
        let (_dir, p) = temp_paths("unread");
        let mut c = p.load_config().unwrap();
        c.add_account("second").unwrap();
        p.save_config(&c).unwrap();

        p.update_config(|c| {
            c.set_last_unread("second", 12)?;
            c.set_last_unread("default", 0)
        })
        .unwrap();
        let back = p.load_config().unwrap();
        assert_eq!(
            back.account_by_label("second").unwrap().last_unread,
            Some(12)
        );
        assert_eq!(
            back.account_by_label("default").unwrap().last_unread,
            Some(0)
        );

        // Switching and saving (which syncs the legacy fields) does not clear it.
        p.update_config(|c| c.switch_account("second")).unwrap();
        p.save_config(&p.load_config().unwrap()).unwrap();
        assert_eq!(
            p.load_config()
                .unwrap()
                .account_by_label("second")
                .unwrap()
                .last_unread,
            Some(12)
        );

        let mut c = p.load_config().unwrap();
        assert!(c.set_last_unread("nope", 1).is_err());
    }

    #[test]
    fn last_unread_is_not_written_for_an_unknown_account() {
        let mut c = config_with(
            "work",
            vec![acct("work", None, None), acct("pers", Some("future"), None)],
        );
        assert!(c.set_last_unread("pers", 4).is_err());
        assert_eq!(c.account_by_label("pers").unwrap().last_unread, None);
    }

    // ---- personal (Teams free) accounts ----

    #[test]
    fn a_personal_account_round_trips_and_is_usable() {
        let mut raw = acct("home", Some("personal"), Some(3));
        raw["tenant"] = "consumers".into();
        let a: Account = serde_json::from_value(raw).unwrap();
        assert_eq!(a.kind, AccountKind::Personal);
        assert!(a.is_usable() && a.is_personal());
        let back = serde_json::to_value(&a).unwrap();
        assert_eq!(back["kind"], "personal");
        assert_eq!(serde_json::from_value::<Account>(back).unwrap(), a);
    }

    #[test]
    fn an_account_an_older_build_saved_without_its_kind_is_personal_by_its_tenant() {
        let mut raw = acct("home", None, Some(3));
        raw["tenant"] = "consumers".into();
        let c = config_with("work", vec![acct("work", None, Some(1)), raw]);
        let home = c.account_by_label("home").unwrap();
        assert_eq!(home.kind, AccountKind::Personal);
        // A work account keeps its kind.
        assert_eq!(c.account_by_label("work").unwrap().kind, AccountKind::Work);
    }

    #[test]
    fn adding_a_personal_account_gives_it_the_consumers_tenant_and_its_own_files() {
        let mut c = config_with("work", vec![acct("work", None, Some(1))]);
        let a = c.add_personal_account("home").unwrap();
        assert_eq!(a.kind, AccountKind::Personal);
        assert_eq!(a.tenant, "consumers");
        assert!(
            c.add_personal_account("home").is_err(),
            "the label is taken"
        );
        assert!(c.add_personal_account("bad label").is_err());
        assert!(!c.is_personal(), "adding does not switch");
        c.switch_account("home").unwrap();
        assert!(c.is_personal());
        assert_eq!(c.tenant, "consumers");
        assert_eq!(c.active_token_key(), "home@consumers");
        assert_eq!(c.db_file_name(), "cache-home-consumers.sqlite");
        // No work home: `organizations` is refused, and its own tenant is no organization.
        assert!(c.switch_tenant("organizations").is_err());
        c.set_orgs(vec![OrgRef {
            tenant_id: MSA.into(),
            name: "Microsoft accounts".into(),
            is_home: true,
        }]);
        assert!(c.active_account().unwrap().orgs.is_empty());
        assert_eq!(c.active_account().unwrap().home_tenant, None);
        assert_eq!(c.tenant, "consumers");
        // The work account is as it was.
        c.switch_account("work").unwrap();
        assert!(!c.is_personal());
        assert_eq!(c.active_token_key(), "work");
        assert_eq!(c.db_file_name(), "cache-work.sqlite");
    }

    const MSA: &str = "9188040d-6c67-4c5b-b112-36a304b66dad";

    #[test]
    fn a_personal_account_can_work_in_an_organization_it_is_a_guest_of() {
        let store = MemoryStore::default();
        let mut c = config_with("work", vec![acct("work", None, Some(1))]);
        c.add_personal_account("home").unwrap();
        c.switch_account("home").unwrap();
        // Its guest organizations are kept, never as a home, never its own tenant.
        let changed = c.set_account_orgs(
            "home",
            vec![
                OrgRef {
                    tenant_id: "guest-1".into(),
                    name: "Contoso".into(),
                    is_home: true,
                },
                OrgRef {
                    tenant_id: MSA.into(),
                    name: "MSA".into(),
                    is_home: false,
                },
            ],
        );
        assert!(changed);
        let orgs = c.active_account().unwrap().orgs.clone();
        assert_eq!(orgs.len(), 1);
        assert_eq!(orgs[0].tenant_id, "guest-1");
        assert!(!orgs[0].is_home);
        assert!(!c.set_account_orgs("home", orgs), "the same list again");
        // In the guest organization it runs as a work account there, with its own token entry
        // and cache, and never starts from another entry. Who it is there is read again.
        c.self_mri = Some("8:live:me".into());
        c.switch_tenant("guest-1").unwrap();
        assert_eq!(c.self_mri, None);
        assert!(!c.is_personal());
        assert!(c.is_personal_account());
        assert_eq!(c.active_token_key(), "home@guest-1");
        assert_eq!(c.db_file_name(), "cache-home-guest-1.sqlite");
        store.set("home", "WORK-RT").unwrap();
        store.set("home@consumers", "PERSONAL-RT").unwrap();
        assert!(stored_session_in(&store, &c).unwrap().is_none());
        store.set("home@guest-1", "GUEST-RT").unwrap();
        let s = stored_session_in(&store, &c).unwrap().unwrap();
        assert_eq!(
            (s.refresh_token.as_str(), s.tenant.as_str()),
            ("GUEST-RT", "guest-1")
        );
        // Back to the personal entry: by `consumers` or the Microsoft account tenant id.
        c.switch_tenant(MSA).unwrap();
        assert_eq!(c.tenant, "consumers");
        assert!(c.is_personal());
        c.switch_tenant("guest-1").unwrap();
        // Removing it deletes the guest entry and its own one, wherever it is.
        let home = c.account_by_label("home").unwrap().clone();
        forget_account_tokens(&store, &home).unwrap();
        assert!(store.keys().is_empty(), "{:?}", store.keys());
        allow_account_tokens("home");
        // A work account never takes the personal tenant.
        c.switch_account("work").unwrap();
        assert!(c.switch_tenant("consumers").is_err());
        assert!(c.switch_tenant(MSA).is_err());
    }

    #[test]
    fn a_window_of_its_own_runs_its_account_and_leaves_the_active_one_on_disk() {
        let (_dir, p) = temp_paths("window");
        let mut c = p.load_config().unwrap();
        c.add_account("second").unwrap();
        p.save_config(&c).unwrap();
        assert_eq!(p.active_label_on_disk().as_deref(), Some("default"));

        // The window of `second` sees `second` active.
        let w = p.load_config_as(Some("second")).unwrap();
        assert_eq!(w.account, "second");
        // It switches its organization and saves: the file keeps `default` active and
        // remembers the organization in `second`'s entry.
        p.update_config_as(Some("second"), |c| c.switch_tenant("guest-1"))
            .unwrap();
        let disk = p.load_config_as(None).unwrap();
        assert_eq!(disk.account, "default");
        assert_eq!(disk.tenant, "organizations");
        assert_eq!(disk.account_by_label("second").unwrap().tenant, "guest-1");
        assert_eq!(p.load_config_as(Some("second")).unwrap().tenant, "guest-1");
        // The main window's change in the meantime is not undone by the window's save.
        p.update_config_as(None, |c| {
            c.enter_sends = false;
            Ok(())
        })
        .unwrap();
        p.update_config_as(Some("second"), |c| {
            c.skin_tone = 2;
            Ok(())
        })
        .unwrap();
        let disk = p.load_config_as(None).unwrap();
        assert!(!disk.enter_sends);
        assert_eq!(disk.skin_tone, 2);
        assert_eq!(disk.account, "default");
        // An unknown label is ignored: the config's own choice runs.
        assert_eq!(p.load_config_as(Some("gone")).unwrap().account, "default");
        assert!(p.config_dir.join("config.lock").exists());
    }

    #[test]
    fn a_personal_account_never_starts_from_a_work_token() {
        let store = MemoryStore::default();
        let mut c = config_with("work", vec![acct("work", None, Some(1))]);
        c.add_personal_account("home").unwrap();
        // A work token under the plain label "home" (a work account of that name removed long
        // ago, say) is not used for the personal account.
        store.set("home", "WORK-RT").unwrap();
        c.switch_account("home").unwrap();
        assert!(stored_session_in(&store, &c).unwrap().is_none());
        // Its own token is.
        store.set("home@consumers", "PERSONAL-RT").unwrap();
        let s = stored_session_in(&store, &c).unwrap().unwrap();
        assert_eq!(s.refresh_token, "PERSONAL-RT");
        assert_eq!(s.tenant, "consumers");
        // And removing it deletes its own entry (and the plain label, as for every account).
        let home = c.account_by_label("home").unwrap().clone();
        forget_account_tokens(&store, &home).unwrap();
        assert!(store.keys().is_empty(), "{:?}", store.keys());
        allow_account_tokens("home");
    }

    #[test]
    fn the_active_token_key_is_the_label_or_label_at_tenant() {
        let mut c = config_with("work", vec![acct("work", None, None)]);
        assert_eq!(c.active_token_key(), "work");
        c.switch_tenant("guest-1").unwrap();
        assert_eq!(c.active_token_key(), "work@guest-1");
        c.set_orgs(vec![OrgRef {
            tenant_id: "home-id".into(),
            name: "Home".into(),
            is_home: true,
        }]);
        c.switch_tenant("home-id").unwrap();
        assert_eq!(c.active_token_key(), "work");
    }

    // ---- the ElevenLabs key ----

    /// A store whose reads fail.
    struct Broken;
    impl TokenStore for Broken {
        fn get(&self, _: &str) -> Result<Option<String>> {
            Err(Error::Account("keyring down".into()))
        }
        fn set(&self, _: &str, _: &str) -> Result<()> {
            Err(Error::Account("keyring down".into()))
        }
        fn delete(&self, _: &str) -> Result<()> {
            Err(Error::Account("keyring down".into()))
        }
    }

    #[test]
    fn the_stt_key_entry_cannot_be_an_account_label() {
        assert_eq!(STT_KEY_ENTRY, "stt:elevenlabs");
        assert!(!valid_label(STT_KEY_ENTRY));
    }

    #[test]
    fn the_stt_key_is_saved_read_and_removed() {
        let store = MemoryStore::default();
        assert_eq!(stt_key(&store), None);
        set_stt_key(&store, "sk_abc").unwrap();
        assert_eq!(store.keys(), [STT_KEY_ENTRY]);
        assert_eq!(stt_key(&store).as_deref(), Some("sk_abc"));
        delete_stt_key(&store).unwrap();
        assert_eq!(stt_key(&store), None);
        assert!(store.keys().is_empty());
        delete_stt_key(&store).unwrap();
    }

    #[test]
    fn a_keyring_error_reads_as_no_key() {
        assert_eq!(stt_key(&Broken), None);
        assert!(set_stt_key(&Broken, "k").is_err());
    }

    #[test]
    fn forgetting_account_tokens_leaves_the_stt_key() {
        let store = MemoryStore::default();
        set_stt_key(&store, "sk_abc").unwrap();
        let mut c = config_with(
            "work",
            vec![acct("work", None, None), acct("other", None, None)],
        );
        c.switch_tenant("guest-1").unwrap();
        store.set("work", "t1").unwrap();
        store.set("work@guest-1", "t2").unwrap();
        store.set("other", "t3").unwrap();
        for a in c.accounts.clone() {
            forget_account_tokens(&store, &a).unwrap();
        }
        assert_eq!(store.keys(), [STT_KEY_ENTRY]);
        assert_eq!(stt_key(&store).as_deref(), Some("sk_abc"));
    }
}
