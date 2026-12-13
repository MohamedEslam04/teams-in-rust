//! The sound server (PulseAudio, or PipeWire through its PulseAudio service) on Linux: its sinks
//! and sources by name through `pactl`, and pointing the next stream at one of them.
//!
//! Opening the raw ALSA cards of a machine that runs a sound server fights the server for them
//! (`snd_pcm_avail_delay failed … I/O error`) and plays nowhere near the user's chosen
//! Bluetooth earbuds. Streams go through the server instead: cpal opens the `pulse` ALSA PCM (or
//! the system default one, which is the server's on a desktop), and libpulse reads the sink or
//! source to use from `PULSE_SINK` / `PULSE_SOURCE` when the stream connects.

use crate::names::{node_device, parse_nodes, pulse_node};
use crate::{AudioDevice, Error, Result};
use std::io::Read;
use std::process::{Child, Command, Output, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How long one `pactl` may take. A sound server that does not answer made it wait for good,
/// and the devices are listed and opened as a call starts: the call waited with it.
const PACTL_DEADLINE: Duration = Duration::from_secs(2);

/// `pactl` with a plain-C locale; its standard output, or `None` when it is missing, cannot reach
/// a server, fails or takes longer than [`PACTL_DEADLINE`].
fn pactl(args: &[&str]) -> Option<String> {
    let mut cmd = Command::new("pactl");
    cmd.args(args).env("LC_ALL", "C");
    let out = match output_within(&mut cmd, PACTL_DEADLINE) {
        Ok(out) => out,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            tracing::debug!("devices: pactl is not installed, no sound server listing");
            return None;
        }
        Err(err) if err.kind() == std::io::ErrorKind::TimedOut => {
            tracing::warn!(%err, "devices: pactl did not answer, no sound server listing");
            return None;
        }
        Err(err) => {
            tracing::warn!(%err, "devices: pactl could not be run");
            return None;
        }
    };
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        tracing::warn!(
            status = %out.status,
            stderr = %stderr.trim(),
            "devices: pactl failed, no sound server listing"
        );
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Runs `cmd` to its end like [`Command::output`], but kills it (the child spawned here, by its
/// handle) once `deadline` has passed: the error is then [`std::io::ErrorKind::TimedOut`].
fn output_within(cmd: &mut Command, deadline: Duration) -> std::io::Result<Output> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Both pipes are read meanwhile: a child that fills one waits for it to be read.
    let stdout = child.stdout.take().map(read_all);
    let stderr = child.stderr.take().map(read_all);
    let until = Instant::now() + deadline;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("no answer within {deadline:?}"),
            ));
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let read = |h: Option<Option<JoinHandle<Vec<u8>>>>| {
        h.flatten().and_then(|h| h.join().ok()).unwrap_or_default()
    };
    Ok(Output {
        status,
        stdout: read(stdout),
        stderr: read(stderr),
    })
}

/// Everything `pipe` gives until it closes, read on a thread of its own (`None` when no thread
/// could be started: the pipe is then closed unread).
fn read_all(mut pipe: impl Read + Send + 'static) -> Option<JoinHandle<Vec<u8>>> {
    std::thread::Builder::new()
        .name("ironteams-pactl".into())
        .spawn(move || {
            let mut all = Vec::new();
            let _ = pipe.read_to_end(&mut all);
            all
        })
        .ok()
}

/// The server's sinks (`input` false) or sources, `None` when no server answers (the ALSA list
/// is used then).
pub(crate) fn list(input: bool) -> Option<Vec<AudioDevice>> {
    let json = pactl(&[
        "-f",
        "json",
        "list",
        if input { "sources" } else { "sinks" },
    ])?;
    let Some(nodes) = parse_nodes(&json) else {
        tracing::warn!(input, "devices: pactl listing could not be parsed");
        return None;
    };
    let default = pactl(&[if input {
        "get-default-source"
    } else {
        "get-default-sink"
    }])
    .map(|s| s.trim().to_owned());
    Some(
        nodes
            .iter()
            .map(|n| node_device(n, default.as_deref()))
            .collect(),
    )
}

/// Points the next stream of this direction at the node `id` names, or at the server's default
/// for `None`. Stays in force until the next call: the stream connects some moments after it is
/// opened.
pub(crate) fn route(id: Option<&str>, input: bool) {
    let var = if input { "PULSE_SOURCE" } else { "PULSE_SINK" };
    set_env(var, pulse_node(id));
}

/// Writes the process environment only when it would change: other threads (libpulse's, the
/// runtime's) read it, and rewriting it for nothing on every call would race them for no gain.
fn set_env(var: &str, value: Option<&str>) {
    let current = std::env::var(var).ok();
    match (value, current.as_deref()) {
        (Some(v), Some(c)) if v == c => {}
        (None, None) => {}
        // SAFETY: the only writers are these calls, one per stream opened; they are rare and
        // skipped when nothing changes, which keeps `setenv` clear of concurrent readers in
        // practice.
        (Some(v), _) => unsafe { std::env::set_var(var, v) },
        (None, Some(_)) => unsafe { std::env::remove_var(var) },
    }
}

/// What the default speaker plays (its monitor: every app's sound, ours included) as 48 kHz
/// mono `i16`, read from `parec` (the sound server's recorder, in the same package as `pactl`)
/// on a thread of its own, for "Include computer sound" while sharing. `on_samples` runs on
/// that thread. Dropping it stops the recorder.
pub struct MonitorCapture {
    child: Child,
}

/// Starts recording the default sink's monitor; see [`MonitorCapture`].
pub fn monitor_capture(
    mut on_samples: impl FnMut(&[i16]) + Send + 'static,
) -> Result<MonitorCapture> {
    // The default sink by name, else the server's own alias for its monitor.
    let device = pactl(&["get-default-sink"])
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .map_or_else(
            || "@DEFAULT_MONITOR@".to_owned(),
            |sink| format!("{sink}.monitor"),
        );
    let device_arg = format!("--device={device}");
    let mut child = Command::new("parec")
        .args([
            device_arg.as_str(),
            "--format=s16le",
            "--rate=48000",
            "--channels=1",
            "--latency-msec=20",
            "--client-name=IronTeams",
            "--stream-name=Computer sound",
        ])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            tracing::warn!(%e, "devices: parec could not be started, no computer sound");
            Error::Audio(format!("parec: {e}"))
        })?;
    let Some(mut out) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Error::Audio("parec: no output".into()));
    };
    tracing::info!(device = %device, "devices: computer sound capture started");
    let reader = std::thread::Builder::new()
        .name("ironteams-computer-sound".into())
        .spawn(move || {
            let mut buf = [0u8; 1920];
            let mut odd = None;
            loop {
                match out.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => on_samples(&s16le(&mut odd, &buf[..n])),
                }
            }
            tracing::info!("devices: computer sound capture ended");
        });
    if let Err(e) = reader {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Error::Audio(format!("computer sound reader: {e}")));
    }
    Ok(MonitorCapture { child })
}

impl Drop for MonitorCapture {
    fn drop(&mut self) {
        // The reader thread ends at the end of the output.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Little-endian 16-bit samples of `bytes`, with a byte left over from the read before
/// (`odd`) in front and one left over at the end kept there for the next.
fn s16le(odd: &mut Option<u8>, bytes: &[u8]) -> Vec<i16> {
    let mut all = Vec::with_capacity(bytes.len() + 1);
    all.extend(odd.take());
    all.extend_from_slice(bytes);
    let (pairs, rest) = all.as_chunks::<2>();
    *odd = rest.first().copied();
    pairs.iter().map(|&p| i16::from_le_bytes(p)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A command that does not answer is killed at the deadline instead of being waited for.
    #[test]
    fn a_command_that_hangs_is_given_up_at_the_deadline() {
        let started = Instant::now();
        let err =
            output_within(Command::new("sleep").arg("5"), Duration::from_millis(200)).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "waited {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_command_within_the_deadline_gives_its_output() {
        let out = output_within(
            Command::new("sh").args(["-c", "echo out; echo err >&2; exit 3"]),
            Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(out.stdout, b"out\n");
        assert_eq!(out.stderr, b"err\n");
        assert_eq!(out.status.code(), Some(3));
    }

    #[test]
    fn a_missing_command_is_not_found() {
        let err = output_within(
            &mut Command::new("ironteams-no-such-command"),
            Duration::from_secs(1),
        )
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn samples_are_little_endian_pairs_across_reads() {
        let mut odd = None;
        assert_eq!(s16le(&mut odd, &[0x01, 0x00, 0xff]), [1]);
        assert_eq!(odd, Some(0xff));
        assert_eq!(s16le(&mut odd, &[0xff, 0x00, 0x80]), [-1, -32768]);
        assert_eq!(odd, None);
        assert!(s16le(&mut odd, &[]).is_empty());
    }
}
