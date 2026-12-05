//! A per-user desktop entry for runs that no package installed (cargo run, a tarball, the
//! Velopack AppImage).
//!
//! `xdg-desktop-portal` registers the app id of a host app (`org.freedesktop.host.portal.Registry`)
//! only when a `<app-id>.desktop` file is findable in the XDG data dirs. Without one the Camera,
//! ScreenCast and RemoteDesktop requests go out with an empty app id and KDE applies whatever it
//! stored for "" (often a deny, with no prompt). Packages install the file; this writes the same
//! one to `$XDG_DATA_HOME/applications` when nothing else provides it.
//!
//! An entry we wrote carries [`MARKER`] and is rewritten when its content changes (a moved
//! AppImage or binary). An entry without the marker is the user's or a packager's: never touched.
//!
//! A binary run from a temporary directory (a test build in `/tmp`) still gets the entry, since the
//! portal needs it, but hidden from the menu (`NoDisplay=true`): the menu would otherwise keep a
//! launcher that points at a file about to disappear.
//!
//! A test or dev build (a debug build, or a binary under the cache dir where CI test builds are
//! unpacked) never takes over a live entry: while the entry's `Exec=` target still exists and is
//! not itself a test build, it is left alone, so the launcher keeps starting the installed app.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

const MARKER: &str = "X-IronTeams-Generated=true";
const DESKTOP: &str = include_str!("../../../packaging/io.github.mohamedeslam04.ironteams.desktop");
const ICON: &str = include_str!("../../../packaging/io.github.mohamedeslam04.ironteams.svg");

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Flatpak,
    Provided,
    UserEntry,
    KeptRelease,
    UpToDate,
    Written,
    Rewritten,
}

/// Where the entry goes and who provides one already.
struct Dirs {
    data_home: PathBuf,
    data_dirs: Vec<PathBuf>,
    flatpak: bool,
}

/// Runs at startup before anything talks to the portal. Best effort: errors are logged and ignored.
pub fn ensure(app_id: &str) {
    let Some(data_home) = data_home(env_path("XDG_DATA_HOME"), env_path("HOME")) else {
        return;
    };
    let dirs = Dirs {
        data_home,
        data_dirs: data_dirs(std::env::var_os("XDG_DATA_DIRS")),
        flatpak: Path::new("/.flatpak-info").exists(),
    };
    let exe =
        crate::relaunch::exec_path(std::env::var_os("APPIMAGE"), std::env::current_exe().ok());
    let Some(exe) = exe else {
        return;
    };
    let mut test_dirs = temp_dirs();
    test_dirs.extend(cache_dir());
    let hidden = is_temporary(&exe, &temp_dirs());
    let test_build = cfg!(debug_assertions) || is_temporary(&exe, &test_dirs);
    let protect = test_build.then_some(&test_dirs[..]);
    match ensure_in(app_id, &dirs, &exe, hidden, protect) {
        Ok(outcome) => {
            tracing::info!(?outcome, "desktop entry for the portal");
            if matches!(outcome, Outcome::Written | Outcome::Rewritten) {
                refresh_mime_cache(dirs.data_home.join("applications"));
            }
        }
        Err(e) => tracing::info!(error = %e, "could not write the desktop entry"),
    }
}

/// Lists the entry's `MimeType=` (the `msteams:` links) in the folder's `mimeinfo.cache`, where
/// GLib-based launchers look for the handlers of a scheme. Best effort, off the start's path: the
/// tool may be missing, and KDE reads the entry without it.
fn refresh_mime_cache(applications: PathBuf) {
    std::thread::spawn(move || {
        let _ = std::process::Command::new("update-desktop-database")
            .arg(applications)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    });
}

/// Directories whose files do not outlive a reboot or a cleanup.
fn temp_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![
        std::env::temp_dir(),
        PathBuf::from("/tmp"),
        PathBuf::from("/var/tmp"),
    ];
    dirs.extend(env_path("XDG_RUNTIME_DIR"));
    dirs
}

/// `$XDG_CACHE_HOME`, else `$HOME/.cache`: where CI test builds are unpacked.
fn cache_dir() -> Option<PathBuf> {
    env_path("XDG_CACHE_HOME").or_else(|| env_path("HOME").map(|h| h.join(".cache")))
}

/// Whether `exe` lives under one of `temp` (also after resolving symlinks on either side).
fn is_temporary(exe: &Path, temp: &[PathBuf]) -> bool {
    let real = std::fs::canonicalize(exe).ok();
    temp.iter().any(|t| {
        let t_real = std::fs::canonicalize(t).ok();
        [Some(exe), real.as_deref()]
            .into_iter()
            .flatten()
            .any(|e| e.starts_with(t) || t_real.as_deref().is_some_and(|t| e.starts_with(t)))
    })
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

/// `$XDG_DATA_HOME`, else `$HOME/.local/share` (a relative `$XDG_DATA_HOME` is invalid per the spec).
fn data_home(xdg: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    xdg.or_else(|| home.map(|h| h.join(".local/share")))
}

/// `$XDG_DATA_DIRS`, else `/usr/local/share:/usr/share`.
fn data_dirs(var: Option<OsString>) -> Vec<PathBuf> {
    match var.filter(|v| !v.is_empty()) {
        Some(v) => std::env::split_paths(&v).collect(),
        None => vec!["/usr/local/share".into(), "/usr/share".into()],
    }
}

/// `test_dirs` is `Some` when this run is a test or dev build: it then leaves alone a generated
/// entry whose target exists and is not under one of those dirs.
fn ensure_in(
    app_id: &str,
    dirs: &Dirs,
    exe: &Path,
    hidden: bool,
    test_dirs: Option<&[PathBuf]>,
) -> io::Result<Outcome> {
    if dirs.flatpak {
        return Ok(Outcome::Flatpak);
    }
    let file = format!("{app_id}.desktop");
    let apps = dirs.data_home.join("applications");
    let entry = apps.join(&file);
    let content = render(exe, hidden);
    let outcome = match std::fs::read_to_string(&entry) {
        Ok(existing) if !existing.lines().any(|l| l == MARKER) => return Ok(Outcome::UserEntry),
        Ok(existing) if test_dirs.is_some_and(|t| keeps_live_entry(&existing, t)) => {
            return Ok(Outcome::KeptRelease);
        }
        Ok(existing) if existing == content => Outcome::UpToDate,
        Ok(_) => Outcome::Rewritten,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if dirs
                .data_dirs
                .iter()
                .any(|d| d.join("applications").join(&file).exists())
            {
                return Ok(Outcome::Provided);
            }
            Outcome::Written
        }
        Err(e) => return Err(e),
    };
    if outcome != Outcome::UpToDate {
        write_atomic(&entry, &content)?;
    }
    let icon = dirs
        .data_home
        .join("icons/hicolor/scalable/apps")
        .join(format!("{app_id}.svg"));
    if !icon.exists() {
        write_atomic(&icon, ICON)?;
    }
    Ok(outcome)
}

/// Whether the entry's `Exec=` target still exists and is not itself a test build (under `test_dirs`).
fn keeps_live_entry(entry: &str, test_dirs: &[PathBuf]) -> bool {
    let target = entry
        .lines()
        .find_map(|l| l.strip_prefix("Exec="))
        .and_then(exec_program);
    target.is_some_and(|t| t.exists() && !is_temporary(&t, test_dirs))
}

/// The program of an `Exec=` value: the inverse of [`quote_exec`] for its first argument.
fn exec_program(value: &str) -> Option<PathBuf> {
    let mut out = String::new();
    let mut chars = value.chars().peekable();
    if chars.next_if_eq(&'"').is_some() {
        loop {
            match chars.next()? {
                '"' => break,
                '\\' => {
                    let mut run = 1;
                    while chars.next_if_eq(&'\\').is_some() {
                        run += 1;
                    }
                    match run {
                        4 => out.push('\\'),
                        2 => out.push(chars.next()?),
                        _ => return None,
                    }
                }
                c => out.push(c),
            }
        }
    } else {
        out.extend(chars.take_while(|c| *c != ' '));
    }
    Some(PathBuf::from(out.replace("%%", "%")))
}

fn write_atomic(path: &Path, content: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, content)?;
    std::fs::rename(&tmp, path)
}

/// The packaged desktop file with `Exec=` pointing at `exe` and the marker added; `hidden` keeps
/// it out of the menu and, being a build that is about to disappear, out of the `msteams:` link
/// handlers.
fn render(exe: &Path, hidden: bool) -> String {
    let exe = quote_exec(&exe.to_string_lossy());
    let mut out = String::new();
    for line in DESKTOP.lines() {
        if hidden && line.starts_with("MimeType=") {
            continue;
        }
        out.push_str(&match line {
            "Exec=ironteams %u" => format!("Exec={exe} %u"),
            "Exec=ironteams --report-problem" => format!("Exec={exe} --report-problem"),
            other => other.to_string(),
        });
        out.push('\n');
        if line == "[Desktop Entry]" {
            out.push_str(MARKER);
            out.push('\n');
            if hidden {
                out.push_str("NoDisplay=true\n");
            }
        }
    }
    out
}

/// One `Exec` argument as the Desktop Entry spec wants it: double quotes when it has a reserved
/// character, with `"`, `` ` ``, `$` and `\` escaped, and then `\` doubled again for the string
/// value layer (so a literal backslash is four). A literal `%` is `%%`.
fn quote_exec(arg: &str) -> String {
    const RESERVED: &str = " \t\n\"'\\<>~|&;$*?#()`";
    let arg = arg.replace('%', "%%");
    if !arg.chars().any(|c| RESERVED.contains(c)) {
        return arg;
    }
    let mut out = String::from("\"");
    for c in arg.chars() {
        match c {
            '\\' => out.push_str("\\\\\\\\"),
            '"' | '`' | '$' => {
                out.push_str("\\\\");
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "io.github.mohamedeslam04.ironteams";

    fn dirs(home: &Path, system: &Path, flatpak: bool) -> Dirs {
        Dirs {
            data_home: home.join("data"),
            data_dirs: vec![system.to_path_buf()],
            flatpak,
        }
    }

    fn user_entry(home: &Path) -> PathBuf {
        home.join(format!("data/applications/{ID}.desktop"))
    }

    #[test]
    fn writes_the_entry_and_icon_when_missing() {
        let (home, system) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let exe = Path::new("/opt/ironteams/ironteams");
        let outcome = ensure_in(
            ID,
            &dirs(home.path(), system.path(), false),
            exe,
            false,
            None,
        )
        .unwrap();
        assert_eq!(outcome, Outcome::Written);
        let text = std::fs::read_to_string(user_entry(home.path())).unwrap();
        assert!(text.contains("\nX-IronTeams-Generated=true\n"));
        assert!(text.contains("\nExec=/opt/ironteams/ironteams %u\n"));
        assert!(text.contains("\nMimeType=x-scheme-handler/msteams;\n"));
        assert!(text.contains("\nExec=/opt/ironteams/ironteams --report-problem\n"));
        assert!(text.contains(&format!("\nIcon={ID}\n")));
        let icon = home
            .path()
            .join(format!("data/icons/hicolor/scalable/apps/{ID}.svg"));
        assert_eq!(std::fs::read_to_string(icon).unwrap(), ICON);
    }

    #[test]
    fn skips_when_a_system_dir_has_the_entry() {
        let (home, system) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::create_dir_all(system.path().join("applications")).unwrap();
        std::fs::write(
            system.path().join(format!("applications/{ID}.desktop")),
            "[Desktop Entry]\n",
        )
        .unwrap();
        let outcome = ensure_in(
            ID,
            &dirs(home.path(), system.path(), false),
            Path::new("/x"),
            false,
            None,
        )
        .unwrap();
        assert_eq!(outcome, Outcome::Provided);
        assert!(!user_entry(home.path()).exists());
    }

    #[test]
    fn skips_in_flatpak() {
        let (home, system) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let outcome = ensure_in(
            ID,
            &dirs(home.path(), system.path(), true),
            Path::new("/x"),
            false,
            None,
        )
        .unwrap();
        assert_eq!(outcome, Outcome::Flatpak);
        assert!(!home.path().join("data").exists());
    }

    #[test]
    fn rewrites_a_generated_entry_with_a_stale_exec() {
        let (home, system) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let d = dirs(home.path(), system.path(), false);
        ensure_in(ID, &d, Path::new("/old/ironteams"), false, None).unwrap();
        let outcome = ensure_in(ID, &d, Path::new("/new/ironteams"), false, None).unwrap();
        assert_eq!(outcome, Outcome::Rewritten);
        let text = std::fs::read_to_string(user_entry(home.path())).unwrap();
        assert!(text.contains("\nExec=/new/ironteams %u\n"));
        assert!(!text.contains("/old/"));
        let again = ensure_in(ID, &d, Path::new("/new/ironteams"), false, None).unwrap();
        assert_eq!(again, Outcome::UpToDate);
    }

    #[test]
    fn leaves_an_entry_without_the_marker_alone() {
        let (home, system) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let entry = user_entry(home.path());
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        let mine = "[Desktop Entry]\nExec=/somewhere/else\n";
        std::fs::write(&entry, mine).unwrap();
        let outcome = ensure_in(
            ID,
            &dirs(home.path(), system.path(), false),
            Path::new("/x"),
            false,
            None,
        )
        .unwrap();
        assert_eq!(outcome, Outcome::UserEntry);
        assert_eq!(std::fs::read_to_string(&entry).unwrap(), mine);
    }

    #[test]
    fn quotes_an_exec_path_with_spaces() {
        assert_eq!(quote_exec("/usr/bin/ironteams"), "/usr/bin/ironteams");
        assert_eq!(
            quote_exec("/home/me/My Apps/ironteams"),
            "\"/home/me/My Apps/ironteams\""
        );
        assert_eq!(quote_exec("/a b/$x"), "\"/a b/\\\\$x\"");
        assert_eq!(quote_exec("/a b\\c"), "\"/a b\\\\\\\\c\"");
        assert_eq!(quote_exec("/100%"), "/100%%");
        let text = render(Path::new("/home/me/My Apps/ironteams"), false);
        assert!(text.contains("\nExec=\"/home/me/My Apps/ironteams\" %u\n"));
        assert!(text.contains("\nExec=\"/home/me/My Apps/ironteams\" --report-problem\n"));
    }

    #[test]
    fn a_temporary_binary_gets_a_hidden_entry_that_shows_again_once_it_moves() {
        let (home, system) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let d = dirs(home.path(), system.path(), false);
        let tmp = [PathBuf::from("/tmp")];
        let test_build = Path::new("/tmp/build/ironteams");
        assert!(is_temporary(test_build, &tmp));
        ensure_in(ID, &d, test_build, is_temporary(test_build, &tmp), None).unwrap();
        let text = std::fs::read_to_string(user_entry(home.path())).unwrap();
        assert!(text.contains("\nNoDisplay=true\n"));
        // A build in /tmp is no handler for the links people click.
        assert!(!text.contains("MimeType"), "{text}");
        let installed = Path::new("/home/me/.local/bin/ironteams");
        assert!(!is_temporary(installed, &tmp));
        let outcome = ensure_in(ID, &d, installed, is_temporary(installed, &tmp), None).unwrap();
        assert_eq!(outcome, Outcome::Rewritten);
        let text = std::fs::read_to_string(user_entry(home.path())).unwrap();
        assert!(!text.contains("NoDisplay"));
        assert!(text.contains("\nExec=/home/me/.local/bin/ironteams %u\n"));
        assert!(text.contains("x-scheme-handler/msteams"));
    }

    /// A live release install (a real file) and a test build, both outside the test dirs' lookalikes.
    fn release_and_test_build(root: &Path) -> (PathBuf, PathBuf, [PathBuf; 1]) {
        let release = root.join("Applications/IronTeams.AppImage");
        std::fs::create_dir_all(release.parent().unwrap()).unwrap();
        std::fs::write(&release, "").unwrap();
        let cache = root.join("cache");
        (release, cache.join("ironteams-test-7/ironteams"), [cache])
    }

    #[test]
    fn a_test_build_does_not_overwrite_a_live_release_entry() {
        let (home, system) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let d = dirs(home.path(), system.path(), false);
        let (release, test_build, test_dirs) = release_and_test_build(home.path());
        ensure_in(ID, &d, &release, false, None).unwrap();
        let before = std::fs::read_to_string(user_entry(home.path())).unwrap();
        let outcome = ensure_in(ID, &d, &test_build, true, Some(&test_dirs[..])).unwrap();
        assert_eq!(outcome, Outcome::KeptRelease);
        assert_eq!(
            std::fs::read_to_string(user_entry(home.path())).unwrap(),
            before
        );
    }

    #[test]
    fn a_test_build_writes_when_there_is_no_entry() {
        let (home, system) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let d = dirs(home.path(), system.path(), false);
        let (_, test_build, test_dirs) = release_and_test_build(home.path());
        let outcome = ensure_in(ID, &d, &test_build, true, Some(&test_dirs[..])).unwrap();
        assert_eq!(outcome, Outcome::Written);
        let text = std::fs::read_to_string(user_entry(home.path())).unwrap();
        assert!(text.contains("\nNoDisplay=true\n"));
    }

    #[test]
    fn a_test_build_rewrites_when_the_release_target_is_gone() {
        let (home, system) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let d = dirs(home.path(), system.path(), false);
        let (release, test_build, test_dirs) = release_and_test_build(home.path());
        ensure_in(ID, &d, &release, false, None).unwrap();
        std::fs::remove_file(&release).unwrap();
        let outcome = ensure_in(ID, &d, &test_build, true, Some(&test_dirs[..])).unwrap();
        assert_eq!(outcome, Outcome::Rewritten);
        let text = std::fs::read_to_string(user_entry(home.path())).unwrap();
        assert!(text.contains("ironteams-test-7"));
    }

    #[test]
    fn a_test_build_replaces_the_entry_of_another_test_build() {
        let (home, system) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let d = dirs(home.path(), system.path(), false);
        let (_, test_build, test_dirs) = release_and_test_build(home.path());
        let older = test_dirs[0].join("ironteams-test-6/ironteams");
        std::fs::create_dir_all(older.parent().unwrap()).unwrap();
        std::fs::write(&older, "").unwrap();
        ensure_in(ID, &d, &older, true, Some(&test_dirs[..])).unwrap();
        let outcome = ensure_in(ID, &d, &test_build, true, Some(&test_dirs[..])).unwrap();
        assert_eq!(outcome, Outcome::Rewritten);
    }

    #[test]
    fn a_release_build_still_rewrites_a_live_entry() {
        let (home, system) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let d = dirs(home.path(), system.path(), false);
        let (release, _, _) = release_and_test_build(home.path());
        let updated = release.with_file_name("IronTeams-new.AppImage");
        std::fs::write(&updated, "").unwrap();
        ensure_in(ID, &d, &release, false, None).unwrap();
        let outcome = ensure_in(ID, &d, &updated, false, None).unwrap();
        assert_eq!(outcome, Outcome::Rewritten);
        let text = std::fs::read_to_string(user_entry(home.path())).unwrap();
        assert!(text.contains("IronTeams-new.AppImage"));
    }

    #[test]
    fn the_exec_program_reads_back_what_quote_exec_wrote() {
        for path in [
            "/usr/bin/ironteams",
            "/home/me/My Apps/ironteams",
            "/a b/$x",
            "/a b\\c",
            "/100%",
        ] {
            let text = render(Path::new(path), false);
            let line = text.lines().find_map(|l| l.strip_prefix("Exec=")).unwrap();
            assert_eq!(exec_program(line), Some(PathBuf::from(path)), "{line}");
        }
    }

    #[test]
    fn temporary_means_under_a_temp_dir_not_a_lookalike_name() {
        let tmp = [PathBuf::from("/tmp"), PathBuf::from("/run/user/1000")];
        assert!(is_temporary(Path::new("/run/user/1000/x/ironteams"), &tmp));
        assert!(!is_temporary(Path::new("/tmpfoo/ironteams"), &tmp));
        assert!(!is_temporary(Path::new("/opt/ironteams/ironteams"), &tmp));
    }

    #[test]
    fn data_dirs_default_and_override() {
        assert_eq!(
            data_dirs(None),
            [
                PathBuf::from("/usr/local/share"),
                PathBuf::from("/usr/share")
            ]
        );
        assert_eq!(
            data_dirs(Some("/a:/b".into())),
            [PathBuf::from("/a"), PathBuf::from("/b")]
        );
        assert_eq!(
            data_home(None, Some("/home/me".into())),
            Some(PathBuf::from("/home/me/.local/share"))
        );
        assert_eq!(
            data_home(Some("/xdg".into()), Some("/home/me".into())),
            Some(PathBuf::from("/xdg"))
        );
    }
}
