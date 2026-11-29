//! ffmpeg for Linux, downloaded when the user clicks "Download ffmpeg".
//!
//! Voice messages and video clips run an external `ffmpeg` (`voice::ffmpeg_program`). The Linux
//! AppImage, tar.gz and Flatpak have none, so when it cannot be run the banner offers a download of
//! a pinned static build into `<data dir>/tools/ffmpeg-<version>/ffmpeg`, which
//! `voice::ffmpeg_program` uses after `IRONTEAMS_FFMPEG` and a copy beside the executable, before
//! `PATH`. Nothing is downloaded without the click. Windows and macOS have their own AAC encoder
//! and are never offered a download: they keep saying "Install ffmpeg".
//!
//! The archive URLs are versioned releases that do not change, and their SHA-256 is pinned in
//! [`PINS`]: a download is checked before anything is unpacked or run. Only the one `ffmpeg` entry
//! at its exact path in the archive, and only if it is a plain file (not a link), is written: to a
//! temporary file next to its place, made executable, run once with `-version`, then renamed into
//! place. The archive is deleted afterwards, whatever happened. Nothing is sent but the GET.

use super::Engine;
use sha2::{Digest, Sha256};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// A pinned download: one static build of ffmpeg for one processor architecture.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Pin {
    /// The `std::env::consts::ARCH` it runs on.
    pub arch: &'static str,
    pub url: &'static str,
    /// SHA-256 of the archive, lower-case hex.
    pub sha256: &'static str,
    /// Exact size of the archive in bytes (also the size the button shows).
    pub bytes: u64,
    /// Path of the ffmpeg program inside the archive.
    pub entry: &'static str,
}

/// Version of the pinned builds; it names the folder the program goes to.
pub(crate) const VERSION: &str = "6.0.1";

/// The pinned builds: John Van Sickle's static ffmpeg builds, from the versioned archive at
/// <https://johnvansickle.com/ffmpeg/old-releases/> (the "release" links on the main page move to
/// each new version; these files do not). Version 6.0.1, published 2023-11-11, pinned on
/// 2026-11-29. License: GPL-3.0 (configured with `--enable-gpl --enable-version3`; `GPLv3.txt`
/// and `readme.txt` are in the archive, and the publisher offers the source), which suits a
/// GPL-3.0-or-later app. The publisher's `.md5` files for these archives are gone (404), so each
/// SHA-256 is of the archive as downloaded on 2026-11-29, its size matching the listing (39M and
/// 18M). The x86_64 build was run once then: `ffmpeg -encoders` lists `aac`, `libx264` and
/// `libx264rgb`.
pub(super) static PINS: [Pin; 2] = [
    Pin {
        arch: "x86_64",
        url: "https://johnvansickle.com/ffmpeg/old-releases/ffmpeg-6.0.1-amd64-static.tar.xz",
        sha256: "28268bf402f1083833ea269331587f60a242848880073be8016501d864bd07a5",
        bytes: 41_164_188,
        entry: "ffmpeg-6.0.1-amd64-static/ffmpeg",
    },
    Pin {
        arch: "aarch64",
        url: "https://johnvansickle.com/ffmpeg/old-releases/ffmpeg-6.0.1-arm64-static.tar.xz",
        sha256: "7dbd8e2f47bd83de591b9d6ea70e67d32d9aa97e7d47ae402b60c2fe3fd4d0ab",
        bytes: 18_994_172,
        entry: "ffmpeg-6.0.1-arm64-static/ffmpeg",
    },
];

/// The largest program taken from an archive (the x86_64 one is 79 MB).
const MAX_PROGRAM: u64 = 200_000_000;

/// The pin for a processor architecture (`std::env::consts::ARCH`).
pub(super) fn pin_for(arch: &str) -> Option<&'static Pin> {
    PINS.iter().find(|p| p.arch == arch)
}

/// The pin for this computer: Linux only.
pub(super) fn pin_here() -> Option<&'static Pin> {
    if cfg!(target_os = "linux") {
        pin_for(std::env::consts::ARCH)
    } else {
        None
    }
}

/// Where the downloaded ffmpeg is kept.
pub(crate) fn installed_path(data_dir: &Path) -> PathBuf {
    data_dir
        .join("tools")
        .join(format!("ffmpeg-{VERSION}"))
        .join("ffmpeg")
}

/// What needs ffmpeg.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Purpose {
    Voice,
    Clip,
}

/// Why a download did not end with a working ffmpeg. The log has the details; the banner says
/// [`Problem::text`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Problem {
    /// No pinned build for this computer.
    Unsupported,
    /// No answer, a refused or cut-short download.
    Network,
    /// The archive is not the pinned one, or has no plain `ffmpeg` at its place.
    Damaged,
    /// A file could not be written.
    Disk,
    /// The program did not run (`-version` failed).
    WontRun,
}

impl Problem {
    pub(super) fn text(self) -> &'static str {
        match self {
            Problem::Unsupported => {
                "Voice messages and video clips need ffmpeg, and IronTeams can't download it for this kind of computer."
            }
            Problem::Network => {
                "Couldn't download ffmpeg. Check the internet connection and try again."
            }
            Problem::Damaged => {
                "The ffmpeg download wasn't the expected file, so IronTeams didn't use it. Try again later."
            }
            Problem::Disk => {
                "Couldn't save ffmpeg on this computer. Check that there is free disk space and try again."
            }
            Problem::WontRun => {
                "The downloaded ffmpeg doesn't run on this computer, so IronTeams didn't use it."
            }
        }
    }

    /// Whether "Try again" can help.
    pub(super) fn retry(self) -> bool {
        matches!(self, Problem::Network | Problem::Disk)
    }
}

/// The banner's offer when `purpose` needs ffmpeg.
pub(super) fn offer_text(purpose: Purpose) -> &'static str {
    match purpose {
        Purpose::Voice => {
            "Voice messages need ffmpeg, a free program that turns the recording into the format Teams plays."
        }
        Purpose::Clip => "Video clips need ffmpeg, a free program that makes the clip Teams plays.",
    }
}

/// The banner's button: the size of the download, rounded to whole megabytes.
pub(super) fn button_text(pin: &Pin) -> String {
    format!(
        "Download ffmpeg (about {} MB)",
        (pin.bytes + 500_000) / 1_000_000
    )
}

/// The banner while the archive comes in.
pub(super) fn progress_text(percent: u8) -> String {
    format!("Downloading ffmpeg… {percent}%")
}

/// The banner while the archive is checked and unpacked.
pub(super) const CHECKING: &str = "Checking ffmpeg…";
/// The notice when ffmpeg is installed.
pub(super) const READY: &str =
    "ffmpeg is ready. You can record voice messages and video clips now.";
/// What Windows and macOS keep saying when a voice message cannot be encoded.
const VOICE_INSTALL: &str =
    "Install ffmpeg to send voice messages: it turns the recording into the format Teams plays.";

/// `got` of `total` bytes, in percent (0 to 100).
pub(super) fn percent(got: u64, total: u64) -> u8 {
    if total == 0 {
        return 100;
    }
    (got.min(total) * 100 / total) as u8
}

/// The error the video clip recorder opens with when ffmpeg cannot be run; the engine then
/// offers the download (`Engine::ffmpeg_missing`). Its text is the line the recorder shows.
#[derive(Debug)]
#[cfg_attr(not(feature = "calls"), allow(dead_code))]
pub(super) struct ClipNeedsFfmpeg;

impl std::fmt::Display for ClipNeedsFfmpeg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if !cfg!(target_os = "linux") {
            "Install ffmpeg to record video clips: it makes the clip Teams plays."
        } else if pin_here().is_some() {
            "Video clips need ffmpeg: download it with the button at the top of the chat."
        } else {
            Problem::Unsupported.text()
        })
    }
}

impl std::error::Error for ClipNeedsFfmpeg {}

/// Whether the SHA-256 of everything `data` reads is `expected` (lower-case hex).
pub(super) fn sha256_matches(mut data: impl Read, expected: &str) -> std::io::Result<bool> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match data.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let hex: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(hex == expected)
}

/// Writes the entry of the tar `archive` at exactly the path `entry` to `out`, a new file. Only a
/// plain file is taken: a link at that path is refused, and no other entry is ever written,
/// whatever its name (`../x` included).
pub(super) fn extract_entry(archive: impl Read, entry: &str, out: &Path) -> Result<(), Problem> {
    let mut archive = tar::Archive::new(archive);
    for item in archive.entries().map_err(damaged)? {
        let mut item = item.map_err(damaged)?;
        if &*item.path_bytes() != entry.as_bytes() {
            continue;
        }
        if item.header().entry_type() != tar::EntryType::Regular || item.size() > MAX_PROGRAM {
            tracing::warn!(
                entry,
                "ffmpeg download: the program in the archive is not a plain file"
            );
            return Err(Problem::Damaged);
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(out)
            .map_err(disk)?;
        std::io::copy(&mut item, &mut file).map_err(disk)?;
        file.sync_all().map_err(disk)?;
        return Ok(());
    }
    tracing::warn!(entry, "ffmpeg download: the archive has no such program");
    Err(Problem::Damaged)
}

fn damaged(err: std::io::Error) -> Problem {
    tracing::warn!(%err, "ffmpeg download: unreadable archive");
    Problem::Damaged
}

fn disk(err: std::io::Error) -> Problem {
    tracing::warn!(%err, "ffmpeg download: could not write");
    Problem::Disk
}

fn network(err: reqwest::Error) -> Problem {
    tracing::warn!(%err, "ffmpeg download failed");
    Problem::Network
}

/// A download is running (one at a time).
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Downloads `pin` to `to`, reporting the percent as it changes. The size must be exactly the
/// pinned one.
async fn fetch(pin: &Pin, to: &Path, progress: &(impl Fn(String) + Sync)) -> Result<(), Problem> {
    teams_proto::client::install_crypto_provider();
    let client = reqwest::Client::builder()
        .user_agent("IronTeams")
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(network)?;
    let mut reply = client.get(pin.url).send().await.map_err(network)?;
    if reply.status().as_u16() != 200 {
        tracing::warn!(status = %reply.status(), "ffmpeg download refused");
        return Err(Problem::Network);
    }
    let mut file = std::fs::File::create(to).map_err(disk)?;
    let mut got: u64 = 0;
    let mut shown = 0;
    while let Some(chunk) = reply.chunk().await.map_err(network)? {
        got += chunk.len() as u64;
        if got > pin.bytes {
            tracing::warn!(got, "ffmpeg download: larger than the pinned archive");
            return Err(Problem::Damaged);
        }
        file.write_all(&chunk).map_err(disk)?;
        let now = percent(got, pin.bytes);
        if now != shown {
            shown = now;
            progress(progress_text(now));
        }
    }
    if got != pin.bytes {
        tracing::warn!(got, "ffmpeg download cut short");
        return Err(Problem::Network);
    }
    file.sync_all().map_err(disk)
}

/// Checks the downloaded `archive` against the pin, then puts its ffmpeg at `target` (blocking).
fn unpack(pin: &Pin, archive: &Path, target: &Path) -> Result<(), Problem> {
    let file = std::fs::File::open(archive).map_err(disk)?;
    if !sha256_matches(std::io::BufReader::new(file), pin.sha256).map_err(disk)? {
        tracing::warn!(
            url = pin.url,
            "ffmpeg download: SHA-256 does not match the pin"
        );
        return Err(Problem::Damaged);
    }
    let dir = target.parent().ok_or(Problem::Disk)?;
    std::fs::create_dir_all(dir).map_err(disk)?;
    let tmp = dir.join(format!(".ffmpeg.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let done = place(pin, archive, &tmp, target);
    // Gone already when it was renamed into place.
    let _ = std::fs::remove_file(&tmp);
    done
}

/// Unpacks the program to `tmp`, makes it executable, runs it once and renames it to `target`.
fn place(pin: &Pin, archive: &Path, tmp: &Path, target: &Path) -> Result<(), Problem> {
    let file = std::fs::File::open(archive).map_err(disk)?;
    let xz = lzma_rust2::XzReader::new(std::io::BufReader::new(file), false);
    extract_entry(xz, pin.entry, tmp)?;
    make_executable(tmp).map_err(disk)?;
    if !runs(tmp) {
        return Err(Problem::WontRun);
    }
    std::fs::rename(tmp, target).map_err(disk)
}

#[cfg(unix)]
fn make_executable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn make_executable(_: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Whether `program -version` succeeds. Tried up to three times: a file just written can be
/// "busy" for a moment while another thread starts a process.
fn runs(program: &Path) -> bool {
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(300));
        }
        let mut command = std::process::Command::new(program);
        voice::no_console(&mut command);
        let status = command
            .arg("-version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        match status {
            Ok(status) => return status.success(),
            Err(err) => tracing::info!(%err, attempt, "ffmpeg download: could not start it"),
        }
    }
    false
}

/// Downloads, checks and installs `pin` under `data_dir`. The archive is deleted in every case.
async fn install(
    pin: &'static Pin,
    data_dir: PathBuf,
    progress: impl Fn(String) + Sync,
) -> Result<PathBuf, Problem> {
    let tools = data_dir.join("tools");
    std::fs::create_dir_all(&tools).map_err(disk)?;
    let archive = tools.join(format!(
        ".ffmpeg-{VERSION}-{}.{}.part",
        pin.arch,
        std::process::id()
    ));
    let target = installed_path(&data_dir);
    let mut done = fetch(pin, &archive, &progress).await;
    if done.is_ok() {
        progress(CHECKING.into());
        let (archive, target) = (archive.clone(), target.clone());
        done = tokio::task::spawn_blocking(move || unpack(pin, &archive, &target))
            .await
            .unwrap_or(Err(Problem::Disk));
    }
    let _ = std::fs::remove_file(&archive);
    done.map(|()| target)
}

impl Engine {
    /// `purpose` needs ffmpeg and it cannot be run. On Linux the banner offers the download (or
    /// says there is none for this computer); Windows and macOS keep saying to install it (a
    /// video clip's recorder shows [`ClipNeedsFfmpeg`] itself).
    pub(super) fn ffmpeg_missing(&self, purpose: Purpose) {
        if !cfg!(target_os = "linux") {
            if purpose == Purpose::Voice {
                self.ui.banner(VOICE_INSTALL.into());
            }
            return;
        }
        match pin_here() {
            Some(pin) => self
                .ui
                .ffmpeg_banner(offer_text(purpose).into(), button_text(pin)),
            None if purpose == Purpose::Voice => self.ui.banner(Problem::Unsupported.text().into()),
            None => {}
        }
    }

    /// "Download ffmpeg" was clicked: downloads, checks and installs it in the background, with
    /// the progress in the banner, then says it is ready (the user records again).
    pub(super) fn download_ffmpeg(self: &Arc<Self>) {
        if crate::external::suppressed() {
            tracing::info!("ffmpeg not downloaded (demo mode or test)");
            return;
        }
        let Some(pin) = pin_here() else {
            self.ui.banner(Problem::Unsupported.text().into());
            return;
        };
        let Ok(paths) = session::Paths::new() else {
            self.ui.banner(Problem::Disk.text().into());
            return;
        };
        if RUNNING.swap(true, Ordering::SeqCst) {
            return;
        }
        self.ui.ffmpeg_banner(progress_text(0), String::new());
        let e = self.clone();
        tokio::spawn(async move {
            let shown = e.clone();
            let progress = move |text: String| shown.ui.ffmpeg_banner(text, String::new());
            let done = install(pin, paths.data_dir, progress).await;
            RUNNING.store(false, Ordering::SeqCst);
            match done {
                Ok(path) => {
                    tracing::info!(path = %path.display(), "ffmpeg downloaded");
                    voice::set_downloaded_ffmpeg(path);
                    e.ui.info(READY.into());
                }
                Err(problem) if problem.retry() => {
                    e.ui.ffmpeg_banner(problem.text().into(), "Try again".into());
                }
                Err(problem) => e.ui.banner(problem.text().into()),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tar of `(name, kind, data)` entries, the names written as given (`../x` included).
    fn tar_of(entries: &[(&str, tar::EntryType, &str)]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (name, kind, data) in entries {
            let mut header = tar::Header::new_old();
            header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            header.set_entry_type(*kind);
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            if *kind == tar::EntryType::Symlink || *kind == tar::EntryType::Link {
                header.as_old_mut().linkname[..8].copy_from_slice(b"/bin/xyz");
            }
            header.set_cksum();
            builder.append(&header, data.as_bytes()).unwrap();
        }
        builder.into_inner().unwrap()
    }

    const ENTRY: &str = "ffmpeg-6.0.1-amd64-static/ffmpeg";

    fn files_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn each_linux_architecture_has_a_versioned_https_archive() {
        let x86 = pin_for("x86_64").expect("x86_64");
        assert_eq!(
            x86.url,
            "https://johnvansickle.com/ffmpeg/old-releases/ffmpeg-6.0.1-amd64-static.tar.xz"
        );
        assert_eq!(x86.entry, ENTRY);
        let arm = pin_for("aarch64").expect("aarch64");
        assert_eq!(
            arm.url,
            "https://johnvansickle.com/ffmpeg/old-releases/ffmpeg-6.0.1-arm64-static.tar.xz"
        );
        assert_eq!(arm.entry, "ffmpeg-6.0.1-arm64-static/ffmpeg");
        for other in ["x86", "arm", "riscv64", "powerpc64", "loongarch64", ""] {
            assert_eq!(pin_for(other), None, "{other}");
        }
        for pin in &PINS {
            assert!(pin.url.starts_with("https://"), "{}", pin.url);
            assert!(pin.url.contains("/old-releases/"), "{}", pin.url);
            assert!(
                pin.url.contains(&format!("ffmpeg-{VERSION}-")),
                "{}",
                pin.url
            );
            assert!(!pin.url.contains("latest") && !pin.url.contains("-release-"));
            // The program sits in the folder the archive is named after.
            let name = pin.url.rsplit('/').next().unwrap();
            let folder = name.strip_suffix(".tar.xz").unwrap();
            assert_eq!(pin.entry, format!("{folder}/ffmpeg"));
            assert_eq!(pin.sha256.len(), 64);
            assert!(
                pin.sha256
                    .chars()
                    .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
                "{}",
                pin.sha256
            );
            assert!(pin.bytes > 1_000_000);
        }
    }

    #[test]
    fn only_linux_is_offered_a_download() {
        assert_eq!(
            pin_here().is_some(),
            cfg!(target_os = "linux") && pin_for(std::env::consts::ARCH).is_some()
        );
    }

    #[test]
    fn the_program_goes_to_a_versioned_folder_of_the_data_dir() {
        assert_eq!(
            installed_path(Path::new("/home/a/.local/share/ironteams")),
            Path::new("/home/a/.local/share/ironteams/tools/ffmpeg-6.0.1/ffmpeg")
        );
    }

    #[test]
    fn the_hash_must_match_the_pin() {
        // SHA-256 of "abc" (FIPS 180-2).
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(sha256_matches(&b"abc"[..], abc).unwrap());
        assert!(!sha256_matches(&b"abd"[..], abc).unwrap());
        assert!(!sha256_matches(&b"abc "[..], abc).unwrap());
        assert!(!sha256_matches(&b""[..], abc).unwrap());
        assert!(!sha256_matches(&b"abc"[..], &abc.to_uppercase()).unwrap());
    }

    #[test]
    fn only_the_program_at_its_exact_path_is_unpacked() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("ffmpeg.tmp");
        let archive = tar_of(&[
            (
                "ffmpeg-6.0.1-amd64-static/GPLv3.txt",
                tar::EntryType::Regular,
                "GPL",
            ),
            (
                "ffmpeg-6.0.1-amd64-static/ffprobe",
                tar::EntryType::Regular,
                "probe",
            ),
            (ENTRY, tar::EntryType::Regular, "\x7fELF program"),
        ]);
        extract_entry(&archive[..], ENTRY, &out).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), b"\x7fELF program");
        assert_eq!(files_in(dir.path()), ["ffmpeg.tmp"]);
    }

    #[test]
    fn a_path_outside_the_folder_is_never_written() {
        let dir = tempfile::tempdir().unwrap();
        let inner = dir.path().join("inner");
        std::fs::create_dir(&inner).unwrap();
        let out = inner.join("ffmpeg.tmp");
        let archive = tar_of(&[
            ("../ffmpeg", tar::EntryType::Regular, "evil"),
            ("../x", tar::EntryType::Regular, "evil"),
            (
                "ffmpeg-6.0.1-amd64-static/../ffmpeg-6.0.1-amd64-static/ffmpeg",
                tar::EntryType::Regular,
                "evil",
            ),
            (
                "/ffmpeg-6.0.1-amd64-static/ffmpeg",
                tar::EntryType::Regular,
                "evil",
            ),
        ]);
        assert_eq!(
            extract_entry(&archive[..], ENTRY, &out),
            Err(Problem::Damaged)
        );
        assert!(files_in(&inner).is_empty());
        assert_eq!(files_in(dir.path()), ["inner"]);
    }

    #[test]
    fn a_link_in_place_of_the_program_is_refused() {
        for kind in [tar::EntryType::Symlink, tar::EntryType::Link] {
            let dir = tempfile::tempdir().unwrap();
            let out = dir.path().join("ffmpeg.tmp");
            let archive = tar_of(&[(ENTRY, kind, "")]);
            assert_eq!(
                extract_entry(&archive[..], ENTRY, &out),
                Err(Problem::Damaged),
                "{kind:?}"
            );
            assert!(files_in(dir.path()).is_empty(), "{kind:?}");
        }
    }

    #[test]
    fn an_archive_that_is_not_a_tar_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("ffmpeg.tmp");
        let junk = vec![0x55u8; 1500];
        assert_eq!(extract_entry(&junk[..], ENTRY, &out), Err(Problem::Damaged));
        assert!(!out.exists());
    }

    #[test]
    fn the_banner_says_what_it_is_for_and_how_big_it_is() {
        assert_eq!(
            button_text(pin_for("x86_64").unwrap()),
            "Download ffmpeg (about 41 MB)"
        );
        assert_eq!(
            button_text(pin_for("aarch64").unwrap()),
            "Download ffmpeg (about 19 MB)"
        );
        assert!(offer_text(Purpose::Voice).starts_with("Voice messages need ffmpeg"));
        assert!(offer_text(Purpose::Clip).starts_with("Video clips need ffmpeg"));
        assert_eq!(progress_text(42), "Downloading ffmpeg… 42%");
        assert_eq!(
            (percent(0, 200), percent(50, 200), percent(300, 200)),
            (0, 25, 100)
        );
        assert_eq!(percent(5, 0), 100);
    }

    #[test]
    fn every_message_is_plain_language() {
        let problems = [
            Problem::Unsupported,
            Problem::Network,
            Problem::Damaged,
            Problem::Disk,
            Problem::WontRun,
        ];
        let mut texts: Vec<String> = problems.iter().map(|p| p.text().to_owned()).collect();
        texts.extend([
            offer_text(Purpose::Voice).to_owned(),
            offer_text(Purpose::Clip).to_owned(),
            ClipNeedsFfmpeg.to_string(),
            CHECKING.to_owned(),
            READY.to_owned(),
        ]);
        for text in &texts {
            assert!(!text.is_empty());
            for word in [
                "IRONTEAMS_",
                "terminal",
                "PATH",
                "sudo",
                "error:",
                "panicked",
            ] {
                assert!(!text.contains(word), "{text:?} has {word:?}");
            }
        }
        // "Try again" only where trying again can help.
        assert!(Problem::Network.retry() && Problem::Disk.retry());
        assert!(!Problem::Damaged.retry() && !Problem::WontRun.retry());
        assert!(!Problem::Unsupported.retry());
    }
}
