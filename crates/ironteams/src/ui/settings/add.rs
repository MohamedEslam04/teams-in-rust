//! "Add account" in Settings > Accounts: the chooser, and the sign-in it starts, shown in the
//! same section (`SettingsStore.add-state`: "" the chooser, "starting", "code", "browser",
//! "saving", "done", "error").
//!
//! A pick starts the real sign-in (`Hooks::add_account`, `crate::add_account`), which reports
//! through a channel read here on a timer. Cancel stops it. When the account is saved the section
//! says so and offers "Switch now" (the relaunch switch of `switch`); an account that was
//! already there is not added twice, and IronTeams switches to it.

use super::*;

/// How often the sign-in's reports are read.
const POLL: Duration = Duration::from_millis(150);

/// The sign-in being shown.
pub(super) struct Adding {
    cancel: Box<dyn Fn()>,
    /// What the sign-in reports.
    progress: std::sync::mpsc::Receiver<AddProgress>,
    _timer: slint::Timer,
}

/// "add-account-start": `kind` is `work`, `work-browser` or `personal`.
pub(super) fn start(shared: &Shared, w: &AppWindow, kind: &str) {
    let kind = match kind {
        "work" => AddKind::Work,
        "work-browser" => AddKind::WorkBrowser,
        "personal" => AddKind::Personal,
        other => {
            tracing::debug!(kind = other, "settings: unknown account kind");
            return;
        }
    };
    stop(shared);
    let g = w.global::<SettingsStore>();
    g.set_add_message(s(""));
    g.set_add_code(s(""));
    g.set_add_url(s(""));
    g.set_add_personal(kind == AddKind::Personal);
    g.set_add_state(s("starting"));
    let session = (shared.borrow().env.hooks.add_account)(kind);
    let weak = w.as_weak();
    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated, POLL, move || {
        if let Some(w) = weak.upgrade() {
            poll(&w);
        }
    });
    shared.borrow_mut().adding = Some(Adding {
        cancel: session.cancel,
        progress: session.progress,
        _timer: timer,
    });
    // What the sign-in already reported (a quick answer, or a test's) shows at once.
    poll(w);
}

/// Applies what the sign-in reported since the last look.
fn poll(w: &AppWindow) {
    let Some(shared) = ctl() else { return };
    let reports: Vec<AddProgress> = shared
        .borrow()
        .adding
        .as_ref()
        .map(|a| a.progress.try_iter().collect())
        .unwrap_or_default();
    let g = w.global::<SettingsStore>();
    for report in reports {
        match report {
            AddProgress::Code { user_code, url } => {
                g.set_add_code(s(user_code));
                g.set_add_url(s(url));
                g.set_add_state(s("code"));
            }
            AddProgress::Browser { url } => {
                g.set_add_url(s(url));
                g.set_add_state(s("browser"));
            }
            AddProgress::Saving => g.set_add_state(s("saving")),
            AddProgress::Added {
                label,
                name,
                email,
                existed,
            } => {
                finish(&shared);
                g.set_add_label(s(label.as_str()));
                g.set_add_name(s(name));
                g.set_add_email(s(email));
                g.set_add_existed(existed);
                g.set_add_state(s("done"));
                push_accounts(w, &shared.borrow());
                // An account that was there already is not added again: IronTeams switches to it
                // (a no-op when it is the open one).
                if existed {
                    super::switch::start(&shared, w, Some(label.as_str()), None);
                }
            }
            AddProgress::Failed(message) => {
                finish(&shared);
                g.set_add_message(s(message));
                g.set_add_state(s("error"));
            }
        }
    }
}

/// The sign-in is over: nothing to cancel or read any more.
fn finish(shared: &Shared) {
    shared.borrow_mut().adding = None;
}

/// Stops a sign-in that is running.
fn stop(shared: &Shared) {
    let running = shared.borrow_mut().adding.take();
    if let Some(a) = running {
        (a.cancel)();
        tracing::info!("add account: stopped by the user");
    }
}

/// "add-account-cancel": stops the sign-in and shows the chooser again.
pub(super) fn cancel(shared: &Shared, w: &AppWindow) {
    stop(shared);
    w.global::<SettingsStore>().set_add_state(s(""));
}

/// "add-account-open-url": opens the page of the code, or the browser step's, again.
pub(super) fn open_url(shared: &Shared, w: &AppWindow) {
    let url = w.global::<SettingsStore>().get_add_url();
    if !url.is_empty() {
        (shared.borrow().env.hooks.open_url)(url.as_str());
    }
}

/// "add-account-copy-code".
pub(super) fn copy_code(shared: &Shared, w: &AppWindow) {
    let code = w.global::<SettingsStore>().get_add_code();
    if !code.is_empty() {
        let r = (shared.borrow().env.hooks.copy_text)(code.as_str());
        if let Err(e) = r {
            notice(w, format!("Could not copy the code: {e}"));
        }
    }
}

/// "add-account-switch": the added account is made the active one (the relaunch switch).
pub(super) fn switch_now(shared: &Shared, w: &AppWindow) {
    let g = w.global::<SettingsStore>();
    let label = g.get_add_label();
    g.set_add_state(s(""));
    super::switch::start(shared, w, Some(label.as_str()), None);
}
