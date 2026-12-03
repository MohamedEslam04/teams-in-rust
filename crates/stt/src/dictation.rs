//! Dictation in the message box: the parts that need neither the microphone nor the UI.
//!
//! The app records the user, cuts the audio at their pauses ([`Cutter`]), resamples each part to
//! 16 kHz and hands it to a [`Session`]. The session runs one helper process per part: a "loaded
//! spare" started while the user is still speaking, so the model load is not on the path from a
//! pause to its text, and started only once the part before has finished, so one model runs at a
//! time. The parts' texts are filtered ([`keep`]) and joined ([`join`]) into what the app puts in
//! the message box when the user stops. The helper is unchanged: each part is an ordinary job.

use std::collections::VecDeque;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use crate::rules;
use crate::runner::{self, Event, Feed, Job, JobSpec, RunError, Runner, Segment};

// The cut policy. Provisional: scripts/dictation-stage0.py uses the same values, and they change
// once it has been run on real speech.

/// The energy is measured over frames of this length.
pub const FRAME_MS: u32 = 20;
/// A quiet stretch this long is a pause...
pub const PAUSE_MS: u32 = 600;
/// ... and closes a part once the part is at least this long.
pub const MIN_PART_MS: u32 = 3_500;
/// A part never gets longer: it is cut at its quietest moment near this length.
pub const MAX_PART_MS: u32 = 8_000;
/// Where that quietest moment is looked for: the end of the part...
const QUIET_SEARCH_MS: u32 = 1_500;
/// ... in windows of this length.
const QUIET_WINDOW_MS: u32 = 200;
/// Silence before speech is dropped, but for this much in front of it.
const PRE_ROLL_MS: u32 = 300;
/// A frame below this level (RMS of samples in -1.0..=1.0) is quiet whatever the noise.
const QUIET_LEVEL: f32 = 0.01;
/// A frame is loud above this many times the noise floor...
const NOISE_FACTOR: f32 = 2.5;
/// ... which is the quietest frame of the last this many ms...
const NOISE_WINDOW_MS: u32 = 3_000;
/// ... but never above this, so a stretch of speech with no gap does not become its own floor.
const NOISE_MAX: f32 = 0.03;
/// The floor before any frame was measured.
const NOISE_START: f32 = 0.003;
/// Speech starts with this many loud frames in a row: a click is not speech.
const START_FRAMES: usize = 3;
/// What the helper reads.
const RATE: u64 = 16_000;

/// Cuts a stream of mono audio into parts at the speaker's pauses. A part closes at a pause of
/// [`PAUSE_MS`] once it is [`MIN_PART_MS`] long, cut in the middle of the pause, or at
/// [`MAX_PART_MS`] at the quietest [`QUIET_WINDOW_MS`] of its last [`QUIET_SEARCH_MS`]. Silence
/// before speech is not kept, so a silent stretch never becomes a part.
///
/// A frame is loud when its level passes both a fixed floor and [`NOISE_FACTOR`] times the noise
/// floor: the quietest frame of the last [`NOISE_WINDOW_MS`] (the gaps between words), at most
/// [`NOISE_MAX`]. A steady fan thus becomes the floor within a few seconds, while speech, which
/// has gaps, stays above it.
pub struct Cutter {
    /// Samples per frame.
    frame: usize,
    /// The open part: its whole frames, then the start of the next frame.
    buf: Vec<f32>,
    /// The level of each whole frame of `buf`.
    levels: Vec<f32>,
    loud: Vec<bool>,
    /// The open part has speech.
    speech: bool,
    /// Loud frames in a row, and quiet frames in a row, at the end of what was heard.
    loud_run: usize,
    quiet_run: usize,
    /// The levels of the last [`NOISE_WINDOW_MS`], whatever part they were in.
    recent: VecDeque<f32>,
}

impl Cutter {
    /// A cutter for audio at `rate` Hz.
    pub fn new(rate: u32) -> Cutter {
        Cutter {
            frame: (rate as usize * FRAME_MS as usize / 1000).max(1),
            buf: Vec::new(),
            levels: Vec::new(),
            loud: Vec::new(),
            speech: false,
            loud_run: 0,
            quiet_run: 0,
            recent: VecDeque::new(),
        }
    }

    /// Adds audio; the parts it closed, in order.
    pub fn push(&mut self, samples: &[f32]) -> Vec<Vec<f32>> {
        self.buf.extend_from_slice(samples);
        let mut parts = Vec::new();
        while (self.levels.len() + 1) * self.frame <= self.buf.len() {
            let k = self.levels.len();
            let chunk = &self.buf[k * self.frame..(k + 1) * self.frame];
            let rms = (chunk.iter().map(|s| s * s).sum::<f32>() / self.frame as f32).sqrt();
            let floor = self.recent.iter().copied().fold(f32::INFINITY, f32::min);
            let floor = if floor.is_finite() {
                floor.min(NOISE_MAX)
            } else {
                NOISE_START
            };
            let loud = rms >= QUIET_LEVEL.max(floor * NOISE_FACTOR);
            self.recent.push_back(rms);
            if self.recent.len() > Self::frames(NOISE_WINDOW_MS) {
                self.recent.pop_front();
            }
            self.levels.push(rms);
            self.loud.push(loud);
            if loud {
                self.loud_run += 1;
                self.quiet_run = 0;
            } else {
                self.loud_run = 0;
                self.quiet_run += 1;
            }
            if !self.speech {
                if self.loud_run >= START_FRAMES {
                    self.speech = true;
                } else if !loud {
                    self.trim_silence();
                }
                continue;
            }
            if let Some(at) = self.cut_at() {
                parts.push(self.split(at));
            }
        }
        parts
    }

    /// The open part, when it holds speech (the user stopped). The cutter starts empty again.
    pub fn flush(&mut self) -> Option<Vec<f32>> {
        let speech = self.speech;
        let part = std::mem::take(&mut self.buf);
        self.levels.clear();
        self.loud.clear();
        self.speech = false;
        self.loud_run = 0;
        self.quiet_run = 0;
        (speech && !part.is_empty()).then_some(part)
    }

    fn frames(ms: u32) -> usize {
        (ms / FRAME_MS) as usize
    }

    /// Where the open part closes now, in frames, if it does.
    fn cut_at(&self) -> Option<usize> {
        let len = self.levels.len();
        if self.quiet_run >= Self::frames(PAUSE_MS) && len >= Self::frames(MIN_PART_MS) {
            return Some(len - self.quiet_run / 2);
        }
        if len < Self::frames(MAX_PART_MS) {
            return None;
        }
        let window = Self::frames(QUIET_WINDOW_MS).max(1);
        let from = len.saturating_sub(Self::frames(QUIET_SEARCH_MS));
        let mut best: Option<(f32, usize)> = None;
        for w in from..=len.saturating_sub(window) {
            let sum: f32 = self.levels[w..w + window].iter().sum();
            if best.is_none_or(|(b, _)| sum < b) {
                best = Some((sum, w + window / 2));
            }
        }
        Some(best.map_or(len, |(_, at)| at))
    }

    /// Closes the part before frame `at`; the rest stays open.
    fn split(&mut self, at: usize) -> Vec<f32> {
        let part = self.drain(at);
        self.speech = self.loud.iter().any(|l| *l);
        self.quiet_run = self.loud.iter().rev().take_while(|l| !**l).count();
        if !self.speech {
            self.trim_silence();
        }
        part
    }

    /// Before speech: only the last [`PRE_ROLL_MS`] stay.
    fn trim_silence(&mut self) {
        let keep = Self::frames(PRE_ROLL_MS);
        if self.levels.len() > keep {
            let n = self.levels.len() - keep;
            self.drain(n);
        }
    }

    fn drain(&mut self, frames: usize) -> Vec<f32> {
        self.levels.drain(..frames);
        self.loud.drain(..frames);
        self.buf.drain(..frames * self.frame).collect()
    }
}

/// The parts' texts as one: each trimmed, runs of white space made one space, empty ones left
/// out, joined by a space.
pub fn join<'a>(texts: impl IntoIterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for t in texts {
        for word in t.split_whitespace() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(word);
        }
    }
    out
}

/// What dictation does with a segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keep {
    /// Nothing the user said: an empty text, or a text that is wholly a phrase of
    /// `hallucinations.txt`.
    Drop,
    /// Kept, but a rule of `rules::low` holds: the preview warns that it may be wrong.
    Low,
    Sure,
}

/// The dictation filter. Voice messages mark and never hide (D4); dictation inserts into a message
/// the user may send, so a segment that is only an invented closing line goes. A sentence that
/// merely contains such a phrase stays, marked.
pub fn keep(seg: &Segment) -> Keep {
    if rules::fold(&seg.text).is_empty() || rules::is_hallucination_line(&seg.text) {
        Keep::Drop
    } else if rules::low(seg) {
        Keep::Low
    } else {
        Keep::Sure
    }
}

/// A helper process that takes its audio after it started.
pub trait Process: Send {
    /// Gives the process its audio (16 kHz mono) and closes its input. Called once.
    fn feed(&mut self, pcm16k: Vec<f32>);
    /// The next event, waiting at most `wait`.
    fn next_event(&mut self, wait: Duration) -> Result<Event, RecvTimeoutError>;
}

/// A real helper started ahead of its audio ([`Runner::start_spare`]). Dropping it kills it.
pub struct Spare {
    job: Job,
    feed: Option<Feed>,
}

impl Spare {
    /// The [`Spawn`] of the app.
    pub fn start(spec: &JobSpec) -> Result<Box<dyn Process>, RunError> {
        let (job, feed) = Runner::start_spare(spec)?;
        Ok(Box::new(Spare {
            job,
            feed: Some(feed),
        }))
    }
}

impl Process for Spare {
    fn feed(&mut self, pcm16k: Vec<f32>) {
        if let Some(feed) = self.feed.take() {
            feed.send(pcm16k);
        }
    }

    fn next_event(&mut self, wait: Duration) -> Result<Event, RecvTimeoutError> {
        self.job.recv_timeout(wait)
    }
}

/// Starts a helper for a spec: [`Spare::start`], or a test's script.
pub type Spawn = Box<dyn FnMut(&JobSpec) -> Result<Box<dyn Process>, RunError> + Send>;

/// Timings of a session for the log: no text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stats {
    /// The first helper's model load.
    pub load_ms: Option<u64>,
    /// Each part that finished: its audio and the helper's time from its audio to `done`.
    pub parts: Vec<(u64, u64)>,
    /// From [`Session::stop`] to the last part's text.
    pub stop_to_done_ms: Option<u64>,
}

/// The part a helper runs.
struct Running {
    process: Box<dyn Process>,
    /// The audio, kept while another spec could run it again (a GPU run that fails goes again on
    /// the CPU).
    pcm: Option<Vec<f32>>,
    audio_ms: u64,
    segments: Vec<Segment>,
    fed: Instant,
    limit: Instant,
}

/// One dictation: the parts waiting, the one running, the spare helper and the texts so far.
/// No thread of its own: the caller calls [`Session::tick`] in a loop. Dropping it kills every
/// helper it started.
pub struct Session {
    /// The pick, then where it runs again after a failure (the CPU).
    specs: Vec<JobSpec>,
    at: usize,
    /// Seconds of helper time per second of audio, for each part's deadline.
    speed: f32,
    spawn: Spawn,
    spare: Option<Box<dyn Process>>,
    running: Option<Running>,
    waiting: VecDeque<Vec<f32>>,
    stopping: bool,
    stopped_at: Option<Instant>,
    failed: Option<String>,
    texts: Vec<String>,
    low: bool,
    skipped: u32,
    stats: Stats,
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

impl Session {
    /// A session that runs parts with `specs[0]`, and with the next spec after a failure.
    pub fn new(specs: Vec<JobSpec>, secs_per_audio_sec: f32, spawn: Spawn) -> Session {
        tracing::info!(
            specs = specs.len(),
            first = ?specs.first().map(|s| s.device),
            secs_per_audio_sec,
            "dictation: session started"
        );
        Session {
            failed: specs.is_empty().then(|| "no helper to run".to_owned()),
            specs,
            at: 0,
            speed: secs_per_audio_sec,
            spawn,
            spare: None,
            running: None,
            waiting: VecDeque::new(),
            stopping: false,
            stopped_at: None,
            texts: Vec::new(),
            low: false,
            skipped: 0,
            stats: Stats::default(),
        }
    }

    /// A part cut at a pause (16 kHz mono). Ignored once stopped.
    pub fn part(&mut self, pcm16k: Vec<f32>) {
        if !self.stopping && self.failed.is_none() && !pcm16k.is_empty() {
            self.waiting.push_back(pcm16k);
        }
    }

    /// No more parts come: the session finishes once the waiting ones have run.
    pub fn stop(&mut self) {
        if !self.stopping {
            self.stopping = true;
            self.stopped_at = Some(Instant::now());
        }
    }

    /// Every part has run (after [`Session::stop`]), or no helper could run.
    pub fn finished(&self) -> bool {
        self.failed.is_some()
            || (self.stopping && self.waiting.is_empty() && self.running.is_none())
    }

    /// Why no helper could run.
    pub fn failed(&self) -> Option<&str> {
        self.failed.as_deref()
    }

    /// Parts not done yet: waiting and running.
    pub fn left(&self) -> usize {
        self.waiting.len() + usize::from(self.running.is_some())
    }

    /// The text so far.
    pub fn text(&self) -> String {
        join(self.texts.iter().map(String::as_str))
    }

    /// Some kept text is marked by a rule (`Keep::Low`).
    pub fn uncertain(&self) -> bool {
        self.low
    }

    /// Parts with no speech, nothing left after the filter, or a helper failure.
    pub fn skipped(&self) -> u32 {
        self.skipped
    }

    pub fn stats(&self) -> &Stats {
        &self.stats
    }

    /// Moves the session on: starts a spare helper when none runs and more audio may come, gives
    /// the spare the next waiting part, and reads the running helper's events, waiting at most
    /// `wait` for one. Whether the text, the parts left or the failure changed.
    pub fn tick(&mut self, wait: Duration) -> bool {
        if self.finished() {
            self.spare = None;
            return false;
        }
        let mut changed = false;
        if self.running.is_none()
            && self.spare.is_none()
            && (!self.stopping || !self.waiting.is_empty())
        {
            match (self.spawn)(&self.specs[self.at]) {
                Ok(p) => self.spare = Some(p),
                Err(err) => {
                    self.give_up_spec(format!("the helper did not start: {err}"));
                    return true;
                }
            }
        }
        if self.running.is_none()
            && self.spare.is_some()
            && let Some(pcm) = self.waiting.pop_front()
            && let Some(mut process) = self.spare.take()
        {
            let audio_ms = pcm.len() as u64 * 1000 / RATE;
            let again = (self.at + 1 < self.specs.len()).then(|| pcm.clone());
            process.feed(pcm);
            let now = Instant::now();
            self.running = Some(Running {
                process,
                pcm: again,
                audio_ms,
                segments: Vec::new(),
                fed: now,
                limit: now + runner::deadline(audio_ms, self.speed),
            });
        }
        if let Some(r) = self.running.as_mut() {
            let mut outcome = None;
            let mut wait = wait;
            loop {
                if Instant::now() >= r.limit {
                    outcome = Some(Err("the part passed its deadline".to_owned()));
                    break;
                }
                match r.process.next_event(wait) {
                    Ok(Event::Ready { load_ms }) => {
                        self.stats.load_ms.get_or_insert(load_ms);
                    }
                    Ok(Event::Segment(s)) => r.segments.push(s),
                    Ok(Event::Progress(_)) => {}
                    Ok(Event::Done { speech_ms, .. }) => {
                        outcome = Some(Ok(speech_ms));
                        break;
                    }
                    Ok(Event::Error { code, msg }) => {
                        outcome = Some(Err(format!("{code}: {msg}")));
                        break;
                    }
                    Ok(Event::Exited(code)) => {
                        outcome = Some(Err(format!("the helper ended early ({code:?})")));
                        break;
                    }
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => {
                        outcome = Some(Err("the helper's output closed".to_owned()));
                        break;
                    }
                }
                wait = Duration::ZERO;
            }
            if let Some(outcome) = outcome
                && let Some(r) = self.running.take()
            {
                self.finish_part(r, outcome);
                changed = true;
            }
        } else if let Some(p) = self.spare.as_mut() {
            match p.next_event(wait) {
                Ok(Event::Ready { load_ms }) => {
                    self.stats.load_ms.get_or_insert(load_ms);
                }
                Ok(Event::Error { .. } | Event::Exited(_))
                | Err(RecvTimeoutError::Disconnected) => {
                    self.spare = None;
                    self.give_up_spec("the helper ended before its audio".to_owned());
                    changed = true;
                }
                Ok(_) | Err(RecvTimeoutError::Timeout) => {}
            }
        } else {
            std::thread::sleep(wait);
        }
        if self.finished() {
            self.spare = None;
            if self.stats.stop_to_done_ms.is_none()
                && let Some(at) = self.stopped_at
            {
                self.stats.stop_to_done_ms = Some(millis(at.elapsed()));
            }
        }
        changed
    }

    /// A part's helper ended: its kept text, a skip, or (after a failure on the pick) the part
    /// again on the next spec.
    fn finish_part(&mut self, r: Running, outcome: Result<i64, String>) {
        match outcome {
            Ok(speech_ms) => {
                tracing::debug!(
                    audio_ms = r.audio_ms,
                    wall_ms = millis(r.fed.elapsed()),
                    speech_ms,
                    segments = r.segments.len(),
                    "dictation: a part finished"
                );
                self.stats.parts.push((r.audio_ms, millis(r.fed.elapsed())));
                let mut kept = Vec::new();
                for s in &r.segments {
                    match keep(s) {
                        Keep::Drop => {}
                        Keep::Low => {
                            self.low = true;
                            kept.push(s.text.as_str());
                        }
                        Keep::Sure => kept.push(s.text.as_str()),
                    }
                }
                let text = join(kept);
                if speech_ms <= 0 || text.is_empty() {
                    self.skipped += 1;
                } else {
                    self.texts.push(text);
                }
            }
            Err(why) => {
                tracing::warn!(%why, "dictation: a part failed");
                match r.pcm {
                    Some(pcm) if self.at + 1 < self.specs.len() => {
                        self.at += 1;
                        self.waiting.push_front(pcm);
                    }
                    _ => self.skipped += 1,
                }
            }
        }
    }

    /// The helper of the current spec cannot run: the next spec, or the session fails.
    fn give_up_spec(&mut self, why: String) {
        tracing::warn!(%why, "dictation: the helper failed");
        if self.at + 1 < self.specs.len() {
            self.at += 1;
        } else {
            self.failed = Some(why);
            self.waiting.clear();
            self.running = None;
        }
    }
}

#[cfg(test)]
mod tests;
