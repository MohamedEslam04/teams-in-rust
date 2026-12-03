//! IronTeams's web host: opens a web app in a Chromium-family `--app` window with its own profile,
//! drives it over the Chrome DevTools Protocol and answers TeamsJS calls from Rust.
//!
//! See `docs/adr/0003-web-host.md` for why this is a Chromium window and not WebKitGTK.

pub mod browser;
pub mod cdp;
pub mod first_party;
pub mod shim;
pub mod stage;
mod window;

use std::path::PathBuf;

/// What the user reads when no browser is found. Plain language: the app offers to pick a
/// browser or get Chrome next to it, and `IRONTEAMS_BROWSER` stays an override only.
pub const NO_BROWSER_MESSAGE: &str = "Teams apps open in Chrome, Edge or another Chromium browser, \
     and none was found on this computer.";

/// Web host errors.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", NO_BROWSER_MESSAGE)]
    NoBrowser,
    #[error("the web host profile {} is already open in another browser", .0.display())]
    ProfileInUse(PathBuf),
    #[error("the browser did not start: {0}")]
    Startup(String),
    #[error("i/o: {0}")]
    Io(#[from] std::io::Error),
    #[error("DevTools connection: {0}")]
    Ws(Box<tokio_tungstenite::tungstenite::Error>),
    #[error("CDP {method} failed: {message}")]
    Cdp { method: String, message: String },
    #[error("page script failed: {0}")]
    Script(String),
    #[error("the web host window is closed")]
    Closed,
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

pub use shim::{
    AppEvent, FrameContext, HostContext, HostRequest, MeetingContext, SdkError, ShimConfig,
    TokenRequest,
};
pub use window::{
    BoxFuture, BridgeCall, BridgeHandler, CAPTURED_PAGE, HostCallback, TokenCallback, WebOptions,
    WebWindow, default_profile_dir, open,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_no_browser_message_is_plain_language() {
        let text = Error::NoBrowser.to_string();
        assert_eq!(text, NO_BROWSER_MESSAGE);
        assert_eq!(
            text,
            "Teams apps open in Chrome, Edge or another Chromium browser, and none was found on this computer."
        );
        // No terminal, environment variable or command talk for a user who is not technical.
        for jargon in ["IRONTEAMS", "environment", "PATH", "terminal", "command"] {
            assert!(!text.contains(jargon), "{jargon} in {text}");
        }
    }
}
