//! Window state wiring (plan 9.10): restores the size, position, maximized flag, last open chat,
//! collapsed teams and the collapsed Quick views on start, and saves them again while the app
//! runs.
//!
//! The data side is `session::window_state::WindowState`. This module decides what to apply and
//! what to save (pure helpers, unit tested) and does the Slint side. Saving is debounced: one UI
//! timer ticks every [`SAVE_INTERVAL`], compares the window with the last saved state and writes
//! at most once per tick, plus a final write when the window closes and when the app quits.
//! Changes made on other threads (the team toggles) only edit the shared state; the UI timer
//! writes them. The file itself is written on a thread of its own ([`Writer`]): a save ends with
//! an fsync, which a busy disk can hold for seconds, and the UI thread must not wait for it
//! (issue #287). Only the quit waits, for the last state.

use crate::backend::Cmd;
use crate::{AppWindow, CallStore, QuickViewsStore};
use appearance::general::StartPage;
use session::window_state::WindowState;
use slint::{ComponentHandle, LogicalSize, Model, PhysicalPosition, Timer, TimerMode};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// At most one write per this interval.
pub const SAVE_INTERVAL: Duration = Duration::from_millis(500);
/// Prefix of the section id of a collapsed team in `collapsed_sections`.
const TEAM_PREFIX: &str = "team:";
/// The section id of the chat list's Quick views in `collapsed_sections`.
const QUICK_VIEWS: &str = "quick-views";
/// How often the restore of the last chat looks for it in the list, and for how many ticks after
/// sign-in it keeps looking.
const RESTORE_POLL: Duration = Duration::from_millis(300);
const RESTORE_TICKS: u32 = 100;

// ---------------------------------------------------------------------------------------------
// Pure decisions
// ---------------------------------------------------------------------------------------------

/// A rectangle in physical pixels (a window or a monitor).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// What to apply to the window before it is first shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestorePlan {
    /// Logical size.
    pub size: Option<(i32, i32)>,
    /// Physical position; `None` lets the window manager place the window.
    pub position: Option<(i32, i32)>,
    pub maximized: bool,
}

/// Decides what to apply from a loaded state. A state equal to the defaults means nothing was
/// saved yet, so the window keeps the size the UI asks for. A maximized window only gets
/// `maximized`; the saved size and position stay in the state as the geometry to go back to.
pub fn restore_plan(s: &WindowState) -> RestorePlan {
    if s.maximized {
        return RestorePlan {
            size: None,
            position: None,
            maximized: true,
        };
    }
    if *s == WindowState::default() {
        return RestorePlan {
            size: None,
            position: None,
            maximized: false,
        };
    }
    RestorePlan {
        size: Some((s.width, s.height)),
        position: s.x.zip(s.y),
        maximized: false,
    }
}

/// What the live window looks like right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Observed {
    /// Logical size.
    pub size: Option<(i32, i32)>,
    /// Physical position; `None` where the platform does not report one (Wayland).
    pub position: Option<(i32, i32)>,
    pub maximized: bool,
    /// The call is in immersive full screen: the window fills the monitor, so nothing of this
    /// observation is saved (it would persist the monitor size as the normal geometry).
    pub fullscreen: bool,
}

/// Folds what the window looks like into the state. While maximized the size and position are
/// not touched, so the restored geometry survives. Without a position (Wayland) the stored one is
/// left alone. While full screen nothing is saved at all.
pub fn apply_observed(s: &mut WindowState, o: &Observed) {
    if o.fullscreen {
        return;
    }
    s.set_maximized(o.maximized);
    if o.maximized {
        return;
    }
    if let Some((w, h)) = o.size {
        s.set_size(w, h);
    }
    if let Some((x, y)) = o.position {
        s.set_position(x, y);
    }
}

/// Whether a write is due: something changed and the last write is at least `min` ago.
pub fn should_write(dirty: bool, last_write: Option<Instant>, now: Instant, min: Duration) -> bool {
    dirty && last_write.is_none_or(|t| now.saturating_duration_since(t) >= min)
}

/// A window is reachable when its title bar (the top strip) overlaps a monitor by a usable
/// amount. Guards against a position saved on a monitor that is no longer there.
pub fn on_screen(win: Rect, monitors: &[Rect]) -> bool {
    const BAR_H: i32 = 40;
    const MIN_W: i32 = 120;
    const MIN_H: i32 = 20;
    let bar = Rect {
        h: win.h.min(BAR_H),
        ..win
    };
    monitors.iter().any(|m| {
        let w = (bar.x + bar.w).min(m.x + m.w) - bar.x.max(m.x);
        let h = (bar.y + bar.h).min(m.y + m.h) - bar.y.max(m.y);
        w >= MIN_W.min(win.w) && h >= MIN_H.min(bar.h)
    })
}

/// Where to move an unreachable window: a little inside the first monitor.
pub fn fallback_position(monitors: &[Rect]) -> Option<(i32, i32)> {
    monitors.first().map(|m| (m.x + 40, m.y + 40))
}

/// What to do to open the remembered chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreTarget {
    Chat(String),
    /// A channel needs its title to open.
    Channel(String, String),
}

/// An entry of the sidebar: a chat or a channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListEntry {
    pub id: String,
    pub title: String,
    pub channel: bool,
}

/// The command that reopens `id`, or `None` when the list does not have it.
pub fn restore_target(id: &str, list: &[ListEntry]) -> Option<RestoreTarget> {
    let e = list.iter().find(|e| e.id == id)?;
    Some(if e.channel {
        RestoreTarget::Channel(e.id.clone(), e.title.clone())
    } else {
        RestoreTarget::Chat(e.id.clone())
    })
}

/// The page to open at start: the one chosen in Settings, or for "Where I left off" the one
/// that was open when IronTeams last closed (Chat when none was remembered).
pub fn start_view(pref: StartPage, last_view: Option<&str>) -> &'static str {
    match pref {
        StartPage::Activity => "activity",
        StartPage::Chat => "chat",
        StartPage::Teams => "teams",
        StartPage::Calendar => "calendar",
        StartPage::Last => session::window_state::START_VIEWS
            .into_iter()
            .find(|v| Some(*v) == last_view)
            .unwrap_or("chat"),
    }
}

/// Whether the last chat is opened (as a message list, marked read) at start. Not on the Teams
/// page: it opens the last channel instead, and a chat opened there would replace it. The Chat
/// page still shows the last chat when the user goes back to it.
pub fn opens_last_chat(view: &str) -> bool {
    view != "teams"
}

/// Section id of a collapsed team.
fn team_section(team_id: &str) -> String {
    format!("{TEAM_PREFIX}{team_id}")
}

/// Replaces the collapsed teams in `s` with `teams`, leaving other sections alone.
pub fn set_collapsed_teams(s: &mut WindowState, teams: &HashSet<String>) {
    let old: Vec<String> = s
        .active_view()
        .collapsed_sections
        .iter()
        .filter(|x| x.starts_with(TEAM_PREFIX))
        .cloned()
        .collect();
    for o in old {
        s.set_section_collapsed(&o, false);
    }
    for t in teams {
        s.set_section_collapsed(&team_section(t), true);
    }
}

/// Whether the chat list's Quick views section is open in `s` (it is unless collapsed).
pub fn quick_views_open(s: &WindowState) -> bool {
    !s.is_collapsed(QUICK_VIEWS)
}

/// Remembers whether the Quick views section is open.
pub fn set_quick_views_open(s: &mut WindowState, open: bool) {
    s.set_section_collapsed(QUICK_VIEWS, !open);
}

/// The team ids collapsed in `s`.
pub fn collapsed_teams_of(s: &WindowState) -> HashSet<String> {
    s.active_view()
        .collapsed_sections
        .iter()
        .filter_map(|x| x.strip_prefix(TEAM_PREFIX))
        .map(str::to_owned)
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Shared state
// ---------------------------------------------------------------------------------------------

struct Shared {
    state: WindowState,
    saved: WindowState,
    last_write: Option<Instant>,
    /// False in demo mode: nothing is written, so a demo never replaces the real state.
    persist: bool,
}

impl Shared {
    /// The state to write when a write is due (or `force`) and it differs from what was written
    /// last. It counts as written from now on: a failed write is only logged.
    fn due(&mut self, force: bool) -> Option<WindowState> {
        if !self.persist {
            return None;
        }
        let dirty = self.state != self.saved;
        let now = Instant::now();
        if !dirty || !(force || should_write(dirty, self.last_write, now, SAVE_INTERVAL)) {
            return None;
        }
        self.last_write = Some(now);
        self.saved = self.state.clone();
        Some(self.state.clone())
    }
}

static SHARED: Mutex<Option<Shared>> = Mutex::new(None);

/// Hands the shared state to the [`Writer`] when a write is due (or `force`); never waits for
/// the disk.
fn write(force: bool) {
    if let Some(state) = with_shared(|s| s.due(force)).flatten() {
        DISK.queue(state);
    }
}

/// The window state file's writer.
static DISK: LazyLock<Arc<Writer>> = LazyLock::new(|| Writer::new(save_to_disk));

fn save_to_disk(state: &WindowState) {
    if let Err(err) = state.save() {
        // Never log the content; the error alone says enough.
        tracing::warn!(%err, "could not save the window state");
    }
}

/// Writes states on a thread of its own, one at a time and the newest only: a state queued while
/// another is written replaces any older one still waiting.
struct Writer {
    save: Box<dyn Fn(&WindowState) + Send + Sync>,
    /// The newest state not written yet.
    pending: Mutex<Option<WindowState>>,
    /// Held while a state is taken and written: writes never overlap (they share a temp file)
    /// and [`Writer::flush`] waits for the one under way.
    disk: Mutex<()>,
    /// A writing thread runs (or is starting).
    running: AtomicBool,
}

impl Writer {
    fn new(save: impl Fn(&WindowState) + Send + Sync + 'static) -> Arc<Writer> {
        Arc::new(Writer {
            save: Box::new(save),
            pending: Mutex::new(None),
            disk: Mutex::new(()),
            running: AtomicBool::new(false),
        })
    }

    /// Writes `state` soon, on the writing thread; returns at once.
    fn queue(self: &Arc<Self>, state: WindowState) {
        *self.pending.lock().unwrap_or_else(PoisonError::into_inner) = Some(state);
        if self.running.swap(true, Ordering::AcqRel) {
            return;
        }
        let me = self.clone();
        let spawned = std::thread::Builder::new()
            .name("ironteams-window-state".into())
            .spawn(move || me.drain());
        if let Err(err) = spawned {
            tracing::warn!(%err, "window state: no writing thread, written here");
            self.running.store(false, Ordering::Release);
            self.flush();
        }
    }

    /// The writing thread: writes until nothing waits.
    fn drain(&self) {
        loop {
            self.flush();
            self.running.store(false, Ordering::Release);
            // A state queued after the flush, while `running` was still set, started no thread:
            // this one writes it, unless a new thread already took over.
            let waiting = self
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_some();
            if !waiting || self.running.swap(true, Ordering::AcqRel) {
                return;
            }
        }
    }

    /// Writes the waiting state here, after the write under way: once it returns, every state
    /// queued before is on disk (or failed).
    fn flush(&self) {
        let _disk = self.disk.lock().unwrap_or_else(PoisonError::into_inner);
        let next = self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(state) = next {
            (self.save)(&state);
        }
    }
}

/// The page the window shows is only remembered once the start page was applied: before that it
/// is the Chat page the window starts on, not what the user was looking at.
static VIEW_SETTLED: AtomicBool = AtomicBool::new(false);

fn with_shared<R>(f: impl FnOnce(&mut Shared) -> R) -> Option<R> {
    SHARED.lock().ok()?.as_mut().map(f)
}

/// The chat list's default width (as `app.slint` has it).
const SIDEBAR_DEFAULT: f32 = 320.;
/// The range the divider can drag it to.
const SIDEBAR_MIN: f32 = 220.;
const SIDEBAR_MAX: f32 = 600.;

/// The width to remember: `None` while it is the default.
fn sidebar_width_to_save(w: f32) -> Option<u32> {
    let w = w.clamp(SIDEBAR_MIN, SIDEBAR_MAX).round();
    ((w - SIDEBAR_DEFAULT).abs() >= 1.).then_some(w as u32)
}

/// A remembered width, kept within the range.
fn sidebar_width_to_restore(w: Option<u32>) -> Option<f32> {
    w.map(|w| (w as f32).clamp(SIDEBAR_MIN, SIDEBAR_MAX))
}

/// The teams the sidebar starts collapsed (the engine seeds its view with them).
pub fn collapsed_teams() -> HashSet<String> {
    with_shared(|s| collapsed_teams_of(&s.state)).unwrap_or_default()
}

/// The engine collapsed or expanded a team: remember the whole set. Written by the next tick.
pub fn remember_collapsed_teams(teams: &HashSet<String>) {
    with_shared(|s| set_collapsed_teams(&mut s.state, teams));
}

// ---------------------------------------------------------------------------------------------
// Slint side
// ---------------------------------------------------------------------------------------------

/// Applies a restore plan to a window that is not shown yet.
pub fn apply_restore(window: &slint::Window, plan: &RestorePlan) {
    if let Some((w, h)) = plan.size {
        window.set_size(LogicalSize::new(w as f32, h as f32));
    }
    if let Some((x, y)) = plan.position {
        window.set_position(PhysicalPosition::new(x, y));
    }
    if plan.maximized {
        window.set_maximized(true);
    }
}

/// Whether the platform reports a window position (not on Wayland).
fn position_supported(window: &slint::Window) -> bool {
    use slint::winit_030::WinitWindowAccessor;
    window
        .with_winit_window(|w| w.outer_position().is_ok())
        .unwrap_or(false)
}

/// Reads the live window; `None` while it is not on screen or has no size yet.
fn observe(window: &slint::Window) -> Option<Observed> {
    if !window.is_visible() || window.is_minimized() {
        return None;
    }
    let phys = window.size();
    if phys.width == 0 || phys.height == 0 {
        return None;
    }
    let scale = window.scale_factor().max(0.1);
    let size = (
        (phys.width as f32 / scale).round() as i32,
        (phys.height as f32 / scale).round() as i32,
    );
    let position = position_supported(window).then(|| {
        let p = window.position();
        (p.x, p.y)
    });
    Some(Observed {
        size: Some(size),
        position,
        maximized: window.is_maximized(),
        fullscreen: false,
    })
}

/// The filmstrip position to persist: the chosen one, or `None` for the "auto" default (and for
/// anything unexpected), so a default install writes nothing to pin.
fn filmstrip_to_save(pos: &str) -> Option<String> {
    matches!(pos, "right" | "bottom" | "hidden").then(|| pos.to_owned())
}

/// Folds whether the Quick views section is open into `s`.
pub(crate) fn remember_quick_views(w: &AppWindow, s: &mut WindowState) {
    set_quick_views_open(s, w.global::<QuickViewsStore>().get_open());
}

/// Opens or collapses the Quick views section as `s` remembers it.
pub(crate) fn restore_quick_views(w: &AppWindow, s: &WindowState) {
    w.global::<QuickViewsStore>().set_open(quick_views_open(s));
}

/// Folds the open chat and the Teams page's channel into `s`. The chat is the Chat page's
/// conversation (a channel opened on the Teams page is not it); before one was opened outside
/// the Teams page, the open one. An empty id means "nothing open yet" (start, sign-in): the
/// remembered one stays.
pub(crate) fn remember_open_chat(w: &AppWindow, s: &mut WindowState) {
    let chat = match w.get_last_chat_id() {
        id if !id.is_empty() => id,
        _ => w.get_current_id(),
    };
    if !chat.is_empty() {
        s.set_last_chat(Some(chat.as_str()));
    }
    // The Teams page opens this channel again (see `navigate` in app.slint).
    let channel = w.get_last_channel_id();
    if !channel.is_empty() {
        s.set_last_channel(Some(channel.as_str()));
    }
}

/// Folds the live window and the open chat into the shared state.
fn capture(w: &AppWindow) {
    let call = w.global::<CallStore>();
    let fullscreen = call.get_fullscreen();
    let filmstrip = filmstrip_to_save(&call.get_filmstrip_pos());
    let obs = observe(w.window()).map(|mut o| {
        o.fullscreen = fullscreen;
        o
    });
    let list = sidebar_width_to_save(w.get_sidebar_width());
    with_shared(|s| {
        if let Some(o) = obs {
            apply_observed(&mut s.state, &o);
        }
        s.state.sidebar_width = list;
        s.state.filmstrip_pos = filmstrip;
        remember_quick_views(w, &mut s.state);
        remember_open_chat(w, &mut s.state);
        if VIEW_SETTLED.load(Ordering::Relaxed) {
            s.state.set_last_view(Some(w.get_view().as_str()));
        }
    });
}

/// Moves the window back on screen when its restored position is on a monitor that is gone.
fn ensure_on_screen(window: &slint::Window) -> bool {
    use slint::winit_030::WinitWindowAccessor;
    let done = window.with_winit_window(|ww| {
        let (Ok(pos), size) = (ww.outer_position(), ww.outer_size()) else {
            return true;
        };
        let monitors: Vec<Rect> = ww
            .available_monitors()
            .map(|m| Rect {
                x: m.position().x,
                y: m.position().y,
                w: m.size().width as i32,
                h: m.size().height as i32,
            })
            .collect();
        if monitors.is_empty() {
            return false;
        }
        let win = Rect {
            x: pos.x,
            y: pos.y,
            w: size.width as i32,
            h: size.height as i32,
        };
        if !on_screen(win, &monitors)
            && let Some((x, y)) = fallback_position(&monitors)
        {
            ww.set_outer_position(slint::winit_030::winit::dpi::PhysicalPosition::new(x, y));
        }
        true
    });
    done.unwrap_or(false)
}

/// The sidebar's chats and channels, from the models the UI shows.
fn sidebar_entries(w: &AppWindow) -> Vec<ListEntry> {
    let mut v = Vec::new();
    for row in w
        .get_chats_favorites()
        .iter()
        .chain(w.get_chats_main().iter())
    {
        v.push(ListEntry {
            id: row.id.to_string(),
            title: row.title.to_string(),
            channel: false,
        });
    }
    for row in w.get_chats_channels().iter() {
        v.push(ListEntry {
            id: row.id.to_string(),
            title: row.title.to_string(),
            channel: true,
        });
    }
    for team in w.get_teams().iter() {
        for ch in team.channels.iter() {
            v.push(ListEntry {
                id: ch.id.to_string(),
                title: ch.name.to_string(),
                channel: true,
            });
        }
    }
    v
}

/// The command that reopens the remembered chat, if the sidebar has it.
pub fn restore_command(w: &AppWindow, id: &str) -> Option<Cmd> {
    restore_target(id, &sidebar_entries(w)).map(|t| match t {
        RestoreTarget::Chat(id) => Cmd::SelectChat(id),
        RestoreTarget::Channel(id, title) => Cmd::SelectChannel(id, title),
    })
}

/// The key of the account the config makes active ([`session::Config::active_token_key`]): what
/// the per-account part of the window state is stored under. `default` (the first account's
/// label) when the config cannot be read.
pub fn active_account_key() -> String {
    session::Paths::new()
        .and_then(|p| p.load_config())
        .map(|c| c.active_token_key())
        .unwrap_or_else(|_| "default".to_owned())
}

/// Loads the saved state for the account `key`, applies it to `window`, starts the save timer
/// and the restore of that account's last chat. `persist` is false in demo mode: the state is
/// neither restored nor written. Returns the restore timer; keep it alive for the life of the
/// app. The save timer lives in [`set_autosave`]'s hands.
pub fn install(
    window: &AppWindow,
    persist: bool,
    key: &str,
    tx: tokio::sync::mpsc::UnboundedSender<Cmd>,
) -> Vec<Timer> {
    let state = if persist {
        WindowState::load_for(key)
    } else {
        WindowState::default()
    };
    let start_page = if persist {
        appearance::GeneralPrefs::load().start_page
    } else {
        StartPage::default()
    };
    install_state(window, persist, state, start_page, tx)
}

/// [`install`] with the state already loaded (for the account `state` was loaded for).
fn install_state(
    window: &AppWindow,
    persist: bool,
    state: WindowState,
    start_page: StartPage,
    tx: tokio::sync::mpsc::UnboundedSender<Cmd>,
) -> Vec<Timer> {
    let plan = restore_plan(&state);
    let view = start_view(start_page, state.active_view().last_view.as_deref());
    let last_chat = state.active_view().last_chat.clone();
    let last_channel = state.active_view().last_channel.clone();
    let sidebar = state.sidebar_width;
    let filmstrip = state.filmstrip_pos.clone();
    if persist {
        restore_quick_views(window, &state);
    }
    if let Ok(mut g) = SHARED.lock() {
        *g = Some(Shared {
            saved: state.clone(),
            state,
            last_write: None,
            persist,
        });
    }
    if !persist {
        return Vec::new();
    }
    apply_restore(window.window(), &plan);
    if let Some(id) = last_channel {
        window.set_last_channel_id(id.into());
    }
    VIEW_SETTLED.store(view == "chat", Ordering::Relaxed);
    if let Some(w) = sidebar_width_to_restore(sidebar) {
        window.set_sidebar_width(w);
    }
    if let Some(pos) = filmstrip {
        window.global::<CallStore>().set_filmstrip_pos(pos.into());
    }

    let mut timers = Vec::new();
    let save = Timer::default();
    {
        let weak = window.as_weak();
        let mut checked_screen = false;
        save.start(TimerMode::Repeated, SAVE_INTERVAL, move || {
            let Some(w) = weak.upgrade() else { return };
            if !checked_screen && w.window().is_visible() {
                checked_screen = ensure_on_screen(w.window());
            }
            let _doing = crate::support::watchdog::doing_here();
            capture(&w);
            write(false);
        });
    }
    SAVE_TIMER.with(|t| *t.borrow_mut() = Some(save));

    // IRONTEAMS_OPEN is a development aid that opens its own chat.
    let dev_open = compat::var_os("IRONTEAMS_OPEN").is_some();
    if let Some(id) = last_chat {
        if !opens_last_chat(view) {
            // Going to the Chat page later opens it.
            window.set_last_chat_id(id.into());
        } else if !dev_open {
            timers.push(start_restore(window, id, tx));
        }
    }
    if view != "chat" && !dev_open {
        timers.push(start_page_restore(window, view));
    }
    timers
}

/// Opens the page `view` once the app is signed in and shown (the same wait as
/// [`start_restore`]), unless the user already went elsewhere. From then on the page the window
/// shows is remembered.
pub(crate) fn start_page_restore(window: &AppWindow, view: &'static str) -> Timer {
    let timer = Timer::default();
    let weak = window.as_weak();
    let mut finished = false;
    timer.start(TimerMode::Repeated, RESTORE_POLL, move || {
        let Some(w) = weak.upgrade() else { return };
        if finished || w.get_login_state() != "ready" || !w.window().is_visible() {
            return;
        }
        if w.get_view() == "chat" {
            w.invoke_navigate(view.into());
        }
        VIEW_SETTLED.store(true, Ordering::Relaxed);
        finished = true;
    });
    timer
}

/// Opens the chat `id` once the app is signed in, shown, and has it in the sidebar; gives up
/// after [`RESTORE_TICKS`] polls. A cache-first start has the saved chats on screen at once, so
/// the chat is found before the network answers.
pub(crate) fn start_restore(
    window: &AppWindow,
    id: String,
    tx: tokio::sync::mpsc::UnboundedSender<Cmd>,
) -> Timer {
    let restore = Timer::default();
    let weak = window.as_weak();
    let mut ticks = 0;
    let mut finished = false;
    restore.start(TimerMode::Repeated, RESTORE_POLL, move || {
        let Some(w) = weak.upgrade() else { return };
        if finished {
            return;
        }
        // Wait for sign-in, and for the window to be shown: a chat opened behind a hidden
        // window would count as read.
        if w.get_login_state() != "ready" || !w.window().is_visible() {
            return;
        }
        let done = !w.get_current_id().is_empty()
            || match restore_command(&w, &id) {
                Some(cmd) => {
                    let _ = tx.send(cmd);
                    true
                }
                None => {
                    ticks += 1;
                    ticks > RESTORE_TICKS
                }
            };
        // A timer cannot stop itself from inside; it only does nothing from now on.
        finished = done;
    });
    restore
}

thread_local! {
    /// The timer that saves the window state while the window is on screen.
    static SAVE_TIMER: std::cell::RefCell<Option<Timer>> = const { std::cell::RefCell::new(None) };
}

/// The window is in sight (`on`) or not (hidden to the tray, minimized): the save timer runs
/// only while it is. Going out of sight saves once more, so nothing is lost meanwhile.
pub fn set_autosave(w: &AppWindow, on: bool) {
    SAVE_TIMER.with(|t| {
        if let Some(t) = t.borrow().as_ref() {
            if on {
                t.restart();
            } else {
                t.stop();
            }
        }
    });
    if !on {
        save_on_close(w);
    }
}

/// The window is closing (to the tray or for good): take its geometry now, while it is still
/// on screen, and write.
pub fn save_on_close(w: &AppWindow) {
    capture(w);
    write(true);
}

/// Final save on quit, waited for (the event loop has ended). The window may be hidden by now,
/// so it is only read when visible.
pub fn finish(w: &AppWindow) {
    capture(w);
    write(true);
    DISK.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_page_picks_the_view_and_where_i_left_off_follows_the_last_one() {
        use StartPage::*;
        assert_eq!(start_view(Activity, Some("teams")), "activity");
        assert_eq!(start_view(Chat, Some("calendar")), "chat");
        assert_eq!(start_view(Teams, None), "teams");
        assert_eq!(start_view(Calendar, Some("chat")), "calendar");
        for v in ["chat", "teams", "activity", "calendar"] {
            assert_eq!(start_view(Last, Some(v)), v);
        }
        assert_eq!(start_view(Last, None), "chat", "nothing remembered yet");
        assert_eq!(
            start_view(Last, Some("onedrive")),
            "chat",
            "not a start page"
        );
        assert_eq!(
            start_view(StartPage::default(), None),
            "chat",
            "the default is how IronTeams started before the setting"
        );
    }

    #[test]
    fn only_the_teams_start_skips_opening_the_last_chat() {
        assert!(opens_last_chat("chat"));
        assert!(opens_last_chat("activity"));
        assert!(opens_last_chat("calendar"));
        assert!(!opens_last_chat("teams"));
    }

    #[test]
    fn the_chat_list_width_is_remembered_within_its_range() {
        assert_eq!(
            sidebar_width_to_save(320.),
            None,
            "the default is not stored"
        );
        assert_eq!(sidebar_width_to_save(410.4), Some(410));
        assert_eq!(sidebar_width_to_save(5000.), Some(600));
        assert_eq!(sidebar_width_to_restore(Some(100)), Some(220.));
        assert_eq!(sidebar_width_to_restore(None), None);
    }

    #[test]
    fn the_quick_views_collapse_is_remembered_beside_the_teams() {
        let mut s = WindowState::default();
        assert!(quick_views_open(&s), "open by default");
        set_collapsed_teams(&mut s, &HashSet::from(["19:t".to_string()]));
        set_quick_views_open(&mut s, false);
        assert!(!quick_views_open(&s));
        set_collapsed_teams(&mut s, &HashSet::new());
        assert!(!quick_views_open(&s), "replacing the teams keeps it");
        assert!(collapsed_teams_of(&s).is_empty());
        set_quick_views_open(&mut s, true);
        assert!(quick_views_open(&s));
        assert!(s.active_view().collapsed_sections.is_empty());
    }

    fn saved() -> WindowState {
        let mut s = WindowState::default();
        s.set_size(1280, 800);
        s.set_position(100, 60);
        s
    }

    #[test]
    fn nothing_saved_applies_nothing() {
        let p = restore_plan(&WindowState::default());
        assert_eq!(
            p,
            RestorePlan {
                size: None,
                position: None,
                maximized: false
            }
        );
    }

    #[test]
    fn restores_size_and_position_when_known() {
        let p = restore_plan(&saved());
        assert_eq!(p.size, Some((1280, 800)));
        assert_eq!(p.position, Some((100, 60)));
        assert!(!p.maximized);
    }

    #[test]
    fn no_position_means_the_window_manager_places_it() {
        let mut s = saved();
        s.x = None;
        s.y = None;
        let p = restore_plan(&s);
        assert_eq!(p.size, Some((1280, 800)));
        assert_eq!(p.position, None);
    }

    #[test]
    fn maximized_only_maximizes_and_keeps_the_geometry() {
        let mut s = saved();
        s.set_maximized(true);
        let p = restore_plan(&s);
        assert_eq!((p.size, p.position, p.maximized), (None, None, true));
        // The geometry to go back to is still in the state.
        assert_eq!(
            (s.width, s.height, s.x, s.y),
            (1280, 800, Some(100), Some(60))
        );
    }

    #[test]
    fn observing_updates_geometry_but_not_while_maximized() {
        let mut s = saved();
        apply_observed(
            &mut s,
            &Observed {
                size: Some((900, 600)),
                position: Some((10, 20)),
                maximized: false,
                fullscreen: false,
            },
        );
        assert_eq!(
            (s.width, s.height, s.x, s.y),
            (900, 600, Some(10), Some(20))
        );
        apply_observed(
            &mut s,
            &Observed {
                size: Some((1920, 1080)),
                position: Some((0, 0)),
                maximized: true,
                fullscreen: false,
            },
        );
        assert!(s.maximized);
        assert_eq!(
            (s.width, s.height, s.x, s.y),
            (900, 600, Some(10), Some(20))
        );
        apply_observed(
            &mut s,
            &Observed {
                size: Some((900, 600)),
                position: Some((10, 20)),
                maximized: false,
                fullscreen: false,
            },
        );
        assert!(!s.maximized);
    }

    #[test]
    fn wayland_never_gets_a_position() {
        let mut s = WindowState::default();
        apply_observed(
            &mut s,
            &Observed {
                size: Some((1000, 700)),
                position: None,
                maximized: false,
                fullscreen: false,
            },
        );
        assert_eq!((s.x, s.y), (None, None));
        assert_eq!((s.width, s.height), (1000, 700));
    }

    #[test]
    fn full_screen_geometry_is_never_persisted() {
        // Immersive full screen fills the monitor; that size must not overwrite the saved window
        // geometry, so exiting full screen restores the window as it was.
        let mut s = saved();
        apply_observed(
            &mut s,
            &Observed {
                size: Some((3840, 2160)),
                position: Some((0, 0)),
                maximized: false,
                fullscreen: true,
            },
        );
        assert_eq!(
            (s.width, s.height, s.x, s.y),
            (1280, 800, Some(100), Some(60)),
            "the monitor size is not saved while full screen"
        );
        assert!(
            !s.maximized,
            "full screen does not mark the window maximized"
        );
    }

    #[test]
    fn only_a_chosen_filmstrip_position_is_persisted() {
        assert_eq!(filmstrip_to_save("right"), Some("right".to_owned()));
        assert_eq!(filmstrip_to_save("bottom"), Some("bottom".to_owned()));
        assert_eq!(filmstrip_to_save("hidden"), Some("hidden".to_owned()));
        // "auto" is the default; nothing is pinned for it or for anything unexpected.
        assert_eq!(filmstrip_to_save("auto"), None);
        assert_eq!(filmstrip_to_save(""), None);
        assert_eq!(filmstrip_to_save("sideways"), None);
    }

    /// A disk that holds every write until the test lets it go, and what reached it.
    struct SlowDisk {
        open: Mutex<bool>,
        opened: std::sync::Condvar,
        written: Mutex<Vec<Option<u32>>>,
    }

    impl SlowDisk {
        fn new() -> Arc<SlowDisk> {
            Arc::new(SlowDisk {
                open: Mutex::new(false),
                opened: std::sync::Condvar::new(),
                written: Mutex::new(Vec::new()),
            })
        }

        fn save(&self, s: &WindowState) {
            let open = self.open.lock().unwrap();
            let _open = self
                .opened
                .wait_timeout_while(open, Duration::from_secs(10), |o| !*o)
                .unwrap();
            self.written.lock().unwrap().push(s.sidebar_width);
        }

        fn open(&self) {
            *self.open.lock().unwrap() = true;
            self.opened.notify_all();
        }
    }

    fn width(w: u32) -> WindowState {
        let mut s = WindowState::default();
        s.sidebar_width = Some(w);
        s
    }

    #[test]
    fn a_slow_disk_never_holds_the_saver_and_the_newest_state_is_written_last() {
        let disk = SlowDisk::new();
        let d = disk.clone();
        let writer = Writer::new(move |s| d.save(s));
        // The UI timer's saves return while the disk holds the first write (issue #287: the save
        // ends with an fsync, and a busy disk can hold the UI thread with it for seconds).
        let started = Instant::now();
        writer.queue(width(300));
        // The writing thread has taken it and waits on the disk.
        while writer.pending.lock().unwrap().is_some() {
            assert!(started.elapsed() < Duration::from_secs(5), "never taken");
            std::thread::sleep(Duration::from_millis(5));
        }
        writer.queue(width(310));
        writer.queue(width(320));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "queueing waited for the disk"
        );
        assert!(disk.written.lock().unwrap().is_empty());
        disk.open();
        // The quit waits for the write under way and the newest state.
        writer.flush();
        assert_eq!(
            *disk.written.lock().unwrap(),
            [Some(300), Some(320)],
            "310 was replaced before it was written"
        );
    }

    #[test]
    fn writes_are_spaced_by_the_interval() {
        let t0 = Instant::now();
        let min = Duration::from_millis(500);
        assert!(should_write(true, None, t0, min));
        assert!(!should_write(false, None, t0, min));
        assert!(!should_write(
            true,
            Some(t0),
            t0 + Duration::from_millis(499),
            min
        ));
        assert!(should_write(
            true,
            Some(t0),
            t0 + Duration::from_millis(500),
            min
        ));
    }

    #[test]
    fn a_window_on_a_missing_monitor_is_moved_back() {
        let screens = [
            Rect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
            },
            Rect {
                x: 1920,
                y: 0,
                w: 1920,
                h: 1080,
            },
        ];
        let win = |x, y| Rect {
            x,
            y,
            w: 1200,
            h: 800,
        };
        assert!(on_screen(win(100, 100), &screens));
        assert!(on_screen(win(1900, 100), &screens));
        // Saved on a third monitor that was unplugged.
        assert!(!on_screen(win(5000, 100), &screens));
        assert!(!on_screen(win(-3000, 100), &screens));
        // Title bar above the screen.
        assert!(!on_screen(win(100, -900), &screens));
        assert_eq!(fallback_position(&screens), Some((40, 40)));
        assert_eq!(fallback_position(&[]), None);
    }

    #[test]
    fn last_chat_is_restored_only_when_the_list_has_it() {
        let list = vec![
            ListEntry {
                id: "19:a".into(),
                title: "A".into(),
                channel: false,
            },
            ListEntry {
                id: "19:c".into(),
                title: "General".into(),
                channel: true,
            },
        ];
        assert_eq!(
            restore_target("19:a", &list),
            Some(RestoreTarget::Chat("19:a".into()))
        );
        assert_eq!(
            restore_target("19:c", &list),
            Some(RestoreTarget::Channel("19:c".into(), "General".into()))
        );
        assert_eq!(restore_target("19:gone", &list), None);
    }

    #[test]
    fn collapsed_teams_round_trip_and_leave_other_sections() {
        let mut s = WindowState::default();
        s.set_section_collapsed("favorites", true);
        let teams: HashSet<String> = ["t1".to_string(), "t2".to_string()].into();
        set_collapsed_teams(&mut s, &teams);
        assert_eq!(collapsed_teams_of(&s), teams);
        assert!(s.is_collapsed("favorites"));
        // Expanding t1 drops only that one.
        let one: HashSet<String> = ["t2".to_string()].into();
        set_collapsed_teams(&mut s, &one);
        assert_eq!(collapsed_teams_of(&s), one);
        assert!(s.is_collapsed("favorites"));
    }
}
