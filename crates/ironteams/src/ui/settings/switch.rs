//! Switching to another account or organization: one action that ends with IronTeams starting
//! again on it (docs/designs/account-switching-relaunch.md, sections 2, 3 and 7).
//!
//! 1. Picking the active choice does nothing.
//! 2. The engine is asked what the switch would cut short (`Cmd::InFlight`); it answers through
//!    [`UiHandle::switch_in_flight`]. With no engine, or no answer within [`ANSWER_WITHIN`]
//!    (still signing in), nothing is in flight.
//! 3. Something in flight: a confirmation lists it ("switch-confirm" / "switch-cancel"). Cancel
//!    leaves everything as it was.
//! 4. The config is written (`switch_account`, `switch_tenant`) under the config lock, then the
//!    `relaunch` hook asks `main` to start IronTeams on `label[@tenant]` and quits the loop. A
//!    config error is shown and nothing quits.
//!
//! A click on a notification of another account or organization (`backend::other_accounts`)
//! makes the same switch through [`UiHandle::switch_and_open`], with the Teams link of the
//! message for the new process to open.

use super::*;
use crate::backend::InFlight;

/// How long the engine has to answer before the switch goes on as if nothing were in flight.
pub(super) const ANSWER_WITHIN: Duration = Duration::from_secs(2);

/// The switch being decided.
pub(super) struct Pending {
    label: String,
    /// The organization to work in, for a pick from the organization list.
    tenant: Option<String>,
    /// The Teams link the new process opens (a notification was clicked).
    open: Option<String>,
    /// The confirmation is up (the engine has answered).
    confirming: bool,
    /// Gives up on the engine's answer after [`ANSWER_WITHIN`] (kept alive here).
    _timeout: Option<slint::Timer>,
}

/// "switch-account" (`label`) and "switch-org" (`tenant`, in the active account).
pub(super) fn start(shared: &Shared, w: &AppWindow, label: Option<&str>, tenant: Option<&str>) {
    start_open(shared, w, label, tenant, None);
}

/// [`start`], with a Teams link for the new process to open.
fn start_open(
    shared: &Shared,
    w: &AppWindow,
    label: Option<&str>,
    tenant: Option<&str>,
    open: Option<String>,
) {
    let g = w.global::<SettingsStore>();
    let mut c = shared.borrow_mut();
    if c.switching.is_some() {
        return;
    }
    let Some(cfg) = config(&c) else { return };
    let label = label.unwrap_or(cfg.account.as_str()).to_owned();
    // An account of a kind this version does not know is not listed and never started.
    if cfg
        .account_by_label(&label)
        .filter(|a| a.is_usable())
        .is_none()
    {
        g.set_accounts_status(s("That account is not in the list."));
        return;
    }
    let tenant = match tenant {
        // An organization of the account this window runs: nothing to do when it works there.
        Some(t) if cfg.account == label => {
            let orgs = st::org_rows(&cfg, c.server.as_ref().and_then(|d| d.tenants.as_deref()));
            let home = cfg.active_account().and_then(|a| a.home_tenant.as_deref());
            if orgs.iter().any(|o| o.active && o.tenant == t) || same_place(&cfg.tenant, t, home) {
                return;
            }
            Some(t.to_owned())
        }
        // Another account: its organization only when it does not already work there.
        Some(t) => cfg
            .account_by_label(&label)
            .filter(|a| !same_place(&a.tenant, t, a.home_tenant.as_deref()))
            .map(|_| t.to_owned()),
        None if cfg.account == label => return,
        None => None,
    };
    tracing::info!(account = %label, tenant = ?tenant, "switch: picked");
    g.set_confirm_sign_out(false);
    g.set_switch_busy(true);
    g.set_accounts_status(s(""));
    let Some(tx) = c.tx.clone() else {
        // No engine (signing in, or the window alone): nothing can be in flight.
        c.switching = Some(Pending {
            label,
            tenant,
            open,
            confirming: false,
            _timeout: None,
        });
        drop(c);
        go(shared, w);
        return;
    };
    let timer = slint::Timer::default();
    let weak = w.as_weak();
    timer.start(slint::TimerMode::SingleShot, ANSWER_WITHIN, move || {
        if let Some(w) = weak.upgrade() {
            tracing::info!("switch: the engine did not answer in time; nothing is in flight");
            answered(&w, InFlight::default());
        }
    });
    c.switching = Some(Pending {
        label,
        tenant,
        open,
        confirming: false,
        _timeout: Some(timer),
    });
    if tx.send(Cmd::InFlight).is_err() {
        drop(c);
        answered(w, InFlight::default());
    }
}

/// Whether an account that works in `current` is already in the organization `picked`: the same
/// tenant, the home organization while it signs in to `organizations`, or a personal account's
/// own tenant by either of its names.
fn same_place(current: &str, picked: &str, home: Option<&str>) -> bool {
    use teams_proto::personal::is_personal_tenant;
    current == picked
        || (current == teams_proto::client_info::DEFAULT_TENANT && home == Some(picked))
        || (is_personal_tenant(current) && is_personal_tenant(picked))
}

/// The window key of the entry (`label`, `tenant` or `None` for the account's last one), see
/// `relaunch::window_key`: an organization an account is a guest of is a window of its own, apart
/// from the account's own place and from another account that shows the same organization name.
/// Without a readable config it is the label.
fn window_key_of(c: &Ctl, label: &str, tenant: Option<&str>) -> String {
    config(c).map_or_else(
        || label.to_owned(),
        |cfg| crate::relaunch::window_key(&cfg, label, tenant),
    )
}

/// "switch-entry" (`label`, `tenant` or "" for the account's last one): an entry of "Accounts
/// and orgs". An entry whose window is open elsewhere has that window brought forward instead.
pub(super) fn entry(shared: &Shared, w: &AppWindow, label: &str, tenant: Option<&str>) {
    let (elsewhere, key) = {
        let c = shared.borrow();
        let own = config(&c).is_some_and(|cfg| cfg.account == label);
        let key = window_key_of(&c, label, tenant);
        (!own && (c.env.hooks.window_open)(&key), key)
    };
    if elsewhere {
        focus(shared, w, &key);
        return;
    }
    start(shared, w, Some(label), tenant);
}

/// Brings the window `key` forward, or says why it could not.
fn focus(shared: &Shared, w: &AppWindow, key: &str) {
    let g = w.global::<SettingsStore>();
    let shown = (shared.borrow().env.hooks.focus_window)(key);
    tracing::info!(window = %key, shown, "window: show the account's own window");
    if shown {
        g.set_profile_open(false);
        g.set_accounts_status(s(""));
    } else {
        let text = "That account's window did not answer. Try again in a moment.";
        g.set_accounts_status(s(text));
        notice(w, text);
    }
}

/// "open-window" (`label`, `tenant` or ""): "Open in new window". The account runs in an
/// IronTeams window of its own, next to this one; the config's active account stays as it is.
/// The account of this window has nothing to open, and one open elsewhere is shown instead.
pub(super) fn open_window(shared: &Shared, w: &AppWindow, label: &str, tenant: Option<&str>) {
    let g = w.global::<SettingsStore>();
    let (usable, own, elsewhere, key) = {
        let c = shared.borrow();
        let Some(cfg) = config(&c) else { return };
        let usable = cfg
            .account_by_label(label)
            .is_some_and(session::Account::is_usable);
        let own = cfg.account == label;
        let key = crate::relaunch::window_key(&cfg, label, tenant);
        (usable, own, !own && (c.env.hooks.window_open)(&key), key)
    };
    if !usable {
        g.set_accounts_status(s("That account is not in the list."));
        return;
    }
    if own {
        return;
    }
    if elsewhere {
        focus(shared, w, &key);
        return;
    }
    let account = crate::relaunch::AccountArg {
        label: label.to_owned(),
        tenant: tenant.map(str::to_owned),
    }
    .to_string();
    tracing::info!(account = %account, "window: open the account in a new window");
    let r = (shared.borrow().env.hooks.open_window)(account);
    match r {
        Ok(()) => {
            g.set_profile_open(false);
            g.set_accounts_status(s(""));
        }
        Err(e) => {
            let text = format!("Could not open a new window: {e}");
            g.set_accounts_status(s(text.clone()));
            notice(w, text);
        }
    }
}

/// The engine's answer (or the timeout's): go on, or ask first.
fn answered(w: &AppWindow, f: InFlight) {
    let Some(shared) = ctl() else { return };
    {
        let mut c = shared.borrow_mut();
        // Only the first answer counts, and only while one is awaited.
        let Some(p) = c.switching.as_mut().filter(|p| !p.confirming) else {
            return;
        };
        p._timeout = None;
        if !f.is_empty() {
            p.confirming = true;
            let g = w.global::<SettingsStore>();
            g.set_switch_confirm_lines(model(
                f.lines().into_iter().map(SharedString::from).collect(),
            ));
            g.set_switch_confirm_open(true);
            // The dialog stands alone: the menu would hide it.
            g.set_profile_open(false);
            return;
        }
    }
    go(&shared, w);
}

/// "switch-confirm": the user agreed to what the confirmation listed.
pub(super) fn confirm(shared: &Shared, w: &AppWindow) {
    let confirming = shared
        .borrow()
        .switching
        .as_ref()
        .is_some_and(|p| p.confirming);
    w.global::<SettingsStore>().set_switch_confirm_open(false);
    if confirming {
        go(shared, w);
    }
}

/// "switch-cancel": nothing changes.
pub(super) fn cancel(shared: &Shared, w: &AppWindow) {
    if shared.borrow_mut().switching.take().is_some() {
        tracing::info!("switch: cancelled");
    }
    let g = w.global::<SettingsStore>();
    g.set_switch_confirm_open(false);
    g.set_switch_confirm_lines(model(vec![]));
    g.set_switch_busy(false);
}

/// Writes the choice to the config and relaunches on it.
fn go(shared: &Shared, w: &AppWindow) {
    let g = w.global::<SettingsStore>();
    let c = shared.borrow();
    let Some(p) = c.switching.as_ref() else {
        return;
    };
    let (label, tenant, open) = (p.label.clone(), p.tenant.clone(), p.open.clone());
    // Read, change and save under the config lock: the running engine saves its own
    // preferences into the same file and must not overwrite the switch.
    let r = c.env.paths.update_config(|cfg| {
        if cfg.account != label {
            cfg.switch_account(&label)?;
        }
        if let Some(t) = &tenant {
            cfg.switch_tenant(t)?;
        }
        Ok(())
    });
    match r {
        Ok(()) => {
            let account = crate::relaunch::AccountArg {
                label,
                tenant: tenant.filter(|t| t != teams_proto::client_info::DEFAULT_TENANT),
            }
            .to_string();
            g.set_profile_open(false);
            (c.env.hooks.relaunch)(account, open);
        }
        Err(e) => {
            drop(c);
            shared.borrow_mut().switching = None;
            let text = format!("Could not switch: {e}");
            g.set_accounts_status(s(text.clone()));
            notice(w, text);
            g.set_switch_busy(false);
            push_accounts(w, &shared.borrow());
        }
    }
}

impl UiHandle {
    /// The engine's answer to `Cmd::InFlight`, for the account switch waiting on it.
    pub fn switch_in_flight(&self, f: InFlight) {
        self.run(move |w| answered(&w, f));
    }

    /// A click on the notification of another account (`label`) or of another organization of
    /// this one (`tenant`): the window comes forward (a confirmation may need it) and the
    /// account menu's switch runs, then the new process opens `link`.
    pub fn switch_and_open(&self, label: Option<String>, tenant: Option<String>, link: String) {
        self.run(move |w| {
            #[cfg(not(test))]
            crate::tray_wiring::show_and_raise(&w);
            let Some(shared) = ctl() else { return };
            tracing::info!(org = tenant.is_some(), "switch: from a notification");
            start_open(&shared, &w, label.as_deref(), tenant.as_deref(), Some(link));
        });
    }
}
