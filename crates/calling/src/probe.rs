//! The transcript probe's taps in the media layer, for a measurement build only (the app turns
//! them on with `IRONTEAMS_TRANSCRIPT_PROBE`, `docs/egm/call_transcripts_probe_build.md`): what
//! the received and sent audio RTP carry each second, each change of the received CSRC list, the
//! data channel's life, whether an SDP has the `x-data` line, and a WAV writer for the call's two
//! audio tracks.
//!
//! Off (the default, until [`start`]) the media path does one relaxed atomic load per packet and
//! nothing else. Nothing here logs: what it sees goes to the app's probe folder only, never to the
//! normal log or a problem report.
//!
//! Like [`crate::diag`] the state is process-wide (IronTeams runs one call at a time; the app
//! probes one call at a time).

use std::fs::File;
use std::io::{BufWriter, Seek, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::audio::Frame;

static ON: AtomicBool = AtomicBool::new(false);
static NOTES: Mutex<Option<SyncSender<Note>>> = Mutex::new(None);
static NOTES_DROPPED: AtomicU64 = AtomicU64::new(0);
static IN_PACKETS: AtomicU64 = AtomicU64::new(0);
static IN_BYTES: AtomicU64 = AtomicU64::new(0);
static IN_DTX: AtomicU64 = AtomicU64::new(0);
static IN_EMPTY: AtomicU64 = AtomicU64::new(0);
static OUT_PACKETS: AtomicU64 = AtomicU64::new(0);
static OUT_BYTES: AtomicU64 = AtomicU64::new(0);

/// Notes waiting for the app's probe writer; more are dropped and counted.
const NOTE_QUEUE: usize = 1024;
/// A received audio payload this short is Opus DTX or comfort noise (our own muted packet,
/// `OPUS_SILENCE`, is 3 bytes).
pub const DTX_BYTES: usize = 3;
/// Frames waiting for a WAV writer: five seconds.
const WAV_QUEUE: usize = 250;
/// How often a WAV file's header is brought up to date, so a crash leaves a readable file.
pub const WAV_FLUSH_EVERY: Duration = Duration::from_secs(10);
/// How far behind the call's clock a track may fall before silence fills the gap: a frame that
/// arrives later than this after the samples written so far is placed at its arrival time.
const WAV_SLACK_SAMPLES: u64 = crate::SAMPLE_RATE as u64 / 5;

/// What the media layer saw, for the app's probe writer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// The CSRC list of the received audio changed (or its SSRC did): `csrc` is the new list,
    /// empty when the packets name none.
    Csrc {
        at: Instant,
        ssrc: u32,
        timestamp: u32,
        csrc: Vec<u32>,
    },
    /// A data channel event: `open`, `error`, `closing`, `close` or `ended` (its events ran out).
    DataChannel {
        at: Instant,
        label: String,
        event: &'static str,
    },
    /// An SDP of the call (`our offer`, `their offer`, `our answer`, `their answer`) and its data
    /// line, if it has one.
    Sdp {
        at: Instant,
        stage: &'static str,
        data: Option<DataLine>,
    },
}

/// An SDP's data line: Teams' `m=x-data` or WebRTC's `m=application`, and its port (`0`:
/// declined).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataLine {
    pub kind: String,
    pub port: String,
}

/// The audio RTP of one second: received (after the video and keypad packets are set aside) and
/// sent (the packets that went out).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RtpSecond {
    pub in_packets: u64,
    pub in_bytes: u64,
    /// Received payloads of at most [`DTX_BYTES`] (empty ones not counted).
    pub in_dtx: u64,
    /// Received packets with no payload (padding).
    pub in_empty: u64,
    pub out_packets: u64,
    pub out_bytes: u64,
}

/// Turns the taps on: counters from zero, and the notes from now on go to the returned receiver.
pub fn start() -> Receiver<Note> {
    let (tx, rx) = sync_channel(NOTE_QUEUE);
    *lock(&NOTES) = Some(tx);
    NOTES_DROPPED.store(0, Ordering::Relaxed);
    take_rtp();
    ON.store(true, Ordering::Relaxed);
    rx
}

/// Turns the taps off; the receiver of [`start`] then ends.
pub fn stop() {
    ON.store(false, Ordering::Relaxed);
    lock(&NOTES).take();
}

/// Whether the taps are on.
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Notes dropped because the writer fell behind, since [`start`].
pub fn notes_dropped() -> u64 {
    NOTES_DROPPED.load(Ordering::Relaxed)
}

/// The audio RTP counted since the last call (or [`start`]), counters back to zero.
pub fn take_rtp() -> RtpSecond {
    let take = |c: &AtomicU64| c.swap(0, Ordering::Relaxed);
    RtpSecond {
        in_packets: take(&IN_PACKETS),
        in_bytes: take(&IN_BYTES),
        in_dtx: take(&IN_DTX),
        in_empty: take(&IN_EMPTY),
        out_packets: take(&OUT_PACKETS),
        out_bytes: take(&OUT_BYTES),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn note(make: impl FnOnce() -> Note) {
    if !on() {
        return;
    }
    let notes = lock(&NOTES);
    if let Some(tx) = notes.as_ref()
        && let Err(TrySendError::Full(_)) = tx.try_send(make())
    {
        NOTES_DROPPED.fetch_add(1, Ordering::Relaxed);
    }
}

/// The CSRC list one received audio track last carried, to note only its changes.
#[derive(Debug, Default)]
pub struct CsrcTrack {
    last: Option<(u32, Vec<u32>)>,
}

impl CsrcTrack {
    /// True when `csrc` (or the SSRC) differs from the last packet's; the first packet counts.
    pub fn changed(&mut self, ssrc: u32, csrc: &[u32]) -> bool {
        if self
            .last
            .as_ref()
            .is_some_and(|(s, c)| *s == ssrc && c == csrc)
        {
            return false;
        }
        self.last = Some((ssrc, csrc.to_vec()));
        true
    }
}

/// One received audio RTP packet (call only while [`on`]).
pub(crate) fn received(seen: &mut CsrcTrack, ssrc: u32, timestamp: u32, csrc: &[u32], len: usize) {
    IN_PACKETS.fetch_add(1, Ordering::Relaxed);
    IN_BYTES.fetch_add(len as u64, Ordering::Relaxed);
    if len == 0 {
        IN_EMPTY.fetch_add(1, Ordering::Relaxed);
    } else if len <= DTX_BYTES {
        IN_DTX.fetch_add(1, Ordering::Relaxed);
    }
    if seen.changed(ssrc, csrc) {
        note(|| Note::Csrc {
            at: Instant::now(),
            ssrc,
            timestamp,
            csrc: csrc.to_vec(),
        });
    }
}

/// One audio RTP packet of ours that went out, `len` bytes of payload.
pub(crate) fn sent(len: usize) {
    if on() {
        OUT_PACKETS.fetch_add(1, Ordering::Relaxed);
        OUT_BYTES.fetch_add(len as u64, Ordering::Relaxed);
    }
}

/// A data channel's event.
pub(crate) fn data_channel(label: &str, event: &'static str) {
    note(|| Note::DataChannel {
        at: Instant::now(),
        label: label.to_owned(),
        event,
    });
}

/// An SDP the session made or took, at `stage`.
pub(crate) fn sdp(stage: &'static str, sdp: &str) {
    note(|| Note::Sdp {
        at: Instant::now(),
        stage,
        data: data_line(sdp),
    });
}

/// The data line of `sdp` (the first `m=x-data` or `m=application` section), if any.
pub fn data_line(sdp: &str) -> Option<DataLine> {
    sdp.lines().find_map(|l| {
        let mut words = l.trim().strip_prefix("m=")?.split_whitespace();
        let kind = words.next()?;
        let port = words.next()?;
        (kind == "x-data" || kind == "application").then(|| DataLine {
            kind: kind.to_owned(),
            port: port.to_owned(),
        })
    })
}

/// What a WAV track has written so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WavCounts {
    /// Samples in the file (silence filled in included).
    pub samples: u64,
    /// Samples of silence filled in where nothing came for longer than the slack.
    pub padded: u64,
    /// Frames (or a 40/60 ms packet's frames) taken.
    pub frames: u64,
    /// Frames dropped because the writer fell behind.
    pub dropped: u64,
    /// Writes that failed (the disk is full...): the file stops growing.
    pub errors: u64,
}

/// A 16-bit mono WAV at the pipeline's rate, written as the call goes: frames land at their
/// arrival time on the call's clock (`t0`), silence filling any gap longer than
/// [`WAV_SLACK_SAMPLES`], and [`Self::flush`] brings the header up to date.
pub struct WavTrack<W: Write + Seek> {
    wav: hound::WavWriter<W>,
    t0: Instant,
    counts: WavCounts,
}

/// The WAV format of both tracks.
pub fn wav_spec() -> hound::WavSpec {
    hound::WavSpec {
        channels: 1,
        sample_rate: crate::SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    }
}

/// Samples of silence to write before a frame that arrived when the call's clock stood at `due`
/// samples, with `written` in the file: none while the track is no more than the slack behind.
pub fn silence_before(written: u64, due: u64) -> u64 {
    if due > written + WAV_SLACK_SAMPLES {
        due - written
    } else {
        0
    }
}

impl WavTrack<BufWriter<File>> {
    pub fn create(path: &Path, t0: Instant) -> std::io::Result<Self> {
        Self::new(BufWriter::new(File::create(path)?), t0)
    }
}

impl<W: Write + Seek> WavTrack<W> {
    pub fn new(out: W, t0: Instant) -> std::io::Result<Self> {
        let wav = hound::WavWriter::new(out, wav_spec()).map_err(std::io::Error::other)?;
        Ok(Self {
            wav,
            t0,
            counts: WavCounts::default(),
        })
    }

    /// Writes `samples`, which arrived `at`.
    pub fn write(&mut self, at: Instant, samples: &[i16]) -> std::io::Result<()> {
        let due = at.saturating_duration_since(self.t0).as_micros() as u64
            * u64::from(crate::SAMPLE_RATE)
            / 1_000_000;
        let silence = silence_before(self.counts.samples, due);
        for _ in 0..silence {
            self.wav.write_sample(0i16).map_err(std::io::Error::other)?;
        }
        for s in samples {
            self.wav.write_sample(*s).map_err(std::io::Error::other)?;
        }
        self.counts.padded += silence;
        self.counts.samples += silence + samples.len() as u64;
        self.counts.frames += 1;
        Ok(())
    }

    /// Brings the header up to date with what is written and flushes it to the file.
    pub fn flush(&mut self) -> std::io::Result<()> {
        self.wav.flush().map_err(std::io::Error::other)
    }

    pub fn counts(&self) -> WavCounts {
        self.counts
    }

    /// The final header.
    pub fn finish(self) -> std::io::Result<WavCounts> {
        let counts = self.counts;
        self.wav.finalize().map_err(std::io::Error::other)?;
        Ok(counts)
    }
}

/// A [`WavTrack`] on a thread of its own: the audio path hands frames over a bounded queue and
/// never waits (a full queue drops the frame and counts it).
pub struct WavTap {
    tx: SyncSender<(Instant, Frame)>,
    dropped: AtomicU64,
    counts: Arc<Mutex<WavCounts>>,
    closing: Arc<AtomicBool>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl WavTap {
    /// Creates the file at `path` and starts its writer.
    pub fn start(path: &Path, t0: Instant) -> std::io::Result<Arc<Self>> {
        let track = WavTrack::create(path, t0)?;
        let (tx, rx) = sync_channel::<(Instant, Frame)>(WAV_QUEUE);
        let counts = Arc::new(Mutex::new(WavCounts::default()));
        let closing = Arc::new(AtomicBool::new(false));
        let (shared, stop) = (Arc::clone(&counts), Arc::clone(&closing));
        let thread = std::thread::Builder::new()
            .name("probe-wav".into())
            .spawn(move || run_writer(track, rx, &stop, &shared))?;
        Ok(Arc::new(Self {
            tx,
            dropped: AtomicU64::new(0),
            counts,
            closing,
            thread: Mutex::new(Some(thread)),
        }))
    }

    /// Hands over one frame (or a packet's frames) that arrived `at`; never waits.
    pub fn push(&self, at: Instant, frame: Frame) {
        if let Err(TrySendError::Full(_)) = self.tx.try_send((at, frame)) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn counts(&self) -> WavCounts {
        WavCounts {
            dropped: self.dropped.load(Ordering::Relaxed),
            ..*lock(&self.counts)
        }
    }

    /// Writes what is queued, the final header, and waits for the writer. Frames pushed after
    /// this are dropped.
    pub fn close(&self) -> WavCounts {
        self.closing.store(true, Ordering::Relaxed);
        if let Some(t) = lock(&self.thread).take() {
            let _ = t.join();
        }
        self.counts()
    }
}

/// The writer thread of a [`WavTap`]: frames into the track until it closes (or every sender is
/// gone), the header flushed every [`WAV_FLUSH_EVERY`], the counts shared after each step. After a
/// failed write the file stops growing.
fn run_writer(
    mut track: WavTrack<BufWriter<File>>,
    rx: Receiver<(Instant, Frame)>,
    stop: &AtomicBool,
    shared: &Mutex<WavCounts>,
) {
    let mut errors = 0u64;
    let take = |track: &mut WavTrack<_>, errors: &mut u64, (at, frame): (Instant, Frame)| {
        if *errors == 0 && track.write(at, &frame).is_err() {
            *errors += 1;
        }
    };
    let mut flushed = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(f) => take(&mut track, &mut errors, f),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if stop.load(Ordering::Relaxed) {
            while let Ok(f) = rx.try_recv() {
                take(&mut track, &mut errors, f);
            }
            break;
        }
        if flushed.elapsed() >= WAV_FLUSH_EVERY {
            flushed = Instant::now();
            errors += u64::from(track.flush().is_err());
        }
        *lock(shared) = WavCounts {
            errors,
            ..track.counts()
        };
    }
    let last = track.counts();
    errors += u64::from(track.finish().is_err());
    *lock(shared) = WavCounts { errors, ..last };
}

impl Drop for WavTap {
    fn drop(&mut self) {
        // The writer finishes the file on its own.
        self.closing.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_csrc_list_counts_as_changed_only_when_it_or_the_ssrc_differs() {
        let mut seen = CsrcTrack::default();
        assert!(seen.changed(7, &[1, 2]));
        assert!(!seen.changed(7, &[1, 2]));
        assert!(seen.changed(7, &[2]));
        assert!(seen.changed(7, &[]));
        assert!(!seen.changed(7, &[]));
        assert!(seen.changed(8, &[]));
    }

    #[test]
    fn the_data_line_is_teams_x_data_or_webrtc_s_application_section() {
        let teams = "v=0\r\nm=audio 5 RTP/SAVP 111\r\nm=x-data 9 RTP/SAVP 127 126\r\n";
        assert_eq!(
            data_line(teams),
            Some(DataLine {
                kind: "x-data".into(),
                port: "9".into()
            })
        );
        let declined = "m=audio 5 RTP/SAVP 111\nm=application 0 UDP/DTLS/SCTP webrtc-datachannel\n";
        assert_eq!(data_line(declined).map(|d| d.port), Some("0".into()));
        assert_eq!(data_line("m=audio 5 RTP/SAVP 111\r\n"), None);
    }

    #[test]
    fn silence_fills_only_a_gap_longer_than_the_slack() {
        assert_eq!(silence_before(0, 0), 0);
        assert_eq!(silence_before(0, WAV_SLACK_SAMPLES), 0);
        assert_eq!(
            silence_before(1000, 1000 + WAV_SLACK_SAMPLES + 1),
            WAV_SLACK_SAMPLES + 1
        );
        // Ahead of the clock (a burst): written as it comes.
        assert_eq!(silence_before(96_000, 48_000), 0);
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("calling-probe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn a_flushed_wav_reads_whole_before_it_is_finished() {
        let path = temp("flushed.wav");
        let t0 = Instant::now();
        let mut track = WavTrack::create(&path, t0).unwrap();
        track.write(t0, &[100; 960]).unwrap();
        track.write(t0, &[-100; 960]).unwrap();
        track.flush().unwrap();
        // As a crash would leave it: the header already says 1920 samples.
        let read = hound::WavReader::open(&path).unwrap();
        assert_eq!(read.spec(), wav_spec());
        assert_eq!(read.duration(), 1920);
        track.write(t0, &[5; 960]).unwrap();
        let counts = track.finish().unwrap();
        assert_eq!(counts.samples, 2880);
        assert_eq!(counts.frames, 3);
        let mut read = hound::WavReader::open(&path).unwrap();
        assert_eq!(read.duration(), 2880);
        let samples: Vec<i16> = read.samples::<i16>().map(Result::unwrap).collect();
        assert_eq!(samples[0], 100);
        assert_eq!(samples[2879], 5);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_frame_after_a_long_gap_lands_at_its_arrival_time() {
        let path = temp("gap.wav");
        let t0 = Instant::now();
        let mut track = WavTrack::create(&path, t0).unwrap();
        track.write(t0 + Duration::from_secs(1), &[1; 960]).unwrap();
        let counts = track.finish().unwrap();
        assert_eq!(counts.padded, 48_000);
        assert_eq!(counts.samples, 48_960);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_tap_writes_its_frames_on_its_own_thread() {
        let path = temp("tap.wav");
        let t0 = Instant::now();
        let tap = WavTap::start(&path, t0).unwrap();
        tap.push(t0, vec![3; 960]);
        tap.push(t0, vec![4; 960]);
        let counts = tap.close();
        assert_eq!(
            (counts.frames, counts.samples, counts.dropped),
            (2, 1920, 0)
        );
        // Closed: frames go nowhere.
        tap.push(t0, vec![5; 960]);
        assert_eq!(hound::WavReader::open(&path).unwrap().duration(), 1920);
        let _ = std::fs::remove_file(&path);
    }
}
