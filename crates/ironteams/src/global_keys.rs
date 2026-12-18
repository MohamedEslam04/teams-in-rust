//! Global shortcuts in the app: keys that work while another app is in front (Settings >
//! Shortcuts > Global shortcuts, docs/designs/global-shortcuts.md). The `hotkeys` crate holds the
//! rules, the defaults (Ctrl+Alt+Shift with M, O, A, D, T) and the backends; this module picks the
//! backend for the desktop, keeps the choices in `global-shortcuts.json`, shows them through
//! `GlobalKeyStore` and runs a press on the UI thread:
//!
//! * The press is read against the call state (`CallStore`, `DirectCallStore`) by
//!   `hotkeys::dispatch`, and runs the same commands the window's own buttons and keys do:
//!   `CallStore` "mute" and "camera", `DirectCallStore` "accept-audio" and "decline", and the
//!   tray's Open for the window.
//! * Each press shows a short notice ("Microphone off", "No call"): a desktop notification, since
//!   IronTeams is probably not in front, and the window's banner.
//! * One IronTeams process per machine holds the keys: the first one to take the lock file
//!   `global-shortcuts.lock` in the config folder. The others say so in Settings and try again
//!   every minute (the holder may have quit).
//!
//! Everything here runs on the UI thread; the backends hand presses over with
//! `slint::invoke_from_event_loop`.

use crate::{AppWindow, CallStore, DirectCallStore, GlobalKeyItem, GlobalKeyStore};
use appearance::GlobalShortcutPrefs;
use hotkeys::native::Native;
use hotkeys::{
    Action, Bindings, CallView, Combo, Command, Notice, Os, Reject, Ring, Route, Status,
};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The lock file that says which IronTeams process holds the keys.
const LOCK_FILE: &str = "global-shortcuts.lock";
/// How often a process without the lock tries again.
const LOCK_RETRY: Duration = Duration::from_secs(60);
/// A row that waits for new keys gives them back after this long at most (the page was left
/// mid-wait, for example).
const SUSPEND_AT_MOST: Duration = Duration::from_secs(30);
/// How long the window's banner shows a notice.
const NOTICE_FOR: Duration = Duration::from_secs(3);

enum Backend {
    Off,
    Native(Native),
    #[cfg(target_os = "linux")]
    Portal(hotkeys::portal::Control),
}

enum Lock {
    /// Not tried yet.
    Untried,
    /// This process holds the keys (the file stays open for the process' life).
    Held(#[allow(dead_code)] Option<File>),
    /// Another IronTeams process holds them.
    Elsewhere,
}

struct State {
    window: slint::Weak<AppWindow>,
    route: Route,
    os: Os,
    /// "native", "portal" or "none" (GlobalKeyStore.mode).
    mode: &'static str,
    /// The switch as the user set it; `None` until they do.
    chosen: Option<bool>,
    enabled: bool,
    bindings: Bindings,
    /// What became of each key; empty while nothing is registered.
    statuses: Vec<(Action, Status)>,
    /// GlobalKeyStore.note.
    note: &'static str,
    can_configure: bool,
    /// A Settings row waits for new keys: the native keys are let go meanwhile.
    suspended: bool,
    file: Option<PathBuf>,
    dir: Option<PathBuf>,
    lock: Lock,
    backend: Backend,
    /// Counts every start, so the events of a portal session that was stopped are ignored.
    generation: u64,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    rt: Option<tokio::runtime::Handle>,
    retry: slint::Timer,
    resume: slint::Timer,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

fn window() -> Option<AppWindow> {
    STATE.with(|s| s.borrow().as_ref()?.window.upgrade())
}

/// Every chord IronTeams' window uses now: a global shortcut on one would take it from the window.
pub fn window_combos() -> Vec<Combo> {
    crate::shortcut_keys::window_chords()
        .iter()
        .filter_map(|c| Combo::parse(c))
        .collect()
}

/// The key's name for `hotkeys::combo::from_event`: Slint's F1 to F12 are private characters.
fn key_name(key: &str) -> String {
    use slint::platform::Key;
    const F: [Key; 12] = [
        Key::F1,
        Key::F2,
        Key::F3,
        Key::F4,
        Key::F5,
        Key::F6,
        Key::F7,
        Key::F8,
        Key::F9,
        Key::F10,
        Key::F11,
        Key::F12,
    ];
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.next())
        && let Some(i) = F.iter().position(|k| char::from(*k) == c)
    {
        return format!("F{}", i + 1);
    }
    key.to_owned()
}

/// Starts the global shortcuts for this window: the desktop's backend, the saved choices from the
/// config folder, the Settings section.
pub fn install(window: &AppWindow, rt: tokio::runtime::Handle) {
    let route = hotkeys::current_route();
    tracing::info!(?route, "global shortcuts: route");
    install_in(window, appearance::config_dir().ok(), Some(rt), route);
}

/// [`install`] with the folder and route given.
pub fn install_in(
    window: &AppWindow,
    dir: Option<PathBuf>,
    rt: Option<tokio::runtime::Handle>,
    route: Route,
) {
    let file = dir
        .as_ref()
        .map(|d| d.join(appearance::shortcuts::GLOBAL_FILE_NAME));
    let prefs = file
        .as_deref()
        .map(GlobalShortcutPrefs::load_from)
        .unwrap_or_default();
    let os = Os::current();
    let state = State {
        window: window.as_weak(),
        route,
        os,
        mode: match route {
            Route::Native => "native",
            Route::Portal { .. } => "portal",
            Route::None => "none",
        },
        chosen: prefs.enabled,
        enabled: prefs
            .enabled
            .unwrap_or_else(|| hotkeys::on_by_default(route)),
        bindings: Bindings::from_saved(&prefs.bindings, &window_combos(), os),
        statuses: Vec::new(),
        note: "",
        can_configure: false,
        suspended: false,
        file,
        dir,
        lock: Lock::Untried,
        backend: Backend::Off,
        generation: 0,
        rt,
        retry: slint::Timer::default(),
        resume: slint::Timer::default(),
    };
    STATE.with(|s| *s.borrow_mut() = Some(state));
    wire(window);
    start();
}

fn wire(window: &AppWindow) {
    let store = window.global::<GlobalKeyStore>();
    store.on_set_enabled(|on| {
        with(|st| {
            st.chosen = Some(on);
            st.enabled = on;
        });
        save();
        start();
    });
    store.on_rebind(
        |id: SharedString, key: SharedString, ctrl: bool, alt: bool, shift: bool, meta: bool| {
            rebind(&id, &key, (ctrl, alt, shift, meta)).into()
        },
    );
    store.on_reset(|id: SharedString| {
        if let Some(a) = Action::from_id(&id) {
            with(|st| st.bindings.reset(a));
            save();
            resume();
        }
    });
    store.on_reset_all(|| {
        with(|st| st.bindings.reset_all());
        save();
        resume();
    });
    store.on_suspend(|on| {
        if on {
            suspend();
        } else {
            resume();
        }
    });
    store.on_configure(|| {
        #[cfg(target_os = "linux")]
        with(|st| {
            if let Backend::Portal(control) = &st.backend {
                control.configure();
            }
        });
    });
}

/// A key press from a Settings row: "" when it was taken, else the reason (see
/// `GlobalKeyStore.rebind`).
fn rebind(id: &str, key: &str, (ctrl, alt, shift, meta): (bool, bool, bool, bool)) -> &'static str {
    if crate::shortcut_keys::is_modifier(key) {
        return "wait";
    }
    let Some(action) = Action::from_id(id) else {
        return "unsupported";
    };
    let in_app = window_combos();
    let result = with(|st| {
        let combo = hotkeys::combo::from_event(&key_name(key), ctrl, alt, shift, meta, st.os)?;
        st.bindings.rebind(action, combo, &in_app, st.os)
    });
    match result {
        Some(Ok(())) => {
            save();
            resume();
            ""
        }
        Some(Err(reject)) => {
            if let Reject::Taken(other) = reject
                && let Some(w) = window()
            {
                w.global::<GlobalKeyStore>().set_conflict(other.id().into());
            }
            reject.code()
        }
        None => "unsupported",
    }
}

/// Saves the switch (once the user set it) and the keys that differ from the defaults.
fn save() {
    let Some((path, prefs)) = with(|st| {
        let prefs = GlobalShortcutPrefs {
            enabled: st.chosen,
            bindings: st.bindings.overrides(),
        };
        st.file.clone().map(|p| (p, prefs))
    })
    .flatten() else {
        return;
    };
    if let Err(e) = prefs.save_to(&path) {
        tracing::warn!(%e, "global shortcuts: could not save");
    }
}

/// Takes the lock that makes this process the holder of the keys.
fn take_lock(dir: Option<&Path>) -> Lock {
    let Some(dir) = dir else {
        return Lock::Held(None);
    };
    let _ = std::fs::create_dir_all(dir);
    let file = match OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK_FILE))
    {
        Ok(f) => f,
        Err(e) => {
            // Better two windows competing for the keys than none having them.
            tracing::warn!(%e, "global shortcuts: no lock file, taking the keys anyway");
            return Lock::Held(None);
        }
    };
    match file.try_lock() {
        Ok(()) => Lock::Held(Some(file)),
        Err(TryLockError::WouldBlock) => Lock::Elsewhere,
        Err(TryLockError::Error(e)) => {
            tracing::warn!(%e, "global shortcuts: the lock file cannot be locked, taking the keys anyway");
            Lock::Held(None)
        }
    }
}

/// Stops whatever runs and starts again from the state: the switch, the lock, the route.
fn start() {
    let go = with(|st| {
        st.generation += 1;
        st.backend = Backend::Off;
        st.statuses.clear();
        st.note = "";
        st.can_configure = false;
        st.suspended = false;
        st.resume.stop();
        if !st.enabled || st.route == Route::None {
            return None;
        }
        if matches!(st.lock, Lock::Untried | Lock::Elsewhere) {
            st.lock = take_lock(st.dir.as_deref());
        }
        if matches!(st.lock, Lock::Elsewhere) {
            st.note = "other-window";
            tracing::info!("global shortcuts: another IronTeams window holds the keys");
            if !st.retry.running() {
                st.retry
                    .start(slint::TimerMode::Repeated, LOCK_RETRY, retry_lock);
            }
            return None;
        }
        st.retry.stop();
        Some(st.route)
    })
    .flatten();
    match go {
        Some(Route::Native) => start_native(false),
        Some(Route::Portal { x11_fallback }) => start_portal(x11_fallback),
        _ => {}
    }
    push();
}

fn retry_lock() {
    let free = with(|st| {
        st.lock = take_lock(st.dir.as_deref());
        matches!(st.lock, Lock::Held(_))
    });
    if free == Some(true) {
        tracing::info!("global shortcuts: the keys are free, taking them");
        start();
    }
}

#[cfg(test)]
thread_local! {
    /// UI tests: native mode without grabbing anything (CI has no display to grab from).
    static TEST_NO_BACKEND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// UI tests: the native route shows its rows without registering keys.
#[cfg(test)]
pub(crate) fn set_test_no_backend(on: bool) {
    TEST_NO_BACKEND.with(|c| c.set(on));
}

/// IronTeams grabs the keys itself; `x11_only`: the portal was missing on Wayland.
fn start_native(x11_only: bool) {
    #[cfg(test)]
    if TEST_NO_BACKEND.with(|c| c.get()) {
        with(|st| {
            st.mode = "native";
            st.note = if x11_only { "x11-only" } else { "" };
        });
        return;
    }
    let sink = |a: Action| {
        let _ = slint::invoke_from_event_loop(move || pressed(a));
    };
    let native = Native::new(sink);
    with(|st| match native {
        Ok(mut n) => {
            st.mode = "native";
            st.note = if x11_only { "x11-only" } else { "" };
            register(st, &mut n);
            st.backend = Backend::Native(n);
        }
        Err(e) => {
            tracing::warn!(%e, "global shortcuts: cannot listen for keys");
            st.mode = if st.os == Os::Linux { "none" } else { "native" };
            st.note = if st.os == Os::Linux { "" } else { "failed" };
        }
    });
}

/// Registers every key on `n` and logs what became of each.
fn register(st: &mut State, n: &mut Native) {
    let keys: Vec<(Action, Combo)> = Action::ALL
        .into_iter()
        .map(|a| (a, st.bindings.get(a)))
        .collect();
    st.statuses = n.apply(&keys, st.os);
    for (a, s) in &st.statuses {
        tracing::info!(action = a.id(), status = ?s, "global shortcuts: registered");
    }
}

#[cfg(target_os = "linux")]
fn start_portal(x11_fallback: bool) {
    let Some(w) = window() else { return };
    let labels = w.global::<GlobalKeyStore>();
    let wanted = with(|st| {
        Action::ALL
            .into_iter()
            .map(|a| hotkeys::portal::Wanted {
                action: a,
                description: labels.invoke_label(a.id().into()).to_string(),
                preferred: st.bindings.get(a),
            })
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    let started = with(|st| {
        let rt = st.rt.clone()?;
        let generation = st.generation;
        st.mode = "portal";
        st.note = "waiting";
        let control =
            hotkeys::portal::start(&rt, Some(tray::APP_ID.to_owned()), wanted, move |ev| {
                let _ = slint::invoke_from_event_loop(move || {
                    portal_event(generation, x11_fallback, ev)
                });
            });
        st.backend = Backend::Portal(control);
        Some(())
    })
    .flatten();
    if started.is_none() {
        // No runtime (a test): as if the desktop had no portal.
        portal_event(
            with(|st| st.generation).unwrap_or_default(),
            x11_fallback,
            hotkeys::portal::Event::Unavailable("no runtime".into()),
        );
    }
}

#[cfg(not(target_os = "linux"))]
fn start_portal(_x11_fallback: bool) {}

#[cfg(target_os = "linux")]
fn portal_event(generation: u64, x11_fallback: bool, ev: hotkeys::portal::Event) {
    use hotkeys::portal::Event;
    if with(|st| st.generation) != Some(generation) {
        return;
    }
    if let Event::Pressed(a) = ev {
        pressed(a);
        return;
    }
    let fallback = with(|st| match ev {
        Event::Unavailable(reason) => {
            tracing::info!(%reason, x11_fallback, "global shortcuts: no GlobalShortcuts portal");
            st.backend = Backend::Off;
            st.note = "";
            if !x11_fallback {
                st.mode = "none";
            }
            x11_fallback
        }
        Event::Bound {
            statuses,
            configurable,
        } => {
            for (a, s) in &statuses {
                tracing::info!(action = a.id(), status = ?s, "global shortcuts: the desktop's key");
            }
            st.statuses = statuses;
            st.can_configure = configurable;
            st.note = "";
            false
        }
        Event::Denied => {
            tracing::info!("global shortcuts: not confirmed in the desktop's dialog");
            st.backend = Backend::Off;
            st.note = "denied";
            false
        }
        Event::Failed(reason) => {
            tracing::warn!(%reason, "global shortcuts: the portal session failed");
            st.backend = Backend::Off;
            st.statuses.clear();
            st.note = "failed";
            false
        }
        Event::Pressed(_) => false,
    });
    if fallback == Some(true) {
        start_native(true);
    }
    push();
}

/// Lets go of the native keys while a Settings row waits for new ones.
fn suspend() {
    with(|st| {
        if let Backend::Native(n) = &mut st.backend {
            n.clear();
            st.suspended = true;
            st.resume
                .start(slint::TimerMode::SingleShot, SUSPEND_AT_MOST, resume);
        }
    });
}

/// Registers the native keys again (after a wait, a change or a reset), and shows the result.
fn resume() {
    with(|st| {
        st.suspended = false;
        st.resume.stop();
        if let Backend::Native(mut n) = std::mem::replace(&mut st.backend, Backend::Off) {
            register(st, &mut n);
            st.backend = Backend::Native(n);
        }
    });
    push();
}

/// The call state the press is read against.
fn call_view(w: &AppWindow) -> CallView {
    let call = w.global::<CallStore>();
    let phase = call.get_phase();
    let direct = w.global::<DirectCallStore>();
    let ringing = direct.get_incoming_open() && direct.get_incoming_status().is_empty();
    CallView {
        in_call: matches!(
            phase.as_str(),
            "connecting" | "lobby" | "connected" | "reconnecting"
        ),
        muted: call.get_muted(),
        camera_on: call.get_camera(),
        camera_usable: call.get_can_camera(),
        ring: if !ringing {
            Ring::None
        } else if direct.get_incoming_waiting() || direct.get_incoming_elsewhere() {
            Ring::WhileInCall
        } else {
            Ring::Ringing
        },
    }
}

/// A global shortcut was pressed.
fn pressed(action: Action) {
    let Some(w) = window() else { return };
    if with(|st| st.suspended) == Some(true) {
        return;
    }
    let view = call_view(&w);
    let out = hotkeys::dispatch(action, view);
    tracing::info!(
        action = action.id(),
        in_call = view.in_call,
        ring = ?view.ring,
        command = ?out.command,
        notice = out.notice.map(Notice::code),
        "global shortcuts: pressed"
    );
    if let Some(c) = out.command {
        run(&w, c);
    }
    if let Some(n) = out.notice {
        notify(&w, n);
    }
}

fn run(w: &AppWindow, c: Command) {
    let call = |name: &str| {
        w.global::<CallStore>()
            .invoke_command(name.into(), SharedString::new())
    };
    let direct = |name: &str| {
        w.global::<DirectCallStore>()
            .invoke_command(name.into(), SharedString::new())
    };
    match c {
        Command::ToggleMute => call("mute"),
        Command::ToggleCamera => call("camera"),
        Command::AnswerAudio => direct("accept-audio"),
        Command::Decline => direct("decline"),
        Command::Raise => crate::tray_wiring::open(w),
    }
}

/// Shows the notice in the window's banner and as a short desktop notification.
fn notify(w: &AppWindow, n: Notice) {
    let text = w.global::<GlobalKeyStore>().invoke_notice(n.code().into());
    w.set_banner_browser_help(false);
    w.set_banner_action(SharedString::new());
    w.set_banner_info(true);
    w.set_banner(text.clone());
    let weak = w.as_weak();
    let shown = text.clone();
    slint::Timer::single_shot(NOTICE_FOR, move || {
        if let Some(w) = weak.upgrade()
            && w.get_banner() == shown
        {
            w.set_banner(SharedString::new());
        }
    });
    let body = text.to_string();
    std::thread::spawn(move || desktop_notice(&body));
}

/// The id of the last notice on Linux, so the next one replaces it instead of piling up.
#[cfg(target_os = "linux")]
static LAST_NOTICE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn desktop_notice(body: &str) {
    let mut n = notify_rust::Notification::new();
    n.appname("IronTeams")
        .summary("IronTeams")
        .body(body)
        .timeout(notify_rust::Timeout::Milliseconds(
            NOTICE_FOR.as_millis() as u32
        ));
    #[cfg(target_os = "linux")]
    {
        use std::sync::atomic::Ordering;
        let last = LAST_NOTICE.load(Ordering::Relaxed);
        if last != 0 {
            n.id(last);
        }
        match n.show() {
            Ok(h) => LAST_NOTICE.store(h.id(), Ordering::Relaxed),
            Err(e) => tracing::debug!(%e, "global shortcuts: no desktop notice"),
        }
    }
    #[cfg(not(target_os = "linux"))]
    if let Err(e) = n.show() {
        tracing::debug!(%e, "global shortcuts: no desktop notice");
    }
}

/// The problem word of a status for GlobalKeyStore (see `GlobalKeyItem.problem`).
fn problem(s: Option<&Status>) -> &'static str {
    match s {
        Some(Status::Taken) => "taken",
        Some(Status::NotBound) => "not-bound",
        Some(Status::Failed) => "failed",
        Some(Status::Active(_)) | None => "",
    }
}

/// Shows the state to the Settings section.
fn push() {
    let Some(w) = window() else { return };
    let Some((mode, enabled, note, can_configure, customized, items)) = with(|st| {
        let items: Vec<GlobalKeyItem> = Action::ALL
            .into_iter()
            .map(|a| {
                let status = st.statuses.iter().find(|(s, _)| *s == a).map(|(_, s)| s);
                let keys = match status {
                    Some(Status::Active(k)) => k.clone(),
                    // The portal shows only what the desktop gave.
                    _ if st.mode == "portal" => String::new(),
                    _ => st.bindings.get(a).display(st.os),
                };
                GlobalKeyItem {
                    id: a.id().into(),
                    keys: keys.into(),
                    default_keys: a.default_combo().display(st.os).into(),
                    custom: st.bindings.is_custom(a),
                    // A portal action without an answer yet is not a problem, only waiting.
                    problem: problem(status).into(),
                }
            })
            .collect();
        (
            st.mode,
            st.enabled,
            st.note,
            st.can_configure,
            st.bindings.customized(),
            items,
        )
    }) else {
        return;
    };
    let store = w.global::<GlobalKeyStore>();
    store.set_mode(mode.into());
    store.set_enabled(enabled);
    store.set_note(note.into());
    store.set_can_configure(can_configure);
    store.set_customized(customized);
    store.set_items(ModelRc::new(VecModel::from(items)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_leave_the_windows_keys_alone() {
        let in_app = window_combos();
        assert!(
            in_app.contains(&Combo::parse("Ctrl+Alt+Shift+C").unwrap()),
            "the window's reserved chords are read"
        );
        for a in Action::ALL {
            assert_eq!(
                hotkeys::combo::check(&a.default_combo(), &in_app, Os::current()),
                Ok(()),
                "{a:?}"
            );
        }
    }

    #[test]
    fn slint_function_keys_get_their_names() {
        use slint::platform::Key;
        assert_eq!(key_name(&char::from(Key::F1).to_string()), "F1");
        assert_eq!(key_name(&char::from(Key::F12).to_string()), "F12");
        assert_eq!(key_name("m"), "m");
        assert_eq!(key_name("Â"), "Â");
    }

    #[test]
    fn each_status_has_its_problem_word() {
        assert_eq!(problem(None), "");
        assert_eq!(
            problem(Some(&Status::Active("Ctrl+Alt+Shift+M".into()))),
            ""
        );
        assert_eq!(problem(Some(&Status::Taken)), "taken");
        assert_eq!(problem(Some(&Status::NotBound)), "not-bound");
        assert_eq!(problem(Some(&Status::Failed)), "failed");
    }
}
