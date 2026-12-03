//! Loop components open inside IronTeams, live and editable, instead of a browser tab.
//!
//! A Loop component in a message is a link to a Fluid file (a SharePoint `/:fl:/` sharing link, a
//! `.loop` file, or a `loop.cloud.microsoft` page). Its editor is Microsoft's own web code (the
//! Fluid runtime and the Loop app), so the component opens in a web host window (`crates/webhost`,
//! see `docs/adr/0003-web-host.md`): a compact window of its own, without tabs or an address bar,
//! sized like a popover, signed in through the web host profile (the user signs in there once,
//! like the recording player). Edits made there are live for everyone, as in Teams. One Loop
//! window is kept: opening another component loads it there and brings the window forward.
//! "Open in browser" on the card stays the fallback.
//!
//! Only Microsoft's Loop hosts open here (`*.sharepoint.com`, `loop.cloud.microsoft`,
//! `loop.microsoft.com`): a `.loop` link on another host goes to the browser, so the signed-in
//! profile never loads an unknown site. A `.loop` file link gets `web=1`, which opens the file
//! in the Loop app instead of downloading it.
//!
//! In demo mode and in tests nothing opens: the target is recorded as `loop:<url>` in
//! `Apps::opened`, like the player's `player:<url>`.

use super::Engine;
use reqwest::Url;
use std::sync::Arc;

/// The Loop window: about as wide as a message, tall enough for a table.
const SIZE: (u32, u32) = (760, 640);

const NO_BROWSER: &str = super::browser_help::NO_BROWSER;
const PROFILE_IN_USE: &str = "An app window is open. Close it, then open the Loop component again.";
const NOT_OPENED: &str =
    "The Loop component could not open. Try again, or choose Open in browser on its card.";

/// Whether `host` is one of Microsoft's Loop hosts.
fn loop_host(host: &str) -> bool {
    host == "loop.microsoft.com"
        || host == "loop.cloud.microsoft"
        || host.ends_with(".loop.cloud.microsoft")
        || host.ends_with(".sharepoint.com")
}

/// The page to load for a Loop link, or `None` when it does not open in IronTeams (not https,
/// not a Loop link, or not on a Loop host).
pub(super) fn loop_page(url: &str) -> Option<String> {
    if !render::is_loop_link(url) {
        return None;
    }
    let mut u = Url::parse(url).ok()?;
    if u.scheme() != "https" || !u.username().is_empty() || u.password().is_some() {
        return None;
    }
    let host = u.host_str()?.to_ascii_lowercase();
    if !loop_host(&host) {
        return None;
    }
    let path = u.path().to_ascii_lowercase();
    let file = path.ends_with(".loop") || path.ends_with(".fluid");
    if file && !u.query_pairs().any(|(k, _)| k == "web") {
        u.query_pairs_mut().append_pair("web", "1");
    }
    Some(u.into())
}

/// The line shown when the window could not open (the error itself only goes to the log).
pub(super) fn loop_open_failure(err: &webhost::Error) -> &'static str {
    match err {
        webhost::Error::NoBrowser => NO_BROWSER,
        webhost::Error::ProfileInUse(_) => PROFILE_IN_USE,
        _ => NOT_OPENED,
    }
}

impl Engine {
    /// Opens a Loop component in the Loop window (see the module docs); a link that cannot open
    /// here goes to the browser.
    pub(crate) fn open_loop(self: &Arc<Self>, url: &str) {
        let Some(page) = loop_page(url) else {
            if url.starts_with("https://") {
                let _ = crate::external::open(url);
            }
            return;
        };
        self.apps
            .lock()
            .unwrap()
            .opened
            .push(format!("loop:{page}"));
        if self.apps_offline() || crate::external::suppressed() {
            return;
        }
        let title = render::loop_title(url);
        let e = self.clone();
        tokio::spawn(async move {
            if let Err(err) = e.loop_show(&page, &title).await {
                tracing::warn!(%err, "the Loop window did not open");
                if matches!(err, webhost::Error::NoBrowser) {
                    e.browser_help();
                } else {
                    e.ui.banner(loop_open_failure(&err).into());
                }
            }
        });
    }

    /// Loads `url` in the open Loop window, else opens one and keeps it until it closes.
    async fn loop_show(self: &Arc<Self>, url: &str, title: &str) -> webhost::Result<()> {
        let open = self
            .apps
            .lock()
            .unwrap()
            .loop_window
            .clone()
            .filter(|w| !w.is_closed());
        if let Some(win) = open {
            return win.navigate(url).await;
        }
        let paths = session::Paths::new().map_err(|e| webhost::Error::Startup(e.to_string()))?;
        let mut opts = webhost::WebOptions::new(webhost::default_profile_dir(&paths.data_dir));
        opts.saved_browser = super::browser_help::saved_browser();
        opts.title = Some(title.to_owned());
        opts.size = Some(SIZE);
        let win = Arc::new(webhost::open(url, opts).await?);
        self.apps.lock().unwrap().loop_window = Some(win.clone());
        tracing::info!("Loop window open");
        win.closed().await;
        let mut a = self.apps.lock().unwrap();
        if a.loop_window.as_ref().is_some_and(|p| Arc::ptr_eq(p, &win)) {
            a.loop_window = None;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    /// An engine on an in-memory store, no network.
    fn engine() -> Arc<Engine> {
        i_slint_backend_testing::init_no_event_loop();
        let window = crate::AppWindow::new().unwrap();
        let ui = crate::ui_api::UiHandle::new(slint::ComponentHandle::as_weak(&window));
        let e = Engine::new(
            teams_proto::Client::offline("test").unwrap(),
            store::Store::open_in_memory().unwrap(),
            session::Config::default(),
            ui,
            "8:me".into(),
            "Me".into(),
        );
        e.offline.store(true, Ordering::Relaxed);
        e
    }

    #[test]
    fn loop_links_on_loop_hosts_open_here() {
        let share = "https://contoso.sharepoint.com/:fl:/g/contoso/AbCd?e=x1";
        assert_eq!(loop_page(share).as_deref(), Some(share));
        let app = "https://loop.cloud.microsoft/p/eyJ3Ijp7InUiOiJ";
        assert_eq!(loop_page(app).as_deref(), Some(app));
        assert!(loop_page("https://loop.microsoft.com/p/abc").is_some());
    }

    #[test]
    fn a_loop_file_opens_in_the_loop_app_not_as_a_download() {
        assert_eq!(
            loop_page("https://contoso-my.sharepoint.com/personal/u/Documents/Plan.loop")
                .as_deref(),
            Some("https://contoso-my.sharepoint.com/personal/u/Documents/Plan.loop?web=1")
        );
        // Already asked for the web view: unchanged.
        let web = "https://contoso-my.sharepoint.com/personal/u/Documents/Plan.loop?web=1";
        assert_eq!(loop_page(web).as_deref(), Some(web));
    }

    #[test]
    fn other_links_and_other_hosts_do_not_open_in_the_signed_in_profile() {
        for url in [
            "https://contoso.sharepoint.com/:w:/g/doc",
            "https://example.com/plan.loop",
            "https://contoso.sharepoint.com.evil.example/:fl:/g/x",
            "http://contoso.sharepoint.com/:fl:/g/x",
            "https://user@contoso.sharepoint.com/:fl:/g/x",
            "loop.cloud.microsoft/p/x",
            "",
        ] {
            assert_eq!(loop_page(url), None, "{url}");
        }
    }

    #[test]
    fn a_window_that_cannot_open_says_what_to_do() {
        assert_eq!(loop_open_failure(&webhost::Error::NoBrowser), NO_BROWSER);
        assert_eq!(
            loop_open_failure(&webhost::Error::ProfileInUse("/tmp/p".into())),
            PROFILE_IN_USE
        );
        assert_eq!(loop_open_failure(&webhost::Error::Closed), NOT_OPENED);
    }

    #[tokio::test]
    async fn opening_a_loop_card_records_the_loop_window_and_never_the_browser() {
        let e = engine();
        let url = "https://contoso.sharepoint.com/:fl:/g/contoso/AbCd";
        e.open_loop(url);
        assert_eq!(e.apps_opened(), [format!("loop:{url}")]);
        // Not a Loop host: the browser (recorded, never launched in tests), not the window.
        e.open_loop("https://example.com/plan.loop");
        assert_eq!(e.apps_opened().len(), 1);
        assert!(
            crate::external::suppressed_targets()
                .contains(&"https://example.com/plan.loop".to_string())
        );
    }
}
