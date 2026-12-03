//! Runs the `ironteams-whisper` helper (design sections 1 and 5): one process per job, PCM in on
//! stdin, one JSON object per line out on stdout. The line format is the helper's protocol in
//! `tools/whisper-helper/EGM.md`; this module only parses it.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Windows: `CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS`. `voice::no_console` sets the same
/// flag; `stt` may not depend on `voice`.
#[cfg(windows)]
const WINDOWS_FLAGS: u32 = 0x0800_0000 | 0x0000_4000;

/// Unix niceness of a helper process.
#[cfg(unix)]
const NICE: libc::c_int = 5;

/// How long `--version` may take before the helper counts as hung.
const VERSION_TIMEOUT: Duration = Duration::from_secs(15);
/// `--list-devices` initialises the GPU runtime, which can be slow.
const DEVICES_TIMEOUT: Duration = Duration::from_secs(30);
/// PCM is written to the helper in pieces of this many samples.
const WRITE_PIECE: usize = 16 * 1024;

/// Where a job runs. `Gpu(n)` is the `index` of a [`GpuInfo`] from [`list_devices`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Device {
    Cpu,
    Gpu(u32),
}

/// What one job runs: the installed files, where, and with how many threads.
#[derive(Debug, Clone)]
pub struct JobSpec {
    pub helper: PathBuf,
    pub model: PathBuf,
    pub vad_model: PathBuf,
    pub device: Device,
    pub threads: usize,
    /// Beam search width; `None` is greedy decoding. Only the accuracy run (gate D8) sets it.
    pub beam_size: Option<u32>,
}

/// One transcribed stretch of the audio, with times in the original audio.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub i: u32,
    pub t0_ms: i64,
    pub t1_ms: i64,
    pub text: String,
    /// Mean token probability of the segment.
    pub p: f32,
    pub no_speech: f32,
}

/// What a job reports, in the order it happens. `Exited` is always last.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Ready {
        load_ms: u64,
    },
    Segment(Segment),
    /// The share of the audio done, 0 to 100.
    Progress(u8),
    /// `speech_ms` is 0 when VAD found no speech. `mean_p` is the mean over all tokens.
    Done {
        speech_ms: i64,
        mean_p: f32,
    },
    Error {
        code: String,
        msg: String,
    },
    /// The process ended; the exit code, `None` when a signal ended it.
    Exited(Option<i32>),
}

/// One GPU the helper's `--list-devices` reports.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuInfo {
    pub index: u32,
    pub name: String,
    pub integrated: bool,
    pub mem_mb: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error("the helper program was not found")]
    NotFound,
    #[error("could not run the helper: {0}")]
    Io(#[from] std::io::Error),
    #[error("the helper broke the protocol: {0}")]
    Protocol(String),
}

/// Starts jobs.
pub struct Runner;

impl Runner {
    /// Spawns the helper and starts sending it `pcm16k` (16 kHz mono). The helper loads its model
    /// first, so the load overlaps the caller's decoding and resampling; nothing here waits for it.
    ///
    /// Events come from [`Job::recv_timeout`] while the process runs, not after it ends.
    pub fn start(spec: &JobSpec, pcm16k: Vec<f32>) -> Result<Job, RunError> {
        let (job, stdin) = spawn(spec)?;
        thread::spawn(move || write_pcm(stdin, &pcm16k));
        Ok(job)
    }

    /// Spawns the helper before its audio exists (dictation's "loaded spare"): it loads its model
    /// and prints `ready`, then waits on stdin until [`Feed::send`] gives it the audio. Dropping
    /// the [`Job`] kills it, fed or not.
    pub fn start_spare(spec: &JobSpec) -> Result<(Job, Feed), RunError> {
        let (job, stdin) = spawn(spec)?;
        Ok((job, Feed { stdin }))
    }
}

/// The stdin of a spare helper: the audio goes in once, then stdin closes.
pub struct Feed {
    stdin: ChildStdin,
}

impl Feed {
    /// Writes `pcm16k` (16 kHz mono) from a thread of its own and closes stdin, so the caller
    /// never waits on the pipe.
    pub fn send(self, pcm16k: Vec<f32>) {
        let stdin = self.stdin;
        thread::spawn(move || write_pcm(stdin, &pcm16k));
    }
}

/// Spawns the helper with its pipes and the thread that reads its events; the caller writes the
/// PCM to the stdin it gets back.
fn spawn(spec: &JobSpec) -> Result<(Job, ChildStdin), RunError> {
    let mut cmd = command(&spec.helper);
    cmd.args(job_args(spec))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut child = cmd.spawn().map_err(spawn_error)?;
    tracing::info!(
        device = ?spec.device,
        threads = spec.threads,
        beam = ?spec.beam_size,
        "stt: helper started"
    );
    let started = Instant::now();
    lower_priority(&child);
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let (Some(stdin), Some(stdout)) = (stdin, stdout) else {
        let _ = child.kill();
        let _ = child.wait();
        tracing::warn!("stt: the helper's pipes were not opened");
        return Err(RunError::Protocol(
            "the helper's pipes were not opened".into(),
        ));
    };
    let child = Arc::new(Mutex::new(child));
    let (tx, rx) = mpsc::channel();

    let reader_child = Arc::clone(&child);
    thread::spawn(move || {
        let mut open = true;
        pump(stdout, |event| {
            open = tx.send(event).is_ok();
            open
        });
        let code = reap(&reader_child);
        let elapsed_ms = started.elapsed().as_millis() as u64;
        if code == Some(0) {
            tracing::info!(elapsed_ms, "stt: helper exited normally");
        } else {
            // A cancelled job or an unused spare is killed, so its code is a signal or none.
            tracing::info!(
                ?code,
                elapsed_ms,
                "stt: helper ended with a non-zero code or a kill"
            );
        }
        if open {
            let _ = tx.send(Event::Exited(code));
        }
    });
    Ok((Job { child, rx }, stdin))
}

/// A running helper process. Dropping it kills the process.
pub struct Job {
    child: Arc<Mutex<Child>>,
    rx: Receiver<Event>,
}

impl Job {
    /// The next event. After `Exited` the channel is closed and this answers `Disconnected`.
    pub fn recv_timeout(&self, d: Duration) -> Result<Event, RecvTimeoutError> {
        self.rx.recv_timeout(d)
    }

    /// Kills the process. `Exited` still arrives, after any events already sent.
    pub fn cancel(&mut self) {
        kill(&self.child);
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        kill(&self.child);
    }
}

/// `--version`: what the helper prints, trimmed (`ironteams-whisper 1.9.6-1`).
pub fn version(helper: &Path) -> Result<String, RunError> {
    let (code, out) = capture(helper, &["--version"], VERSION_TIMEOUT)?;
    if code != Some(0) {
        tracing::warn!(?code, "stt: helper --version failed");
        return Err(RunError::Protocol(format!(
            "--version exited with {code:?}"
        )));
    }
    Ok(out.trim().to_owned())
}

/// `--list-devices`: the GPUs a GPU build can use. An `error` line, or a non-zero exit (4 when the
/// GPU runtime is missing), is an error.
pub fn list_devices(helper: &Path) -> Result<Vec<GpuInfo>, RunError> {
    let (code, out) = capture(helper, &["--list-devices"], DEVICES_TIMEOUT)?;
    let listed = devices_from(&out, code);
    match &listed {
        Ok(devices) => tracing::info!(count = devices.len(), "stt: GPUs listed by the helper"),
        Err(err) => tracing::warn!(%err, "stt: listing GPUs failed"),
    }
    listed
}

/// Threads for a job: two thirds of the logical cores, at most 8 and at least 1; halved (at least
/// 1) during a call.
pub fn threads_for(logical: usize, in_call: bool) -> usize {
    let n = (logical * 2 / 3).clamp(1, 8);
    if in_call { (n / 2).max(1) } else { n }
}

/// How long a job may run: the audio's length × the measured seconds per second of audio × 3,
/// plus 30 s.
pub fn deadline(audio_ms: u64, secs_per_audio_sec: f32) -> Duration {
    let speed = if secs_per_audio_sec.is_finite() {
        f64::from(secs_per_audio_sec).max(0.0)
    } else {
        0.0
    };
    Duration::from_secs_f64(audio_ms as f64 / 1000.0 * speed * 3.0 + 30.0)
}

fn job_args(spec: &JobSpec) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "--model".into(),
        spec.model.clone().into(),
        "--vad-model".into(),
        spec.vad_model.clone().into(),
        "--threads".into(),
        spec.threads.max(1).to_string().into(),
    ];
    match spec.device {
        Device::Cpu => args.push("--cpu".into()),
        Device::Gpu(n) => args.extend(["--device".into(), n.to_string().into()]),
    }
    args.extend(["--language".into(), "ar".into()]);
    if let Some(beam) = spec.beam_size {
        args.extend(["--beam-size".into(), beam.to_string().into()]);
    }
    args
}

/// A command for the helper with no console window and stderr discarded, so an unread pipe cannot
/// block it.
fn command(helper: &Path) -> Command {
    let mut cmd = Command::new(helper);
    cmd.stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(WINDOWS_FLAGS);
    }
    cmd
}

fn spawn_error(e: std::io::Error) -> RunError {
    if e.kind() == std::io::ErrorKind::NotFound {
        tracing::warn!("stt: the helper program was not found");
        RunError::NotFound
    } else {
        tracing::warn!(err = %e, "stt: the helper could not be started");
        RunError::Io(e)
    }
}

/// Windows sets the priority at creation (`WINDOWS_FLAGS`); Unix lowers it right after spawn. It
/// is best effort: a failure only makes the helper compete harder with the app.
fn lower_priority(child: &Child) {
    #[cfg(unix)]
    {
        // SAFETY: `setpriority` only reads its integer arguments.
        let rc = unsafe { libc::setpriority(libc::PRIO_PROCESS, child.id(), NICE) };
        if rc != 0 {
            tracing::debug!("could not lower the helper's priority");
        }
    }
    #[cfg(not(unix))]
    let _ = child;
}

/// Sends the samples as little-endian `f32`, then closes stdin. The helper reads to end of input.
/// A closed pipe (the process was killed or exited early) just ends the thread.
fn write_pcm(mut stdin: ChildStdin, pcm: &[f32]) {
    let mut bytes = Vec::with_capacity(WRITE_PIECE * 4);
    for piece in pcm.chunks(WRITE_PIECE) {
        bytes.clear();
        for s in piece {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        if stdin.write_all(&bytes).is_err() {
            tracing::debug!("stt: the helper closed its input early");
            return;
        }
    }
    if let Err(err) = stdin.flush() {
        tracing::debug!(%err, "stt: flushing the helper's input failed");
    }
}

fn kill(child: &Mutex<Child>) {
    if let Ok(mut c) = child.lock()
        && let Err(err) = c.kill()
    {
        // Normal when the helper had already exited.
        tracing::debug!(%err, "stt: killing the helper failed");
    }
}

/// Waits for the process to end without holding the lock, so `cancel` can still kill it.
fn reap(child: &Mutex<Child>) -> Option<i32> {
    loop {
        let status = match child.lock() {
            Ok(mut c) => c.try_wait(),
            Err(_) => return None,
        };
        match status {
            Ok(Some(s)) => return s.code(),
            Ok(None) => thread::sleep(Duration::from_millis(5)),
            Err(err) => {
                tracing::warn!(%err, "stt: waiting for the helper failed");
                return None;
            }
        }
    }
}

/// Reads `r` line by line and calls `emit` for every event. A line is parsed only once it is
/// complete, so a read that ends inside a multi-byte character is harmless. Stops when `emit`
/// answers `false` (the receiver is gone) or at end of input.
fn pump(r: impl Read, mut emit: impl FnMut(Event) -> bool) {
    let mut r = BufReader::new(r);
    let mut line = Vec::new();
    loop {
        line.clear();
        match r.read_until(b'\n', &mut line) {
            Ok(0) => return,
            Err(err) => {
                tracing::warn!(%err, "stt: reading the helper's output failed");
                return;
            }
            Ok(_) => {}
        }
        let Some(Wire::Event(e)) = parse_line(&String::from_utf8_lossy(&line)) else {
            continue;
        };
        if !emit(e) {
            return;
        }
    }
}

/// Runs a helper for its output and waits at most `timeout`.
fn capture(
    helper: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<(Option<i32>, String), RunError> {
    let mut child = command(helper)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(spawn_error)?;
    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(RunError::Protocol(
            "the helper's stdout was not opened".into(),
        ));
    };
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let limit = Instant::now() + timeout;
    let status = loop {
        match child.try_wait()? {
            Some(s) => break s,
            None if Instant::now() >= limit => {
                let _ = child.kill();
                let _ = child.wait();
                tracing::warn!(
                    timeout_s = timeout.as_secs(),
                    "stt: the helper did not answer in time"
                );
                return Err(RunError::Protocol(format!(
                    "no answer within {} s",
                    timeout.as_secs()
                )));
            }
            None => thread::sleep(Duration::from_millis(10)),
        }
    };
    let out = reader.join().unwrap_or_else(|_| {
        tracing::warn!("stt: the thread reading the helper's output panicked");
        Vec::new()
    });
    Ok((status.code(), String::from_utf8_lossy(&out).into_owned()))
}

/// The answer of `--list-devices`: `device` lines, then `done`; an `error` line is an error.
fn devices_from(out: &str, code: Option<i32>) -> Result<Vec<GpuInfo>, RunError> {
    let mut devices = Vec::new();
    for line in out.lines() {
        match parse_line(line) {
            Some(Wire::Device(d)) => devices.push(d),
            Some(Wire::Event(Event::Error { code, msg })) => {
                return Err(RunError::Protocol(format!("{code}: {msg}")));
            }
            _ => {}
        }
    }
    if code != Some(0) {
        return Err(RunError::Protocol(format!(
            "--list-devices exited with {code:?}"
        )));
    }
    Ok(devices)
}

/// A parsed line: an event of a job, or a device of `--list-devices`.
#[derive(Debug, PartialEq)]
enum Wire {
    Event(Event),
    Device(GpuInfo),
}

#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum Line {
    Ready {
        load_ms: u64,
    },
    Segment {
        i: u32,
        t0_ms: i64,
        t1_ms: i64,
        text: String,
        #[serde(default)]
        p: f32,
        #[serde(default)]
        no_speech: f32,
    },
    Progress {
        pct: u8,
    },
    // `--list-devices` ends with a bare `done`.
    Done {
        #[serde(default)]
        speech_ms: i64,
        #[serde(default)]
        mean_p: f32,
    },
    Error {
        code: String,
        msg: String,
    },
    Device {
        i: u32,
        name: String,
        #[serde(default)]
        integrated: bool,
        #[serde(default)]
        mem_mb: u64,
    },
}

const KNOWN_TYPES: [&str; 6] = ["ready", "segment", "progress", "done", "error", "device"];

/// Parses one complete line. `None` for a blank line, an unknown `t` (a newer helper may send more
/// types) and a damaged line (logged).
fn parse_line(line: &str) -> Option<Wire> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let value: serde_json::Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!("helper line is not JSON: {e}");
            return None;
        }
    };
    let known = value
        .get("t")
        .and_then(|t| t.as_str())
        .is_some_and(|t| KNOWN_TYPES.contains(&t));
    if !known {
        return None;
    }
    let parsed: Line = match serde_json::from_value(value) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!("helper line has the wrong fields: {e}");
            return None;
        }
    };
    Some(match parsed {
        Line::Ready { load_ms } => Wire::Event(Event::Ready { load_ms }),
        Line::Segment {
            i,
            t0_ms,
            t1_ms,
            text,
            p,
            no_speech,
        } => Wire::Event(Event::Segment(Segment {
            i,
            t0_ms,
            t1_ms,
            text,
            p,
            no_speech,
        })),
        Line::Progress { pct } => Wire::Event(Event::Progress(pct.min(100))),
        Line::Done { speech_ms, mean_p } => Wire::Event(Event::Done { speech_ms, mean_p }),
        Line::Error { code, msg } => Wire::Event(Event::Error { code, msg }),
        Line::Device {
            i,
            name,
            integrated,
            mem_mb,
        } => Wire::Device(GpuInfo {
            index: i,
            name,
            integrated,
            mem_mb,
        }),
    })
}

#[cfg(test)]
pub(crate) mod testing {
    //! Entry points the unit tests in `tests.rs` use; the parsers are private.
    use super::*;

    pub fn parse_event(line: &str) -> Option<Event> {
        match parse_line(line)? {
            Wire::Event(e) => Some(e),
            Wire::Device(_) => None,
        }
    }

    pub fn events_from(r: impl Read) -> Vec<Event> {
        let mut out = Vec::new();
        pump(r, |e| {
            out.push(e);
            true
        });
        out
    }

    pub fn devices(out: &str, code: Option<i32>) -> Result<Vec<GpuInfo>, RunError> {
        devices_from(out, code)
    }

    pub fn args(spec: &JobSpec) -> Vec<String> {
        job_args(spec)
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }
}
