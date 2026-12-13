//! Recording a voice message from the microphone.
//!
//! The audio thread feeds [`Capture`], which holds the pure bookkeeping (pause accounting,
//! the live waveform windows, the length cap) so all of it is tested with fed samples. The
//! cpal stream is not `Send`, so [`Recorder`] keeps it on a small thread of its own and
//! stays usable from any thread.

use crate::denoise::Denoiser;
use crate::peaks::{bar_from_rms, rms};
use crate::{Clip, Error, Result};
use devices::{DevicePrefs, NoiseLevel, Remix};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Longest voice message. Recording pauses itself when it is reached.
pub const MAX_DURATION: Duration = Duration::from_secs(15 * 60);

/// What the user is told when the microphone goes away mid-recording (unplugged, or the
/// system took it): what was recorded so far stays.
pub const MIC_STOPPED: &str = "Your microphone stopped. What was recorded so far is kept.";

/// A microphone that has delivered no audio for this long is gone. A running stream calls back
/// every few milliseconds, paused or not, so a silence this long is not a quiet room.
const STALL_AFTER: Duration = Duration::from_secs(3);

/// Rate of everything recorded, whatever the microphone runs at.
const SAMPLE_RATE: u32 = 48_000;
/// Samples behind one live waveform bar: 100 ms.
const BAR_SAMPLES: usize = SAMPLE_RATE as usize / 10;

/// What has been recorded so far: mono samples at [`SAMPLE_RATE`] and whether it is paused.
struct Capture {
    samples: Vec<f32>,
    /// Samples handed out by [`Capture::take_new`] and no longer held.
    taken: usize,
    paused: bool,
    max_samples: usize,
    /// Noise suppression every sample goes through before it is kept; `None` records raw.
    denoiser: Option<Denoiser>,
    /// When the microphone last delivered audio (the start of the recording before the first).
    last_input: Instant,
}

impl Capture {
    fn new(max_samples: usize) -> Self {
        Self {
            samples: Vec::new(),
            taken: 0,
            paused: false,
            max_samples,
            denoiser: None,
            last_input: Instant::now(),
        }
    }

    /// Whether the microphone has stopped delivering audio as of `now`. The device error
    /// callback only logs (and a sound server can raise errors on a stream that plays on), so
    /// the audio that stops coming is the sign that the microphone is gone.
    fn stalled(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last_input) >= STALL_AFTER
    }

    /// Run everything recorded through noise suppression.
    fn denoising(mut self) -> Self {
        self.denoiser = Some(Denoiser::new());
        self
    }

    /// Append mono samples. Ignored while paused. At the length cap the audio is cut there
    /// and recording pauses itself for good. With noise suppression the newest few
    /// milliseconds wait for their frame to fill (see [`Capture::flush`]).
    fn push(&mut self, mono: &[f32]) {
        self.last_input = Instant::now();
        if self.paused {
            return;
        }
        match self.denoiser.as_mut() {
            Some(denoiser) => {
                let cleaned = denoiser.process(mono);
                self.append(&cleaned);
            }
            None => self.append(mono),
        }
    }

    /// Keep the samples that fit under the length cap.
    fn append(&mut self, mono: &[f32]) {
        let room = self.max_samples.saturating_sub(self.recorded());
        self.samples
            .extend_from_slice(&mono[..mono.len().min(room)]);
        if self.is_full() {
            self.paused = true;
            tracing::info!(
                max_s = self.max_samples / SAMPLE_RATE as usize,
                "voice: recording reached the length cap and paused"
            );
        }
    }

    fn is_full(&self) -> bool {
        self.recorded() >= self.max_samples
    }

    /// Every sample recorded, taken or not.
    fn recorded(&self) -> usize {
        self.taken + self.samples.len()
    }

    /// The samples recorded since the last call, which the capture no longer holds.
    fn take_new(&mut self) -> Vec<f32> {
        self.taken += self.samples.len();
        std::mem::take(&mut self.samples)
    }

    /// Keep the audio noise suppression still holds, so what was recorded is all there.
    fn flush(&mut self) {
        if let Some(denoiser) = self.denoiser.as_mut() {
            let tail = denoiser.flush();
            self.append(&tail);
        }
    }

    fn pause(&mut self) {
        self.flush();
        self.paused = true;
    }

    /// Continue recording, unless the length cap has been reached.
    fn resume(&mut self) {
        self.paused = self.is_full();
    }

    /// Recorded audio only: the time spent paused is not in the samples.
    fn elapsed(&self) -> Duration {
        Duration::from_secs_f64(self.recorded() as f64 / f64::from(SAMPLE_RATE))
    }

    /// The last `bars` bars, oldest first, one per 100 ms of audio (the newest may be a
    /// partial one still filling). Before enough audio exists the front is flat.
    fn levels(&self, bars: usize) -> Vec<f32> {
        let total = self.samples.len().div_ceil(BAR_SAMPLES);
        let first = total.saturating_sub(bars);
        let mut out = vec![0.0; bars - (total - first)];
        out.extend((first..total).map(|bar| {
            let end = ((bar + 1) * BAR_SAMPLES).min(self.samples.len());
            bar_from_rms(rms(&self.samples[bar * BAR_SAMPLES..end]))
        }));
        out
    }

    fn clip(&self) -> Clip {
        Clip::new(self.samples.clone(), SAMPLE_RATE)
    }
}

fn locked(capture: &Mutex<Capture>) -> MutexGuard<'_, Capture> {
    capture.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether recordings follow the call noise suppression setting: on, above Low (Low is the
/// steady-noise-only level of the call suppressor, which recordings do not have).
pub fn denoise_wanted(prefs: &DevicePrefs) -> bool {
    prefs.noise_suppression && prefs.noise_level != NoiseLevel::Low
}

/// A recording in progress. Dropping it, or [`Recorder::cancel`], stops and discards it.
pub struct Recorder {
    capture: Arc<Mutex<Capture>>,
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Recorder {
    /// Start recording from `input_device` (a device id as listed by `devices::audio_inputs`,
    /// or `None` for the default microphone). Stereo microphones are mixed down to mono. With
    /// `denoise` (see [`denoise_wanted`]) everything recorded goes through noise suppression,
    /// which takes out clicks, key presses and background sound.
    pub fn start(input_device: Option<&str>, denoise: bool) -> Result<Self> {
        let max_samples = (MAX_DURATION.as_secs() as usize) * SAMPLE_RATE as usize;
        let capture = Capture::new(max_samples);
        let capture = Arc::new(Mutex::new(if denoise {
            capture.denoising()
        } else {
            capture
        }));
        let device = input_device.map(str::to_owned);
        let (ready_tx, ready_rx) = mpsc::channel::<Result<()>>();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let shared = capture.clone();
        let thread = std::thread::spawn(move || {
            let opened = devices::open_input_stream(device.as_deref(), move |rate, channels| {
                let mut remix = Remix::new(rate, channels, SAMPLE_RATE, 1);
                move |samples: &[f32]| {
                    let mono = remix.convert(samples);
                    locked(&shared).push(&mono);
                }
            });
            match opened {
                Ok(stream) => {
                    let _ = ready_tx.send(Ok(()));
                    // Returns when the recorder is stopped or dropped.
                    let _ = stop_rx.recv();
                    drop(stream);
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e.into()));
                }
            }
        });
        let ready = ready_rx.recv().unwrap_or_else(|_| {
            tracing::warn!("voice: the recording thread ended before it reported");
            Err(Error::Audio("the recording thread ended".into()))
        });
        if let Err(err) = ready {
            tracing::warn!(%err, "voice: recording failed to start");
            let _ = thread.join();
            return Err(err);
        }
        tracing::info!(
            default_device = input_device.is_none(),
            denoise,
            "voice: recording started"
        );
        Ok(Self {
            capture,
            stop: Some(stop_tx),
            thread: Some(thread),
        })
    }

    /// Stop appending samples. The microphone stays open so [`Recorder::resume`] is instant.
    pub fn pause(&self) {
        locked(&self.capture).pause();
        tracing::debug!("voice: recording paused");
    }

    /// Continue after [`Recorder::pause`]. Does nothing once [`MAX_DURATION`] is reached.
    pub fn resume(&self) {
        locked(&self.capture).resume();
        tracing::debug!("voice: recording resumed");
    }

    /// The microphone stopped delivering audio (unplugged, or taken away by the system) while
    /// recording. What it recorded before is kept: [`Recorder::snapshot`] and
    /// [`Recorder::finish`] still return it, and the caller should stop and tell the user
    /// ([`MIC_STOPPED`]).
    pub fn failed(&self) -> bool {
        locked(&self.capture).stalled(Instant::now())
    }

    /// Paused by [`Recorder::pause`] or by reaching [`MAX_DURATION`].
    pub fn is_paused(&self) -> bool {
        locked(&self.capture).paused
    }

    /// Length of the audio recorded so far; pauses are not counted.
    pub fn elapsed(&self) -> Duration {
        locked(&self.capture).elapsed()
    }

    /// The live waveform: the last `bars` bars (0.0..=1.0, oldest first), one per 100 ms of
    /// recorded audio.
    pub fn levels(&self, bars: usize) -> Vec<f32> {
        locked(&self.capture).levels(bars)
    }

    /// What has been recorded so far, to listen back while paused.
    pub fn snapshot(&self) -> Clip {
        locked(&self.capture).clip()
    }

    /// Only the audio recorded since the last call (dictation reads the microphone as it goes).
    /// The recorder lets go of it, so a long dictation does not hold all of its audio; after the
    /// first call, `levels`, `snapshot` and `finish` cover only what was not taken, while
    /// `elapsed` and the length cap still count everything.
    pub fn take_new(&self) -> Clip {
        Clip::new(locked(&self.capture).take_new(), SAMPLE_RATE)
    }

    /// Stop and return everything recorded.
    pub fn finish(mut self) -> Result<Clip> {
        self.close_stream();
        let clip = {
            let mut capture = locked(&self.capture);
            capture.flush();
            capture.clip()
        };
        tracing::info!(
            duration_ms = clip.duration().as_millis() as u64,
            samples = clip.samples.len(),
            "voice: recording finished"
        );
        Ok(clip)
    }

    /// Stop and throw the recording away.
    pub fn cancel(self) {
        tracing::info!(
            elapsed_ms = self.elapsed().as_millis() as u64,
            "voice: recording cancelled"
        );
    }

    fn close_stream(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.close_stream();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_sine;

    const SECOND: usize = SAMPLE_RATE as usize;

    #[test]
    fn a_microphone_that_stops_delivering_audio_is_stalled() {
        let mut capture = Capture::new(100 * SECOND);
        let t0 = Instant::now();
        capture.last_input = t0;
        assert!(!capture.stalled(t0 + STALL_AFTER - Duration::from_millis(1)));
        assert!(capture.stalled(t0 + STALL_AFTER));
        // Audio arriving again (even while paused, the stream still calls back) clears it.
        capture.push(&[0.1; 480]);
        assert!(!capture.stalled(Instant::now()));
        capture.pause();
        capture.last_input = t0;
        capture.push(&[0.1; 480]);
        assert!(!capture.stalled(Instant::now()));
    }

    #[test]
    fn elapsed_counts_recorded_audio_only() {
        let mut capture = Capture::new(100 * SECOND);
        capture.push(&vec![0.1; SECOND / 2]);
        capture.pause();
        capture.push(&vec![0.1; 10 * SECOND]);
        assert_eq!(capture.elapsed(), Duration::from_millis(500));
        capture.resume();
        capture.push(&vec![0.1; SECOND / 2]);
        assert_eq!(capture.elapsed(), Duration::from_secs(1));
        assert_eq!(capture.clip().samples.len(), SECOND);
        assert_eq!(capture.clip().sample_rate, SAMPLE_RATE);
    }

    #[test]
    fn levels_give_one_bar_per_hundred_milliseconds() {
        let mut capture = Capture::new(100 * SECOND);
        capture.push(&vec![0.0; SECOND]);
        capture.push(&test_sine(300.0, 1.0, SAMPLE_RATE));
        let bars = capture.levels(30);
        assert_eq!(bars.len(), 30);
        // 2 s of audio is 20 bars: ten flat ones of silence, ten alive, ten of padding up front.
        assert!(bars[..20].iter().all(|&b| b == 0.0));
        assert!(bars[20..].iter().all(|&b| b > 0.3), "{bars:?}");
    }

    #[test]
    fn levels_keep_only_the_newest_bars() {
        let mut capture = Capture::new(100 * SECOND);
        capture.push(&test_sine(300.0, 1.0, SAMPLE_RATE));
        capture.push(&vec![0.0; SECOND]);
        // The last 10 bars cover the silent second only.
        assert_eq!(capture.levels(10), vec![0.0; 10]);
        assert_eq!(capture.levels(0).len(), 0);
    }

    #[test]
    fn levels_include_the_bar_still_filling() {
        let mut capture = Capture::new(100 * SECOND);
        capture.push(&vec![0.0; BAR_SAMPLES]);
        capture.push(&test_sine(300.0, 0.05, SAMPLE_RATE));
        let bars = capture.levels(2);
        assert_eq!(bars[0], 0.0);
        assert!(bars[1] > 0.3, "{bars:?}");
    }

    #[test]
    fn levels_of_nothing_are_flat() {
        assert_eq!(Capture::new(SECOND).levels(4), vec![0.0; 4]);
    }

    #[test]
    fn recording_stops_itself_at_the_length_cap() {
        let mut capture = Capture::new(SECOND);
        capture.push(&vec![0.1; SECOND - 10]);
        assert!(!capture.paused);
        capture.push(&vec![0.1; 100]);
        assert_eq!(capture.samples.len(), SECOND, "cut exactly at the cap");
        assert!(capture.paused, "paused itself");
        capture.resume();
        assert!(capture.paused, "cannot resume past the cap");
        capture.push(&[0.1; 10]);
        assert_eq!(capture.elapsed(), Duration::from_secs(1));
    }

    #[test]
    fn take_new_gives_each_sample_once_and_lets_go_of_it() {
        let mut capture = Capture::new(2 * SECOND);
        capture.push(&[0.1, 0.2, 0.3]);
        assert_eq!(capture.take_new(), [0.1, 0.2, 0.3]);
        assert!(capture.take_new().is_empty(), "nothing new");
        capture.push(&[0.4]);
        capture.pause();
        capture.push(&[0.9]);
        capture.resume();
        capture.push(&[0.5]);
        assert_eq!(capture.take_new(), [0.4, 0.5]);
        assert!(capture.samples.is_empty(), "taken audio is not held");
        // The time and the cap count the taken audio too.
        assert_eq!(capture.elapsed(), Duration::from_secs_f64(5.0 / 48_000.0));
        capture.push(&vec![0.1; 2 * SECOND]);
        assert_eq!(capture.recorded(), 2 * SECOND, "cut at the cap");
        assert!(capture.paused);
        assert_eq!(capture.take_new().len(), 2 * SECOND - 5);
    }

    /// Short bursts of noise (a mouse click) every 150 ms over silence.
    fn clicks(seconds: usize) -> Vec<f32> {
        let mut seed = 99u32;
        let mut out = vec![0.0; seconds * SECOND];
        for start in (SECOND / 10..out.len() - 200).step_by(SECOND * 15 / 100) {
            for (n, s) in out[start..start + 120].iter_mut().enumerate() {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (seed >> 8) as f32 / (1u32 << 23) as f32 - 1.0;
                *s = 0.8 * noise * (1.0 - n as f32 / 120.0);
            }
        }
        out
    }

    fn energy(samples: &[f32]) -> f32 {
        samples.iter().map(|s| s * s).sum()
    }

    #[test]
    fn without_denoise_the_samples_are_kept_as_given() {
        let input = clicks(1);
        let mut capture = Capture::new(100 * SECOND);
        capture.push(&input);
        capture.flush();
        assert_eq!(capture.clip().samples, input);
    }

    #[test]
    fn denoise_takes_the_clicks_out_and_keeps_every_sample() {
        let input = clicks(2);
        let mut capture = Capture::new(100 * SECOND).denoising();
        // Odd chunk sizes, as a microphone callback gives them.
        for piece in input.chunks(1111) {
            capture.push(piece);
        }
        capture.flush();
        let clip = capture.clip();
        assert_eq!(
            clip.samples.len(),
            input.len(),
            "nothing dropped at the end"
        );
        assert!(energy(&clip.samples) < energy(&input) * 0.5);
    }

    #[test]
    fn pausing_keeps_what_noise_suppression_held_back() {
        let mut capture = Capture::new(100 * SECOND).denoising();
        capture.push(&vec![0.0; 1000]);
        capture.pause();
        assert_eq!(capture.samples.len(), 1000);
        capture.push(&vec![0.0; 1000]);
        assert_eq!(capture.samples.len(), 1000, "paused audio is ignored");
        capture.resume();
        capture.push(&vec![0.0; 100]);
        capture.flush();
        assert_eq!(capture.samples.len(), 1100);
    }

    #[test]
    fn the_length_cap_holds_with_denoise() {
        let mut capture = Capture::new(SECOND).denoising();
        capture.push(&vec![0.0; SECOND + 5000]);
        capture.flush();
        assert_eq!(capture.samples.len(), SECOND);
        assert!(capture.paused);
    }

    #[test]
    fn recordings_follow_the_call_noise_setting() {
        let mut prefs = DevicePrefs::default();
        assert!(denoise_wanted(&prefs), "on by default (Auto)");
        prefs.noise_level = NoiseLevel::High;
        assert!(denoise_wanted(&prefs));
        prefs.noise_level = NoiseLevel::Low;
        assert!(!denoise_wanted(&prefs), "Low is steady noise only");
        prefs.noise_level = NoiseLevel::Auto;
        prefs.noise_suppression = false;
        assert!(!denoise_wanted(&prefs), "off records raw");
    }

    #[test]
    fn the_cap_is_fifteen_minutes() {
        assert_eq!(MAX_DURATION, Duration::from_secs(900));
    }

    #[test]
    #[ignore = "records from the real microphone"]
    fn records_from_the_default_microphone() {
        let recorder = Recorder::start(None, true).expect("open microphone");
        std::thread::sleep(Duration::from_millis(400));
        recorder.pause();
        let paused_at = recorder.elapsed();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(recorder.elapsed(), paused_at);
        let clip = recorder.finish().expect("finish");
        assert!(clip.duration() >= Duration::from_millis(300));
    }
}
