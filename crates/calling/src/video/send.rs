//! What our video encoder is told while it sends, and how it answers.
//!
//! - **Keyframes.** The other side's receiver asks with an RTCP PLI, a FIR or an MS video source
//!   request ([`crate::media`]'s feedback interceptor routes them here by our SSRC), the media
//!   controller with `KeyFrame=1`
//!   (`controlVideoStreaming`), and the session asks itself when a negotiation places our line
//!   (the first keyframe went out before the other side could read it). A keyframe asked for is
//!   the last picture encoded again at once, so a still source (a share of a window nobody
//!   touches) answers too; asks within [`KEYFRAME_GAP`] of a keyframe are one. Without asks a
//!   keyframe goes out every [`KEYFRAME_EVERY`], by the clock rather than by a count of frames
//!   (a still window at 1 frame a second once waited 30 s for one).
//! - **Limits.** `controlVideoStreaming` `max-fs` (the picture is shrunk by a whole factor to fit),
//!   `max-fps` and `max-br`; 0 in any pauses the line until a later control lifts it. A native
//!   viewer's video source request sets the same limits (never a pause); the tighter of the two
//!   holds.
//! - **Bitrate.** The other side's estimate (REMB) caps it, and loss in its receiver reports steps
//!   it down (and back up while the loss stays low). The encoder is reopened for a new bitrate, a
//!   keyframe each time, so changes are few: see [`worth_changing`].
//!
//! UNVERIFIED live: which of these a Teams media server or native peer sends. A native peer's MS
//! video source request (PSFB FMT=15) reaches us only through our patched `rtc-rtcp`
//! (`third_party/rtc-rtcp-0.21.1-patched`): webrtc-rs 0.21 dropped it with the whole RTCP datagram
//! it came in.
//!
//! [`SendLoop`] keeps one sending line's state, without a clock of its own: every step takes
//! `now`, so the tests drive it with one of theirs. [`super::pump`] drives it on the encoder's
//! thread.

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::h264::EncodedFrame;
use super::{I420Frame, VideoRole, box_down, halve};

/// A keyframe goes out at least this often while nobody asks for one.
pub const KEYFRAME_EVERY: Duration = Duration::from_secs(2);
/// Keyframes asked for within this of the last one are answered by the next frame, not by
/// encoding the last one again: a PLI, a FIR and a sender control that come together make one.
pub const KEYFRAME_GAP: Duration = Duration::from_millis(300);
/// A wake that encoded nothing (the encoder skipped the frame) tries again after this.
const RETRY: Duration = Duration::from_millis(100);
/// The lowest bitrate loss or an estimate takes the encoder to.
pub const MIN_BITRATE: u32 = 150_000;
/// Loss (a receiver report's fraction, of 256) from which the bitrate steps down: about 10%.
const LOSS_HIGH: u8 = 26;
/// Loss up to which it steps back up: about 2%.
const LOSS_LOW: u8 = 5;
const STEP_DOWN: f64 = 0.85;
const STEP_UP: f64 = 1.08;
/// The lowest share of the source's bitrate loss alone takes it to.
const MIN_SCALE: f64 = 0.2;
/// How often at most loss steps the bitrate down, and up.
const LOSS_DOWN_EVERY: Duration = Duration::from_secs(1);
const LOSS_UP_EVERY: Duration = Duration::from_secs(2);
/// How often at most the encoder is reopened for a lower bitrate, and for a higher one.
const CHANGE_DOWN_EVERY: Duration = Duration::from_secs(2);
const CHANGE_UP_EVERY: Duration = Duration::from_secs(10);
/// A higher bitrate is only worth a keyframe when it is this much higher (or the source's own).
const CHANGE_UP_BY: f64 = 1.15;

/// Why a keyframe is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyframeReason {
    /// An RTCP picture loss indication from the other side's receiver.
    Pli,
    /// An RTCP full intra request.
    Fir,
    /// The key frame flag of an MS video source request (PSFB FMT=15, [MS-RTP] §2.2.12.2).
    SourceRequest,
    /// `KeyFrame=1` in a `controlVideoStreaming` sender control.
    Control,
    /// A negotiation placed our line (an answer or a re-offer applied).
    Negotiated,
    /// The media connected.
    Connected,
}

impl KeyframeReason {
    /// Whether the other side asked (counted as asked of our video), not the session itself.
    pub fn from_receiver(self) -> bool {
        matches!(
            self,
            KeyframeReason::Pli
                | KeyframeReason::Fir
                | KeyframeReason::SourceRequest
                | KeyframeReason::Control
        )
    }
}

/// What the media controller allows one of our video lines (`controlVideoStreaming`
/// `fmtParams`). `None` is no limit; 0 in any pauses the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SendLimits {
    /// The largest picture, in 16x16 macroblocks (`max-fs`).
    pub max_fs: Option<u32>,
    /// Frames a second, in hundredths as on the wire (`max-fps=1500` is 15).
    pub max_fps: Option<u32>,
    /// Bit/s (`max-br` is in units of 1200 bit/s).
    pub max_bitrate: Option<u32>,
}

impl SendLimits {
    /// Nothing may be sent.
    pub fn paused(&self) -> bool {
        [self.max_fs, self.max_fps, self.max_bitrate].contains(&Some(0))
    }

    pub fn is_empty(&self) -> bool {
        *self == SendLimits::default()
    }

    /// Each limit the tighter of `self`'s and `other`'s.
    pub fn within(self, other: SendLimits) -> SendLimits {
        let min = |a: Option<u32>, b: Option<u32>| match (a, b) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        SendLimits {
            max_fs: min(self.max_fs, other.max_fs),
            max_fps: min(self.max_fps, other.max_fps),
            max_bitrate: min(self.max_bitrate, other.max_bitrate),
        }
    }
}

/// What reaches a sending line's encoder from outside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SenderRequest {
    Keyframe(KeyframeReason),
    /// The media controller's limits for the source `source_id` (`None`: not named); `alone`
    /// when the control was the only one in its callback, so it can only be for this line.
    Limits {
        source_id: Option<u64>,
        alone: bool,
        limits: SendLimits,
    },
    /// The limits a viewer's MS video source request puts on our line (never 0: no pause).
    Requested(SendLimits),
    /// The other side's estimate of what it can receive (REMB), bit/s.
    Estimate(u32),
    /// The loss the other side's receiver reports (a fraction of 256).
    Loss(u8),
}

/// What a [`SendLoop`] needs of an encoder: [`super::h264::H264Encoder`], or a test's.
pub trait Encode {
    /// One picture in, its access unit out; `None` when the encoder skipped it.
    fn encode(&mut self, frame: &I420Frame) -> crate::Result<Option<EncodedFrame>>;
    /// The next picture encoded is a keyframe.
    fn request_keyframe(&mut self);
    /// The bitrate the source asks for (a camera's at its current tier): the most it sends.
    fn base_bitrate(&self) -> u32;
    /// Encode at no more than `bps`; `None` is the source's own bitrate again.
    fn cap_bitrate(&mut self, bps: Option<u32>);
}

/// One encoded picture on its way to the sender.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Encoded {
    pub data: Vec<u8>,
    /// From the previous access unit sent to this one: the RTP clock advances by it.
    pub duration: Duration,
    pub width: usize,
    pub height: usize,
    pub keyframe: bool,
}

/// The smallest whole factor that brings a `width` x `height` picture within `max_fs` 16x16
/// macroblocks (1: it fits as it is), as [`shrink`] makes it.
pub fn shrink_factor(width: usize, height: usize, max_fs: u32) -> usize {
    let macroblocks = |f: usize| {
        let (w, h) = (((width / f) & !1).max(2), ((height / f) & !1).max(2));
        (w.div_ceil(16) * h.div_ceil(16)) as u64
    };
    (1..=16)
        .find(|&f| macroblocks(f) <= u64::from(max_fs.max(1)))
        .unwrap_or(16)
}

/// `frame` shrunk by `factor` in each dimension, every block averaged.
pub fn shrink(frame: &I420Frame, factor: usize) -> Cow<'_, I420Frame> {
    match factor {
        0 | 1 => Cow::Borrowed(frame),
        2 => Cow::Owned(halve(frame)),
        f => Cow::Owned(box_down(frame, f)),
    }
}

/// When a keyframe went out last, and whether one was asked for since.
#[derive(Debug, Default)]
struct KeyframeClock {
    last: Option<Instant>,
    asked: bool,
}

impl KeyframeClock {
    /// The next picture must be a keyframe: one was asked for, or [`KEYFRAME_EVERY`] passed.
    fn due(&self, now: Instant) -> bool {
        self.asked
            || self
                .last
                .is_none_or(|t| now.saturating_duration_since(t) >= KEYFRAME_EVERY)
    }

    /// An ask may encode the last picture again now: no keyframe within [`KEYFRAME_GAP`].
    fn may_repeat(&self, now: Instant) -> bool {
        self.last
            .is_none_or(|t| now.saturating_duration_since(t) >= KEYFRAME_GAP)
    }

    fn sent(&mut self, now: Instant) {
        self.last = Some(now);
        self.asked = false;
    }
}

/// The bitrate a line may use, from the limit the media controller set, the other side's
/// estimate and the loss it reports.
#[derive(Debug)]
pub struct RateControl {
    limit: Option<u32>,
    estimate: Option<u32>,
    /// What loss left of the source's bitrate (1: all of it).
    scale: f64,
    stepped: Option<Instant>,
}

impl Default for RateControl {
    fn default() -> Self {
        RateControl {
            limit: None,
            estimate: None,
            scale: 1.0,
            stepped: None,
        }
    }
}

impl RateControl {
    pub fn limit(&mut self, bps: Option<u32>) {
        self.limit = bps;
    }

    pub fn estimate(&mut self, bps: u32) {
        self.estimate = Some(bps);
    }

    /// A receiver report's `fraction` lost (of 256): down a step when it is high, up one while
    /// it is low, each at most so often.
    pub fn loss(&mut self, fraction: u8, now: Instant) {
        let since = |every: Duration| {
            self.stepped
                .is_none_or(|t| now.saturating_duration_since(t) >= every)
        };
        if fraction >= LOSS_HIGH && since(LOSS_DOWN_EVERY) {
            self.scale = (self.scale * STEP_DOWN).max(MIN_SCALE);
            self.stepped = Some(now);
        } else if fraction <= LOSS_LOW && self.scale < 1.0 && since(LOSS_UP_EVERY) {
            self.scale = (self.scale * STEP_UP).min(1.0);
            self.stepped = Some(now);
        }
    }

    /// The bitrate for a source that asks for `base`: never more than it, nor than the limit or
    /// the estimate, never under [`MIN_BITRATE`] (or `base`, when that is lower).
    pub fn target(&self, base: u32) -> u32 {
        let mut target = (f64::from(base) * self.scale) as u32;
        for cap in [self.limit, self.estimate].into_iter().flatten() {
            target = target.min(cap);
        }
        target.max(MIN_BITRATE.min(base)).min(base)
    }
}

/// Whether to reopen the encoder at `target` while it runs at `current` (the source asks for
/// `base`), its last change `since` ago (`None`: never): a lower bitrate at most every
/// [`CHANGE_DOWN_EVERY`], a higher one at most every [`CHANGE_UP_EVERY`] and only when it is
/// [`CHANGE_UP_BY`] higher or the source's own.
pub fn worth_changing(current: u32, target: u32, base: u32, since: Option<Duration>) -> bool {
    let since = since.unwrap_or(Duration::MAX);
    if target < current {
        since >= CHANGE_DOWN_EVERY
    } else if target > current {
        let enough = f64::from(target) >= f64::from(current) * CHANGE_UP_BY || target == base;
        enough && since >= CHANGE_UP_EVERY
    } else {
        false
    }
}

/// One sending line's encoder and what it was told; see the module docs.
pub struct SendLoop<E> {
    encoder: E,
    role: VideoRole,
    /// Our line's `x-source-streamid` once a negotiation named it (0: not known).
    source_id: Arc<AtomicU64>,
    /// The latest picture, encoded or not: what an ask re-encodes while the source is still.
    last_frame: Option<I420Frame>,
    /// When the latest access unit went out (at first, when the loop started): the next one
    /// lasts from then, so the time of pictures the encoder skipped is not lost.
    last_sent: Instant,
    sent_any: bool,
    keyframes: KeyframeClock,
    /// The limits in force: [`Self::controlled`] within [`Self::requested`].
    limits: SendLimits,
    /// The media controller's (`controlVideoStreaming`).
    controlled: SendLimits,
    /// The latest video source request's.
    requested: SendLimits,
    rate: RateControl,
    /// The bitrate cap the encoder runs with, and when it was set.
    cap: Option<u32>,
    capped_at: Option<Instant>,
    /// No wake before this (the last one encoded nothing).
    retry_at: Option<Instant>,
    /// Pictures the encoder refused, in a row.
    unencoded: u64,
}

impl<E: Encode> SendLoop<E> {
    pub fn new(encoder: E, role: VideoRole, source_id: Arc<AtomicU64>, now: Instant) -> Self {
        SendLoop {
            encoder,
            role,
            source_id,
            last_frame: None,
            last_sent: now,
            sent_any: false,
            keyframes: KeyframeClock::default(),
            limits: SendLimits::default(),
            controlled: SendLimits::default(),
            requested: SendLimits::default(),
            rate: RateControl::default(),
            cap: None,
            capped_at: None,
            retry_at: None,
            unencoded: 0,
        }
    }

    pub fn encoder(&self) -> &E {
        &self.encoder
    }

    fn paused(&self) -> bool {
        self.limits.paused()
    }

    /// A new picture from the source, encoded unless the line is paused or `max-fps` says it is
    /// too soon (it is kept for the next ask either way).
    pub fn frame(&mut self, frame: I420Frame, now: Instant) -> Option<Encoded> {
        self.last_frame = Some(frame);
        if self.paused() || !self.rate_allows(now) {
            return None;
        }
        self.encode_last(now)
    }

    /// `max-fps` lets a picture go `now` (a tenth of slack, as the camera's tiers have).
    fn rate_allows(&self, now: Instant) -> bool {
        match self.limits.max_fps {
            Some(hundredths) if hundredths > 0 && self.sent_any => {
                let interval = Duration::from_secs_f64(100.0 / f64::from(hundredths));
                now.saturating_duration_since(self.last_sent) >= interval.mul_f64(0.9)
            }
            _ => true,
        }
    }

    /// What came from outside; an access unit when it made one go out at once.
    pub fn request(&mut self, request: SenderRequest, now: Instant) -> Option<Encoded> {
        match request {
            SenderRequest::Keyframe(reason) => {
                if reason.from_receiver() {
                    let asked = crate::diag::keyframe_asked(self.role);
                    if asked.is_power_of_two() || asked.is_multiple_of(50) {
                        tracing::info!(role = ?self.role, ?reason, asked, "keyframe asked of our video");
                    } else {
                        tracing::debug!(role = ?self.role, ?reason, asked, "keyframe asked of our video");
                    }
                } else {
                    tracing::debug!(role = ?self.role, ?reason, "keyframe for our video");
                }
                self.keyframes.asked = true;
                if self.paused() || !self.keyframes.may_repeat(now) {
                    // The next frame, or the wake after the gap, carries it.
                    return None;
                }
                self.encode_last(now)
            }
            SenderRequest::Limits {
                source_id,
                alone,
                limits,
            } => {
                if !self.is_for_us(source_id, alone) {
                    return None;
                }
                self.controlled = limits;
                self.set_limits(self.controlled.within(self.requested), now)
            }
            SenderRequest::Requested(limits) => {
                self.requested = limits;
                self.set_limits(self.controlled.within(self.requested), now)
            }
            SenderRequest::Estimate(bps) => {
                self.rate.estimate(bps);
                self.follow_rate(now);
                None
            }
            SenderRequest::Loss(fraction) => {
                self.rate.loss(fraction, now);
                self.follow_rate(now);
                None
            }
        }
    }

    /// Whether a control for `source_id` is ours: it names our line's source, or (our source
    /// not known, or it names none) it was alone in its callback.
    fn is_for_us(&self, source_id: Option<u64>, alone: bool) -> bool {
        match (self.source_id.load(Ordering::Relaxed), source_id) {
            (0, _) | (_, None) => alone,
            (ours, Some(id)) => ours == id,
        }
    }

    fn set_limits(&mut self, limits: SendLimits, now: Instant) -> Option<Encoded> {
        if limits == self.limits {
            return None;
        }
        let was_paused = self.paused();
        self.limits = limits;
        tracing::info!(
            role = ?self.role,
            max_fs = ?limits.max_fs,
            max_fps = ?limits.max_fps,
            max_bitrate = ?limits.max_bitrate,
            paused = limits.paused(),
            controlled = !self.controlled.is_empty(),
            requested = !self.requested.is_empty(),
            "limits on our video"
        );
        self.rate.limit(limits.max_bitrate.filter(|b| *b > 0));
        self.follow_rate(now);
        if was_paused && !self.paused() {
            self.keyframes.asked = true;
            return self.encode_last(now);
        }
        None
    }

    /// When the loop should [`Self::wake`] if nothing comes: the gap after a keyframe when one
    /// waits, or [`KEYFRAME_EVERY`] after the last access unit (a still source). `None` while
    /// paused or before any picture.
    pub fn wake_at(&self) -> Option<Instant> {
        if self.paused() || self.last_frame.is_none() {
            return None;
        }
        let at = if self.keyframes.asked {
            self.keyframes
                .last
                .map_or(self.last_sent, |t| t + KEYFRAME_GAP)
        } else {
            self.last_sent + KEYFRAME_EVERY
        };
        Some(self.retry_at.map_or(at, |r| at.max(r)))
    }

    /// Nothing came by [`Self::wake_at`]: the last picture again, as a keyframe.
    pub fn wake(&mut self, now: Instant) -> Option<Encoded> {
        if self.wake_at().is_none_or(|at| at > now) {
            return None;
        }
        self.retry_at = Some(now + RETRY);
        self.keyframes.asked = true;
        self.encode_last(now)
    }

    /// Follows the bitrate the limit, the estimate and the loss allow, when worth a new encoder.
    fn follow_rate(&mut self, now: Instant) {
        let base = self.encoder.base_bitrate();
        let target = self.rate.target(base);
        let current = self.cap.map_or(base, |c| c.min(base));
        let since = self.capped_at.map(|t| now.saturating_duration_since(t));
        if !worth_changing(current, target, base, since) {
            return;
        }
        let cap = (target < base).then_some(target);
        tracing::info!(role = ?self.role, from = current, to = target, "video bitrate changed");
        self.encoder.cap_bitrate(cap);
        self.cap = cap;
        self.capped_at = Some(now);
    }

    /// Encodes the latest picture (within `max-fs`), a keyframe when one is due.
    fn encode_last(&mut self, now: Instant) -> Option<Encoded> {
        self.follow_rate(now);
        let frame = self.last_frame.as_ref()?;
        let factor = self
            .limits
            .max_fs
            .map_or(1, |fs| shrink_factor(frame.width, frame.height, fs));
        let frame = shrink(frame, factor);
        if self.keyframes.due(now) {
            self.encoder.request_keyframe();
        }
        let (width, height) = (frame.width, frame.height);
        let encoded = match self.encoder.encode(&frame) {
            Ok(e) => e,
            Err(e) => {
                self.unencoded += 1;
                if self.unencoded.is_power_of_two() {
                    tracing::warn!(%e, role = ?self.role, unencoded = self.unencoded, "video frame not encoded");
                }
                return None;
            }
        };
        if self.unencoded > 0 {
            tracing::info!(role = ?self.role, unencoded = self.unencoded, "video frames encoded again");
            self.unencoded = 0;
        }
        let e = encoded?;
        if e.keyframe {
            self.keyframes.sent(now);
        }
        // Never 0: two access units with one timestamp are one picture to the receiver.
        let duration = now
            .saturating_duration_since(self.last_sent)
            .max(Duration::from_millis(1));
        self.last_sent = now;
        self.sent_any = true;
        Some(Encoded {
            data: e.data,
            duration,
            width,
            height,
            keyframe: e.keyframe,
        })
    }
}

#[cfg(feature = "screen-share")]
impl Encode for super::h264::H264Encoder {
    fn encode(&mut self, frame: &I420Frame) -> crate::Result<Option<EncodedFrame>> {
        super::h264::H264Encoder::encode(self, frame)
    }

    fn request_keyframe(&mut self) {
        super::h264::H264Encoder::request_keyframe(self);
    }

    fn base_bitrate(&self) -> u32 {
        super::h264::H264Encoder::base_bitrate(self)
    }

    fn cap_bitrate(&mut self, bps: Option<u32>) {
        super::h264::H264Encoder::cap_bitrate(self, bps);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An encoder that makes a keyframe when asked (and its first picture), skips every
    /// `skip`th picture, and keeps what it was given.
    #[derive(Default)]
    struct Fake {
        asked: bool,
        skip: Option<usize>,
        pictures: usize,
        sizes: Vec<(usize, usize)>,
        caps: Vec<Option<u32>>,
    }

    impl Encode for Fake {
        fn encode(&mut self, frame: &I420Frame) -> crate::Result<Option<EncodedFrame>> {
            self.pictures += 1;
            self.sizes.push((frame.width, frame.height));
            if self.skip.is_some_and(|n| self.pictures.is_multiple_of(n)) {
                return Ok(None);
            }
            let keyframe = std::mem::take(&mut self.asked) || self.pictures == 1;
            Ok(Some(EncodedFrame {
                data: vec![u8::from(keyframe)],
                keyframe,
            }))
        }

        fn request_keyframe(&mut self) {
            self.asked = true;
        }

        fn base_bitrate(&self) -> u32 {
            1_500_000
        }

        fn cap_bitrate(&mut self, bps: Option<u32>) {
            self.caps.push(bps);
        }
    }

    fn picture(w: usize, h: usize) -> I420Frame {
        I420Frame::new(w, h, vec![100; I420Frame::len_for(w, h)]).unwrap()
    }

    fn small() -> I420Frame {
        picture(32, 32)
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn send_loop(fake: Fake, t0: Instant) -> SendLoop<Fake> {
        SendLoop::new(fake, VideoRole::ApplicationSharing, Arc::default(), t0)
    }

    fn limits(limits: SendLimits) -> SenderRequest {
        SenderRequest::Limits {
            source_id: None,
            alone: true,
            limits,
        }
    }

    /// Camera audit #1: a picture the encoder skipped still took its time, so the RTP clock runs
    /// at the wall clock's pace, not slow.
    #[test]
    fn the_time_of_skipped_pictures_counts_in_the_next_ones_duration() {
        let t0 = Instant::now();
        let mut s = send_loop(
            Fake {
                skip: Some(2),
                ..Fake::default()
            },
            t0,
        );
        let mut durations = Vec::new();
        for i in 1..=8u64 {
            if let Some(e) = s.frame(small(), t0 + ms(33 * i)) {
                durations.push(e.duration);
            }
        }
        assert_eq!(durations.len(), 4, "every other picture skipped");
        assert_eq!(durations[0], ms(33));
        assert!(durations[1..].iter().all(|d| *d == ms(66)), "{durations:?}");
        let total: Duration = durations.iter().sum();
        assert_eq!(total, ms(33 * 7), "the clock reached the last picture sent");
    }

    /// Share audit #1 (c): a source at 1 frame a second gets a keyframe every 2 s, not every 30
    /// frames.
    #[test]
    fn keyframes_follow_the_clock_not_a_count_of_frames() {
        let t0 = Instant::now();
        let mut s = send_loop(Fake::default(), t0);
        let keyframes: Vec<u64> = (0..7u64)
            .filter_map(|sec| {
                let e = s.frame(small(), t0 + Duration::from_secs(sec))?;
                e.keyframe.then_some(sec)
            })
            .collect();
        assert_eq!(keyframes, [0, 2, 4, 6]);
    }

    /// Share audit #1 (c): a keyframe asked for while the source sends nothing new goes out at
    /// once, as the last picture again; asks that come together make one.
    #[test]
    fn an_ask_while_the_source_is_still_encodes_the_last_picture_again() {
        let t0 = Instant::now();
        let mut s = send_loop(Fake::default(), t0);
        assert!(
            s.request(SenderRequest::Keyframe(KeyframeReason::Pli), t0)
                .is_none(),
            "no picture yet"
        );
        assert!(s.frame(small(), t0).unwrap().keyframe);
        let pli = SenderRequest::Keyframe(KeyframeReason::Pli);
        let fir = SenderRequest::Keyframe(KeyframeReason::Fir);
        let again = s.request(pli, t0 + ms(500)).expect("at once");
        assert!(again.keyframe);
        assert_eq!(again.duration, ms(500));
        assert!(
            s.request(fir, t0 + ms(510)).is_none(),
            "within the gap: one keyframe"
        );
        // The wake after the gap answers the one that waited.
        assert_eq!(s.wake_at(), Some(t0 + ms(500) + KEYFRAME_GAP));
        assert!(s.wake(t0 + ms(700)).is_none(), "not yet");
        assert!(s.wake(t0 + ms(800)).unwrap().keyframe);
        assert_eq!(s.encoder().pictures, 3);
    }

    /// A source that sends nothing for [`KEYFRAME_EVERY`] sends its last picture again as a
    /// keyframe; a wake that encodes nothing does not spin.
    #[test]
    fn a_still_source_repeats_its_picture_as_a_keyframe() {
        let t0 = Instant::now();
        let mut s = send_loop(Fake::default(), t0);
        assert_eq!(s.wake_at(), None, "nothing to repeat");
        s.frame(small(), t0).unwrap();
        assert_eq!(s.wake_at(), Some(t0 + KEYFRAME_EVERY));
        assert!(s.wake(t0 + KEYFRAME_EVERY).unwrap().keyframe);
        assert_eq!(s.wake_at(), Some(t0 + KEYFRAME_EVERY * 2));

        let mut s = send_loop(
            Fake {
                skip: Some(1),
                ..Fake::default()
            },
            t0,
        );
        s.frame(small(), t0);
        let at = s.wake_at().unwrap();
        assert!(s.wake(at).is_none());
        assert!(s.wake_at().unwrap() >= at + RETRY, "tried again later");
    }

    /// Camera audit #2 / share audit #4: `max-fs`, `max-fps` and `max-br` reach the encoder; 0
    /// pauses until a later control lifts it, which sends a keyframe at once.
    #[test]
    fn the_media_controllers_limits_reach_the_encoder() {
        let t0 = Instant::now();
        let mut s = send_loop(Fake::default(), t0);
        s.request(
            limits(SendLimits {
                max_fs: Some(920),
                max_fps: Some(500),
                max_bitrate: Some(600_000),
            }),
            t0,
        );
        assert_eq!(s.encoder().caps, [Some(600_000)]);
        let sent: Vec<Encoded> = (0..30u64)
            .filter_map(|i| s.frame(picture(1280, 720), t0 + ms(33 * i)))
            .collect();
        assert_eq!(sent.len(), 5, "5 frames a second of 30");
        assert_eq!(
            (sent[0].width, sent[0].height),
            (640, 360),
            "920 macroblocks"
        );

        let paused = SendLimits {
            max_fs: Some(0),
            ..SendLimits::default()
        };
        s.request(limits(paused), t0 + ms(1000));
        assert!(s.frame(small(), t0 + ms(2000)).is_none(), "paused");
        assert_eq!(s.wake_at(), None);
        // Lifted 11 s after the cap: a higher bitrate is worth a new encoder by then.
        let resumed = s
            .request(limits(SendLimits::default()), t0 + ms(11_000))
            .expect("resumes at once");
        assert!(resumed.keyframe);
        assert_eq!(s.encoder().caps.last(), Some(&None), "no cap any more");
    }

    /// A native viewer's video source request limits our video as the media controller does,
    /// and the tighter of the two holds; a request never lifts the controller's pause.
    #[test]
    fn a_source_requests_limits_hold_within_the_controllers() {
        let t0 = Instant::now();
        let mut s = send_loop(Fake::default(), t0);
        let requested = SendLimits {
            max_fs: Some(920),
            max_fps: Some(1500),
            max_bitrate: Some(600_000),
        };
        s.request(SenderRequest::Requested(requested), t0);
        assert_eq!(s.encoder().caps, [Some(600_000)]);
        let sent = s.frame(picture(1280, 720), t0).unwrap();
        assert_eq!((sent.width, sent.height), (640, 360), "920 macroblocks");

        s.request(
            limits(SendLimits {
                max_bitrate: Some(300_000),
                ..SendLimits::default()
            }),
            t0 + ms(3000),
        );
        assert_eq!(s.encoder().caps.last(), Some(&Some(300_000)), "the tighter");
        let sent = s.frame(picture(1280, 720), t0 + ms(3100)).unwrap();
        assert_eq!(sent.width, 640, "the request's size still holds");

        let paused = SendLimits {
            max_fs: Some(0),
            ..SendLimits::default()
        };
        s.request(limits(paused), t0 + ms(4000));
        s.request(SenderRequest::Requested(requested), t0 + ms(4100));
        assert!(s.frame(small(), t0 + ms(5000)).is_none(), "still paused");
    }

    #[test]
    fn limits_named_for_another_source_are_not_ours() {
        let t0 = Instant::now();
        let id = Arc::new(AtomicU64::new(0));
        let mut s = SendLoop::new(Fake::default(), VideoRole::MainVideo, Arc::clone(&id), t0);
        let capped = |source_id, alone| SenderRequest::Limits {
            source_id,
            alone,
            limits: SendLimits {
                max_bitrate: Some(300_000),
                ..SendLimits::default()
            },
        };
        s.request(capped(Some(9), false), t0);
        assert!(s.encoder().caps.is_empty(), "ours not known, not alone");
        id.store(7, Ordering::Relaxed);
        s.request(capped(Some(9), true), t0);
        assert!(s.encoder().caps.is_empty(), "another source's");
        s.request(capped(Some(7), false), t0);
        assert_eq!(s.encoder().caps, [Some(300_000)]);
    }

    #[test]
    fn loss_steps_the_bitrate_down_and_back_up() {
        let t0 = Instant::now();
        let mut r = RateControl::default();
        let base = 1_500_000;
        let mut at = t0;
        for _ in 0..3 {
            r.loss(60, at);
            at += Duration::from_secs(1);
        }
        let down = r.target(base);
        assert!(down < base * 7 / 10, "{down}");
        r.loss(60, at - ms(500));
        assert_eq!(r.target(base), down, "not twice in a second");
        for _ in 0..40 {
            at += Duration::from_secs(2);
            r.loss(0, at);
        }
        assert_eq!(r.target(base), base, "back to the source's own");
        for _ in 0..100 {
            at += Duration::from_secs(1);
            r.loss(255, at);
        }
        assert_eq!(r.target(base), (base as f64 * MIN_SCALE) as u32);
        r.estimate(100_000);
        assert_eq!(r.target(base), MIN_BITRATE, "never under the floor");
    }

    #[test]
    fn the_other_sides_estimate_caps_the_encoder() {
        let t0 = Instant::now();
        let mut s = send_loop(Fake::default(), t0);
        s.request(SenderRequest::Estimate(400_000), t0);
        assert_eq!(s.encoder().caps, [Some(400_000)]);
        // Higher again: worth it only after a while.
        s.request(
            SenderRequest::Estimate(5_000_000),
            t0 + Duration::from_secs(1),
        );
        assert_eq!(s.encoder().caps.len(), 1);
        s.request(
            SenderRequest::Estimate(5_000_000),
            t0 + Duration::from_secs(11),
        );
        assert_eq!(s.encoder().caps.last(), Some(&None));
    }

    #[test]
    fn a_new_encoder_is_worth_it_only_for_a_real_change() {
        let s = |n| Some(Duration::from_secs(n));
        assert!(worth_changing(1_500_000, 1_000_000, 1_500_000, None));
        assert!(!worth_changing(1_500_000, 1_000_000, 1_500_000, s(1)));
        assert!(worth_changing(1_500_000, 1_000_000, 1_500_000, s(2)));
        assert!(!worth_changing(1_000_000, 1_100_000, 1_500_000, s(60)));
        assert!(worth_changing(1_000_000, 1_200_000, 1_500_000, s(10)));
        assert!(!worth_changing(1_000_000, 1_200_000, 1_500_000, s(5)));
        assert!(worth_changing(1_400_000, 1_500_000, 1_500_000, s(10)));
        assert!(!worth_changing(1_500_000, 1_500_000, 1_500_000, None));
    }

    #[test]
    fn a_picture_shrinks_by_the_smallest_factor_that_fits_max_fs() {
        assert_eq!(shrink_factor(1280, 720, 3600), 1);
        assert_eq!(shrink_factor(1920, 1080, 3600), 2);
        assert_eq!(shrink_factor(1280, 720, 920), 2);
        assert_eq!(shrink_factor(1280, 720, 240), 4);
        assert_eq!(shrink_factor(1280, 720, 1), 16);
        let p = picture(1280, 720);
        assert_eq!(shrink(&p, 3).width, 426);
        assert!(matches!(shrink(&p, 1), Cow::Borrowed(_)));
    }

    #[test]
    fn any_zero_limit_pauses() {
        assert!(!SendLimits::default().paused());
        for l in [
            SendLimits {
                max_fs: Some(0),
                ..SendLimits::default()
            },
            SendLimits {
                max_fps: Some(0),
                ..SendLimits::default()
            },
            SendLimits {
                max_bitrate: Some(0),
                ..SendLimits::default()
            },
        ] {
            assert!(l.paused(), "{l:?}");
        }
    }
}
