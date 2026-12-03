//! "Include computer sound" while sharing: what the computer plays (the default speaker's
//! monitor, through `devices::monitor_capture`) mixed into the microphone's audio, as Teams
//! does. Linux only ([`COMPUTER_SOUND_SUPPORTED`]); Windows and macOS show the switch disabled.
//!
//! The monitor carries everything the speaker plays, the call's own audio included, and sending
//! that back would let the others hear themselves. So the monitor goes through an echo canceller
//! of its own ([`AudioProcessor::echo_only`]) whose reference is what the call's playback hands
//! the speaker ([`played`], fed by every [`Playback`](super::Playback)): the call's audio is
//! taken out, the rest (a video's sound, music) stays. Sounds the microphone picks up from the
//! loudspeakers are not taken out of the microphone (its canceller only knows the call's
//! audio): with loudspeakers rather than a headset the others may hear the computer sound twice.
//!
//! The switch is process-wide ([`set_computer_sound`], like the speaker volume): the call
//! backend sets it while we share with the switch on, and [`WithComputerSound`] around the
//! microphone opens and closes the capture as it changes.

use super::{AudioProcessor, Frame, FrameSource};
use crate::Result;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The computer sound can be captured here (the sound server's monitor, on Linux).
pub const COMPUTER_SOUND_SUPPORTED: bool = cfg!(target_os = "linux");

/// The computer sound is wanted in what we send now.
static WANTED: AtomicBool = AtomicBool::new(false);
/// A capture runs and wants to hear what the call plays.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Where [`played`] sends the call's played frames while a capture runs.
static PLAYED: Mutex<Option<SyncSender<Frame>>> = Mutex::new(None);

/// Monitor frames queued from the reader thread: 200 ms.
const MONITOR_DEPTH: usize = 10;
/// Played frames queued for the canceller: one second.
const REFERENCE_DEPTH: usize = 50;
/// Mixing starts once this many monitor frames are queued, and above `MAX_BACKLOG` the oldest
/// go: the monitor's clock and the microphone's drift apart.
const PREFILL: usize = 2;
const MAX_BACKLOG: usize = 4;
/// After a capture that could not start, the next try.
const RETRY_AFTER: Duration = Duration::from_secs(5);

/// Turns the computer sound in what we send on or off (no-op where unsupported).
pub fn set_computer_sound(on: bool) {
    let on = on && COMPUTER_SOUND_SUPPORTED;
    if WANTED.swap(on, Ordering::Relaxed) != on {
        tracing::info!(on, "audio: computer sound");
    }
}

/// Whether the computer sound is wanted now.
pub fn computer_sound() -> bool {
    WANTED.load(Ordering::Relaxed)
}

/// A frame the call hands the speaker (48 kHz mono, 20 ms), for the computer sound's canceller.
/// Never blocks; does nothing while no capture runs.
pub(crate) fn played(frame: &[i16]) {
    if !ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    if let Ok(slot) = PLAYED.try_lock()
        && let Some(tx) = slot.as_ref()
    {
        let _ = tx.try_send(frame.to_vec());
    }
}

/// Adds `sound` to `frame`, clipping at full scale.
fn mix(frame: &mut [i16], sound: &[i16]) {
    for (f, &s) in frame.iter_mut().zip(sound) {
        *f = (i32::from(*f) + i32::from(s)).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
    }
}

/// The computer sound while it is captured: monitor frames in, the call's own audio out.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct Loopback {
    /// Stops the recorder when dropped (`None` in tests).
    #[cfg(target_os = "linux")]
    _capture: Option<devices::MonitorCapture>,
    frames: Receiver<Frame>,
    queued: VecDeque<Frame>,
    primed: bool,
    reference: Receiver<Frame>,
    canceller: AudioProcessor,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl Loopback {
    #[cfg(target_os = "linux")]
    fn open() -> Result<Self> {
        let (tx, frames) = sync_channel(MONITOR_DEPTH);
        let mut pending: Vec<i16> = Vec::with_capacity(crate::FRAME_SAMPLES * 2);
        let capture = devices::monitor_capture(move |samples| {
            pending.extend_from_slice(samples);
            while pending.len() >= crate::FRAME_SAMPLES {
                let frame: Frame = pending.drain(..crate::FRAME_SAMPLES).collect();
                // Full: the mixer is behind, and this audio is lost.
                let _ = tx.try_send(frame);
            }
        })
        .map_err(|e| crate::Error::Audio(e.to_string()))?;
        let mut lb = Self::with(frames);
        lb._capture = Some(capture);
        Ok(lb)
    }

    #[cfg(not(target_os = "linux"))]
    fn open() -> Result<Self> {
        Err(crate::Error::Audio(
            "computer sound is not supported on this system".into(),
        ))
    }

    /// Mixes `frames` (the monitor) with the call's own audio taken out, and starts hearing what
    /// the call plays.
    fn with(frames: Receiver<Frame>) -> Self {
        let (tx, reference) = sync_channel(REFERENCE_DEPTH);
        *PLAYED.lock().unwrap_or_else(PoisonError::into_inner) = Some(tx);
        ACTIVE.store(true, Ordering::Relaxed);
        Self {
            #[cfg(target_os = "linux")]
            _capture: None,
            frames,
            queued: VecDeque::new(),
            primed: false,
            reference,
            canceller: AudioProcessor::echo_only(),
        }
    }

    /// The next 20 ms of computer sound, `None` while none is ready (the capture starting, or
    /// behind).
    fn next(&mut self) -> Option<Frame> {
        while let Ok(played) = self.reference.try_recv() {
            if let Err(e) = self.canceller.process_render(&played) {
                tracing::debug!("computer sound: {e}");
            }
        }
        while let Ok(f) = self.frames.try_recv() {
            self.queued.push_back(f);
        }
        while self.queued.len() > MAX_BACKLOG {
            self.queued.pop_front();
        }
        if !self.primed && self.queued.len() < PREFILL {
            return None;
        }
        let Some(frame) = self.queued.pop_front() else {
            self.primed = false;
            return None;
        };
        self.primed = true;
        self.canceller.process_capture(&frame).ok()
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        ACTIVE.store(false, Ordering::Relaxed);
        *PLAYED.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// The microphone `source` with the computer sound mixed in while it is wanted
/// ([`set_computer_sound`]): the capture opens when it is turned on and closes when it is
/// turned off or this is dropped. A capture that cannot start is tried again 5 s later.
pub struct WithComputerSound<S> {
    inner: S,
    loopback: Option<Loopback>,
    /// When the last capture failed to start, and how many times so far.
    failed: Option<Instant>,
    failures: u64,
}

impl<S> WithComputerSound<S> {
    pub fn new(inner: S) -> Self {
        Self {
            inner,
            loopback: None,
            failed: None,
            failures: 0,
        }
    }

    /// Opens or closes the capture to follow the switch.
    fn follow(&mut self) {
        let wanted = computer_sound();
        if !wanted {
            if self.loopback.take().is_some() {
                tracing::info!("audio: computer sound capture stopped");
            }
            self.failed = None;
            return;
        }
        if self.loopback.is_some() || self.failed.is_some_and(|t| t.elapsed() < RETRY_AFTER) {
            return;
        }
        match Loopback::open() {
            Ok(lb) => {
                tracing::info!("audio: computer sound mixed into the microphone");
                self.loopback = Some(lb);
                self.failed = None;
            }
            Err(e) => {
                self.failures += 1;
                self.failed = Some(Instant::now());
                if self.failures.is_power_of_two() {
                    tracing::warn!(failures = self.failures, "audio: no computer sound: {e}");
                }
            }
        }
    }
}

impl<S: FrameSource> FrameSource for WithComputerSound<S> {
    async fn next_frame(&mut self) -> Option<Frame> {
        let mut frame = self.inner.next_frame().await?;
        self.follow();
        if let Some(sound) = self.loopback.as_mut().and_then(Loopback::next) {
            mix(&mut frame, &sound);
        }
        Some(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FRAME_SAMPLES;

    /// Low-passed noise in bursts, like speech or a video's sound; `seed` picks which.
    fn noise(seed: u64, frames: usize) -> Vec<Frame> {
        let (mut x, mut lp) = (seed, 0.0f64);
        (0..frames)
            .map(|i| {
                let on = (i / 15) % 3 != 2;
                (0..FRAME_SAMPLES)
                    .map(|_| {
                        x = x
                            .wrapping_mul(6364136223846793005)
                            .wrapping_add(1442695040888963407);
                        let white = (x >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0;
                        lp += 0.3 * (white - lp);
                        if on { (lp * 20_000.0) as i16 } else { 0 }
                    })
                    .collect()
            })
            .collect()
    }

    fn energy(frames: &[Frame]) -> f64 {
        frames
            .iter()
            .flatten()
            .map(|&s| f64::from(s).powi(2))
            .sum::<f64>()
            .max(1.0)
    }

    #[test]
    fn mixing_adds_and_clips() {
        let mut f = vec![1000, 30_000, -30_000];
        mix(&mut f, &[-500, 10_000, -10_000]);
        assert_eq!(f, [500, i16::MAX, i16::MIN]);
    }

    #[test]
    fn the_switch_is_off_until_turned_on_and_follows_support() {
        assert!(!computer_sound());
        set_computer_sound(true);
        assert_eq!(computer_sound(), COMPUTER_SOUND_SUPPORTED);
        set_computer_sound(false);
        assert!(!computer_sound());
    }

    /// One test drives the process-wide reference, so the two cases run in order here.
    #[test]
    fn the_calls_own_audio_is_taken_out_and_other_sound_kept() {
        // The monitor is our playback 30 ms later, digitally: the canceller removes it.
        let (tx, rx) = sync_channel(MONITOR_DEPTH);
        let mut lb = Loopback::with(rx);
        let ours = noise(1, 500);
        let (mut heard, mut sent) = (Vec::new(), Vec::new());
        let mut monitor: VecDeque<Frame> = VecDeque::new();
        for (i, f) in ours.iter().enumerate() {
            played(f);
            monitor.push_back(f.clone());
            // 30 ms behind: 1.5 frames, as whole frames plus half of one.
            let late: Frame = if i >= 2 {
                let (a, b) = (&monitor[i - 2], &monitor[i - 1]);
                a[FRAME_SAMPLES / 2..]
                    .iter()
                    .chain(&b[..FRAME_SAMPLES / 2])
                    .copied()
                    .collect()
            } else {
                vec![0; FRAME_SAMPLES]
            };
            tx.send(late.clone()).unwrap();
            let out = lb.next();
            if i >= 300 {
                heard.push(late);
                sent.push(out.unwrap_or_else(|| vec![0; FRAME_SAMPLES]));
            }
        }
        let removed = 10.0 * (energy(&heard) / energy(&sent)).log10();
        assert!(
            removed >= 10.0,
            "the call's audio only {removed:.1} dB down"
        );
        drop(lb);
        assert!(!ACTIVE.load(Ordering::Relaxed), "stopped hearing the call");

        // Sound that is not the call's (the call plays silence) goes through.
        let (tx, rx) = sync_channel(MONITOR_DEPTH);
        let mut lb = Loopback::with(rx);
        let other = noise(9, 300);
        let (mut heard, mut sent) = (Vec::new(), Vec::new());
        for (i, f) in other.iter().enumerate() {
            played(&[0; FRAME_SAMPLES]);
            tx.send(f.clone()).unwrap();
            let out = lb.next();
            if i >= 100 {
                heard.push(f.clone());
                sent.push(out.unwrap_or_else(|| vec![0; FRAME_SAMPLES]));
            }
        }
        let kept = 10.0 * (energy(&sent) / energy(&heard)).log10();
        assert!(kept > -6.0, "other sound down {:.1} dB", -kept);
    }
}
