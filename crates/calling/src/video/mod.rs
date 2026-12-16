//! Video we send: frames from any source, encoded to H.264, sent on one m-line of the call.
//!
//! The path is the same for every source, so the camera can reuse it: a source produces
//! [`I420Frame`]s (the screen, [`screencast`]), [`h264::H264Encoder`] turns them
//! into Annex-B access units, and [`crate::media::VideoSender`] packetizes those onto the
//! sending line of a [`VideoRole`]. [`pump`] wires the three together.
//!
//! The camera ([`camera`]) feeds the same path on the `main-video` line, and [`receive`] turns
//! the other side's H.264 RTP back into pictures; [`i420_to_rgb`] makes either one drawable.
//!
//! Teams tells the lines apart by `a=label` only (rusty-teams `sdp.rs`, mautrix-teams
//! `teamsmedia/sdp.go`): `main-video` for the camera (and the gallery), `applicationsharing-video`
//! for a screen share. See `docs/protocol-calls.md` (Screen sharing).

#[cfg(feature = "camera")]
pub mod camera;
// The Windows screen capture's scaler and its decisions (which windows to list, the order of
// the capture methods, black pictures, the frame rate); built for the tests everywhere.
#[cfg(all(feature = "screen-share", any(windows, test)))]
mod bgra;
#[cfg(feature = "screen-share")]
pub mod control_overlay;
#[cfg(feature = "effects")]
pub mod effects;
#[cfg(all(feature = "screen-share", windows))]
mod gdi;
#[cfg(feature = "screen-share")]
mod gst;
pub mod h264;
#[cfg(feature = "screen-share")]
pub mod portal;
pub mod receive;
#[cfg(feature = "screen-share")]
pub mod remote_input;
#[cfg(feature = "screen-share")]
pub mod screencast;
pub mod send;
#[cfg(all(feature = "screen-share", any(windows, test)))]
mod share_rules;
#[cfg(all(feature = "screen-share", windows))]
mod wgc;
#[cfg(all(feature = "screen-share", windows))]
mod win_capture;
#[cfg(all(feature = "screen-share", windows))]
mod win_picker;
#[cfg(all(feature = "screen-share", windows))]
mod win_sources;

use crate::{Error, Modality, Result};

/// What a video line carries, as Teams labels it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VideoRole {
    /// The camera: `a=label:main-video`.
    MainVideo,
    /// A screen share: `a=label:applicationsharing-video`.
    ApplicationSharing,
}

impl VideoRole {
    /// The line's `a=label`.
    pub fn label(self) -> &'static str {
        match self {
            VideoRole::MainVideo => "main-video",
            VideoRole::ApplicationSharing => "applicationsharing-video",
        }
    }

    pub fn from_label(label: &str) -> Option<VideoRole> {
        [VideoRole::MainVideo, VideoRole::ApplicationSharing]
            .into_iter()
            .find(|r| r.label() == label)
    }

    /// The `callModalities` entry a renegotiation names while this line sends.
    pub fn modality(self) -> Modality {
        match self {
            VideoRole::MainVideo => Modality::Video,
            VideoRole::ApplicationSharing => Modality::ScreenSharing,
        }
    }

    /// The direction the web client tells the media server for this line while it sends:
    /// `sendrecv` for the camera, `sendonly` for a share (mautrix-teams openapi
    /// `/updateMediaDescriptions`).
    pub fn sending_direction(self) -> &'static str {
        match self {
            VideoRole::MainVideo => "sendrecv",
            VideoRole::ApplicationSharing => "sendonly",
        }
    }

    /// The `negotiationTag` suffix after `<participantId>;`: `ss_1` once a share starts, `v_2`
    /// for the camera on and `v_1` for it off (mautrix-teams openapi).
    pub fn negotiation_suffix(self, sending: bool) -> &'static str {
        match (self, sending) {
            (VideoRole::ApplicationSharing, _) => "ss_1",
            (VideoRole::MainVideo, true) => "v_2",
            (VideoRole::MainVideo, false) => "v_1",
        }
    }
}

/// One raw picture: planar YUV 4:2:0 (I420), tightly packed, even width and height.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct I420Frame {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl I420Frame {
    /// Bytes of one `width` x `height` I420 picture.
    pub fn len_for(width: usize, height: usize) -> usize {
        width * height * 3 / 2
    }

    pub fn new(width: usize, height: usize, data: Vec<u8>) -> Result<Self> {
        if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
            return Err(Error::Media(format!(
                "I420 needs an even, non-zero size, not {width}x{height}"
            )));
        }
        if data.len() != Self::len_for(width, height) {
            return Err(Error::Media(format!(
                "a {width}x{height} I420 frame is {} bytes, not {}",
                Self::len_for(width, height),
                data.len()
            )));
        }
        Ok(I420Frame {
            width,
            height,
            data,
        })
    }

    /// The Y, U and V planes.
    pub fn planes(&self) -> (&[u8], &[u8], &[u8]) {
        let y = self.width * self.height;
        let c = y / 4;
        (
            &self.data[..y],
            &self.data[y..y + c],
            &self.data[y + c..y + 2 * c],
        )
    }

    /// The Y, U and V planes, to change in place.
    pub fn planes_mut(&mut self) -> (&mut [u8], &mut [u8], &mut [u8]) {
        let y = self.width * self.height;
        let c = y / 4;
        let (luma, chroma) = self.data.split_at_mut(y);
        let (u, v) = chroma.split_at_mut(c);
        (luma, u, &mut v[..c])
    }
}

/// One picture to draw: packed 8-bit RGB, `width * height * 3` bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbFrame {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

/// `frame` as RGB (BT.601, limited range, as cameras and OpenH264 write it), keeping every
/// `step`th pixel of every `step`th row (a self-view tile needs no more), mirrored left to right
/// when `mirror` (a self-view shows us as a mirror does).
pub fn i420_to_rgb(frame: &I420Frame, step: usize, mirror: bool) -> RgbFrame {
    let step = step.max(1);
    let (w, h) = ((frame.width / step).max(1), (frame.height / step).max(1));
    let (y, u, v) = frame.planes();
    let chroma_w = frame.width / 2;
    let clamp = |x: i32| x.clamp(0, 255) as u8;
    let mut data = Vec::with_capacity(w * h * 3);
    for row in 0..h {
        let sy = (row * step).min(frame.height - 1);
        for col in 0..w {
            let sx = (col * step).min(frame.width - 1);
            let sx = if mirror { frame.width - 1 - sx } else { sx };
            let luma = i32::from(y[sy * frame.width + sx]);
            let ci = (sy / 2) * chroma_w + sx / 2;
            let (cb, cr) = (i32::from(u[ci]) - 128, i32::from(v[ci]) - 128);
            let c = (luma - 16).max(0) * 298;
            data.push(clamp((c + 409 * cr + 128) >> 8));
            data.push(clamp((c - 100 * cb - 208 * cr + 128) >> 8));
            data.push(clamp((c + 516 * cb + 128) >> 8));
        }
    }
    RgbFrame {
        width: w,
        height: h,
        data,
    }
}

/// RGB as luma, then the two chroma values: BT.601, limited range, as cameras write it (and as
/// [`i420_to_rgb`] reads it).
pub fn rgb_to_yuv([r, g, b]: [u8; 3]) -> [u8; 3] {
    let (r, g, b) = (i32::from(r), i32::from(g), i32::from(b));
    let y = ((66 * r + 129 * g + 25 * b + 128) >> 8) + 16;
    let u = ((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128;
    let v = ((112 * r - 94 * g - 18 * b + 128) >> 8) + 128;
    [y, u, v].map(|c| c.clamp(0, 255) as u8)
}

/// `frame` at half the width and height (rounded down to even), every 2x2 block averaged: what a
/// scaler does well, so a picture can be sent smaller without jagged edges.
pub fn halve(frame: &I420Frame) -> I420Frame {
    let (w, h) = ((frame.width / 2) & !1, (frame.height / 2) & !1);
    let (y, u, v) = frame.planes();
    let mut data = Vec::with_capacity(I420Frame::len_for(w, h));
    for (plane, src_w, out_w, out_h) in [
        (y, frame.width, w, h),
        (u, frame.width / 2, w / 2, h / 2),
        (v, frame.width / 2, w / 2, h / 2),
    ] {
        for row in 0..out_h {
            for col in 0..out_w {
                let at =
                    |dy: usize, dx: usize| u32::from(plane[(2 * row + dy) * src_w + 2 * col + dx]);
                data.push(((at(0, 0) + at(0, 1) + at(1, 0) + at(1, 1) + 2) / 4) as u8);
            }
        }
    }
    I420Frame {
        width: w,
        height: h,
        data,
    }
}

/// The step [`i420_to_rgb`] needs for a picture of `width` to be at most `max_width` wide.
pub fn step_for(width: usize, max_width: usize) -> usize {
    width.div_ceil(max_width.max(1)).max(1)
}

/// `frame` shrunk to no wider than `max_width` by an integer factor in each dimension, every
/// `factor`x`factor` block **averaged** (a box filter). Unlike point-sampling (keeping every
/// `step`th pixel, as [`i420_to_rgb`]'s `step` does), this low-passes first, so a 1280-wide
/// camera drawn in a smaller tile does not alias into jagged, blocky edges. A ratio of 2 is
/// [`halve`]; a frame already within `max_width` is returned borrowed, uncopied.
pub fn box_downscale(frame: &I420Frame, max_width: usize) -> std::borrow::Cow<'_, I420Frame> {
    use std::borrow::Cow;
    match step_for(frame.width, max_width) {
        0 | 1 => Cow::Borrowed(frame),
        2 => Cow::Owned(halve(frame)),
        factor => Cow::Owned(box_down(frame, factor)),
    }
}

/// `frame` scaled down by an integer `factor` (>= 2) in each dimension, every `factor`x`factor`
/// block averaged. [`box_downscale`] uses [`halve`] for the common 2:1 ratio and this for the
/// rest (a 4K share onto a 1920 stage, say).
fn box_down(frame: &I420Frame, factor: usize) -> I420Frame {
    let (w, h) = ((frame.width / factor) & !1, (frame.height / factor) & !1);
    let (y, u, v) = frame.planes();
    let n = (factor * factor) as u32;
    let mut data = Vec::with_capacity(I420Frame::len_for(w, h));
    for (plane, src_w, out_w, out_h) in [
        (y, frame.width, w, h),
        (u, frame.width / 2, w / 2, h / 2),
        (v, frame.width / 2, w / 2, h / 2),
    ] {
        for row in 0..out_h {
            for col in 0..out_w {
                let mut sum = 0u32;
                for dy in 0..factor {
                    let base = (row * factor + dy) * src_w + col * factor;
                    for dx in 0..factor {
                        sum += u32::from(plane[base + dx]);
                    }
                }
                data.push(((sum + n / 2) / n) as u8);
            }
        }
    }
    I420Frame {
        width: w,
        height: h,
        data,
    }
}

/// Passes every frame of `frames` on, after `look` saw it (a self-view next to the encoder).
/// Frames the consumer is too slow for are dropped, as the capture drops them.
pub fn tap(
    mut frames: tokio::sync::mpsc::Receiver<I420Frame>,
    mut look: impl FnMut(&I420Frame) + Send + 'static,
) -> tokio::sync::mpsc::Receiver<I420Frame> {
    let (tx, rx) = tokio::sync::mpsc::channel(2);
    tokio::spawn(async move {
        while let Some(frame) = frames.recv().await {
            look(&frame);
            if let Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) = tx.try_send(frame) {
                return;
            }
        }
    });
    rx
}

/// The largest even size within `max` that keeps `source`'s aspect ratio (never upscales). A
/// screen is scaled to fit what the sharing line is allowed (`max-fs` macroblocks).
pub fn fit_within(source: (u32, u32), max: (u32, u32)) -> (u32, u32) {
    let (w, h) = (source.0.max(2), source.1.max(2));
    let scale = f64::min(
        1.0,
        f64::min(
            f64::from(max.0) / f64::from(w),
            f64::from(max.1) / f64::from(h),
        ),
    );
    let even = |v: f64| ((v as u32) & !1).max(2);
    (even(f64::from(w) * scale), even(f64::from(h) * scale))
}

/// Encodes every frame from `frames` and sends it on `sender` until the source ends, the
/// sender's call goes away or `requests` closes. `requests` carries what the media controller asks
/// (`controlVideoStreaming`: a keyframe, limits); the other side's RTCP feedback (PLI, FIR, REMB,
/// loss) and the session's own keyframe asks come through the sender ([`send`]).
///
/// The encoding (software H.264, tens of milliseconds a frame for a 1080p screen) runs on a
/// thread of its own, as the decoders do ([`receive`]), not on the runtime's few workers; the
/// returned task sends what it encodes.
#[cfg(feature = "screen-share")]
pub fn pump(
    frames: tokio::sync::mpsc::Receiver<I420Frame>,
    encoder: h264::H264Encoder,
    sender: crate::media::VideoSender,
    requests: tokio::sync::mpsc::UnboundedReceiver<send::SenderRequest>,
) -> tokio::task::JoinHandle<()> {
    let role = sender.role();
    let feedback = sender.feedback();
    let looped = send::SendLoop::new(encoder, role, sender.source_id(), std::time::Instant::now());
    // One access unit in flight while the next frame encodes.
    let (encoded_tx, mut encoded) = tokio::sync::mpsc::channel(1);
    let spawned = std::thread::Builder::new()
        .name("ironteams-video-encode".into())
        .spawn(move || encode_frames(frames, looped, requests, Some(feedback), encoded_tx));
    if let Err(e) = &spawned {
        tracing::warn!(%e, ?role, "no video encoder thread");
    }
    tokio::spawn(async move {
        // Sends failed in a row: a camera or share whose every frame fails shows nothing on the
        // other side, so it is said at warn (the 1st, 2nd, 4th... time), not only at debug.
        let mut failed = 0u64;
        while let Some(unit) = encoded.recv().await {
            let send::Encoded {
                data,
                duration,
                width,
                height,
                ..
            } = unit;
            match sender.send(data, duration).await {
                Ok(()) if failed > 0 => {
                    crate::diag::video_sent(role, width, height);
                    tracing::info!(failed, "video frames sent again");
                    failed = 0;
                }
                Ok(()) => crate::diag::video_sent(role, width, height),
                Err(e) => {
                    failed += 1;
                    if failed.is_power_of_two() {
                        tracing::warn!(%e, failed, "video frame not sent");
                    }
                }
            }
        }
    })
}

/// What wakes [`pump`]'s encoder thread.
#[cfg(feature = "screen-share")]
enum Input {
    Frame(I420Frame),
    Request(send::SenderRequest),
    /// [`send::SendLoop::wake_at`] came with nothing else.
    Wake,
    End,
}

/// [`pump`]'s encoder thread: until the frames end, `requests` closes or the sending task is
/// gone. It waits for whichever comes first of a frame, a request, the feedback or the loop's
/// wake (a still source's keyframe), on a small runtime of its own.
#[cfg(feature = "screen-share")]
fn encode_frames<E: send::Encode>(
    mut frames: tokio::sync::mpsc::Receiver<I420Frame>,
    mut looped: send::SendLoop<E>,
    mut requests: tokio::sync::mpsc::UnboundedReceiver<send::SenderRequest>,
    mut feedback: Option<tokio::sync::mpsc::UnboundedReceiver<send::SenderRequest>>,
    encoded: tokio::sync::mpsc::Sender<send::Encoded>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(%e, "video encoder has no timer");
            return;
        }
    };
    loop {
        let wake = looped.wake_at();
        let input = runtime.block_on(next_input(&mut frames, &mut requests, &mut feedback, wake));
        let now = std::time::Instant::now();
        let unit = match input {
            Input::Frame(frame) => looped.frame(frame, now),
            Input::Request(r) => looped.request(r, now),
            Input::Wake => looped.wake(now),
            Input::End => return,
        };
        if let Some(unit) = unit
            && encoded.blocking_send(unit).is_err()
        {
            return;
        }
    }
}

/// The next thing for the encoder thread; requests before frames, so a keyframe asked for applies
/// to the next frame encoded.
#[cfg(feature = "screen-share")]
async fn next_input(
    frames: &mut tokio::sync::mpsc::Receiver<I420Frame>,
    requests: &mut tokio::sync::mpsc::UnboundedReceiver<send::SenderRequest>,
    feedback: &mut Option<tokio::sync::mpsc::UnboundedReceiver<send::SenderRequest>>,
    wake: Option<std::time::Instant>,
) -> Input {
    tokio::select! {
        biased;
        r = requests.recv() => r.map_or(Input::End, Input::Request),
        r = next_feedback(feedback) => Input::Request(r),
        f = frames.recv() => f.map_or(Input::End, Input::Frame),
        () = sleep_until(wake) => Input::Wake,
    }
}

/// The next feedback; never, once it closed (another encoder took the line's feedback over).
#[cfg(feature = "screen-share")]
async fn next_feedback(
    feedback: &mut Option<tokio::sync::mpsc::UnboundedReceiver<send::SenderRequest>>,
) -> send::SenderRequest {
    loop {
        match feedback {
            Some(rx) => match rx.recv().await {
                Some(r) => return r,
                None => *feedback = None,
            },
            None => std::future::pending().await,
        }
    }
}

#[cfg(feature = "screen-share")]
async fn sleep_until(at: Option<std::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
        None => std::future::pending().await,
    }
}

#[cfg(all(test, feature = "screen-share"))]
mod pump_tests {
    use super::*;
    use std::time::Duration;
    use tokio::sync::mpsc;

    /// The size `tests/video_h264.rs` encodes at.
    fn frame(shade: u8) -> I420Frame {
        let (w, h) = (320, 240);
        let mut data = vec![shade; w * h];
        data.extend(vec![128; w * h / 2]);
        I420Frame::new(w, h, data).unwrap()
    }

    fn encoder() -> h264::H264Encoder {
        h264::H264Encoder::new(h264::EncoderSettings::screen()).unwrap()
    }

    type Requests = mpsc::UnboundedReceiver<send::SenderRequest>;

    /// [`encode_frames`] on a thread, as [`pump`] runs it, without a line's feedback.
    fn spawn(
        frames: mpsc::Receiver<I420Frame>,
        requests: Requests,
        encoded: mpsc::Sender<send::Encoded>,
        role: VideoRole,
    ) -> std::thread::JoinHandle<()> {
        std::thread::spawn(move || {
            let looped = send::SendLoop::new(
                encoder(),
                role,
                Default::default(),
                std::time::Instant::now(),
            );
            encode_frames(frames, looped, requests, None, encoded)
        })
    }

    /// The next access unit within `wait`.
    fn within(
        encoded: &mut mpsc::Receiver<send::Encoded>,
        wait: Duration,
    ) -> Option<send::Encoded> {
        let until = std::time::Instant::now() + wait;
        while std::time::Instant::now() < until {
            if let Ok(u) = encoded.try_recv() {
                return Some(u);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }

    fn pli() -> send::SenderRequest {
        send::SenderRequest::Keyframe(send::KeyframeReason::Pli)
    }

    /// The encoding runs on a thread of its own, off the runtime: frames in, access units out,
    /// a keyframe asked for applying to the next frame; the thread ends with the frames.
    #[test]
    fn frames_are_encoded_on_a_thread_of_their_own() {
        let (frames_tx, frames) = mpsc::channel(8);
        let (keys_tx, keys) = mpsc::unbounded_channel();
        let (encoded_tx, mut encoded) = mpsc::channel(16);
        let role = VideoRole::ApplicationSharing;
        let thread = spawn(frames, keys, encoded_tx, role);
        frames_tx.blocking_send(frame(16)).unwrap();
        let first = encoded.blocking_recv().expect("the first frame encoded");
        assert!(h264::is_keyframe(&first.data), "starts with a keyframe");
        // A shade apart: OpenH264's screen-content mode makes a whole-picture change of 10 or
        // more shades a new scene, an IDR frame of its own choosing (CI: 30, 40, 50, 60 all IDR).
        for shade in 17..=20u8 {
            frames_tx.blocking_send(frame(shade)).unwrap();
        }
        // Applies to one of the frames still to come (the first is done).
        keys_tx.send(pli()).unwrap();
        frames_tx.blocking_send(frame(200)).unwrap();
        drop(frames_tx);
        thread.join().unwrap();
        let mut later = Vec::new();
        while let Ok(u) = encoded.try_recv() {
            later.push(h264::is_keyframe(&u.data));
        }
        assert!(later.iter().any(|k| *k), "the asked keyframe: {later:?}");
        assert!(later.iter().any(|k| !k), "inter frames too: {later:?}");
    }

    /// The keyframe channel closing (the call's sender gone) ends the thread at the next frame,
    /// and so does the sending task going away; the frames' channel is still open both times.
    #[test]
    fn the_encoder_thread_ends_with_its_call() {
        // Sends frames until the thread has let go of them (it returned).
        fn until_gone(frames: &mpsc::Sender<I420Frame>) -> bool {
            (0..200u32).any(|i| {
                frames
                    .blocking_send(frame((16 + i % 100 * 2) as u8))
                    .is_err()
            })
        }
        let role = VideoRole::MainVideo;
        let (frames_tx, frames) = mpsc::channel(8);
        let (keys_tx, keys) = mpsc::unbounded_channel();
        let (encoded_tx, _encoded) = mpsc::channel(256);
        let thread = spawn(frames, keys, encoded_tx, role);
        drop(keys_tx);
        assert!(until_gone(&frames_tx), "ended with its keyframe channel");
        thread.join().unwrap();

        let (frames_tx, frames) = mpsc::channel(8);
        let (_keys_tx, keys) = mpsc::unbounded_channel();
        let (encoded_tx, encoded) = mpsc::channel(256);
        let thread = spawn(frames, keys, encoded_tx, role);
        drop(encoded);
        assert!(until_gone(&frames_tx), "ended with the sending task");
        thread.join().unwrap();
    }

    /// Share audit #1 (c): a keyframe asked of a source that sends nothing new (a still window)
    /// goes out at once, as its last picture again.
    #[test]
    fn a_keyframe_asked_of_a_still_source_goes_out_without_a_new_frame() {
        let (frames_tx, frames) = mpsc::channel(8);
        let (keys_tx, keys) = mpsc::unbounded_channel();
        let (encoded_tx, mut encoded) = mpsc::channel(16);
        let thread = spawn(frames, keys, encoded_tx, VideoRole::ApplicationSharing);
        frames_tx.blocking_send(frame(16)).unwrap();
        let first = within(&mut encoded, Duration::from_secs(5)).expect("first frame");
        assert!(first.keyframe && h264::is_keyframe(&first.data));
        // Past the gap after the first keyframe, well before the still source's own repeat.
        std::thread::sleep(send::KEYFRAME_GAP + Duration::from_millis(100));
        keys_tx.send(pli()).unwrap();
        let again = within(&mut encoded, Duration::from_millis(800)).expect("answered at once");
        assert!(again.keyframe && h264::is_keyframe(&again.data));
        assert!(again.duration >= send::KEYFRAME_GAP, "{:?}", again.duration);
        drop(keys_tx);
        thread.join().unwrap();
    }

    /// A source that sends nothing for [`send::KEYFRAME_EVERY`] sends its picture again as a
    /// keyframe, so a viewer that missed the first one gets a picture without asking.
    #[test]
    fn a_still_source_repeats_its_picture_as_a_keyframe() {
        let (frames_tx, frames) = mpsc::channel(8);
        let (keys_tx, keys) = mpsc::unbounded_channel();
        let (encoded_tx, mut encoded) = mpsc::channel(16);
        let thread = spawn(frames, keys, encoded_tx, VideoRole::ApplicationSharing);
        frames_tx.blocking_send(frame(16)).unwrap();
        within(&mut encoded, Duration::from_secs(5)).expect("first frame");
        let started = std::time::Instant::now();
        let again = within(&mut encoded, send::KEYFRAME_EVERY * 2).expect("repeated");
        assert!(again.keyframe && h264::is_keyframe(&again.data));
        assert!(started.elapsed() >= send::KEYFRAME_EVERY - Duration::from_millis(200));
        drop(keys_tx);
        thread.join().unwrap();
    }
}
