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

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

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

/// What a second launch asks of the running instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Raise the window.
    Activate,
    /// Raise the window and open this link (a `msteams:` or https URL; the receiver checks it).
    Open(String),
}

/// What [`acquire`] found.
#[derive(Debug)]
pub enum Acquired {
    /// No other process owns the data: this one does, until the `Instance` is dropped.
    Primary(Instance),
    /// Another instance owns it and was asked to raise its window (and to open the link this
    /// process was given, if any): this process should exit.
    Activated,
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
    let request = match link {
        Some(url) => [OPEN, url.as_bytes(), b"\n".as_slice()].concat(),
        None => b"activate\n".to_vec(),
    };
    fs::create_dir_all(data_dir)?;
    let lock = open_lock(&data_dir.join(LOCK_FILE))?;
    let endpoint = sys::Endpoint::new(data_dir, runtime_dir);
    let give_up = Instant::now() + wait;
    loop {
        match lock.try_lock() {
            Ok(()) => {
                // Holding the lock proves no other process owns the socket: what is left of
                // one that crashed goes.
                endpoint.remove();
                return Ok(Acquired::Primary(Instance {
                    lock: Some(lock),
                    endpoint,
                    listener: None,
                }));
            }
            Err(TryLockError::WouldBlock) => {
                if endpoint.connect(&request).is_ok() {
                    return Ok(Acquired::Activated);
                }
            }
            Err(TryLockError::Error(e)) => return Err(e),
        }
        if Instant::now() >= give_up {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "another IronTeams holds the data folder and does not answer",
            ));
        }
        std::thread::sleep(RETRY_EVERY);
    }
}

impl Instance {
    /// Starts answering requests on a std thread (the tokio runtime need not be up yet).
    /// `on_request` runs on that thread, so it must hand work to the UI thread itself.
    pub fn listen(&mut self, on_request: impl Fn(Request) + Send + 'static) -> io::Result<()> {
        if self.listener.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "already listening",
            ));
        }
        let stop = Arc::new(AtomicBool::new(false));
        let thread = self.endpoint.spawn(stop.clone(), move |line: &[u8]| {
            if let Some(request) = parse_request(line) {
                on_request(request);
            }
        })?;
        self.listener = Some(Listener { stop, thread });
        Ok(())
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

        /// Removes the socket file; only the lock holder may call it.
        pub(super) fn remove(&self) {
            let _ = fs::remove_file(&self.0);
        }

        /// Binds the socket (mode 0600) and serves it on a thread named `instance-socket`.
        pub(super) fn spawn(
            &self,
            stop: Arc<AtomicBool>,
            handle: impl Fn(&[u8]) + Send + 'static,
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

    fn serve(listener: &UnixListener, stop: &AtomicBool, handle: impl Fn(&[u8])) {
        loop {
            let conn = listener.accept();
            if stop.load(Ordering::SeqCst) {
                return;
            }
            match conn {
                Ok((conn, _)) => handle(read_line(&conn).as_slice()),
                // Out of descriptors, say: do not spin on it.
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }

    /// What the client sends: up to [`MAX_LINE`] bytes or the first newline, within
    /// [`READ_TIMEOUT`] in all.
    fn read_line(mut conn: &UnixStream) -> Vec<u8> {
        let deadline = Instant::now() + READ_TIMEOUT;
        let mut line = Vec::with_capacity(MAX_LINE);
        let mut chunk = [0u8; MAX_LINE];
        while line.len() < MAX_LINE && !line.contains(&b'\n') {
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
    use std::io::Write;
    use std::sync::mpsc;
    use tokio::io::AsyncReadExt;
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

        /// A pipe needs no clean-up: it ends with the last handle of the server.
        pub(super) fn remove(&self) {}

        /// Creates the pipe and serves it on a thread named `instance-pipe` with a small
        /// current-thread runtime. Returns once the first pipe instance exists, or why not.
        pub(super) fn spawn(
            &self,
            stop: Arc<AtomicBool>,
            handle: impl Fn(&[u8]) + Send + 'static,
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
        handle: impl Fn(&[u8]),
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
                let conn = std::mem::replace(&mut server, next);
                if connected.is_ok() {
                    handle(read_line(conn).await.as_slice());
                }
            }
        });
    }

    /// What the client sends: up to [`MAX_LINE`] bytes or the first newline, within
    /// [`READ_TIMEOUT`] in all.
    async fn read_line(mut conn: NamedPipeServer) -> Vec<u8> {
        let mut line = Vec::with_capacity(MAX_LINE);
        let _ = tokio::time::timeout(READ_TIMEOUT, async {
            let mut chunk = [0u8; MAX_LINE];
            while line.len() < MAX_LINE && !line.contains(&b'\n') {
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
            Acquired::Activated => panic!("expected to be the primary instance"),
        }
    }

    /// A primary that sends every request it gets on the channel.
    fn listening(dir: &Path) -> (Instance, mpsc::Receiver<Request>) {
        let (tx, rx) = mpsc::channel();
        let mut instance = primary(dir);
        instance
            .listen(move |request| {
                let _ = tx.send(request);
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
        assert!(matches!(second, Acquired::Activated), "got {second:?}");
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
        let err = instance.listen(|_| {}).unwrap_err();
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
        assert!(matches!(second, Acquired::Activated), "got {second:?}");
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
                .listen(move |request| {
                    let _ = tx.send(request);
                })
                .unwrap();
            first
        });
        let second = acquire_with(dir.path(), None, Duration::from_secs(10), None).unwrap();
        assert!(matches!(second, Acquired::Activated), "got {second:?}");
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
        assert!(matches!(again, Acquired::Activated), "got {again:?}");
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

    #[cfg(unix)]
    mod unix {
        use super::*;
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;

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
            assert!(matches!(second, Acquired::Activated), "got {second:?}");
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
            instance.listen(|_| {}).unwrap();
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
            assert!(matches!(second, Acquired::Activated), "got {second:?}");
            instance.release();
            assert!(!socket.exists());
        }
    }
}
