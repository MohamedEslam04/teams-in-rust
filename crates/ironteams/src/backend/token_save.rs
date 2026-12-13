//! Saving a client's rotated refresh token to the keyring without holding up the runtime. The
//! keyring is reached over D-Bus on Linux, and a locked one answers only when its unlock prompt
//! is: that can be never, so a write runs on a blocking thread, is given [`KEYRING_WAIT`], and an
//! unchanged token is not written again.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use teams_proto::{Client, Session};

/// How long a keyring write may take before the caller goes on without it.
pub(crate) const KEYRING_WAIT: Duration = Duration::from_secs(10);

/// What [`TokenSaver::save`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Saved {
    Written,
    /// The token is the one written last.
    Unchanged,
    /// The write failed; the next save tries again.
    Failed,
    /// The keyring did not answer in time; the next save tries again.
    TimedOut,
    /// An earlier write still waits for the keyring: no second one starts.
    Busy,
}

/// The rotated refresh token of one client, written to the keyring when it changed.
#[derive(Default)]
pub(crate) struct TokenSaver {
    /// The refresh token written last.
    written: Mutex<Option<String>>,
    /// A write is still waiting for the keyring.
    busy: Arc<AtomicBool>,
}

impl TokenSaver {
    /// Saves `client`'s refresh token for the account of `cfg` (`session::persist`).
    pub(crate) async fn save(&self, cfg: &session::Config, client: &Client) -> Saved {
        let cfg = cfg.clone();
        self.save_with(
            client.session().await,
            move |s| session::persist_session_in(&session::SystemKeyring, &cfg, &s),
            KEYRING_WAIT,
        )
        .await
    }

    /// [`TokenSaver::save`] with the write given: `write` runs on a blocking thread and is waited
    /// for at most `wait`.
    pub(crate) async fn save_with<W>(&self, s: Session, write: W, wait: Duration) -> Saved
    where
        W: FnOnce(Session) -> session::Result<()> + Send + 'static,
    {
        let token = s.refresh_token.clone();
        let unchanged = self.written.lock().unwrap().as_deref() == Some(token.as_str());
        if unchanged {
            return Saved::Unchanged;
        }
        if self.busy.swap(true, Ordering::SeqCst) {
            return Saved::Busy;
        }
        let busy = Arc::clone(&self.busy);
        let job = tokio::task::spawn_blocking(move || {
            let r = write(s);
            busy.store(false, Ordering::SeqCst);
            r
        });
        match tokio::time::timeout(wait, job).await {
            Ok(Ok(Ok(()))) => {
                *self.written.lock().unwrap() = Some(token);
                Saved::Written
            }
            Ok(Ok(Err(err))) => {
                tracing::warn!(%err, "saving the session failed");
                Saved::Failed
            }
            Ok(Err(err)) => {
                self.busy.store(false, Ordering::SeqCst);
                tracing::warn!(%err, "saving the session stopped");
                Saved::Failed
            }
            Err(_) => {
                tracing::warn!(
                    wait_s = wait.as_secs(),
                    "the keyring did not answer (locked?), the session is saved later"
                );
                Saved::TimedOut
            }
        }
    }
}

/// Runs a keyring read on a blocking thread, given at most `wait` ([`KEYRING_WAIT`]): a keyring
/// that does not answer in time reads as an error, and the caller tries again later.
pub(crate) async fn read_keyring<T, R>(wait: Duration, read: R) -> session::Result<T>
where
    T: Send + 'static,
    R: FnOnce() -> session::Result<T> + Send + 'static,
{
    match tokio::time::timeout(wait, tokio::task::spawn_blocking(read)).await {
        Ok(Ok(r)) => r,
        Ok(Err(err)) => Err(session::Error::Io(std::io::Error::other(err.to_string()))),
        Err(_) => Err(session::Error::Io(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "the keyring did not answer",
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(rt: &str) -> Session {
        Session {
            tenant: "organizations".into(),
            refresh_token: rt.into(),
            epid: "e".into(),
        }
    }

    #[tokio::test]
    async fn an_unchanged_token_is_not_written_again() {
        let saver = TokenSaver::default();
        let writes = Arc::new(std::sync::atomic::AtomicU32::new(0));
        for (rt, want) in [
            ("A", Saved::Written),
            ("A", Saved::Unchanged),
            ("A", Saved::Unchanged),
            ("B", Saved::Written),
        ] {
            let w = Arc::clone(&writes);
            let write = move |_: Session| {
                w.fetch_add(1, Ordering::SeqCst);
                Ok(())
            };
            assert_eq!(
                saver.save_with(session(rt), write, KEYRING_WAIT).await,
                want
            );
        }
        assert_eq!(writes.load(Ordering::SeqCst), 2, "one write per new token");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_locked_keyring_holds_up_neither_the_caller_nor_the_next_save() {
        let saver = TokenSaver::default();
        // The keyring waits for an unlock prompt nobody answers (until the test ends).
        let (unlock, prompt) = std::sync::mpsc::channel::<()>();
        let locked = move |_: Session| {
            let _ = prompt.recv();
            Ok(())
        };
        let started = std::time::Instant::now();
        let first = saver
            .save_with(session("A"), locked, Duration::from_millis(100))
            .await;
        assert_eq!(first, Saved::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(5));

        // The next tick: the write still waits, so no second D-Bus call piles up behind it.
        let never = |_: Session| -> session::Result<()> { panic!("a second write started") };
        assert_eq!(
            saver
                .save_with(session("A"), never, Duration::from_millis(100))
                .await,
            Saved::Busy
        );

        // Unlocked: the next save writes again (the timed-out one is not taken as saved).
        unlock.send(()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while saver.busy.load(Ordering::SeqCst) {
            assert!(
                std::time::Instant::now() < deadline,
                "the write never ended"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let ok = |_: Session| Ok(());
        assert_eq!(
            saver.save_with(session("A"), ok, KEYRING_WAIT).await,
            Saved::Written
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_keyring_read_that_does_not_answer_is_an_error_not_a_hang() {
        let r: session::Result<u32> = read_keyring(KEYRING_WAIT, || Ok(7)).await;
        assert_eq!(r.unwrap(), 7);

        let (unlock, prompt) = std::sync::mpsc::channel::<()>();
        let started = std::time::Instant::now();
        let r: session::Result<u32> = read_keyring(Duration::from_millis(100), move || {
            let _ = prompt.recv();
            Ok(7)
        })
        .await;
        assert!(r.is_err(), "a locked keyring reads as an error");
        assert!(started.elapsed() < Duration::from_secs(5));
        unlock.send(()).unwrap();
    }
}
