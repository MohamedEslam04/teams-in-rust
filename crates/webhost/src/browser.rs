//! Finding and launching a Chromium-family browser.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Browsers tried in order when no path is configured. All are Chromium-based and speak CDP.
/// Windows and macOS also look where the browsers install themselves ([`installed_browsers`]).
#[cfg(windows)]
pub const CANDIDATES: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "chromium.exe",
    "brave.exe",
    "vivaldi.exe",
];
#[cfg(not(windows))]
pub const CANDIDATES: &[&str] = &[
    "chromium",
    "chromium-browser",
    "google-chrome",
    "google-chrome-stable",
    "microsoft-edge",
    "microsoft-edge-stable",
    "brave-browser",
    "brave",
    "vivaldi",
    "vivaldi-stable",
];

/// The empty page a host window starts on. A `data:` URL, because some browsers (Vivaldi)
/// replace `about:blank` with their start page.
pub const START_URL: &str = "data:text/html,";

/// Environment variable that overrides browser discovery.
pub const BROWSER_ENV: &str = "IRONTEAMS_BROWSER";

/// The first of `candidates` found as an executable file in `path_var` (a `PATH` value).
pub fn find_in_path(path_var: &OsStr, candidates: &[&str]) -> Option<PathBuf> {
    candidates.iter().find_map(|name| {
        std::env::split_paths(path_var)
            .map(|dir| dir.join(name))
            .find(|p| is_executable(p))
    })
}

#[cfg(unix)]
fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(windows)]
fn is_executable(p: &Path) -> bool {
    p.is_file()
}

/// Where the browsers install themselves when they are not on `PATH` (always on Windows and
/// macOS; on Linux the vendor packages under `/opt`, snap and Flatpak exports), in the order of
/// [`CANDIDATES`].
pub fn installed_browsers() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        let roots: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .collect();
        [
            r"Google\Chrome\Application\chrome.exe",
            r"Microsoft\Edge\Application\msedge.exe",
            r"Chromium\Application\chrome.exe",
            r"BraveSoftware\Brave-Browser\Application\brave.exe",
            r"Vivaldi\Application\vivaldi.exe",
        ]
        .into_iter()
        .flat_map(|rel| roots.iter().map(move |root| root.join(rel)))
        .collect()
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        [
            "Google Chrome.app/Contents/MacOS/Google Chrome",
            "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "Chromium.app/Contents/MacOS/Chromium",
            "Brave Browser.app/Contents/MacOS/Brave Browser",
            "Vivaldi.app/Contents/MacOS/Vivaldi",
        ]
        .into_iter()
        .flat_map(|rel| {
            let user = home.as_ref().map(|h| h.join("Applications").join(rel));
            std::iter::once(Path::new("/Applications").join(rel)).chain(user)
        })
        .collect()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        linux_install_paths(Path::new("/"), home.as_deref())
    }
}

/// The Linux places a browser hides from `PATH`, native packages first: the vendor packages under
/// `/opt`, snap, then the launcher scripts Flatpak exports (system wide, then in `home`).
/// `root` is `/`; a test passes a temp dir. A Flatpak launcher is an executable script, so it
/// counts like a binary.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
fn linux_install_paths(root: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = [
        "opt/google/chrome/chrome",
        "opt/microsoft/msedge/msedge",
        "opt/brave.com/brave/brave",
        "snap/bin/chromium",
    ]
    .into_iter()
    .map(|rel| root.join(rel))
    .collect();
    let mut export_dirs = vec![root.join("var/lib/flatpak/exports/bin")];
    export_dirs.extend(home.map(|h| h.join(".local/share/flatpak/exports/bin")));
    for app in [
        "org.chromium.Chromium",
        "com.google.Chrome",
        "com.microsoft.Edge",
        "com.brave.Browser",
    ] {
        for dir in &export_dirs {
            paths.push(dir.join(app));
        }
    }
    paths
}

/// Where a browser path can come from, tried in this order by [`resolve`].
#[derive(Debug, Default, Clone, Copy)]
pub struct Sources<'a> {
    /// A path the caller insists on (`ironteams-cli web --browser`).
    pub explicit: Option<&'a Path>,
    /// `$IRONTEAMS_BROWSER`: an override for people who know what they are doing.
    pub env: Option<&'a OsStr>,
    /// The browser the user chose in the app.
    pub saved: Option<&'a Path>,
    /// A `PATH` value, searched for [`CANDIDATES`].
    pub path_var: Option<&'a OsStr>,
    /// Places browsers install themselves ([`installed_browsers`]).
    pub installed: &'a [PathBuf],
}

/// Picks the browser from `src`: explicit, else the environment override, else the saved choice,
/// else the first candidate on `PATH`, else the first installed browser. Pure but for the file
/// checks. An explicit or environment path that is not executable does not fall back (the caller
/// asked for that one). A saved path that is gone or not executable is ignored, with a log line,
/// and detection goes on.
pub fn resolve(src: &Sources<'_>) -> Option<PathBuf> {
    if let Some(p) = src.explicit {
        if !is_executable(p) {
            tracing::warn!(path = %p.display(), "webhost: the browser asked for is not an executable file");
        }
        return is_executable(p).then(|| p.to_path_buf());
    }
    if let Some(p) = src.env.filter(|p| !p.is_empty()) {
        let p = PathBuf::from(p);
        if !is_executable(&p) {
            tracing::warn!(path = %p.display(), "webhost: IRONTEAMS_BROWSER is not an executable file");
        }
        return is_executable(&p).then_some(p);
    }
    if let Some(p) = src.saved.filter(|p| !p.as_os_str().is_empty()) {
        if is_executable(p) {
            return Some(p.to_path_buf());
        }
        tracing::warn!(
            path = %p.display(),
            "the browser chosen earlier is gone or cannot run; looking for another"
        );
    }
    src.path_var
        .and_then(|path| find_in_path(path, CANDIDATES))
        .or_else(|| src.installed.iter().find(|p| is_executable(p)).cloned())
}

/// Resolves the browser: an explicit path, else `$IRONTEAMS_BROWSER`, else the first candidate on
/// `PATH`, else an installed browser.
pub fn find_browser(explicit: Option<&Path>) -> Option<PathBuf> {
    find_browser_saved(explicit, None)
}

/// [`find_browser`] with the browser the user chose in the app (`saved`), which comes after the
/// environment override and before detection.
pub fn find_browser_saved(explicit: Option<&Path>, saved: Option<&Path>) -> Option<PathBuf> {
    let env = compat::var_os(BROWSER_ENV);
    let path_var = std::env::var_os("PATH");
    let installed = installed_browsers();
    let found = resolve(&Sources {
        explicit,
        env: env.as_deref(),
        saved,
        path_var: path_var.as_deref(),
        installed: &installed,
    });
    match &found {
        Some(p) => tracing::debug!(
            browser = %p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            "webhost: browser found"
        ),
        None => tracing::debug!("webhost: no browser found"),
    }
    found
}

/// The program to run for a path the user picked in a file dialog: the file itself, or for a
/// macOS app bundle (`Google Chrome.app`) the program inside it. `None` when it cannot run.
pub fn chosen_executable(picked: &Path) -> Option<PathBuf> {
    if is_executable(picked) {
        return Some(picked.to_path_buf());
    }
    if picked.is_dir() && picked.extension().is_some_and(|e| e == "app") {
        let inner = picked.join("Contents/MacOS").join(picked.file_stem()?);
        return is_executable(&inner).then_some(inner);
    }
    None
}

/// Command-line arguments for a host window. The window starts on [`START_URL`]; the page is
/// loaded over CDP once the shim is registered, so the shim runs before the app's scripts.
pub fn launch_args(profile: &Path, size: Option<(u32, u32)>) -> Vec<String> {
    let mut args = vec![
        format!("--app={START_URL}"),
        format!("--user-data-dir={}", profile.display()),
        "--remote-debugging-port=0".into(),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--class=ironteams-webhost".into(),
    ];
    if let Some((w, h)) = size {
        args.push(format!("--window-size={w},{h}"));
    }
    args
}

/// Parses `<profile>/DevToolsActivePort`: the port on the first line and the browser target
/// path (`/devtools/browser/<id>`) on the second.
pub fn parse_devtools_active_port(text: &str) -> Option<(u16, String)> {
    let mut lines = text.lines();
    let port = lines.next()?.trim().parse().ok()?;
    let path = lines.next()?.trim();
    path.starts_with('/').then(|| (port, path.to_string()))
}

/// Whether another running browser holds `profile` (its `SingletonLock` symlink names
/// `<hostname>-<pid>` of a live process). A second launch would hand the URL to that browser
/// and exit, so the host could not drive the window.
#[cfg(unix)]
pub fn profile_in_use(profile: &Path) -> bool {
    std::fs::read_link(profile.join("SingletonLock"))
        .ok()
        .and_then(|t| parse_singleton_lock(&t.to_string_lossy()))
        .is_some_and(process_alive)
}

/// On Windows the running browser holds `<profile>/lockfile` open, so it cannot be removed; a
/// stale one left by a crash is removed here.
#[cfg(windows)]
pub fn profile_in_use(profile: &Path) -> bool {
    let lock = profile.join("lockfile");
    lock.exists() && std::fs::remove_file(&lock).is_err()
}

#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: signal 0 only checks that the process exists.
    let sent = unsafe { libc::kill(pid, 0) } == 0;
    // EPERM: it exists, owned by another user.
    sent || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// How to stop the browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stop {
    /// Ask it to close (SIGTERM; on Windows its windows are asked to close), so it saves its
    /// profile (cookies) first.
    Term,
    /// End it now (SIGKILL; on Windows the process tree is terminated).
    Kill,
}

/// Stops the process group `pgid` (on Windows the process tree of the browser `pgid`).
#[cfg(unix)]
pub(crate) fn signal_group(pgid: u32, stop: Stop) {
    let signal = match stop {
        Stop::Term => libc::SIGTERM,
        Stop::Kill => libc::SIGKILL,
    };
    // SAFETY: killpg only sends a signal; a stale group id makes it fail with ESRCH.
    let sent = unsafe { libc::killpg(pgid as libc::pid_t, signal) };
    if sent != 0 {
        // Normal when the browser had already exited.
        tracing::debug!(
            ?stop,
            err = %std::io::Error::last_os_error(),
            "webhost: signalling the browser's process group failed"
        );
    }
}

#[cfg(windows)]
pub(crate) fn signal_group(pid: u32, stop: Stop) {
    use std::os::windows::process::CommandExt;
    let mut cmd = std::process::Command::new("taskkill");
    cmd.args(["/PID", &pid.to_string(), "/T"]);
    if stop == Stop::Kill {
        cmd.arg("/F");
    }
    let _ = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .spawn();
}

/// Whether any process of group `pgid` is still running.
#[cfg(unix)]
pub(crate) fn group_alive(pgid: u32) -> bool {
    // SAFETY: signal 0 only checks that the group exists.
    unsafe { libc::killpg(pgid as libc::pid_t, 0) == 0 }
}

/// Windows browsers are started directly (no launcher script), so once the child has exited
/// nothing of the group is left to wait for.
#[cfg(windows)]
pub(crate) fn group_alive(_pid: u32) -> bool {
    false
}

#[cfg_attr(windows, allow(dead_code))]
fn parse_singleton_lock(target: &str) -> Option<u32> {
    target.rsplit_once('-')?.1.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn touch_exe(dir: &Path, name: &str, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    /// Windows has no executable bit: only files count (`mode` 0o644 makes nothing).
    #[cfg(windows)]
    fn touch_exe(dir: &Path, name: &str, mode: u32) {
        if mode & 0o111 != 0 {
            std::fs::write(dir.join(name), "").unwrap();
        }
    }

    #[test]
    fn finds_the_first_candidate_that_is_an_executable_file() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        touch_exe(a.path(), "vivaldi", 0o755);
        touch_exe(b.path(), "brave-browser", 0o755);
        touch_exe(b.path(), "chromium", 0o644); // not executable
        std::fs::create_dir(a.path().join("google-chrome")).unwrap(); // a directory
        let path = std::env::join_paths([a.path(), b.path()]).unwrap();
        let names = ["chromium", "google-chrome", "brave-browser", "vivaldi"];
        assert_eq!(
            find_in_path(&path, &names),
            Some(b.path().join("brave-browser"))
        );
        assert_eq!(find_in_path(&path, &["nothing"]), None);
    }

    #[test]
    fn an_explicit_browser_path_wins_when_it_exists() {
        let d = tempfile::tempdir().unwrap();
        touch_exe(d.path(), "my-chrome", 0o755);
        let p = d.path().join("my-chrome");
        assert_eq!(find_browser(Some(&p)), Some(p));
        assert_eq!(find_browser(Some(&d.path().join("missing"))), None);
    }

    /// A directory holding the given executable files, for [`Sources`].
    fn bin_dir(names: &[&str]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for n in names {
            touch_exe(d.path(), n, 0o755);
        }
        d
    }

    #[test]
    fn the_environment_override_beats_the_saved_choice_and_detection() {
        let env = bin_dir(&["env-browser"]);
        let saved = bin_dir(&["saved-browser"]);
        let on_path = bin_dir(&[CANDIDATES[0]]);
        let path = std::env::join_paths([on_path.path()]).unwrap();
        let env_exe = env.path().join("env-browser");
        let saved_exe = saved.path().join("saved-browser");
        let src = Sources {
            env: Some(env_exe.as_os_str()),
            saved: Some(&saved_exe),
            path_var: Some(&path),
            ..Sources::default()
        };
        assert_eq!(resolve(&src), Some(env_exe.clone()));
        // An override that does not exist is not replaced by anything else.
        let missing = env.path().join("missing");
        let src = Sources {
            env: Some(missing.as_os_str()),
            ..src
        };
        assert_eq!(resolve(&src), None);
        // An empty variable counts as unset.
        let src = Sources {
            env: Some(OsStr::new("")),
            ..src
        };
        assert_eq!(resolve(&src), Some(saved_exe.clone()));
    }

    #[test]
    fn an_explicit_path_beats_the_environment_override() {
        let a = bin_dir(&["explicit-browser", "env-browser"]);
        let explicit = a.path().join("explicit-browser");
        let env = a.path().join("env-browser");
        let src = Sources {
            explicit: Some(&explicit),
            env: Some(env.as_os_str()),
            ..Sources::default()
        };
        assert_eq!(resolve(&src), Some(explicit.clone()));
    }

    #[test]
    fn the_saved_choice_beats_detection() {
        let saved = bin_dir(&["my-chrome"]);
        let on_path = bin_dir(&[CANDIDATES[0]]);
        let installed = bin_dir(&["chrome"]);
        let path = std::env::join_paths([on_path.path()]).unwrap();
        let installed_list = [installed.path().join("chrome")];
        let saved_exe = saved.path().join("my-chrome");
        let src = Sources {
            saved: Some(&saved_exe),
            path_var: Some(&path),
            installed: &installed_list,
            ..Sources::default()
        };
        assert_eq!(resolve(&src), Some(saved_exe.clone()));
        // Without a saved choice, PATH comes first and the install places last.
        let src = Sources { saved: None, ..src };
        assert_eq!(resolve(&src), Some(on_path.path().join(CANDIDATES[0])));
        let src = Sources {
            path_var: None,
            ..src
        };
        assert_eq!(resolve(&src), Some(installed_list[0].clone()));
        assert_eq!(resolve(&Sources::default()), None);
    }

    #[test]
    fn a_stale_saved_choice_is_ignored_and_detection_goes_on() {
        let on_path = bin_dir(&[CANDIDATES[0]]);
        let path = std::env::join_paths([on_path.path()]).unwrap();
        let gone = on_path.path().join("uninstalled-browser");
        let no_exec = bin_dir(&[]);
        touch_exe(no_exec.path(), "was-chrome", 0o644);
        let not_runnable = no_exec.path().join("was-chrome");
        let a_dir = no_exec.path().to_path_buf();
        let empty = PathBuf::new();
        for stale in [&gone, &not_runnable, &a_dir, &empty] {
            let src = Sources {
                saved: Some(stale),
                path_var: Some(&path),
                ..Sources::default()
            };
            assert_eq!(
                resolve(&src),
                Some(on_path.path().join(CANDIDATES[0])),
                "{}",
                stale.display()
            );
        }
        // Nothing else to find: no browser, not an error.
        let src = Sources {
            saved: Some(&gone),
            ..Sources::default()
        };
        assert_eq!(resolve(&src), None);
    }

    #[test]
    fn the_linux_install_places_are_found_where_the_browsers_put_them() {
        let root = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let in_root = |rel: &str| root.path().join(rel);
        let in_home = |rel: &str| home.path().join(rel);
        let made = [
            in_root("opt/google/chrome/chrome"),
            in_root("opt/microsoft/msedge/msedge"),
            in_root("opt/brave.com/brave/brave"),
            in_root("snap/bin/chromium"),
            in_root("var/lib/flatpak/exports/bin/org.chromium.Chromium"),
            in_root("var/lib/flatpak/exports/bin/com.google.Chrome"),
            in_home(".local/share/flatpak/exports/bin/com.microsoft.Edge"),
            in_home(".local/share/flatpak/exports/bin/com.brave.Browser"),
        ];
        for p in &made {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            touch_exe(
                p.parent().unwrap(),
                p.file_name().unwrap().to_str().unwrap(),
                0o755,
            );
        }
        // A launcher that is not executable is not a browser.
        let no_exec = in_root("var/lib/flatpak/exports/bin/com.microsoft.Edge");
        touch_exe(no_exec.parent().unwrap(), "com.microsoft.Edge", 0o644);

        let candidates = linux_install_paths(root.path(), Some(home.path()));
        let found: Vec<&PathBuf> = candidates.iter().filter(|p| is_executable(p)).collect();
        assert_eq!(found.len(), made.len(), "{found:?}");
        for p in &made {
            assert!(found.contains(&p), "{} not found", p.display());
        }
        assert!(!found.contains(&&no_exec));
        // Native packages come before Flatpak, and the whole list is found through `Sources`.
        assert_eq!(found[0], &made[0]);
        let src = Sources {
            installed: &candidates,
            ..Sources::default()
        };
        assert_eq!(resolve(&src), Some(made[0].clone()));
        // No home: the user Flatpak exports are not looked for.
        let no_home = linux_install_paths(root.path(), None);
        assert!(no_home.iter().all(|p| !p.starts_with(home.path())));
        assert!(no_home.contains(&made[4]));
    }

    #[test]
    fn a_picked_file_or_app_bundle_becomes_the_program_to_run() {
        let d = tempfile::tempdir().unwrap();
        touch_exe(d.path(), "chrome", 0o755);
        touch_exe(d.path(), "notes.txt", 0o644);
        let exe = d.path().join("chrome");
        assert_eq!(chosen_executable(&exe), Some(exe.clone()));
        assert_eq!(chosen_executable(&d.path().join("notes.txt")), None);
        assert_eq!(chosen_executable(&d.path().join("missing")), None);
        // A macOS bundle: the program is Contents/MacOS/<bundle name>.
        let bundle = d.path().join("Google Chrome.app");
        let macos = bundle.join("Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        assert_eq!(chosen_executable(&bundle), None, "nothing inside yet");
        touch_exe(&macos, "Google Chrome", 0o755);
        assert_eq!(
            chosen_executable(&bundle),
            Some(macos.join("Google Chrome"))
        );
        // A plain folder is not a browser.
        assert_eq!(chosen_executable(d.path()), None);
    }

    #[test]
    fn launch_args_use_an_app_window_a_private_profile_and_a_free_debug_port() {
        let args = launch_args(
            Path::new("/data/ironteams/webhost-profile"),
            Some((1200, 800)),
        );
        for want in [
            "--app=data:text/html,",
            "--user-data-dir=/data/ironteams/webhost-profile",
            "--remote-debugging-port=0",
            "--no-first-run",
            "--no-default-browser-check",
            "--window-size=1200,800",
        ] {
            assert!(args.iter().any(|a| a == want), "missing {want} in {args:?}");
        }
        let no_size = launch_args(Path::new("/p"), None);
        assert!(!no_size.iter().any(|a| a.starts_with("--window-size")));
    }

    #[test]
    fn parses_devtools_active_port() {
        assert_eq!(
            parse_devtools_active_port("39123\n/devtools/browser/0b1c-2d\n"),
            Some((39123, "/devtools/browser/0b1c-2d".into()))
        );
        assert_eq!(parse_devtools_active_port("39123\n"), None);
        assert_eq!(parse_devtools_active_port("x\n/devtools/browser/1"), None);
        assert_eq!(parse_devtools_active_port(""), None);
    }

    #[test]
    fn parses_the_pid_from_a_singleton_lock_target() {
        assert_eq!(parse_singleton_lock("fedora-box-4242"), Some(4242));
        assert_eq!(parse_singleton_lock("host"), None);
        assert_eq!(parse_singleton_lock("host-abc"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_profile_is_in_use_only_while_its_lock_owner_lives() {
        let d = tempfile::tempdir().unwrap();
        assert!(!profile_in_use(d.path()), "no lock");
        let lock = d.path().join("SingletonLock");
        std::os::unix::fs::symlink(format!("host-{}", std::process::id()), &lock).unwrap();
        assert!(profile_in_use(d.path()), "this test process is alive");
        std::fs::remove_file(&lock).unwrap();
        // pid_max is at most 2^22 on Linux (99999 on macOS), so this pid cannot exist.
        std::os::unix::fs::symlink("host-99999999", &lock).unwrap();
        assert!(!profile_in_use(d.path()), "stale lock");
    }
}
