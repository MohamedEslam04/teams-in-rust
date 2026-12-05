//! One read for everyone that asks for it together.
//!
//! The start of the app asks the chat aggregator for the team list from three places at once
//! (the sidebar, the chat list state, the management page), and each answer is 750 KB. A
//! [`SharedRead`] holds the lock across the fetch, so callers that arrive while a request is in
//! flight wait for it and take its answer, and a caller that arrives soon after takes the last
//! answer when it accepts one that old ([`Reuse::Within`]).

use crate::error::Result;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

/// Which answers a caller of [`SharedRead::get`] accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reuse {
    /// Only an answer to a request sent after this call: for a read that follows a write.
    Never,
    /// The answer of a request that was in flight when this call came, or one that finished less
    /// than this long ago. `Within(Duration::ZERO)` only joins a request already in flight.
    Within(Duration),
}

/// The last answer of one read and when it arrived.
pub(crate) struct SharedRead<T> {
    last: Mutex<Option<(Instant, Arc<T>)>>,
}

impl<T> Default for SharedRead<T> {
    fn default() -> Self {
        SharedRead {
            last: Mutex::new(None),
        }
    }
}

/// Whether an answer that arrived at `finished` serves a caller that asked at `asked`, checked at
/// `now`.
fn serves(finished: Instant, asked: Instant, now: Instant, reuse: Reuse) -> bool {
    match reuse {
        Reuse::Never => false,
        Reuse::Within(age) => finished >= asked || now.saturating_duration_since(finished) < age,
    }
}

impl<T> SharedRead<T> {
    /// The answer for a caller that accepts `reuse`, else the answer of `fetch`, which is kept for
    /// the callers that come next. Callers wait for each other, so at most one request is in
    /// flight. A failed fetch keeps no answer and the next caller sends its own.
    pub(crate) async fn get<F, Fut>(&self, reuse: Reuse, fetch: F) -> Result<Arc<T>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let asked = Instant::now();
        let mut last = self.last.lock().await;
        if let Some((finished, answer)) = &*last
            && serves(*finished, asked, Instant::now(), reuse)
        {
            return Ok(answer.clone());
        }
        let answer = Arc::new(fetch().await?);
        *last = Some((Instant::now(), answer.clone()));
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Error;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn an_answer_serves_a_caller_that_was_waiting_or_is_recent_enough() {
        let t = Instant::now();
        let at = |s: u64| t + Duration::from_secs(s);
        let within = Reuse::Within(Duration::from_secs(30));
        // The caller asked before the answer came: it waited for that request.
        assert!(serves(at(5), at(2), at(5), Reuse::Within(Duration::ZERO)));
        // Asked after the answer: only a window that is long enough takes it.
        assert!(!serves(at(5), at(6), at(6), Reuse::Within(Duration::ZERO)));
        assert!(serves(at(5), at(6), at(34), within));
        assert!(!serves(at(5), at(40), at(40), within));
        // A read that follows a write never takes an earlier answer.
        assert!(!serves(at(5), at(2), at(5), Reuse::Never));
    }

    /// A fetch that counts itself and takes a moment, so callers overlap.
    async fn slow_fetch(calls: &AtomicUsize) -> Result<usize> {
        let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
        tokio::time::sleep(Duration::from_millis(60)).await;
        Ok(n)
    }

    #[tokio::test]
    async fn callers_that_overlap_send_one_request_and_share_its_answer() {
        let read = SharedRead::<usize>::default();
        let calls = AtomicUsize::new(0);
        let reuse = Reuse::Within(Duration::ZERO);
        let (a, b, c) = tokio::join!(
            read.get(reuse, || slow_fetch(&calls)),
            read.get(reuse, || slow_fetch(&calls)),
            read.get(reuse, || slow_fetch(&calls)),
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!((*a.unwrap(), *b.unwrap(), *c.unwrap()), (1, 1, 1));
    }

    #[tokio::test]
    async fn a_recent_answer_is_reused_only_by_a_caller_that_accepts_its_age() {
        let read = SharedRead::<usize>::default();
        let calls = AtomicUsize::new(0);
        read.get(Reuse::Never, || slow_fetch(&calls)).await.unwrap();
        // Later, within the window: no request.
        let again = read
            .get(Reuse::Within(30 * SECOND), || slow_fetch(&calls))
            .await
            .unwrap();
        assert_eq!((calls.load(Ordering::SeqCst), *again), (1, 1));
        // Not accepting any age: a request, and it becomes the answer for the next caller.
        let fresh = read
            .get(Reuse::Within(Duration::ZERO), || slow_fetch(&calls))
            .await
            .unwrap();
        assert_eq!((calls.load(Ordering::SeqCst), *fresh), (2, 2));
        let next = read
            .get(Reuse::Within(30 * SECOND), || slow_fetch(&calls))
            .await
            .unwrap();
        assert_eq!((calls.load(Ordering::SeqCst), *next), (2, 2));
    }

    #[tokio::test]
    async fn a_read_that_follows_a_write_does_not_join_the_request_in_flight() {
        let read = SharedRead::<usize>::default();
        let calls = AtomicUsize::new(0);
        let (before, after) = tokio::join!(
            read.get(Reuse::Within(Duration::ZERO), || slow_fetch(&calls)),
            read.get(Reuse::Never, || slow_fetch(&calls)),
        );
        // Two requests, the second one sent after the first answered.
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_ne!(*before.unwrap(), *after.unwrap());
    }

    #[tokio::test]
    async fn a_failed_request_is_not_kept_and_the_next_caller_sends_its_own() {
        let read = SharedRead::<usize>::default();
        let calls = AtomicUsize::new(0);
        let failed = read
            .get(Reuse::Within(30 * SECOND), || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Err::<usize, _>(Error::NotReady)
            })
            .await;
        assert!(failed.is_err());
        let ok = read
            .get(Reuse::Within(30 * SECOND), || slow_fetch(&calls))
            .await
            .unwrap();
        assert_eq!((calls.load(Ordering::SeqCst), *ok), (2, 2));
    }
}
