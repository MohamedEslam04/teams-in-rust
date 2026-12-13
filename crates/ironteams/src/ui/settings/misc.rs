use super::*;

/// The name of a sound file as the page shows it (`""` for none).
pub(super) fn file_label(path: Option<&str>) -> String {
    path.and_then(|p| std::path::Path::new(p).file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Which sound a file picker is for.
#[derive(Clone, Copy)]
pub(super) enum SoundFor {
    Message,
    Ringtone,
}

/// Asks for a sound file and, when it can be played, makes it the Custom sound of `which`. In the
/// app the dialog and the check run on a thread of its own: the dialog waits for the user and the
/// check reads and decodes up to 25 MB, and the window would stop drawing meanwhile (issue #287).
pub(super) fn choose_sound_file(shared: &Shared, w: &AppWindow, which: SoundFor) {
    let (pick, background) = {
        let c = shared.borrow();
        (c.env.hooks.pick_sound_file.clone(), c.env.background)
    };
    if !background {
        use_sound_file(shared, w, which, pick_checked(pick.as_ref()));
        return;
    }
    let weak = w.as_weak();
    std::thread::spawn(move || {
        let picked = pick_checked(pick.as_ref());
        let _ = weak.upgrade_in_event_loop(move |w| {
            if let Some(shared) = ctl() {
                use_sound_file(&shared, &w, which, picked);
            }
        });
    });
}

/// The file picked (`None`: cancelled), or why it can't be used as a sound.
type Picked = Option<Result<std::path::PathBuf, String>>;

fn pick_checked(pick: &dyn Fn() -> Option<std::path::PathBuf>) -> Picked {
    let path = pick()?;
    Some(sounds::check_file(&path).map(|()| path))
}

fn use_sound_file(shared: &Shared, w: &AppWindow, which: SoundFor, picked: Picked) {
    let path = match picked {
        None => return,
        Some(Err(why)) => {
            notice(w, format!("That file can't be used as a sound: {why}"));
            return;
        }
        Some(Ok(path)) => path,
    };
    let file = path.to_string_lossy().into_owned();
    let mut c = shared.borrow_mut();
    let r = match which {
        SoundFor::Ringtone => {
            c.local.calls.ringtone = RingtoneChoice::Custom;
            c.local.calls.ringtone_file = Some(file);
            c.local.save_calls()
        }
        SoundFor::Message => {
            c.local.sounds.message = RingtoneChoice::Custom;
            c.local.sounds.message_file = Some(file);
            c.local.save_sounds()
        }
    };
    push_local(w, &c);
    saved(w, r);
}

pub(super) fn notice(w: &AppWindow, text: impl Into<SharedString>) {
    w.global::<SettingsStore>().set_notice(text.into());
}

/// A refusal shown under one box of the page (`key`; "" clears it), not at the page's bottom.
pub(super) fn field_error(w: &AppWindow, key: &str, text: impl Into<SharedString>) {
    let g = w.global::<SettingsStore>();
    g.set_field_error_key(key.into());
    g.set_field_error(text.into());
}

/// Records a Teams write that IronTeams only plans, and shows it.
/// Sends a Teams settings change through the engine (allowed on the user's own account since
/// 2026-11-19); without an engine (tests, the window alone) it stays a dry run.
pub(super) fn write_or_plan(
    w: &AppWindow,
    c: &mut Ctl,
    req: teams_proto::user_settings::PlannedRequest,
) {
    let Some(tx) = c.tx.clone() else {
        dry_run(w, c, req);
        return;
    };
    tracing::info!(request = %st::dry_run_text(&req).lines().next().unwrap_or_default(), "settings: sending to Teams");
    let _ = tx.send(Cmd::Settings(SettingsCmd::Apply(req)));
    notice(w, "Saving to Teams…");
}

pub(super) fn dry_run(w: &AppWindow, c: &mut Ctl, req: teams_proto::user_settings::PlannedRequest) {
    let text = st::dry_run_text(&req);
    tracing::info!(request = %text, "settings: dry run, not sent to Teams");
    let first = text.lines().next().unwrap_or_default().to_string();
    c.dry_runs.insert(0, text);
    c.dry_runs.truncate(5);
    let g = w.global::<SettingsStore>();
    g.set_dry_runs(model(c.dry_runs.iter().map(s).collect()));
    notice(
        w,
        format!("Dry run: Teams was not changed. IronTeams would send {first}"),
    );
    // Teams still has the old value: show it again.
    push_server(w, c);
}

pub(super) fn saved(w: &AppWindow, r: anyhow::Result<()>) {
    match r {
        Ok(()) => notice(w, "Saved."),
        Err(e) => notice(w, format!("Could not save: {e}")),
    }
}

pub(super) fn request_load(c: &mut Ctl, force: bool) {
    let Some(tx) = &c.tx else { return };
    let stale = c
        .last_load
        .is_none_or(|t| t.elapsed() > Duration::from_secs(60));
    if force || stale {
        c.last_load = Some(Instant::now());
        let _ = tx.send(Cmd::Settings(SettingsCmd::Load));
    }
}

pub(super) fn list_devices(w: &AppWindow, shared: &Shared) {
    let mut c = shared.borrow_mut();
    if c.lists.is_some() || c.listing {
        return;
    }
    let enumerate = c.env.hooks.enumerate.clone();
    if c.env.background {
        c.listing = true;
        push_devices(w, &c);
        let weak = w.as_weak();
        std::thread::spawn(move || {
            let lists = enumerate();
            let _ = weak.upgrade_in_event_loop(move |w| {
                if let Some(shared) = ctl() {
                    let mut c = shared.borrow_mut();
                    c.listing = false;
                    c.lists = Some(lists);
                    push_devices(&w, &c);
                }
            });
        });
    } else {
        c.lists = Some(enumerate());
        push_devices(w, &c);
    }
}

/// The speaker level bar's meter for the test sound: hands the window the loudest sample heard
/// at most every 50 ms (it runs on the audio thread, which must not post every buffer).
pub(super) fn speaker_meter(weak: slint::Weak<AppWindow>) -> SpeakerMeter {
    let mut last: Option<Instant> = None;
    let mut loudest = 0.0f32;
    Box::new(move |peak| {
        loudest = loudest.max(peak);
        if last.is_some_and(|t| t.elapsed() < Duration::from_millis(50)) {
            return;
        }
        last = Some(Instant::now());
        let level = std::mem::take(&mut loudest);
        let _ = weak.upgrade_in_event_loop(move |w| {
            let g = w.global::<SettingsStore>();
            if g.get_speaker_testing() {
                g.set_speaker_level(level);
            }
        });
    })
}

pub(super) fn stop_mic(w: &AppWindow, c: &mut Ctl) {
    c.mic = None;
    c.mic_probe.stop();
    let g = w.global::<SettingsStore>();
    g.set_mic_testing(false);
    g.set_mic_level(0.0);
}

/// Starts the microphone test. The microphone is opened by the meter's worker thread (the sound
/// server can be slow to answer); the timer only collects what it has read, and reports a
/// microphone that could not be opened.
pub(super) fn start_mic(w: &AppWindow, c: &mut Ctl) {
    let input = c.local.devices.microphone.clone();
    let weak = w.as_weak();
    let started = Instant::now();
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(50),
        move || {
            let Some(w) = weak.upgrade() else { return };
            let Some(shared) = ctl() else { return };
            let mut c = shared.borrow_mut();
            if started.elapsed() > Duration::from_secs(15) {
                stop_mic(&w, &mut c);
                return;
            }
            let open = c.env.hooks.mic_level.clone();
            let reading = c.mic_probe.poll(input.as_deref(), move |m| open(m));
            if let Some(e) = reading.failed {
                stop_mic(&w, &mut c);
                notice(&w, format!("Could not open the microphone: {e}"));
            } else if let Some(level) = reading.level {
                w.global::<SettingsStore>().set_mic_level(level);
            }
        },
    );
    c.mic = Some(timer);
    w.global::<SettingsStore>().set_mic_testing(true);
    notice(w, "Speak: the bar shows what the microphone hears.");
}

pub(super) fn with_server_note(c: &Ctl) -> Option<(String, NotificationSettings)> {
    let d = c.server.as_ref()?;
    Some((d.chat_service.clone(), d.notifications.clone()?))
}

/// [`remove_account_cache`] on a thread of its own in the app: the folders can hold thousands of
/// cached pictures and files, and the window would stop drawing meanwhile (issue #287). Inline
/// without `env.background` (tests). Nothing on the page waits for it: the removal is already
/// shown.
pub(super) fn remove_account_cache_soon(c: &Ctl, removed: session::Account) {
    let paths = c.env.paths.clone();
    if !c.env.background {
        remove_account_cache(&paths, &removed);
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("ironteams-remove-account".into())
        .spawn(move || {
            let started = Instant::now();
            remove_account_cache(&paths, &removed);
            tracing::info!(
                ms = started.elapsed().as_millis() as u64,
                "settings: the removed account's files are deleted"
            );
        });
    if let Err(err) = spawned {
        tracing::warn!(%err, "settings: the removed account's files were not deleted");
    }
}

/// Deletes the cache folders of a removed account (`cache/accounts/<label>` and one per guest
/// organisation), its transcripts files, and its message cache, each unless the account that is
/// active afterwards uses the same file (removing the only account leaves a fresh `default`).
pub(super) fn remove_account_cache(paths: &session::Paths, removed: &session::Account) {
    crate::fresh_sign_in::forget_personal_profile(&paths.data_dir, &removed.label);
    let now = paths.load_config().ok();
    let active = now.as_ref().map(|c| c.active_token_key());
    crate::backend::remove_account_dirs(&paths.cache_dir, &removed.label, active.as_deref());
    let transcripts = now.as_ref().map(|c| c.transcripts_file_name());
    crate::backend::remove_account_transcripts(
        &paths.data_dir,
        &removed.label,
        transcripts.as_deref(),
    );
    let gone = session::Config {
        account: removed.label.clone(),
        tenant: removed.tenant.clone(),
        accounts: vec![removed.clone()],
        ..Default::default()
    };
    let file = paths.db_path_for(&gone);
    if paths
        .load_config()
        .is_ok_and(|now| paths.db_path_for(&now) == file)
    {
        return;
    }
    for suffix in ["", "-wal", "-shm"] {
        let mut name = file.clone().into_os_string();
        name.push(suffix);
        let _ = std::fs::remove_file(name);
    }
}

/// The Storage page's name for a media cache limit in MB (`None`: no limit).
pub(super) fn limit_slug(mb: Option<u32>) -> String {
    mb.map_or_else(|| "none".to_string(), |mb| mb.to_string())
}

/// The limit a Storage choice names: `Some(None)` is "No limit", `None` is not a limit at all.
pub(super) fn limit_from_slug(slug: &str) -> Option<Option<u32>> {
    match slug {
        "none" => Some(None),
        mb => mb.parse().ok().map(Some),
    }
}

/// The Storage page opened: shows the saved limit and asks the engine for the sizes.
pub(super) fn open_storage(w: &AppWindow, shared: &Shared) {
    let c = shared.borrow();
    let g = w.global::<SettingsStore>();
    g.set_confirm_clear_all(false);
    g.set_storage_loaded(false);
    if let Some(cfg) = config(&c) {
        g.set_media_cache_limit(s(limit_slug(cfg.media_cache_mb)));
    }
    if let Some(tx) = &c.tx {
        let _ = tx.send(Cmd::Settings(SettingsCmd::LoadStorage));
    }
}

/// The Speech to text page opened: says it is checking and asks the engine for the state.
pub(super) fn open_speech(w: &AppWindow, shared: &Shared) {
    let c = shared.borrow();
    let g = w.global::<SettingsStore>();
    if let Some(tx) = &c.tx {
        g.set_speech_status(s("Checking this computer…"));
        g.set_speech_detail(s(""));
        let _ = tx.send(Cmd::Speech(crate::backend::SpeechCmd::LoadStatus));
    } else {
        g.set_speech_status(s("Sign in to set up speech to text."));
    }
}

pub(super) fn license_done(w: &AppWindow, r: Result<(), String>) {
    match r {
        Ok(()) => {
            notice(w, "License refreshed. Restarting IronTeams…");
            if let Some(shared) = ctl() {
                (shared.borrow().env.hooks.restart)();
            }
        }
        Err(e) => notice(w, format!("Could not refresh the license: {e}")),
    }
}

pub(super) fn report_done(w: &AppWindow, r: Result<String, String>) {
    match r {
        Ok(p) => {
            notice(w, format!("Saved the report to {p}. Nothing was uploaded."));
            w.global::<SettingsStore>().set_last_report(p.into());
        }
        Err(e) => notice(w, format!("Could not write the report: {e}")),
    }
}

pub(super) fn signed_out(w: &AppWindow, r: session::Result<()>) {
    match r {
        Ok(()) => {
            tracing::info!("signed out");
            if let Some(shared) = ctl() {
                (shared.borrow().env.hooks.signed_out)();
            }
        }
        Err(e) => {
            let g = w.global::<SettingsStore>();
            g.set_profile_open(true);
            notice(w, format!("Could not sign out: {e}"));
        }
    }
}
