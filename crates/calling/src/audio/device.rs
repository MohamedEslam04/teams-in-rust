//! Real microphone/speaker I/O through cpal (ALSA on Linux; PipeWire serves ALSA clients).

use super::jitter::PlayoutStats;
use super::latency::device_latency;
use super::resample::OutputConverter;
use super::{Frame, FrameSink, FrameSource, InputConverter, JitterBuffer};
use crate::{Error, FRAME_SAMPLES, Result};
use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{Device, FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// Frames queued between the capture callback and the consumer: one second.
const CAPTURE_DEPTH: usize = 50;
/// How long the microphone may deliver nothing, or the speaker ask for nothing while it is given
/// audio, before its stream counts as stopped (and silence stands in for the microphone).
const STALL: Duration = Duration::from_secs(1);
/// How long a stopped device waits before it is opened again, and between tries. Not at once: a
/// Bluetooth headset switching profiles as the microphone opens pauses both streams for a second
/// or two, and opening them again then would only start the switch over.
const REOPEN_EVERY: Duration = Duration::from_secs(3);
/// One frame's time: the pace of the silence that stands in for a stopped microphone.
const FRAME_TIME: Duration = Duration::from_millis(20);
/// How often a playing speaker logs what its playout buffer went through.
const PLAYOUT_REPORT_EVERY: Duration = Duration::from_secs(30);

/// The guard of `mutex`, poisoned or not. The playout buffer holds plain samples: a speaker that
/// played silence for the rest of the call, and a playback task that ended, because a panic once
/// held the lock would be worse than anything in it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn dev_err(what: &str, e: impl std::fmt::Display) -> Error {
    Error::Audio(format!("{what}: {e}"))
}

/// An audio device as listed to the user. `id` is stable and accepted wherever a device name
/// is, as is `name` or any case-insensitive part of either.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

fn device_id(d: &Device) -> String {
    d.id().map(|id| id.to_string()).unwrap_or_default()
}

fn device_name(d: &Device) -> String {
    d.description()
        .map(|desc| desc.name().to_string())
        .unwrap_or_else(|_| device_id(d))
}

fn list(input: bool) -> Result<Vec<DeviceInfo>> {
    let list = if input {
        devices::audio_inputs()
    } else {
        devices::audio_outputs()
    };
    Ok(list
        .map_err(device_err)?
        .into_iter()
        .map(|d| DeviceInfo {
            id: d.id,
            name: d.name,
            is_default: d.is_default,
        })
        .collect())
}

pub fn list_input_devices() -> Result<Vec<DeviceInfo>> {
    list(true)
}

pub fn list_output_devices() -> Result<Vec<DeviceInfo>> {
    list(false)
}

fn device_err(e: devices::Error) -> Error {
    match e {
        devices::Error::Audio(m) => Error::Audio(m),
        other => Error::Audio(other.to_string()),
    }
}

/// The default device, or the one whose id/name matches `wanted`. On Linux this is the sound
/// server's sink or source (see `devices::pick_audio_device`), not a raw ALSA card.
fn pick_device(wanted: Option<&str>, input: bool) -> Result<Device> {
    devices::pick_audio_device(wanted, input).map_err(device_err)
}

/// The error callback of one stream: the first error is a warning, the rest are counted (a
/// count every few minutes, the last one when the stream closes), see
/// [`devices::StreamErrorLog`].
fn stream_error_log(what: &'static str) -> impl FnMut(cpal::Error) + Send + 'static {
    let mut log = devices::StreamErrorLog::new(what);
    move |e| log.report(&e)
}

/// Microphone: 20 ms 48 kHz mono frames, converted from whatever the device runs at. Frames
/// are dropped (not queued without bound) if the consumer falls more than a second behind.
///
/// It never ends: a stream that stops delivering (an ALSA `snd_pcm_avail_delay` I/O error that
/// does not clear, the headset unplugged) is replaced by silence at the frame pace and opened
/// again, the wanted device first, then the default one.
pub struct Capture {
    input: Watched<Stream>,
}

impl Capture {
    /// Open the default input device, or the one matching `device` (see [`DeviceInfo`]).
    pub fn start(device: Option<&str>) -> Result<Self> {
        let wanted = device.map(str::to_owned);
        let open: OpenInput<Stream> = Arc::new(move |again: bool| {
            open_input(wanted.as_deref()).or_else(|e| match &wanted {
                Some(name) if again => {
                    tracing::warn!("microphone {name:?} not opened ({e}); trying the default one");
                    open_input(None)
                }
                _ => Err(e),
            })
        });
        Ok(Self {
            input: Watched::new(open, STALL, REOPEN_EVERY)?,
        })
    }
}

/// Opens a microphone stream (again, after one stopped, when given `true`): what keeps it
/// running, and the frames it delivers.
type OpenInput<K> = Arc<dyn Fn(bool) -> Result<(K, mpsc::Receiver<Frame>)> + Send + Sync>;

/// A microphone stream (`K` keeps it running) watched for stopping. cpal reports a stream's
/// errors to a callback that can only log them, and a stream whose device went away simply stops
/// calling back: the capture then waited for its next frame forever, so nothing at all went out,
/// not even the silence sent while muted, and the service ends a call that sends no RTP
/// (410/301005 `MediaConnectivityFailure`).
struct Watched<K> {
    stream: K,
    rx: mpsc::Receiver<Frame>,
    open: OpenInput<K>,
    /// How long nothing may come before the stream counts as stopped.
    stall: Duration,
    /// How long a stopped stream waits before it is opened again, and between tries.
    retry: Duration,
    /// While the stream delivers nothing: when to try opening it again next.
    stalled: Option<Instant>,
}

impl<K: Send + 'static> Watched<K> {
    fn new(open: OpenInput<K>, stall: Duration, retry: Duration) -> Result<Self> {
        let (stream, rx) = open(false)?;
        Ok(Self {
            stream,
            rx,
            open,
            stall,
            retry,
            stalled: None,
        })
    }

    /// The next frame: the stream's, or silence one frame time apart once it has delivered
    /// nothing for `stall`, while it is opened again every `retry` from then on.
    async fn next_frame(&mut self) -> Frame {
        let wait = if self.stalled.is_some() {
            FRAME_TIME
        } else {
            self.stall
        };
        match tokio::time::timeout(wait, self.rx.recv()).await {
            Ok(Some(frame)) => {
                if self.stalled.take().is_some() {
                    tracing::info!("microphone delivers again");
                }
                return frame;
            }
            // The stream let go of its sender: nothing more comes on it.
            Ok(None) => tokio::time::sleep(FRAME_TIME).await,
            Err(_) => {}
        }
        let now = Instant::now();
        match self.stalled {
            None => {
                tracing::warn!(
                    "microphone delivered nothing for {:?}; sending silence, and opening it again in {:?}",
                    self.stall,
                    self.retry
                );
                self.stalled = Some(now + self.retry);
            }
            Some(at) if now >= at => {
                self.stalled = Some(now + self.retry);
                self.reopen().await;
            }
            Some(_) => {}
        }
        vec![0; FRAME_SAMPLES]
    }

    async fn reopen(&mut self) {
        let open = Arc::clone(&self.open);
        match tokio::task::spawn_blocking(move || open(true)).await {
            Ok(Ok((stream, rx))) => {
                let stopped = std::mem::replace(&mut self.stream, stream);
                self.rx = rx;
                // Dropping a cpal stream joins its audio thread: not on the runtime.
                tokio::task::spawn_blocking(move || drop(stopped));
                tracing::info!("microphone opened again");
            }
            Ok(Err(e)) => tracing::warn!("microphone not opened again: {e}"),
            Err(e) => tracing::warn!("microphone not opened again: {e}"),
        }
    }
}

/// Opens the default input device, or the one matching `device`, and starts its stream.
fn open_input(device: Option<&str>) -> Result<(Stream, mpsc::Receiver<Frame>)> {
    let device = pick_device(device, true)?;
    let supported = device
        .default_input_config()
        .map_err(|e| dev_err("input config", e))?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();
    tracing::info!(
        "audio capture: {} @ {} Hz, {} ch, {format:?}",
        device_name(&device),
        config.sample_rate,
        config.channels
    );
    let (tx, rx) = mpsc::channel(CAPTURE_DEPTH);
    let stream = match format {
        SampleFormat::I16 => build_input::<i16>(&device, config, tx),
        SampleFormat::U16 => build_input::<u16>(&device, config, tx),
        SampleFormat::I32 => build_input::<i32>(&device, config, tx),
        SampleFormat::F32 => build_input::<f32>(&device, config, tx),
        SampleFormat::F64 => build_input::<f64>(&device, config, tx),
        other => Err(Error::Audio(format!(
            "unsupported input sample format {other}"
        ))),
    }?;
    stream
        .play()
        .map_err(|e| dev_err("start input stream", e))?;
    Ok((stream, rx))
}

fn build_input<T>(device: &Device, config: StreamConfig, tx: mpsc::Sender<Frame>) -> Result<Stream>
where
    T: SizedSample,
    i16: FromSample<T>,
{
    let mut conv = InputConverter::new(config.sample_rate, config.channels);
    let mut scratch: Vec<i16> = Vec::new();
    let log_error = stream_error_log("audio input stream");
    device
        .build_input_stream(
            config,
            move |data: &[T], info| {
                let ts = info.timestamp();
                device_latency().set_input(ts.callback.checked_duration_since(ts.capture));
                scratch.clear();
                scratch.extend(data.iter().map(|&s| i16::from_sample(s)));
                for frame in conv.push(&scratch) {
                    // Full channel: the consumer is behind, drop rather than block the callback.
                    let _ = tx.try_send(frame);
                }
            },
            log_error,
            None,
        )
        .map_err(|e| dev_err("build input stream", e))
}

impl Drop for Capture {
    fn drop(&mut self) {
        device_latency().set_input(None);
        device_latency().set_mic_backlog(Duration::ZERO);
    }
}

impl FrameSource for Capture {
    async fn next_frame(&mut self) -> Option<Frame> {
        let frame = self.input.next_frame().await;
        // What is still queued behind this frame reaches the consumer that much later.
        device_latency().set_mic_backlog(FRAME_TIME * self.input.rx.len() as u32);
        Some(frame)
    }
}

/// Speaker: takes 20 ms 48 kHz mono frames, resamples/upmixes to the device format and plays
/// them through a [`JitterBuffer`] (silence while priming or when the supply runs dry).
///
/// A stream that stops asking for audio while it is given some (cpal only logs why: an ALSA
/// error that does not clear, the device unplugged) is opened again, the wanted device first,
/// then the default one; the speaker used to stay silent for the rest of the call.
pub struct Playback {
    stream: Stream,
    buffer: Arc<Mutex<JitterBuffer>>,
    conv: OutputConverter,
    /// The device asked for, opened again by the same rule when the stream stops.
    wanted: Option<String>,
    /// The played-audio tap, kept across the streams it is opened with.
    tap: Option<SharedTap>,
    /// The output callbacks so far: a count that stops moving is a stopped stream.
    beats: Arc<AtomicU64>,
    heartbeat: Heartbeat,
    report: PlayoutReport,
}

impl Playback {
    /// Open the default output device, or the one matching `device` (see [`DeviceInfo`]).
    pub fn start(device: Option<&str>) -> Result<Self> {
        Self::open(device, None)
    }

    /// Like [`start`](Self::start), and `tap` gets every 48 kHz mono 20 ms frame of what the
    /// device actually plays, from the output callback at the moment it is handed over
    /// (silence included). Feed it to an echo canceller's render side (`EchoReference::push`
    /// with feature `aec`), so the echo delay it has to bridge is just the device latency.
    /// `tap` runs on the audio thread: it must not block.
    pub fn start_with_tap(
        device: Option<&str>,
        tap: impl FnMut(&[i16]) + Send + 'static,
    ) -> Result<Self> {
        Self::open(device, Some(Box::new(tap)))
    }

    fn open(device: Option<&str>, tap: Option<Tap>) -> Result<Self> {
        // What is played also goes to the computer sound's echo canceller (the monitor it
        // captures carries our playback too), whoever else taps it.
        #[cfg(feature = "aec")]
        let tap: Option<Tap> = Some(match tap {
            Some(mut tap) => Box::new(move |f: &[i16]| {
                tap(f);
                super::computer_sound::played(f);
            }) as Tap,
            None => Box::new(super::computer_sound::played) as Tap,
        });
        let output = Output {
            buffer: Arc::new(Mutex::new(JitterBuffer::new(0, 0, 0))),
            tap: tap.map(|t| Arc::new(Mutex::new(t))),
            beats: Arc::new(AtomicU64::new(0)),
        };
        let (stream, conv) = output.open(device)?;
        Ok(Self {
            stream,
            buffer: output.buffer,
            conv,
            wanted: device.map(str::to_owned),
            tap: output.tap,
            beats: output.beats,
            heartbeat: Heartbeat::new(STALL, REOPEN_EVERY, Instant::now()),
            report: PlayoutReport::new(PLAYOUT_REPORT_EVERY, Instant::now()),
        })
    }

    /// Opens the device again (the wanted one, else the default) after its stream stopped.
    async fn reopen(&mut self) {
        let output = Output {
            buffer: Arc::clone(&self.buffer),
            tap: self.tap.clone(),
            beats: Arc::clone(&self.beats),
        };
        let wanted = self.wanted.clone();
        let opened = tokio::task::spawn_blocking(move || {
            output.open(wanted.as_deref()).or_else(|e| match &wanted {
                Some(name) => {
                    tracing::warn!("speaker {name:?} not opened ({e}); trying the default one");
                    output.open(None)
                }
                None => Err(e),
            })
        })
        .await;
        match opened {
            Ok(Ok((stream, conv))) => {
                let stopped = std::mem::replace(&mut self.stream, stream);
                self.conv = conv;
                // Dropping a cpal stream joins its audio thread: not on the runtime.
                tokio::task::spawn_blocking(move || drop(stopped));
                tracing::info!("speaker opened again");
            }
            Ok(Err(e)) => tracing::warn!("speaker not opened again: {e}"),
            Err(e) => tracing::warn!("speaker not opened again: {e}"),
        }
    }

    /// Underruns heard so far (a rough health indicator for the call).
    pub fn underruns(&self) -> usize {
        lock(&self.buffer).underruns()
    }
}

/// What every output stream of one [`Playback`] shares: the playout buffer it plays from, the
/// played-audio tap, and the count of its callbacks.
struct Output {
    buffer: Arc<Mutex<JitterBuffer>>,
    tap: Option<SharedTap>,
    beats: Arc<AtomicU64>,
}

impl Output {
    /// Opens the default output device, or the one matching `device`, and starts its stream,
    /// playing from a buffer made anew for the device's format. Returns the stream and the
    /// converter from our frames to that format.
    fn open(&self, device: Option<&str>) -> Result<(Stream, OutputConverter)> {
        let device = pick_device(device, false)?;
        let supported = device
            .default_output_config()
            .map_err(|e| dev_err("output config", e))?;
        let format = supported.sample_format();
        let config: StreamConfig = supported.into();
        tracing::info!(
            "audio playback: {} @ {} Hz, {} ch, {format:?}",
            device_name(&device),
            config.sample_rate,
            config.channels
        );
        let frame_len = config.sample_rate as usize / 50 * usize::from(config.channels);
        *lock(&self.buffer) = JitterBuffer::for_playout(frame_len);
        let conv = OutputConverter::new(config.sample_rate, config.channels);
        let tap = self
            .tap
            .as_ref()
            .map(|t| PlayedTap::new(config.sample_rate, config.channels, Arc::clone(t)));
        let (buffer, beats) = (&self.buffer, &self.beats);
        let stream = match format {
            SampleFormat::I16 => build_output::<i16>(&device, config, buffer, tap, beats),
            SampleFormat::U16 => build_output::<u16>(&device, config, buffer, tap, beats),
            SampleFormat::I32 => build_output::<i32>(&device, config, buffer, tap, beats),
            SampleFormat::F32 => build_output::<f32>(&device, config, buffer, tap, beats),
            SampleFormat::F64 => build_output::<f64>(&device, config, buffer, tap, beats),
            other => Err(Error::Audio(format!(
                "unsupported output sample format {other}"
            ))),
        }?;
        stream
            .play()
            .map_err(|e| dev_err("start output stream", e))?;
        Ok((stream, conv))
    }
}

/// Tells a stopped output stream by its callback count: one that has not moved for `stall` while
/// frames are written. A stream that does not ask for audio again within `retry` after that is
/// opened again, and retried every `retry` while it does not come back.
#[derive(Debug)]
struct Heartbeat {
    stall: Duration,
    retry: Duration,
    /// The count last seen, and since when it has not moved.
    seen: u64,
    since: Instant,
    /// While the stream is stopped: when to try opening it again next.
    retry_at: Option<Instant>,
}

impl Heartbeat {
    fn new(stall: Duration, retry: Duration, now: Instant) -> Self {
        Self {
            stall,
            retry,
            seen: 0,
            since: now,
            retry_at: None,
        }
    }

    /// Whether to open the stream again now, given its callback count `beats` at `now`.
    fn reopen(&mut self, beats: u64, now: Instant) -> bool {
        if beats != self.seen {
            self.seen = beats;
            self.since = now;
            if self.retry_at.take().is_some() {
                tracing::info!("speaker plays again");
            }
            return false;
        }
        if now.saturating_duration_since(self.since) < self.stall {
            return false;
        }
        match self.retry_at {
            None => {
                tracing::warn!(
                    "speaker asked for no audio for {:?}; opening it again in {:?}",
                    self.stall,
                    self.retry
                );
                self.retry_at = Some(now + self.retry);
                false
            }
            Some(at) if now >= at => {
                self.retry_at = Some(now + self.retry);
                true
            }
            Some(_) => false,
        }
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        device_latency().set_output(None);
        let s = lock(&self.buffer).stats();
        tracing::info!(
            underruns = s.underruns,
            overflows = s.overflows,
            dropped_ms = s.dropped_ms,
            prefill_ms = s.prefill_ms,
            callback_ms = s.callback_ms,
            "audio playout: speaker closed"
        );
    }
}

/// Whether a count that went from `before` to `now` passed 1, 2, 4, 8...: a log line at each
/// does not flood the log when the count keeps rising.
fn passed_power_of_two(before: usize, now: usize) -> bool {
    now > before && (before == 0 || now.ilog2() > before.ilog2())
}

/// Logs what the speaker's playout buffer goes through, so a call whose audio clicks shows why:
/// a warning as underruns (it ran dry and played silence) and overflows (it dropped the oldest
/// audio) pass 1, 2, 4, 8..., and a summary every `every` with the depths.
#[derive(Debug)]
struct PlayoutReport {
    every: Duration,
    next: Instant,
    /// The stats last seen, and those at the last summary.
    seen: PlayoutStats,
    summed: PlayoutStats,
    /// The least queued at a callback since the last summary.
    lowest_ms: Option<usize>,
}

impl PlayoutReport {
    fn new(every: Duration, now: Instant) -> Self {
        Self {
            every,
            next: now + every,
            seen: PlayoutStats::default(),
            summed: PlayoutStats::default(),
            lowest_ms: None,
        }
    }

    fn see(&mut self, s: PlayoutStats, now: Instant) {
        if s.underruns < self.seen.underruns || s.overflows < self.seen.overflows {
            // The device was opened again, with a new buffer: its counts start over.
            self.seen = PlayoutStats::default();
            self.summed = PlayoutStats::default();
        }
        // The call's stats count what this playout went through (`crate::diag`).
        crate::diag::playout(
            s.underruns.saturating_sub(self.seen.underruns) as u64,
            s.overflows.saturating_sub(self.seen.overflows) as u64,
            s.dropped_ms.saturating_sub(self.seen.dropped_ms) as u64,
        );
        self.lowest_ms = match (self.lowest_ms, s.lowest_ms) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if passed_power_of_two(self.seen.underruns, s.underruns) {
            tracing::warn!(
                underruns = s.underruns,
                queued_ms = s.buffered_ms,
                prefill_ms = s.prefill_ms,
                callback_ms = s.callback_ms,
                "audio playout: ran dry, silence until it fills again"
            );
        }
        if passed_power_of_two(self.seen.overflows, s.overflows) {
            tracing::warn!(
                overflows = s.overflows,
                dropped_ms = s.dropped_ms,
                queued_ms = s.buffered_ms,
                "audio playout: over its cap, dropped the oldest audio"
            );
        }
        self.seen = s;
        if now < self.next {
            return;
        }
        self.next = now + self.every;
        let lowest_ms = self.lowest_ms.take();
        tracing::info!(
            underruns = s.underruns.saturating_sub(self.summed.underruns),
            overflows = s.overflows.saturating_sub(self.summed.overflows),
            dropped_ms = s.dropped_ms.saturating_sub(self.summed.dropped_ms),
            queued_ms = s.buffered_ms,
            lowest_ms = ?lowest_ms,
            prefill_ms = s.prefill_ms,
            callback_ms = s.callback_ms,
            "audio playout: last {:?}",
            self.every
        );
        self.summed = s;
    }
}

/// Receives played 48 kHz mono frames on the audio thread.
type Tap = Box<dyn FnMut(&[i16]) + Send>;

/// A [`Tap`] that outlives the stream it was opened with: a stream opened again feeds the same
/// one. Only one stream at a time calls it, so its lock is never contended.
type SharedTap = Arc<Mutex<Tap>>;

/// Turns what the output callback hands the device (device rate and channels) back into the
/// 48 kHz mono frames the rest of the crate speaks, for a played-audio tap.
struct PlayedTap {
    conv: InputConverter,
    tap: SharedTap,
}

impl PlayedTap {
    fn new(sample_rate: u32, channels: u16, tap: SharedTap) -> Self {
        Self {
            conv: InputConverter::new(sample_rate, channels),
            tap,
        }
    }

    fn played(&mut self, device_samples: &[i16]) {
        let mut tap = lock(&self.tap);
        for frame in self.conv.push(device_samples) {
            (*tap)(&frame);
        }
    }
}

fn build_output<T>(
    device: &Device,
    config: StreamConfig,
    buffer: &Arc<Mutex<JitterBuffer>>,
    mut tap: Option<PlayedTap>,
    beats: &Arc<AtomicU64>,
) -> Result<Stream>
where
    T: SizedSample + FromSample<i16>,
{
    let (buffer, beats) = (Arc::clone(buffer), Arc::clone(beats));
    let mut scratch: Vec<i16> = Vec::new();
    let log_error = stream_error_log("audio output stream");
    device
        .build_output_stream(
            config,
            move |data: &mut [T], info| {
                beats.fetch_add(1, Ordering::Relaxed);
                let ts = info.timestamp();
                device_latency().set_output(ts.playback.checked_duration_since(ts.callback));
                scratch.resize(data.len(), 0);
                lock(&buffer).pop_into(&mut scratch);
                if let Some(tap) = &mut tap {
                    tap.played(&scratch);
                }
                for (o, &s) in data.iter_mut().zip(&scratch) {
                    *o = T::from_sample(s);
                }
            },
            log_error,
            None,
        )
        .map_err(|e| dev_err("build output stream", e))
}

impl FrameSink for Playback {
    async fn write_frame(&mut self, frame: &[i16]) -> Result<()> {
        let beats = self.beats.load(Ordering::Relaxed);
        if self.heartbeat.reopen(beats, Instant::now()) {
            self.reopen().await;
        }
        let frame = super::volume::scale(frame, super::volume::played_volume());
        let samples = self.conv.convert(&frame);
        let stats = {
            let mut buffer = lock(&self.buffer);
            buffer.push(&samples);
            buffer.stats()
        };
        self.report.see(stats, Instant::now());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs a sound server; run by hand with `cargo test -p calling -- --ignored`.
    #[test]
    #[ignore = "needs real audio devices"]
    fn lists_devices() {
        let outs = list_output_devices().unwrap();
        println!("{outs:#?}");
        println!("{:#?}", list_input_devices().unwrap());
    }

    /// Opens both streams briefly (the speaker plays silence) and prints the latencies the
    /// backend reports, which is what the echo canceller's stream delay is derived from.
    #[test]
    #[ignore = "needs real audio devices"]
    fn reports_device_latency() {
        let _mic = Capture::start(None).unwrap();
        let _speaker = Playback::start(None).unwrap();
        for _ in 0..6 {
            std::thread::sleep(Duration::from_millis(250));
            let l = device_latency();
            println!(
                "output {:?}, input {:?}, mic backlog {:?}",
                l.output(),
                l.input(),
                l.mic_backlog()
            );
        }
        let l = device_latency();
        assert!(l.output().is_some() && l.input().is_some());
    }

    /// The speaker's stream stopped asking for audio (cpal only logs why): the frames written
    /// went into a buffer nobody played, and the call was silent to the end. A callback count
    /// that has not moved for the stall, and the wait after it, while frames are written opens
    /// the speaker again, and again every wait while it stays stopped; a moving count is a
    /// playing speaker (a Bluetooth headset's pause while it switches profiles stays within the
    /// wait).
    #[test]
    fn a_speaker_whose_callbacks_stop_is_opened_again_and_retried() {
        let (stall, retry) = (Duration::from_secs(1), Duration::from_secs(2));
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut heart = Heartbeat::new(stall, retry, t0);
        // Playing: the count moves.
        assert!(!heart.reopen(5, at(20)));
        assert!(!heart.reopen(9, at(900)));
        // Stopped at 9: not yet a second, then a second, then not yet the wait after it.
        assert!(!heart.reopen(9, at(1_800)));
        assert!(!heart.reopen(9, at(1_900)), "stopped: the wait starts");
        assert!(!heart.reopen(9, at(3_800)));
        assert!(
            heart.reopen(9, at(3_900)),
            "stopped for the stall and the wait"
        );
        // Still stopped: retried every wait, not at every frame.
        assert!(!heart.reopen(9, at(3_920)));
        assert!(!heart.reopen(9, at(5_800)));
        assert!(heart.reopen(9, at(5_900)));
        // Playing again: nothing to do, and a new stall counts from the last callback.
        assert!(!heart.reopen(10, at(6_000)));
        assert!(
            !heart.reopen(10, at(7_000)),
            "stopped again: the wait starts"
        );
        assert!(heart.reopen(10, at(9_000)));
    }

    #[test]
    fn playout_warnings_come_at_1_2_4_8() {
        let logged: Vec<usize> = (1..=20)
            .filter(|&n| passed_power_of_two(n - 1, n))
            .collect();
        assert_eq!(logged, [1, 2, 4, 8, 16]);
        assert!(passed_power_of_two(0, 3), "several at once still log");
        assert!(!passed_power_of_two(5, 5));
        assert!(!passed_power_of_two(5, 6));
    }

    /// A stand-in for a microphone stream: `frames` frames of ones, then nothing. The sender is
    /// what the watcher keeps, as it keeps a cpal stream (whose callback holds the sender).
    fn fake_mic(frames: usize) -> Result<(mpsc::Sender<Frame>, mpsc::Receiver<Frame>)> {
        let (tx, rx) = mpsc::channel(CAPTURE_DEPTH);
        for _ in 0..frames {
            tx.try_send(vec![1; FRAME_SAMPLES]).unwrap();
        }
        Ok((tx, rx))
    }

    /// The microphone's stream stopped delivering (an ALSA "snd_pcm_avail_delay I/O error", a
    /// headset unplugged): the capture waited for a frame forever, nothing went out any more,
    /// not even the silence sent while muted, and the service ends a call that sends no RTP. Once
    /// stalled it gives silence, opens the device again after the wait, and the new stream's
    /// frames follow.
    #[tokio::test]
    async fn a_microphone_that_stops_gives_silence_and_is_opened_again() {
        let opened = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = Arc::clone(&opened);
        let open: OpenInput<mpsc::Sender<Frame>> = Arc::new(move |again: bool| {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            // The first stream delivers one frame and stops; the one opened again delivers.
            fake_mic(if again { 5 } else { 1 })
        });
        let (stall, retry) = (Duration::from_millis(50), Duration::from_millis(40));
        let mut mic = Watched::new(open, stall, retry).unwrap();
        let (sound, silence) = (vec![1; FRAME_SAMPLES], vec![0; FRAME_SAMPLES]);
        assert_eq!(mic.next_frame().await, sound);
        let asked = Instant::now();
        let mut silent = 0;
        loop {
            let frame = mic.next_frame().await;
            if frame == sound {
                break;
            }
            assert_eq!(frame, silence);
            silent += 1;
            assert!(silent < 50, "never opened again");
        }
        assert!(silent >= 2, "silence until it is opened again: {silent}");
        assert!(asked.elapsed() >= stall + retry, "{:?}", asked.elapsed());
        assert_eq!(opened.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    /// A microphone that cannot be opened again (unplugged, no other) keeps giving silence, one
    /// frame time apart: neither a burst nor a hang.
    #[tokio::test]
    async fn a_microphone_that_does_not_open_again_gives_silence_at_the_frame_pace() {
        let open: OpenInput<mpsc::Sender<Frame>> = Arc::new(|again: bool| {
            if again {
                Err(Error::Audio("unplugged".into()))
            } else {
                fake_mic(0)
            }
        });
        let stall = Duration::from_millis(30);
        let mut mic = Watched::new(open, stall, Duration::from_millis(30)).unwrap();
        let asked = Instant::now();
        for _ in 0..5 {
            assert_eq!(mic.next_frame().await, vec![0; FRAME_SAMPLES]);
        }
        let took = asked.elapsed();
        assert!(
            took >= stall + FRAME_TIME * 4 && took < Duration::from_secs(2),
            "{took:?}"
        );
    }

    #[test]
    fn played_tap_sees_the_mono_48k_frames_handed_to_a_stereo_device() {
        let frame: Vec<i16> = (0..crate::FRAME_SAMPLES as i16).collect();
        let stereo = OutputConverter::new(48_000, 2).convert(&frame);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let played: Tap = Box::new(move |f: &[i16]| sink.lock().unwrap().push(f.to_vec()));
        let mut tap = PlayedTap::new(48_000, 2, Arc::new(Mutex::new(played)));
        // The device pulls in callback-sized pieces, not whole frames.
        for piece in stereo.chunks(256) {
            tap.played(piece);
        }
        assert_eq!(*seen.lock().unwrap(), vec![frame]);
    }
}
