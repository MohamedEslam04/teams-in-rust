//! Unread counts and notifications from the accounts and organizations that are not open, as
//! Teams shows them while you work in one (NOTIF-1).
//!
//! IronTeams runs one account in one organization at a time and switches by restarting
//! (`relaunch`). Every other signed-in account, and every other organization of the active
//! account, gets a light listener in this process: its own `teams_proto::Client` (its own token
//! refresh, its rotated refresh token saved like the engine saves the active one) that reads the
//! chat list every [`POLL_EVERY`]. No second engine, store, window or live (trouter) connection.
//!
//! Why polling and not a trouter connection per account: a trouter connection registers the
//! endpoint for calls and reports the user's activity to the presence service, which would change
//! how the other account rings and shows to others; it also holds a socket and pings every 30 s
//! for each account. The chat list answers both questions at once (what is unread, what is new
//! since the last look) in one request a minute, its counts follow reads made on other devices,
//! and a notification comes at most a minute late, which is fine for an account that is not open.
//!
//! Bounds (a laptop app): at most [`MAX_LISTENERS`] listeners, started [`START_DELAY`] after the
//! engine and [`STAGGER`] apart; one chat list request a minute each (a small incremental page,
//! the [`FULL_WINDOW`] list every [`FULL_EVERY`] polls), backing off to [`MAX_BACKOFF`] while it
//! fails and stopping for good when the account needs to sign in again or was signed out. The
//! mute list and the user's own status are read only when a message may notify, at most every
//! [`MUTE_FRESH`] and [`DND_FRESH`]. At most [`MAX_TOASTS_PER_POLL`] notifications per poll.
//!
//! What notifies: a new message from someone else in a chat (1:1, group, meeting) that is still
//! unread, and a channel message that @mentions the user; never in a muted chat, while the
//! account's own status is Do not disturb, or when the tray's Mute, quiet hours or Focus mode
//! (`support::quiet`) hold it back. A click switches to that account or organization (the account
//! menu's switch, with its confirmation when something would be cut short) and opens the message
//! there. The badges count chats with unread messages.
//!
//! An account open in an IronTeams window of its own (another process, "Open in new window") is
//! not polled while it is open: that window notifies for it, so one message never shows twice.
//!
//! Each listener logs its lifecycle at info with the last six characters of the account label
//! and the organization id only (`short`).
//!
//! The per-org listener follows rusty-teams' ADR 0017 ("every org that is not open keeps its own
//! realtime socket ... toasts that name the org ... clicking the toast restarts on that org"),
//! MIT, credited in the README; here it polls instead of holding a socket.

use crate::support::quiet::{self, Decision, Incoming};
use crate::ui_api::UiHandle;
use appearance::general::GeneralPrefs;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use teams_proto::mentions::MentionKind;
use teams_proto::model::{Conversation, ConversationKind};
use teams_proto::{Client, Error};
use tokio::sync::mpsc;

/// The most accounts and organizations listened to besides the open one.
pub const MAX_LISTENERS: usize = 4;
/// How long after the engine's start the listeners begin: the open account goes first.
pub const START_DELAY: Duration = Duration::from_secs(30);
/// The gap between two listeners' starts, so their sign-ins do not come at once.
pub const STAGGER: Duration = Duration::from_secs(10);
/// How often each listener reads the chat list while it works.
pub const POLL_EVERY: Duration = Duration::from_secs(60);
/// The longest wait between two tries while the reads fail.
pub const MAX_BACKOFF: Duration = Duration::from_secs(15 * 60);
/// Every this many polls the whole recent list is read again (and the first poll is one), so a
/// chat read on another device stops counting; the polls between read only what changed.
pub const FULL_EVERY: u64 = 15;
/// How far back the whole list goes.
pub const FULL_WINDOW: Duration = Duration::from_secs(14 * 24 * 3600);
/// The page sizes of the whole list and of the polls between.
pub const FULL_PAGE: u32 = 100;
pub const CHANGES_PAGE: u32 = 50;
/// A poll between reads what changed since the last one, and this much before it.
pub const OVERLAP: Duration = Duration::from_secs(120);
/// How long the mute list (and the chat titles that come with it) is trusted.
pub const MUTE_FRESH: Duration = Duration::from_secs(15 * 60);
/// How long the account's own status (Do not disturb) is trusted.
pub const DND_FRESH: Duration = Duration::from_secs(120);
/// The most notifications one poll raises (the newest), so a laptop waking up is not flooded.
pub const MAX_TOASTS_PER_POLL: usize = 3;

/// One account or organization to listen to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub label: String,
    /// The tenant segment its listener signs in to.
    pub tenant: String,
    /// The organization's tenant id when this is another organization of the open account;
    /// `None` for another account.
    pub org: Option<String>,
    /// What a notification names: the organization, or the account's name.
    pub name: String,
}

impl Target {
    /// What the account menu's switch takes: `(account label, organization)`. Another account
    /// opens on its own last organization; another organization stays in the open account.
    pub fn switch_args(&self) -> (Option<String>, Option<String>) {
        match &self.org {
            Some(tenant) => (None, Some(tenant.clone())),
            None => (Some(self.label.clone()), None),
        }
    }
}

/// The accounts and organizations to listen to: the other usable accounts (most recently used
/// first, each in the organization it last worked in), then the other organizations of the
/// active account, at most [`MAX_LISTENERS`].
pub fn targets(cfg: &session::Config) -> Vec<Target> {
    let mut cfg = cfg.clone();
    cfg.sync_active();
    let mut others: Vec<&session::Account> = cfg
        .usable_accounts()
        // A personal (Teams free) account has no work services to poll: its listener would only
        // run into `Error::NotForPersonal`.
        .filter(|a| a.label != cfg.account && !a.is_personal())
        .collect();
    others.sort_by_key(|a| std::cmp::Reverse(a.last_used_ms.unwrap_or(0)));
    let mut out: Vec<Target> = others
        .into_iter()
        .map(|a| Target {
            label: a.label.clone(),
            tenant: a.tenant.clone(),
            org: None,
            name: [&a.display_name, &a.upn]
                .into_iter()
                .flatten()
                .find(|n| !n.is_empty())
                .cloned()
                .unwrap_or_else(|| a.label.clone()),
        })
        .collect();
    if let Some(active) = cfg.active_account() {
        for o in &active.orgs {
            let open = cfg.tenant == o.tenant_id
                || (o.is_home && cfg.tenant == teams_proto::client_info::DEFAULT_TENANT);
            if !open {
                out.push(Target {
                    label: active.label.clone(),
                    tenant: o.tenant_id.clone(),
                    org: Some(o.tenant_id.clone()),
                    name: o.name.clone(),
                });
            }
        }
    }
    out.truncate(MAX_LISTENERS);
    out
}

/// Whether `t` waits while its account is open in a window of its own (`open` says which window
/// keys are, see `relaunch::window_key`; `cfg` has the account): only another account can be;
/// another organization of this window's account cannot. The window of the account's own tenant
/// is not the window of an organization it is a guest of.
pub fn open_elsewhere(t: &Target, cfg: &session::Config, open: impl Fn(&str) -> bool) -> bool {
    t.org.is_none() && open(&crate::relaunch::window_key(cfg, &t.label, Some(&t.tenant)))
}

/// A config whose active account is `t`'s, in `t`'s tenant: what `session::stored_session` and
/// `session::persist` read the keyring entry of (`label`, or `label@tenant` for a guest
/// organization) and the endpoint id from. Built in memory; nothing is written.
pub fn config_for(cfg: &session::Config, t: &Target) -> Option<session::Config> {
    let a = cfg.account_by_label(&t.label)?.clone();
    Some(session::Config {
        account: a.label.clone(),
        tenant: t.tenant.clone(),
        epid: a.epid.clone(),
        display_name: a.display_name.clone(),
        accounts: vec![a],
        ..session::Config::default()
    })
}

/// How long a listener waits before its next read: [`POLL_EVERY`], doubled for each failure in
/// a row up to [`MAX_BACKOFF`].
pub fn delay_after(failures: u32) -> Duration {
    POLL_EVERY
        .saturating_mul(1u32 << failures.min(8))
        .min(MAX_BACKOFF)
}

/// Whether poll number `n` (from 0) reads the whole recent list.
pub fn is_full(n: u64) -> bool {
    n.is_multiple_of(FULL_EVERY)
}

/// A new message that may raise a notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub conversation: String,
    pub message: String,
    /// The thread root of a channel reply.
    pub parent: Option<String>,
    pub sender: String,
    /// The chat's topic, when it has one.
    pub topic: Option<String>,
    /// The message as plain text.
    pub text: String,
    pub channel: bool,
    pub mentions_me: bool,
    pub urgent: bool,
    pub compose_ms: i64,
}

/// What one listener knows of its account's chat list.
#[derive(Debug, Default)]
pub struct Watch {
    /// The newest message time seen in each conversation.
    seen: HashMap<String, i64>,
    /// The chats with unread messages.
    unread: HashSet<String>,
    /// When the first poll ran; `None` before it. Nothing older notifies.
    baseline_ms: Option<i64>,
}

impl Watch {
    /// Takes in one poll's conversations: the unread chats, and the new messages to notify
    /// (none on the first poll, which only learns what is there). A `full` poll read the whole
    /// recent list: what it did not return is no longer unread, and is forgotten.
    pub fn apply(
        &mut self,
        convs: &[Conversation],
        me: &str,
        full: bool,
        now_ms: i64,
    ) -> Vec<Candidate> {
        let first = self.baseline_ms.is_none();
        let since = *self.baseline_ms.get_or_insert(now_ms);
        if full {
            self.unread.clear();
            let returned: HashSet<&str> = convs.iter().map(|c| c.id.as_str()).collect();
            self.seen.retain(|id, _| returned.contains(id.as_str()));
        }
        let mut out = Vec::new();
        for c in convs {
            let chat = matches!(
                c.kind,
                ConversationKind::OneOnOne | ConversationKind::Group | ConversationKind::Meeting
            );
            let channel = c.kind == ConversationKind::Channel;
            if !(chat || channel) {
                continue;
            }
            let last = c.last_message.as_ref().filter(|m| m.is_chat_content());
            let unread = c.unread_bookmark.is_some()
                || last.is_some_and(|m| m.sender_mri != me && m.compose_ms > c.read_horizon_ms);
            if chat && unread {
                self.unread.insert(c.id.clone());
            } else {
                self.unread.remove(&c.id);
            }
            let Some(m) = last else { continue };
            let prev = self.seen.get(&c.id).copied();
            self.seen
                .insert(c.id.clone(), prev.unwrap_or(0).max(m.compose_ms));
            let mentions_me = m
                .mentions
                .iter()
                .any(|x| x.kind == MentionKind::Person && x.mri == me);
            let new = m.compose_ms > prev.unwrap_or(since);
            if first || !new || m.sender_mri == me || !unread || (channel && !mentions_me) {
                continue;
            }
            out.push(Candidate {
                conversation: c.id.clone(),
                message: m.id.clone(),
                parent: m.parent_id.clone(),
                sender: m.sender_name.clone(),
                topic: c.topic.clone(),
                text: render::plain_text(&render::parse_teams_html(&m.content)),
                channel,
                mentions_me,
                urgent: m.importance != teams_proto::delivery::Importance::Standard,
                compose_ms: m.compose_ms,
            });
        }
        out.sort_by_key(|c| std::cmp::Reverse(c.compose_ms));
        out.truncate(MAX_TOASTS_PER_POLL);
        out
    }

    /// How many chats have unread messages.
    pub fn unread(&self) -> u32 {
        u32::try_from(self.unread.len()).unwrap_or(u32::MAX)
    }
}

/// Whether a new message of another account raises a notification. The account's own Do not
/// disturb holds everything; then the device's rules decide as for the open account
/// (`quiet::should_banner`): the tray's Mute (`paused`), quiet hours, Focus mode, and the chat's
/// mute, which a keyword alert still gets through.
pub fn should_toast(
    c: &Candidate,
    muted: bool,
    dnd: bool,
    paused: bool,
    now_local: chrono::NaiveDateTime,
    prefs: &GeneralPrefs,
    focus: bool,
) -> bool {
    if dnd {
        return false;
    }
    let inc = Incoming {
        paused,
        routed: !muted,
        mentions_me: c.mentions_me,
        urgent: c.urgent,
        priority_sender: false,
        call: false,
        keyword: quiet::keyword_hit(&c.text, &prefs.keyword_alerts),
    };
    matches!(
        quiet::should_banner(&inc, now_local, prefs, focus),
        Decision::Show { .. }
    )
}

/// The Teams link that opens the message once IronTeams runs on its account: the relaunch hands
/// it to the new process (`teams_link`, `/l/message/<conversation>/<message>`).
pub fn open_link(c: &Candidate) -> String {
    let base = format!("msteams:/l/message/{}/{}", c.conversation, c.message);
    match &c.parent {
        Some(root) => format!("{base}?parentMessageId={root}"),
        None => base,
    }
}

/// A live unread count for the account menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Badge {
    pub label: String,
    /// The organization's tenant id for another organization of the open account.
    pub org: Option<String>,
    pub unread: u32,
}

/// A listener's news: its unread count, or `None` when it stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub label: String,
    pub org: Option<String>,
    pub unread: Option<u32>,
}

/// Applies an update to the badges. True when they changed.
pub fn set_badge(badges: &mut Vec<Badge>, u: Update) -> bool {
    let at = badges
        .iter()
        .position(|b| b.label == u.label && b.org == u.org);
    match (at, u.unread) {
        (Some(i), Some(n)) if badges[i].unread == n => false,
        (Some(i), Some(n)) => {
            badges[i].unread = n;
            true
        }
        (Some(i), None) => {
            badges.remove(i);
            true
        }
        (None, Some(n)) => {
            badges.push(Badge {
                label: u.label,
                org: u.org,
                unread: n,
            });
            true
        }
        (None, None) => false,
    }
}

/// The count the account menu shows for another account: its listener's, else the one it had
/// when it last quit (`saved`).
pub fn account_unread(badges: &[Badge], label: &str, saved: u32) -> u32 {
    badges
        .iter()
        .find(|b| b.org.is_none() && b.label == label)
        .map_or(saved, |b| b.unread)
}

/// The count the account menu shows for an organization of the open account (0 without a
/// listener).
pub fn org_unread(badges: &[Badge], tenant: &str) -> u32 {
    badges
        .iter()
        .find(|b| b.org.as_deref() == Some(tenant))
        .map_or(0, |b| b.unread)
}

/// Every listener's count together: the dot on my photo shows while it is above 0.
pub fn total(badges: &[Badge]) -> u32 {
    badges.iter().fold(0u32, |n, b| n.saturating_add(b.unread))
}

/// The last six characters of a label or id, for the log (as `session` logs accounts).
fn short(id: &str) -> String {
    let tail: Vec<char> = id.chars().rev().take(6).collect();
    tail.into_iter().rev().collect()
}

/// Sign-in errors that polling again will not cure: the listener stops. The token service's own
/// "try again later" answers are `Auth` errors too, and pass like any other failed poll.
fn needs_sign_in(e: &Error) -> bool {
    matches!(e, Error::NotSignedIn)
        || crate::offline_start::on_refresh_error(e, true)
            == crate::offline_start::OnRefreshError::SignIn
}

/// Reads the account's stored session with `read`, trying again after `backoff(failures)` (the
/// poll back-off, [`delay_after`]) while the keyring cannot be read (locked, or its service not
/// up yet after login). `stop` gives a reason to stop waiting (signed out, quitting). The error is
/// why the listener stops.
async fn read_session<R, RF, S>(
    read: R,
    stop: S,
    backoff: fn(u32) -> Duration,
) -> Result<teams_proto::Session, String>
where
    R: Fn() -> RF,
    RF: std::future::Future<Output = session::Result<Option<teams_proto::Session>>>,
    S: Fn() -> Option<String>,
{
    let mut failures = 0u32;
    loop {
        if let Some(why) = stop() {
            return Err(why);
        }
        match read().await {
            Ok(Some(s)) => return Ok(s),
            Ok(None) => return Err("not signed in".into()),
            Err(e) => {
                failures = failures.saturating_add(1);
                if failures == 1 {
                    tracing::info!(error = %e, "other accounts: keyring not readable, trying again");
                }
                tokio::time::sleep(backoff(failures)).await;
            }
        }
    }
}

impl super::Engine {
    /// Starts the listeners of the other accounts and organizations, once per run. Not in demo
    /// mode, and not in tests (they must not read the keyring).
    pub(super) fn start_other_accounts(self: &Arc<Self>) {
        if cfg!(test) || self.offline.load(Ordering::Relaxed) {
            return;
        }
        let Some(paths) = self.cache_paths() else {
            return;
        };
        tokio::spawn(supervise(paths, self.ui.clone()));
    }
}

/// Starts one listener per target and hands their counts to the account menu.
async fn supervise(paths: session::Paths, ui: UiHandle) {
    tokio::time::sleep(START_DELAY).await;
    let cfg = match paths.load_config() {
        Ok(mut c) => {
            c.sync_active();
            c
        }
        Err(e) => {
            tracing::warn!(error = %e, "other accounts: the config could not be read");
            return;
        }
    };
    let all = targets(&cfg);
    if all.is_empty() {
        tracing::info!("other accounts: none to listen to");
        return;
    }
    tracing::info!(
        listeners = all.len(),
        max = MAX_LISTENERS,
        "other accounts: starting"
    );
    let (tx, mut rx) = mpsc::unbounded_channel::<Update>();
    for (i, t) in all.into_iter().enumerate() {
        let Some(c) = config_for(&cfg, &t) else {
            continue;
        };
        let delay = STAGGER.saturating_mul(u32::try_from(i).unwrap_or(u32::MAX));
        tokio::spawn(listen(
            t,
            c,
            delay,
            paths.data_dir.clone(),
            ui.clone(),
            tx.clone(),
        ));
    }
    drop(tx);
    let mut badges = Vec::new();
    while let Some(u) = rx.recv().await {
        if set_badge(&mut badges, u) {
            ui.other_unread(badges.clone());
        }
    }
}

/// One listener, from its start to its end.
async fn listen(
    t: Target,
    cfg: session::Config,
    delay: Duration,
    data_dir: std::path::PathBuf,
    ui: UiHandle,
    tx: mpsc::UnboundedSender<Update>,
) {
    tokio::time::sleep(delay).await;
    let (acct, org) = (short(&t.label), t.org.as_deref().map(short));
    tracing::info!(%acct, ?org, "other accounts: listener starting");
    let open =
        move |key: &str| crate::instance::is_held(&crate::instance::account_dir(&data_dir, key));
    let reason = run(&t, &cfg, &open, &ui, &tx).await;
    tracing::info!(%acct, ?org, %reason, "other accounts: listener stopped");
    let _ = tx.send(Update {
        label: t.label.clone(),
        org: t.org.clone(),
        unread: None,
    });
}

/// What a listener keeps besides its [`Watch`]: the mute list, chat titles and Do not disturb,
/// each read only when a message may notify.
#[derive(Default)]
struct Extras {
    muted: HashSet<String>,
    titles: HashMap<String, String>,
    chats_read: Option<Instant>,
    dnd: bool,
    dnd_read: Option<Instant>,
}

/// Polls until the listener has to stop; returns why.
async fn run(
    t: &Target,
    cfg: &session::Config,
    open: &(dyn Fn(&str) -> bool + Sync),
    ui: &UiHandle,
    tx: &mpsc::UnboundedSender<Update>,
) -> String {
    let (acct, org) = (short(&t.label), t.org.as_deref().map(short));
    let stop = || {
        if session::tokens_revoked(&t.label) {
            Some("signed out".to_string())
        } else if tx.is_closed() {
            Some("quitting".to_string())
        } else {
            None
        }
    };
    let session = match read_session(
        || {
            let cfg = cfg.clone();
            super::token_save::read_keyring(super::token_save::KEYRING_WAIT, move || {
                session::stored_session(&cfg)
            })
        },
        stop,
        delay_after,
    )
    .await
    {
        Ok(s) => s,
        Err(why) => return why,
    };
    let client = match Client::restore(session) {
        Ok(c) => c,
        Err(e) => return teams_proto::logsafe::text(&e.to_string()),
    };
    let mut me: Option<String> = None;
    let mut watch = Watch::default();
    let mut extras = Extras::default();
    let mut failures = 0u32;
    let mut polls = 0u64;
    let mut last_poll_ms = 0i64;
    let mut last_unread: Option<u32> = None;
    // The rotated token, written on full polls when it changed.
    let saver = super::token_save::TokenSaver::default();
    loop {
        if session::tokens_revoked(&t.label) {
            return "signed out".into();
        }
        if tx.is_closed() {
            return "quitting".into();
        }
        // Its own window notifies for it: no poll, no badge here, until it closes.
        if open_elsewhere(t, cfg, open) {
            if last_unread.take().is_some() {
                tracing::info!(%acct, "other accounts: open in its own window, waiting");
                let _ = tx.send(Update {
                    label: t.label.clone(),
                    org: None,
                    unread: None,
                });
            }
            tokio::time::sleep(POLL_EVERY).await;
            continue;
        }
        let full = is_full(polls);
        let started = teams_proto::time::now_ms();
        let window = if full { FULL_WINDOW } else { OVERLAP };
        let base = if full { started } else { last_poll_ms };
        let since = base - i64::try_from(window.as_millis()).unwrap_or(i64::MAX);
        let page = if full { FULL_PAGE } else { CHANGES_PAGE };
        match poll_once(&client, &mut me, since, page).await {
            Ok(convs) => {
                let me = me.clone().unwrap_or_default();
                let found = watch.apply(&convs, &me, full, started);
                let unread = watch.unread();
                if polls == 0 || failures > 0 {
                    tracing::info!(%acct, ?org, unread, "other accounts: listening");
                }
                failures = 0;
                last_poll_ms = started;
                polls += 1;
                if full {
                    saver.save(cfg, &client).await;
                }
                if last_unread != Some(unread) {
                    last_unread = Some(unread);
                    let _ = tx.send(Update {
                        label: t.label.clone(),
                        org: t.org.clone(),
                        unread: Some(unread),
                    });
                }
                for c in found {
                    notify(t, &client, &mut extras, &me, c, ui).await;
                }
            }
            Err(e) if needs_sign_in(&e) => {
                return format!(
                    "needs sign-in: {}",
                    teams_proto::logsafe::text(&e.to_string())
                );
            }
            Err(e) => {
                failures = failures.saturating_add(1);
                if failures == 1 {
                    tracing::info!(
                        %acct,
                        ?org,
                        reason = %teams_proto::logsafe::text(&e.to_string()),
                        "other accounts: read failed, backing off"
                    );
                }
            }
        }
        tokio::time::sleep(delay_after(failures)).await;
    }
}

/// Signs in when due, learns who the account is once, and reads the chat list.
async fn poll_once(
    client: &Client,
    me: &mut Option<String>,
    since: i64,
    page: u32,
) -> teams_proto::Result<Vec<Conversation>> {
    client.ensure_fresh().await?;
    if me.is_none() {
        *me = Some(client.self_mri().await?);
    }
    client.conversations(since.max(1), page).await
}

/// Decides and shows the notification of one new message.
async fn notify(
    t: &Target,
    client: &Client,
    x: &mut Extras,
    me: &str,
    c: Candidate,
    ui: &UiHandle,
) {
    let now = Instant::now();
    if x.chats_read
        .is_none_or(|at| now.duration_since(at) > MUTE_FRESH)
    {
        match client.snapshot().await {
            Ok(snap) => {
                x.muted = snap
                    .chats
                    .iter()
                    .filter(|chat| chat.muted_by.iter().any(|m| m == me))
                    .map(|chat| chat.id.clone())
                    .collect();
                x.titles = snap
                    .chats
                    .into_iter()
                    .filter_map(|chat| Some((chat.id, chat.title?)))
                    .collect();
            }
            Err(e) => tracing::debug!(error = %e, "other accounts: mute list not read"),
        }
        x.chats_read = Some(now);
    }
    if x.dnd_read
        .is_none_or(|at| now.duration_since(at) > DND_FRESH)
    {
        x.dnd = match client.get_presence(&[me.to_owned()]).await {
            Ok(p) => p.first().is_some_and(|p| {
                teams_proto::presence::Availability::from_wire(&p.availability)
                    == Some(teams_proto::presence::Availability::DoNotDisturb)
            }),
            Err(e) => {
                tracing::debug!(error = %e, "other accounts: own status not read");
                false
            }
        };
        x.dnd_read = Some(now);
    }
    let prefs = quiet::load_prefs();
    let focus = quiet::focus_active(
        quiet::focus_until(&prefs),
        chrono::Utc::now().timestamp_millis(),
    );
    let show = should_toast(
        &c,
        x.muted.contains(&c.conversation),
        x.dnd,
        crate::tray_wiring::notifications_muted(),
        chrono::Local::now().naive_local(),
        &prefs,
        focus,
    );
    let (acct, org) = (short(&t.label), t.org.as_deref().map(short));
    if !show {
        tracing::debug!(%acct, ?org, "other accounts: notification held back");
        return;
    }
    let title = c
        .topic
        .clone()
        .or_else(|| x.titles.get(&c.conversation).cloned())
        .unwrap_or_else(|| c.sender.clone());
    tracing::info!(%acct, ?org, channel = c.channel, "other accounts: message notification");
    show_notification(t, &c, &title, ui.clone());
}

/// The desktop notification, named after the account or organization; a click switches to it
/// and opens the message.
fn show_notification(t: &Target, c: &Candidate, title: &str, ui: UiHandle) {
    let line = super::banner::message_line(&c.text, super::settings::previews_enabled());
    let b = super::banner::compose(&c.sender, title, &line, false);
    let name = render::strip_bidi_controls(&t.name);
    let summary = format!("{} \u{b7} {name}", b.summary);
    let body = b.body;
    let (label, tenant) = t.switch_args();
    let link = open_link(c);
    tokio::task::spawn_blocking(move || {
        let mut n = notify_rust::Notification::new();
        n.appname("IronTeams")
            .summary(&summary)
            .body(&body)
            .icon(tray::APP_ID);
        #[cfg(target_os = "linux")]
        n.hint(notify_rust::Hint::DesktopEntry(tray::APP_ID.into()))
            .hint(notify_rust::Hint::Category("im.received".into()));
        n.action("default", "Open");
        let Ok(handle) = n.show() else { return };
        handle.wait_for_action(|action| {
            if action == "default" {
                ui.switch_and_open(label.clone(), tenant.clone(), link.clone());
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use teams_proto::model::conversation_from_json;

    const ME: &str = "8:orgid:me";
    const BOB: &str = "8:orgid:bob";

    fn conv(id: &str, from: &str, at: i64, horizon: i64) -> Conversation {
        conv_with(id, from, at, horizon, json!({}))
    }

    fn conv_with(
        id: &str,
        from: &str,
        at: i64,
        horizon: i64,
        props: serde_json::Value,
    ) -> Conversation {
        conversation_from_json(&json!({
            "id": id,
            "lastMessage": {
                "id": at.to_string(),
                "from": format!("https://x/v1/users/ME/contacts/{from}"),
                "imdisplayname": "Bob",
                "composetime": at,
                "messagetype": "RichText/Html",
                "content": "<p>Hello <b>there</b></p>",
                "properties": props,
            },
            "properties": {"consumptionhorizon": format!("1;{horizon};1")},
        }))
        .unwrap()
    }

    fn cfg_with(labels: &[(&str, i64)]) -> session::Config {
        let mut c = session::Config::default();
        c.normalize();
        for (label, used) in labels {
            c.add_account(label).unwrap();
            c.accounts
                .iter_mut()
                .find(|a| a.label == *label)
                .unwrap()
                .last_used_ms = Some(*used);
        }
        c
    }

    fn org(id: &str, name: &str, home: bool) -> session::OrgRef {
        session::OrgRef {
            tenant_id: id.into(),
            name: name.into(),
            is_home: home,
        }
    }

    #[test]
    fn the_other_accounts_come_first_newest_first_then_the_other_orgs() {
        let mut c = cfg_with(&[("old", 1), ("new", 9)]);
        let active = c.account.clone();
        c.accounts
            .iter_mut()
            .find(|a| a.label == active)
            .unwrap()
            .orgs = vec![
            org("home-t", "Home", true),
            org("guest-t", "Guest Org", false),
        ];
        let t = targets(&c);
        let seen: Vec<(&str, Option<&str>)> = t
            .iter()
            .map(|t| (t.label.as_str(), t.org.as_deref()))
            .collect();
        // The home org is the open one (the account signs in to `organizations`).
        assert_eq!(
            seen,
            [
                ("new", None),
                ("old", None),
                (active.as_str(), Some("guest-t"))
            ]
        );
        assert_eq!(t[2].name, "Guest Org");
        assert_eq!(t[2].tenant, "guest-t");
        assert_eq!(t[0].name, "new", "no name yet: the label");
    }

    #[test]
    fn an_account_open_in_its_own_window_waits_and_an_org_of_this_one_does_not() {
        let mut c = cfg_with(&[("other", 1)]);
        let active = c.account.clone();
        c.accounts
            .iter_mut()
            .find(|a| a.label == active)
            .unwrap()
            .orgs = vec![org("home-t", "Home", true), org("guest-t", "Guest", false)];
        let t = targets(&c);
        let open = |key: &str| key == "other" || key == active;
        assert!(
            open_elsewhere(&t[0], &c, open),
            "another account in its own window"
        );
        assert!(
            !open_elsewhere(&t[1], &c, open),
            "an org of this window's account"
        );
        assert!(
            !open_elsewhere(&t[0], &c, |_| false),
            "closed again: polled"
        );
        // An account that works in a guest organization is the window of that organization, not
        // of the account's own tenant.
        let guest = Target {
            tenant: "guest-t".into(),
            ..t[0].clone()
        };
        assert!(open_elsewhere(&guest, &c, |key| key == "other@guest-t"));
        assert!(!open_elsewhere(&guest, &c, |key| key == "other"));
    }

    #[test]
    fn in_a_guest_org_the_home_org_is_listened_to() {
        let mut c = cfg_with(&[]);
        let active = c.account.clone();
        c.accounts
            .iter_mut()
            .find(|a| a.label == active)
            .unwrap()
            .orgs = vec![org("home-t", "Home", true), org("guest-t", "Guest", false)];
        c.switch_tenant("guest-t").unwrap();
        let t = targets(&c);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].org.as_deref(), Some("home-t"));
        assert_eq!(t[0].switch_args(), (None, Some("home-t".into())));
    }

    #[test]
    fn listeners_are_capped_and_unknown_kinds_are_left_out() {
        let mut c = cfg_with(&[("a", 1), ("b", 2), ("c", 3), ("d", 4), ("e", 5)]);
        c.accounts.iter_mut().find(|a| a.label == "e").unwrap().kind =
            session::AccountKind::Unknown("personal".into());
        let t = targets(&c);
        assert_eq!(t.len(), MAX_LISTENERS);
        assert!(t.iter().all(|t| t.label != "e" && t.label != c.account));
        assert_eq!(t[0].switch_args(), (Some("d".into()), None));
    }

    #[test]
    fn a_personal_account_is_not_listened_to() {
        let mut c = cfg_with(&[("a", 1), ("b", 2)]);
        c.accounts.iter_mut().find(|a| a.label == "b").unwrap().kind =
            session::AccountKind::Personal;
        let t = targets(&c);
        assert!(t.iter().all(|t| t.label != "b"));
    }

    #[test]
    fn one_account_alone_has_nothing_to_listen_to() {
        assert!(targets(&cfg_with(&[])).is_empty());
    }

    #[test]
    fn the_listener_config_names_the_keyring_entry_of_its_target() {
        let mut c = cfg_with(&[("work", 1)]);
        let active = c.account.clone();
        c.accounts
            .iter_mut()
            .find(|a| a.label == active)
            .unwrap()
            .home_tenant = Some("home-t".into());
        let other = Target {
            label: "work".into(),
            tenant: teams_proto::client_info::DEFAULT_TENANT.into(),
            org: None,
            name: "w".into(),
        };
        let w = config_for(&c, &other).unwrap();
        assert_eq!(w.active_token_key(), "work");
        assert_eq!(w.epid, c.account_by_label("work").unwrap().epid);
        let guest = Target {
            label: active.clone(),
            tenant: "guest-t".into(),
            org: Some("guest-t".into()),
            name: "g".into(),
        };
        assert_eq!(
            config_for(&c, &guest).unwrap().active_token_key(),
            format!("{active}@guest-t")
        );
        let home = Target {
            tenant: "home-t".into(),
            org: Some("home-t".into()),
            ..guest
        };
        assert_eq!(config_for(&c, &home).unwrap().active_token_key(), active);
        let gone = Target {
            label: "nobody".into(),
            ..other
        };
        assert!(config_for(&c, &gone).is_none());
    }

    #[test]
    fn polls_back_off_while_they_fail_and_read_everything_now_and_then() {
        assert_eq!(delay_after(0), POLL_EVERY);
        assert_eq!(delay_after(1), POLL_EVERY * 2);
        assert_eq!(delay_after(3), POLL_EVERY * 8);
        assert_eq!(delay_after(4), MAX_BACKOFF);
        assert_eq!(delay_after(u32::MAX), MAX_BACKOFF);
        assert!(is_full(0), "the first poll learns the whole list");
        assert!(!is_full(1));
        assert!(is_full(FULL_EVERY));
    }

    #[test]
    fn the_first_poll_counts_unread_chats_and_notifies_nothing() {
        let mut w = Watch::default();
        let found = w.apply(
            &[
                conv("19:a@thread.v2", BOB, 100, 50),
                conv("19:b@thread.v2", BOB, 100, 100),
                conv("19:c@thread.v2", ME, 100, 50),
                conv("19:ch@thread.tacv2", BOB, 100, 50),
            ],
            ME,
            true,
            1000,
        );
        assert!(found.is_empty());
        // Read, mine and a channel do not count.
        assert_eq!(w.unread(), 1);
    }

    #[test]
    fn a_new_unread_message_from_someone_else_notifies_once() {
        let mut w = Watch::default();
        w.apply(&[conv("19:a@thread.v2", BOB, 100, 100)], ME, true, 1000);
        let found = w.apply(&[conv("19:a@thread.v2", BOB, 2000, 100)], ME, false, 3000);
        assert_eq!(found.len(), 1);
        let c = &found[0];
        assert_eq!(c.conversation, "19:a@thread.v2");
        assert_eq!(c.message, "2000");
        assert_eq!(c.sender, "Bob");
        assert!(c.text.starts_with("Hello"));
        assert!(!c.channel && !c.mentions_me && !c.urgent);
        assert_eq!(w.unread(), 1);
        // The next poll sees the same message: nothing new.
        assert!(
            w.apply(&[conv("19:a@thread.v2", BOB, 2000, 100)], ME, false, 4000)
                .is_empty()
        );
    }

    #[test]
    fn own_messages_and_ones_read_elsewhere_do_not_notify() {
        let mut w = Watch::default();
        w.apply(&[], ME, true, 1000);
        assert!(
            w.apply(&[conv("19:a@thread.v2", ME, 2000, 0)], ME, false, 3000)
                .is_empty()
        );
        assert!(
            w.apply(&[conv("19:b@thread.v2", BOB, 2000, 2000)], ME, false, 3000)
                .is_empty()
        );
        assert_eq!(w.unread(), 0);
    }

    #[test]
    fn a_chat_first_seen_after_the_start_notifies_only_for_newer_messages() {
        let mut w = Watch::default();
        w.apply(&[], ME, true, 1000);
        assert!(
            w.apply(&[conv("19:old@thread.v2", BOB, 500, 0)], ME, false, 3000)
                .is_empty(),
            "older than the first poll"
        );
        assert_eq!(
            w.apply(&[conv("19:new@thread.v2", BOB, 2000, 0)], ME, false, 3000)
                .len(),
            1
        );
    }

    #[test]
    fn channels_notify_only_when_they_mention_me() {
        let mention = json!({"mentions": [{"mri": ME, "itemid": 0, "mentionType": "person", "displayName": "Me"}]});
        let mut w = Watch::default();
        w.apply(&[], ME, true, 1000);
        assert!(
            w.apply(&[conv("19:ch@thread.tacv2", BOB, 2000, 0)], ME, false, 3000)
                .is_empty()
        );
        let found = w.apply(
            &[conv_with("19:ch@thread.tacv2", BOB, 2500, 0, mention)],
            ME,
            false,
            3000,
        );
        assert_eq!(found.len(), 1);
        assert!(found[0].channel && found[0].mentions_me);
        assert_eq!(w.unread(), 0, "channels are not in the count");
    }

    #[test]
    fn a_full_poll_forgets_chats_read_elsewhere_and_one_poll_raises_at_most_three() {
        let mut w = Watch::default();
        w.apply(&[], ME, true, 1000);
        let burst: Vec<Conversation> = (0..5)
            .map(|i| conv(&format!("19:{i}@thread.v2"), BOB, 2000 + i, 0))
            .collect();
        let found = w.apply(&burst, ME, false, 3000);
        assert_eq!(found.len(), MAX_TOASTS_PER_POLL);
        assert_eq!(found[0].compose_ms, 2004, "the newest first");
        assert_eq!(w.unread(), 5);
        // The whole list again: only one chat is still returned unread.
        w.apply(&[conv("19:0@thread.v2", BOB, 2000, 0)], ME, true, 4000);
        assert_eq!(w.unread(), 1);
    }

    fn candidate() -> Candidate {
        Candidate {
            conversation: "19:a@thread.v2".into(),
            message: "123".into(),
            parent: None,
            sender: "Bob".into(),
            topic: None,
            text: "the release is out".into(),
            channel: false,
            mentions_me: false,
            urgent: false,
            compose_ms: 1,
        }
    }

    fn noon() -> chrono::NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 2)
            .unwrap()
            .and_hms_opt(12, 0, 0)
            .unwrap()
    }

    #[test]
    fn mute_dnd_and_the_tray_mute_hold_a_notification_back() {
        let prefs = GeneralPrefs::default();
        let c = candidate();
        assert!(should_toast(&c, false, false, false, noon(), &prefs, false));
        assert!(!should_toast(&c, true, false, false, noon(), &prefs, false));
        assert!(!should_toast(&c, false, true, false, noon(), &prefs, false));
        assert!(!should_toast(&c, false, false, true, noon(), &prefs, false));
        // Focus mode lets a mention through, not a plain message.
        assert!(!should_toast(&c, false, false, false, noon(), &prefs, true));
        let m = Candidate {
            mentions_me: true,
            ..candidate()
        };
        assert!(should_toast(&m, false, false, false, noon(), &prefs, true));
        // A keyword alert gets through a muted chat, never through Do not disturb.
        let keyed = GeneralPrefs {
            keyword_alerts: vec!["release".into()],
            ..GeneralPrefs::default()
        };
        assert!(should_toast(&c, true, false, false, noon(), &keyed, false));
        assert!(!should_toast(&c, true, true, false, noon(), &keyed, false));
    }

    #[test]
    fn the_link_opens_the_message_in_the_new_process() {
        use crate::teams_link::{TeamsLink, parse};
        let c = candidate();
        assert_eq!(
            parse(&open_link(&c)),
            Some(TeamsLink::Message {
                conv: "19:a@thread.v2".into(),
                id: "123".into(),
                parent: None,
                time_ms: Some(123),
            })
        );
        let reply = Candidate {
            conversation: "19:ch@thread.tacv2".into(),
            parent: Some("100".into()),
            ..candidate()
        };
        match parse(&open_link(&reply)) {
            Some(TeamsLink::Message { conv, parent, .. }) => {
                assert_eq!(conv, "19:ch@thread.tacv2");
                assert_eq!(parent.as_deref(), Some("100"));
            }
            other => panic!("not a message link: {other:?}"),
        }
    }

    #[test]
    fn badges_follow_the_listeners_and_fall_back_to_the_saved_count() {
        let up = |label: &str, org: Option<&str>, unread: Option<u32>| Update {
            label: label.into(),
            org: org.map(str::to_owned),
            unread,
        };
        let mut b = Vec::new();
        assert!(set_badge(&mut b, up("work", None, Some(3))));
        assert!(!set_badge(&mut b, up("work", None, Some(3))), "no change");
        assert!(set_badge(&mut b, up("me", Some("guest-t"), Some(2))));
        assert_eq!(account_unread(&b, "work", 9), 3);
        assert_eq!(account_unread(&b, "other", 9), 9, "no listener: saved");
        assert_eq!(account_unread(&b, "me", 7), 7, "an org is not the account");
        assert_eq!(org_unread(&b, "guest-t"), 2);
        assert_eq!(org_unread(&b, "home-t"), 0);
        assert_eq!(total(&b), 5);
        assert!(set_badge(&mut b, up("work", None, None)), "stopped");
        assert_eq!(account_unread(&b, "work", 9), 9);
        assert!(!set_badge(&mut b, up("work", None, None)));
        assert_eq!(total(&b), 2);
    }

    #[test]
    fn the_log_names_an_account_by_its_last_six_characters() {
        assert_eq!(short("default"), "efault");
        assert_eq!(short("abc"), "abc");
    }

    #[test]
    fn only_sign_in_errors_stop_a_listener() {
        assert!(needs_sign_in(&Error::Auth("invalid_grant".into())));
        assert!(needs_sign_in(&Error::NotSignedIn));
        assert!(!needs_sign_in(&Error::Protocol("x".into())));
        assert!(!needs_sign_in(&Error::NotReady));
        let blocked = teams_proto::auth::parse_token_response(
            r#"{"error":"invalid_grant","error_description":"AADSTS53003: blocked"}"#,
        )
        .unwrap_err();
        assert!(needs_sign_in(&blocked));
    }

    #[test]
    fn the_token_service_saying_try_later_does_not_stop_a_listener() {
        for msg in [
            "temporarily_unavailable: AADSTS50196: try again",
            "server_error: AADSTS90033",
        ] {
            assert!(!needs_sign_in(&Error::Auth(msg.into())), "{msg}");
        }
        assert!(!needs_sign_in(&Error::status("authz", 503, "")));
    }

    fn stored() -> teams_proto::Session {
        teams_proto::Session {
            tenant: "organizations".into(),
            refresh_token: "RT".into(),
            epid: "e".into(),
        }
    }

    #[tokio::test]
    async fn a_keyring_that_cannot_be_read_yet_is_read_again() {
        let reads = std::sync::atomic::AtomicU32::new(0);
        let counter = &reads;
        // Locked until the third read (the user unlocks it after login).
        let read = move || async move {
            if counter.fetch_add(1, Ordering::SeqCst) < 2 {
                Err(session::Error::NoHome)
            } else {
                Ok(Some(stored()))
            }
        };
        let got = read_session(read, || None, |_| Duration::ZERO).await;
        assert_eq!(got.unwrap().refresh_token, "RT");
        assert_eq!(reads.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn waiting_for_the_keyring_ends_on_sign_out_or_without_a_token() {
        let locked = || async { Err(session::Error::NoHome) };
        let tries = std::sync::atomic::AtomicU32::new(0);
        let counter = &tries;
        let signed_out_later =
            move || (counter.fetch_add(1, Ordering::SeqCst) >= 3).then(|| "signed out".to_string());
        let why = read_session(locked, signed_out_later, |_| Duration::ZERO).await;
        assert_eq!(why.unwrap_err(), "signed out");

        let none = || async { Ok(None) };
        let why = read_session(none, || None, |_| Duration::ZERO).await;
        assert_eq!(why.unwrap_err(), "not signed in");
    }
}
