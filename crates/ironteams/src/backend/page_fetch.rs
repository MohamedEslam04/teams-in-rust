//! Older history for the jumps (to the first message, to a date, to a channel's first post): one
//! page request with its retries ([`fetch_with_retry`], [`Engine::fetch_page`]) and the loop that
//! walks a conversation back from its oldest stored message ([`walk`], [`Engine::walk_back`]). A
//! page that fails for a moment is asked for again before the jump gives up, and the pages read
//! stay stored, so running the jump again goes on from where it stopped
//! (docs/designs/conversation-navigation.md).

use super::{Engine, PAGE};
use std::future::Future;
use std::time::{Duration, Instant};
use teams_proto::chatsvc::HistoryPage;

/// The waits before the retries of a page that failed for a moment, when the service asked for
/// none: three retries.
const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];
/// The longest wait a `Retry-After` may ask for; a longer one ends the jump (Retry is offered).
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);
/// How often a wait before a retry checks that the jump still stands.
const WAIT_STEP: Duration = Duration::from_millis(250);

/// The wait before retry number `attempt` (0 for the first) when the service asked for none:
/// 1 s, 2 s, 4 s, then no more retries.
fn retry_delay(attempt: u32) -> Option<Duration> {
    RETRY_DELAYS.get(attempt as usize).copied()
}

/// The wait before asking again for a page that failed with `err`, before retry number
/// `attempt`; `None` gives up: the error does not pass by itself (400, 401, 403, 404), the
/// retries are used up, or the service asked for a wait longer than [`MAX_RETRY_AFTER`].
fn retry_wait(err: &teams_proto::Error, attempt: u32) -> Option<Duration> {
    if !err.is_transient() {
        return None;
    }
    let fixed = retry_delay(attempt)?;
    match err.retry_after() {
        Some(asked) if asked > MAX_RETRY_AFTER => None,
        Some(asked) => Some(asked),
        None => Some(fixed),
    }
}

/// What one page request gave.
pub(in crate::backend) enum Fetched {
    /// The page, after `retries` failed tries.
    Page { page: HistoryPage, retries: u32 },
    /// The jump stopped while it waited to ask again.
    Stopped,
    /// Every try failed (`attempts` of them); the last error.
    Failed {
        err: teams_proto::Error,
        attempts: u32,
    },
}

/// Sends `request` until it answers, waiting with `wait` before each retry ([`retry_wait`]).
/// `wait` returns false when the jump stopped meanwhile.
pub(in crate::backend) async fn fetch_with_retry<R, RF, W, WF>(
    mut request: R,
    mut wait: W,
) -> Fetched
where
    R: FnMut() -> RF,
    RF: Future<Output = teams_proto::Result<HistoryPage>>,
    W: FnMut(Duration) -> WF,
    WF: Future<Output = bool>,
{
    let mut attempt = 0;
    loop {
        let err = match request().await {
            Ok(page) => {
                return Fetched::Page {
                    page,
                    retries: attempt,
                };
            }
            Err(err) => err,
        };
        let Some(delay) = retry_wait(&err, attempt) else {
            if let Some(asked) = err.retry_after().filter(|a| *a > MAX_RETRY_AFTER) {
                tracing::warn!(
                    asked_secs = asked.as_secs(),
                    "the service asked to wait longer than a jump waits"
                );
            }
            return Fetched::Failed {
                err,
                attempts: attempt + 1,
            };
        };
        tracing::warn!(%err, attempt, ?delay, "reading an older page failed, asking again");
        if !wait(delay).await {
            return Fetched::Stopped;
        }
        attempt += 1;
    }
}

/// Why a [`walk`] ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::backend) enum WalkEnd {
    /// Far enough back, or the history has nothing older.
    #[default]
    Done,
    /// The jump stopped: a newer one began, the chat was left, or Stop was pressed.
    Stopped,
    /// A page could not be read, even after its retries.
    Failed,
}

/// What a [`walk`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::backend) struct Walk {
    pub(in crate::backend) pages: usize,
    /// Messages read (replies and control messages included).
    pub(in crate::backend) read: usize,
    pub(in crate::backend) retries: u32,
    pub(in crate::backend) end: WalkEnd,
}

/// Walks a conversation's history back: reads the oldest stored top-level compose time
/// (`oldest_stored`), fetches the page before it (`fetch`), stores it (`store`) and goes on from
/// the page's oldest message (replies included, so every page goes further back). It ends when
/// `far_enough` holds for the oldest stored time, when a page is empty or the last one, when
/// `live` says the jump stopped, or when a page failed. `progress` hears the count read before
/// each page.
pub(in crate::backend) async fn walk<F, FF>(
    oldest_stored: impl Fn() -> Option<i64>,
    live: impl Fn() -> bool,
    mut fetch: F,
    mut store: impl FnMut(&HistoryPage),
    far_enough: impl Fn(i64) -> bool,
    mut progress: impl FnMut(usize),
) -> Walk
where
    F: FnMut(i64) -> FF,
    FF: Future<Output = Fetched>,
{
    let mut w = Walk::default();
    let mut before = i64::MAX;
    loop {
        if !live() {
            w.end = WalkEnd::Stopped;
            return w;
        }
        let Some(oldest) = oldest_stored() else {
            return w;
        };
        if far_enough(oldest) {
            return w;
        }
        before = before.min(oldest);
        progress(w.read);
        let page = match fetch(before).await {
            Fetched::Page { page, retries } => {
                w.retries += retries;
                page
            }
            Fetched::Stopped => {
                w.end = WalkEnd::Stopped;
                return w;
            }
            Fetched::Failed { err, attempts } => {
                w.retries += attempts.saturating_sub(1);
                tracing::warn!(%err, page = w.pages, attempts, "reading older history for a jump failed");
                w.end = WalkEnd::Failed;
                return w;
            }
        };
        if !live() {
            w.end = WalkEnd::Stopped;
            return w;
        }
        store(&page);
        w.pages += 1;
        w.read += page.messages.len();
        // A short page is the start of the history. The next page ends before this one's oldest
        // message (replies and control messages included), so every page moves further back.
        match page.messages.iter().map(|m| m.compose_ms).min() {
            Some(next) if page.more && next < before => before = next,
            _ => return w,
        }
    }
}

/// Which jump a [`JumpLog`] follows.
#[derive(Debug, Clone, Copy)]
pub(in crate::backend) enum JumpKind {
    First,
    Date,
    /// "Jump to first" in a channel's Posts tab.
    PostsFirst,
}

/// How a jump ended, as its log line says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::backend) enum Outcome {
    Landed,
    Cancelled,
    Failed,
    Empty,
}

impl Outcome {
    /// After the walk reached its end: no row to land on is `Empty`, a jump that no longer
    /// stands (`live` false) is `Cancelled`.
    pub(in crate::backend) fn of_landing(found: bool, live: bool) -> Self {
        match (found, live) {
            (false, _) => Outcome::Empty,
            (true, false) => Outcome::Cancelled,
            (true, true) => Outcome::Landed,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Outcome::Landed => "landed",
            Outcome::Cancelled => "cancelled",
            Outcome::Failed => "failed",
            Outcome::Empty => "empty",
        }
    }
}

/// The start and end log lines of a jump: its kind, a shortened conversation id and counts,
/// never message text.
pub(in crate::backend) struct JumpLog {
    kind: JumpKind,
    conv: String,
    started: Instant,
}

impl JumpLog {
    pub(in crate::backend) fn start(kind: JumpKind, conv: &str) -> Self {
        let conv = short_conv(conv);
        tracing::info!(kind = kind.name(), %conv, "jump started");
        JumpLog {
            kind,
            conv,
            started: Instant::now(),
        }
    }

    pub(in crate::backend) fn end(&self, walk: &Walk, outcome: Outcome) {
        tracing::info!(
            kind = self.kind.name(),
            conv = %self.conv,
            pages = walk.pages,
            messages_read = walk.read,
            retries = walk.retries,
            elapsed_ms = self.started.elapsed().as_millis() as u64,
            outcome = outcome.name(),
            "jump ended"
        );
    }
}

impl JumpKind {
    fn name(self) -> &'static str {
        match self {
            JumpKind::First => "first",
            JumpKind::Date => "date",
            JumpKind::PostsFirst => "posts_first",
        }
    }
}

/// A conversation id short enough for a log line: its first characters after the `19:` prefix.
fn short_conv(conv: &str) -> String {
    let id = conv.strip_prefix("19:").unwrap_or(conv);
    id.chars().take(8).collect()
}

impl Engine {
    /// The page of `conv` before `before` (exclusive) for the jump numbered `seq`, asked for
    /// again when it fails for a moment ([`fetch_with_retry`]). A wait ends early when the jump
    /// stops.
    pub(in crate::backend) async fn fetch_page(
        &self,
        conv: &str,
        before: i64,
        seq: u64,
    ) -> Fetched {
        let client = &self.client;
        fetch_with_retry(
            move || client.messages(conv, Some(before), PAGE as u32),
            move |delay| self.nav_wait(conv, seq, delay),
        )
        .await
    }

    /// Waits `delay` before a retry of the jump numbered `seq`. False as soon as the jump no
    /// longer stands (Stop, a newer jump, another chat). Tests wait no real time: the delays are
    /// checked through [`fetch_with_retry`]'s `wait`.
    async fn nav_wait(&self, conv: &str, seq: u64, delay: Duration) -> bool {
        let mut left = if cfg!(test) { Duration::ZERO } else { delay };
        while !left.is_zero() {
            if !self.nav_live(conv, seq) {
                return false;
            }
            let step = left.min(WAIT_STEP);
            tokio::time::sleep(step).await;
            left -= step;
        }
        self.nav_live(conv, seq)
    }

    /// [`walk`] over the store of `conv` for the jump numbered `seq`: pages come from `fetch`
    /// and are stored as they arrive, the loading line counts the messages read, and the walk
    /// stops when the jump no longer stands.
    pub(in crate::backend) async fn walk_back<F, FF>(
        &self,
        conv: &str,
        seq: u64,
        fetch: F,
        far_enough: impl Fn(i64) -> bool,
    ) -> Walk
    where
        F: FnMut(i64) -> FF,
        FF: Future<Output = Fetched>,
    {
        walk(
            || {
                self.store
                    .lock()
                    .unwrap()
                    .oldest_compose_ms(conv)
                    .ok()
                    .flatten()
            },
            || self.nav_live(conv, seq),
            fetch,
            |page| self.store_messages(&page.messages, None),
            far_enough,
            |read| self.nav_pill(seq, read),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::{Cell, RefCell};
    use teams_proto::Error;
    use teams_proto::model::Message;

    const CONV: &str = "19:abc@thread.v2";

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    /// Runs a future that never waits on anything outside itself (the fakes answer at once).
    fn run<T>(f: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(f)
    }

    fn top(ms: i64) -> Message {
        teams_proto::model::message_from_json(
            &json!({"id": ms.to_string(), "messagetype": "RichText/Html", "content": "x"}),
            CONV,
        )
        .unwrap()
    }

    fn reply(ms: i64) -> Message {
        teams_proto::model::message_from_json(
            &json!({
                "id": ms.to_string(),
                "messagetype": "RichText/Html",
                "content": "x",
                "properties": {"parentMessageId": "1"},
            }),
            CONV,
        )
        .unwrap()
    }

    fn page(messages: Vec<Message>, more: bool) -> HistoryPage {
        HistoryPage { messages, more }
    }

    fn full_page(from: i64, to: i64) -> HistoryPage {
        page((from..to).map(top).collect(), true)
    }

    /// A transient answer the service may send (429), with or without a wait.
    fn throttled(wait: Option<Duration>) -> Error {
        Error::status_retry("messages", 429, "", wait)
    }

    // ---- the delays ------------------------------------------------------------------------

    #[test]
    fn the_delays_are_one_two_and_four_seconds_then_none() {
        assert_eq!(retry_delay(0), Some(secs(1)));
        assert_eq!(retry_delay(1), Some(secs(2)));
        assert_eq!(retry_delay(2), Some(secs(4)));
        assert_eq!(retry_delay(3), None);
        assert_eq!(retry_delay(10), None);
    }

    #[test]
    fn retry_after_is_taken_over_the_fixed_delay_up_to_a_minute() {
        assert_eq!(retry_wait(&throttled(Some(secs(7))), 0), Some(secs(7)));
        assert_eq!(retry_wait(&throttled(Some(secs(60))), 2), Some(secs(60)));
        assert_eq!(
            retry_wait(&throttled(Some(secs(61))), 0),
            None,
            "a longer wait ends the jump"
        );
        assert_eq!(retry_wait(&throttled(None), 1), Some(secs(2)));
        assert_eq!(
            retry_wait(&throttled(Some(secs(7))), 3),
            None,
            "the asked wait does not add retries"
        );
    }

    #[test]
    fn only_errors_that_pass_by_themselves_are_retried() {
        for s in [408, 425, 429, 502, 503, 504] {
            let e = Error::status("messages", s, "");
            assert_eq!(retry_wait(&e, 0), Some(secs(1)), "{s}");
        }
        assert_eq!(retry_wait(&Error::NotReady, 0), Some(secs(1)));
        for s in [400, 401, 403, 404, 500] {
            let e = Error::status_retry("messages", s, "", Some(secs(1)));
            assert_eq!(retry_wait(&e, 0), None, "{s}");
        }
        assert_eq!(
            retry_wait(
                &Error::NotMember {
                    context: "messages"
                },
                0
            ),
            None
        );
    }

    // ---- one page with its retries ---------------------------------------------------------

    /// Answers `script` in order, counting the requests; `waits` records each wait asked for and
    /// `live` says whether the jump still stands after it.
    fn fetch_scripted(
        script: Vec<teams_proto::Result<HistoryPage>>,
        live: bool,
    ) -> (Fetched, usize, Vec<Duration>) {
        let script = RefCell::new(script.into_iter());
        let sent = Cell::new(0);
        let waits = RefCell::new(vec![]);
        let got = run(fetch_with_retry(
            || {
                sent.set(sent.get() + 1);
                let next = script
                    .borrow_mut()
                    .next()
                    .expect("no more answers scripted");
                std::future::ready(next)
            },
            |d| {
                waits.borrow_mut().push(d);
                std::future::ready(live)
            },
        ));
        (got, sent.get(), waits.into_inner())
    }

    #[test]
    fn a_page_that_fails_for_a_moment_is_asked_for_again() {
        let (got, sent, waits) = fetch_scripted(
            vec![
                Err(throttled(None)),
                Err(Error::status("messages", 503, "")),
                Ok(full_page(10, 20)),
            ],
            true,
        );
        assert!(matches!(got, Fetched::Page { retries: 2, ref page } if page.messages.len() == 10));
        assert_eq!(sent, 3);
        assert_eq!(waits, vec![secs(1), secs(2)]);
    }

    #[test]
    fn the_wait_the_service_asks_for_is_used() {
        let (got, _, waits) = fetch_scripted(
            vec![Err(throttled(Some(secs(9)))), Ok(full_page(0, 5))],
            true,
        );
        assert!(matches!(got, Fetched::Page { retries: 1, .. }));
        assert_eq!(waits, vec![secs(9)]);
    }

    #[test]
    fn three_retries_then_the_page_fails() {
        let (got, sent, waits) = fetch_scripted(
            vec![
                Err(throttled(None)),
                Err(throttled(None)),
                Err(throttled(None)),
                Err(throttled(None)),
            ],
            true,
        );
        assert!(matches!(got, Fetched::Failed { attempts: 4, .. }));
        assert_eq!(sent, 4, "the first try and three retries");
        assert_eq!(waits, vec![secs(1), secs(2), secs(4)]);
    }

    #[test]
    fn a_refusal_fails_at_once() {
        let (got, sent, waits) =
            fetch_scripted(vec![Err(Error::status("messages", 403, ""))], true);
        assert!(matches!(
            got,
            Fetched::Failed { attempts: 1, ref err } if !err.is_transient()
        ));
        assert_eq!(sent, 1);
        assert!(waits.is_empty());
    }

    #[test]
    fn a_wait_longer_than_a_minute_fails_at_once() {
        let (got, sent, waits) = fetch_scripted(vec![Err(throttled(Some(secs(300))))], true);
        assert!(matches!(got, Fetched::Failed { attempts: 1, .. }));
        assert_eq!(sent, 1);
        assert!(waits.is_empty());
    }

    #[test]
    fn a_jump_stopped_during_the_wait_asks_no_more() {
        let (got, sent, waits) = fetch_scripted(vec![Err(throttled(None))], false);
        assert!(matches!(got, Fetched::Stopped));
        assert_eq!(sent, 1);
        assert_eq!(waits, vec![secs(1)]);
    }

    // ---- the walk back ---------------------------------------------------------------------

    /// A conversation for [`walk`]: the store (messages by compose time), the pages the service
    /// answers (by the `before` they are asked with), and what the walk reported.
    struct Fake {
        stored: RefCell<Vec<Message>>,
        answers: RefCell<Vec<(i64, Fetched)>>,
        asked: RefCell<Vec<i64>>,
        progress: RefCell<Vec<usize>>,
        /// The jump stops once this many pages were asked for.
        stop_after: Option<usize>,
    }

    impl Fake {
        fn new(stored: Vec<Message>, answers: Vec<(i64, Fetched)>) -> Self {
            Fake {
                stored: RefCell::new(stored),
                answers: RefCell::new(answers),
                asked: RefCell::new(vec![]),
                progress: RefCell::new(vec![]),
                stop_after: None,
            }
        }

        fn walk(&self, far_enough: impl Fn(i64) -> bool) -> Walk {
            run(walk(
                || {
                    let s = self.stored.borrow();
                    s.iter()
                        .filter(|m| m.parent_id.is_none())
                        .map(|m| m.compose_ms)
                        .min()
                },
                || {
                    self.stop_after
                        .is_none_or(|n| self.asked.borrow().len() < n)
                },
                |before| {
                    self.asked.borrow_mut().push(before);
                    let mut answers = self.answers.borrow_mut();
                    assert!(!answers.is_empty(), "no page scripted before {before}");
                    let (expected, answer) = answers.remove(0);
                    assert_eq!(before, expected, "the page asked for");
                    std::future::ready(answer)
                },
                |p| self.stored.borrow_mut().extend(p.messages.iter().cloned()),
                far_enough,
                |read| self.progress.borrow_mut().push(read),
            ))
        }

        fn stored_count(&self) -> usize {
            self.stored.borrow().len()
        }
    }

    fn got(page: HistoryPage) -> Fetched {
        Fetched::Page { page, retries: 0 }
    }

    #[test]
    fn the_walk_reads_page_after_page_to_the_start_of_the_history() {
        let fake = Fake::new(
            (300..310).map(top).collect(),
            vec![
                (300, got(full_page(200, 300))),
                (200, got(full_page(100, 200))),
                // A short last page: the start of the history.
                (100, got(page((90..100).map(top).collect(), false))),
            ],
        );
        let w = fake.walk(|_| false);
        assert_eq!(
            w,
            Walk {
                pages: 3,
                read: 210,
                retries: 0,
                end: WalkEnd::Done
            }
        );
        assert_eq!(fake.stored_count(), 220);
        assert_eq!(*fake.progress.borrow(), vec![0, 100, 200]);
    }

    #[test]
    fn an_empty_page_ends_the_walk() {
        let fake = Fake::new(
            (300..310).map(top).collect(),
            vec![
                (300, got(full_page(200, 300))),
                (200, got(page(vec![], true))),
            ],
        );
        let w = fake.walk(|_| false);
        assert_eq!((w.pages, w.read, w.end), (2, 100, WalkEnd::Done));
    }

    #[test]
    fn a_page_of_replies_only_does_not_end_the_walk() {
        // The second page holds replies only: the oldest stored top-level message does not move,
        // so the next page must end before the replies, not before that message again.
        let fake = Fake::new(
            (300..310).map(top).collect(),
            vec![
                (300, got(full_page(200, 300))),
                (200, got(page((150..200).map(reply).collect(), true))),
                (150, got(page((140..150).map(top).collect(), false))),
            ],
        );
        let w = fake.walk(|_| false);
        assert_eq!((w.pages, w.read, w.end), (3, 160, WalkEnd::Done));
        assert_eq!(*fake.asked.borrow(), vec![300, 200, 150]);
    }

    #[test]
    fn the_walk_ends_when_it_is_far_enough_back() {
        let fake = Fake::new(
            (300..310).map(top).collect(),
            vec![
                (300, got(full_page(200, 300))),
                (200, got(full_page(100, 200))),
            ],
        );
        let w = fake.walk(|oldest| oldest < 150);
        assert_eq!((w.pages, w.end), (2, WalkEnd::Done));
        // Already far enough: nothing is asked for.
        let fake = Fake::new((300..310).map(top).collect(), vec![]);
        assert_eq!(fake.walk(|oldest| oldest <= 300), Walk::default());
    }

    #[test]
    fn a_walk_stopped_half_way_keeps_what_it_read() {
        let mut fake = Fake::new(
            (300..310).map(top).collect(),
            vec![
                (300, got(full_page(200, 300))),
                (200, got(full_page(100, 200))),
            ],
        );
        fake.stop_after = Some(2);
        let w = fake.walk(|_| false);
        assert_eq!((w.pages, w.end), (1, WalkEnd::Stopped));
        assert_eq!(
            fake.stored_count(),
            110,
            "the page read before the stop is stored"
        );
        assert_eq!(*fake.asked.borrow(), vec![300, 200]);
    }

    #[test]
    fn a_failing_third_page_ends_the_walk_with_the_first_two_stored() {
        let fake = Fake::new(
            (300..310).map(top).collect(),
            vec![
                (300, got(full_page(200, 300))),
                (
                    200,
                    Fetched::Page {
                        page: full_page(100, 200),
                        retries: 1,
                    },
                ),
                (
                    100,
                    Fetched::Failed {
                        err: throttled(None),
                        attempts: 4,
                    },
                ),
            ],
        );
        let w = fake.walk(|_| false);
        assert_eq!(
            w,
            Walk {
                pages: 2,
                read: 200,
                retries: 4,
                end: WalkEnd::Failed
            }
        );
        assert_eq!(fake.stored_count(), 210);

        // Run again (Retry): it starts from the oldest stored message, not from the newest.
        let again = Fake::new(
            fake.stored.into_inner(),
            vec![(100, got(page((95..100).map(top).collect(), false)))],
        );
        let w = again.walk(|_| false);
        assert_eq!((w.pages, w.read, w.end), (1, 5, WalkEnd::Done));
    }

    #[test]
    fn a_stop_during_a_retry_wait_ends_the_walk_quietly() {
        let fake = Fake::new((300..310).map(top).collect(), vec![(300, Fetched::Stopped)]);
        assert_eq!(fake.walk(|_| false).end, WalkEnd::Stopped);
    }

    #[test]
    fn an_empty_conversation_has_nothing_to_walk() {
        let fake = Fake::new(vec![], vec![]);
        assert_eq!(fake.walk(|_| false), Walk::default());
    }

    // ---- the log -----------------------------------------------------------------------------

    #[test]
    fn the_log_names_a_conversation_by_a_short_id() {
        assert_eq!(short_conv("19:abcdefghijkl@thread.v2"), "abcdefgh");
        assert_eq!(short_conv("48:notes"), "48:notes");
        assert_eq!(short_conv(""), "");
    }

    #[test]
    fn the_log_names_each_kind_of_jump() {
        assert_eq!(JumpKind::First.name(), "first");
        assert_eq!(JumpKind::Date.name(), "date");
        assert_eq!(JumpKind::PostsFirst.name(), "posts_first");
    }

    #[test]
    fn a_landing_outcome_says_whether_there_was_a_row_and_the_jump_stood() {
        assert_eq!(Outcome::of_landing(false, true), Outcome::Empty);
        assert_eq!(Outcome::of_landing(true, false), Outcome::Cancelled);
        assert_eq!(Outcome::of_landing(true, true), Outcome::Landed);
    }
}
