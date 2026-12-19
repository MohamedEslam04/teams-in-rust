use super::*;

// ---------------------------------------------------------------------------------------------
// Accounts and orgs.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRow {
    pub label: String,
    pub name: String,
    pub upn: String,
    pub active: bool,
    /// A personal (Teams free) account: the lists show a "Teams free" badge.
    pub personal: bool,
    /// The unread total the account had when it last quit (`Account.last_unread`); 0 when
    /// unknown.
    pub unread: u32,
    /// The id of the theme set for this account (`ThemesFile.accounts`); "" for the app's.
    pub theme: String,
}

/// The usable accounts (an account of a kind this version does not know is left out), each with
/// the unread count it had when it last ran and the theme set for it.
pub fn account_rows(cfg: &session::Config, themes: &appearance::ThemesFile) -> Vec<AccountRow> {
    let mut cfg = cfg.clone();
    cfg.sync_active();
    cfg.usable_accounts()
        .map(|a| AccountRow {
            label: a.label.clone(),
            name: a.display_name.clone().unwrap_or_default(),
            upn: a.upn.clone().unwrap_or_default(),
            active: a.label == cfg.account,
            personal: a.is_personal(),
            unread: a.last_unread.unwrap_or(0),
            theme: themes.accounts.get(&a.label).cloned().unwrap_or_default(),
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrgRow {
    pub tenant: String,
    pub name: String,
    pub home: bool,
    pub active: bool,
}

/// The organizations of the active account: the list read from Teams when there is one, else the
/// one cached in the config. The home org is active while the account signs in to
/// `organizations`.
pub fn org_rows(cfg: &session::Config, live: Option<&[Tenant]>) -> Vec<OrgRow> {
    let cached: Vec<session::OrgRef>;
    let orgs: Vec<(String, String, bool)> = match live {
        Some(t) => t
            .iter()
            .map(|t| (t.id.clone(), t.name.clone(), t.is_home))
            .collect(),
        None => {
            cached = cfg
                .active_account()
                .map(|a| a.orgs.clone())
                .unwrap_or_default();
            cached
                .iter()
                .map(|o| (o.tenant_id.clone(), o.name.clone(), o.is_home))
                .collect()
        }
    };
    orgs.into_iter()
        .map(|(tenant, name, home)| OrgRow {
            active: cfg.tenant == tenant
                || (home && cfg.tenant == teams_proto::client_info::DEFAULT_TENANT),
            tenant,
            name,
            home,
        })
        .collect()
}

/// One entry of "Accounts and orgs" (the profile menu and Settings > Accounts), as Teams lists
/// them: an account in one organization (its home or one it is a guest of), or a personal
/// account's own entry. Picking one switches to that account, that organization, or both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryRow {
    pub label: String,
    /// The tenant segment the switch takes (`label@tenant`): the organization's tenant id, or
    /// `consumers` for a personal account's own entry. `None` for a work account whose
    /// organizations were never read (the switch keeps its last one).
    pub tenant: Option<String>,
    /// The organization's name; "" for a personal account's own entry and for a work account
    /// whose organizations are not known yet (the account's name shows instead).
    pub org: String,
    /// The account's name ("" when not known yet) and sign-in email ("" likewise).
    pub name: String,
    pub email: String,
    /// The personal account's own entry (Teams free): the person's picture or initials.
    pub personal: bool,
    /// An organization the account is a guest of: "(Guest)" after its name.
    pub guest: bool,
    /// The account and organization this window runs.
    pub active: bool,
    /// Unread chats, where the other-accounts listeners (or the count saved at quit) know it.
    pub unread: u32,
}

/// The organizations to list for `a`: `live` (read from Teams in this run, for the active
/// account) wins over the list saved in the config. A personal account lists only those it is a
/// guest of, never its own tenant; a guest invitation not accepted yet is left out.
fn orgs_of(a: &session::Account, live: Option<&[Tenant]>) -> Vec<session::OrgRef> {
    let orgs: Vec<session::OrgRef> = match live {
        Some(t) => t
            .iter()
            .filter(|t| t.invitation_redeemed)
            .map(session::OrgRef::from)
            .collect(),
        None => a.orgs.clone(),
    };
    orgs.into_iter()
        .filter(|o| !teams_proto::personal::is_personal_tenant(&o.tenant_id))
        .map(|o| session::OrgRef {
            is_home: o.is_home && !a.is_personal(),
            ..o
        })
        .collect()
}

/// Whether an account that works in `tenant` is in the entry for `entry` (`None`: its home or
/// personal entry). The home entry also holds `organizations` and the home tenant id.
fn in_entry(tenant: &str, entry: Option<&session::OrgRef>, personal: bool) -> bool {
    match entry {
        None if personal => teams_proto::personal::is_personal_tenant(tenant),
        None => tenant == teams_proto::client_info::DEFAULT_TENANT,
        Some(o) if o.is_home => {
            tenant == o.tenant_id || tenant == teams_proto::client_info::DEFAULT_TENANT
        }
        Some(o) => tenant == o.tenant_id,
    }
}

/// The flat list of "Accounts and orgs": for each usable account in the config's order, its home
/// entry (a personal account's own entry, or a work account's home organization) and then the
/// organizations it is a guest of, by name. The active account's organizations come from `live`
/// when Teams was read in this run. Unread counts: none on the active entry; another
/// organization of the active account has its listener's; another account has its listener's (or
/// the count it saved at quit) on the entry it would open on.
pub fn entry_rows(
    cfg: &session::Config,
    live: Option<&[Tenant]>,
    badges: &[crate::backend::other_accounts::Badge],
) -> Vec<EntryRow> {
    use crate::backend::other_accounts as others;
    let mut cfg = cfg.clone();
    cfg.sync_active();
    let mut out = Vec::new();
    for a in cfg.usable_accounts() {
        let is_active = a.label == cfg.account;
        let mut orgs = orgs_of(a, live.filter(|_| is_active));
        orgs.sort_by(|x, y| {
            y.is_home
                .cmp(&x.is_home)
                .then_with(|| x.name.to_lowercase().cmp(&y.name.to_lowercase()))
        });
        // The home entry: the personal account's own one, or the work home organization (an
        // entry with no organization name until the list was read).
        let has_home = orgs.iter().any(|o| o.is_home);
        let mut entries: Vec<Option<session::OrgRef>> = Vec::new();
        if a.is_personal() || !has_home {
            entries.push(None);
        }
        entries.extend(orgs.into_iter().map(Some));
        // An organization it works in that is not in the list (not read yet) still shows.
        if !entries
            .iter()
            .any(|e| in_entry(&a.tenant, e.as_ref(), a.is_personal()))
        {
            entries.push(Some(session::OrgRef {
                tenant_id: a.tenant.clone(),
                name: String::new(),
                is_home: false,
            }));
        }
        for e in entries {
            let current = in_entry(&a.tenant, e.as_ref(), a.is_personal());
            let active = is_active && current;
            let unread = match (&e, is_active) {
                _ if active => 0,
                (Some(o), true) => others::org_unread(badges, &o.tenant_id),
                (_, true) => 0,
                (_, false) if current => {
                    others::account_unread(badges, &a.label, a.last_unread.unwrap_or(0))
                }
                (_, false) => 0,
            };
            let (tenant, org, guest) = match &e {
                None if a.is_personal() => (
                    Some(teams_proto::personal::TENANT.to_owned()),
                    String::new(),
                    false,
                ),
                None => (None, String::new(), false),
                Some(o) => (
                    Some(o.tenant_id.clone()),
                    o.name.clone(),
                    !o.is_home && !o.name.is_empty(),
                ),
            };
            out.push(EntryRow {
                label: a.label.clone(),
                tenant,
                org,
                name: a.display_name.clone().unwrap_or_default(),
                email: a.upn.clone().unwrap_or_default(),
                personal: a.is_personal() && e.is_none(),
                guest,
                active,
                unread,
            });
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// What the engine reads from Teams.

/// An app that asks for device permissions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppAsk {
    pub id: String,
    pub name: String,
    pub requested: Vec<DevicePermission>,
}

/// The Teams side of Settings, as read by [`SettingsCmd::Load`].
#[derive(Debug, Clone, Default)]
pub struct ServerData {
    pub offline: bool,
    pub chat_service: String,
    pub middle_tier: String,
    pub notifications: Option<NotificationSettings>,
    pub privacy: Option<PrivacySettings>,
    /// `(mri, name)`.
    pub blocked: Vec<(String, String)>,
    pub priority: Vec<(String, String)>,
    pub tenants: Option<Vec<Tenant>>,
    pub me_name: String,
    pub me_email: Option<String>,
    pub me_status: Option<String>,
    /// When my status message clears (ms), `None` for never.
    pub me_status_ends: Option<i64>,
    pub me_presence: Option<String>,
    /// What I am doing (`InACall`, `InAMeeting`, `OffWork`, …), for the words of my status.
    pub me_activity: Option<String>,
    /// My work location pin as the presence service reports it (`office`, `remote`, a code).
    pub me_work_location: Option<String>,
    pub apps: Vec<AppAsk>,
    /// My automatic replies (out of office), a mailbox setting read apart from the rest.
    pub oof: Oof,
    /// The translation settings and the languages the translator lists (`translation.rs`); `None`
    /// when they could not be read.
    pub translation: Option<Translation>,
    /// Settings › Calls from Teams (forwarding, call group, delegates, voicemail), read apart
    /// from the rest too.
    pub calls: CallRules,
    /// What could not be read, one line each.
    pub errors: Vec<String>,
}

/// Commands the engine runs for Settings and the profile menu. Reads, plus the user's own status
/// and work location (allowed on the work account since 2026-11-19).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsCmd {
    /// Forces my status (`Available`, `Busy`, `DoNotDisturb`, `BeRightBack`, `Away`, `Offline`);
    /// an empty value resets it to automatic. The second value is when the status ends
    /// (`desiredExpirationTime`, UTC text), `None` for never. Then reads the profile menu again.
    SetStatus(String, Option<String>),
    /// Pins my work location for today: `office`, `remote`, or `clear`.
    SetWorkLocation(String),
    /// Sets my status message; an empty text clears it. Then when it is cleared (UTC text, `None`
    /// for never) and whether it also shows when people message me.
    SetStatusNote(String, Option<String>, bool),
    /// Saves my automatic replies (out of office) to the mailbox (Graph `mailboxSettings`; the
    /// write is UNVERIFIED: the sign-in may lack the permission). Then reads the profile menu again.
    SetAutoReplies(::calendar::AutoReplies),
    /// One change in Settings › Calls (forwarding, also ring, unanswered, call group, delegates,
    /// voicemail; UNVERIFIED): looked up, sent, logged, then the settings are read back.
    CallRules(teams_proto::call_settings::Change),
    /// Opens a file picker and makes the picture my profile photo (Graph; UNVERIFIED).
    ChangePhoto,
    /// Removes my profile photo (Graph beta; UNVERIFIED).
    RemovePhoto,
    /// "When I open a chat take me to".
    SetOpenChatAt(session::OpenChatAt),
    /// Sends a Teams settings change (notifications, privacy, a contact list), then reads the
    /// settings again.
    Apply(teams_proto::user_settings::PlannedRequest),
    /// Read the Teams side of Settings and push it to the window.
    Load,
    /// "Refresh license and restart": redeem the refresh token again (new access tokens and a new
    /// skypetoken from the authz exchange, which is where Teams hands out the license-dependent
    /// service addresses), save the rotated token, then tell the window to restart.
    RefreshLicense,
    /// The date or time format changed: draw the rows that show times again.
    Redraw,
    /// The Storage page opened: read how much disk each kind of data takes and show it.
    LoadStorage,
    /// The media cache limit was written to the config: sweep to the new budget now, then show
    /// the sizes.
    ApplyMediaLimit,
    /// Storage "Delete old update backups": the updater's `backup-*` folders, not the live
    /// message cache.
    DeleteUpdateBackups,
    /// Settings › Chats › Ticket links "Remove" on a learned pair (prefix, workspace): the ids of
    /// the prefix stop linking to it, and the same Linear link never teaches it again.
    RemoveTicketLink(String, String),
}

/// A permission's label on the App permissions page.
pub fn permission_label(p: DevicePermission) -> &'static str {
    match p {
        DevicePermission::Media => "Camera and microphone",
        DevicePermission::Geolocation => "Location",
        DevicePermission::Notifications => "Notifications",
        DevicePermission::Midi => "MIDI devices",
        DevicePermission::OpenExternal => "Open external links",
    }
}

/// One app on the App permissions page: `(app id, name, [(permission, allowed)])`.
pub type PermissionRow = (String, String, Vec<(DevicePermission, bool)>);

/// App permission rows: every app that asks (from Teams) plus every app with a saved grant,
/// sorted by name.
pub fn permission_rows(
    asks: &[AppAsk],
    grants: &Grants,
    saved: &serde_json::Value,
) -> Vec<PermissionRow> {
    let mut rows: Vec<PermissionRow> = asks
        .iter()
        .map(|a| {
            (
                a.id.clone(),
                a.name.clone(),
                grants.for_app(&a.id, &a.requested),
            )
        })
        .collect();
    // Apps with a saved grant that Teams did not list (offline, or since uninstalled).
    for (app, perms) in saved.as_object().into_iter().flatten() {
        if rows.iter().any(|(id, _, _)| id == app) {
            continue;
        }
        let requested: Vec<DevicePermission> = perms
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(p, _)| DevicePermission::parse(p))
            .collect();
        rows.push((app.clone(), app.clone(), grants.for_app(app, &requested)));
    }
    rows.sort_by_key(|r| r.1.to_lowercase());
    rows
}
