//! A host window: one browser process with its own profile, one `--app` window, one CDP
//! session to its page.

use crate::cdp::{Cdp, Event};
use crate::shim::{
    self, AppEvent, AuthRequest, FrameContext, HostRequest, ReplyTo, SdkError, ShimConfig,
    TokenRequest,
};
use crate::{Error, Result, browser};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, oneshot, watch};

pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// Answers `authentication.getAuthToken`: `Ok(access token)` or `Err(reason shown to the app)`.
/// IronTeams's UI plugs `teams_proto`'s auth broker in here. It is only called for requests that
/// passed [`shim::check_token_request`], so `resources` holds exactly the one resource to mint.
pub type TokenCallback =
    Arc<dyn Fn(TokenRequest) -> BoxFuture<std::result::Result<String, String>> + Send + Sync>;

/// Answers the meeting calls the shim hands on ([`HostRequest`]: share to the stage, stop, the
/// sharing state) with the teams-js result or an SDK error.
pub type HostCallback =
    Arc<dyn Fn(HostRequest) -> BoxFuture<std::result::Result<Value, SdkError>> + Send + Sync>;

/// Answers `window.ironteams.invoke(payload)` calls from the page.
pub type BridgeHandler =
    Arc<dyn Fn(BridgeCall) -> BoxFuture<std::result::Result<Value, String>> + Send + Sync>;

/// One `window.ironteams.invoke(payload)` call.
#[derive(Clone, Debug, PartialEq)]
pub struct BridgeCall {
    pub payload: Value,
    /// Origin of the calling page, from the CDP execution context (the page cannot fake it).
    pub origin: String,
}

/// How to open a window.
#[derive(Clone)]
pub struct WebOptions {
    /// Window title, set when each page finishes parsing (the page may change it later).
    pub title: Option<String>,
    /// Initial window size in pixels.
    pub size: Option<(u32, u32)>,
    /// The browser profile. Sign-ins and cookies persist here, separate from the user's own
    /// browser profile. See [`default_profile_dir`].
    pub profile_dir: PathBuf,
    /// Browser executable; `None` searches `$IRONTEAMS_BROWSER`, then `saved_browser`, then
    /// [`browser::CANDIDATES`] and the places browsers install themselves.
    pub browser: Option<PathBuf>,
    /// The browser the user chose in the app. Tried after `$IRONTEAMS_BROWSER`; ignored (and
    /// logged) when it is gone or cannot run, so detection goes on.
    pub saved_browser: Option<PathBuf>,
    /// TeamsJS host shim; `None` opens a plain page (the `window.ironteams` bridge still works).
    pub shim: Option<ShimConfig>,
    /// Token callback for the shim. Without one, `getAuthToken` fails.
    pub token: Option<TokenCallback>,
    /// Answers the meeting calls of a side panel or stage app; without one they get "not
    /// supported".
    pub host: Option<HostCallback>,
    /// How long to wait for the browser and its DevTools endpoint.
    pub startup_timeout: Duration,
    /// Captures the first request to this address (same scheme, host, port and path; any query
    /// or fragment) instead of sending it: the window shows [`CAPTURED_PAGE`] and
    /// [`WebWindow::captured`] returns the full address. For a sign-in that ends on a redirect
    /// carrying a code. A capturing window is a plain page: no shim, no bridge and no injected
    /// script. The address is never logged.
    pub capture: Option<String>,
}

impl WebOptions {
    pub fn new(profile_dir: impl Into<PathBuf>) -> Self {
        WebOptions {
            title: None,
            size: None,
            profile_dir: profile_dir.into(),
            browser: None,
            saved_browser: None,
            shim: None,
            token: None,
            host: None,
            startup_timeout: Duration::from_secs(20),
            capture: None,
        }
    }
}

/// What a capturing window shows once the address it waited for arrived (the window is closed
/// right after).
pub const CAPTURED_PAGE: &str = "<!doctype html><meta charset=\"utf-8\"><title>IronTeams</title>\
<p style=\"font:16px sans-serif;margin:3em;text-align:center\">Signed in. IronTeams is finishing; \
this window closes by itself.</p>";

/// The host profile under IronTeams's data directory.
pub fn default_profile_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("webhost-profile")
}

struct Inner {
    cdp: Cdp,
    session: String,
    target: String,
    shim: Mutex<Option<ShimConfig>>,
    token: Option<TokenCallback>,
    bridge: Mutex<Option<BridgeHandler>>,
    events: broadcast::Sender<AppEvent>,
    closed: watch::Sender<bool>,
    kill: Mutex<Option<oneshot::Sender<()>>>,
    /// Process group of the browser (and its launcher script).
    pgid: u32,
    exited: AtomicBool,
    /// [`WebWindow::close`] asked the browser to quit over DevTools and waits for it: the page
    /// going away behind it must not send the stop signal on top (see [`page_gone_stops`]).
    closing: AtomicBool,
    /// Execution context id -> security origin, from `Runtime.executionContextCreated`.
    contexts: Mutex<HashMap<(String, i64), String>>,
    /// [`WebOptions::capture`].
    capture: Option<String>,
    /// The captured address, once it arrived.
    captured: watch::Sender<Option<String>>,
    /// Answers meeting calls.
    host: Option<HostCallback>,
    /// Open sign-in windows (`authentication.authenticate`), by their CDP session.
    popups: Mutex<HashMap<String, Popup>>,
}

/// How long [`WebWindow::close`] waits for the browser to quit after `Browser.close` before it
/// sends the stop signal.
const CLOSE_GRACE: Duration = Duration::from_secs(3);

/// An open host window. Dropping it closes the window and stops the browser.
pub struct WebWindow {
    inner: Arc<Inner>,
}

/// Opens `url` in a new host window.
pub async fn open(url: &str, opts: WebOptions) -> Result<WebWindow> {
    let started = tokio::time::Instant::now();
    let exe = browser::find_browser_saved(opts.browser.as_deref(), opts.saved_browser.as_deref())
        .ok_or_else(|| {
        let looked_for = browser::CANDIDATES.join(", ");
        tracing::warn!(%looked_for, "webhost: no Chromium-family browser found, cannot open the window");
        Error::NoBrowser
    })?;
    tracing::info!(
        browser = %exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        shim = opts.shim.is_some(),
        capture = opts.capture.is_some(),
        "webhost: opening a window"
    );
    tokio::fs::create_dir_all(&opts.profile_dir)
        .await
        .inspect_err(
            |err| tracing::warn!(%err, "webhost: cannot create the browser profile folder"),
        )?;
    // A window closed just before may still be shutting down: give it a moment.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while browser::profile_in_use(&opts.profile_dir) {
        if tokio::time::Instant::now() >= deadline {
            tracing::warn!("webhost: the browser profile is in use by another browser");
            return Err(Error::ProfileInUse(opts.profile_dir.clone()));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let port_file = opts.profile_dir.join("DevToolsActivePort");
    match tokio::fs::remove_file(&port_file).await {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!(err = %e, "webhost: cannot remove the old DevTools port file");
            return Err(e.into());
        }
        _ => {}
    }
    // Its own process group: launchers such as /usr/bin/brave-browser are scripts that run the
    // browser as a child, so stopping only the direct child would leave the browser running.
    let mut command = tokio::process::Command::new(&exe);
    command
        .args(browser::launch_args(&opts.profile_dir, opts.size))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
        .spawn()
        .inspect_err(|err| tracing::warn!(%err, "webhost: the browser could not be started"))?;
    let pgid = child.id().ok_or_else(|| {
        tracing::warn!("webhost: the browser exited before it reported its process id");
        Error::Closed
    })?;
    let connected = tokio::time::timeout(
        opts.startup_timeout,
        connect(&mut child, &port_file, opts.startup_timeout),
    )
    .await
    .unwrap_or_else(|_| Err(Error::Startup("timed out connecting to DevTools".into())));
    let (cdp, events, target, session) = match connected {
        Ok(c) => {
            tracing::info!(
                elapsed_ms = started.elapsed().as_millis() as u64,
                "webhost: connected to the browser over DevTools"
            );
            c
        }
        Err(e) => {
            tracing::warn!(err = %e, "webhost: connecting to the browser failed, stopping it");
            browser::signal_group(pgid, browser::Stop::Kill);
            return Err(e);
        }
    };

    let mut shim_cfg = opts.shim.clone();
    if let Some(cfg) = shim_cfg.as_mut().filter(|c| c.allowed_origins.is_empty()) {
        cfg.allowed_origins.extend(default_origin(url));
    }
    let (kill_tx, kill_rx) = oneshot::channel();
    let inner = Arc::new(Inner {
        cdp,
        session,
        target,
        shim: Mutex::new(shim_cfg),
        token: opts.token.clone(),
        bridge: Mutex::new(None),
        events: broadcast::channel(32).0,
        closed: watch::channel(false).0,
        kill: Mutex::new(Some(kill_tx)),
        pgid,
        exited: AtomicBool::new(false),
        closing: AtomicBool::new(false),
        contexts: Mutex::new(HashMap::new()),
        capture: opts.capture.clone(),
        captured: watch::channel(None).0,
        host: opts.host.clone(),
        popups: Mutex::new(HashMap::new()),
    });
    tokio::spawn(watch_child(child, kill_rx, inner.clone()));
    tokio::spawn(run_events(inner.clone(), events));
    // From here on, dropping `win` (also on an error below) stops the browser.
    let win = WebWindow { inner };
    let shim_on = opts.shim.is_some();
    let granted = shim_cfg_granted(&win.inner);
    let page = async {
        match opts.capture.as_deref() {
            Some(capture) => prepare_capture(&win.inner, url, capture).await,
            None => prepare(&win.inner, url, shim_on, opts.title.as_deref(), granted).await,
        }
    };
    let prepared = tokio::time::timeout(opts.startup_timeout, page)
        .await
        .unwrap_or_else(|_| Err(Error::Startup("timed out preparing the page".into())));
    if let Err(err) = &prepared {
        tracing::warn!(%err, "webhost: preparing the page failed");
    }
    prepared?;
    tracing::info!(
        elapsed_ms = started.elapsed().as_millis() as u64,
        "webhost: window open, page loading"
    );
    Ok(win)
}

/// Registers the bindings and the injected script, then loads `url`.
async fn prepare(
    inner: &Inner,
    url: &str,
    shim_on: bool,
    title: Option<&str>,
    granted: Option<Vec<String>>,
) -> Result<()> {
    let s = Some(inner.session.as_str());
    inner.cdp.call("Page.enable", json!({}), s).await?;
    if let Some(granted) = &granted {
        grant_browser_permissions(inner, granted).await;
    }
    if shim_on {
        inner
            .cdp
            .call(
                "Runtime.addBinding",
                json!({ "name": shim::TEAMS_BINDING }),
                s,
            )
            .await?;
    }
    inner
        .cdp
        .call(
            "Runtime.addBinding",
            json!({ "name": shim::BRIDGE_BINDING }),
            s,
        )
        .await?;
    inner
        .cdp
        .call(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": shim::injected_script(shim_on, title, granted.as_deref()) }),
            s,
        )
        .await?;
    inner.cdp.call("Runtime.enable", json!({}), s).await?;
    let nav = inner
        .cdp
        .call("Page.navigate", json!({ "url": url }), s)
        .await?;
    match nav["errorText"].as_str() {
        Some(e) => Err(Error::Startup(format!("could not load the page: {e}"))),
        None => Ok(()),
    }
}

/// Loads `url` with every request to `capture` paused (see [`on_paused`]). Nothing is injected
/// into the page.
async fn prepare_capture(inner: &Inner, url: &str, capture: &str) -> Result<()> {
    let s = Some(inner.session.as_str());
    inner
        .cdp
        .call(
            "Fetch.enable",
            json!({ "patterns": capture_pattern(capture) }),
            s,
        )
        .await?;
    let nav = inner
        .cdp
        .call("Page.navigate", json!({ "url": url }), s)
        .await?;
    match nav["errorText"].as_str() {
        Some(e) => Err(Error::Startup(format!("could not load the page: {e}"))),
        None => Ok(()),
    }
}

/// The `Fetch.enable` patterns that pause the requests to `capture` (its query varies). The
/// pattern is wide; [`is_capture`] decides.
fn capture_pattern(capture: &str) -> Value {
    json!([{ "urlPattern": format!("{capture}*"), "requestStage": "Request" }])
}

/// Whether `url` is the address `capture` names: same scheme, host, port and path. A look-alike
/// host or a longer path is not.
fn is_capture(capture: &str, url: &str) -> bool {
    let (Ok(want), Ok(got)) = (url::Url::parse(capture), url::Url::parse(url)) else {
        return false;
    };
    want.scheme() == got.scheme()
        && want.host_str() == got.host_str()
        && want.port_or_known_default() == got.port_or_known_default()
        && want.path() == got.path()
}

/// The `Fetch.fulfillRequest` answer for a captured request: [`CAPTURED_PAGE`], so the address
/// is never sent.
fn captured_reply(request_id: &str) -> Value {
    use base64::Engine;
    json!({
        "requestId": request_id,
        "responseCode": 200,
        "responseHeaders": [{ "name": "Content-Type", "value": "text/html; charset=utf-8" }],
        "body": base64::engine::general_purpose::STANDARD.encode(CAPTURED_PAGE),
    })
}

/// A request `Fetch.enable` paused: the captured address is kept (the first one only) and
/// answered with [`CAPTURED_PAGE`]; anything else goes on unchanged.
async fn on_paused(inner: Arc<Inner>, params: Value) {
    let Some(id) = params["requestId"].as_str() else {
        return;
    };
    let url = params["request"]["url"].as_str().unwrap_or_default();
    let s = Some(inner.session.as_str());
    let hit = inner.capture.as_deref().is_some_and(|c| is_capture(c, url));
    let released = if hit {
        // The address carries a code: it is kept, never logged.
        let first = inner.captured.send_if_modified(|c| {
            let first = c.is_none();
            if first {
                *c = Some(url.to_string());
            }
            first
        });
        tracing::info!(first, "webhost: the address the window waited for arrived");
        inner
            .cdp
            .call("Fetch.fulfillRequest", captured_reply(id), s)
            .await
    } else {
        inner
            .cdp
            .call("Fetch.continueRequest", json!({ "requestId": id }), s)
            .await
    };
    if let Err(err) = released {
        tracing::debug!(%err, "webhost: a paused request was not released");
    }
}

/// The app's granted permissions when the window has a shim, else `None` (a plain page).
fn shim_cfg_granted(inner: &Inner) -> Option<Vec<String>> {
    let shim = inner.shim.lock().unwrap();
    shim.as_ref().map(|c| c.granted.clone())
}

/// Sets the browser's own permissions for the app's origins to exactly the granted set:
/// `Browser.grantPermissions` grants the listed ones and rejects every other, so the browser
/// never prompts for what the user did not allow (the injected script refuses the same calls
/// first). Failing to set them is not fatal: the script still refuses.
async fn grant_browser_permissions(inner: &Inner, granted: &[String]) {
    let permissions = shim::browser_permissions(granted);
    let origins = {
        let shim = inner.shim.lock().unwrap();
        shim.as_ref()
            .map(|c| c.allowed_origins.clone())
            .unwrap_or_default()
    };
    if let Err(err) = inner
        .cdp
        .call("Browser.resetPermissions", json!({}), None)
        .await
    {
        tracing::warn!(%err, "webhost: could not reset the browser permissions");
    }
    for origin in origins {
        let r = inner
            .cdp
            .call(
                "Browser.grantPermissions",
                json!({ "origin": origin, "permissions": permissions }),
                None,
            )
            .await;
        if let Err(e) = r {
            tracing::warn!(%origin, error = %e, "could not set the browser permissions");
        }
    }
}

/// Waits for the DevTools endpoint, connects and attaches to the window's page.
async fn connect(
    child: &mut tokio::process::Child,
    port_file: &Path,
    timeout: Duration,
) -> Result<(Cdp, mpsc::UnboundedReceiver<Event>, String, String)> {
    let ws_url = wait_for_devtools(child, port_file, timeout).await?;
    let (cdp, events) = Cdp::connect(&ws_url).await?;
    cdp.call(
        "Target.setDiscoverTargets",
        json!({ "discover": true }),
        None,
    )
    .await?;
    let target = wait_for_page(&cdp, timeout).await?;
    let attached = cdp
        .call(
            "Target.attachToTarget",
            json!({ "targetId": target, "flatten": true }),
            None,
        )
        .await?;
    let session = attached["sessionId"]
        .as_str()
        .ok_or_else(|| Error::Startup("attachToTarget returned no session".into()))?
        .to_string();
    Ok((cdp, events, target, session))
}

async fn wait_for_devtools(
    child: &mut tokio::process::Child,
    port_file: &Path,
    timeout: Duration,
) -> Result<String> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Ok(text) = tokio::fs::read_to_string(port_file).await
            && let Some((port, path)) = browser::parse_devtools_active_port(&text)
        {
            return Ok(format!("ws://127.0.0.1:{port}{path}"));
        }
        if let Some(status) = child.try_wait()? {
            return Err(Error::Startup(format!(
                "the browser exited ({status}) before opening DevTools"
            )));
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(Error::Startup("timed out waiting for DevTools".into()));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn wait_for_page(cdp: &Cdp, timeout: Duration) -> Result<String> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let targets = cdp.call("Target.getTargets", json!({}), None).await?;
        if let Some(id) = pick_page_target(&targets) {
            return Ok(id);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(Error::Startup("the browser opened no page".into()));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The [`browser::START_URL`] page the `--app` window starts on, from a `Target.getTargets` result.
fn pick_page_target(targets: &Value) -> Option<String> {
    targets["targetInfos"]
        .as_array()?
        .iter()
        .find(|t| t["type"] == "page" && t["url"] == browser::START_URL)
        .and_then(|t| t["targetId"].as_str())
        .map(str::to_string)
}

/// The origin shim messages are accepted from when none is configured.
fn default_origin(url: &str) -> Option<String> {
    let origin = url::Url::parse(url).ok()?.origin();
    origin.is_tuple().then(|| origin.ascii_serialization())
}

async fn watch_child(
    mut child: tokio::process::Child,
    kill: oneshot::Receiver<()>,
    inner: Arc<Inner>,
) {
    let asked_to_stop = tokio::select! {
        _ = child.wait() => false,
        _ = kill => true,
    };
    tracing::info!(asked_to_stop, "webhost: the browser process is ending");
    // The launcher may exit before the browser it started, so wait for the whole group. `stop`
    // sent SIGTERM, which lets the browser save its profile (cookies) before it exits.
    let group_gone = async {
        let _ = child.wait().await;
        while browser::group_alive(inner.pgid) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    if tokio::time::timeout(Duration::from_secs(5), group_gone)
        .await
        .is_err()
    {
        tracing::warn!("webhost: the browser did not exit in 5 s, killing it");
        browser::signal_group(inner.pgid, browser::Stop::Kill);
        let _ = child.wait().await;
    }
    inner.exited.store(true, Ordering::SeqCst);
    inner.closed.send_replace(true);
}

async fn run_events(inner: Arc<Inner>, mut events: mpsc::UnboundedReceiver<Event>) {
    while let Some(ev) = events.recv().await {
        let session = ev.session_id.clone().unwrap_or_default();
        let ours = session == inner.session;
        // A sign-in window's page: its messages only settle its `authenticate` call.
        let popup = !ours && inner.popups.lock().unwrap().contains_key(&session);
        match ev.method.as_str() {
            "Runtime.executionContextCreated" if ours || popup => {
                let c = &ev.params["context"];
                if let (Some(id), Some(origin)) = (c["id"].as_i64(), c["origin"].as_str()) {
                    inner
                        .contexts
                        .lock()
                        .unwrap()
                        .insert((session, id), origin.to_string());
                }
            }
            "Runtime.executionContextDestroyed" if ours || popup => {
                if let Some(id) = ev.params["executionContextId"].as_i64() {
                    inner.contexts.lock().unwrap().remove(&(session, id));
                }
            }
            "Runtime.executionContextsCleared" if ours || popup => {
                inner
                    .contexts
                    .lock()
                    .unwrap()
                    .retain(|(s, _), _| *s != session);
            }
            "Fetch.requestPaused" if ours => {
                tokio::spawn(on_paused(inner.clone(), ev.params.clone()));
            }
            "Runtime.bindingCalled" if ours || popup => {
                let origin = ev.params["executionContextId"]
                    .as_i64()
                    .and_then(|id| {
                        inner
                            .contexts
                            .lock()
                            .unwrap()
                            .get(&(session.clone(), id))
                            .cloned()
                    })
                    .unwrap_or_default();
                let name = ev.params["name"].as_str().unwrap_or("").to_string();
                let payload = ev.params["payload"].as_str().unwrap_or("").to_string();
                if ours {
                    tokio::spawn(on_binding(inner.clone(), name, payload, origin));
                } else {
                    tokio::spawn(on_popup_binding(
                        inner.clone(),
                        session,
                        name,
                        payload,
                        origin,
                    ));
                }
            }
            "Inspector.detached" if ours => break,
            "Target.targetDestroyed" if ev.params["targetId"] == inner.target.as_str() => break,
            "Target.detachedFromTarget" if ev.params["sessionId"] == inner.session.as_str() => {
                break;
            }
            // A sign-in window closed before it reported: the app's call is cancelled.
            "Target.targetDestroyed" | "Target.detachedFromTarget" => {
                let target = ev.params["targetId"].as_str().unwrap_or_default();
                let gone = ev.params["sessionId"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| {
                        inner
                            .popups
                            .lock()
                            .unwrap()
                            .iter()
                            .find(|(_, p)| p.target == target)
                            .map(|(s, _)| s.clone())
                    });
                if let Some(gone) = gone {
                    let inner = inner.clone();
                    tokio::spawn(async move {
                        finish_popup(&inner, &gone, Err("CancelledByUser".into())).await;
                    });
                }
            }
            _ => {}
        }
    }
    // The page is gone (window closed, crash or lost connection): stop the browser too.
    if page_gone_stops(inner.closing.load(Ordering::SeqCst)) {
        stop(&inner);
    }
}

/// Whether the page going away stops the browser with a signal. Not while `close` has asked it
/// to quit over DevTools: it ends within a tenth of a second by itself, but a SIGTERM that lands
/// right behind `Browser.close` makes it wait about 5 s before it exits (seen with Brave,
/// 2026-12-04), so every sign-in ended in the 5 s kill. `close` stops it if it has not gone by then.
fn page_gone_stops(closing: bool) -> bool {
    !closing
}

/// Stops the browser: SIGTERM to its process group now (this also works while the runtime
/// shuts down), and SIGKILL from `watch_child` if it is still running after 5 s.
fn stop(inner: &Inner) {
    inner.cdp.expect_close();
    if let Some(kill) = inner.kill.lock().unwrap().take() {
        tracing::info!("webhost: stopping the window and its browser");
        if !inner.exited.load(Ordering::SeqCst) {
            browser::signal_group(inner.pgid, browser::Stop::Term);
        }
        let _ = kill.send(());
    }
}

async fn on_binding(inner: Arc<Inner>, name: String, payload: String, origin: String) {
    let js = if name == shim::TEAMS_BINDING {
        let Some(js) = on_teams_message(&inner, &payload, &origin).await else {
            return;
        };
        js
    } else if name == shim::BRIDGE_BINDING {
        let Some((id, payload)) = shim::parse_bridge(&payload) else {
            tracing::debug!("webhost: a bridge message could not be parsed");
            return;
        };
        let handler = inner.bridge.lock().unwrap().clone();
        let result = match handler {
            Some(h) => h(BridgeCall { payload, origin }).await,
            None => {
                tracing::warn!("webhost: a bridge call arrived but no handler is set");
                Err("IronTeams has no handler for window.ironteams.invoke".into())
            }
        };
        tracing::debug!(ok = result.is_ok(), "webhost: bridge call answered");
        shim::bridge_reply_js(id, &result)
    } else {
        return;
    };
    if let Err(e) = evaluate(&inner, &js).await {
        tracing::debug!(error = %e, "web host reply not delivered");
    }
}

/// One teams-js message of the app's page: delivers what the shim answers at once and returns
/// the JavaScript of a later answer (a token, a meeting call), if any.
async fn on_teams_message(inner: &Arc<Inner>, payload: &str, origin: &str) -> Option<String> {
    let cfg = inner.shim.lock().unwrap().clone()?;
    let handled = shim::handle(&cfg, payload, origin);
    if let Some(e) = handled.event {
        let _ = inner.events.send(e);
    }
    if let Some(reply) = handled.reply {
        let _ = evaluate(inner, &shim::deliver_js(&reply)).await;
    }
    if let Some((request, to)) = handled.auth {
        tokio::spawn(open_popup(inner.clone(), cfg, request, to));
        return None;
    }
    if let Some((request, to)) = handled.host {
        let result = match &inner.host {
            Some(cb) => cb(request).await,
            None => Err(SdkError {
                code: shim::NOT_SUPPORTED,
                message: "IronTeams does not answer meeting calls in this window".into(),
            }),
        };
        tracing::info!(ok = result.is_ok(), "webhost: meeting call answered");
        return Some(shim::deliver_js(&shim::host_response(&to, result)));
    }
    let (request, to) = handled.token?;
    // The app's own resource on the app's own origin, or nothing is minted.
    let result = match (&inner.token, shim::check_token_request(&cfg, request)) {
        (_, Err(reason)) => {
            tracing::info!(%origin, %reason, "app token request refused");
            Err(reason)
        }
        (Some(cb), Ok(request)) => {
            let asked = std::time::Instant::now();
            let result = cb(request).await;
            tracing::info!(
                outcome = if result.is_ok() { "ok" } else { "failed" },
                elapsed_ms = asked.elapsed().as_millis() as u64,
                "webhost: app token request answered"
            );
            result
        }
        (None, Ok(_)) => {
            tracing::warn!("webhost: an app asked for a token but the window has no provider");
            Err("IronTeams has no token provider for this window".into())
        }
    };
    Some(shim::deliver_js(&shim::token_response(&to, result)))
}

/// A sign-in window: its page, and the app call it answers.
struct Popup {
    target: String,
    to: ReplyTo,
    cfg: ShimConfig,
}

/// Opens the sign-in page of an `authentication.authenticate` call in a window of the same
/// browser (so it shares the profile's sign-in cookies), with the shim in the `authentication`
/// frame context. Its `notifySuccess` / `notifyFailure` answers the call ([`finish_popup`]);
/// closing it first answers `CancelledByUser`.
async fn open_popup(inner: Arc<Inner>, main: ShimConfig, request: AuthRequest, to: ReplyTo) {
    let mut cfg = main;
    cfg.frame_context = FrameContext::Authentication;
    if let Some(o) = shim::origin_of(&request.url)
        && !cfg.allowed_origins.contains(&o)
    {
        cfg.allowed_origins.push(o);
    }
    if let Err(err) = start_popup(&inner, &request, cfg, to.clone()).await {
        tracing::warn!(%err, "webhost: the sign-in window did not open");
        let reply = shim::token_response(
            &to,
            Err("IronTeams could not open the sign-in window".into()),
        );
        let _ = evaluate(&inner, &shim::deliver_js(&reply)).await;
    }
}

async fn start_popup(
    inner: &Arc<Inner>,
    request: &AuthRequest,
    cfg: ShimConfig,
    to: ReplyTo,
) -> Result<()> {
    let mut params = json!({ "url": "about:blank", "newWindow": true });
    if let (Some(w), Some(h)) = (request.width, request.height) {
        params["width"] = json!(w);
        params["height"] = json!(h);
    }
    let created = inner.cdp.call("Target.createTarget", params, None).await?;
    let target = created["targetId"]
        .as_str()
        .ok_or_else(|| Error::Startup("createTarget returned no target".into()))?
        .to_string();
    let attached = inner
        .cdp
        .call(
            "Target.attachToTarget",
            json!({ "targetId": target, "flatten": true }),
            None,
        )
        .await?;
    let Some(session) = attached["sessionId"].as_str().map(str::to_owned) else {
        let _ = inner
            .cdp
            .call("Target.closeTarget", json!({ "targetId": target }), None)
            .await;
        return Err(Error::Startup("attachToTarget returned no session".into()));
    };
    inner.popups.lock().unwrap().insert(
        session.clone(),
        Popup {
            target: target.clone(),
            to,
            cfg,
        },
    );
    let prepared = async {
        let s = Some(session.as_str());
        inner.cdp.call("Page.enable", json!({}), s).await?;
        inner
            .cdp
            .call(
                "Runtime.addBinding",
                json!({ "name": shim::TEAMS_BINDING }),
                s,
            )
            .await?;
        inner
            .cdp
            .call(
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": shim::injected_script(true, None, None) }),
                s,
            )
            .await?;
        inner.cdp.call("Runtime.enable", json!({}), s).await?;
        let nav = inner
            .cdp
            .call("Page.navigate", json!({ "url": request.url }), s)
            .await?;
        match nav["errorText"].as_str() {
            Some(e) => Err(Error::Startup(format!(
                "could not load the sign-in page: {e}"
            ))),
            None => Ok::<(), Error>(()),
        }
    }
    .await;
    if prepared.is_err() {
        inner.popups.lock().unwrap().remove(&session);
        let _ = inner
            .cdp
            .call("Target.closeTarget", json!({ "targetId": target }), None)
            .await;
    } else {
        tracing::info!("webhost: sign-in window open");
    }
    prepared
}

/// A teams-js message of a sign-in window's page.
async fn on_popup_binding(
    inner: Arc<Inner>,
    session: String,
    name: String,
    payload: String,
    origin: String,
) {
    if name != shim::TEAMS_BINDING {
        return;
    }
    let Some(cfg) = inner
        .popups
        .lock()
        .unwrap()
        .get(&session)
        .map(|p| p.cfg.clone())
    else {
        return;
    };
    let handled = shim::handle(&cfg, &payload, &origin);
    if let Some(reply) = handled.reply {
        let _ = evaluate_in(&inner, &session, &shim::deliver_js(&reply)).await;
    }
    // Tokens and meeting calls belong to the app's own window, not its sign-in page.
    if let Some((_, to)) = handled.token {
        let reply = shim::token_response(&to, Err("not in the sign-in window".into()));
        let _ = evaluate_in(&inner, &session, &shim::deliver_js(&reply)).await;
    }
    if let Some(result) = handled.auth_result {
        finish_popup(&inner, &session, result).await;
    }
}

/// Answers the app's `authenticate` call with a sign-in window's result and closes the window.
/// Only the first answer counts.
async fn finish_popup(inner: &Inner, session: &str, result: std::result::Result<String, String>) {
    let Some(popup) = inner.popups.lock().unwrap().remove(session) else {
        return;
    };
    tracing::info!(ok = result.is_ok(), "webhost: sign-in window answered");
    let reply = shim::token_response(&popup.to, result);
    let _ = evaluate(inner, &shim::deliver_js(&reply)).await;
    let _ = inner
        .cdp
        .call(
            "Target.closeTarget",
            json!({ "targetId": popup.target }),
            None,
        )
        .await;
}

async fn evaluate(inner: &Inner, js: &str) -> Result<Value> {
    evaluate_in(inner, &inner.session, js).await
}

/// Runs `js` in the page of CDP `session` (the app's page or a sign-in window's).
async fn evaluate_in(inner: &Inner, session: &str, js: &str) -> Result<Value> {
    let r = inner
        .cdp
        .call(
            "Runtime.evaluate",
            json!({ "expression": js, "returnByValue": true, "awaitPromise": true }),
            Some(session),
        )
        .await?;
    if let Some(ex) = r.get("exceptionDetails") {
        let msg = ex["exception"]["description"]
            .as_str()
            .or(ex["text"].as_str())
            .unwrap_or("exception");
        return Err(Error::Script(msg.to_string()));
    }
    Ok(r["result"]["value"].clone())
}

impl WebWindow {
    /// Evaluates `js` in the page (promises are awaited) and returns its JSON value.
    pub async fn eval(&self, js: &str) -> Result<Value> {
        if self.is_closed() {
            return Err(Error::Closed);
        }
        evaluate(&self.inner, js).await
    }

    /// Loads `url` in the window and brings the window to the front (a window kept open for
    /// the next page, like the recording player).
    pub async fn navigate(&self, url: &str) -> Result<()> {
        if self.is_closed() {
            return Err(Error::Closed);
        }
        let s = Some(self.inner.session.as_str());
        let nav = self
            .inner
            .cdp
            .call("Page.navigate", json!({ "url": url }), s)
            .await?;
        if let Some(e) = nav["errorText"].as_str() {
            return Err(Error::Startup(format!("could not load the page: {e}")));
        }
        let _ = self.inner.cdp.call("Page.bringToFront", json!({}), s).await;
        Ok(())
    }

    /// Sets the handler for `window.ironteams.invoke(payload)` calls, replacing any earlier one.
    pub fn on_message(&self, handler: BridgeHandler) {
        *self.inner.bridge.lock().unwrap() = Some(handler);
    }

    /// App lifecycle events from the TeamsJS shim (loaded, success, failure, links).
    pub fn events(&self) -> broadcast::Receiver<AppEvent> {
        self.inner.events.subscribe()
    }

    /// Tells the app the theme changed (`default`, `dark` or `contrast`); later `getContext`
    /// calls report it too.
    pub async fn set_theme(&self, theme: &str) -> Result<()> {
        if let Some(cfg) = self.inner.shim.lock().unwrap().as_mut() {
            cfg.context.theme = theme.to_string();
        }
        self.eval(&shim::deliver_js(&shim::theme_change(theme)))
            .await
            .map(|_| ())
    }

    /// The address [`WebOptions::capture`] waited for, once the page went there. `Err(Closed)`
    /// when the window closes first (the user closed it, or the browser ended).
    pub async fn captured(&self) -> Result<String> {
        let mut found = self.inner.captured.subscribe();
        let mut closed = self.inner.closed.subscribe();
        let got = tokio::select! {
            r = found.wait_for(Option::is_some) => r.ok().and_then(|v| (*v).clone()),
            _ = closed.wait_for(|c| *c) => None,
        };
        got.or_else(|| self.inner.captured.borrow().clone())
            .ok_or(Error::Closed)
    }

    /// Whether the window has closed.
    pub fn is_closed(&self) -> bool {
        *self.inner.closed.borrow()
    }

    /// Resolves once the window is closed (by the user, [`WebWindow::close`] or a crash).
    pub async fn closed(&self) {
        let mut rx = self.inner.closed.subscribe();
        let _ = rx.wait_for(|c| *c).await;
    }

    /// Closes the window and stops its browser: `Browser.close` over DevTools first, which ends
    /// it at once (profile saved), and the stop signal only if it has not gone a few seconds
    /// later.
    pub async fn close(&self) {
        self.inner.closing.store(true, Ordering::SeqCst);
        self.inner.cdp.expect_close();
        let browser_close = self.inner.cdp.call("Browser.close", json!({}), None);
        if tokio::time::timeout(Duration::from_secs(2), browser_close)
            .await
            .is_err()
        {
            tracing::debug!("webhost: Browser.close did not answer in 2 s");
        }
        if tokio::time::timeout(CLOSE_GRACE, self.closed())
            .await
            .is_err()
        {
            tracing::debug!("webhost: the browser did not quit after Browser.close, stopping it");
            stop(&self.inner);
            self.closed().await;
        }
    }
}

impl Drop for WebWindow {
    fn drop(&mut self) {
        stop(&self.inner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Browser.close alone ends Brave in 0.05 s; with a SIGTERM right behind it, it lingers 5 s
    /// and the 5 s kill follows (measured 2026-12-04, headless and headful). A page that went
    /// away on its own (the user closed the window, a crash) still stops the browser.
    #[test]
    fn the_page_going_away_behind_a_graceful_close_sends_no_stop_signal() {
        assert!(!page_gone_stops(true));
        assert!(page_gone_stops(false));
        assert!(CLOSE_GRACE < Duration::from_secs(5), "before the 5 s kill");
    }

    #[test]
    fn picks_the_start_page_and_skips_browser_ui_pages() {
        // Shaped like Vivaldi's targets: its own UI is an app plus a start page.
        let targets = json!({"targetInfos": [
            {"targetId": "W1", "type": "service_worker", "url": "chrome-extension://x/bg.js"},
            {"targetId": "A1", "type": "app", "url": "chrome-extension://x/window.html"},
            {"targetId": "P0", "type": "page", "url": "chrome://vivaldi-webui/startpage"},
            {"targetId": "P1", "type": "page", "url": browser::START_URL},
            {"targetId": "P2", "type": "page", "url": browser::START_URL},
        ]});
        assert_eq!(pick_page_target(&targets), Some("P1".into()));
        let only_ui = json!({"targetInfos": [
            {"targetId": "P0", "type": "page", "url": "chrome://vivaldi-webui/startpage"},
        ]});
        assert_eq!(pick_page_target(&only_ui), None);
        assert_eq!(pick_page_target(&json!({"targetInfos": []})), None);
        assert_eq!(pick_page_target(&json!({})), None);
    }

    #[test]
    fn default_origin_is_the_origin_of_the_opened_url() {
        assert_eq!(
            default_origin("https://app.example.com:8443/tab?x=1#y"),
            Some("https://app.example.com:8443".into())
        );
        assert_eq!(
            default_origin("http://127.0.0.1:4000/"),
            Some("http://127.0.0.1:4000".into())
        );
        assert_eq!(default_origin("data:text/html,hi"), None, "opaque origin");
        assert_eq!(default_origin("not a url"), None);
    }

    const NATIVE: &str = "https://login.microsoftonline.com/common/oauth2/nativeclient";

    #[test]
    fn the_capture_pattern_pauses_every_request_to_the_address() {
        assert_eq!(
            capture_pattern(NATIVE),
            json!([{ "urlPattern": format!("{NATIVE}*"), "requestStage": "Request" }])
        );
    }

    #[test]
    fn only_the_exact_address_is_captured_whatever_its_query() {
        for hit in [
            format!("{NATIVE}?code=0.AXo&state=s"),
            format!("{NATIVE}#code=0.AXo&state=s"),
            NATIVE.to_string(),
            // Host names are not case sensitive.
            "https://LOGIN.microsoftonline.com/common/oauth2/nativeclient?code=c".into(),
        ] {
            assert!(is_capture(NATIVE, &hit), "{hit}");
        }
        for miss in [
            "https://login.microsoftonline.com.evil.example/common/oauth2/nativeclient?code=c",
            "http://login.microsoftonline.com/common/oauth2/nativeclient?code=c",
            "https://login.microsoftonline.com:8443/common/oauth2/nativeclient?code=c",
            "https://login.microsoftonline.com/common/oauth2/nativeclientx?code=c",
            "https://login.microsoftonline.com/common/oauth2/nativeclient/x?code=c",
            "https://login.microsoftonline.com/common/oauth2/v2.0/authorize?redirect_uri=https%3A%2F%2Flogin.microsoftonline.com%2Fcommon%2Foauth2%2Fnativeclient",
            "not a url",
        ] {
            assert!(!is_capture(NATIVE, miss), "{miss}");
        }
        assert!(!is_capture("not a url", NATIVE));
    }

    #[test]
    fn a_captured_request_is_answered_with_the_done_page() {
        use base64::Engine;
        let reply = captured_reply("interception-7");
        assert_eq!(reply["requestId"], "interception-7");
        assert_eq!(reply["responseCode"], 200);
        assert_eq!(
            reply["responseHeaders"],
            json!([{ "name": "Content-Type", "value": "text/html; charset=utf-8" }])
        );
        let body = base64::engine::general_purpose::STANDARD
            .decode(reply["body"].as_str().unwrap())
            .unwrap();
        assert_eq!(body, CAPTURED_PAGE.as_bytes());
    }

    #[test]
    fn default_profile_dir_is_under_the_data_dir() {
        assert_eq!(
            default_profile_dir(Path::new("/home/u/.local/share/ironteams")),
            PathBuf::from("/home/u/.local/share/ironteams/webhost-profile")
        );
    }
}
