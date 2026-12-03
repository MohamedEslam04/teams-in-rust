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

/// Opens the sign-in page and returns the address it redirected to (it carries the code).
async fn capture(sign_in: &BrowserSignIn, profile: &Path) -> anyhow::Result<String> {
    forget_profile(profile).await;
    let mut opts = webhost::WebOptions::new(profile);
    opts.saved_browser = crate::support::quiet::load_prefs()
        .browser_path
        .filter(|p| !p.is_empty())
        .map(PathBuf::from);
    opts.size = Some((520, 700));
    opts.capture = Some(teams_proto::client_info::NATIVE_CLIENT_REDIRECT.into());
    tracing::info!("sign-in: opening the browser window");
    let win = webhost::open(&sign_in.authorize_url(), opts).await?;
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
