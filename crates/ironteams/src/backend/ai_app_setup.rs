//! Is an AI app set up for IronTeams' MCP server on this computer, and the one-click setup of
//! Claude Code (docs/mcp.md, "Setup"): the status the AI access controls show, the prompt that
//! lets Claude set itself up, and `claude mcp add` run for the user when they press the button.
//!
//! Reading Claude Code's configuration (`~/.claude.json`, which can be megabytes) happens only on
//! start, when the connect dialog or the overview opens, and after a setup: the result is kept in
//! [`AppStatus`].

use super::Engine;
use mcp::apps::{self, AppsFound};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// How long one `claude mcp …` command may run.
const CLAUDE_TIMEOUT: Duration = Duration::from_secs(60);

/// What was found the last time the AI apps were looked at.
#[derive(Debug, Clone, Default)]
pub(super) struct AppStatus {
    pub found: AppsFound,
    /// Where `claude` is, when it was found: the Claude Code setup button needs it.
    pub claude: Option<PathBuf>,
    /// Claude Desktop's settings files that can be written (the app was found).
    pub desktop: Vec<PathBuf>,
    /// When the MCP server last wrote its access log (an AI app used it).
    pub used_at: Option<SystemTime>,
}

/// The answer of the last setup: whether it worked and what to tell the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SetupResult {
    pub ok: bool,
    pub text: String,
}

fn home() -> Option<PathBuf> {
    #[allow(deprecated)]
    std::env::home_dir()
}

fn appdata() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(PathBuf::from)
}

fn localappdata() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
}

/// Which AI app a setup button is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SetupKind {
    ClaudeCode,
    ClaudeDesktop,
}

/// Looks at the AI apps' configuration files, `claude` and the access log in `data_dir`.
pub(super) fn look(data_dir: Option<&Path>) -> AppStatus {
    let Some(home) = home() else {
        return AppStatus::default();
    };
    let (appdata, local) = (appdata(), localappdata());
    AppStatus {
        found: apps::find_apps(&home, appdata.as_deref(), local.as_deref()),
        claude: apps::find_claude(std::env::var_os("PATH"), &home, appdata.as_deref()),
        desktop: apps::desktop_targets(&home, appdata.as_deref(), local.as_deref()),
        used_at: data_dir.and_then(|d| {
            std::fs::metadata(d.join(mcp::AUDIT_FILE))
                .and_then(|m| m.modified())
                .ok()
        }),
    }
}

impl AppStatus {
    /// `none` (no AI app names the server and none used it), `set-up` or `used`.
    pub fn state(&self) -> &'static str {
        if self.used_at.is_some() {
            "used"
        } else if self.found.any() {
            "set-up"
        } else {
            "none"
        }
    }

    /// The apps that name the server, in words ("" for none).
    pub fn names(&self) -> String {
        match (self.found.claude_code, self.found.claude_desktop) {
            (true, true) => "Claude Code and Claude Desktop".into(),
            (true, false) => "Claude Code".into(),
            (false, true) => "Claude Desktop".into(),
            (false, false) => String::new(),
        }
    }

    /// How long ago an AI app last used the server ("" when never).
    pub fn used_ago(&self, now: SystemTime) -> String {
        self.used_at
            .map(|t| apps::ago(now.duration_since(t).unwrap_or_default().as_secs()))
            .unwrap_or_default()
    }
}

/// Runs `claude` with `args`, without a console window, for at most [`CLAUDE_TIMEOUT`]. `Ok`
/// with its output when it exits with success, else `Err` with the last line it wrote.
fn run_claude(claude: &Path, args: &[String]) -> Result<(), String> {
    let mut cmd = Command::new(claude);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Claude Code could not be started ({}).", e.kind()))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() > CLAUDE_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Claude Code did not answer within a minute.".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(format!("Claude Code stopped unexpectedly ({}).", e.kind())),
        }
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("Claude Code's answer could not be read ({}).", e.kind()))?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    let said = if said.trim().is_empty() {
        String::from_utf8_lossy(&out.stdout).into_owned()
    } else {
        said.into_owned()
    };
    let last: String = said
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or("no message")
        .chars()
        .take(300)
        .collect();
    Err(format!("Claude Code said: {last}"))
}

/// The one-click setup: adds the server to Claude Code for the user (replacing an older entry of
/// that name) and the `ask` rule for sends to its settings, keeping everything else there.
fn set_up_claude_code(label: &str) -> SetupResult {
    let fail = |text: String| SetupResult { ok: false, text };
    let Some(home) = home() else {
        return fail("Your home folder could not be found.".into());
    };
    let appdata = appdata();
    let Some(claude) = apps::find_claude(std::env::var_os("PATH"), &home, appdata.as_deref())
    else {
        return fail(
            "Claude Code was not found on this computer. Install it, or copy the prompt into the AI app you use."
                .into(),
        );
    };
    let choice = mcp::command_for_this_install();
    // An older entry (another install path) is replaced; none there is fine.
    let _ = run_claude(&claude, &apps::remove_args());
    if let Err(e) = run_claude(&claude, &apps::add_args(&choice, label)) {
        tracing::warn!("ai setup: claude mcp add failed");
        return fail(format!(
            "{e} Copy the prompt instead and paste it into Claude Code."
        ));
    }
    tracing::info!("ai setup: the server was added to Claude Code");
    let settings = home.join(".claude").join("settings.json");
    let before = std::fs::read_to_string(&settings).ok();
    let rule = match apps::with_ask_rule(before.as_deref()) {
        Ok(Some(text)) => settings
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&settings, text))
            .map_err(|e| format!("its settings could not be saved ({})", e.kind())),
        Ok(None) => Ok(()),
        Err(e) => Err(e),
    };
    let restart = "Start a new Claude Code session to use it (close any open one first).";
    match rule {
        Ok(()) => SetupResult {
            ok: true,
            text: format!(
                "Claude Code is set up, and it will ask you before any message is sent. {restart}"
            ),
        },
        Err(why) => SetupResult {
            ok: true,
            text: format!(
                "Claude Code is set up, but {why}: add \"{}\" to permissions.ask in ~/.claude/settings.json yourself. {restart}",
                apps::ASK_RULE
            ),
        },
    }
}

/// The one-click setup of Claude Desktop, for people who do not use a terminal: writes the
/// server's entry into its settings file(s), keeping every other server and setting.
fn set_up_claude_desktop(label: &str) -> SetupResult {
    let fail = |text: String| SetupResult { ok: false, text };
    let Some(home) = home() else {
        return fail("Your home folder could not be found.".into());
    };
    let targets = apps::desktop_targets(&home, appdata().as_deref(), localappdata().as_deref());
    if targets.is_empty() {
        return fail(
            "Claude Desktop was not found on this computer. Install it from claude.ai/download, open it once, then press this button again."
                .into(),
        );
    }
    let choice = mcp::command_for_this_install();
    let mut written = 0;
    for path in &targets {
        let before = std::fs::read_to_string(path).ok();
        match apps::with_desktop_server(before.as_deref(), &choice, label) {
            Ok(Some(text)) => match std::fs::write(path, text) {
                Ok(()) => written += 1,
                Err(e) => {
                    tracing::warn!(kind = ?e.kind(), "ai setup: Claude Desktop settings not written");
                    return fail(format!(
                        "Claude Desktop's settings could not be saved ({}). Close Claude Desktop and try again.",
                        e.kind()
                    ));
                }
            },
            Ok(None) => written += 1,
            Err(why) => {
                return fail(format!(
                    "{why}, so IronTeams did not change it. Copy the prompt into Claude instead."
                ));
            }
        }
    }
    tracing::info!(files = written, "ai setup: Claude Desktop was set up");
    SetupResult {
        ok: true,
        text: "Claude Desktop is set up. Now quit Claude Desktop completely (on Windows also from the icon next to the clock: right-click it, then Quit), and open it again. In a new chat, IronTeams then shows in Claude's tools (the tools or + button next to the message box).".into(),
    }
}

impl Engine {
    /// The connect dialog's "Set up Claude Code": runs off the command lane (it starts
    /// `claude`), shows that it runs, then its answer and the new status.
    pub(super) async fn ai_app_setup(self: Arc<Self>, kind: SetupKind) {
        {
            let mut st = self.mcp_access.lock().unwrap();
            if st.setup_busy {
                return;
            }
            st.setup_busy = true;
            st.setup_result = None;
        }
        self.push_ai_access();
        let label = self.cfg.lock().unwrap().account.clone();
        let result = tokio::task::spawn_blocking(move || match kind {
            SetupKind::ClaudeCode => set_up_claude_code(&label),
            SetupKind::ClaudeDesktop => set_up_claude_desktop(&label),
        })
        .await
        .unwrap_or_else(|_| SetupResult {
            ok: false,
            text: "The setup stopped unexpectedly.".into(),
        });
        {
            let mut st = self.mcp_access.lock().unwrap();
            st.setup_busy = false;
            st.setup_result = Some(result);
        }
        self.ai_apps_refresh();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_says_used_before_set_up_before_none() {
        let mut s = AppStatus::default();
        assert_eq!((s.state(), s.names().as_str()), ("none", ""));
        s.found.claude_code = true;
        assert_eq!((s.state(), s.names().as_str()), ("set-up", "Claude Code"));
        s.found.claude_desktop = true;
        assert_eq!(s.names(), "Claude Code and Claude Desktop");
        let now = SystemTime::now();
        s.used_at = Some(now - Duration::from_secs(300));
        assert_eq!(s.state(), "used");
        assert_eq!(s.used_ago(now), "5 minutes ago");
    }

    #[cfg(unix)]
    #[test]
    fn a_failing_claude_says_its_last_line_and_a_missing_one_is_reported() {
        let dir = std::env::temp_dir().join(format!("ironteams-claude-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("claude");
        std::fs::write(
            &fake,
            "#!/bin/sh\necho 'first' >&2\necho 'Server ironteams already exists' >&2\nexit 1\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            run_claude(&fake, &["mcp".into()]).unwrap_err(),
            "Claude Code said: Server ironteams already exists"
        );
        let ok = dir.join("ok");
        std::fs::write(&ok, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&ok, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(run_claude(&ok, &[]), Ok(()));
        assert!(
            run_claude(&dir.join("missing"), &[])
                .unwrap_err()
                .starts_with("Claude Code could not be started")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
