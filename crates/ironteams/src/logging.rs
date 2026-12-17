//! The log of a normal launch. The app starts from a desktop icon or an AppImage, where stdout
//! and stderr go nowhere, so the log is a file in `<data_dir>/logs/` (the folder `ironteams-cli
//! diag` and "Report a problem" already collect), size-rotated so it never grows without limit.
//! The log is the first thing read when something goes wrong, so it holds what the app does: the
//! start and the exit of the process ([`log_start`], [`log_exit`]), every panic with its backtrace
//! and thread, and the HTTP requests (`teams_proto::reqlog`). It holds ids, shortened, and never
//! message text, names, addresses or secrets.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use flate2::Compression;
use flate2::write::GzEncoder;

use tracing_subscriber::EnvFilter;
use tracing_subscriber::prelude::*;

/// Info for the app, the call code and the protocol crate, warnings from everything else. The
/// raw conversation properties of `ongoing_call::capture` are a development aid and stay off.
/// `teams_proto` at info shows its summary of the HTTP traffic (one line per host every 5 minutes)
/// and the sign-in and trouter lines; each request is a debug line, unless it failed or was slow
/// (`teams_proto::http`, see `reqlog`), which is a warning. The other crates log at info (store,
/// OneDrive, calendar, devices and the rest). The WebRTC stack's packet handlers
/// warn about every duplicate SRTP packet and stray STUN reply a relayed call has (20 000 lines
/// in one evening), so [`HandlerWarnings`] lets only a few of each kind through: they are the
/// only place a packet that fails to decrypt or parse shows (a native caller's share that never
/// arrived, 12-09 to 12-16, could have been one). The ICE agent's selector only logs errors,
/// and so do the DTLS handshake's notes on extensions it does not use and on a missing server name,
/// SCTP's refusal of a first packet it has no server config for, and symphonia's "skipped N
/// bytes of junk" when it probes a sound file: warnings the app can do nothing about.
const DEFAULT_FILTER: &str = "ironteams=info,ironteams::ongoing_call::capture=warn,calling=info,teams_proto=info,\
store=info,onedrive=info,calendar=info,devices=info,voice=info,mcp=info,appearance=info,stt=info,tray=info,webhost=info,session=info,apps=info,preview=info,render=info,diag=info,\
rtc::peer_connection::handler=warn,rtc_ice::agent::agent_selector=error,rtc_dtls=error,rtc_sctp::endpoint=error,symphonia_core::formats::probe=error,warn";
const FILE_NAME: &str = "ironteams.log";
/// 10 files of up to 10 MiB, 100 MiB at most: `ironteams.log` and the gzipped `ironteams.log.1.gz`
/// ... `.9.gz`, the oldest deleted.
const MAX_BYTES: u64 = 10 * 1024 * 1024;
const KEEP: usize = 10;

/// The directives to use and whether the user chose them: `IRONTEAMS_LOG` when it is set and
/// valid, the default otherwise.
fn pick_directives(env: Option<&str>) -> (String, bool) {
    match env.map(str::trim) {
        Some(v) if !v.is_empty() && EnvFilter::try_new(v).is_ok() => (v.to_owned(), true),
        _ => (DEFAULT_FILTER.to_owned(), false),
    }
}

/// An append-only log file that moves to `<name>.1.gz` (gzipped; the older ones one up) when the
/// next line would take it over `max` bytes; at most `keep` files exist. A failing disk never
/// reaches the caller: a log must not break the app.
///
/// Every thread writes through one lock, the UI thread too, so the lock never covers the slow
/// part of a rotation once [`RotatingFile::pack_on_thread`] is on (the app's log): the full file
/// is only renamed (`<name>.rotated-<n>`) and the next line goes to a fresh one, while a thread
/// of its own gzips and fsyncs it and moves the older files up (issue #287). A run that ends
/// before that packs what it left on the next open.
struct RotatingFile {
    dir: PathBuf,
    name: String,
    max: u64,
    keep: usize,
    file: Option<File>,
    size: u64,
    /// The packing thread's queue; `None`: rotations pack here (tests, or no thread).
    packer: Option<Sender<Pack>>,
    /// Pack on a thread of its own (started on the first rotation).
    on_thread: bool,
    /// The number of the next renamed file.
    rotated: u64,
}

/// What the packing thread does, in order.
enum Pack {
    /// Gzip this renamed log into `<name>.1.gz`, the older files one up.
    File(PathBuf),
    /// Everything before was packed (tests).
    #[cfg(test)]
    Done(Sender<()>),
    /// Waits until the sender is dropped or sends (tests: a slow disk).
    #[cfg(test)]
    Hold(std::sync::mpsc::Receiver<()>),
}

/// Where the files of a log are and how many are kept: what packing needs, on any thread.
#[derive(Clone)]
struct Files {
    dir: PathBuf,
    name: String,
    keep: usize,
}

impl Files {
    /// `<name>.<n>.gz`, the `n`th older file.
    fn numbered(&self, n: usize) -> PathBuf {
        self.dir.join(format!("{}.{n}.gz", self.name))
    }

    /// The renamed full log `staged` becomes `<name>.1.gz`: the oldest is deleted and the others
    /// move one up first. A file that cannot be compressed is dropped rather than kept plain.
    fn pack(&self, staged: &Path) {
        if self.keep > 1 {
            let _ = fs::remove_file(self.numbered(self.keep - 1));
            for n in (1..self.keep - 1).rev() {
                let _ = fs::rename(self.numbered(n), self.numbered(n + 1));
            }
            // A few tenths of a second for 10 MiB of text (more on a busy disk), once per
            // 10 MiB.
            let _ = gzip_file(staged, &self.numbered(1));
        }
        let _ = fs::remove_file(staged);
    }

    /// The renamed logs a run left unpacked, oldest first.
    fn leftovers(&self) -> Vec<PathBuf> {
        let prefix = format!("{}.rotated-", self.name);
        let mut found: Vec<(u64, PathBuf)> = fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let n = name.strip_prefix(&prefix)?.parse().ok()?;
                Some((n, e.path()))
            })
            .collect();
        found.sort();
        found.into_iter().map(|(_, p)| p).collect()
    }
}

/// The packing thread: packs the renamed logs in the order they were rotated.
fn pack_thread(files: Files, jobs: std::sync::mpsc::Receiver<Pack>) {
    for job in jobs {
        match job {
            Pack::File(staged) => files.pack(&staged),
            #[cfg(test)]
            Pack::Done(done) => {
                let _ = done.send(());
            }
            #[cfg(test)]
            Pack::Hold(release) => {
                let _ = release.recv();
            }
        }
    }
}

impl RotatingFile {
    /// Fails when `dir` cannot be created or the file opened, so the caller can fall back.
    fn open(dir: &Path, name: &str, max: u64, keep: usize) -> io::Result<RotatingFile> {
        fs::create_dir_all(dir)?;
        let mut log = RotatingFile {
            dir: dir.to_path_buf(),
            name: name.to_owned(),
            max,
            keep: keep.max(1),
            file: None,
            size: 0,
            packer: None,
            on_thread: false,
            rotated: 0,
        };
        log.compress_legacy();
        let files = log.files();
        for staged in files.leftovers() {
            files.pack(&staged);
        }
        log.reopen()?;
        Ok(log)
    }

    /// Rotations pack on a thread of their own from now on (the app's log).
    fn pack_on_thread(mut self) -> RotatingFile {
        self.on_thread = true;
        self
    }

    fn files(&self) -> Files {
        Files {
            dir: self.dir.clone(),
            name: self.name.clone(),
            keep: self.keep,
        }
    }

    /// `<name>.<n>.gz`, the `n`th older file.
    fn numbered(&self, n: usize) -> PathBuf {
        self.files().numbered(n)
    }

    /// Versions up to 0.2.1 kept the older files plain (`<name>.1` ...): they are gzipped in
    /// place on the next start, so no history is lost and none stays uncompressed.
    fn compress_legacy(&self) {
        for n in 1..self.keep {
            let plain = self.dir.join(format!("{}.{n}", self.name));
            if plain.is_file()
                && (self.numbered(n).exists() || gzip_file(&plain, &self.numbered(n)).is_ok())
            {
                let _ = fs::remove_file(&plain);
            }
        }
    }

    fn reopen(&mut self) -> io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.create(true).append(true);
        // Ids and urls are in it: the user's own, like the config.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let file = opts.open(self.dir.join(&self.name))?;
        self.size = file.metadata().map_or(0, |m| m.len());
        self.file = Some(file);
        Ok(())
    }

    /// Under the writers' lock: only a rename (and a reopen) here; the packing is queued.
    fn rotate(&mut self) {
        self.file = None;
        let current = self.dir.join(&self.name);
        if self.keep == 1 {
            let _ = fs::remove_file(&current);
            let _ = self.reopen();
            return;
        }
        let staged = self
            .dir
            .join(format!("{}.rotated-{}", self.name, self.rotated));
        self.rotated += 1;
        if fs::rename(&current, &staged).is_err() {
            // Nothing to pack; the log stays bounded.
            let _ = fs::remove_file(&current);
            let _ = self.reopen();
            return;
        }
        let _ = self.reopen();
        let unsent = match self.packer() {
            Some(tx) => tx.send(Pack::File(staged)).err().map(|e| e.0),
            None => Some(Pack::File(staged)),
        };
        // No thread, or it is gone: pack here rather than leave the file plain.
        if let Some(Pack::File(staged)) = unsent {
            self.packer = None;
            self.files().pack(&staged);
        }
    }

    /// The packing thread's queue, started on first use; `None` when rotations pack here.
    fn packer(&mut self) -> Option<&Sender<Pack>> {
        if self.on_thread && self.packer.is_none() {
            let (tx, rx) = channel();
            let files = self.files();
            let spawned = std::thread::Builder::new()
                .name("ironteams-log-pack".into())
                .spawn(move || pack_thread(files, rx));
            match spawned {
                Ok(_) => self.packer = Some(tx),
                // Packed here from now on.
                Err(_) => self.on_thread = false,
            }
        }
        self.packer.as_ref()
    }

    /// Waits until every rotation so far is packed (tests).
    #[cfg(test)]
    fn settle(&self) {
        if let Some(tx) = &self.packer {
            let (done, wait) = channel();
            if tx.send(Pack::Done(done)).is_ok() {
                let _ = wait.recv();
            }
        }
    }
}

/// Writes `from` gzipped to `to` (private to the user, like the log); a failed write leaves no
/// half file.
fn gzip_file(from: &Path, to: &Path) -> io::Result<()> {
    let result = (|| {
        let mut input = File::open(from)?;
        let mut opts = OpenOptions::new();
        opts.create(true).write(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let mut out = GzEncoder::new(opts.open(to)?, Compression::fast());
        io::copy(&mut input, &mut out)?;
        out.finish()?.sync_all()
    })();
    if result.is_err() {
        let _ = fs::remove_file(to);
    }
    result
}

impl Write for RotatingFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.size > 0 && self.size + buf.len() as u64 > self.max {
            self.rotate();
        }
        if self.file.is_none() {
            let _ = self.reopen();
        }
        if let Some(file) = &mut self.file
            && file.write_all(buf).is_ok()
        {
            self.size += buf.len() as u64;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// One file shared by every thread's writer.
#[derive(Clone)]
struct SharedLog(Arc<Mutex<RotatingFile>>);

impl Write for SharedLog {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Starts logging for the app: to `<logs_dir>/ironteams.log` when `logs_dir` is given and
/// writable, to stdout otherwise (no folder, demo mode, a read-only data folder: the way it
/// was before). `IRONTEAMS_LOG` replaces the default filter, and when it is set the lines also
/// go to stdout, so a developer who asked for a level sees it in the terminal as well as in
/// the file. A panic, with its backtrace, is written to the same log.
pub fn init(logs_dir: Option<&Path>) {
    let (directives, explicit) = pick_directives(compat::var("IRONTEAMS_LOG").ok().as_deref());
    let file = logs_dir
        .and_then(|dir| RotatingFile::open(dir, FILE_NAME, MAX_BYTES, KEEP).ok())
        .map(|f| SharedLog(Arc::new(Mutex::new(f.pack_on_thread()))));
    let console = explicit || file.is_none();
    let to_file = file.map(|log| {
        tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(move || log.clone())
    });
    let to_console = console.then(|| tracing_subscriber::fmt::layer().with_writer(io::stdout));
    let _ = tracing_subscriber::registry()
        .with(EnvFilter::new(directives))
        .with(HandlerWarnings::default())
        .with(to_file)
        .with(to_console)
        .try_init();
    install_panic_hook();
}

/// The WebRTC packet handlers' target: one warning per packet they drop.
const HANDLER_TARGET: &str = "rtc::peer_connection::handler";
/// How many of one kind of handler warning go to the log before the rest are thinned out.
const HANDLER_FIRST: u32 = 3;
/// After those, one of the kind at most this often.
const HANDLER_EVERY: std::time::Duration = std::time::Duration::from_secs(60);
/// At most this many kinds are told apart; the rest share one.
const HANDLER_KINDS: usize = 256;

/// Thins out the WebRTC packet handlers' warnings: the first [`HANDLER_FIRST`] of each kind, then
/// one per [`HANDLER_EVERY`]. A kind is the message with its numbers taken out, the SSRC kept
/// (`srtp ssrc=19635 index=…: duplicated`), so a stream that fails on its own still shows.
#[derive(Default)]
struct HandlerWarnings {
    kinds: Mutex<std::collections::HashMap<String, (u32, Instant)>>,
}

impl HandlerWarnings {
    /// Whether a warning with this text goes to the log at `now`.
    fn admit(&self, message: &str, now: Instant) -> bool {
        let mut kinds = self.kinds.lock().unwrap_or_else(|e| e.into_inner());
        let mut kind = handler_warning_kind(message);
        if !kinds.contains_key(&kind) && kinds.len() >= HANDLER_KINDS {
            kind = String::from("other");
        }
        let seen = kinds.entry(kind).or_insert((0, now));
        seen.0 += 1;
        if seen.0 <= HANDLER_FIRST {
            seen.1 = now;
            return true;
        }
        if now.saturating_duration_since(seen.1) >= HANDLER_EVERY {
            seen.1 = now;
            return true;
        }
        false
    }
}

/// The kind of a handler warning: its text without digits, but with the SSRC it names.
fn handler_warning_kind(message: &str) -> String {
    let ssrc: String = message
        .split("ssrc=")
        .nth(1)
        .map(|rest| rest.chars().take_while(char::is_ascii_digit).collect())
        .unwrap_or_default();
    let text: String = message.chars().filter(|c| !c.is_ascii_digit()).collect();
    format!("{text}|{ssrc}")
}

/// The `message` of an event and, for a `log` record (webrtc-rs logs through `log`, which
/// `tracing-log` turns into events of target `log`), the `log.target` it came from.
#[derive(Default)]
struct MessageText {
    message: String,
    log_target: String,
}

impl tracing::field::Visit for MessageText {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        match field.name() {
            "message" => self.message = format!("{value:?}"),
            "log.target" => self.log_target = format!("{value:?}"),
            _ => {}
        }
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        match field.name() {
            "message" => self.message = value.to_owned(),
            "log.target" => self.log_target = value.to_owned(),
            _ => {}
        }
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for HandlerWarnings {
    fn event_enabled(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) -> bool {
        let target = event.metadata().target();
        if target != HANDLER_TARGET && target != "log" {
            return true;
        }
        let mut text = MessageText::default();
        event.record(&mut text);
        if target == "log" && text.log_target != HANDLER_TARGET {
            return true;
        }
        self.admit(&text.message, Instant::now())
    }
}

/// When the process started, for the uptime in [`log_exit`].
static STARTED: OnceLock<Instant> = OnceLock::new();

/// The first lines of a run: what version on what system, so a log that comes without a bug
/// report still says what produced it. `data_dir` is where the data lives, the home folder
/// written as `~`.
pub fn log_start(data_dir: Option<&Path>) {
    STARTED.get_or_init(Instant::now);
    let env = |name: &str| compat::var(name).unwrap_or_default();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        git = env!("IRONTEAMS_GIT_SHA"),
        os = %os_name(),
        arch = std::env::consts::ARCH,
        desktop = %env("XDG_CURRENT_DESKTOP"),
        session = %env("XDG_SESSION_TYPE"),
        wayland = compat::var_os("WAYLAND_DISPLAY").is_some(),
        x11 = compat::var_os("DISPLAY").is_some(),
        demo = compat::var_os("IRONTEAMS_DEMO").is_some(),
        pid = std::process::id(),
        data_dir = %data_dir.map(tilde).unwrap_or_default(),
        "process start"
    );
}

/// The last line of a run that ended on its own (a quit, not a crash): how long it ran. Also
/// writes the HTTP summary of the minutes since the last one.
pub fn log_exit() {
    teams_proto::reqlog::flush_summary();
    let up = STARTED.get().map_or(0, |t| t.elapsed().as_secs());
    tracing::info!(uptime_s = up, pid = std::process::id(), "clean exit");
}

/// `linux ubuntu 24.04`, `windows`, `macos`: the OS and, where the system file says it, the
/// distribution.
fn os_name() -> String {
    let os = std::env::consts::OS;
    let release = fs::read_to_string("/etc/os-release").unwrap_or_default();
    let field = |key: &str| {
        release
            .lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(|v| v.trim().trim_matches('"').to_owned())
            .unwrap_or_default()
    };
    let (id, version) = (field("ID"), field("VERSION_ID"));
    format!("{os} {id} {version}").trim().to_owned()
}

/// `path` with the home folder as `~`, so the log does not carry the user name.
fn tilde(path: &Path) -> String {
    let home = compat::var_os("HOME").or_else(|| compat::var_os("USERPROFILE"));
    match home.as_deref().map(Path::new).map(|h| path.strip_prefix(h)) {
        Some(Ok(rest)) => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

/// What the panic hook calls before it logs: the crash reports' sink. It runs inside the panic
/// hook, so it must not panic, log through `tracing`, or wait for a lock.
pub type PanicSink = fn(&std::panic::PanicHookInfo<'_>);

static PANIC_SINK: OnceLock<PanicSink> = OnceLock::new();

/// Registers the panic sink, once per process (`backend::reports::crash::early_init`).
pub fn set_panic_sink(sink: PanicSink) {
    let _ = PANIC_SINK.set(sink);
}

/// The panic goes to the sink first (a crash report file, when that is on), then to the log,
/// then to the hook that was there (the message on stderr).
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(sink) = PANIC_SINK.get() {
            sink(info);
        }
        let backtrace = std::backtrace::Backtrace::force_capture();
        // The hook runs on the thread that panicked, a tokio worker or a task included; `info`
        // holds the location and the message.
        let thread = std::thread::current();
        let thread = thread.name().unwrap_or("<unnamed>");
        tracing::error!("panic: {info}\nthread: {thread}\n{backtrace}");
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn lines(dir: &Path, name: &str) -> String {
        fs::read_to_string(dir.join(name)).unwrap_or_default()
    }

    /// The text of a gzipped file.
    fn unzipped(dir: &Path, name: &str) -> String {
        let mut text = String::new();
        flate2::read::GzDecoder::new(File::open(dir.join(name)).unwrap())
            .read_to_string(&mut text)
            .unwrap();
        text
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn filter_is_the_default_without_the_variable() {
        assert_eq!(pick_directives(None), (DEFAULT_FILTER.to_owned(), false));
        assert_eq!(
            pick_directives(Some("  ")),
            (DEFAULT_FILTER.to_owned(), false)
        );
    }

    #[test]
    fn default_filter_parses_and_keeps_the_noisy_targets_to_errors() {
        assert!(EnvFilter::try_new(DEFAULT_FILTER).is_ok());
        // The packet handlers warn, thinned out by `HandlerWarnings`.
        assert!(DEFAULT_FILTER.contains("rtc::peer_connection::handler=warn"));
        assert!(DEFAULT_FILTER.contains("rtc_ice::agent::agent_selector=error"));
        for target in [
            "rtc_dtls=error",
            "rtc_sctp::endpoint=error",
            "symphonia_core::formats::probe=error",
        ] {
            assert!(DEFAULT_FILTER.contains(target), "{target}");
        }
    }

    #[test]
    fn handler_warnings_show_the_first_of_each_kind_then_one_a_minute() {
        let w = HandlerWarnings::default();
        let t = Instant::now();
        let dup = |index: u32| {
            format!("SrtpHandler.handle_read got error: srtp ssrc=1000 index={index}: duplicated")
        };
        let shown = (0..100).filter(|i| w.admit(&dup(*i), t)).count();
        assert_eq!(shown, HANDLER_FIRST as usize, "a flood of one kind is cut");
        assert!(
            w.admit(&dup(7), t + HANDLER_EVERY),
            "and shows again a minute later"
        );
        assert!(!w.admit(&dup(8), t + HANDLER_EVERY));
        // Another SSRC, or another reason, is another kind.
        assert!(w.admit(
            "SrtpHandler.handle_read got error: srtp ssrc=19635 index=4: duplicated",
            t
        ));
        assert!(w.admit(
            "SrtpHandler.handle_read got error: srtp ssrc=1000 index=9: failed to verify auth tag",
            t
        ));
    }

    #[test]
    fn a_handler_warning_kind_drops_the_numbers_but_keeps_the_ssrc() {
        assert_eq!(
            handler_warning_kind("srtp ssrc=19635 index=58156: duplicated"),
            "srtp ssrc= index=: duplicated|19635"
        );
        assert_eq!(
            handler_warning_kind("IceHandler.handle_read got error: unhandled STUN packet"),
            "IceHandler.handle_read got error: unhandled STUN packet|"
        );
    }

    #[test]
    fn filter_is_the_variable_when_it_is_valid() {
        let (d, explicit) = pick_directives(Some("warn,ironteams=debug"));
        assert_eq!((d.as_str(), explicit), ("warn,ironteams=debug", true));
    }

    #[test]
    fn filter_falls_back_when_the_variable_is_not_a_filter() {
        assert_eq!(
            pick_directives(Some("ironteams=[")),
            (DEFAULT_FILTER.to_owned(), false)
        );
    }

    #[test]
    fn the_default_filter_parses() {
        assert!(EnvFilter::try_new(DEFAULT_FILTER).is_ok());
    }

    #[test]
    fn the_home_folder_is_written_as_a_tilde() {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        if let Some(home) = home.filter(|h| h.is_absolute() && h.as_os_str().len() > 1) {
            assert_eq!(
                tilde(&home.join(".local/share/ironteams")),
                "~/.local/share/ironteams"
            );
        }
        assert_eq!(tilde(Path::new("/srv/data")), "/srv/data");
    }

    #[test]
    fn the_default_filter_shows_the_http_summary_and_failures_not_each_request() {
        assert!(DEFAULT_FILTER.contains("teams_proto=info"));
        assert!(!DEFAULT_FILTER.contains("teams_proto::http"));
    }

    #[test]
    fn writes_append_to_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = RotatingFile::open(dir.path(), "a.log", 1000, 3).unwrap();
        log.write_all(b"one\n").unwrap();
        log.write_all(b"two\n").unwrap();
        assert_eq!(lines(dir.path(), "a.log"), "one\ntwo\n");
    }

    #[test]
    fn a_new_process_appends_to_what_is_there() {
        let dir = tempfile::tempdir().unwrap();
        RotatingFile::open(dir.path(), "a.log", 1000, 3)
            .unwrap()
            .write_all(b"first\n")
            .unwrap();
        let mut again = RotatingFile::open(dir.path(), "a.log", 1000, 3).unwrap();
        again.write_all(b"second\n").unwrap();
        assert_eq!(lines(dir.path(), "a.log"), "first\nsecond\n");
    }

    #[test]
    fn rotates_when_the_next_line_would_pass_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = RotatingFile::open(dir.path(), "a.log", 10, 3).unwrap();
        log.write_all(b"12345678\n").unwrap();
        log.write_all(b"abcdefgh\n").unwrap();
        assert_eq!(lines(dir.path(), "a.log"), "abcdefgh\n");
        assert_eq!(unzipped(dir.path(), "a.log.1.gz"), "12345678\n");
        assert_eq!(files(dir.path()), ["a.log", "a.log.1.gz"]);
    }

    #[test]
    fn keeps_at_most_the_given_number_of_files_and_deletes_the_oldest() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = RotatingFile::open(dir.path(), "a.log", 5, 3).unwrap();
        for line in ["aaaa\n", "bbbb\n", "cccc\n", "dddd\n", "eeee\n"] {
            log.write_all(line.as_bytes()).unwrap();
        }
        assert_eq!(files(dir.path()), ["a.log", "a.log.1.gz", "a.log.2.gz"]);
        assert_eq!(lines(dir.path(), "a.log"), "eeee\n");
        assert_eq!(unzipped(dir.path(), "a.log.1.gz"), "dddd\n");
        assert_eq!(unzipped(dir.path(), "a.log.2.gz"), "cccc\n");
    }

    #[test]
    fn packing_on_a_thread_keeps_the_same_files_in_the_same_order() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = RotatingFile::open(dir.path(), "a.log", 5, KEEP)
            .unwrap()
            .pack_on_thread();
        for i in 0..14 {
            log.write_all(format!("{i:03}\n\n").as_bytes()).unwrap();
        }
        log.settle();
        let mut want = vec!["a.log".to_owned()];
        want.extend((1..KEEP).map(|n| format!("a.log.{n}.gz")));
        want.sort();
        assert_eq!(files(dir.path()), want);
        assert_eq!(lines(dir.path(), "a.log"), "013\n\n");
        assert_eq!(unzipped(dir.path(), "a.log.1.gz"), "012\n\n");
        assert_eq!(unzipped(dir.path(), "a.log.9.gz"), "004\n\n");
    }

    #[test]
    fn a_rotation_never_holds_the_writers_while_it_compresses() {
        // Issue #287: every thread, the UI thread too, writes through the log's lock, and the
        // rotation gzipped and fsynced 10 MiB under it.
        let dir = tempfile::tempdir().unwrap();
        let log = SharedLog(Arc::new(Mutex::new(
            RotatingFile::open(dir.path(), "a.log", 10, 3)
                .unwrap()
                .pack_on_thread(),
        )));
        let mut w = log.clone();
        w.write_all(b"12345678\n").unwrap();
        // The packing thread is busy (a slow disk) until `release` goes.
        let (release, held) = channel();
        {
            let mut g = log.0.lock().unwrap();
            let tx = g.packer().unwrap().clone();
            tx.send(Pack::Hold(held)).unwrap();
        }
        let started = Instant::now();
        w.write_all(b"abcd\n").unwrap();
        w.write_all(b"ef\n").unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "the writer waited for the packing"
        );
        assert_eq!(lines(dir.path(), "a.log"), "abcd\nef\n");
        assert_eq!(
            files(dir.path()),
            ["a.log", "a.log.rotated-0"],
            "not packed yet"
        );
        drop(release);
        log.0.lock().unwrap().settle();
        assert_eq!(files(dir.path()), ["a.log", "a.log.1.gz"]);
        assert_eq!(unzipped(dir.path(), "a.log.1.gz"), "12345678\n");
    }

    #[test]
    fn a_log_left_unpacked_is_packed_on_the_next_open() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.log.1.gz"), b"").unwrap();
        fs::write(dir.path().join("a.log.rotated-1"), "newer\n").unwrap();
        fs::write(dir.path().join("a.log.rotated-0"), "older\n").unwrap();
        RotatingFile::open(dir.path(), "a.log", 1000, 5).unwrap();
        assert_eq!(
            files(dir.path()),
            ["a.log", "a.log.1.gz", "a.log.2.gz", "a.log.3.gz"]
        );
        assert_eq!(unzipped(dir.path(), "a.log.1.gz"), "newer\n");
        assert_eq!(unzipped(dir.path(), "a.log.2.gz"), "older\n");
    }

    #[test]
    fn the_app_keeps_ten_files_of_ten_mib() {
        assert_eq!(MAX_BYTES, 10 * 1024 * 1024);
        assert_eq!(KEEP, 10);
    }

    #[test]
    fn ten_files_hold_the_newest_nine_rotations_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = RotatingFile::open(dir.path(), "a.log", 5, KEEP).unwrap();
        // 14 lines of 5 bytes: 13 rotations, only the newest 9 are kept.
        for i in 0..14 {
            log.write_all(format!("{i:03}\n\n").as_bytes()).unwrap();
        }
        let mut want = vec!["a.log".to_owned()];
        want.extend((1..KEEP).map(|n| format!("a.log.{n}.gz")));
        let mut got = files(dir.path());
        got.sort();
        want.sort();
        assert_eq!(got, want);
        assert_eq!(lines(dir.path(), "a.log"), "013\n\n");
        assert_eq!(unzipped(dir.path(), "a.log.1.gz"), "012\n\n");
        assert_eq!(unzipped(dir.path(), "a.log.9.gz"), "004\n\n");
    }

    #[test]
    fn a_rotated_file_is_really_smaller_and_private() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = RotatingFile::open(dir.path(), "a.log", 4000, 3).unwrap();
        let line = "INFO ironteams: a line of the log that repeats itself\n";
        for _ in 0..80 {
            log.write_all(line.as_bytes()).unwrap();
        }
        let packed = fs::metadata(dir.path().join("a.log.1.gz")).unwrap();
        assert!(packed.len() < 1000, "{} bytes", packed.len());
        assert!(unzipped(dir.path(), "a.log.1.gz").starts_with("INFO ironteams: a line"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(packed.permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn files_of_the_old_plain_scheme_are_gzipped_on_open_and_nothing_is_lost() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.log"), "current\n").unwrap();
        fs::write(dir.path().join("a.log.1"), "newer\n").unwrap();
        fs::write(dir.path().join("a.log.2"), "older\n").unwrap();
        let mut log = RotatingFile::open(dir.path(), "a.log", 1000, 5).unwrap();
        assert_eq!(
            files(dir.path()),
            ["a.log", "a.log.1.gz", "a.log.2.gz"],
            "no plain file is left"
        );
        assert_eq!(unzipped(dir.path(), "a.log.1.gz"), "newer\n");
        assert_eq!(unzipped(dir.path(), "a.log.2.gz"), "older\n");
        log.write_all(b"more\n").unwrap();
        assert_eq!(lines(dir.path(), "a.log"), "current\nmore\n");
    }

    #[test]
    fn one_file_means_the_log_starts_over() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = RotatingFile::open(dir.path(), "a.log", 5, 1).unwrap();
        log.write_all(b"aaaa\n").unwrap();
        log.write_all(b"bbbb\n").unwrap();
        assert_eq!(files(dir.path()), ["a.log"]);
        assert_eq!(lines(dir.path(), "a.log"), "bbbb\n");
    }

    #[test]
    fn a_line_over_the_cap_is_written_whole_into_an_empty_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = RotatingFile::open(dir.path(), "a.log", 4, 2).unwrap();
        log.write_all(b"much longer than the cap\n").unwrap();
        assert_eq!(files(dir.path()), ["a.log"]);
        assert_eq!(lines(dir.path(), "a.log"), "much longer than the cap\n");
    }

    #[test]
    fn an_unwritable_folder_is_an_error_to_fall_back_on_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        // A file where the folder should be.
        let blocker = dir.path().join("logs");
        fs::write(&blocker, "not a folder").unwrap();
        assert!(RotatingFile::open(&blocker, "a.log", 100, 3).is_err());
        assert!(RotatingFile::open(&blocker.join("deeper"), "a.log", 100, 3).is_err());
    }

    #[test]
    fn a_folder_deleted_underneath_is_no_error_and_no_panic() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        let mut log = RotatingFile::open(&logs, "a.log", 1000, 3).unwrap();
        log.write_all(b"one\n").unwrap();
        fs::remove_dir_all(&logs).unwrap();
        assert_eq!(log.write(b"two\n").unwrap(), 4);
    }

    #[cfg(unix)]
    #[test]
    fn the_log_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        RotatingFile::open(dir.path(), "a.log", 100, 3).unwrap();
        let mode = fs::metadata(dir.path().join("a.log"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_panic_is_logged_with_a_backtrace() {
        let dir = tempfile::tempdir().unwrap();
        let log = SharedLog(Arc::new(Mutex::new(
            RotatingFile::open(dir.path(), "a.log", 100_000, 3).unwrap(),
        )));
        let sub = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || log.clone())
            .finish();
        install_panic_hook();
        let caught = tracing::subscriber::with_default(sub, || {
            std::panic::catch_unwind(|| panic!("the sky fell"))
        });
        assert!(caught.is_err());
        let text = lines(dir.path(), "a.log");
        assert!(text.contains("ERROR"), "{text}");
        assert!(text.contains("panic: panicked at"), "{text}");
        assert!(text.contains("the sky fell"), "{text}");
        assert!(text.contains("backtrace"), "{text}");
        let thread = std::thread::current();
        let thread = thread.name().unwrap_or("<unnamed>");
        assert!(text.contains(&format!("thread: {thread}\n")), "{text}");
        assert!(text.contains("logging.rs"), "the location: {text}");
    }

    static SINK_CALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// A sink that cannot write its file, as on a full or read-only disk.
    fn failing_sink(_: &std::panic::PanicHookInfo<'_>) {
        let _ = fs::write("/nonexistent-ironteams-dir/crash/pending/x.json", b"{}");
        SINK_CALLED.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    #[test]
    fn the_panic_is_still_logged_when_the_sink_cannot_write() {
        let dir = tempfile::tempdir().unwrap();
        let log = SharedLog(Arc::new(Mutex::new(
            RotatingFile::open(dir.path(), "a.log", 100_000, 3).unwrap(),
        )));
        let sub = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || log.clone())
            .finish();
        set_panic_sink(failing_sink);
        install_panic_hook();
        let caught = tracing::subscriber::with_default(sub, || {
            std::panic::catch_unwind(|| panic!("the sink failed"))
        });
        assert!(caught.is_err());
        assert!(SINK_CALLED.load(std::sync::atomic::Ordering::Relaxed));
        let text = lines(dir.path(), "a.log");
        assert!(text.contains("the sink failed"), "{text}");
    }
}
