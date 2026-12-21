//! Keeping people's pictures current.
//!
//! A picture was read once and then trusted for good: the decoded copy stays in the avatar cache
//! until it is evicted, and the stored copy is read again only when it is of the old small size
//! (`render::avatar_lookup`). Nothing tells us a colleague changed theirs (the trouter has no
//! such event), so a changed picture showed up only after the copy was lost.
//!
//! Now a picture that is drawn is asked about again when the last check is older than
//! [`RECHECK_AFTER`] (and once per run, a little after start), and a profile card asks at once.
//! The request is conditional when the earlier answer carried an `ETag` or `Last-Modified`
//! (a 304 costs no body); a service that ignores them sends the picture, which is compared with
//! the stored bytes and dropped when equal. Few checks run at a time and none blocks drawing.

use super::Engine;
use super::util::{AVATAR_LIST_PX, AVATAR_PX, avatar_key, decode_image, decode_limited};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use store::UserRow;
use teams_proto::mt::{AvatarAnswer, PictureValidators};

/// A picture is asked about again when it is drawn and the last check is older than this.
const RECHECK_AFTER: Duration = Duration::from_secs(30 * 60);
/// After a failed check (no connection, a busy service) the next one waits this long.
const RETRY_AFTER_FAILURE: Duration = Duration::from_secs(5 * 60);
/// Nothing is checked in the first seconds of a run: the lists are still loading.
const START_QUIET: Duration = Duration::from_secs(20);
/// Opening the same person's card again within this time does not ask again.
const CARD_MIN_GAP: Duration = Duration::from_secs(30);
/// Checks in flight at once. A card's check may use the last place, the drawn ones may not.
const MAX_IN_FLIGHT: usize = 4;
/// How often the summary line is logged.
const SUMMARY_EVERY: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reason {
    /// The person is drawn somewhere (chat list, message, header, call roster).
    Drawn,
    /// Their profile card was opened.
    CardOpened,
}

/// How one check ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Outcome {
    /// A different picture: stored and drawn again.
    Changed(PictureValidators),
    /// A 304, or the same bytes again.
    NotModified(PictureValidators),
    /// No answer worth keeping: asked again after a while.
    Failed,
}

/// What happened since the last summary line.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Stats {
    pub n: u32,
    pub changed: u32,
    pub not_modified: u32,
    pub failed: u32,
}

struct Seen {
    /// The next time a drawn person is checked.
    due_at: Instant,
    last_try: Instant,
    validators: PictureValidators,
}

/// Who was checked when, and which checks are running.
pub(super) struct Checks {
    started: Instant,
    seen: HashMap<String, Seen>,
    in_flight: HashSet<String>,
    stats: Stats,
}

impl Checks {
    pub(super) fn new(now: Instant) -> Self {
        Checks {
            started: now,
            seen: HashMap::new(),
            in_flight: HashSet::new(),
            stats: Stats::default(),
        }
    }

    /// Whether `mri` should be checked now. `has_photo` is whether a picture of theirs is shown:
    /// a person without one is only checked again after a check that found none (the empty cache
    /// entry of a lookup in progress looks the same, and that lookup is the check).
    pub(super) fn is_due(&self, mri: &str, reason: Reason, has_photo: bool, now: Instant) -> bool {
        let slots = match reason {
            Reason::Drawn => MAX_IN_FLIGHT - 1,
            Reason::CardOpened => MAX_IN_FLIGHT,
        };
        if self.in_flight.len() >= slots || self.in_flight.contains(mri) {
            return false;
        }
        match (self.seen.get(mri), reason) {
            (None, Reason::Drawn) => has_photo && now >= self.started + START_QUIET,
            (Some(s), Reason::Drawn) => now >= s.due_at,
            (None, Reason::CardOpened) => true,
            (Some(s), Reason::CardOpened) => now >= s.last_try + CARD_MIN_GAP,
        }
    }

    /// Starts a check when one is due: the validators to ask with, or `None` when not.
    pub(super) fn begin(
        &mut self,
        mri: &str,
        reason: Reason,
        has_photo: bool,
        now: Instant,
    ) -> Option<PictureValidators> {
        if !self.is_due(mri, reason, has_photo, now) {
            return None;
        }
        self.in_flight.insert(mri.to_owned());
        let seen = self.seen.entry(mri.to_owned()).or_insert_with(|| Seen {
            due_at: now,
            last_try: now,
            validators: PictureValidators::default(),
        });
        seen.last_try = now;
        Some(seen.validators.clone())
    }

    /// Notes a check's end.
    pub(super) fn finish(&mut self, mri: &str, outcome: Outcome, now: Instant) {
        self.in_flight.remove(mri);
        let seen = self.seen.entry(mri.to_owned()).or_insert_with(|| Seen {
            due_at: now,
            last_try: now,
            validators: PictureValidators::default(),
        });
        self.stats.n += 1;
        match outcome {
            Outcome::Changed(v) => {
                self.stats.changed += 1;
                seen.validators = v;
                seen.due_at = now + RECHECK_AFTER;
            }
            Outcome::NotModified(v) => {
                self.stats.not_modified += 1;
                seen.validators = v;
                seen.due_at = now + RECHECK_AFTER;
            }
            Outcome::Failed => {
                self.stats.failed += 1;
                seen.due_at = now + RETRY_AFTER_FAILURE;
            }
        }
    }

    /// A picture was just read the ordinary way (first sight): it counts as checked.
    pub(super) fn read_now(&mut self, mri: &str, validators: PictureValidators, now: Instant) {
        self.seen.insert(
            mri.to_owned(),
            Seen {
                due_at: now + RECHECK_AFTER,
                last_try: now,
                validators,
            },
        );
    }

    /// The counts since the last call, which start again from zero.
    pub(super) fn take_stats(&mut self) -> Stats {
        std::mem::take(&mut self.stats)
    }
}

/// Whether the picture that arrived is the one already stored.
pub(super) fn is_same_picture(stored: Option<&[u8]>, arrived: &[u8]) -> bool {
    stored == Some(arrived)
}

/// An MRI for the log: its kind prefix and the last four characters.
pub(super) fn masked(mri: &str) -> String {
    let tail: String = mri
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let head = mri.rsplit_once(':').map_or("", |(h, _)| h);
    format!("{head}:…{tail}")
}

impl Engine {
    /// Starts a check of `mri`'s picture in the background when one is due. Cheap to call on every
    /// draw: a lock and a map lookup when nothing is due.
    pub(super) fn revalidate_avatar(self: &Arc<Self>, mri: &str, reason: Reason, has_photo: bool) {
        if mri.is_empty()
            || self.offline.load(Ordering::Relaxed)
            || tokio::runtime::Handle::try_current().is_err()
        {
            return;
        }
        let known =
            self.avatar_checks
                .lock()
                .unwrap()
                .begin(mri, reason, has_photo, Instant::now());
        let Some(known) = known else { return };
        let e = self.clone();
        let mri = mri.to_owned();
        tokio::spawn(async move { e.check_avatar(mri, known).await });
    }

    /// Asks for the picture (a 304 when `known` still describes it), and replaces the stored and
    /// decoded copies when it differs.
    async fn check_avatar(self: Arc<Self>, mri: String, known: PictureValidators) {
        let name = self
            .store
            .lock()
            .unwrap()
            .user(&mri)
            .ok()
            .flatten()
            .map(|u| u.display_name)
            .unwrap_or_default();
        let outcome = match self
            .client
            .avatar_checked(&self.me, &mri, &name, &known)
            .await
        {
            Ok(AvatarAnswer::NotModified) => Outcome::NotModified(known),
            Ok(AvatarAnswer::Body { bytes, validators }) => {
                if self.take_arrived_avatar(&mri, bytes).await {
                    Outcome::Changed(validators)
                } else {
                    Outcome::NotModified(validators)
                }
            }
            Err(err) => {
                tracing::debug!(%err, mri = %masked(&mri), "picture check failed");
                Outcome::Failed
            }
        };
        self.avatar_checks
            .lock()
            .unwrap()
            .finish(&mri, outcome, Instant::now());
    }

    /// Keeps a picture that arrived when it differs from the stored one. True when it did.
    async fn take_arrived_avatar(self: &Arc<Self>, mri: &str, bytes: Vec<u8>) -> bool {
        let stored = self
            .store
            .lock()
            .unwrap()
            .user(mri)
            .ok()
            .flatten()
            .and_then(|u| u.avatar);
        if mri == self.me {
            // My own photo is stored as the small PNG of `photo::thumbnail_png`.
            let small = super::photo::thumbnail_png(&bytes);
            if is_same_picture(stored.as_deref(), small.as_deref().unwrap_or(&bytes[..])) {
                return false;
            }
            tracing::info!(mri = %masked(mri), "picture changed");
            self.keep_my_avatar(Some(bytes));
            return true;
        }
        if is_same_picture(stored.as_deref(), &bytes) {
            return false;
        }
        if !self.is_photo(mri, &bytes) {
            // They removed theirs: the placeholder came, and `is_photo` showed initials.
            let had_one = stored.is_some();
            if had_one {
                tracing::info!(mri = %masked(mri), "picture removed");
            }
            return had_one;
        }
        // Only the sizes the cache holds are decoded again: a copy that was evicted is decoded
        // from the stored bytes the next time it is drawn.
        let sizes: Vec<u32> = {
            let mut cache = self.avatars.lock().unwrap();
            [AVATAR_LIST_PX, AVATAR_PX]
                .into_iter()
                .filter(|px| cache.get(&*avatar_key(mri, *px)).is_some())
                .collect()
        };
        let for_decode = bytes.clone();
        let decoded = decode_limited(move || {
            sizes
                .into_iter()
                .map(|px| (px, decode_image(&for_decode, px, px)))
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        if decoded.iter().any(|(_, px)| px.is_none()) {
            // Not a picture we can draw: the old one stays.
            return false;
        }
        {
            let mut cache = self.avatars.lock().unwrap();
            for (px, pixels) in &decoded {
                cache.insert_pixels(avatar_key(mri, *px).into_owned(), pixels.clone());
            }
        }
        {
            let st = self.store.lock().unwrap();
            let mut u = st.user(mri).ok().flatten().unwrap_or(UserRow {
                mri: mri.to_owned(),
                display_name: String::new(),
                email: None,
                avatar: None,
                updated_ms: 0,
            });
            u.avatar = Some(bytes.clone());
            let _ = st.upsert_user(&u);
        }
        tracing::info!(mri = %masked(mri), "picture changed");
        // The profile card, if it is open for them, shows the new one at once.
        let big = decode_image(&bytes, AVATAR_PX, AVATAR_PX);
        self.ui.card_photo(mri.to_owned(), big);
        self.mark(|d| {
            d.chats = true;
            d.messages = true;
            d.header = true;
        });
        true
    }

    /// Logs the counts of the checks since the last line, every [`SUMMARY_EVERY`], while the
    /// engine lives. A line is only written when there was something to count.
    pub(super) fn start_avatar_summary(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(SUMMARY_EVERY).await;
                let Some(e) = weak.upgrade() else { return };
                let s = e.avatar_checks.lock().unwrap().take_stats();
                if s.n > 0 {
                    tracing::info!(
                        "pictures revalidated n={} changed={} not_modified={} failed={}",
                        s.n,
                        s.changed,
                        s.not_modified,
                        s.failed
                    );
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(etag: &str) -> PictureValidators {
        PictureValidators {
            etag: Some(etag.into()),
            last_modified: None,
        }
    }

    fn checks() -> (Checks, Instant) {
        let t0 = Instant::now();
        (Checks::new(t0), t0)
    }

    #[test]
    fn nothing_is_checked_while_the_app_is_starting() {
        let (c, t0) = checks();
        assert!(!c.is_due("8:orgid:a", Reason::Drawn, true, t0));
        assert!(!c.is_due(
            "8:orgid:a",
            Reason::Drawn,
            true,
            t0 + START_QUIET - Duration::from_secs(1)
        ));
        assert!(c.is_due("8:orgid:a", Reason::Drawn, true, t0 + START_QUIET));
    }

    #[test]
    fn a_drawn_picture_never_checked_this_run_is_due_once_and_then_every_half_hour() {
        let (mut c, t0) = checks();
        let t = t0 + START_QUIET;
        assert!(c.begin("8:orgid:a", Reason::Drawn, true, t).is_some());
        c.finish("8:orgid:a", Outcome::NotModified(v("1")), t);
        assert!(!c.is_due(
            "8:orgid:a",
            Reason::Drawn,
            true,
            t + RECHECK_AFTER - Duration::from_secs(1)
        ));
        assert!(c.is_due("8:orgid:a", Reason::Drawn, true, t + RECHECK_AFTER));
    }

    #[test]
    fn a_picture_read_just_now_counts_as_checked() {
        let (mut c, t0) = checks();
        let t = t0 + START_QUIET;
        c.read_now("8:orgid:a", v("1"), t);
        assert!(!c.is_due(
            "8:orgid:a",
            Reason::Drawn,
            true,
            t + Duration::from_secs(60)
        ));
        assert!(c.is_due("8:orgid:a", Reason::Drawn, true, t + RECHECK_AFTER));
    }

    #[test]
    fn a_person_without_a_picture_is_checked_only_after_a_check_that_found_none() {
        let (mut c, t0) = checks();
        let t = t0 + START_QUIET;
        // The lookup in progress also shows no picture: its read is the check.
        assert!(!c.is_due("8:orgid:a", Reason::Drawn, false, t));
        c.read_now("8:orgid:a", PictureValidators::default(), t);
        assert!(c.is_due("8:orgid:a", Reason::Drawn, false, t + RECHECK_AFTER));
    }

    #[test]
    fn opening_a_card_checks_at_once_but_not_twice_in_a_row() {
        let (mut c, t0) = checks();
        // Even in the first seconds, and even when the picture was read a minute ago.
        c.read_now("8:orgid:a", v("1"), t0);
        let t = t0 + Duration::from_secs(60);
        assert!(c.begin("8:orgid:a", Reason::CardOpened, true, t).is_some());
        c.finish("8:orgid:a", Outcome::NotModified(v("1")), t);
        assert!(!c.is_due(
            "8:orgid:a",
            Reason::CardOpened,
            true,
            t + Duration::from_secs(5)
        ));
        assert!(c.is_due("8:orgid:a", Reason::CardOpened, true, t + CARD_MIN_GAP));
        // A person never seen is checked as the card opens, with or without a picture.
        assert!(c.is_due("8:orgid:b", Reason::CardOpened, false, t0));
    }

    #[test]
    fn a_check_in_flight_is_not_started_twice() {
        let (mut c, t0) = checks();
        let t = t0 + START_QUIET;
        assert!(c.begin("8:orgid:a", Reason::Drawn, true, t).is_some());
        assert!(c.begin("8:orgid:a", Reason::Drawn, true, t).is_none());
        assert!(c.begin("8:orgid:a", Reason::CardOpened, true, t).is_none());
    }

    #[test]
    fn at_most_four_checks_run_and_the_last_place_is_for_a_card() {
        let (mut c, t0) = checks();
        let t = t0 + START_QUIET;
        for who in ["a", "b", "c"] {
            assert!(c.begin(who, Reason::Drawn, true, t).is_some());
        }
        assert!(
            c.begin("d", Reason::Drawn, true, t).is_none(),
            "the fourth place is a card's"
        );
        assert!(c.begin("d", Reason::CardOpened, true, t).is_some());
        assert!(
            c.begin("e", Reason::CardOpened, true, t).is_none(),
            "four are running"
        );
        // Three run: a drawn person may not take the fourth place, a card may.
        c.finish("a", Outcome::NotModified(v("1")), t);
        assert!(c.begin("e", Reason::Drawn, true, t).is_none());
        c.finish("b", Outcome::NotModified(v("1")), t);
        assert!(
            c.begin("e", Reason::Drawn, true, t).is_some(),
            "a place came free"
        );
    }

    #[test]
    fn a_failed_check_is_tried_again_after_five_minutes_not_on_every_draw() {
        let (mut c, t0) = checks();
        let t = t0 + START_QUIET;
        c.begin("8:orgid:a", Reason::Drawn, true, t);
        c.finish("8:orgid:a", Outcome::Failed, t);
        assert!(!c.is_due(
            "8:orgid:a",
            Reason::Drawn,
            true,
            t + Duration::from_secs(60)
        ));
        assert!(c.is_due("8:orgid:a", Reason::Drawn, true, t + RETRY_AFTER_FAILURE));
    }

    #[test]
    fn the_validators_of_an_answer_go_out_with_the_next_check() {
        let (mut c, t0) = checks();
        let t = t0 + START_QUIET;
        assert_eq!(
            c.begin("8:orgid:a", Reason::Drawn, true, t),
            Some(PictureValidators::default())
        );
        c.finish("8:orgid:a", Outcome::Changed(v("2")), t);
        assert_eq!(
            c.begin("8:orgid:a", Reason::Drawn, true, t + RECHECK_AFTER),
            Some(v("2"))
        );
    }

    #[test]
    fn the_summary_counts_checks_and_starts_over() {
        let (mut c, t0) = checks();
        let t = t0 + START_QUIET;
        for (who, o) in [
            ("a", Outcome::Changed(v("1"))),
            ("b", Outcome::NotModified(v("1"))),
            ("c", Outcome::NotModified(v("1"))),
            ("d", Outcome::Failed),
        ] {
            c.begin(who, Reason::CardOpened, true, t);
            c.finish(who, o, t);
        }
        assert_eq!(
            c.take_stats(),
            Stats {
                n: 4,
                changed: 1,
                not_modified: 2,
                failed: 1
            }
        );
        assert_eq!(c.take_stats(), Stats::default());
    }

    #[test]
    fn the_same_bytes_keep_the_picture_and_new_bytes_replace_it() {
        assert!(is_same_picture(Some(&b"png-1"[..]), b"png-1"));
        assert!(!is_same_picture(Some(&b"png-1"[..]), b"png-2"));
        assert!(!is_same_picture(None, b"png-1"));
    }

    #[test]
    fn an_mri_is_logged_with_only_its_tail() {
        assert_eq!(
            masked("8:orgid:1a2b3c4d-0000-1111-2222-abcdefabcdef"),
            "8:orgid:…cdef"
        );
        assert_eq!(masked("8:live:someone"), "8:live:…eone");
    }
}
