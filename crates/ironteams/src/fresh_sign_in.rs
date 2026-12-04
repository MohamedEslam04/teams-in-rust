//! Signing in from scratch: the device code by default, or the browser for an organization whose
//! policy refuses the device code (gap ACC-2, `plans/rusty-teams-followups/01-sign-in-fallback.md`,
//! option C).
//!
//! The browser sign-in opens Microsoft's sign-in page in a Chromium `--app` window of the web host
//! with a profile of its own, waits for the redirect to the native-client page, takes the code
//! from that request over DevTools (the page itself is never loaded), closes the window and
//! deletes the profile. The code is redeemed with PKCE for the same kind of refresh token the
//! device code gives, so the keyring, the relaunch and the account switch do not change.
//!
//! It is never chosen silently. The user picks it with "Sign in with the browser" on the code
//! screen or on the error screen (the main button there when a policy refused the device code),
//! or starts with it through `IRONTEAMS_SIGN_IN=browser`. The log has the steps and the AADSTS
//! codes only: never a token, a code or an address that carries one.

use crate::ui_api::UiHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use teams_proto::Client;
use teams_proto::auth::BrowserSignIn;
use tokio::sync::Notify;

/// `IRONTEAMS_SIGN_IN=browser` starts every fresh sign-in in the browser: for an organization
/// known to refuse the device code, and to try the browser sign-in on one that does not.
pub const METHOD_ENV: &str = "IRONTEAMS_SIGN_IN";
/// How long the sign-in window waits for the user.
const WAIT: Duration = Duration::from_secs(10 * 60);
/// The sign-in window's own browser profile, under the data folder. It is deleted when the
/// window closes (and before it opens, in case a crash left one), so no cookie outlives the
/// sign-in: the refresh token in the keyring stays the only credential.
const PROFILE_DIR: &str = "sign-in-profile";
/// The personal (Teams free) sign-in windows' profiles, one per account under the data folder.
/// Unlike [`PROFILE_DIR`] they are kept: the Teams free client is a single-page app, whose
/// refresh token lasts a day at most, so the sign-in comes back daily, and the Microsoft account
/// cookies kept here let it finish by itself (or with one click) instead of asking for the
/// password again. Removing the account deletes its profile.
pub const PERSONAL_PROFILES_DIR: &str = "personal-sign-in";

/// How a fresh sign-in runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    DeviceCode,
    Browser,
}

/// A fresh sign-in that failed, with the method it used (the error screen words a policy block
/// by method). Its text is the cause's.
#[derive(Debug)]
pub struct Failed {
    pub method: Method,
    pub err: anyhow::Error,
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.err, f)
    }
}

impl std::error::Error for Failed {}

fn failed(method: Method, err: impl Into<anyhow::Error>) -> anyhow::Error {
    Failed {
        method,
        err: err.into(),
    }
    .into()
}

/// The user's "Sign in with the browser", until a fresh sign-in takes it.
static PICKED: AtomicBool = AtomicBool::new(false);
/// Wakes a device-code sign-in or the error screen when the browser is picked.
static PICKED_NOW: Notify = Notify::const_new();

/// "Sign in with the browser" (the code screen or the error screen). Called on the UI thread.
pub fn pick_browser() {
    tracing::info!("sign-in: the browser was picked");
    PICKED.store(true, Ordering::SeqCst);
    PICKED_NOW.notify_waiters();
}

/// Whether the browser was picked and no fresh sign-in took it yet: the next start signs in from
/// scratch instead of trying the stored session.
pub fn is_picked() -> bool {
    PICKED.load(Ordering::SeqCst)
}

/// Drops a pick made before the error screen showed, so the screen waits for a new one (a pick
/// that a failed start never reached must not retry at once, over and over).
pub fn forget_pick() {
    PICKED.store(false, Ordering::SeqCst);
}

/// The user's "Sign in with a Teams (free) account" (the sign-in screen's link or the error
/// button of a personal account refused by the work sign-in), until `main::sign_in` takes it.
static PERSONAL_PICKED: AtomicBool = AtomicBool::new(false);
/// Wakes a device-code sign-in or the error screen when a personal account is picked.
static PERSONAL_PICKED_NOW: Notify = Notify::const_new();

/// "Use a personal account (Teams free)". Called on the UI thread.
pub fn pick_personal() {
    tracing::info!("sign-in: a personal account was picked");
    PERSONAL_PICKED.store(true, Ordering::SeqCst);
    PERSONAL_PICKED_NOW.notify_waiters();
}

/// A sign-in that stopped because the user picked a personal account while the work sign-in was
/// waiting; the next start takes the pick (`take_personal_pick`).
#[derive(Debug)]
pub struct PersonalPicked;

impl std::fmt::Display for PersonalPicked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a personal account was picked")
    }
}

impl std::error::Error for PersonalPicked {}

/// Takes the personal pick: true once per pick.
pub fn take_personal_pick() -> bool {
    PERSONAL_PICKED.swap(false, Ordering::SeqCst)
}

/// Drops a personal pick made before the error screen showed (like [`forget_pick`]).
pub fn forget_personal_pick() {
    PERSONAL_PICKED.store(false, Ordering::SeqCst);
}

/// Resolves once a personal account is picked (at once when it already was).
pub async fn personal_picked() {
    let notified = PERSONAL_PICKED_NOW.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    if PERSONAL_PICKED.load(Ordering::SeqCst) {
        return;
    }
    notified.await;
}

/// Makes a personal (Teams free) account the active one: the one the config already has, else a
/// new `personal` one next to the others. A work account without a session stays in the list.
pub fn use_personal_account(cfg: &mut session::Config) -> session::Result<()> {
    let existing = cfg
        .usable_accounts()
        .find(|a| a.is_personal())
        .map(|a| a.label.clone());
    if let Some(label) = existing {
        return cfg.switch_account(&label);
    }
    let mut label = "personal".to_string();
    let mut n = 1;
    while cfg.account_by_label(&label).is_some() {
        n += 1;
        label = format!("personal-{n}");
    }
    cfg.add_personal_account(&label)?;
    session::allow_account_tokens(&label);
    cfg.switch_account(&label)
}

/// The user's "Use a work or school account" on a personal account's sign-in screen, until
/// `main::sign_in` takes it. Without it, a personal account whose sign-in cannot finish would
/// keep the app on its sign-in screen across restarts.
static WORK_PICKED: AtomicBool = AtomicBool::new(false);
/// Wakes a personal sign-in or the error screen when a work account is picked.
static WORK_PICKED_NOW: Notify = Notify::const_new();

/// "Use a work or school account". Called on the UI thread.
pub fn pick_work() {
    tracing::info!("sign-in: a work account was picked");
    WORK_PICKED.store(true, Ordering::SeqCst);
    WORK_PICKED_NOW.notify_waiters();
}

/// A sign-in that stopped because the user picked a work account while a personal one's waited;
/// the next start takes the pick (`take_work_pick`).
#[derive(Debug)]
pub struct WorkPicked;

impl std::fmt::Display for WorkPicked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a work account was picked")
    }
}

impl std::error::Error for WorkPicked {}

/// Takes the work pick: true once per pick.
pub fn take_work_pick() -> bool {
    WORK_PICKED.swap(false, Ordering::SeqCst)
}

/// Drops a work pick made before the error screen showed.
pub fn forget_work_pick() {
    WORK_PICKED.store(false, Ordering::SeqCst);
}

/// Resolves once a work account is picked (at once when it already was).
pub async fn work_picked() {
    let notified = WORK_PICKED_NOW.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    if WORK_PICKED.load(Ordering::SeqCst) {
        return;
    }
    notified.await;
}

/// Makes a work account the active one: the most recently used work account in the list (its
/// stored session, if any, starts it), else a new one that signs in from scratch.
pub fn use_work_account(cfg: &mut session::Config) -> session::Result<()> {
    let existing = cfg
        .accounts
        .iter()
        .filter(|a| !a.is_personal())
        .max_by_key(|a| a.last_used_ms.unwrap_or(0))
        .map(|a| a.label.clone());
    if let Some(label) = existing {
        return cfg.switch_account(&label);
    }
    let mut label = "work".to_string();
    let mut n = 1;
    while cfg.account_by_label(&label).is_some() {
        n += 1;
        label = format!("work-{n}");
    }
    cfg.add_account(&label)?;
    session::allow_account_tokens(&label);
    cfg.switch_account(&label)
}

/// Resolves once the browser is picked (at once when it already was).
pub async fn browser_picked() {
    let notified = PICKED_NOW.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    if PICKED.load(Ordering::SeqCst) {
        return;
    }
    notified.await;
}

/// The method a fresh sign-in starts with: the browser when the user picked it or `env` (the
/// value of [`METHOD_ENV`]) says `browser`, else the device code.
pub fn first_method(env: Option<&str>, picked: bool) -> Method {
    let by_env = env.is_some_and(|v| v.trim().eq_ignore_ascii_case("browser"));
    if picked || by_env {
        Method::Browser
    } else {
        Method::DeviceCode
    }
}

/// Signs in from scratch for the account `cfg` names. A device-code sign-in gives way to the
/// browser when the user picks it while the code is on screen.
pub async fn run(ui: &UiHandle, cfg: &session::Config) -> anyhow::Result<Client> {
    let env = compat::var(METHOD_ENV).ok();
    let method = first_method(env.as_deref(), PICKED.swap(false, Ordering::SeqCst));
    tracing::info!(?method, "sign-in: starting");
    match method {
        Method::Browser => browser(ui, cfg)
            .await
            .map_err(|e| failed(Method::Browser, e)),
        Method::DeviceCode => {
            tokio::select! {
                r = device_code(ui, cfg) => r.map_err(|e| failed(Method::DeviceCode, e)),
                () = browser_picked() => {
                    PICKED.store(false, Ordering::SeqCst);
                    tracing::info!("sign-in: device code left for the browser");
                    browser(ui, cfg).await.map_err(|e| failed(Method::Browser, e))
                }
            }
        }
    }
}

async fn device_code(ui: &UiHandle, cfg: &session::Config) -> anyhow::Result<Client> {
    let ui2 = ui.clone();
    let client = Client::sign_in_device_code(&cfg.tenant, &cfg.epid, move |dc| {
        ui2.login_code(dc.user_code.clone(), dc.verification_url.clone());
    })
    .await?;
    ui.login_checking();
    Ok(client)
}

async fn browser(ui: &UiHandle, cfg: &session::Config) -> anyhow::Result<Client> {
    let client = browser_client(cfg, || ui.login_browser()).await?;
    ui.login_checking();
    Ok(client)
}

/// The browser sign-in without the login screen: `opening` runs just before the window opens
/// (the login screen, or "Add account" in Settings, says so).
pub async fn browser_client(
    cfg: &session::Config,
    opening: impl FnOnce(),
) -> anyhow::Result<Client> {
    let sign_in = BrowserSignIn::new(&cfg.tenant)?;
    let profile = session::Paths::new()?.data_dir.join(PROFILE_DIR);
    opening();
    let redirected = capture(&sign_in, &profile).await;
    forget_profile(&profile).await;
    let redirected = redirected?;
    tracing::info!("sign-in: the browser came back, redeeming the code");
    Ok(Client::sign_in_browser(&sign_in, &cfg.epid, &redirected).await?)
}

/// The personal-account (Teams free) sign-in: Microsoft's page in a browser window of its own,
/// whose redirect to the Teams free web app is caught before that page loads (the only redirect
/// Microsoft accepts for the client, see `teams_proto::personal`). `label` names the account, so
/// its window keeps its own cookies; `opening` runs just before the window opens.
pub async fn personal_client(
    cfg: &session::Config,
    label: &str,
    opening: impl FnOnce(),
) -> anyhow::Result<Client> {
    let sign_in = teams_proto::personal::SignIn::new()?;
    let profile = personal_profile(&session::Paths::new()?.data_dir, label);
    opening();
    tracing::info!("personal sign-in: opening the browser window");
    let redirected = open_and_capture(
        &sign_in.authorize_url(),
        teams_proto::personal::WEB_REDIRECT,
        &profile,
    )
    .await?;
    tracing::info!("personal sign-in: the browser came back, redeeming the code");
    Ok(Client::sign_in_personal(&sign_in, &cfg.epid, &redirected).await?)
}

/// The profile "Add account" signs a personal account in with, before its label is known (it
/// comes from who signed in); [`adopt_personal_profile`] then gives it to the account.
pub const ADDING_PROFILE: &str = "adding";

/// Deletes the profile of a personal account sign-in that has not started yet: what an earlier,
/// unfinished "Add account" left would sign the next person in as the previous one.
pub fn forget_adding_profile(data_dir: &Path) {
    remove_dir(&personal_profile(data_dir, ADDING_PROFILE));
}

/// Gives the "Add account" sign-in profile to the account `label` it signed in, replacing any
/// it had. A failure only costs the next daily sign-in its saved cookies.
pub fn adopt_personal_profile(data_dir: &Path, label: &str) {
    let from = personal_profile(data_dir, ADDING_PROFILE);
    let to = personal_profile(data_dir, label);
    if from == to {
        return;
    }
    remove_dir(&to);
    if let Err(err) = std::fs::rename(&from, &to) {
        tracing::warn!(%err, "personal sign-in: the new account's browser profile was not kept");
        remove_dir(&from);
    }
}

/// Deletes the kept browser profile of the removed personal account `label`.
pub fn forget_personal_profile(data_dir: &Path, label: &str) {
    remove_dir(&personal_profile(data_dir, label));
}

fn remove_dir(dir: &Path) {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => tracing::debug!("sign-in: a browser profile was deleted"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => tracing::warn!(%err, "sign-in: a browser profile could not be deleted"),
    }
}

/// The kept browser profile of the personal account `label` (see [`PERSONAL_PROFILES_DIR`]).
/// Only the label's letters, digits, `-` and `_` name the folder, so a label cannot reach
/// outside it.
pub fn personal_profile(data_dir: &Path, label: &str) -> PathBuf {
    let safe: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe = if safe.is_empty() {
        "_".to_owned()
    } else {
        safe
    };
    data_dir.join(PERSONAL_PROFILES_DIR).join(safe)
}

/// Opens the sign-in page and returns the address it redirected to (it carries the code).
async fn capture(sign_in: &BrowserSignIn, profile: &Path) -> anyhow::Result<String> {
    forget_profile(profile).await;
    open_and_capture(
        &sign_in.authorize_url(),
        teams_proto::client_info::NATIVE_CLIENT_REDIRECT,
        profile,
    )
    .await
}

/// Opens `url` in a sign-in window with `profile` and returns the first address under `redirect`
/// it went to (the page itself is never loaded).
async fn open_and_capture(url: &str, redirect: &str, profile: &Path) -> anyhow::Result<String> {
    let mut opts = webhost::WebOptions::new(profile);
    opts.saved_browser = crate::support::quiet::load_prefs()
        .browser_path
        .filter(|p| !p.is_empty())
        .map(PathBuf::from);
    opts.size = Some((520, 700));
    opts.capture = Some(redirect.into());
    tracing::info!("sign-in: opening the browser window");
    let win = webhost::open(url, opts).await?;
    let got = tokio::time::timeout(WAIT, win.captured()).await;
    win.close().await;
    match got {
        Ok(Ok(redirected)) => Ok(redirected),
        Ok(Err(err)) => {
            tracing::info!(%err, "sign-in: the browser window closed before signing in finished");
            Err(err.into())
        }
        Err(_) => {
            tracing::warn!("sign-in: the browser window waited 10 minutes, closed it");
            Err(anyhow::anyhow!(
                "signing in with the browser was not finished within 10 minutes"
            ))
        }
    }
}

/// Deletes the sign-in profile (cookies included). Missing is fine.
async fn forget_profile(profile: &Path) {
    let dir = profile.to_path_buf();
    let removed = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(dir)).await;
    match removed {
        Ok(Ok(())) => tracing::debug!("sign-in: the browser profile was deleted"),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {}
        Ok(Err(err)) => tracing::warn!(%err, "sign-in: the browser profile could not be deleted"),
        Err(err) => tracing::warn!(%err, "sign-in: deleting the browser profile did not run"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_personal_account_keeps_a_profile_of_its_own_inside_the_data_folder() {
        let data = Path::new("/data");
        assert_eq!(
            personal_profile(data, "personal"),
            Path::new("/data/personal-sign-in/personal")
        );
        assert_eq!(
            personal_profile(data, "../../etc"),
            Path::new("/data/personal-sign-in/______etc")
        );
        assert_eq!(
            personal_profile(data, ""),
            Path::new("/data/personal-sign-in/_")
        );
        assert_ne!(personal_profile(data, "a"), personal_profile(data, "b"));
    }

    #[test]
    fn the_add_account_profile_goes_to_the_account_and_a_removed_account_loses_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let adding = personal_profile(data, ADDING_PROFILE);
        std::fs::create_dir_all(adding.join("Default")).unwrap();
        std::fs::write(adding.join("Default/Cookies"), b"new").unwrap();
        let old = personal_profile(data, "personal");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("stale"), b"old").unwrap();
        adopt_personal_profile(data, "personal");
        assert!(!adding.exists());
        assert_eq!(std::fs::read(old.join("Default/Cookies")).unwrap(), b"new");
        assert!(
            !old.join("stale").exists(),
            "the account's old profile is replaced"
        );
        forget_personal_profile(data, "personal");
        assert!(!old.exists());
        // Nothing to adopt or forget is fine.
        adopt_personal_profile(data, "personal");
        forget_personal_profile(data, "nobody");
        std::fs::create_dir_all(&adding).unwrap();
        forget_adding_profile(data);
        assert!(!adding.exists());
    }

    #[test]
    fn a_work_pick_goes_back_to_the_last_work_account_or_adds_one() {
        let mut cfg = session::Config::default();
        cfg.normalize();
        cfg.add_account("office").unwrap();
        cfg.add_personal_account("personal").unwrap();
        use_personal_account(&mut cfg).unwrap();
        assert!(cfg.is_personal());
        use_work_account(&mut cfg).unwrap();
        assert!(!cfg.is_personal());
        assert!(
            ["default", "office"].contains(&cfg.account.as_str()),
            "{}",
            cfg.account
        );

        // Only a personal account: a new work one, which signs in from scratch.
        let mut only = session::Config::default();
        only.normalize();
        only.add_personal_account("personal").unwrap();
        only.switch_account("personal").unwrap();
        only.remove_account("default").unwrap();
        assert!(only.accounts.iter().all(|a| a.is_personal()));
        use_work_account(&mut only).unwrap();
        assert!(!only.is_personal());
        assert_eq!(only.account, "work");
    }

    #[test]
    fn the_device_code_is_the_default() {
        assert_eq!(first_method(None, false), Method::DeviceCode);
        assert_eq!(first_method(Some(""), false), Method::DeviceCode);
        assert_eq!(first_method(Some("device-code"), false), Method::DeviceCode);
    }

    #[test]
    fn the_browser_when_picked_or_asked_for() {
        assert_eq!(first_method(None, true), Method::Browser);
        assert_eq!(first_method(Some("browser"), false), Method::Browser);
        assert_eq!(first_method(Some(" Browser\n"), false), Method::Browser);
        assert_eq!(first_method(Some("device-code"), true), Method::Browser);
    }

    #[test]
    fn a_failure_reads_as_its_cause_and_keeps_it() {
        let cause = teams_proto::Error::Auth("invalid_grant: AADSTS70000: bad".into());
        let e = failed(Method::Browser, cause);
        assert_eq!(e.to_string(), "auth: invalid_grant: AADSTS70000: bad");
        let f = e.downcast_ref::<Failed>().expect("a Failed");
        assert_eq!(f.method, Method::Browser);
        assert!(f.err.downcast_ref::<teams_proto::Error>().is_some());
    }

    #[test]
    fn a_personal_pick_adds_the_account_beside_a_work_one_and_reuses_it_after() {
        let mut cfg = session::Config::default();
        let work = cfg.account.clone();
        assert!(!cfg.is_personal());
        use_personal_account(&mut cfg).unwrap();
        assert!(cfg.is_personal());
        assert_eq!(cfg.account, "personal");
        assert!(
            cfg.account_by_label(&work).is_some(),
            "the work account stays"
        );
        // Picking again (the user went back and chose it twice) adds nothing.
        cfg.switch_account(&work).unwrap();
        use_personal_account(&mut cfg).unwrap();
        assert_eq!(cfg.account, "personal");
        assert_eq!(cfg.accounts.iter().filter(|a| a.is_personal()).count(), 1);
    }

    #[test]
    fn a_taken_label_gets_a_number() {
        let mut cfg = session::Config::default();
        cfg.add_account("personal").unwrap();
        use_personal_account(&mut cfg).unwrap();
        assert_eq!(cfg.account, "personal-2");
        assert!(cfg.is_personal());
    }

    /// A pick made before anything waits is not lost, and `run` takes it.
    #[tokio::test]
    async fn a_pick_wakes_the_waiter_and_is_kept_until_taken() {
        PICKED.store(false, Ordering::SeqCst);
        let waiter = tokio::spawn(browser_picked());
        tokio::task::yield_now().await;
        pick_browser();
        tokio::time::timeout(Duration::from_secs(2), waiter)
            .await
            .expect("woken")
            .unwrap();
        // Still picked: the next fresh sign-in takes it.
        tokio::time::timeout(Duration::from_secs(2), browser_picked())
            .await
            .expect("already picked");
        assert!(PICKED.swap(false, Ordering::SeqCst));
    }
}
