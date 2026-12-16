//! One IronTeams window per account.
//!
//! Each account has an instance folder in the data folder ([`account_dir`],
//! `instances/<label>`): its lock file (`instance.lock`, an exclusive advisory lock held for the
//! life of the process) says which process runs the account; a crash frees it by itself. Two
//! accounts can be open at once, each in its own process and window ("Open in new window",
//! docs/accounts/orgs.md); the account's own data (cache, keyring entry) is its own. A local socket lets a
//! second launch hand over one request to the owner while the second launch exits
//! (docs/designs/account-switching-relaunch.md, section 1): `activate`, which raises the window,
//! or `open <url>`, a Teams link the launch was given (`msteams:` or an https Teams URL), which
//! the owner raises its window for and opens (`teams_link`, `backend::deep_link`).
//!
//! - Linux and macOS: a Unix socket in `$XDG_RUNTIME_DIR` (a folder only the user can enter),
//!   else in the data folder, with mode 0600.
//! - Windows: a named pipe whose name holds a hash of the data folder, so two `IRONTEAMS_HOME`s
//!   do not meet. Remote clients are refused.
//!
//! The socket takes one line. Nothing crosses it that reads or changes data: `activate` raises the
//! window, and `open` carries a URL the owner reads as a Teams link and opens in its own window or
//! the browser (anything that is not one is dropped there). A meeting link only shows the pre-join
//! screen; the person still presses Join. So a local process gains no power from it.
//!
//! A newer version taking over: a launch adds a second line, `version <its version>`, and waits
//! for an answer line, `<stay|call|yield> <the running version>` ([`answer`]). `yield` (the launch
//! is newer and no call is on) means the running instance quits the normal way, and the launch
//! waits for the lock and starts (an installer that started the new version while the old one
//! ran). An instance from before this reads only the first line and closes without an answer: the
//! launch exits as before, and that old build keeps running. A launch from before this sends no
//! version line and gets no answer. The most a local process gains is that a window quits as if
//! the user had quit it, never during a call.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::{update_check, updater};

/// How long a launch waits for the running instance, or for the old process of an account switch
/// to let go of the lock, before it gives up.
pub const WAIT: Duration = Duration::from_secs(15);
/// How often a waiting launch tries the lock and the socket again.
const RETRY_EVERY: Duration = Duration::from_millis(100);
/// One connection gets this long to send its line.
const READ_TIMEOUT: Duration = Duration::from_secs(1);
/// A line is at most this many bytes, the newline included; a longer one is dropped. A meeting
/// link with its context runs to a thousand or so.
const MAX_LINE: usize = 4096;
const LOCK_FILE: &str = "instance.lock";
const ACTIVATE: &[u8] = b"activate";
const OPEN: &[u8] = b"open ";
const VERSION: &[u8] = b"version ";
/// This build's version: what a launch tells the running instance, and what that one answers.
const THIS_VERSION: &str = env!("CARGO_PKG_VERSION");
/// How long a launch waits for the running instance's answer (it asks its window whether a call
/// is on, up to a second).
const REPLY_WAIT: Duration = Duration::from_secs(5);
/// The longest answer a launch reads.
const MAX_REPLY: u64 = 256;
/// Once the running instance said it quits for this launch, how long the launch waits for the
/// lock: the old one ends its engine (`backend::QUIT_WITHIN`) and saves its state first.
const TAKEOVER_WAIT: Duration = Duration::from_secs(30);

/// What a second launch asks of the running instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Raise the window.
    Activate,
    /// Raise the window and open this link (a `msteams:` or https URL; the receiver checks it).
    Open(String),
}

/// What the running instance answers a launch that told its version ([`answer`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The launch is not newer (or a version cannot be read): the running window comes forward
    /// and the launch exits, as every launch did before versions were sent.
    Stay,
    /// The launch is newer, but a call is on: the call is not dropped. The running window comes
    /// forward and says a newer version waits; the launch exits.
    StayInCall,
    /// The launch is newer: the running instance quits the normal way and the launch takes over.
    Yield,
}

impl Answer {
    fn word(self) -> &'static str {
        match self {
            Answer::Stay => "stay",
            Answer::StayInCall => "call",
            Answer::Yield => "yield",
        }
    }
}

/// The running instance's answer and its version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub answer: Answer,
    pub version: String,
}

/// A launch took over from an older version that quit for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TookOver {
    /// The version that quit.
    pub from: String,
    /// From its `yield` to this launch holding the lock.
    pub waited: Duration,
}

/// What [`acquire`] found.
#[derive(Debug)]
pub enum Acquired {
    /// No other process owns the data: this one does, until the `Instance` is dropped.
    Primary(Instance),
    /// Another instance owns it and was asked to raise its window (and to open the link this
    /// process was given, if any): this process should exit. Its answer, or `None` when it gave
    /// none: a build from before versions were sent, which cannot be asked to quit.
    Activated(Option<Reply>),
}

/// What the running instance (version `running`) answers a launch of version `launch`: `Yield`
/// only when the launch is newer (semantic versioning: `0.2.0-beta.8` is older than
/// `0.2.0-beta.10` and than `0.2.0`) and `in_call` says no call is on. `in_call` is asked only
/// then. A launch that gave no version, or a version that cannot be read, gets `Stay`.
pub fn answer(running: &str, launch: Option<&str>, in_call: impl FnOnce() -> bool) -> Answer {
    let Some(launch) = launch else {
        return Answer::Stay;
    };
    let readable = update_check::parse_version(running).is_some()
        && update_check::parse_version(launch).is_some();
    if !readable || !updater::is_newer(launch, running) {
        return Answer::Stay;
    }
    if in_call() {
        Answer::StayInCall
    } else {
        Answer::Yield
    }
}

/// The instance folder of the window `key` in `data_dir`: what [`acquire`] locks for a process
/// that runs it. The key is `relaunch::window_key`: the account's `label`, or `label@tenant` for
/// an organization it is a guest of, so each place an account works in has its own window. Labels
/// are letters, digits, `.`, `_` and `-` (`session`) and a tenant is an id, so it is one plain
/// folder name.
pub fn account_dir(data_dir: &Path, key: &str) -> PathBuf {
    data_dir.join("instances").join(key)
}

/// Whether another process holds the lock of `dir` (an account open in its own window). Reads
/// only: a folder with no lock file is not held, and the lock is let go at once when it was free.
pub fn is_held(dir: &Path) -> bool {
    let Ok(lock) = OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.join(LOCK_FILE))
    else {
        return false;
    };
    match lock.try_lock() {
        Ok(()) => {
            let _ = lock.unlock();
            false
        }
        Err(TryLockError::WouldBlock) => true,
        Err(TryLockError::Error(_)) => false,
    }
}

/// Asks the process that holds `dir` to raise its window (a click on an account that is open in
/// another window).
pub fn activate(dir: &Path) -> io::Result<()> {
    sys::Endpoint::new(dir, runtime_dir().as_deref()).connect(b"activate\n")
}

/// The ownership of the data folder: the lock and, once [`Instance::listen`] ran, the socket.
/// Dropping it removes the socket and frees the lock.
#[derive(Debug)]
pub struct Instance {
    /// `None` once released.
    lock: Option<File>,
    endpoint: sys::Endpoint,
    listener: Option<Listener>,
    /// The older version this launch took over from, if one quit for it.
    took_over: Option<TookOver>,
}

#[derive(Debug)]
struct Listener {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

/// Takes the lock of `data_dir`, or asks its owner to raise the window.
///
/// While another process holds the lock and its socket does not answer (it may be starting, or
/// shutting down for an account switch), this tries again for up to `wait`. The lock coming free
/// makes this process the primary one. Running out of time is a `TimedOut` error: starting a
/// second engine on the same data is worse than not starting. `link` is a Teams link (a URL) the
/// launch was given: a running owner is handed it along with the request to raise its window.
///
/// The request carries this build's version. When the owner answers `yield` (this build is newer,
/// [`answer`]), it quits, and this waits up to [`TAKEOVER_WAIT`] for the lock instead of exiting.
pub fn acquire(data_dir: &Path, wait: Duration, link: Option<&str>) -> io::Result<Acquired> {
    acquire_with(data_dir, runtime_dir().as_deref(), wait, link)
}

/// [`acquire`] with the socket folder given, so tests do not read the environment.
fn acquire_with(
    data_dir: &Path,
    runtime_dir: Option<&Path>,
    wait: Duration,
    link: Option<&str>,
) -> io::Result<Acquired> {
    acquire_as(data_dir, runtime_dir, wait, link, THIS_VERSION)
}

/// [`acquire_with`] for a launch of `version`, so tests can be a newer or an older build.
fn acquire_as(
    data_dir: &Path,
    runtime_dir: Option<&Path>,
    wait: Duration,
    link: Option<&str>,
    version: &str,
) -> io::Result<Acquired> {
    let request = handoff(link, version);
    fs::create_dir_all(data_dir)?;
    let lock = open_lock(&data_dir.join(LOCK_FILE))?;
    let endpoint = sys::Endpoint::new(data_dir, runtime_dir);
    let mut give_up = Instant::now() + wait;
    // Set once the owner said it quits for this launch: from then on this only waits for the
    // lock, and never asks again.
    let mut yielded: Option<(String, Instant)> = None;
    loop {
        match lock.try_lock() {
            Ok(()) => {
                // Holding the lock proves no other process owns the socket: what is left of
                // one that crashed goes.
                endpoint.remove();
                let took_over = yielded.map(|(from, at)| TookOver {
                    from,
                    waited: at.elapsed(),
                });
                return Ok(Acquired::Primary(Instance {
                    lock: Some(lock),
                    endpoint,
                    listener: None,
                    took_over,
                }));
            }
            Err(TryLockError::WouldBlock) => {
                if yielded.is_none()
                    && let Ok(raw) = endpoint.ask(&request)
                {
                    match parse_reply(&raw) {
                        Some(Reply {
                            answer: Answer::Yield,
                            version,
                        }) => {
                            yielded = Some((version, Instant::now()));
                            give_up = Instant::now() + TAKEOVER_WAIT;
                        }
                        reply => return Ok(Acquired::Activated(reply)),
                    }
                }
            }
            Err(TryLockError::Error(e)) => return Err(e),
        }
        if Instant::now() >= give_up {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                if yielded.is_some() {
                    "the older IronTeams said it quits but still holds the data folder"
                } else {
                    "another IronTeams holds the data folder and does not answer"
                },
            ));
        }
        std::thread::sleep(RETRY_EVERY);
    }
}

impl Instance {
    /// Starts answering requests on a std thread (the tokio runtime need not be up yet).
    /// `on_request` gets the request and the launch's version (`None` from a launch that sent
    /// none) and returns the [`Answer`], which goes back to a launch that sent its version. It
    /// runs on that thread, so it must hand work to the UI thread itself; on `Yield` it is the
    /// one that makes this process quit.
    pub fn listen(
        &mut self,
        on_request: impl Fn(Request, Option<&str>) -> Answer + Send + 'static,
    ) -> io::Result<()> {
        if self.listener.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "already listening",
            ));
        }
        let stop = Arc::new(AtomicBool::new(false));
        let thread = self.endpoint.spawn(stop.clone(), move |raw: &[u8]| {
            let (request, version) = parse_handoff(raw)?;
            let answer = on_request(request, version.as_deref());
            // A launch from before versions were sent reads no answer.
            version.map(|_| format!("{} {THIS_VERSION}\n", answer.word()).into_bytes())
        })?;
        self.listener = Some(Listener { stop, thread });
        Ok(())
    }

    /// The older version this process took over from (it quit for this launch), if any.
    pub fn took_over(&self) -> Option<&TookOver> {
        self.took_over.as_ref()
    }

    /// Stops the listener, removes the socket and frees the lock. Dropping does the same.
    pub fn release(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        // Nothing to do once released: a later `drop` must not remove the socket of the next
        // process that took the lock.
        let Some(lock) = self.lock.take() else {
            return;
        };
        if let Some(Listener { stop, thread }) = self.listener.take() {
            stop.store(true, Ordering::SeqCst);
            // The thread waits in `accept`: a connection of our own wakes it. A client that
            // keeps it busy (at most `READ_TIMEOUT`) delays this, so give up waiting and let the
            // thread end on its own rather than hold the exit.
            for _ in 0..300 {
                let _ = self.endpoint.connect(b"");
                if thread.is_finished() {
                    let _ = thread.join();
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        self.endpoint.remove();
        let _ = lock.unlock();
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn open_lock(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// A folder only the user can enter, for the socket.
#[cfg(unix)]
fn runtime_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_dir())
}

#[cfg(not(unix))]
fn runtime_dir() -> Option<std::path::PathBuf> {
    None
}

/// The request in `raw`, what one connection sent: the `activate` line, or `open` and a URL
/// (newline optional at the end of the data). A line that did not fit in [`MAX_LINE`] is none, and
/// so is an `open` whose URL is empty or holds a control character.
fn parse_request(raw: &[u8]) -> Option<Request> {
    let line = match raw.iter().position(|&b| b == b'\n') {
        Some(end) => &raw[..end],
        None if raw.len() >= MAX_LINE => return None,
        None => raw,
    };
    let line = line.trim_ascii();
    if line == ACTIVATE {
        return Some(Request::Activate);
    }
    let url = line.strip_prefix(OPEN)?.trim_ascii();
    let url = std::str::from_utf8(url).ok()?;
    (!url.is_empty() && !url.chars().any(char::is_control)).then(|| Request::Open(url.to_owned()))
}

/// What a launch of `version` sends: the request line ([`parse_request`] reads it as before, so
/// an instance from before this acts on it as it always did), then `version <version>`.
fn handoff(link: Option<&str>, version: &str) -> Vec<u8> {
    let mut out = match link {
        Some(url) => [OPEN, url.as_bytes(), b"\n".as_slice()].concat(),
        None => b"activate\n".to_vec(),
    };
    out.extend_from_slice(VERSION);
    out.extend_from_slice(version.as_bytes());
    out.push(b'\n');
    out
}

/// The request in `raw` ([`parse_request`]) and the launch's version from the line after it:
/// `None` when that line is missing (a launch from before this) or is no readable version.
fn parse_handoff(raw: &[u8]) -> Option<(Request, Option<String>)> {
    let request = parse_request(raw)?;
    let rest = match raw.iter().position(|&b| b == b'\n') {
        Some(end) => &raw[end + 1..],
        None => &[],
    };
    let line = match rest.iter().position(|&b| b == b'\n') {
        Some(end) => &rest[..end],
        None => rest,
    };
    let version = line
        .trim_ascii()
        .strip_prefix(VERSION)
        .and_then(|v| std::str::from_utf8(v.trim_ascii()).ok())
        .filter(|v| update_check::parse_version(v).is_some())
        .map(str::to_owned);
    Some((request, version))
}

/// The running instance's answer line: `stay`, `call` or `yield`, a space and its version. `None`
/// for no answer (an instance from before this closes without one) or one that cannot be read.
fn parse_reply(raw: &[u8]) -> Option<Reply> {
    let line = raw.split(|&b| b == b'\n').next()?.trim_ascii();
    let (word, version) = std::str::from_utf8(line).ok()?.split_once(' ')?;
    let answer = match word {
        "stay" => Answer::Stay,
        "call" => Answer::StayInCall,
        "yield" => Answer::Yield,
        _ => return None,
    };
    let version = version.trim();
    update_check::parse_version(version)?;
    Some(Reply {
        answer,
        version: version.to_owned(),
    })
}

/// Whether a connection has sent all it will: the request line and the version line.
fn handoff_complete(line: &[u8]) -> bool {
    line.iter().filter(|&&b| b == b'\n').count() >= 2
}

/// 16 hex digits naming `data_dir` in a socket or pipe name. FNV-1a, so it is the same in every
/// build (the std hasher is not promised to be).
fn name_hash(data_dir: &Path) -> String {
    let dir = fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in dir.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[cfg(unix)]
mod sys {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;

    /// The path of the Unix socket.
    #[derive(Clone, Debug)]
    pub(super) struct Endpoint(pub(super) PathBuf);

    impl Endpoint {
        pub(super) fn new(data_dir: &Path, runtime_dir: Option<&Path>) -> Endpoint {
            Endpoint(match runtime_dir {
                Some(dir) => dir.join(format!("ironteams-{}.sock", name_hash(data_dir))),
                None => data_dir.join("instance.sock"),
            })
        }

        /// Connects and sends `payload` (nothing for an empty one).
        pub(super) fn connect(&self, payload: &[u8]) -> io::Result<()> {
            let mut stream = UnixStream::connect(&self.0)?;
            let _ = stream.set_write_timeout(Some(READ_TIMEOUT));
            if payload.is_empty() {
                return Ok(());
            }
            stream.write_all(payload)
        }

        /// Sends `payload` and returns the answer: empty when the owner closed without one (an
        /// instance from before versions were sent), which is no error.
        pub(super) fn ask(&self, payload: &[u8]) -> io::Result<Vec<u8>> {
            let mut stream = UnixStream::connect(&self.0)?;
            let _ = stream.set_write_timeout(Some(READ_TIMEOUT));
            stream.write_all(payload)?;
            let _ = stream.set_read_timeout(Some(REPLY_WAIT));
            let mut reply = Vec::new();
            // A closed or reset connection ends the answer; what came before it counts.
            let _ = stream.take(MAX_REPLY).read_to_end(&mut reply);
            Ok(reply)
        }

        /// Removes the socket file; only the lock holder may call it.
        pub(super) fn remove(&self) {
            let _ = fs::remove_file(&self.0);
        }

        /// Binds the socket (mode 0600) and serves it on a thread named `instance-socket`.
        pub(super) fn spawn(
            &self,
            stop: Arc<AtomicBool>,
            handle: impl Fn(&[u8]) -> Option<Vec<u8>> + Send + 'static,
        ) -> io::Result<JoinHandle<()>> {
            let listener = UnixListener::bind(&self.0)?;
            // A connection needs write access to the socket file, so 0600 keeps other users out
            // (the bind itself leaves the umask's mode for an instant).
            if let Err(e) = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o600)) {
                self.remove();
                return Err(e);
            }
            std::thread::Builder::new()
                .name("instance-socket".into())
                .spawn(move || serve(&listener, &stop, handle))
        }
    }

    fn serve(
        listener: &UnixListener,
        stop: &AtomicBool,
        handle: impl Fn(&[u8]) -> Option<Vec<u8>>,
    ) {
        loop {
            let conn = listener.accept();
            if stop.load(Ordering::SeqCst) {
                return;
            }
            match conn {
                Ok((conn, _)) => {
                    if let Some(reply) = handle(read_line(&conn).as_slice()) {
                        // A launch that went away meanwhile is no error.
                        let _ = conn.set_write_timeout(Some(READ_TIMEOUT));
                        let _ = (&conn).write_all(&reply);
                    }
                }
                // Out of descriptors, say: do not spin on it.
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }

    /// What the client sends: up to [`MAX_LINE`] bytes, the end of its data or the version line
    /// ([`handoff_complete`]), within [`READ_TIMEOUT`] in all.
    fn read_line(mut conn: &UnixStream) -> Vec<u8> {
        let deadline = Instant::now() + READ_TIMEOUT;
        let mut line = Vec::with_capacity(MAX_LINE);
        let mut chunk = [0u8; MAX_LINE];
        while line.len() < MAX_LINE && !handoff_complete(&line) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            // macOS refuses the option (EINVAL) once the client has closed. Its data is already
            // here and the read ends at once, so the refusal is not an error.
            let _ = conn.set_read_timeout(Some(left));
            match conn.read(&mut chunk[..MAX_LINE - line.len()]) {
                Ok(0) | Err(_) => break,
                Ok(n) => line.extend_from_slice(&chunk[..n]),
            }
        }
        line
    }
}

#[cfg(windows)]
mod sys {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::mpsc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

    /// The name of the named pipe.
    #[derive(Clone, Debug)]
    pub(super) struct Endpoint(pub(super) String);

    impl Endpoint {
        pub(super) fn new(data_dir: &Path, _runtime_dir: Option<&Path>) -> Endpoint {
            Endpoint(format!(r"\\.\pipe\ironteams-{}", name_hash(data_dir)))
        }

        /// Opens the pipe and sends `payload` (nothing for an empty one). Plain file calls: no
        /// tokio runtime is needed to be a client.
        pub(super) fn connect(&self, payload: &[u8]) -> io::Result<()> {
            let mut pipe = OpenOptions::new().write(true).open(&self.0)?;
            if payload.is_empty() {
                return Ok(());
            }
            pipe.write_all(payload)
        }

        /// Sends `payload` and returns the answer: empty when the owner closed without one (an
        /// instance from before versions were sent), which is no error. The owner closes the pipe
        /// after its answer, so the read ends (a closed pipe reads as the end of the data).
        pub(super) fn ask(&self, payload: &[u8]) -> io::Result<Vec<u8>> {
            let mut pipe = OpenOptions::new().read(true).write(true).open(&self.0)?;
            pipe.write_all(payload)?;
            let mut reply = Vec::new();
            let _ = pipe.take(MAX_REPLY).read_to_end(&mut reply);
            Ok(reply)
        }

        /// A pipe needs no clean-up: it ends with the last handle of the server.
        pub(super) fn remove(&self) {}

        /// Creates the pipe and serves it on a thread named `instance-pipe` with a small
        /// current-thread runtime. Returns once the first pipe instance exists, or why not.
        pub(super) fn spawn(
            &self,
            stop: Arc<AtomicBool>,
            handle: impl Fn(&[u8]) -> Option<Vec<u8>> + Send + 'static,
        ) -> io::Result<JoinHandle<()>> {
            let name = self.0.clone();
            let (ready_tx, ready_rx) = mpsc::channel();
            let thread = std::thread::Builder::new()
                .name("instance-pipe".into())
                .spawn(move || serve(&name, &stop, handle, &ready_tx))?;
            match ready_rx.recv() {
                Ok(Ok(())) => Ok(thread),
                Ok(Err(e)) => Err(e),
                Err(_) => Err(io::Error::other("the pipe thread ended at its start")),
            }
        }
    }

    fn serve(
        name: &str,
        stop: &AtomicBool,
        handle: impl Fn(&[u8]) -> Option<Vec<u8>>,
        ready: &mpsc::Sender<io::Result<()>>,
    ) {
        let rt = match tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => {
                let _ = ready.send(Err(e));
                return;
            }
        };
        rt.block_on(async {
            let first = ServerOptions::new()
                .first_pipe_instance(true)
                .reject_remote_clients(true)
                .create(name);
            let mut server = match first {
                Ok(server) => server,
                Err(e) => {
                    let _ = ready.send(Err(e));
                    return;
                }
            };
            let _ = ready.send(Ok(()));
            loop {
                let connected = server.connect().await;
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                // The next client finds a pipe instance at once.
                let Ok(next) = ServerOptions::new()
                    .reject_remote_clients(true)
                    .create(name)
                else {
                    return;
                };
                let mut conn = std::mem::replace(&mut server, next);
                if connected.is_ok()
                    && let Some(reply) = handle(read_line(&mut conn).await.as_slice())
                {
                    // A launch that went away meanwhile is no error.
                    let _ = tokio::time::timeout(READ_TIMEOUT, conn.write_all(&reply)).await;
                }
            }
        });
    }

    /// What the client sends: up to [`MAX_LINE`] bytes, the end of its data or the version line
    /// ([`handoff_complete`]), within [`READ_TIMEOUT`] in all.
    async fn read_line(conn: &mut NamedPipeServer) -> Vec<u8> {
        let mut line = Vec::with_capacity(MAX_LINE);
        let _ = tokio::time::timeout(READ_TIMEOUT, async {
            let mut chunk = [0u8; MAX_LINE];
            while line.len() < MAX_LINE && !handoff_complete(&line) {
                match conn.read(&mut chunk[..MAX_LINE - line.len()]).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => line.extend_from_slice(&chunk[..n]),
                }
            }
        })
        .await;
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn primary(dir: &Path) -> Instance {
        match acquire_with(dir, None, Duration::ZERO, None).unwrap() {
            Acquired::Primary(instance) => instance,
            Acquired::Activated(_) => panic!("expected to be the primary instance"),
        }
    }

    /// A primary that sends every request it gets on the channel.
    fn listening(dir: &Path) -> (Instance, mpsc::Receiver<Request>) {
        let (tx, rx) = mpsc::channel();
        let mut instance = primary(dir);
        instance
            .listen(move |request, _| {
                let _ = tx.send(request);
                Answer::Stay
            })
            .unwrap();
        (instance, rx)
    }

    /// A primary of version `running` that answers with [`answer`] (`in_call` says whether a
    /// call is on) and sends every request and launch version it gets on the channel.
    fn listening_as(
        dir: &Path,
        running: &'static str,
        in_call: bool,
    ) -> (Instance, mpsc::Receiver<(Request, Option<String>, Answer)>) {
        let (tx, rx) = mpsc::channel();
        let mut instance = primary(dir);
        instance
            .listen(move |request, launch| {
                let got = answer(running, launch, || in_call);
                let _ = tx.send((request, launch.map(str::to_owned), got));
                got
            })
            .unwrap();
        (instance, rx)
    }

    /// Sends one connection's data. A Windows pipe has one free instance, so a client that comes
    /// while the server serves another gets "all pipe instances are busy": it tries again, as
    /// `acquire` does.
    fn send(instance: &Instance, payload: &[u8]) {
        let give_up = Instant::now() + Duration::from_secs(5);
        loop {
            match instance.endpoint.connect(payload) {
                Ok(()) => return,
                Err(e) if Instant::now() >= give_up => panic!("could not send: {e}"),
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }

    #[test]
    fn the_second_launch_activates_the_first_and_does_not_become_primary() {
        let dir = tempfile::tempdir().unwrap();
        let (first, activations) = listening(dir.path());
        let second = acquire_with(dir.path(), None, Duration::from_secs(5), None).unwrap();
        assert!(matches!(second, Acquired::Activated(_)), "got {second:?}");
        activations
            .recv_timeout(Duration::from_secs(5))
            .expect("the first instance was told to raise its window");
        first.release();
    }

    #[test]
    fn a_new_acquire_is_primary_after_release_and_after_drop() {
        let dir = tempfile::tempdir().unwrap();
        let first = primary(dir.path());
        first.release();
        let second = primary(dir.path());
        drop(second);
        let _third = primary(dir.path());
    }

    #[test]
    fn an_instance_that_listens_is_released_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let (instance, _rx) = listening(dir.path());
        let started = Instant::now();
        instance.release();
        assert!(started.elapsed() < Duration::from_secs(2));
        // The data is free again, and nobody answers on the old socket.
        let (again, _rx) = listening(dir.path());
        again.release();
    }

    #[test]
    fn listening_twice_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (mut instance, _rx) = listening(dir.path());
        let err = instance.listen(|_, _| Answer::Stay).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn a_line_that_is_no_request_does_not_call_back() {
        let dir = tempfile::tempdir().unwrap();
        let (instance, activations) = listening(dir.path());
        send(&instance, b"hello\n");
        send(&instance, b"activate now\n");
        send(&instance, b"ACTIVATE\n");
        // Longer than a line may be, with `activate` first: dropped.
        let mut long = b"activate".to_vec();
        long.resize(MAX_LINE, b' ');
        send(&instance, &long);
        send(&instance, b"");
        // One connection is served at a time, in order: when this one is seen, the others were
        // read before it.
        send(&instance, b"activate\n");
        activations.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(activations.try_recv().is_err(), "a second activation");
    }

    #[test]
    fn a_line_without_a_newline_that_ends_the_connection_still_counts() {
        let dir = tempfile::tempdir().unwrap();
        let (instance, activations) = listening(dir.path());
        send(&instance, b"activate");
        activations.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn what_counts_as_a_request() {
        let open = |url: &str| Some(Request::Open(url.into()));
        assert_eq!(parse_request(b"activate\n"), Some(Request::Activate));
        assert_eq!(parse_request(b"activate"), Some(Request::Activate));
        assert_eq!(parse_request(b"  activate \r\n"), Some(Request::Activate));
        assert_eq!(parse_request(b"activate\nmore"), Some(Request::Activate));
        assert_eq!(parse_request(b""), None);
        assert_eq!(parse_request(b"\n"), None);
        assert_eq!(parse_request(b"activat\n"), None);
        assert_eq!(parse_request(b"Activate\n"), None);
        assert_eq!(parse_request(b"hello\nactivate\n"), None);
        let mut long = b"activate".to_vec();
        long.resize(MAX_LINE, b' ');
        assert_eq!(parse_request(&long), None);
        assert_eq!(
            parse_request(b"open msteams:/l/chat/0/0\n"),
            open("msteams:/l/chat/0/0")
        );
        assert_eq!(
            parse_request(b"open  https://teams.microsoft.com/meet/1?p=a \r\n"),
            open("https://teams.microsoft.com/meet/1?p=a")
        );
        assert_eq!(parse_request(b"open x"), open("x"));
        // No URL, a control character in it, or the verb alone.
        assert_eq!(parse_request(b"open \n"), None);
        assert_eq!(parse_request(b"open\n"), None);
        assert_eq!(parse_request(b"open a\x1b[31mb\n"), None);
        assert_eq!(parse_request(b"OPEN x\n"), None);
        assert_eq!(parse_request(b"open \xff\xfe\n"), None);
        // A long link still fits; one past the line does not.
        let mut link = b"open https://teams.microsoft.com/l/meetup-join/".to_vec();
        link.resize(MAX_LINE - 1, b'a');
        assert!(matches!(parse_request(&link), Some(Request::Open(_))));
        link.resize(MAX_LINE, b'a');
        assert_eq!(parse_request(&link), None);
    }

    #[test]
    fn a_second_launch_with_a_link_hands_it_to_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let (first, requests) = listening(dir.path());
        let url = "https://teams.microsoft.com/l/meetup-join/19%3ameeting_x%40thread.v2/0?context=%7b%22Tid%22%3a%22t%22%7d";
        let second = acquire_with(dir.path(), None, Duration::from_secs(5), Some(url)).unwrap();
        assert!(matches!(second, Acquired::Activated(_)), "got {second:?}");
        assert_eq!(
            requests.recv_timeout(Duration::from_secs(5)).unwrap(),
            Request::Open(url.into())
        );
        // A launch without one still only activates.
        acquire_with(dir.path(), None, Duration::from_secs(5), None).unwrap();
        assert_eq!(
            requests.recv_timeout(Duration::from_secs(5)).unwrap(),
            Request::Activate
        );
        first.release();
    }

    #[test]
    fn a_held_lock_that_never_answers_ends_in_a_timeout() {
        let dir = tempfile::tempdir().unwrap();
        // The lock, but no listener: the window of a process that is still starting.
        let _first = primary(dir.path());
        let started = Instant::now();
        let err = acquire_with(dir.path(), None, Duration::from_millis(250), None).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() >= Duration::from_millis(250));
    }

    #[test]
    fn a_launch_during_a_switch_waits_for_the_old_process_and_takes_over() {
        let dir = tempfile::tempdir().unwrap();
        let old = primary(dir.path());
        // The old process is shutting down (no socket answers) and lets go a moment later.
        let leaving = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            old.release();
        });
        let got = acquire_with(dir.path(), None, Duration::from_secs(10), None).unwrap();
        assert!(matches!(got, Acquired::Primary(_)), "got {got:?}");
        leaving.join().unwrap();
    }

    #[test]
    fn a_launch_that_starts_before_the_listener_activates_it_once_it_is_up() {
        let dir = tempfile::tempdir().unwrap();
        let mut first = primary(dir.path());
        let (tx, rx) = mpsc::channel();
        let starting = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            first
                .listen(move |request, _| {
                    let _ = tx.send(request);
                    Answer::Stay
                })
                .unwrap();
            first
        });
        let second = acquire_with(dir.path(), None, Duration::from_secs(10), None).unwrap();
        assert!(matches!(second, Acquired::Activated(_)), "got {second:?}");
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        starting.join().unwrap().release();
    }

    #[test]
    fn two_data_folders_do_not_meet() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (first, activations) = listening(a.path());
        let second = primary(b.path());
        assert!(activations.try_recv().is_err());
        assert_ne!(name_hash(a.path()), name_hash(b.path()));
        first.release();
        second.release();
    }

    #[test]
    fn each_account_has_its_own_lock_and_a_click_raises_its_window() {
        let data = tempfile::tempdir().unwrap();
        let (a, b) = (
            account_dir(data.path(), "work"),
            account_dir(data.path(), "home"),
        );
        assert_eq!(a, data.path().join("instances").join("work"));
        assert!(!is_held(&a), "nothing runs yet");
        let (first, activations) = listening(&a);
        assert!(is_held(&a));
        assert!(!is_held(&b), "another account is free");
        // The other account opens next to it.
        let second = primary(&b);
        assert!(is_held(&b));
        // Looking did not take the lock: a launch for the first account still reaches it.
        let again = acquire_with(&a, None, Duration::from_secs(5), None).unwrap();
        assert!(matches!(again, Acquired::Activated(_)), "got {again:?}");
        activations.recv_timeout(Duration::from_secs(5)).unwrap();
        // `activate` (a click on the account in the other window's menu) raises it too.
        send(&first, b"activate\n");
        assert_eq!(
            activations.recv_timeout(Duration::from_secs(5)).unwrap(),
            Request::Activate
        );
        first.release();
        second.release();
        assert!(!is_held(&a) && !is_held(&b));
    }

    #[test]
    fn the_name_hash_is_16_hex_digits_and_stable() {
        let dir = tempfile::tempdir().unwrap();
        let hash = name_hash(dir.path());
        assert_eq!(hash.len(), 16);
        assert!(hash.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(hash, name_hash(dir.path()));
        // FNV-1a of the empty input is its offset basis: the function is the same everywhere.
        assert_eq!(name_hash(Path::new("")), "cbf29ce484222325");
    }

    #[test]
    fn only_a_newer_launch_outside_a_call_makes_the_running_instance_yield() {
        let no_call = || false;
        assert_eq!(answer("0.2.25", Some("0.2.26"), no_call), Answer::Yield);
        assert_eq!(answer("0.2.9", Some("0.2.10"), no_call), Answer::Yield);
        assert_eq!(answer("0.2.26", Some("1.0.0"), no_call), Answer::Yield);
        // Pre-releases: a beta is older than the next beta and than its release.
        assert_eq!(
            answer("0.2.0-beta.8", Some("0.2.0"), no_call),
            Answer::Yield
        );
        assert_eq!(
            answer("0.2.0-beta.8", Some("0.2.0-beta.10"), no_call),
            Answer::Yield
        );
        assert_eq!(answer("0.2.0", Some("0.2.0-beta.8"), no_call), Answer::Stay);
        // The same or an older version: the running window comes forward, as before.
        assert_eq!(answer("0.2.25", Some("0.2.25"), no_call), Answer::Stay);
        assert_eq!(answer("0.2.26", Some("0.2.25"), no_call), Answer::Stay);
        assert_eq!(answer("0.2.10", Some("0.2.9"), no_call), Answer::Stay);
        // A launch that sent no version (an older build) or one that cannot be read.
        assert_eq!(answer("0.2.25", None, no_call), Answer::Stay);
        assert_eq!(answer("0.2.25", Some("garbage"), no_call), Answer::Stay);
        assert_eq!(answer("garbage", Some("0.2.26"), no_call), Answer::Stay);
        assert_eq!(answer("0.2.25", Some(""), no_call), Answer::Stay);
    }

    #[test]
    fn a_call_keeps_the_running_instance_and_is_asked_only_for_a_newer_launch() {
        assert_eq!(
            answer("0.2.25", Some("0.2.26"), || true),
            Answer::StayInCall
        );
        let not_asked =
            || -> bool { panic!("the call was asked about for a launch that is not newer") };
        assert_eq!(answer("0.2.25", Some("0.2.25"), not_asked), Answer::Stay);
        assert_eq!(answer("0.2.25", Some("0.2.24"), not_asked), Answer::Stay);
        assert_eq!(answer("0.2.25", None, not_asked), Answer::Stay);
    }

    #[test]
    fn the_handoff_reads_the_launch_version_and_still_takes_the_old_format() {
        let open = |url: &str| Request::Open(url.into());
        // A launch from before versions were sent.
        assert_eq!(
            parse_handoff(b"activate\n"),
            Some((Request::Activate, None))
        );
        assert_eq!(parse_handoff(b"activate"), Some((Request::Activate, None)));
        assert_eq!(
            parse_handoff(b"open msteams:/l/chat/0/0\n"),
            Some((open("msteams:/l/chat/0/0"), None))
        );
        // A launch that sends its version.
        assert_eq!(
            parse_handoff(b"activate\nversion 0.2.26\n"),
            Some((Request::Activate, Some("0.2.26".into())))
        );
        assert_eq!(
            parse_handoff(b"open msteams:/l/chat/0/0\nversion 0.2.0-beta.8\n"),
            Some((open("msteams:/l/chat/0/0"), Some("0.2.0-beta.8".into())))
        );
        assert_eq!(
            parse_handoff(b"activate\r\n version 1.0.0 \r\n"),
            Some((Request::Activate, Some("1.0.0".into())))
        );
        assert_eq!(
            parse_handoff(b"activate\nversion 0.2.26"),
            Some((Request::Activate, Some("0.2.26".into())))
        );
        // A second line that is no readable version: the request still counts, without one.
        let unreadable: [&[u8]; 7] = [
            b"activate\nversion\n",
            b"activate\nversion \n",
            b"activate\nversion soon\n",
            b"activate\nVERSION 0.2.26\n",
            b"activate\nhello\n",
            b"activate\nversion 0.2.\x1b26\n",
            b"activate\nversion \xff\n",
        ];
        for raw in unreadable {
            assert_eq!(
                parse_handoff(raw),
                Some((Request::Activate, None)),
                "{raw:?}"
            );
        }
        // No request, no handoff.
        assert_eq!(parse_handoff(b"version 0.2.26\n"), None);
        assert_eq!(parse_handoff(b"hello\nversion 0.2.26\n"), None);
        assert_eq!(parse_handoff(b""), None);
    }

    #[test]
    fn what_a_launch_sends_reads_as_the_same_request_in_an_older_instance() {
        let url = "https://teams.microsoft.com/l/meetup-join/19%3ameeting_x%40thread.v2/0";
        for (link, request) in [
            (None, Request::Activate),
            (Some(url), Request::Open(url.into())),
        ] {
            let sent = handoff(link, "0.2.26");
            // An instance from before this reads the first line only.
            assert_eq!(parse_request(&sent), Some(request.clone()));
            assert_eq!(parse_handoff(&sent), Some((request, Some("0.2.26".into()))));
            assert!(handoff_complete(&sent));
        }
        assert!(!handoff_complete(b"activate\n"));
    }

    #[test]
    fn what_counts_as_an_answer() {
        let reply = |answer, version: &str| {
            Some(Reply {
                answer,
                version: version.into(),
            })
        };
        assert_eq!(parse_reply(b"stay 0.2.25\n"), reply(Answer::Stay, "0.2.25"));
        assert_eq!(
            parse_reply(b"call 0.2.25\n"),
            reply(Answer::StayInCall, "0.2.25")
        );
        assert_eq!(
            parse_reply(b"yield 0.2.0-beta.8\r\n"),
            reply(Answer::Yield, "0.2.0-beta.8")
        );
        assert_eq!(parse_reply(b"yield 0.2.25"), reply(Answer::Yield, "0.2.25"));
        // An instance from before this closes without a word.
        assert_eq!(parse_reply(b""), None);
        assert_eq!(parse_reply(b"yield\n"), None);
        assert_eq!(parse_reply(b"yield soon\n"), None);
        assert_eq!(parse_reply(b"YIELD 0.2.25\n"), None);
        assert_eq!(parse_reply(b"quit 0.2.25\n"), None);
        assert_eq!(parse_reply(b"\xff 0.2.25\n"), None);
        for answer in [Answer::Stay, Answer::StayInCall, Answer::Yield] {
            let line = format!("{} 1.2.3\n", answer.word());
            assert_eq!(parse_reply(line.as_bytes()), reply(answer, "1.2.3"));
        }
    }

    #[test]
    fn a_newer_launch_waits_for_the_older_instance_to_quit_and_takes_over() {
        let dir = tempfile::tempdir().unwrap();
        let (old, requests) = listening_as(dir.path(), "0.2.25", false);
        let path = dir.path().to_path_buf();
        let newer = std::thread::spawn(move || {
            acquire_as(&path, None, Duration::from_secs(10), None, "0.2.26")
        });
        let (request, launch, said) = requests.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            (request, launch.as_deref(), said),
            (Request::Activate, Some("0.2.26"), Answer::Yield)
        );
        // The older one quits the normal way, which takes a moment, then lets go.
        std::thread::sleep(Duration::from_millis(300));
        old.release();
        let got = newer.join().unwrap().unwrap();
        let Acquired::Primary(held) = got else {
            panic!("expected the newer launch to take over, got {got:?}");
        };
        let took = held.took_over().expect("the takeover is recorded");
        assert_eq!(
            took.from, THIS_VERSION,
            "the version the old one answered with"
        );
        assert!(took.waited < TAKEOVER_WAIT, "{took:?}");
        // It asked once: no second request reached the old one while it quit.
        assert!(requests.try_recv().is_err());
        held.release();
    }

    #[test]
    fn the_same_or_an_older_launch_only_raises_the_running_window() {
        let dir = tempfile::tempdir().unwrap();
        let (running, requests) = listening_as(dir.path(), "0.2.25", false);
        for launch in ["0.2.25", "0.2.24", "0.2.25-beta.1"] {
            let got = acquire_as(dir.path(), None, Duration::from_secs(5), None, launch).unwrap();
            let Acquired::Activated(Some(reply)) = got else {
                panic!("expected an answer for {launch}, got {got:?}");
            };
            assert_eq!(reply.answer, Answer::Stay, "{launch}");
            let (request, _, said) = requests.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!((request, said), (Request::Activate, Answer::Stay));
        }
        running.release();
    }

    #[test]
    fn a_newer_launch_during_a_call_leaves_the_running_instance_and_hands_over_its_link() {
        let dir = tempfile::tempdir().unwrap();
        let (running, requests) = listening_as(dir.path(), "0.2.25", true);
        let got = acquire_as(
            dir.path(),
            None,
            Duration::from_secs(5),
            Some("msteams:/l/chat/0/0"),
            "0.2.26",
        )
        .unwrap();
        let Acquired::Activated(Some(reply)) = got else {
            panic!("expected an answer, got {got:?}");
        };
        assert_eq!(reply.answer, Answer::StayInCall);
        assert_eq!(
            requests.recv_timeout(Duration::from_secs(5)).unwrap(),
            (
                Request::Open("msteams:/l/chat/0/0".into()),
                Some("0.2.26".into()),
                Answer::StayInCall
            )
        );
        running.release();
    }

    #[test]
    fn a_launch_without_a_version_line_gets_no_answer_and_still_activates() {
        let dir = tempfile::tempdir().unwrap();
        let (running, requests) = listening_as(dir.path(), "0.2.25", false);
        // What a launch from before versions were sent does: one line, then it closes.
        send(&running, b"activate\n");
        assert_eq!(
            requests.recv_timeout(Duration::from_secs(5)).unwrap(),
            (Request::Activate, None, Answer::Stay)
        );
        send(&running, b"open msteams:/l/chat/0/0");
        assert_eq!(
            requests.recv_timeout(Duration::from_secs(5)).unwrap(),
            (
                Request::Open("msteams:/l/chat/0/0".into()),
                None,
                Answer::Stay
            )
        );
        running.release();
    }

    #[cfg(unix)]
    mod unix {
        use super::*;
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;

        #[test]
        fn a_running_build_from_before_versions_is_activated_as_before() {
            use std::io::Read;
            let dir = tempfile::tempdir().unwrap();
            // The lock, and a socket served the way builds before this did: read the line, act
            // on it, close without an answer.
            let _old = primary(dir.path());
            let socket = UnixListener::bind(dir.path().join("instance.sock")).unwrap();
            let serving = std::thread::spawn(move || {
                let (mut conn, _) = socket.accept().unwrap();
                let mut line = [0u8; MAX_LINE];
                let n = conn.read(&mut line).unwrap();
                parse_request(&line[..n])
            });
            let got =
                acquire_as(dir.path(), None, Duration::from_secs(5), None, "999.0.0").unwrap();
            assert!(matches!(got, Acquired::Activated(None)), "got {got:?}");
            assert_eq!(serving.join().unwrap(), Some(Request::Activate));
        }

        #[test]
        fn a_stale_socket_file_without_a_lock_is_replaced() {
            let dir = tempfile::tempdir().unwrap();
            let stale = dir.path().join("instance.sock");
            // A crashed process leaves its socket file behind.
            drop(UnixListener::bind(&stale).unwrap());
            assert!(stale.exists());
            let (first, activations) = listening(dir.path());
            // Binding over the stale file would have failed with `AddrInUse`.
            let second = acquire_with(dir.path(), None, Duration::from_secs(5), None).unwrap();
            assert!(matches!(second, Acquired::Activated(_)), "got {second:?}");
            activations.recv_timeout(Duration::from_secs(5)).unwrap();
            first.release();
        }

        #[test]
        fn the_socket_is_private_to_the_user_and_goes_with_the_instance() {
            let dir = tempfile::tempdir().unwrap();
            let (instance, _rx) = listening(dir.path());
            let socket = instance.endpoint.0.clone();
            assert_eq!(socket, dir.path().join("instance.sock"));
            let mode = fs::metadata(&socket).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "mode {mode:o}");
            let lock = fs::metadata(dir.path().join(LOCK_FILE)).unwrap();
            assert_eq!(lock.permissions().mode() & 0o777, 0o600);
            instance.release();
            assert!(!socket.exists());
        }

        #[test]
        fn the_socket_lives_in_the_runtime_folder_when_there_is_one() {
            let (data, runtime) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let Acquired::Primary(mut instance) =
                acquire_with(data.path(), Some(runtime.path()), Duration::ZERO, None).unwrap()
            else {
                panic!("expected the primary instance");
            };
            instance.listen(|_, _| Answer::Stay).unwrap();
            let socket = instance.endpoint.0.clone();
            assert_eq!(socket.parent(), Some(runtime.path()));
            let name = socket.file_name().unwrap().to_string_lossy().into_owned();
            assert!(
                name.starts_with("ironteams-") && name.ends_with(".sock"),
                "{name}"
            );
            assert!(!data.path().join("instance.sock").exists());
            // A launch that finds the same folders reaches it.
            let second = acquire_with(
                data.path(),
                Some(runtime.path()),
                Duration::from_secs(5),
                None,
            )
            .unwrap();
            assert!(matches!(second, Acquired::Activated(_)), "got {second:?}");
            instance.release();
            assert!(!socket.exists());
        }
    }
}
