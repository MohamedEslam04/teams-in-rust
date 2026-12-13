//! Starting IronTeams again as the last step of `main`, for an account switch or a restart.
//!
//! The UI asks with [`request`] and quits the event loop; `main` then runs its whole shutdown in
//! the usual order (window state, update on quit, the engine's `Cmd::Quit`, the runtime) and
//! ends with [`run_if_requested`]: the crash-loop guard is told this run was healthy (leaving on
//! purpose is not a crash), the instance lock is released, and only then is the new process
//! started. It meets no old process holding the data, and `instance::acquire` waits for the lock
//! in case the old one is slow to exit (docs/designs/account-switching-relaunch.md, sections 3
//! and 4).
//!
//! The account to open travels as `--account <label>[@<tenant>]`. It is also written to
//! `config.json` before the loop quits, so a start without the argument agrees with it. A Teams
//! link to open there (a click on a notification of another account) goes last, as a link given
//! on the command line: the new process opens it once it is up.
//!
//! "Open in new window" ([`open_window`]) starts another process at once, with
//! `--account <label>[@<tenant>] --window`: that process runs the account in a window of its own
//! (`session::set_window_account`) and leaves the config's active account, the main window's, as
//! it is. Each account has its own instance lock (`instance::account_dir`), so there is one window
//! per account and a second launch for it brings that window forward (docs/accounts/orgs.md).

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

/// The command-line flag that names the account to start on.
pub const ACCOUNT_FLAG: &str = "--account";
/// The flag that keeps the window in the tray at start.
const HIDDEN_FLAG: &str = "--hidden";
/// With [`ACCOUNT_FLAG`]: the account runs in a window of its own and the config's active
/// account is left alone.
pub const WINDOW_FLAG: &str = "--window";
/// Variables that open a chat at start. A chat id belongs to one account, so the new process
/// must not inherit it.
const OPEN_VARS: [&str; 2] = ["IRONTEAMS_OPEN", "KELMA_OPEN"];

/// What the new process should look like.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Relaunch {
    /// Start with `--hidden` (in the tray). A request made from the window is `false`: the
    /// user is looking at it and expects it back.
    pub hidden: bool,
    /// The account to open: `label`, or `label@tenant` for an organization. `None` keeps the
    /// account the config names.
    pub account: Option<String>,
    /// A Teams link (`msteams:/l/...`) the new process opens once it is up, `None` for none.
    pub open: Option<String>,
    /// The new process is a window of its own for `account` (`--window`): the config's active
    /// account stays the main window's.
    pub window: bool,
}

static RELAUNCH: Mutex<Option<Relaunch>> = Mutex::new(None);

/// Asks `main` to start IronTeams again once it has shut down. The caller quits the event loop.
pub fn request(r: Relaunch) {
    tracing::info!(
        ms = crate::start_timing::ms(),
        account = r.account.as_deref().unwrap_or("(unchanged)"),
        opens_link = r.open.is_some(),
        "switch: requested"
    );
    *RELAUNCH.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
}

/// Whether a request is pending (it stays pending).
pub fn requested() -> bool {
    RELAUNCH.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// The pending request, if any; it is cleared.
pub fn take() -> Option<Relaunch> {
    RELAUNCH.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// The program to run for this app: `$APPIMAGE` (the mounted binary dies with the process, the
/// file does not), else the executable.
pub(crate) fn exec_path(appimage: Option<OsString>, current: Option<PathBuf>) -> Option<PathBuf> {
    appimage
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or(current)
}

/// The `.app` folder that holds `exe` (`Foo.app/Contents/MacOS/foo`), if it is in one.
pub fn bundle_of(exe: &Path) -> Option<PathBuf> {
    exe.ancestors()
        .skip(1)
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(Path::to_path_buf)
}

/// The command that starts the new process.
///
/// - The program is `appimage` when set (so an AppImage starts the image, not its temporary
///   mount), else `exe`.
/// - Inside an `.app` bundle on macOS (`bundle`), `open -n <bundle> --args …` keeps the bundle
///   identity.
/// - `--hidden` is added when `hidden`; `--account <account>` when the request names one; the
///   link to open last.
/// - The environment is inherited, without the variables that open a chat.
pub fn command(
    appimage: Option<OsString>,
    exe: PathBuf,
    request: &Relaunch,
    bundle: Option<PathBuf>,
) -> Command {
    let mut flags: Vec<OsString> = Vec::new();
    if request.hidden {
        flags.push(HIDDEN_FLAG.into());
    }
    if let Some(account) = &request.account {
        flags.push(ACCOUNT_FLAG.into());
        flags.push(account.into());
        if request.window {
            flags.push(WINDOW_FLAG.into());
        }
    }
    if let Some(link) = &request.open {
        flags.push(link.into());
    }
    let mut cmd = match bundle {
        Some(bundle) => {
            let mut c = Command::new("open");
            c.arg("-n").arg(bundle);
            if !flags.is_empty() {
                c.arg("--args");
            }
            c
        }
        None => Command::new(exec_path(appimage, Some(exe.clone())).unwrap_or(exe)),
    };
    cmd.args(flags);
    for var in OPEN_VARS {
        cmd.env_remove(var);
    }
    no_inherited_fds(&mut cmd);
    cmd
}

/// The new process gets stdin, stdout and stderr and no other file descriptor of this one.
///
/// An AppImage's runtime stays alive, its image mounted, until every copy of the keep-alive
/// pipe it handed this process is closed, and that pipe is not close-on-exec. A relaunch or a
/// window of its own that inherited it kept the old runtime (about 17 MB) alive for as long as the
/// new process ran, one more on every account switch. The descriptors are only marked
/// close-on-exec in the child, so this process keeps its own copy and its runtime its mount.
/// A kernel without `close_range` (before 5.11) leaves them as they were.
#[cfg(target_os = "linux")]
fn no_inherited_fds(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: the closure only makes one system call, which is async-signal-safe, and touches no
    // memory of the parent: it is sound between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            let first: libc::c_uint = 3;
            libc::syscall(
                libc::SYS_close_range,
                first,
                libc::c_uint::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            );
            Ok(())
        });
    }
}

#[cfg(not(target_os = "linux"))]
fn no_inherited_fds(_cmd: &mut Command) {}

/// Ends `main`: releases the instance and, when a relaunch was requested, starts the new process.
/// `data_dir` is `None` in demo mode, which has no crash-loop marker.
pub fn run_if_requested(data_dir: Option<&Path>, instance: Option<crate::instance::Instance>) {
    let appimage = std::env::var_os("APPIMAGE");
    let exe = std::env::current_exe().ok();
    run_with(data_dir, instance, take(), |request| {
        let exe = exe.ok_or_else(|| io::Error::other("the path of this program is unknown"))?;
        let bundle = if cfg!(target_os = "macos") {
            bundle_of(&exe)
        } else {
            None
        };
        let mut cmd = command(appimage, exe, request, bundle);
        // The new process is its own; it must not hold this one's terminal.
        cmd.stdin(Stdio::null());
        cmd.spawn().map(drop)
    });
}

/// "Open in new window": starts IronTeams now for `account` (`label[@tenant]`) in a window of its
/// own, with the same program a relaunch uses (the AppImage, the `.app` bundle, the executable).
/// This process goes on.
pub fn open_window(account: &str) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let bundle = if cfg!(target_os = "macos") {
        bundle_of(&exe)
    } else {
        None
    };
    let request = Relaunch {
        account: Some(account.to_owned()),
        window: true,
        ..Relaunch::default()
    };
    let mut cmd = command(std::env::var_os("APPIMAGE"), exe, &request, bundle);
    cmd.stdin(Stdio::null());
    let child = cmd.spawn()?;
    // This process goes on, so it is the one that collects the window's exit.
    drop(reap(child, account));
    Ok(())
}

/// Waits for `child` on a thread of its own, so a window that was closed does not stay as a
/// zombie (`<defunct>`, parented to this process) until this one exits. On Windows the wait
/// closes the process handle. The thread ends with the child; the handle lets a test wait for
/// it (`None` when the system gave no thread).
fn reap(mut child: std::process::Child, account: &str) -> Option<std::thread::JoinHandle<()>> {
    let pid = child.id();
    let account = account.to_owned();
    let spawned = std::thread::Builder::new()
        .name("reap-window".into())
        .spawn(move || match child.wait() {
            Ok(status) => tracing::info!(pid, account = %account, %status, "window: process ended"),
            Err(e) => tracing::warn!(pid, account = %account, error = %e, "window: wait failed"),
        });
    spawned.ok()
}

/// [`run_if_requested`] with the request and the spawner given, so tests need no process.
fn run_with(
    data_dir: Option<&Path>,
    instance: Option<crate::instance::Instance>,
    request: Option<Relaunch>,
    spawn: impl FnOnce(&Relaunch) -> io::Result<()>,
) {
    let Some(request) = request else {
        if let Some(held) = instance {
            held.release();
        }
        return;
    };
    // Leaving on purpose is not a crash: without this, three quick switches inside the
    // guard's 60 seconds would pause updates and show the rollback banner.
    if let Some(dir) = data_dir {
        crate::updater::guard::healthy_in(dir);
    }
    // The new process takes the lock; its socket is gone before it looks.
    if let Some(held) = instance {
        held.release();
    }
    match spawn(&request) {
        Ok(()) => tracing::info!(account = ?request.account, "relaunch spawned"),
        Err(e) => tracing::error!(error = %e, "could not start IronTeams again"),
    }
}

/// An account named on the command line: `label` or `label@tenant`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountArg {
    pub label: String,
    /// The tenant segment to work in (a guest organization), if the argument names one.
    pub tenant: Option<String>,
}

impl AccountArg {
    /// Reads `label[@tenant]`. Labels never contain `@`, so the first one splits.
    pub fn parse(s: &str) -> Option<AccountArg> {
        let (label, tenant) = match s.split_once('@') {
            Some((l, t)) => (l, Some(t).filter(|t| !t.is_empty())),
            None => (s, None),
        };
        (!label.is_empty()).then(|| AccountArg {
            label: label.to_owned(),
            tenant: tenant.map(str::to_owned),
        })
    }
}

impl std::fmt::Display for AccountArg {
    /// The `label[@tenant]` form a relaunch passes.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.tenant {
            Some(t) => write!(f, "{}@{t}", self.label),
            None => f.write_str(&self.label),
        }
    }
}

/// The account `--account <x>` or `--account=<x>` names in `args` (the last one wins), if any
/// is given and readable.
pub fn account_from_args(args: &[String]) -> Option<AccountArg> {
    let mut found = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == ACCOUNT_FLAG {
            found = it.next().and_then(|v| AccountArg::parse(v));
        } else if let Some(v) = a.strip_prefix("--account=") {
            found = AccountArg::parse(v);
        }
    }
    found
}

/// Whether `args` ask for a window of its own (`--window`, with an `--account`).
pub fn window_from_args(args: &[String]) -> bool {
    args.iter().any(|a| a == WINDOW_FLAG) && account_from_args(args).is_some()
}

/// The window key of an account in a tenant: what names one IronTeams window, its instance lock
/// and the argument its process starts with. The account's own place (the home organization, in
/// either of its names, or a personal account's own tenant) is the plain `label`; an organization
/// it is a guest of is `label@tenant`. So a personal account and the organization it is a guest of
/// are two windows, and two entries that show the same organization name are told apart by the
/// account and tenant behind them. `tenant` empty or `None` is the account's own current one.
pub fn window_key(cfg: &session::Config, label: &str, tenant: Option<&str>) -> String {
    // The legacy fields of the active account hold its newest tenant until they are synced.
    let mut cfg = cfg.clone();
    cfg.sync_active();
    let account = cfg.account_by_label(label);
    let tenant = tenant
        .filter(|t| !t.is_empty())
        .or_else(|| account.map(|a| a.tenant.as_str()));
    let home = account.and_then(|a| a.home_tenant.as_deref());
    match tenant {
        Some(t)
            if t != teams_proto::client_info::DEFAULT_TENANT
                && Some(t) != home
                && !teams_proto::personal::is_personal_tenant(t) =>
        {
            format!("{label}@{t}")
        }
        _ => label.to_owned(),
    }
}

/// The argument a window of its own restarts with: its window key, `None` for the usual process.
pub fn own_window_arg() -> Option<String> {
    let label = session::window_account()?;
    let cfg = session::Paths::new().ok()?.load_config().ok()?;
    Some(window_key(&cfg, label, None))
}

/// The window key this start runs, for its instance lock: the account (and organization) the one
/// `--account` names when the config has it and it is usable, else the config's active one (the
/// first start, with no config yet, signs in as `default`). Reads the config without writing it.
pub fn start_key(paths: &session::Paths, args: &[String]) -> String {
    let Some(disk) = paths.config_on_disk() else {
        return "default".into();
    };
    if let Some(arg) = account_from_args(args)
        && disk
            .account_by_label(&arg.label)
            .is_some_and(session::Account::is_usable)
    {
        return window_key(&disk, &arg.label, arg.tenant.as_deref());
    }
    window_key(&disk, &disk.account, Some(&disk.tenant))
}

/// What applying an `--account` argument to the config did.
#[derive(Debug, PartialEq, Eq)]
pub enum Applied {
    /// The argument named another account (or organization): the config now holds it.
    Switched,
    /// The argument named the account the config already has.
    Unchanged,
    /// The account is unknown or of a kind this build cannot use: the config is as it was.
    Rejected(String),
}

/// Makes the config agree with `arg`. An unknown label, or an account of a kind this build does
/// not understand, leaves the config's own choice in place.
pub fn apply_account_arg(cfg: &mut session::Config, arg: &AccountArg) -> Applied {
    let before = cfg.clone();
    let same_account = cfg.account == arg.label;
    if !same_account && let Err(e) = cfg.switch_account(&arg.label) {
        *cfg = before;
        return Applied::Rejected(e.to_string());
    }
    let same_tenant = arg.tenant.as_deref().is_none_or(|t| cfg.tenant == t);
    if let Some(t) = arg.tenant.as_deref().filter(|_| !same_tenant)
        && let Err(e) = cfg.switch_tenant(t)
    {
        *cfg = before;
        return Applied::Rejected(e.to_string());
    }
    if same_account && same_tenant {
        Applied::Unchanged
    } else {
        Applied::Switched
    }
}

/// Applies the `--account` argument in `args` to the config on disk, before anything reads it
/// to sign in. Logs which source chose the account.
///
/// With `--window` the account runs in a window of its own: it becomes this process's account
/// (`session::set_window_account`) and only its organization is written; the config's active
/// account stays the main window's.
pub fn apply_args(paths: &session::Paths, args: &[String]) {
    let Some(arg) = account_from_args(args) else {
        tracing::info!("start: account from config");
        return;
    };
    if window_from_args(args) && !apply_window_arg(paths, &arg) {
        return;
    }
    let mut outcome = None;
    if let Err(e) = paths.update_config(|c| {
        outcome = Some(apply_account_arg(c, &arg));
        Ok(())
    }) {
        tracing::warn!(error = %e, "start: account from config (the config could not be updated)");
        return;
    }
    match outcome {
        Some(Applied::Switched | Applied::Unchanged) => {
            tracing::info!(account = %arg, "start: account from argument");
        }
        Some(Applied::Rejected(why)) => {
            tracing::warn!(account = %arg, %why, "start: account argument ignored, account from config");
        }
        None => {}
    }
}

/// `--window`: makes `arg`'s account this process's own, when the config has it and it is
/// usable. False (and nothing set) otherwise: the start then runs the config's account.
fn apply_window_arg(paths: &session::Paths, arg: &AccountArg) -> bool {
    let usable = paths.config_on_disk().is_some_and(|c| {
        c.account_by_label(&arg.label)
            .is_some_and(session::Account::is_usable)
    });
    if !usable {
        tracing::warn!(account = %arg, "start: window account unknown, account from config");
        return false;
    }
    if !session::set_window_account(&arg.label) {
        tracing::warn!(account = %arg, "start: the window account was already set");
    }
    tracing::info!(account = %arg, "start: a window of its own for the account");
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::instance::{self, Acquired};
    use std::cell::RefCell;
    use std::time::Duration;

    /// A window that ends is collected by its waiter: the pid is gone, no `<defunct>` entry.
    #[cfg(target_os = "linux")]
    #[test]
    fn reap_collects_an_exited_child() {
        let child = Command::new("sh").args(["-c", "exit 0"]).spawn().unwrap();
        let pid = child.id();
        reap(child, "x").unwrap().join().unwrap();
        assert!(
            !Path::new(&format!("/proc/{pid}")).exists(),
            "the child was left as a zombie"
        );
    }

    fn args_of(c: &Command) -> Vec<String> {
        c.get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    fn req(hidden: bool, account: Option<&str>) -> Relaunch {
        Relaunch {
            window: false,
            hidden,
            account: account.map(str::to_owned),
            open: None,
        }
    }

    #[test]
    fn the_link_to_open_goes_last_and_the_new_process_reads_it_as_a_link() {
        let link = "msteams:/l/message/19:a@thread.v2/123";
        let r = Relaunch {
            open: Some(link.into()),
            ..req(false, Some("work@t1"))
        };
        let c = command(None, "/usr/bin/ironteams".into(), &r, None);
        assert_eq!(args_of(&c), ["--account", "work@t1", link]);
        // What `main` looks for among the arguments.
        assert!(crate::teams_link::is_link_arg(link));
        let mac = PathBuf::from("/Applications/IronTeams.app");
        let c = command(None, mac.join("Contents/MacOS/ironteams"), &r, Some(mac));
        assert_eq!(
            args_of(&c),
            [
                "-n",
                "/Applications/IronTeams.app",
                "--args",
                "--account",
                "work@t1",
                link
            ]
        );
    }

    /// The AppImage runtime's keep-alive pipe is not close-on-exec: a relaunched process that
    /// inherited it kept the old runtime alive (one leftover runtime per account switch).
    #[cfg(target_os = "linux")]
    #[test]
    fn the_new_process_inherits_no_descriptor_beyond_stdio() {
        let mut fds: [libc::c_int; 2] = [0; 2];
        // SAFETY: `fds` has room for the two descriptors pipe writes.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let mut cmd = command(None, "/bin/sh".into(), &req(false, None), None);
        cmd.arg("-c")
            .arg(format!("test -e /proc/self/fd/{}", fds[1]));
        let inherited = cmd.status().expect("sh runs").success();
        // This process keeps its own copy.
        // SAFETY: fcntl on a descriptor this test owns.
        assert!(unsafe { libc::fcntl(fds[1], libc::F_GETFD) } >= 0);
        // SAFETY: closing the two descriptors this test opened.
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
        assert!(!inherited, "the child saw the write end of the pipe");
    }

    #[test]
    fn the_command_runs_the_appimage_when_set_and_the_executable_otherwise() {
        let exe = PathBuf::from("/tmp/.mount_abc/usr/bin/ironteams");
        let c = command(
            Some("/home/me/IronTeams.AppImage".into()),
            exe.clone(),
            &req(false, None),
            None,
        );
        assert_eq!(c.get_program(), "/home/me/IronTeams.AppImage");
        let c = command(None, exe.clone(), &req(false, None), None);
        assert_eq!(c.get_program(), exe.as_os_str());
        let c = command(Some("".into()), exe.clone(), &req(false, None), None);
        assert_eq!(
            c.get_program(),
            exe.as_os_str(),
            "an empty $APPIMAGE is unset"
        );
        assert!(args_of(&c).is_empty());
    }

    #[test]
    fn a_window_of_its_own_passes_the_window_flag_after_the_account() {
        let exe = PathBuf::from("/usr/bin/ironteams");
        let r = Relaunch {
            window: true,
            ..req(false, Some("home@guest-1"))
        };
        let c = command(None, exe.clone(), &r, None);
        assert_eq!(args_of(&c), ["--account", "home@guest-1", "--window"]);
        // Without an account there is no window of its own.
        let r = Relaunch {
            window: true,
            ..req(false, None)
        };
        assert!(args_of(&command(None, exe, &r, None)).is_empty());
        // And the new process reads it back.
        let args: Vec<String> = ["--account", "home@guest-1", "--window"]
            .map(String::from)
            .into();
        assert!(window_from_args(&args));
        assert_eq!(account_from_args(&args), AccountArg::parse("home@guest-1"));
        assert!(!window_from_args(&["--window".to_string()]));
        assert!(!window_from_args(&["--account".to_string(), "x".into()]));
    }

    #[test]
    fn the_start_key_is_the_named_account_and_organization_when_the_config_has_it() {
        let dir = temp_dir("start-label");
        let paths = session::Paths {
            config_dir: dir.join("config"),
            data_dir: dir.join("data"),
            cache_dir: dir.join("cache"),
        };
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // No config yet: the first start's `default`, and nothing is written.
        assert_eq!(start_key(&paths, &a(&[])), "default");
        assert!(!dir.join("config").join("config.json").exists());
        paths
            .update_config_as(None, |c| c.add_account("second").map(drop))
            .unwrap();
        assert_eq!(start_key(&paths, &a(&[])), "default");
        // A guest organization is a window of its own, apart from the account's own one.
        assert_eq!(
            start_key(&paths, &a(&["--account", "second@t", "--window"])),
            "second@t"
        );
        assert_eq!(
            start_key(&paths, &a(&["--account", "second", "--window"])),
            "second"
        );
        assert_eq!(start_key(&paths, &a(&["--account=gone"])), "default");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn two_accounts_in_one_org() -> session::Config {
        let mut cfg = session::Config::default();
        cfg.normalize();
        cfg.accounts[0].home_tenant = Some("velents".into());
        cfg.add_personal_account("home").unwrap();
        cfg
    }

    #[test]
    fn a_guest_and_the_account_it_shares_an_organization_name_with_do_not_share_a_window_key() {
        let cfg = two_accounts_in_one_org();
        // The work account in its home organization, in either of its names.
        assert_eq!(window_key(&cfg, "default", None), "default");
        assert_eq!(window_key(&cfg, "default", Some("velents")), "default");
        assert_eq!(
            window_key(&cfg, "default", Some("organizations")),
            "default"
        );
        // The personal account: its own tenant (by either name), and the same organization as a
        // guest.
        assert_eq!(window_key(&cfg, "home", Some("consumers")), "home");
        assert_eq!(
            window_key(&cfg, "home", Some(teams_proto::personal::MSA_TENANT_ID)),
            "home"
        );
        let guest = window_key(&cfg, "home", Some("velents"));
        assert_eq!(guest, "home@velents");
        let keys = [
            window_key(&cfg, "default", Some("velents")),
            window_key(&cfg, "home", Some("consumers")),
            guest,
        ];
        assert_eq!(
            keys.iter().collect::<std::collections::BTreeSet<_>>().len(),
            3,
            "{keys:?}"
        );
    }

    #[test]
    fn no_tenant_is_the_accounts_own_current_one_and_the_key_parses_back() {
        let mut cfg = two_accounts_in_one_org();
        assert_eq!(window_key(&cfg, "home", None), "home");
        assert_eq!(window_key(&cfg, "home", Some("")), "home");
        cfg.switch_account("home").unwrap();
        cfg.switch_tenant("velents").unwrap();
        assert_eq!(window_key(&cfg, "home", None), "home@velents");
        // The key is what an `--account` argument for it reads back as.
        let arg = AccountArg::parse(&window_key(&cfg, "home", None)).unwrap();
        assert_eq!(
            (arg.label.as_str(), arg.tenant.as_deref()),
            ("home", Some("velents"))
        );
        // An unknown account is just its label.
        assert_eq!(window_key(&cfg, "gone", None), "gone");
    }

    #[test]
    fn hidden_is_passed_through() {
        let exe = PathBuf::from("/usr/bin/ironteams");
        let c = command(None, exe.clone(), &req(true, None), None);
        assert_eq!(args_of(&c), ["--hidden"]);
        let c = command(None, exe, &req(false, None), None);
        assert!(args_of(&c).is_empty());
    }

    #[test]
    fn the_account_is_passed_only_when_the_request_names_one() {
        let exe = PathBuf::from("/usr/bin/ironteams");
        let c = command(None, exe.clone(), &req(false, None), None);
        assert!(args_of(&c).is_empty());
        let c = command(None, exe.clone(), &req(false, Some("work")), None);
        assert_eq!(args_of(&c), ["--account", "work"]);
        let c = command(
            None,
            exe,
            &req(true, Some("work@72f988bf-86f1-41af-91ab-2d7cd011db47")),
            None,
        );
        assert_eq!(
            args_of(&c),
            [
                "--hidden",
                "--account",
                "work@72f988bf-86f1-41af-91ab-2d7cd011db47"
            ]
        );
    }

    #[test]
    fn the_chat_to_open_is_not_inherited() {
        let c = command(None, "/x/ironteams".into(), &req(false, None), None);
        let envs: Vec<_> = c.get_envs().collect();
        for var in ["IRONTEAMS_OPEN", "KELMA_OPEN"] {
            assert!(
                envs.contains(&(std::ffi::OsStr::new(var), None)),
                "{var} is removed from the child"
            );
        }
        // Nothing else is touched: the rest of the environment is inherited.
        assert_eq!(envs.len(), 2);
    }

    #[test]
    fn inside_a_macos_bundle_the_command_is_open_n() {
        let exe = PathBuf::from("/Applications/IronTeams.app/Contents/MacOS/ironteams");
        let bundle = bundle_of(&exe);
        assert_eq!(bundle, Some(PathBuf::from("/Applications/IronTeams.app")));
        let c = command(None, exe.clone(), &req(true, Some("work")), bundle.clone());
        assert_eq!(c.get_program(), "open");
        assert_eq!(
            args_of(&c),
            [
                "-n",
                "/Applications/IronTeams.app",
                "--args",
                "--hidden",
                "--account",
                "work"
            ]
        );
        // No flags: no `--args`.
        let c = command(None, exe, &req(false, None), bundle);
        assert_eq!(args_of(&c), ["-n", "/Applications/IronTeams.app"]);
        assert_eq!(bundle_of(Path::new("/usr/bin/ironteams")), None);
    }

    #[test]
    fn the_appimage_path_wins_over_the_current_exe() {
        let current = Some(PathBuf::from("/tmp/.mount_abc/usr/bin/ironteams"));
        assert_eq!(
            exec_path(Some("/home/me/IronTeams.AppImage".into()), current.clone()),
            Some(PathBuf::from("/home/me/IronTeams.AppImage"))
        );
        assert_eq!(exec_path(Some("".into()), current.clone()), current);
        assert_eq!(exec_path(None, current.clone()), current);
    }

    #[test]
    fn a_request_is_taken_once() {
        // The only test that uses the process-wide slot.
        assert_eq!(take(), None);
        assert!(!requested());
        request(req(false, Some("b")));
        assert!(
            requested(),
            "asking does not take it (a quit applies no update then)"
        );
        assert!(requested());
        assert_eq!(take(), Some(req(false, Some("b"))));
        assert_eq!(take(), None);
        assert!(!requested());
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "ironteams-relaunch-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Three unclean starts: one more would be a crash loop.
    fn mark_unclean(dir: &Path) {
        for _ in 0..3 {
            crate::updater::guard::start_in(dir, "1.0.0");
        }
    }

    fn crash_loop(dir: &Path) -> bool {
        crate::updater::guard::start_in(dir, "1.0.0").paused
    }

    #[test]
    fn a_relaunch_marks_the_guard_healthy_before_it_spawns() {
        let dir = temp_dir("healthy");
        mark_unclean(&dir);
        let seen_at_spawn = RefCell::new(None);
        run_with(Some(&dir), None, Some(req(false, Some("b"))), |r| {
            // The marker is already clear when the new process is started.
            *seen_at_spawn.borrow_mut() = Some((r.clone(), crash_loop(&dir)));
            Ok(())
        });
        let (r, looped) = seen_at_spawn.into_inner().expect("spawned");
        assert_eq!(r.account.as_deref(), Some("b"));
        assert!(
            !looped,
            "an intentional relaunch is not counted as an unclean run"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_a_request_nothing_is_spawned_and_the_guard_is_left_alone() {
        let dir = temp_dir("none");
        mark_unclean(&dir);
        let spawned = RefCell::new(false);
        run_with(Some(&dir), None, None, |_| {
            *spawned.borrow_mut() = true;
            Ok(())
        });
        assert!(!spawned.into_inner());
        assert!(crash_loop(&dir), "a real crash still counts");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_instance_is_released_before_the_spawn_so_the_new_process_takes_it() {
        let dir = temp_dir("lock");
        let Acquired::Primary(held) = instance::acquire(&dir, Duration::ZERO, None).unwrap() else {
            panic!("the first launch is primary");
        };
        let took_it = RefCell::new(None);
        run_with(Some(&dir), Some(held), Some(req(false, None)), |_| {
            *took_it.borrow_mut() = Some(matches!(
                instance::acquire(&dir, Duration::ZERO, None),
                Ok(Acquired::Primary(_))
            ));
            Ok(())
        });
        assert_eq!(took_it.into_inner(), Some(true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_spawn_does_not_panic() {
        run_with(None, None, Some(req(false, None)), |_| {
            Err(io::Error::other("no such program"))
        });
    }

    #[test]
    fn the_account_argument_reads_both_forms() {
        let a =
            |v: &[&str]| account_from_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(a(&["--hidden"]), None);
        assert_eq!(
            a(&["--account", "work"]),
            Some(AccountArg {
                label: "work".into(),
                tenant: None
            })
        );
        assert_eq!(
            a(&["--hidden", "--account=work@t1"]),
            Some(AccountArg {
                label: "work".into(),
                tenant: Some("t1".into())
            })
        );
        assert_eq!(a(&["--account"]), None, "no value");
        assert_eq!(a(&["--account", ""]), None, "empty label");
        assert_eq!(a(&["--account", "@t1"]), None, "no label");
        assert_eq!(
            a(&["--account", "work@"]).map(|x| x.tenant),
            Some(None),
            "an empty tenant is no tenant"
        );
        assert_eq!(AccountArg::parse("work@t1").unwrap().to_string(), "work@t1");
        assert_eq!(AccountArg::parse("work").unwrap().to_string(), "work");
    }

    fn two_accounts() -> session::Config {
        let mut c = session::Config::default();
        c.normalize();
        c.add_account("guest").unwrap();
        c
    }

    fn arg(s: &str) -> AccountArg {
        AccountArg::parse(s).unwrap()
    }

    #[test]
    fn the_argument_overrides_the_account_in_the_config() {
        let mut c = two_accounts();
        let first = c.account.clone();
        assert_ne!(first, "guest");
        assert_eq!(apply_account_arg(&mut c, &arg("guest")), Applied::Switched);
        assert_eq!(c.account, "guest");
        // The account it names already: nothing to do.
        assert_eq!(apply_account_arg(&mut c, &arg("guest")), Applied::Unchanged);
        assert_eq!(apply_account_arg(&mut c, &arg(&first)), Applied::Switched);
        assert_eq!(c.account, first);
    }

    #[test]
    fn a_tenant_in_the_argument_selects_the_organization() {
        let mut c = two_accounts();
        assert_eq!(
            apply_account_arg(&mut c, &arg("guest@other-tenant")),
            Applied::Switched
        );
        assert_eq!(c.account, "guest");
        assert_eq!(c.tenant, "other-tenant");
        assert_eq!(c.active_token_key(), "guest@other-tenant");
        // The same account and tenant again changes nothing.
        assert_eq!(
            apply_account_arg(&mut c, &arg("guest@other-tenant")),
            Applied::Unchanged
        );
        // Another organization of the account that is already active.
        assert_eq!(
            apply_account_arg(&mut c, &arg("guest@third")),
            Applied::Switched
        );
        assert_eq!(c.tenant, "third");
    }

    #[test]
    fn an_unknown_label_falls_back_to_the_config() {
        let mut c = two_accounts();
        let before = c.clone();
        assert!(matches!(
            apply_account_arg(&mut c, &arg("nobody")),
            Applied::Rejected(_)
        ));
        assert_eq!(c, before);
    }

    #[test]
    fn an_account_of_an_unknown_kind_falls_back_to_the_config() {
        let mut c = two_accounts();
        c.accounts
            .iter_mut()
            .find(|a| a.label == "guest")
            .unwrap()
            .kind = session::AccountKind::Unknown("future".into());
        let before = c.clone();
        assert!(matches!(
            apply_account_arg(&mut c, &arg("guest")),
            Applied::Rejected(_)
        ));
        assert_eq!(c, before, "the config keeps its own choice");
    }

    #[test]
    fn the_argument_is_saved_to_the_config_file() {
        let dir = temp_dir("apply");
        let paths = session::Paths {
            config_dir: dir.join("config"),
            data_dir: dir.join("data"),
            cache_dir: dir.join("cache"),
        };
        paths
            .update_config(|c| c.add_account("guest").map(|_| ()))
            .unwrap();
        apply_args(&paths, &["--account".into(), "guest".into()]);
        assert_eq!(paths.load_config().unwrap().account, "guest");
        // An unknown label leaves it alone.
        apply_args(&paths, &["--account".into(), "nobody".into()]);
        assert_eq!(paths.load_config().unwrap().account, "guest");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
