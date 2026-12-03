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
use std::process::{Child, Command, Stdio};

/// `pactl` with a plain-C locale; its standard output, or `None` when it is missing, cannot reach
/// a server or fails.
fn pactl(args: &[&str]) -> Option<String> {
    let out = match Command::new("pactl").args(args).env("LC_ALL", "C").output() {
        Ok(out) => out,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            tracing::debug!("devices: pactl is not installed, no sound server listing");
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
