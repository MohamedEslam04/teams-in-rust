//! IronTeams: an unofficial native Microsoft Teams client written in Rust.
// A release build on Windows is a GUI program: no console window next to it.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod add_account;
#[cfg(test)]
mod architecture_tests;
mod backend;
mod catch_up;
mod composer;
mod composer_format;
mod composer_lines;
#[cfg(debug_assertions)]
mod crash_test;
mod data;
mod demo;
mod desktop_cards;
#[cfg(target_os = "linux")]
mod desktop_entry;
mod external;
mod file_hover;
mod find_data;
mod fresh_sign_in;
mod global_keys;
mod instance;
mod key_layout;
mod language;
mod lists_data;
mod lists_sort;
mod logging;
mod loop_compose;
mod malloc_arenas;
mod markdown;
mod mcp_access_data;
mod media_data;
mod mention;
#[cfg(test)]
mod message_corpus_tests;
mod msg_select;
#[cfg(not(target_os = "linux"))]
mod native_tray;
mod offline_start;
mod reactions;
mod relaunch;
mod renderer;
mod send_options;
mod shortcut_keys;
mod shortcuts;
mod shutdown_signal;
mod sign_in_failure;
mod snippets;
mod spell;
mod start_timing;
mod suggest;
mod support;
mod teams_link;
mod topbar;
mod tray_wiring;
mod ui;
mod ui_api;
#[cfg(test)]
mod ui_tests;
mod update_check;
mod updater;
mod window_state;
mod window_watch;
#[cfg(target_os = "linux")]
mod x11_window;

slint::include_modules!();

use backend::{ActivityCmd, Cmd, Engine, QUIT_WITHIN, QuitDone};
use slint::ComponentHandle;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use teams_proto::Client;
use ui_api::UiHandle;

/// The engine runs and answers commands (so quitting has something to wait for).
static ENGINE_UP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// This process quits because a newer version started (`instance::Answer::Yield`): the newer
/// one takes the data, so no downloaded update is applied over it.
static HANDED_OVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Signs in (stored session or device code), then runs the engine until the app quits.
async fn app_main(
    ui: UiHandle,
    mut cmds: tokio::sync::mpsc::UnboundedReceiver<Cmd>,
    mut window: tokio::sync::watch::Receiver<window_watch::WindowStatus>,
) {
    if compat::var_os("IRONTEAMS_DEMO").is_some() {
        let engine = demo_engine(&ui).expect("demo setup");
        engine.start_offline();
        ENGINE_UP.store(true, Ordering::SeqCst);
        if let Ok(id) = compat::var("IRONTEAMS_DEMO_OPEN") {
            tokio::spawn(engine.clone().handle(Cmd::SelectChat(id)));
        }
        while let Some(cmd) = cmds.recv().await {
            engine.dispatch_guarded(cmd);
        }
        return;
    }
    let (engine, cached) = loop {
        match sign_in(&ui).await {
            Ok(SignedIn::Online(e)) => break (e, false),
            Ok(SignedIn::Cached(e)) => break (e, true),
            // A personal account was picked while the work sign-in waited, or a work one while
            // a personal one's did: start over with it.
            Err(err)
                if err.is::<fresh_sign_in::PersonalPicked>()
                    || err.is::<fresh_sign_in::WorkPicked>() =>
            {
                ui.login_checking()
            }
            Err(err) => {
                tracing::error!(%err, "sign-in failed");
                show_sign_in_failure(&ui, &err);
                if !wait_for_retry(&mut cmds).await {
                    return;
                }
                ui.login_checking();
            }
        }
    };
    ENGINE_UP.store(true, Ordering::SeqCst);
    start_drift_store();
    // The window's focus and visibility, as they change (`window_watch`).
    let e = engine.clone();
    tokio::spawn(async move {
        loop {
            let status = *window.borrow_and_update();
            e.focused.store(status.focused, Ordering::Relaxed);
            e.set_visible(status.visible);
            e.set_display_scale(status.scale_pct);
            e.window_changed();
            if window.changed().await.is_err() {
                break;
            }
        }
    });
    if cached {
        // Cache-first: the saved chats paint now; the session refreshes in the background and
        // the engine goes online on success (`reconnect`).
        engine.start_cached("");
        let ui_ref = &ui;
        let refreshed = reconnect(
            ui_ref,
            &engine,
            &mut cmds,
            true,
            || engine.refresh_session(),
            |cfg| async move { sign_in_fresh(ui_ref, &cfg).await },
        )
        .await;
        if !refreshed {
            return;
        }
        start_timing::mark(start_timing::Stage::SignedIn);
        engine.go_online().await;
    } else {
        start_timing::mark(start_timing::Stage::SignedIn);
        engine.start();
        start_timing::mark(start_timing::Stage::Online);
    }
    // Development aid: open a conversation on startup.
    if let Ok(target) = compat::var("IRONTEAMS_OPEN") {
        let e = engine.clone();
        tokio::spawn(async move {
            let (conv, root) = match target.split_once(";messageid=") {
                Some((c, r)) => (c.to_string(), Some(r.to_string())),
                None => (target, None),
            };
            e.clone().handle(Cmd::SelectChat(conv)).await;
            if let Some(r) = root {
                e.handle(Cmd::OpenThread(r)).await;
            }
        });
    }
    let ui_ref = &ui;
    run_engine(ui_ref, &engine, &mut cmds, |cfg| async move {
        sign_in_fresh(ui_ref, &cfg).await
    })
    .await;
}

/// Runs the engine's commands until the app quits. A session Microsoft rejects while the app
/// runs (a refresh token that expired, a password change, an admin revoke: the client marks it
/// lost on any refresh) takes the window to the sign-in screen, and the new sign-in takes over
/// the engine's client, as after a cache-first start (`reconnect`). `sign_in_again` is a
/// parameter so a test can answer for the network.
async fn run_engine<S, SF>(
    ui: &UiHandle,
    engine: &Arc<Engine>,
    cmds: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>,
    sign_in_again: S,
) where
    S: Fn(session::Config) -> SF,
    SF: std::future::Future<Output = anyhow::Result<Client>>,
{
    let mut lost = engine.session_lost();
    loop {
        tokio::select! {
            cmd = cmds.recv() => match cmd {
                Some(cmd) => engine.dispatch_guarded(cmd),
                None => return,
            },
            () = until_lost(&mut lost) => {
                tracing::warn!("session rejected while running, signing in again");
                if !sign_in_over(ui, engine, cmds, &sign_in_again).await {
                    return;
                }
                engine.save_session().await;
            }
        }
    }
}

/// Waits until the session is lost (at once when it already is).
async fn until_lost(lost: &mut tokio::sync::watch::Receiver<bool>) {
    let gone = lost.wait_for(|lost| *lost).await.is_err();
    if gone {
        // The client is gone: nothing can be lost any more.
        std::future::pending::<()>().await;
    }
}

/// The engine's session was rejected: the sign-in screen until a new sign-in (`sign_in_again`
/// with the engine's config) takes over the engine's client. False when the app quits.
async fn sign_in_over<S, SF>(
    ui: &UiHandle,
    engine: &Arc<Engine>,
    cmds: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>,
    sign_in_again: &S,
) -> bool
where
    S: Fn(session::Config) -> SF,
    SF: std::future::Future<Output = anyhow::Result<Client>>,
{
    // The chats give way to the sign-in screen at once, not when the code arrives. The account
    // is the engine's: no switch to a personal one from here.
    ui.login_personal_link(false);
    ui.login_checking();
    loop {
        let cfg = engine.config();
        match sign_in_again(cfg).await {
            Ok(client) => {
                engine.adopt_sign_in(client).await;
                ui.ready(data::initials(engine.my_name()));
                return true;
            }
            Err(err) => {
                tracing::error!(%err, "sign-in failed");
                show_sign_in_failure(ui, &err);
                if !wait_for_retry(cmds).await {
                    return false;
                }
                ui.login_checking();
            }
        }
    }
}

/// Starts the API drift files of the account this process runs (`backend::drift_store`). The
/// account is the config's active one, which in a window of its own is that window's account.
fn start_drift_store() {
    let loaded =
        session::Paths::new().and_then(|paths| paths.load_config().map(|cfg| (paths, cfg)));
    match loaded {
        Ok((paths, cfg)) => {
            let kind = if cfg.is_personal() {
                "personal"
            } else {
                "work"
            };
            backend::drift_store::start(&paths.data_dir, &cfg.account, kind);
        }
        Err(err) => tracing::warn!(%err, "drift: no config, nothing is kept"),
    }
}

fn demo_engine(ui: &UiHandle) -> anyhow::Result<Arc<Engine>> {
    let store = store::Store::open_in_memory()?;
    demo::seed(&store, teams_proto::time::now_ms())?;
    let client = Client::offline("demo")?;
    let now = teams_proto::time::now_ms();
    let activity = demo::activity(&store, now);
    ui.ready("ME".into());
    let engine = Engine::new(
        client,
        store,
        session::Config::default(),
        ui.clone(),
        demo::ME.into(),
        "Mohamed Eslam".into(),
    );
    engine.seed_activity(activity);
    engine
        .calls
        .demo(compat::var_os("IRONTEAMS_CALL_DEMO").is_some());
    Ok(engine)
}

/// How [`sign_in`] ended: with fresh tokens, or with the saved chats to show first (the session
/// is refreshed afterwards, in the background: `reconnect`).
enum SignedIn {
    Online(Arc<Engine>),
    Cached(Arc<Engine>),
}

/// Waits for the sign-in screen's "Try again", "Sign in with the browser" (which the next fresh
/// sign-in takes, `fresh_sign_in::run`) or a personal account (which `sign_in` takes), dropping
/// other commands. False when the app quits.
async fn wait_for_retry(cmds: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>) -> bool {
    fresh_sign_in::forget_pick();
    fresh_sign_in::forget_personal_pick();
    fresh_sign_in::forget_work_pick();
    let picked = fresh_sign_in::browser_picked();
    tokio::pin!(picked);
    let personal = fresh_sign_in::personal_picked();
    tokio::pin!(personal);
    let work = fresh_sign_in::work_picked();
    tokio::pin!(work);
    loop {
        tokio::select! {
            c = cmds.recv() => match c {
                Some(Cmd::RetryLogin) => return true,
                Some(_) => {}
                None => return false,
            },
            () = &mut picked => return true,
            () = &mut personal => return true,
            () = &mut work => return true,
        }
    }
}

/// Cache-first start: runs the commands of the saved-chats view while the session is refreshed
/// (at once when `cache_first`, the first start of the process; after that, and for a start
/// that already failed once, 5 s, 10, 20, 40, then every minute) until it works. No answer from
/// Microsoft shows the offline notice once and keeps trying. A session Microsoft rejects goes to
/// the sign-in screen, and the new sign-in takes over the engine's client. False when the app
/// quits.
///
/// `refresh_session` refreshes the stored session; `sign_in_again` signs in from scratch with the
/// config (`fresh_sign_in::run`: the device code, or the browser when the user picks it). They
/// are parameters so a test can answer for the network.
async fn reconnect<R, RF, S, SF>(
    ui: &UiHandle,
    engine: &Arc<Engine>,
    cmds: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>,
    cache_first: bool,
    refresh_session: R,
    sign_in_again: S,
) -> bool
where
    R: Fn() -> RF,
    RF: std::future::Future<Output = teams_proto::Result<()>>,
    S: Fn(session::Config) -> SF,
    SF: std::future::Future<Output = anyhow::Result<Client>>,
{
    let mut attempt = 0;
    let mut failed_shown = false;
    let mut offline_shown = false;
    loop {
        let delay = offline_start::refresh_delay(attempt, cache_first);
        let pending = async {
            tokio::time::sleep(delay).await;
            refresh_session().await
        };
        tokio::pin!(pending);
        // The saved chats stay usable while a refresh waits for its answer.
        let refreshed = loop {
            tokio::select! {
                r = &mut pending => break r,
                cmd = cmds.recv() => match cmd {
                    Some(cmd) => engine.dispatch_guarded(cmd),
                    None => return false,
                },
            }
        };
        attempt = attempt.saturating_add(1);
        let err = match refreshed {
            Ok(()) => {
                tracing::info!(attempt, "back online");
                return true;
            }
            Err(err) => err,
        };
        match offline_start::on_refresh_error(&err, true) {
            offline_start::OnRefreshError::Offline => {
                tracing::info!(%err, attempt, "still offline");
                if !offline_shown {
                    offline_shown = true;
                    ui.info(offline_start::OFFLINE_NOTICE.into());
                }
                continue;
            }
            // Not a rejected session and not a missing network (a 403 from Teams, say): the
            // saved chats stay, the error shows once and the refresh keeps trying.
            offline_start::OnRefreshError::Fail => {
                tracing::warn!(%err, attempt, "refreshing the session failed");
                if !failed_shown {
                    failed_shown = true;
                    ui.banner(format!("Sign-in failed: {err}"));
                }
                continue;
            }
            offline_start::OnRefreshError::SignIn => {}
        }
        tracing::warn!(%err, "stored session rejected, signing in again");
        return sign_in_over(ui, engine, cmds, &sign_in_again).await;
    }
}

async fn sign_in(ui: &UiHandle) -> anyhow::Result<SignedIn> {
    let paths = session::Paths::new()?;
    if fresh_sign_in::take_personal_pick() {
        // "Sign in with a Teams (free) account": the personal account becomes the active one
        // (a work account without a session stays in the list) and signs in below.
        paths.update_config(fresh_sign_in::use_personal_account)?;
    }
    if fresh_sign_in::take_work_pick() {
        // "Use a work or school account" on a personal account's sign-in screen: the last work
        // account becomes the active one again (or a new one signs in from scratch).
        paths.update_config(fresh_sign_in::use_work_account)?;
    }
    let mut cfg = paths.load_config()?;
    // What the app bar shows and hides follows the account's kind (Teams free lacks channels).
    ui.account_kind(cfg.is_personal());
    // "Sign in with the browser" on the error screen asks for a new sign-in, not the stored one.
    let stored = if fresh_sign_in::is_picked() {
        None
    } else {
        session::stored_session(&cfg)?
    };
    let client = match stored {
        Some(sess) => {
            let client = Client::restore(sess)?;
            // Cache-first: an account that ran here before shows its saved chats at once; the
            // session is refreshed in the background (`reconnect`). Nothing below waits for
            // the network on this path.
            if offline_start::cache_first(
                cfg.self_mri.as_deref(),
                paths.db_path_for(&cfg).is_file(),
            ) {
                match saved_engine(ui, &paths, cfg.clone(), client.clone()) {
                    Ok(engine) => {
                        tracing::info!("starting from the saved chats");
                        return Ok(SignedIn::Cached(engine));
                    }
                    Err(err) => {
                        tracing::warn!(%err, "the saved chats do not open, signing in first");
                    }
                }
            }
            match client.sign_in_stored().await {
                Ok(()) => client,
                Err(e) => {
                    // Nothing saved to show: a refresh that cannot reach Teams is a failure.
                    match offline_start::on_refresh_error(&e, false) {
                        offline_start::OnRefreshError::Offline
                        | offline_start::OnRefreshError::Fail => return Err(e.into()),
                        offline_start::OnRefreshError::SignIn => {
                            tracing::warn!(err = %e, "stored session rejected, signing in again");
                            sign_in_fresh_or_personal(ui, &cfg).await?
                        }
                    }
                }
            }
        }
        None => sign_in_fresh_or_personal(ui, &cfg).await?,
    };
    // A keyring that cannot be written does not undo a sign-in that worked: the app runs this
    // session and asks again at the next start.
    if let Err(err) = session::persist(&cfg, &client).await {
        tracing::warn!(%err, "the sign-in could not be saved, continuing without saving it");
    }
    let me = match cfg.self_mri.clone() {
        Some(m) => m,
        None => client.self_mri().await?,
    };
    let my_name = match cfg.display_name.clone() {
        Some(n) => n,
        None => client
            .profiles(std::slice::from_ref(&me))
            .await
            .ok()
            .and_then(|p| p.into_iter().next())
            .map(|p| p.display_name)
            .unwrap_or_else(|| "Me".into()),
    };
    cfg.self_mri = Some(me.clone());
    cfg.display_name = Some(my_name.clone());
    paths.save_config(&cfg)?;
    let store = store::Store::open_or_recover(&paths.db_path_for(&cfg))?;
    ui.ready(data::initials(&my_name));
    Ok(SignedIn::Online(Engine::new(
        client,
        store,
        cfg,
        ui.clone(),
        me,
        my_name,
    )))
}

/// The engine of a cache-first start: who the user is comes from the config, the chats from the
/// account's database. `client` has the stored session, not refreshed yet.
fn saved_engine(
    ui: &UiHandle,
    paths: &session::Paths,
    cfg: session::Config,
    client: Client,
) -> anyhow::Result<Arc<Engine>> {
    let me = cfg
        .self_mri
        .clone()
        .ok_or_else(|| anyhow::anyhow!("no saved account"))?;
    let my_name = cfg.display_name.clone().unwrap_or_else(|| "Me".into());
    let store = store::Store::open_or_recover(&paths.db_path_for(&cfg))?;
    ui.ready(data::initials(&my_name));
    Ok(Engine::new(client, store, cfg, ui.clone(), me, my_name))
}

/// Puts a failed sign-in on the error screen: a policy block with its copyable report (and, for
/// a refused device code, "Sign in with the browser" as the main button), anything else as the
/// generic "Sign-in failed".
fn show_sign_in_failure(ui: &UiHandle, err: &anyhow::Error) {
    let shown = sign_in_failure::describe(err);
    ui.login_error(
        shown.kind,
        shown.message,
        shown.report,
        shown.browser_first,
        shown.personal_account,
    );
}

/// [`sign_in_fresh`] for the first sign-in, which gives way to a personal account when the user
/// picks one while the work sign-in waits (the sign-in screen's link).
async fn sign_in_fresh_or_personal(ui: &UiHandle, cfg: &session::Config) -> anyhow::Result<Client> {
    tokio::select! {
        r = sign_in_fresh(ui, cfg) => r,
        () = fresh_sign_in::personal_picked() => Err(fresh_sign_in::PersonalPicked.into()),
        () = fresh_sign_in::work_picked() => Err(fresh_sign_in::WorkPicked.into()),
    }
}

/// A sign-in from scratch for the account in `cfg`: the browser sign-in for a personal (Teams free)
/// account, which has no device code, and the device code for a work one.
async fn sign_in_fresh(ui: &UiHandle, cfg: &session::Config) -> anyhow::Result<Client> {
    if cfg.is_personal() {
        personal_sign_in(ui, cfg).await
    } else {
        fresh_sign_in::run(ui, cfg).await
    }
}

/// The personal-account sign-in: the Microsoft sign-in page opens in a browser window of
/// IronTeams's own, which closes once Microsoft sends the code back. The login screen says so.
async fn personal_sign_in(ui: &UiHandle, cfg: &session::Config) -> anyhow::Result<Client> {
    let client = fresh_sign_in::personal_client(cfg, &cfg.account, || ui.login_browser()).await?;
    ui.login_checking();
    Ok(client)
}

/// IronTeams's desktop-file id (the Flatpak's app id), which is also its Wayland app id and X11 window
/// class, so the compositor and the task manager match the window to the installed desktop file.
/// The desktop portal gets it too: the ScreenCast and RemoteDesktop dialogs then show IronTeams's
/// name instead of the terminal's. The portal takes reverse-DNS ids only.
const APP_ID: &str = tray::APP_ID;

/// The bundled color emoji fonts, in the order they are tried. Slint's renderer draws COLRv0 and
/// CBDT color glyphs but not COLRv1, which is what most distributions ship as their emoji font.
/// Fluent Emoji (3D, as in Teams) is a CBDT bitmap font; it has no country flags and none of the
/// newest emoji, so Twemoji (COLRv0) stays behind it for whatever it lacks. Licenses: MIT and
/// CC-BY 4.0, see ui/fonts/README.md.
const EMOJI_FONTS: [(&str, &[u8]); 2] = [
    (
        "FluentEmoji3D.ttf",
        include_bytes!("../ui/fonts/FluentEmoji3D.ttf"),
    ),
    (
        "TwemojiMozilla.ttf",
        include_bytes!("../ui/fonts/TwemojiMozilla.ttf"),
    ),
];

/// The window saw a right button go up: the message under the pointer opens its "…" menu
/// (`MessagePointer` in `message_row.slint`; its text takes the press itself).
fn right_click_released(w: &AppWindow) {
    let p = w.global::<MessagePointer>();
    p.set_right_clicks(p.get_right_clicks().wrapping_add(1));
}

/// The window saw a left button go up: the message under the pointer hands the keyboard to the
/// window (`MessagePointer` in `message_row.slint`), so E over it edits it even when the
/// composer had the focus.
fn left_click_released(w: &AppWindow) {
    let p = w.global::<MessagePointer>();
    p.set_left_clicks(p.get_left_clicks().wrapping_add(1));
}

/// A mouse button is going down at `at`, before the window handles it: the message menu and
/// the profile menu close when it is outside them, so the press reaches what is under them
/// (`pointer-pressed` in `app.slint`) instead of only closing the menu.
fn pointer_pressed(w: &AppWindow, at: slint::LogicalPosition) {
    w.invoke_pointer_pressed(at.x, at.y);
}

/// Finds a system font file for a fontconfig pattern.
fn fc_match(pattern: &str) -> Option<std::path::PathBuf> {
    let out = std::process::Command::new("fc-match")
        .args(["-f", "%{file}", pattern])
        .output()
        .ok()?;
    let path = std::path::PathBuf::from(String::from_utf8(out.stdout).ok()?.trim());
    path.is_file().then_some(path)
}

/// Whether `u` is a web address the sign-in page may open itself.
fn is_web_url(u: &str) -> bool {
    u.starts_with("https://") || u.starts_with("http://")
}

/// Builds the font chain: the UI font in each weight, then the bundled color emoji fonts. Linux
/// only (fontconfig): Windows and macOS keep the system UI font and its color emoji fallback.
fn configure_fonts() {
    if std::env::var_os("SLINT_FONT_PATH").is_some() || !cfg!(target_os = "linux") {
        return;
    }
    let Ok(paths) = session::Paths::new() else {
        return;
    };
    let dir = paths.cache_dir.join("fonts");
    let mut emoji = Vec::new();
    for (name, bytes) in EMOJI_FONTS {
        let path = dir.join(name);
        let fresh = std::fs::metadata(&path)
            .map(|m| m.len() == bytes.len() as u64)
            .unwrap_or(false);
        if !fresh
            && (std::fs::create_dir_all(&dir).is_err() || std::fs::write(&path, bytes).is_err())
        {
            return;
        }
        emoji.push(path);
    }
    // Static files per weight: weights of a variable font loaded this way are not applied.
    // Arabic and other scripts keep using the system fallback.
    let mut chain: Vec<std::path::PathBuf> =
        ["sans-serif", "sans-serif:semibold", "sans-serif:bold"]
            .into_iter()
            .filter_map(fc_match)
            .collect();
    chain.dedup();
    chain.extend(emoji);
    if let Ok(joined) = std::env::join_paths(chain) {
        // SAFETY: called at the start of main, before any other thread exists.
        unsafe { std::env::set_var("SLINT_FONT_PATH", joined) };
    }
}

/// `ironteams --report-problem [--log FILE] [--out PATH]`: writes the local, redacted problem
/// bundle (nothing is uploaded), prints where it is and shows a desktop notification. It runs
/// before any window exists so it works even when the UI is what is broken.
fn report_problem(args: &[String]) -> anyhow::Result<()> {
    let paths = session::Paths::new()?;
    let mcp_section = mcp::bundle_text(&paths.config_dir, &paths.data_dir, 50);
    let transcripts = paths
        .load_config()
        .ok()
        .map(|c| paths.transcripts_path_for(&c));
    let speech_section = stt::summary::bundle_text(&paths.data_dir, transcripts.as_deref());
    let out = diag::report_from_args_with(
        &paths,
        env!("CARGO_PKG_VERSION"),
        args,
        &[
            ("mcp.txt", mcp_section),
            ("speech.txt", speech_section),
            (
                "drift.txt",
                backend::drift_store::bundle_text(&paths.data_dir),
            ),
            (
                "style.txt",
                backend::settings::style_bundle_text(&paths.config_dir),
            ),
        ],
    )?;
    println!("Wrote {}", out.display());
    let _ = notify_rust::Notification::new()
        .appname("IronTeams")
        .summary("Problem report saved")
        .body(&format!(
            "{}\nStored on this computer only. Tokens and ids are redacted.",
            out.display()
        ))
        .icon("dialog-information")
        .show();
    Ok(())
}

/// `ironteams --mcp-serve --account <label>` runs the MCP server on stdio, and
/// `ironteams --mcp-setup --account <label>` prints the lines that connect an AI app. Both run
/// before any window or Slint code, so an AI app can start the binary with pipes (docs/mcp.md).
#[cfg(feature = "mcp")]
fn mcp_mode(args: &[String]) -> anyhow::Result<()> {
    if args.first().map(String::as_str) == Some("--mcp-setup") {
        return mcp::server::setup_main(&args[1..]);
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(mcp::server::serve_main(
            &args[1..],
            env!("CARGO_PKG_VERSION"),
        ))
}

#[cfg(not(feature = "mcp"))]
fn mcp_mode(_args: &[String]) -> anyhow::Result<()> {
    anyhow::bail!("this IronTeams build has no MCP server (see docs/mcp.md)")
}

fn main() -> anyhow::Result<()> {
    start_timing::init();
    // Before any thread exists: two malloc arenas instead of one per thread (`malloc_arenas`).
    malloc_arenas::limit();
    // Then Velopack's install, update and uninstall hooks run (and exit) here. An update an
    // earlier run downloaded is applied at a plain start (it restarts the app on the new
    // version) unless `updater::apply_at_start` says no; otherwise on "Restart to update" or quit.
    velopack::VelopackApp::build()
        .set_auto_apply_on_startup(updater::apply_at_start(
            &std::env::args().skip(1).collect::<Vec<_>>(),
        ))
        .run();
    // reqwest is built without a TLS provider of its own (one provider, ring, for the whole
    // app), so it is installed before anything can build an HTTP client.
    teams_proto::client::install_crypto_provider();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--report-problem") {
        return report_problem(&args[1..]);
    }
    if matches!(
        args.first().map(String::as_str),
        Some("--mcp-serve" | "--mcp-setup")
    ) {
        return mcp_mode(&args);
    }
    if args.first().map(String::as_str) == Some("--self-check") {
        return updater::self_check::run(args.iter().any(|a| a == "--packaged"));
    }
    if args.first().map(String::as_str) == Some(desktop_cards::HOST_ARG) {
        // The notification cards on the desktop (`desktop_cards`): the app reads stdout, so the
        // log goes to stderr.
        configure_fonts();
        tracing_subscriber::fmt()
            .with_writer(std::io::stderr)
            .with_env_filter(
                compat::var("IRONTEAMS_LOG")
                    .ok()
                    .and_then(|v| tracing_subscriber::EnvFilter::try_new(v).ok())
                    .unwrap_or_else(|| "warn".into()),
            )
            .init();
        return desktop_cards::host::run();
    }
    if args.iter().any(|a| a == "--call-demo") {
        // SAFETY: called at the start of main, before any other thread exists.
        unsafe { std::env::set_var("IRONTEAMS_DEMO", "1") };
        unsafe { std::env::set_var("IRONTEAMS_CALL_DEMO", "1") };
    }
    // One IronTeams window per account (`instance::account_dir`): a second launch for an account
    // that runs asks its window to come forward and exits, or waits while the old process of an
    // account switch lets go. Another account can open next to it (`--account <x> --window`). Before anything
    // reads the config, the store or the keyring. The log is not up yet; `lock_error` is
    // reported once it is.
    // A Teams link in the arguments (`ironteams msteams:/l/...`, what the desktop passes for a
    // `msteams:` link): the running instance is handed it, or this one opens it once it is up.
    let link = args.iter().find(|a| teams_link::is_link_arg(a)).cloned();
    let (mut single, lock_error) = match single_instance(link.as_deref(), &args) {
        Ok(Some(instance::Acquired::Activated(reply))) => {
            // The log belongs to the running instance (a newer one logs its answer): one line
            // on stderr for a launch from a terminal.
            let this = env!("CARGO_PKG_VERSION");
            match reply {
                Some(r) => eprintln!(
                    "IronTeams {} is running and came forward ({:?}); this is {this}",
                    r.version, r.answer
                ),
                None => eprintln!(
                    "IronTeams is running and came forward; it is a build that cannot hand over to \
                     {this}: quit it and start IronTeams again to use {this}"
                ),
            }
            return Ok(());
        }
        Ok(Some(instance::Acquired::Primary(held))) => (Some(held), None),
        Ok(None) => (None, None),
        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
            return Err(anyhow::anyhow!("IronTeams is already running: {e}"));
        }
        Err(e) => (None, Some(e)),
    };
    configure_fonts();
    // Demo mode keeps its hands off the real data folder, so it logs to stdout as before.
    let logs_dir = session::Paths::new()
        .ok()
        .filter(|_| compat::var_os("IRONTEAMS_DEMO").is_none())
        .map(|paths| paths.data_dir.join("logs"));
    logging::init(logs_dir.as_deref());
    logging::log_start(logs_dir.as_deref().and_then(std::path::Path::parent));
    // Crash reports: this run's id and the panic and freeze hooks (they write nothing before the
    // account is bound). Not in demo mode, which has no logs folder.
    if let Some(data_dir) = logs_dir.as_deref().and_then(std::path::Path::parent) {
        backend::reports::crash::early_init(data_dir);
    }
    match (&single, lock_error) {
        (Some(held), _) => {
            tracing::info!("instance: this is the only IronTeams on this data folder");
            if let Some(t) = held.took_over() {
                tracing::info!(
                    from = %t.from,
                    to = env!("CARGO_PKG_VERSION"),
                    waited_ms = u64::try_from(t.waited.as_millis()).unwrap_or(u64::MAX),
                    "instance: took over from an older version that quit for this one"
                );
            }
        }
        // The data folder cannot be locked (a read-only folder, a file system without locks):
        // start anyway, as before the lock existed.
        (None, Some(e)) => tracing::warn!(error = %e, "instance: no lock, starting without it"),
        (None, None) => {}
    }
    // Before anything opens the store, the session or the preferences: the first run after the
    // rename from kelma moves the old directories.
    compat::migrate_legacy_dirs();
    // The preferences are written on a thread of their own from now on, never on the UI thread
    // (issue #287); the quit waits for them (`flush_files` below).
    appearance::deferred::write_in_background();
    // After a relaunch the old process named the account to open: apply it to the config before
    // anything reads the config to sign in. Demo mode never touches the real data.
    if compat::var_os("IRONTEAMS_DEMO").is_none()
        && let Ok(paths) = session::Paths::new()
    {
        relaunch::apply_args(&paths, &args);
        // Which account this window runs, in its title, tray entry and notifications.
        if let Ok(cfg) = paths.load_config() {
            support::account_tag::set(support::account_tag::of(
                &cfg,
                session::window_account().is_some(),
            ));
            // The account crash reports are kept for; a panic before this is not captured.
            backend::reports::crash::bind_account(
                &cfg.account,
                backend::reports::crash::report::AccountKind::of(
                    cfg.is_personal(),
                    support::account_tag::is_guest(),
                ),
            );
        }
    }
    // `--reset-theme`: the default theme choice, no theme for the active account, the call theme
    // as the app's and no fonts, before any window reads them (custom themes stay). After the
    // relaunch arguments, so the account is the one this start opens.
    if args.iter().any(|a| a == "--reset-theme")
        && compat::var_os("IRONTEAMS_DEMO").is_none()
        && let Ok(paths) = session::Paths::new()
    {
        let account = paths.load_config().ok().map(|c| c.account);
        match backend::settings::reset_theme_files(&paths.config_dir, account.as_deref()) {
            Ok(()) => tracing::info!("theme reset (--reset-theme)"),
            Err(e) => tracing::warn!(error = %e, "could not reset the theme"),
        }
    }
    // `--reset-look`: Classic with no changes in `styles.json`, before any window reads it (custom
    // styles stay), for a look that made the window unusable.
    if args.iter().any(|a| a == "--reset-look")
        && compat::var_os("IRONTEAMS_DEMO").is_none()
        && let Ok(paths) = session::Paths::new()
    {
        match backend::settings::reset_look_files(&paths.config_dir) {
            Ok(()) => tracing::info!("look reset (--reset-look)"),
            Err(e) => tracing::warn!(error = %e, "could not reset the look"),
        }
    }
    // Before anything talks to the desktop portal: it registers the app id only for an installed
    // desktop file, and nothing installs one for a cargo run or the AppImage.
    #[cfg(target_os = "linux")]
    desktop_entry::ensure(APP_ID);
    // Voice messages and video clips use an ffmpeg the user downloaded (Linux), when there is one.
    #[cfg(target_os = "linux")]
    {
        if let Ok(paths) = session::Paths::new() {
            voice::set_downloaded_ffmpeg(backend::ffmpeg_tool::installed_path(&paths.data_dir));
        }
    }
    // Before anything opens the store or the config: a new version backs up the old data, and
    // the crash-loop guard counts this start. Demo mode keeps its hands off the real data.
    let data_dir = session::Paths::new()
        .ok()
        .filter(|_| compat::var_os("IRONTEAMS_DEMO").is_none())
        .map(|paths| {
            // A window of its own ("Open in new window") starts next to the main window, which
            // has done all of this for this version already: two processes must not back up,
            // count or move the shared data at once.
            if session::window_account().is_none() {
                let version = env!("CARGO_PKG_VERSION");
                match updater::backup::on_start(&paths, version) {
                    Ok(updater::backup::Outcome::Nothing) => {}
                    Ok(done) => tracing::info!(?done, "data of the previous version saved"),
                    Err(e) => tracing::warn!(error = %e, "could not back up the data"),
                }
                updater::guard::start(&paths.data_dir, version);
                // Before the engine: the cache older versions shared between accounts moves into
                // the active account's folder (a rename; nothing is deleted if it fails). After the
                // instance lock, so two processes never move it at once, and after `apply_args`, so
                // the account a relaunch named is the one it moves into.
                if let Ok(cfg) = paths.load_config() {
                    backend::migrate_shared_cache(&paths.cache_dir, &cfg.active_token_key());
                }
                // The old MCP allowlist enables nothing in the new model: it moves away, and the
                // engine tells the user once (backend::mcp_access).
                match mcp::migrate_legacy_allowlist(&paths.config_dir) {
                    Ok(Some(labels)) => backend::set_migrated(labels),
                    Ok(None) => {}
                    Err(e) => tracing::warn!(error = %e, "could not move the old MCP allowlist"),
                }
            }
            paths.data_dir
        });

    // Software rendering keeps memory low (docs/adr/0001-ui-toolkit.md). The GPU renderer
    // (femtovg) is a Settings choice or IRONTEAMS_RENDERER=femtovg; when it cannot start, the
    // software one runs (renderer.rs).
    let wanted = renderer::wanted(support::quiet::load_prefs().renderer);
    // IRONTEAMS_DESKTOP_CALL=off turns the desktop call window off for this run.
    ui::desktop_call::read_switch(compat::var_os("IRONTEAMS_DESKTOP_CALL").as_deref());
    renderer::record(renderer::start(wanted, |name| {
        let selector = slint::BackendSelector::new()
            .backend_name("winit".into())
            .renderer_name(name.into())
            // The desktop call window's attributes (no focus, above other apps, out of screen
            // captures). Every other window keeps its own: the hook only acts while that window
            // is being made (ui/desktop_call.rs).
            .with_winit_window_attributes_hook(ui::desktop_call::window_attributes);
        // A Wayland session gets an X11 window by default, for file drag and drop (x11_window.rs).
        #[cfg(target_os = "linux")]
        let selector = x11_window::with_x11_if_wanted(selector);
        selector.select()
    })?);
    // The desktop file is named after the app id (inside Flatpak too), so the window uses it.
    let _ = slint::set_xdg_app_id(std::env::var("FLATPAK_ID").unwrap_or_else(|_| APP_ID.into()));
    // The ScreenCast, RemoteDesktop and Camera dialogs name IronTeams, not the terminal it ran from.
    #[cfg(feature = "calls")]
    calling::video::portal::set_host_app_id(APP_ID);

    let window = AppWindow::new()?;
    window.set_account_tag(support::account_tag::get().into());
    window.set_account_guest(support::account_tag::is_guest());
    composer::wire(&window);
    if let Ok(view) = compat::var("IRONTEAMS_VIEW") {
        window.set_view(view.into());
    }
    let ui = UiHandle::new(window.as_weak());
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Cmd>();
    // A second launch raises this window, and opens the Teams link it was given, if any. The
    // listener runs on its own thread, so the request is handed to the UI thread and the engine.
    // A newer version that starts (an installer that launched it while this one ran) takes over:
    // this one quits the normal way, unless a call is on (`instance::answer`).
    if let Some(held) = single.as_mut() {
        let weak = window.as_weak();
        let links = tx.clone();
        let notices = ui.clone();
        if let Err(e) = held.listen(move |request, launch| {
            let running = env!("CARGO_PKG_VERSION");
            let answer = instance::answer(running, launch, || call_in_progress(&weak));
            tracing::info!(
                running,
                launch = launch.unwrap_or("not sent"),
                ?answer,
                "instance: a second launch"
            );
            if answer == instance::Answer::Yield {
                HANDED_OVER.store(true, Ordering::SeqCst);
                tracing::info!("instance: quitting for the newer version, which takes over");
                let _ = slint::invoke_from_event_loop(|| {
                    let _ = slint::quit_event_loop();
                });
                return answer;
            }
            if answer == instance::Answer::StayInCall {
                notices.info(
                    "A newer version of IronTeams was installed. After the call, quit IronTeams \
                     and open it again to use it."
                        .into(),
                );
            }
            if let instance::Request::Open(url) = request {
                let _ = links.send(Cmd::OpenLink(url));
            }
            let _ = weak.upgrade_in_event_loop(|w| tray_wiring::show_and_raise(&w));
            answer
        }) {
            tracing::warn!(error = %e, "instance: not listening, a second launch cannot raise this window");
        }
    }
    // The link this launch was given waits in the queue until the engine is up.
    if let Some(url) = link {
        let _ = tx.send(Cmd::OpenLink(url));
    }
    let window_status = window_watch::install();

    macro_rules! cmd {
        ($cb:ident, || $e:expr) => {{
            let tx = tx.clone();
            window.$cb(move || {
                let _ = tx.send($e);
            });
        }};
        ($cb:ident, |$($a:ident),*| $e:expr) => {{
            let tx = tx.clone();
            window.$cb(move |$($a),*| {
                let _ = tx.send($e);
            });
        }};
    }
    cmd!(on_retry_login, || Cmd::RetryLogin);
    // Not a command: the sign-in that waits for it does not read the command queue.
    window.on_sign_in_browser(fresh_sign_in::pick_browser);
    window.on_sign_in_personal(fresh_sign_in::pick_personal);
    window.on_sign_in_work(fresh_sign_in::pick_work);
    cmd!(on_select_chat, |id| Cmd::SelectChat(id.into()));
    cmd!(on_select_channel, |id, title| Cmd::SelectChannel(
        id.into(),
        title.into()
    ));
    cmd!(on_toggle_team, |i| Cmd::ToggleTeam(i.max(0) as usize));
    cmd!(on_toggle_favorite, |id| Cmd::ToggleFavorite(id.into()));
    cmd!(on_set_filter, |f| Cmd::SetFilter(f.into()));
    cmd!(on_search, |q| Cmd::Search(q.into()));
    cmd!(on_typing_tick, || Cmd::TypingTick);
    cmd!(on_load_older, || Cmd::LoadOlder);
    cmd!(on_load_newer, || Cmd::LoadNewer);
    cmd!(on_rows_shown, |top, bottom| Cmd::RowsShown(
        top.into(),
        bottom.into()
    ));
    cmd!(on_react, |id, key| Cmd::React(id.into(), key.into()));
    cmd!(on_reply, |id| Cmd::Reply(id.into()));
    cmd!(on_cancel_reply, || Cmd::CancelReply);
    // The editor of a sent message, in the message's row (`EditStore`), sends what the composer's
    // own callbacks send.
    {
        let edit = window.global::<EditStore>();
        let t = tx.clone();
        edit.on_save(move |text| {
            let _ = t.send(Cmd::SaveEdit(text.into()));
        });
        let t = tx.clone();
        edit.on_cancel(move || {
            let _ = t.send(Cmd::CancelReply);
        });
        let t = tx.clone();
        edit.on_draft_edited(move |text| {
            let _ = t.send(Cmd::DraftEdited(text.into()));
        });
        let t = tx.clone();
        edit.on_emoji_used(move |e| {
            let _ = t.send(Cmd::EmojiUsed(e.into()));
        });
        let t = tx.clone();
        edit.on_skin_tone_changed(move |tone| {
            let _ = t.send(Cmd::SetSkinTone(tone.clamp(0, 5) as u8));
        });
    }
    cmd!(on_edit, |id| Cmd::Edit(id.into()));
    cmd!(on_delete, |id| Cmd::Delete(id.into()));
    // Until sign-in is done the backend loop is busy signing in and reads no commands, so a link
    // on the sign-in page (the device-code address) opens here instead of through it.
    {
        let tx = tx.clone();
        let weak = window.as_weak();
        window.on_open_url(move |u| {
            let signing_in = weak
                .upgrade()
                .is_some_and(|w| w.get_login_state() != "ready");
            if signing_in && is_web_url(&u) {
                let _ = external::open(u.as_str());
                return;
            }
            let _ = tx.send(Cmd::OpenUrl(u.into()));
        });
    }
    cmd!(on_open_thread, |id| Cmd::OpenThread(id.into()));
    cmd!(on_close_thread, || Cmd::CloseThread);
    cmd!(on_attach_image, || Cmd::AttachImage);
    cmd!(on_attach_file, || Cmd::AttachFile);
    cmd!(on_copy_link, |id| Cmd::CopyLink(id.into()));
    cmd!(on_toggle_save, |id| Cmd::ToggleSave(id.into()));
    cmd!(on_pin, |id| Cmd::Pin(id.into()));
    cmd!(on_mark_unread, |id| Cmd::MarkUnread(id.into()));
    cmd!(on_forward_begin, |id| Cmd::ForwardBegin(Some(id.into())));
    cmd!(on_forward_begin_selected, || Cmd::ForwardBegin(None));
    cmd!(on_forward_search, |q| Cmd::ForwardSearch(q.into()));
    cmd!(on_forward_toggle, |id| Cmd::ForwardToggle(id.into()));
    cmd!(on_forward_send, |note| Cmd::ForwardSend(note.into()));
    cmd!(on_forward_cancel, || Cmd::ForwardCancel);
    cmd!(on_select_begin, |id| Cmd::SelectBegin(id.into()));
    cmd!(on_toggle_select, |id| Cmd::ToggleSelect(id.into()));
    cmd!(on_select_cancel, || Cmd::SelectCancel);
    cmd!(on_at_bottom_changed, |b| Cmd::AtBottom(b));
    cmd!(on_retry_send, |id| Cmd::RetrySend(id.into()));
    cmd!(on_discard_send, |id| Cmd::DiscardSend(id.into()));
    cmd!(on_mark_chat_unread, |id| Cmd::MarkChatUnread(id.into()));
    cmd!(on_mark_all_read, || Cmd::MarkAllRead);
    // "Jump to newest" (the button, End in a window anchored on an older message).
    cmd!(on_jump_to_newest, || Cmd::JumpNewest);
    ui::install_local(&window);
    cmd!(on_activity_refresh, || Cmd::Activity(ActivityCmd::Refresh));
    cmd!(on_activity_select, |id| Cmd::Activity(ActivityCmd::Select(
        id.into()
    )));
    cmd!(on_activity_set_filter, |f| Cmd::Activity(
        ActivityCmd::SetFilter(f.into())
    ));
    cmd!(on_activity_search, |q| Cmd::Activity(ActivityCmd::Search(
        q.into()
    )));
    cmd!(on_activity_mark, |id, read| Cmd::Activity(
        ActivityCmd::MarkRead(id.into(), read)
    ));
    cmd!(on_activity_mark_all, || Cmd::Activity(
        ActivityCmd::MarkAllRead
    ));
    cmd!(on_activity_go_to, || Cmd::Activity(ActivityCmd::GoTo));
    cmd!(on_activity_reply, |t| Cmd::Activity(ActivityCmd::Reply(
        t.into()
    )));
    cmd!(on_set_enter_sends, |on| Cmd::SetEnterSends(on));
    cmd!(on_draft_edited, |text| Cmd::DraftEdited(text.into()));
    cmd!(on_emoji_used, |e| Cmd::EmojiUsed(e.into()));
    cmd!(on_paste_image, || Cmd::PasteImage);
    cmd!(on_remove_attachment, |i| Cmd::RemoveAttachment(
        i.max(0) as usize
    ));
    cmd!(on_skin_tone_changed, |t| Cmd::SetSkinTone(
        t.clamp(0, 5) as u8
    ));
    {
        let tx = tx.clone();
        let weak = window.as_weak();
        window.on_send(move |text| {
            let subject = weak
                .upgrade()
                .map(|w| w.get_post_subject().to_string())
                .unwrap_or_default();
            if weak.upgrade().is_some_and(|w| w.get_important()) {
                let _ = tx.send(Cmd::SetImportant(true));
            }
            if weak.upgrade().is_some_and(|w| w.get_urgent()) {
                let _ = tx.send(Cmd::SetUrgent(true));
            }
            let _ = tx.send(Cmd::Send(text.into(), subject));
        });
    }
    {
        let tx = tx.clone();
        window.global::<SendStore>().on_command(move |name, arg| {
            if let Some(c) = backend::ScheduledCmd::parse(&name, &arg) {
                let _ = tx.send(Cmd::Scheduled(c));
            }
        });
    }
    ui::install_calendar(&window, tx.clone());
    ui::install_apps(&window, tx.clone());
    ui::message_toast::install(&window, tx.clone());
    ui::settings::install_system(&window, tx.clone());
    snippets::install_system(&window);
    ui::tickets::install(&window, tx.clone());
    shortcut_keys::install_system(&window);
    ui::topbar::install(&window, session::Paths::new().ok().map(|p| p.config_dir));
    #[cfg(feature = "calls")]
    ui::call_direct::install(&window, tx.clone());
    #[cfg(feature = "calls")]
    ui::calls_page::install(&window, tx.clone());
    ui::install_composer_apps(&window, tx.clone());
    ui::mcp_access::install(&window, tx.clone());
    ui::install_voice(&window, tx.clone());
    ui::install_dictation(&window, tx.clone());
    // The message box in use: the open chat's, the split pane's or the pop-out window's.
    ui::popout::install(&window, tx.clone());
    ui::install_clip(&window, tx.clone());
    loop_compose::wire(&window, tx.clone());
    {
        let tx = tx.clone();
        window.global::<FindStore>().on_command(move |name, arg| {
            if let Some(c) = backend::FindCmd::parse(&name, &arg) {
                let _ = tx.send(Cmd::Find(c));
            }
        });
    }
    ui::pickers::install(&window, tx.clone());
    {
        let tx = tx.clone();
        window.global::<PeopleStore>().on_command(move |name, arg| {
            if let Some(c) = backend::PeopleCmd::parse(&name, &arg) {
                let _ = tx.send(Cmd::People(c));
            }
        });
    }
    {
        let tx = tx.clone();
        window.global::<RemindStore>().on_command(move |name, arg| {
            if let Some(c) = backend::RemindCmd::parse(&name, &arg) {
                let _ = tx.send(Cmd::Remind(c));
            }
        });
    }
    {
        let tx = tx.clone();
        window
            .global::<WaitingStore>()
            .on_command(move |name, arg| {
                if let Some(c) = backend::WaitingCmd::parse(&name, &arg) {
                    let _ = tx.send(Cmd::Waiting(c));
                }
            });
    }
    {
        let tx = tx.clone();
        window
            .global::<MeetingOptionsStore>()
            .on_command(move |name, arg| {
                if let Some(c) = backend::MeetingOptionsCmd::parse(&name, &arg) {
                    let _ = tx.send(Cmd::MeetingOptions(c));
                }
            });
    }
    {
        let tx = tx.clone();
        window.global::<ChatNoteStore>().on_edited(move |text| {
            let _ = tx.send(Cmd::NoteEdited(text.into()));
        });
    }
    {
        let tx = tx.clone();
        window.global::<ListStore>().on_command(move |name, arg| {
            if let Some(c) = backend::ListsCmd::parse(&name, &arg) {
                let _ = tx.send(Cmd::Lists(c));
            }
        });
    }
    {
        let tx = tx.clone();
        window
            .global::<ChannelStore>()
            .on_command(move |name, arg| {
                if let Some(c) = backend::ChannelCmd::parse(&name, &arg) {
                    let _ = tx.send(Cmd::Channels(c));
                }
            });
    }
    {
        let tx = tx.clone();
        window.global::<TeamsStore>().on_command(move |name, arg| {
            if let Some(c) = backend::TeamsCmd::parse(&name, &arg) {
                let _ = tx.send(Cmd::Teams(c));
            }
        });
    }
    {
        let tx = tx.clone();
        let weak = window.as_weak();
        window.global::<MediaStore>().on_command(move |name, arg| {
            // "Preview" on a theme or look chip in a message (a chat popout forwards its commands
            // here): theme-preview and style-preview.
            if let Some(w) = weak.upgrade()
                && ui::settings::route_theme_preview(&w, &name, &arg)
            {
                return;
            }
            if let Some(c) = backend::MediaCmd::parse(&name, &arg) {
                let _ = tx.send(Cmd::Media(c));
            }
        });
    }
    {
        // The "Save as" format menu's answer: the label picked, or "" for a cancel.
        let tx = tx.clone();
        window.global::<SaveFormatStore>().on_pick(move |label| {
            let _ = tx.send(Cmd::Media(backend::MediaCmd::SaveFormat(label.to_string())));
        });
    }
    {
        let tx = tx.clone();
        window.global::<GifStore>().on_command(move |name, arg| {
            if let Some(c) = backend::GifCmd::parse(&name, &arg) {
                let _ = tx.send(Cmd::Gif(c));
            }
        });
    }
    {
        let tx = tx.clone();
        window.global::<EngageStore>().on_command(move |name, arg| {
            if let Some(c) = backend::EngageCmd::parse(&name, &arg) {
                let _ = tx.send(Cmd::Engage(c));
            }
        });
    }
    ui::call::wire(&window);
    {
        let tx = tx.clone();
        window.global::<CallStore>().on_command(move |name, arg| {
            if let Some(c) = backend::call::CallCmd::parse(&name, &arg) {
                let _ = tx.send(Cmd::Call(c));
            }
        });
    }
    {
        let tx = tx.clone();
        window.global::<DriveStore>().on_command(move |name, arg| {
            if let Some(c) = backend::DriveCmd::parse(&name, &arg) {
                let _ = tx.send(Cmd::Drive(c));
            }
        });
    }
    {
        let tx = tx.clone();
        ui::viewer::wire(&window, move |c| {
            let _ = tx.send(c);
        });
    }
    {
        let weak = window.as_weak();
        window.on_dismiss_banner(move || {
            if let Some(w) = weak.upgrade() {
                w.set_banner(slint::SharedString::new());
                w.set_banner_action(slint::SharedString::new());
                w.set_banner_browser_help(false);
                w.set_banner_info(false);
            }
        });
    }
    ui::wire_saved_banner(&window);
    {
        let weak = window.as_weak();
        window.on_copy_code(move || {
            if let Some(w) = weak.upgrade()
                && let Ok(mut cb) = arboard::Clipboard::new()
            {
                let _ = cb.set_text(w.get_user_code().to_string());
            }
        });
    }
    {
        let weak = window.as_weak();
        window.on_copy_login_report(move || {
            if let Some(w) = weak.upgrade()
                && let Ok(mut cb) = arboard::Clipboard::new()
            {
                // A policy block's report, else the raw error ("Show details" on the error screen).
                let report = w.get_login_report();
                let text = if report.is_empty() {
                    w.get_login_error()
                } else {
                    report
                };
                let _ = cb.set_text(text.to_string());
            }
        });
    }

    // Files dropped on the window become attachments. winit reports one event per file. Wayland has
    // no drop events in winit 0.30, so this only fires on X11, Windows and macOS (on a Wayland
    // session the window runs on X11 by default, `x11_window.rs`). Right clicks are
    // counted for the message under the pointer (`right_click_released`); a press first closes
    // the menus it is outside of (`pointer_pressed`).
    {
        use slint::winit_030::winit::event::{ElementState, MouseButton, WindowEvent};
        use slint::winit_030::{EventResult, WinitWindowAccessor};
        let tx = tx.clone();
        let weak = window.as_weak();
        let cursor = std::cell::Cell::new(slint::LogicalPosition::default());
        let shortcuts = key_layout::Shortcuts::default();
        // The left button for selecting across messages (`msg_select`).
        let left = msg_select::Pointer::default();
        window.window().on_winit_window_event(move |win, event| {
            // Ctrl+V and every other shortcut by the key's place on a non-Latin layout.
            if shortcuts.event(win, event) == EventResult::PreventDefault {
                return EventResult::PreventDefault;
            }
            if let WindowEvent::CursorMoved { position, .. } = event {
                let p = position.to_logical::<f32>(f64::from(win.scale_factor()));
                cursor.set(slint::LogicalPosition::new(p.x, p.y));
                if let Some(w) = weak.upgrade() {
                    left.moved(&w.global::<MsgSelect>(), cursor.get());
                }
            }
            if let WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button,
                ..
            } = event
                && let Some(w) = weak.upgrade()
            {
                pointer_pressed(&w, cursor.get());
                // After `pointer_pressed`: a press outside the message menu has closed it.
                if *button == MouseButton::Left {
                    left.pressed(&w.global::<MsgSelect>(), cursor.get(), w.get_menu_open());
                }
            }
            if let WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Right,
                ..
            } = event
                && let Some(w) = weak.upgrade()
            {
                right_click_released(&w);
            }
            // A drag (a text selection) is no click: the text keeps the focus, so its selection
            // stays for Ctrl+C.
            if let WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } = event
                && let Some(w) = weak.upgrade()
                && !left.released(&w.global::<MsgSelect>())
            {
                left_click_released(&w);
            }
            // The mouse's own Back and Forward buttons move through the history like the arrows.
            if let WindowEvent::MouseInput {
                state: ElementState::Released,
                button: button @ (MouseButton::Back | MouseButton::Forward),
                ..
            } = event
                && let Some(w) = weak.upgrade()
            {
                let name = if *button == MouseButton::Back {
                    "back"
                } else {
                    "forward"
                };
                w.global::<TopBarStore>()
                    .invoke_command(name.into(), "".into());
            }
            if matches!(event, WindowEvent::Focused(_)) {
                window_watch::focus_changed(weak.clone());
            }
            // A file dragged over the window shows the chat's drop zone until it leaves or drops.
            if let Some(over) = file_hover::of(event)
                && let Some(w) = weak.upgrade()
            {
                w.set_file_hover(over);
            }
            if let WindowEvent::DroppedFile(path) = event {
                // On the OneDrive view a drop uploads; elsewhere it attaches to the message.
                let on_drive = weak.upgrade().is_some_and(|w| w.get_view() == "onedrive");
                let _ = tx.send(if on_drive {
                    Cmd::Drive(backend::DriveCmd::Drop(path.clone()))
                } else {
                    Cmd::AddFile(path.clone())
                });
            }
            EventResult::Propagate
        });
    }

    // Saved size and position, and the active account's last chat and collapsed teams; demo mode
    // neither restores nor saves. The account is the one the config names now, after any
    // account chosen on the command line was applied to it.
    let _window_state_timers = window_state::install(
        &window,
        compat::var_os("IRONTEAMS_DEMO").is_none(),
        &window_state::active_account_key(),
        tx.clone(),
    );
    let hidden = args.iter().any(|a| a == "--hidden");
    // A minute in the event loop: this start was clean (the crash-loop guard).
    let healthy_timer = slint::Timer::default();
    let relaunch_dir = data_dir.clone();
    if let Some(dir) = data_dir {
        healthy_timer.start(
            slint::TimerMode::SingleShot,
            updater::guard::HEALTHY_AFTER,
            move || updater::guard::healthy_in(&dir),
        );
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    rt.spawn(app_main(ui, rx, window_status));
    // The crash reports earlier runs left: in the background, without waiting for sign-in.
    rt.spawn(backend::reports::crash::send_pending_at_start());
    #[cfg(debug_assertions)]
    crash_test::arm(rt.handle());
    // Keys that work while another app is in front (Settings > Shortcuts). After the runtime:
    // the Wayland portal session runs on it. On the UI thread: Windows delivers the keys to this
    // thread's message loop, macOS to the main run loop.
    global_keys::install(&window, rt.handle().clone());
    // SIGTERM and SIGINT quit like the tray's Quit, so the shutdown below and `log_exit` run.
    if let Err(e) = shutdown_signal::install(rt.handle(), |_| {
        let _ = slint::invoke_from_event_loop(|| {
            let _ = slint::quit_event_loop();
        });
    }) {
        tracing::warn!(error = %e, "could not listen for SIGTERM and SIGINT");
    }
    // The first turn of the event loop has the window up.
    slint::Timer::single_shot(std::time::Duration::ZERO, || {
        start_timing::mark(start_timing::Stage::WindowShown);
    });
    // Tray, close-to-tray and the event loop (stays up with the window hidden).
    tray_wiring::run(&window, hidden)?;
    window_state::finish(&window);
    // A downloaded update is installed once this process has exited. Not when IronTeams starts
    // again right away (an account switch, a restart): the new process applies it at its start
    // (`updater::apply_at_start`), and an updater waiting here would meet it.
    // Nor when a newer version that started took over: it is installed already, and an older
    // download must not go over it.
    if HANDED_OVER.load(Ordering::SeqCst) {
        tracing::info!("quitting for a newer version: no downloaded update is applied");
    } else if !relaunch::requested() {
        ui::settings::apply_update_on_quit();
    }
    // The engine ends a live call (the service keeps a call that was only dropped for its keepAlive,
    // 45 minutes), writes a draft typed just before closing and takes this device out of
    // presence. Waiting is bounded: a request that hangs does not hold the exit.
    if ENGINE_UP.load(Ordering::SeqCst) {
        let (done, finished) = QuitDone::new();
        if tx.send(Cmd::Quit(done)).is_ok() {
            // The timer is made inside the runtime.
            let waited = rt.block_on(async { tokio::time::timeout(QUIT_WITHIN, finished).await });
            if waited.is_err() {
                tracing::warn!("quitting: the engine did not finish in time");
            }
        }
    } else {
        // Still signing in: there is no call.
        tracing::info!(call_ended = false, "quitting");
    }
    // The shapes drift detection saw since the last save (a blocking call, small files).
    backend::drift_store::save_now();
    rt.shutdown_timeout(std::time::Duration::from_millis(500));
    // The preferences saved last (Settings, the tray's Focus) are on disk before the exit.
    appearance::deferred::flush_files();
    // Just before the clean exit line: a crash report of this run is not fatal.
    backend::reports::crash::clean_exit();
    // Quitting on purpose is not a crash, however soon after the start (the crash-loop guard
    // counts a marker still set 60 s in as an unclean run; three quick quits paused updates).
    // (A window of its own never counted its start, `session::window_account`.)
    if let Some(dir) = relaunch_dir.as_deref()
        && session::window_account().is_none()
    {
        updater::guard::healthy_in(dir);
    }
    logging::log_exit();
    // Last: the next process may take the data now. When Settings asked for a relaunch (an
    // account switch, a restart) this also starts it, with the guard marked healthy first.
    relaunch::run_if_requested(relaunch_dir.as_deref(), single);
    Ok(())
}

/// Whether a call is on in this window (the pre-join screen through reconnecting), asked from the
/// instance listener's thread. A window that does not answer within a second counts as in a call:
/// a newer version taking over must never drop one.
fn call_in_progress(weak: &slint::Weak<AppWindow>) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    let asked = weak.upgrade_in_event_loop(move |w| {
        let phase = w.global::<CallStore>().get_phase();
        let _ = tx.send(!matches!(phase.as_str(), "" | "ended"));
    });
    asked.is_err()
        || rx
            .recv_timeout(std::time::Duration::from_secs(1))
            .unwrap_or(true)
}

/// Takes the lock of the account this start runs (see `instance`), or hands `link` (a Teams link
/// the launch was given) to the window that runs it. `None` in demo mode, which runs next to the
/// real app and never touches its data.
fn single_instance(
    link: Option<&str>,
    args: &[String],
) -> std::io::Result<Option<instance::Acquired>> {
    if compat::var_os("IRONTEAMS_DEMO").is_some() {
        return Ok(None);
    }
    let paths = session::Paths::new().map_err(|e| std::io::Error::other(e.to_string()))?;
    let key = relaunch::start_key(&paths, args);
    instance::acquire(
        &instance::account_dir(&paths.data_dir, &key),
        instance::WAIT,
        link,
    )
    .map(Some)
}

#[cfg(test)]
mod app_id_tests {
    use super::APP_ID;

    #[test]
    fn the_app_id_names_the_flatpak_and_every_packaged_file() {
        let manifest =
            include_str!("../../../packaging/flatpak/io.github.mohamedeslam04.ironteams.yml");
        assert!(manifest.contains(&format!("app-id: {APP_ID}\n")));
        assert!(
            APP_ID.split('.').count() >= 2,
            "the portal refuses `ironteams`"
        );
        let desktop = include_str!("../../../packaging/io.github.mohamedeslam04.ironteams.desktop");
        assert!(desktop.contains(&format!("\nIcon={APP_ID}\n")));
        assert!(
            desktop.contains(&format!("\nStartupWMClass={APP_ID}\n")),
            "the X11 window class is the app id"
        );
        let metainfo =
            include_str!("../../../packaging/io.github.mohamedeslam04.ironteams.metainfo.xml");
        assert!(metainfo.contains(&format!("<id>{APP_ID}</id>")));
        assert!(metainfo.contains(&format!(
            "<launchable type=\"desktop-id\">{APP_ID}.desktop</launchable>"
        )));
    }
}

#[cfg(test)]
mod sign_in_link_tests {
    use super::is_web_url;

    #[test]
    fn only_web_addresses_open_from_the_sign_in_page() {
        assert!(is_web_url("https://login.microsoft.com/device"));
        assert!(is_web_url("http://example.com"));
        assert!(!is_web_url("kelma-file:docx:https://x"));
        assert!(!is_web_url("tel:+20100"));
        assert!(!is_web_url(""));
    }
}
