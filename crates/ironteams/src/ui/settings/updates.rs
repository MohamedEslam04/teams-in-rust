use super::*;

/// Starts an update check if none is running. The automatic one happens at most once per start
/// (`force` is false); "Check now" forces another.
pub(super) fn check_updates(w: &AppWindow, c: &mut Ctl, force: bool) {
    // A copy that updates itself has no use for the notice.
    let self_update = c.env.hooks.updates.is_some();
    if self_update || c.checking || (!force && c.update_auto_done) {
        return;
    }
    if !force {
        c.update_auto_done = true;
    }
    c.checking = true;
    let g = w.global::<SettingsStore>();
    g.set_update_checking(true);
    g.set_update_available(false);
    g.set_update_status(s("Checking for updates…"));
    let fetch = c.env.hooks.check_update.clone();
    if c.env.background {
        let weak = w.as_weak();
        std::thread::spawn(move || {
            let r = fetch();
            let _ = weak.upgrade_in_event_loop(move |w| {
                if let Some(shared) = ctl() {
                    update_checked(&w, &mut shared.borrow_mut(), r);
                }
            });
        });
    } else {
        update_checked(w, c, fetch());
    }
}

/// Shows the answer of an update check on the About page, and as an info banner when newer.
pub(super) fn update_checked(w: &AppWindow, c: &mut Ctl, r: Result<Release, String>) {
    c.checking = false;
    let g = w.global::<SettingsStore>();
    g.set_update_checking(false);
    match r {
        Ok(rel) if update_check::is_newer(env!("CARGO_PKG_VERSION"), &rel.version) => {
            g.set_update_status(s(format!("Version {} available", rel.version)));
            g.set_update_available(true);
            w.set_banner(s(format!("IronTeams {} is available", rel.version)));
            w.set_banner_action(s("Release notes"));
            w.set_banner_info(true);
            c.update_url = Some(rel.url);
            c.banner_action = BannerAction::ReleaseNotes;
        }
        Ok(_) => g.set_update_status(s("Up to date")),
        Err(e) => {
            tracing::debug!(error = %e, "update check failed");
            g.set_update_status(s("Could not check for updates"));
        }
    }
}

/// Shows an info banner whose button does `action`.
pub(super) fn banner(w: &AppWindow, c: &mut Ctl, text: String, button: &str, action: BannerAction) {
    w.set_banner(s(text));
    w.set_banner_action(s(button));
    w.set_banner_info(true);
    c.banner_action = action;
}

/// A call link's offer in the chat's banner: `button` places the call (`cmd`). It stays until
/// pressed, closed or replaced.
#[cfg(feature = "calls")]
pub fn call_banner(w: &AppWindow, text: String, button: &str, cmd: crate::backend::DirectCallCmd) {
    w.set_banner_browser_help(false);
    if let Some(shared) = ctl() {
        banner(
            w,
            &mut shared.borrow_mut(),
            text,
            button,
            BannerAction::Dial(cmd),
        );
    }
}

/// The ffmpeg download offer and its progress: an info banner that stays; its button, unless
/// `button` is empty, starts the download.
pub fn ffmpeg_banner(w: &AppWindow, text: String, button: &str) {
    match ctl() {
        Some(shared) => banner(
            w,
            &mut shared.borrow_mut(),
            text,
            button,
            BannerAction::DownloadFfmpeg,
        ),
        None => {
            w.set_banner(s(text));
            w.set_banner_action(SharedString::new());
            w.set_banner_info(true);
        }
    }
}

/// A notice with an "Undo" button for the undo numbered `token` (`backend::undo`).
pub fn undo_banner(w: &AppWindow, text: String, token: u64) {
    match ctl() {
        Some(shared) => banner(
            w,
            &mut shared.borrow_mut(),
            text,
            "Undo",
            BannerAction::Undo(token),
        ),
        None => {
            w.set_banner(s(text));
            w.set_banner_action(SharedString::new());
            w.set_banner_info(true);
        }
    }
}

/// What Settings > About > Updates shows, as the page's translated sentences pick it:
/// "" | checking | up-to-date | downloading | waiting | verifying | ready | failed. A failure
/// that is not shown (an automatic run's, `Core::failure_shown`) is "": log only.
pub fn update_state(phase: &Phase, failure_shown: bool) -> &'static str {
    match phase {
        Phase::Idle => "",
        Phase::Checking => "checking",
        Phase::UpToDate => "up-to-date",
        Phase::Downloading(_) => "downloading",
        Phase::WaitingForNetwork(_) => "waiting",
        Phase::Verifying => "verifying",
        Phase::Ready(_) => "ready",
        Phase::Failed if failure_shown => "failed",
        Phase::Failed => "",
    }
}

/// Which failure sentence the page shows for `failed`.
pub fn update_error(failure: Option<&updater::Failure>) -> &'static str {
    use updater::{Failure, Trouble};
    match failure {
        None => "",
        Some(Failure::Check) => "check",
        Some(Failure::Apply) => "apply",
        Some(Failure::Download(t)) => match t {
            Trouble::Network => "network",
            Trouble::Damaged => "damaged",
            Trouble::NoSpace => "space",
            Trouble::Disk => "disk",
            Trouble::Other(_) => "other",
        },
    }
}

/// "64 MB", "8.5 MB", "750 KB": a size as people read it (1 MB = 1,000,000 bytes, as the file
/// managers count). Units stay as they are in every language.
pub fn size_text(bytes: u64) -> String {
    const KB: u64 = 1_000;
    const MB: u64 = 1_000_000;
    if bytes >= 10 * MB {
        format!("{} MB", bytes / MB)
    } else if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else {
        format!("{} KB", bytes / KB)
    }
}

/// The download's numbers on the page and in the top bar chip.
fn push_transfer(g: &SettingsStore<'_>, phase: &Phase) {
    let t = match phase {
        Phase::Downloading(t) | Phase::WaitingForNetwork(t) => Some(*t),
        _ => None,
    };
    let t = t.unwrap_or_default();
    g.set_update_done(s(size_text(t.done)));
    g.set_update_total(s(size_text(t.total)));
    g.set_update_speed(s(if t.per_sec > 0 {
        format!("{}/s", size_text(t.per_sec))
    } else {
        String::new()
    }));
    g.set_update_secs_left(
        t.secs_left
            .map_or(-1, |n| i32::try_from(n).unwrap_or(i32::MAX)),
    );
    g.set_update_fraction(match phase {
        Phase::Verifying => 1.0,
        _ if t.total > 0 => t.done.min(t.total) as f32 / t.total as f32,
        _ => 0.0,
    });
}

/// "Update failed" stays in the top bar this long.
const FAILED_SHOWN: Duration = Duration::from_secs(10);

/// Shows the self-update state on the About page and in the top bar.
pub(super) fn push_update(w: &AppWindow, c: &mut Ctl) {
    if c.env.hooks.updates.is_none() {
        return;
    }
    let g = w.global::<SettingsStore>();
    g.set_update_checking(c.updater.busy());
    g.set_update_ready(c.updater.ready().is_some());
    // A check the user started that failed or timed out says so (translated in the page, not here);
    // an automatic one stays silent until the checks keep failing.
    let check_failed = c.updater.check_failed_by_hand() || c.updater.checks_keep_failing();
    g.set_update_check_failed(check_failed);
    // A ready update stays the line while the schedule looks for a newer one behind it.
    let phase = match c.updater.ready() {
        Some(f) if !f.downgrade => Phase::Ready(f.version.clone()),
        _ => c.updater.phase.clone(),
    };
    g.set_update_state(s(update_state(&phase, c.updater.failure_shown())));
    g.set_update_error(s(update_error(c.updater.failure())));
    g.set_update_damaged(c.updater.damaged());
    if let Some(v) = c.updater.version() {
        g.set_update_version(s(v));
    }
    push_transfer(&g, &c.updater.phase);
    push_update_chip(w, c);
}

/// The top bar chip, on every page: the download's percent, bytes and speed from the moment it
/// starts (automatic downloads too), or "Update failed" for `FAILED_SHOWN` after a failure that
/// is shown (`Core::failure_shown`: a download the user started, or the apply step,
/// `restart_to_update`; an automatic one just goes away). Ready is `update-ready`; every other
/// phase shows nothing.
fn push_update_chip(w: &AppWindow, c: &mut Ctl) {
    let g = w.global::<SettingsStore>();
    let percent = match &c.updater.phase {
        Phase::Downloading(t) | Phase::WaitingForNetwork(t) => Some(t.percent()),
        Phase::Verifying => Some(100),
        _ => None,
    };
    if let Some(p) = percent {
        if std::mem::take(&mut c.update_failed_shown) {
            c.update_chip_timer.stop();
        }
        g.set_update_failed(false);
        c.update_dl_since.get_or_insert_with(Instant::now);
        g.set_update_progress(i32::from(p));
        return;
    }
    match c.updater.phase {
        Phase::Failed => {
            // A failed check shows nothing in the top bar (About says so when the user started
            // it): only an update that got as far as a download (or the apply step) shows, and
            // that is what `update_dl_since` records.
            let attempted = c.update_dl_since.take().is_some();
            g.set_update_progress(-1);
            let news = c.updater.failure_shown()
                && matches!(
                    c.updater.failure(),
                    Some(updater::Failure::Download(_) | updater::Failure::Apply)
                );
            if attempted && news && !std::mem::replace(&mut c.update_failed_shown, true) {
                g.set_update_failed(true);
                let weak = w.as_weak();
                c.update_chip_timer
                    .start(slint::TimerMode::SingleShot, FAILED_SHOWN, move || {
                        if let Some(w) = weak.upgrade() {
                            w.global::<SettingsStore>().set_update_failed(false);
                        }
                    });
            }
        }
        _ => {
            c.update_dl_since = None;
            c.update_failed_shown = false;
            c.update_chip_timer.stop();
            g.set_update_progress(-1);
            g.set_update_failed(false);
        }
    }
}

/// Self-updates at the start: an update an earlier run downloaded is ready at once, the
/// crash-loop guard may have paused them, and the automatic checks are scheduled.
pub(super) fn install_self_update(w: &AppWindow, c: &mut Ctl) {
    let Some(src) = c.env.hooks.updates.clone() else {
        return;
    };
    // The version the user went back from is not an update, even when its package is still here.
    let known = known_versions(c);
    if let Some(found) = src.pending().filter(|f| known.wanted(&f.version)) {
        c.updater.restore_pending(found);
    } else if let Some(from) = c.env.crash_loop.updated_from.clone() {
        // The first start after an update: once, with the way to the release notes.
        let version = env!("CARGO_PKG_VERSION");
        tracing::info!(from = %from, to = version, "updated: showing the note once");
        c.update_url = Some(format!("{}/releases/tag/v{version}", updater::REPO_URL));
        banner(
            w,
            c,
            format!("Updated to IronTeams {version}"),
            "What's new",
            BannerAction::ReleaseNotes,
        );
    } else if c.env.crash_loop.paused {
        let text =
            "IronTeams did not start properly the last 3 times. Automatic updates are paused."
                .to_string();
        match c.env.crash_loop.previous.clone() {
            Some(prev) => {
                let button = format!("Go back to {prev}");
                banner(w, c, text, &button, BannerAction::GoBack(prev));
            }
            None => banner(w, c, text, "", BannerAction::None),
        }
    }
    if c.env.background {
        let weak = w.as_weak();
        let timer = slint::Timer::default();
        let last_tick = std::cell::Cell::new(std::time::SystemTime::now());
        timer.start(slint::TimerMode::Repeated, UPDATE_TICK, move || {
            let (Some(w), Some(shared)) = (weak.upgrade(), ctl()) else {
                return;
            };
            let now = std::time::SystemTime::now();
            // A timer stands still while the computer sleeps; the wall clock does not.
            let woke = updater::slept(last_tick.replace(now), now, UPDATE_TICK);
            let mut c = shared.borrow_mut();
            let (auto, paused) = (c.local.general.auto_update, c.env.crash_loop.paused);
            if woke && c.updater.due_on_nudge(now, auto, paused) {
                tracing::info!("update: the computer woke up, checking");
                start_update(&w, &mut c, None, false);
            } else if c.updater.due(now, auto, paused) {
                start_update(&w, &mut c, None, false);
            }
        });
        c._update_timer = Some(timer);
    }
    push_update(w, c);
}

/// How often the schedule looks whether a check is due.
const UPDATE_TICK: Duration = Duration::from_secs(30);

/// The connection to Teams came back (`UiHandle::connected`): a check at once, unless one ran
/// in the last 10 minutes (`Core::due_on_nudge`).
pub fn network_back(w: &AppWindow) {
    let Some(shared) = ctl() else { return };
    let mut c = shared.borrow_mut();
    if c.env.hooks.updates.is_none() || !c.env.background {
        return;
    }
    let (auto, paused) = (c.local.general.auto_update, c.env.crash_loop.paused);
    if c.updater
        .due_on_nudge(std::time::SystemTime::now(), auto, paused)
    {
        tracing::info!("update: the connection is back, checking");
        start_update(w, &mut c, None, false);
    }
}

/// The versions an update check does not need to bring again: the one the user went back from,
/// and the update that is downloaded already.
fn known_versions(c: &Ctl) -> updater::Known {
    updater::Known {
        skip: updater::guard::skip_in(&c.env.paths.data_dir),
        ready: c.updater.ready().map(|f| f.version.clone()),
    }
}

/// Checks for an update and downloads it (or, with `back_to`, downloads that older version).
/// `by_hand`: the user asked for the check, so About says when it fails; an automatic one fails
/// silently. Runs on a thread; inline in tests.
pub(super) fn start_update(w: &AppWindow, c: &mut Ctl, back_to: Option<String>, by_hand: bool) {
    let Some(src) = c.env.hooks.updates.clone() else {
        return;
    };
    // Going back is the user's click: its failure is shown like a "Check now".
    let by_hand = by_hand || back_to.is_some();
    let now = std::time::SystemTime::now();
    let begun = if by_hand {
        c.updater.begin_by_hand(now)
    } else {
        c.updater.begin(now)
    };
    if !begun {
        push_update(w, c);
        return;
    }
    let generation = c.updater.generation();
    if back_to.is_some() {
        // Going back from this version: its release stays on the feed, and the next check would
        // bring it straight back. The rolled-back copy remembers (`guard::skip_in`) until a
        // newer release appears.
        updater::guard::set_skip_in(&c.env.paths.data_dir, env!("CARGO_PKG_VERSION"));
    }
    push_update(w, c);
    let beta = c.local.general.beta_updates;
    let known = known_versions(c);
    let run = move |send: &dyn Fn(Event)| match &back_to {
        Some(v) => updater::run_rollback(src.clone(), v, send),
        None => updater::run_cycle(src.clone(), beta, &known, send),
    };
    if c.env.background {
        let weak = w.as_weak();
        std::thread::spawn(move || {
            run(&|e: Event| {
                let _ = weak.upgrade_in_event_loop(move |w| {
                    if let Some(shared) = ctl() {
                        update_event_for(&w, &mut shared.borrow_mut(), generation, e);
                    }
                });
            })
        });
    } else {
        let events = RefCell::new(vec![]);
        run(&|e: Event| events.borrow_mut().push(e));
        for e in events.into_inner() {
            update_event_for(w, c, generation, e);
        }
    }
}

/// One step of update run `generation`; a step of an earlier run is dropped.
fn update_event_for(w: &AppWindow, c: &mut Ctl, generation: u64, e: Event) {
    let was_ready = c.updater.ready().is_some();
    let newer_than_skip = match &e {
        Event::Checked(Ok(Some(f))) if !f.downgrade => Some(f.version.clone()),
        _ => None,
    };
    if !c.updater.event_for(generation, e) {
        return;
    }
    // A release newer than the one gone back from is out: it is wanted again from here on.
    if let (Some(v), Some(skip)) = (
        newer_than_skip,
        updater::guard::skip_in(&c.env.paths.data_dir),
    ) && updater::is_newer(&v, &skip)
    {
        updater::guard::clear_skip_in(&c.env.paths.data_dir);
    }
    if !was_ready && c.updater.ready().is_some_and(|f| f.downgrade) {
        // The user asked to go back: install the older version now.
        restart_to_update(w, c);
        return;
    }
    push_update(w, c);
    if c.env.background
        && let Some(f) = c.updater.ready().filter(|f| !f.downgrade)
    {
        notify_ready_once(&f.version);
    }
}

/// The version a desktop notification said was ready: once per version and run.
static NOTIFIED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// A tray-resident copy may never be looked at, and an update applies only at a restart: one
/// desktop notification per downloaded version says it is waiting. (The top bar chip and
/// About say it too, but only to someone who has the window open.)
fn notify_ready_once(version: &str) {
    {
        let mut last = NOTIFIED.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_deref() == Some(version) {
            return;
        }
        *last = Some(version.to_string());
    }
    let summary = format!("IronTeams {version} is ready");
    std::thread::spawn(move || {
        let shown = notify_rust::Notification::new()
            .appname("IronTeams")
            .summary(&summary)
            .body("Restart IronTeams to update. It also installs when you quit.")
            .icon("software-update-available")
            .show();
        if let Err(e) = shown {
            tracing::debug!(error = %e, "could not show the update notice");
        }
    });
}

/// "Restart to update": the updater waits for IronTeams to quit, installs the update and starts
/// it again. When it cannot start, this version keeps running.
pub(super) fn restart_to_update(w: &AppWindow, c: &mut Ctl) {
    let Some(src) = c.env.hooks.updates.clone() else {
        return;
    };
    let Some(found) = c.updater.take_for_apply() else {
        return;
    };
    match src.apply_on_exit(&found, true) {
        Ok(()) => (c.env.hooks.quit)(),
        Err(e) => {
            c.updater.apply_failed(&e);
            // The failure is shown like a failed download.
            c.update_dl_since = Some(Instant::now());
            push_update(w, c);
        }
    }
}

/// On quit (`main`, after the event loop): a downloaded update is installed once the process
/// has exited. Nothing when no update is ready or it was already handed over.
pub fn apply_update_on_quit() {
    let Some(shared) = ctl() else { return };
    let mut c = shared.borrow_mut();
    let Some(src) = c.env.hooks.updates.clone() else {
        return;
    };
    if let Some(found) = c.updater.take_for_apply()
        && let Err(e) = src.apply_on_exit(&found, false)
    {
        c.updater.apply_failed(&e);
    }
}

/// Starts a run as "Check now" would, without running it, for the tests that then report its
/// steps one by one.
#[cfg(test)]
pub fn begin_update_by_hand(w: &AppWindow) {
    if let Some(shared) = ctl() {
        let mut c = shared.borrow_mut();
        c.updater.begin_by_hand(std::time::SystemTime::now());
        push_update(w, &mut c);
    }
}

/// Reports one updater step as the background thread would, for the tests that need to stop
/// halfway through a download (the fake source runs inline and ends in Ready or Failed).
#[cfg(test)]
pub fn report_update_event(w: &AppWindow, e: Event) {
    if let Some(shared) = ctl() {
        let mut c = shared.borrow_mut();
        let generation = c.updater.generation();
        update_event_for(w, &mut c, generation, e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updater::progress::Transfer;
    use crate::updater::{Failure, Trouble};

    #[test]
    fn sizes_read_like_a_file_manager() {
        assert_eq!(size_text(88_474_534), "88 MB");
        assert_eq!(size_text(64_000_000), "64 MB");
        assert_eq!(size_text(8_500_000), "8.5 MB");
        assert_eq!(size_text(1_200_000), "1.2 MB");
        assert_eq!(size_text(750_000), "750 KB");
        assert_eq!(size_text(0), "0 KB");
    }

    #[test]
    fn every_phase_has_its_line_and_a_quiet_failure_has_none() {
        let t = Transfer::default();
        assert_eq!(update_state(&Phase::Checking, false), "checking");
        assert_eq!(update_state(&Phase::UpToDate, false), "up-to-date");
        assert_eq!(update_state(&Phase::Downloading(t), false), "downloading");
        assert_eq!(update_state(&Phase::WaitingForNetwork(t), false), "waiting");
        assert_eq!(update_state(&Phase::Verifying, false), "verifying");
        assert_eq!(update_state(&Phase::Ready("9.1.0".into()), false), "ready");
        assert_eq!(update_state(&Phase::Failed, true), "failed");
        assert_eq!(update_state(&Phase::Failed, false), "", "log only");
        assert_eq!(update_state(&Phase::Idle, false), "");
    }

    #[test]
    fn each_failure_has_its_own_sentence() {
        let d = |t| update_error(Some(&Failure::Download(t)));
        assert_eq!(d(Trouble::Network), "network");
        assert_eq!(d(Trouble::Damaged), "damaged");
        assert_eq!(d(Trouble::NoSpace), "space");
        assert_eq!(d(Trouble::Disk), "disk");
        assert_eq!(d(Trouble::Other("x".into())), "other");
        assert_eq!(update_error(Some(&Failure::Check)), "check");
        assert_eq!(update_error(Some(&Failure::Apply)), "apply");
        assert_eq!(update_error(None), "");
    }
}
