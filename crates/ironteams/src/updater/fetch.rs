//! The package download, attempt after attempt. One attempt asks for the rest of the file from
//! where the partial file ends (`installed.rs`); this decides what comes after it:
//! - no answer, a refused or cut-short download: wait (5 s, then twice as long each time, at most
//!   a minute) and go on from the bytes kept. An attempt that brought new bytes starts the waits
//!   over, so a slow link never runs out of tries; [`QUIET_ATTEMPTS`] in a row without a single
//!   new byte (about 12 minutes) end the download, and the next check goes on from the bytes kept;
//! - bytes that are not the package (wrong size or SHA-256; the partial file is deleted): start
//!   over at once, at most [`DAMAGED_ATTEMPTS`] times;
//! - anything else (no disk space, a file that cannot be written): stop.
//!
//! Pure over the attempt and the wait, so the tests run without a network or a clock.

use super::{Report, Trouble};
use std::time::Duration;

/// The wait after the first failed attempt.
pub(crate) const FIRST_WAIT: Duration = Duration::from_secs(5);
/// The longest wait between two attempts.
pub(crate) const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// Failed attempts in a row without a new byte before the download ends.
pub(crate) const QUIET_ATTEMPTS: u32 = 15;
/// Damaged downloads in a row before the download ends.
pub(crate) const DAMAGED_ATTEMPTS: u32 = 3;

/// How one attempt ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Attempt {
    /// The whole package is here and matches the feed.
    Done,
    /// No answer, a refused or cut-short download; the partial file is kept.
    Network,
    /// The bytes were not the package; the partial file was deleted.
    Damaged,
    /// Cannot go on.
    Failed(Trouble),
}

/// One attempt: how it ended, and whether it brought new bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tried {
    pub outcome: Attempt,
    pub gained: bool,
}

/// Runs `attempt` until the package is here or the download cannot go on, waiting with `wait`
/// between attempts that failed for want of a network.
pub(crate) fn with_retries(
    mut attempt: impl FnMut() -> Tried,
    report: &dyn Fn(Report),
    wait: &mut dyn FnMut(Duration),
) -> Result<(), Trouble> {
    let mut next_wait = FIRST_WAIT;
    let mut quiet = 0;
    let mut damaged = 0;
    loop {
        let tried = attempt();
        if tried.gained {
            quiet = 0;
            next_wait = FIRST_WAIT;
        }
        match tried.outcome {
            Attempt::Done => return Ok(()),
            Attempt::Failed(trouble) => return Err(trouble),
            Attempt::Damaged => {
                damaged += 1;
                tracing::warn!(
                    in_a_row = damaged,
                    "update download: the file was damaged, deleted"
                );
                if damaged >= DAMAGED_ATTEMPTS {
                    return Err(Trouble::Damaged);
                }
                report(Report::Damaged);
            }
            Attempt::Network => {
                if !tried.gained {
                    quiet += 1;
                }
                if quiet >= QUIET_ATTEMPTS {
                    tracing::warn!(
                        attempts = quiet,
                        "update download: no new bytes for a long while, ending it (the bytes so far are kept)"
                    );
                    return Err(Trouble::Network);
                }
                report(Report::NoNetwork);
                tracing::info!(
                    seconds = next_wait.as_secs(),
                    "update download: waiting for the network"
                );
                wait(next_wait);
                next_wait = (next_wait * 2).min(LONGEST_WAIT);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Runs `with_retries` over `outcomes` (in order); returns the result, the waits and the
    /// reports.
    fn run(outcomes: Vec<Tried>) -> (Result<(), Trouble>, Vec<u64>, Vec<Report>, usize) {
        let left = RefCell::new(outcomes.into_iter());
        let tries = RefCell::new(0);
        let reports = RefCell::new(vec![]);
        let mut waits = vec![];
        let r = with_retries(
            || {
                *tries.borrow_mut() += 1;
                left.borrow_mut().next().expect("no attempt left")
            },
            &|rep| reports.borrow_mut().push(rep),
            &mut |d| waits.push(d.as_secs()),
        );
        (r, waits, reports.into_inner(), tries.into_inner())
    }

    fn tried(outcome: Attempt, gained: bool) -> Tried {
        Tried { outcome, gained }
    }

    #[test]
    fn a_first_attempt_that_works_needs_no_wait() {
        let (r, waits, reports, tries) = run(vec![tried(Attempt::Done, true)]);
        assert_eq!(r, Ok(()));
        assert!(waits.is_empty());
        assert!(reports.is_empty());
        assert_eq!(tries, 1);
    }

    #[test]
    fn no_network_waits_longer_each_time_up_to_a_minute_then_goes_on() {
        let mut outcomes: Vec<_> = (0..6).map(|_| tried(Attempt::Network, false)).collect();
        outcomes.push(tried(Attempt::Done, true));
        let (r, waits, reports, _) = run(outcomes);
        assert_eq!(r, Ok(()));
        assert_eq!(waits, [5, 10, 20, 40, 60, 60]);
        assert_eq!(reports, vec![Report::NoNetwork; 6]);
    }

    #[test]
    fn new_bytes_start_the_waits_over() {
        let (r, waits, _, _) = run(vec![
            tried(Attempt::Network, false),
            tried(Attempt::Network, false),
            tried(Attempt::Network, true),
            tried(Attempt::Network, false),
            tried(Attempt::Done, true),
        ]);
        assert_eq!(r, Ok(()));
        assert_eq!(waits, [5, 10, 5, 10]);
    }

    #[test]
    fn attempts_without_a_single_new_byte_end_the_download_in_the_end() {
        let outcomes = (0..QUIET_ATTEMPTS + 5)
            .map(|_| tried(Attempt::Network, false))
            .collect();
        let (r, waits, _, tries) = run(outcomes);
        assert_eq!(r, Err(Trouble::Network));
        assert_eq!(tries as u32, QUIET_ATTEMPTS);
        assert_eq!(
            waits.len() as u32,
            QUIET_ATTEMPTS - 1,
            "no wait after the last"
        );
        assert!(waits.iter().all(|&w| w <= 60));
    }

    #[test]
    fn a_slow_link_that_keeps_bringing_bytes_never_gives_up() {
        let mut outcomes: Vec<_> = (0..QUIET_ATTEMPTS * 4)
            .map(|_| tried(Attempt::Network, true))
            .collect();
        outcomes.push(tried(Attempt::Done, true));
        let (r, waits, _, _) = run(outcomes);
        assert_eq!(r, Ok(()));
        assert!(waits.iter().all(|&w| w == 5), "every attempt moved on");
    }

    #[test]
    fn a_damaged_download_starts_over_at_once_and_says_so() {
        let (r, waits, reports, tries) = run(vec![
            tried(Attempt::Damaged, true),
            tried(Attempt::Done, true),
        ]);
        assert_eq!(r, Ok(()));
        assert!(waits.is_empty(), "no wait: the network is fine");
        assert_eq!(reports, [Report::Damaged]);
        assert_eq!(tries, 2);
    }

    #[test]
    fn a_download_damaged_again_and_again_ends() {
        let outcomes = (0..DAMAGED_ATTEMPTS + 2)
            .map(|_| tried(Attempt::Damaged, true))
            .collect();
        let (r, _, reports, tries) = run(outcomes);
        assert_eq!(r, Err(Trouble::Damaged));
        assert_eq!(tries as u32, DAMAGED_ATTEMPTS);
        assert_eq!(
            reports.len() as u32,
            DAMAGED_ATTEMPTS - 1,
            "trying again is said only when it does"
        );
    }

    #[test]
    fn a_full_disk_ends_the_download_at_once() {
        let (r, waits, reports, tries) = run(vec![
            tried(Attempt::Network, true),
            tried(Attempt::Failed(Trouble::NoSpace), false),
        ]);
        assert_eq!(r, Err(Trouble::NoSpace));
        assert_eq!(waits, [5]);
        assert_eq!(reports, [Report::NoNetwork]);
        assert_eq!(tries, 2);
    }
}
