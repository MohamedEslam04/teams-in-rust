//! The app's side of the card host: starts it on the first card (`ironteams --toast-host`, the
//! same executable), keeps it running, writes cards to its stdin and hands what the user did to
//! each card's handler. One host per app process.
//!
//! [`show`] waits (at most [`START_TIMEOUT`], once) for the host to say whether it can draw. When
//! it cannot, or dies, or never answers, `show` returns false and the caller shows the system
//! notification instead. A host that crashed is started again on the next card, at most
//! [`MAX_STARTS`] times per run; after that the app stays on system notifications. When the app
//! exits, the host reads the end of its stdin and quits too.

use super::protocol::{self, Action, Card, FromHost, MentionItem, ToHost};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// What to do with the user's actions on one card. Called on the host's reader thread: hand
/// slow work to the runtime.
pub type Handler = Box<dyn Fn(Action) + Send + Sync>;

/// How long the first card waits for the host to start.
pub const START_TIMEOUT: Duration = Duration::from_secs(5);
/// Host starts per run of the app.
pub const MAX_STARTS: u32 = 3;
/// How many cards taken away before they were shown are remembered.
const WITHDRAWN_KEPT: usize = 16;
/// Lines waiting for the host's stdin. A host that stops reading fills the pipe and then this
/// queue: it is taken for stuck, killed, and started again by the next card.
const QUEUED_LINES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Not running (yet, or again after a crash).
    Stopped,
    Starting,
    Ready,
    /// Cannot draw here, or crashed too often: system notifications for the rest of the run.
    Failed,
}

struct Inner {
    phase: Phase,
    starts: u32,
    /// The lines for the host's stdin, written by a thread of its own ([`feed`]): the callers
    /// (runtime workers) hold the lock and must never wait on the pipe (issue #287).
    out: Option<SyncSender<String>>,
    child: Option<Child>,
    handlers: HashMap<u32, Arc<Handler>>,
    /// Cards taken away before the host had them (a call stopped ringing while the host was
    /// still starting): `show` skips them. The oldest go first.
    withdrawn: Vec<u32>,
}

struct Client {
    inner: Mutex<Inner>,
    changed: Condvar,
}

fn client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| Client {
        inner: Mutex::new(Inner {
            phase: Phase::Stopped,
            starts: 0,
            out: None,
            child: None,
            handlers: HashMap::new(),
            withdrawn: Vec::new(),
        }),
        changed: Condvar::new(),
    })
}

fn lock(c: &Client) -> MutexGuard<'_, Inner> {
    c.inner.lock().unwrap_or_else(|e| e.into_inner())
}

/// A new card number.
pub fn next_id() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Queues `msg` for the host; never waits. False when the host is gone, or stuck: a full queue
/// means it stopped reading, so it is killed (logged once) and the next card starts it again.
fn write(g: &mut Inner, msg: &ToHost) -> bool {
    let Some(out) = &g.out else {
        return false;
    };
    match out.try_send(protocol::line(msg)) {
        Ok(()) => true,
        // The writing thread ended: it logged why.
        Err(TrySendError::Disconnected(_)) => {
            g.out = None;
            false
        }
        Err(TrySendError::Full(_)) => {
            tracing::warn!(
                "desktop cards: the card host stopped reading; it starts again with the next card"
            );
            g.out = None;
            if let Some(child) = g.child.as_mut() {
                let _ = child.kill();
            }
            false
        }
    }
}

/// The host's stdin, on a thread of its own: a host that stops reading blocks this thread, never
/// a caller of [`write`].
fn feed(mut stdin: ChildStdin, lines: Receiver<String>) {
    for line in lines {
        if writeln!(stdin, "{line}")
            .and_then(|()| stdin.flush())
            .is_err()
        {
            tracing::warn!("desktop cards: the card host went away");
            return;
        }
    }
}

fn start(g: &mut Inner) {
    g.starts += 1;
    if g.starts > MAX_STARTS {
        tracing::warn!("desktop cards: the card host keeps failing, system notifications from now");
        g.phase = Phase::Failed;
        return;
    }
    let spawned = std::env::current_exe().and_then(|exe| {
        Command::new(exe)
            .arg(super::HOST_ARG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // The host's log lines go into the app's own log (nobody reads this process's stderr).
            .stderr(Stdio::piped())
            .spawn()
    });
    match spawned {
        Ok(mut child) => {
            g.out = child.stdin.take().and_then(|stdin| {
                let (tx, rx) = sync_channel(QUEUED_LINES);
                std::thread::Builder::new()
                    .name("ironteams-card-writer".into())
                    .spawn(move || feed(stdin, rx))
                    .inspect_err(|err| tracing::warn!(%err, "desktop cards: no writing thread"))
                    .ok()
                    .map(|_| tx)
            });
            let stdout = child.stdout.take();
            let stderr = child.stderr.take();
            g.child = Some(child);
            g.phase = Phase::Starting;
            if let Some(stdout) = stdout {
                std::thread::spawn(move || read(stdout));
            }
            if let Some(stderr) = stderr {
                std::thread::spawn(move || forward_log(stderr));
            }
        }
        Err(err) => {
            tracing::warn!(%err, "desktop cards: could not start the card host");
            g.phase = Phase::Failed;
        }
    }
}

/// The host's log lines (it logs to stderr, its stdout is the protocol) into this process's log,
/// until it exits. The host applied its own filter, so every line is kept.
fn forward_log(stderr: ChildStderr) {
    for line in BufReader::new(stderr).lines() {
        let Ok(line) = line else { break };
        tracing::warn!("card host: {line}");
    }
}

/// The host's answers, until it exits.
fn read(stdout: ChildStdout) {
    let c = client();
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        let Some(msg) = protocol::parse::<FromHost>(&line) else {
            continue;
        };
        match msg {
            FromHost::Ready { backend } => {
                tracing::info!(?backend, "desktop cards: the card host is ready");
                lock(c).phase = Phase::Ready;
                c.changed.notify_all();
            }
            FromHost::Unavailable { reason } => {
                tracing::info!(%reason, "desktop cards: unavailable, system notifications");
                lock(c).phase = Phase::Failed;
                c.changed.notify_all();
            }
            FromHost::Action { id, action } => {
                let handler = {
                    let mut g = lock(c);
                    if action == Action::Closed {
                        g.handlers.remove(&id)
                    } else {
                        g.handlers.get(&id).cloned()
                    }
                };
                if let Some(h) = handler {
                    h(action);
                }
            }
        }
    }
    // The host is gone; its cards with it.
    let child = {
        let mut g = lock(c);
        if g.phase != Phase::Failed {
            g.phase = Phase::Stopped;
        }
        g.out = None;
        g.handlers.clear();
        g.child.take()
    };
    c.changed.notify_all();
    if let Some(mut child) = child {
        let _ = child.wait();
    }
}

/// Shows (or replaces, for a known id) a card on the desktop; `on_action` gets what the user
/// does with it. Starts the host on first use and may block until it answers, so call it off the
/// UI thread and off async tasks (`spawn_blocking`). False when the cards cannot be shown: show
/// the system notification instead.
pub fn show(card: Card, on_action: Handler) -> bool {
    // Tests never start a host: it would be the test binary.
    if cfg!(test) {
        return false;
    }
    let c = client();
    let mut g = lock(c);
    if g.phase == Phase::Stopped {
        start(&mut g);
    }
    let deadline = Instant::now() + START_TIMEOUT;
    while g.phase == Phase::Starting {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            tracing::warn!("desktop cards: the card host did not answer in time");
            if let Some(child) = g.child.as_mut() {
                let _ = child.kill();
            }
            g.phase = Phase::Failed;
            break;
        }
        g = c
            .changed
            .wait_timeout(g, left)
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    let id = card.id;
    if let Some(at) = g.withdrawn.iter().position(|w| *w == id) {
        g.withdrawn.remove(at);
        return true;
    }
    if g.phase != Phase::Ready {
        return false;
    }
    g.handlers.insert(id, Arc::new(on_action));
    if !write(&mut g, &ToHost::Show(card)) {
        g.handlers.remove(&id);
        return false;
    }
    true
}

/// Takes a card away (a call stopped ringing). Nothing happens for a card the host does not have.
pub fn dismiss(id: u32) {
    let c = client();
    let mut g = lock(c);
    if g.handlers.remove(&id).is_some() {
        if g.phase == Phase::Ready {
            write(&mut g, &ToHost::Dismiss { id });
        }
    } else {
        // Not shown (yet): `show` must not put it up later.
        if g.withdrawn.len() >= WITHDRAWN_KEPT {
            g.withdrawn.remove(0);
        }
        g.withdrawn.push(id);
    }
}

/// The people to suggest in the reply box of card `id` (the answer to [`Action::MentionQuery`]).
/// Nothing happens for a card the host does not have, or without a host.
pub fn mention_items(id: u32, items: Vec<MentionItem>) {
    // Tests never start a host; what would have been sent can be read back.
    #[cfg(test)]
    sent_items().lock().unwrap().push((id, items));
    #[cfg(not(test))]
    {
        let c = client();
        let mut g = lock(c);
        if g.phase != Phase::Ready || !g.handlers.contains_key(&id) {
            return;
        }
        write(&mut g, &ToHost::MentionItems { id, items });
    }
}

#[cfg(test)]
type SentItems = Mutex<Vec<(u32, Vec<MentionItem>)>>;

/// What [`mention_items`] was asked to send (tests only).
#[cfg(test)]
fn sent_items() -> &'static SentItems {
    static SENT: SentItems = Mutex::new(Vec::new());
    &SENT
}

/// The lists sent for card `id`, oldest first (tests only).
#[cfg(test)]
pub(crate) fn test_sent_items(id: u32) -> Vec<Vec<MentionItem>> {
    let sent = sent_items().lock().unwrap();
    sent.iter()
        .filter(|(i, _)| *i == id)
        .map(|(_, items)| items.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inner(out: Option<SyncSender<String>>) -> Inner {
        Inner {
            phase: Phase::Ready,
            starts: 1,
            out,
            child: None,
            handlers: HashMap::new(),
            withdrawn: Vec::new(),
        }
    }

    #[test]
    fn a_host_that_stops_reading_never_holds_the_caller() {
        // Issue #287: the lines were written to the pipe under the client lock, on runtime
        // workers; a host that stopped reading held them there.
        let (tx, unread) = sync_channel(QUEUED_LINES);
        let mut g = inner(Some(tx));
        let started = std::time::Instant::now();
        for id in 0..QUEUED_LINES as u32 {
            assert!(
                write(&mut g, &ToHost::Dismiss { id }),
                "line {id} is queued"
            );
        }
        assert!(
            !write(&mut g, &ToHost::Dismiss { id: 99 }),
            "a full queue is a stuck host"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "the caller waited"
        );
        assert!(g.out.is_none(), "the next card starts the host again");
        assert!(!write(&mut g, &ToHost::Dismiss { id: 100 }));
        assert_eq!(unread.try_iter().count(), QUEUED_LINES);
    }

    #[test]
    fn a_host_gone_is_forgotten_at_the_next_line() {
        let (tx, rx) = sync_channel(QUEUED_LINES);
        drop(rx);
        let mut g = inner(Some(tx));
        assert!(!write(&mut g, &ToHost::Dismiss { id: 1 }));
        assert!(g.out.is_none());
    }
}
