use super::{Frame, FrameSink, FrameSource, OpusDecoder, OpusEncoder};
use crate::{OpusPacket, Result};
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// What a tap is handed: each frame as it was encoded, or each packet's frames as they were
/// decoded (moved there once the stage is done with them, never copied). It runs on the audio
/// task and must not block: the transcript probe's hands its frames to a bounded queue
/// ([`crate::probe::WavTap`]).
pub type FrameTap = Arc<dyn Fn(Frame) + Send + Sync>;

/// Channel depth between stages: one second of audio.
const DEPTH: usize = 50;

/// Pull frames from `source`, Opus-encode them, and hand the packets out. The task ends (and
/// the channel closes) when the source ends or the receiver is dropped. Needs a tokio runtime.
///
/// A source that is not tied to a clock (tone, file) should be wrapped in
/// [`Paced`](super::Paced) when the packets go out live.
pub fn spawn_capture_encoder<S>(source: S) -> mpsc::Receiver<OpusPacket>
where
    S: FrameSource + 'static,
{
    spawn_capture_encoder_tapped(source, None)
}

/// [`spawn_capture_encoder`], each frame handed to `tap` once encoded.
pub fn spawn_capture_encoder_tapped<S>(
    mut source: S,
    tap: Option<FrameTap>,
) -> mpsc::Receiver<OpusPacket>
where
    S: FrameSource + 'static,
{
    let (tx, rx) = mpsc::channel(DEPTH);
    tokio::spawn(async move {
        let mut encoder = match OpusEncoder::new() {
            Ok(e) => e,
            Err(e) => {
                tracing::error!("audio capture: {e}");
                return;
            }
        };
        while let Some(frame) = source.next_frame().await {
            let encoded = encoder.encode(&frame);
            if let Some(tap) = &tap {
                tap(frame);
            }
            match encoded {
                Ok(packet) => {
                    if tx.send(packet).await.is_err() {
                        break;
                    }
                }
                Err(e) => tracing::warn!("audio capture: dropping frame: {e}"),
            }
        }
    });
    rx
}

/// Decode packets from `packets` into `sink`. An empty packet means "one packet lost" (the
/// media layer's reordering says so for a gap in the sequence): the losses before a packet are
/// concealed when it comes, as long as it (see [`OpusDecoder::recover`]: the last one rebuilt
/// from the packet's in-band FEC), and losses at the very end are not played. A 40 or 60 ms
/// packet of a meeting's media server gives two or three frames. A packet that does not decode
/// is skipped: SRTP authenticated it, so it is not damaged audio but something else on the
/// line, and concealing it added 20 ms that never was (the playout fell behind and dropped real
/// speech). When `packets` closes the sink is finished and the result is returned through the
/// handle.
pub fn spawn_decoder_playback<K>(
    packets: mpsc::Receiver<OpusPacket>,
    sink: K,
) -> JoinHandle<Result<()>>
where
    K: FrameSink + 'static,
{
    spawn_decoder_playback_tapped(packets, sink, None)
}

/// [`spawn_decoder_playback`], what each packet decodes to (concealment included) handed to
/// `tap` once written to the sink.
pub fn spawn_decoder_playback_tapped<K>(
    mut packets: mpsc::Receiver<OpusPacket>,
    mut sink: K,
    tap: Option<FrameTap>,
) -> JoinHandle<Result<()>>
where
    K: FrameSink + 'static,
{
    tokio::spawn(async move {
        let mut decoder = OpusDecoder::new()?;
        let mut skipped = 0u64;
        // The audio a packet decodes to, and how often that changed: a meeting's media server
        // sends 40 or 60 ms, which the playout has to be deep enough for.
        let (mut packet_len, mut changes) = (0usize, 0u64);
        // Packets lost just before the next one, and the concealment so far (for the log).
        let (mut lost, mut concealed) = (0usize, Concealed::default());
        while let Some(packet) = packets.recv().await {
            if packet.is_empty() {
                lost += 1;
                continue;
            }
            if lost > 0 {
                match decoder.recover(std::mem::take(&mut lost), &packet) {
                    Ok(pcm) => {
                        concealed.saw(pcm.len());
                        for frame in pcm.chunks(crate::FRAME_SAMPLES) {
                            sink.write_frame(frame).await?;
                        }
                        if let Some(tap) = tap.as_ref().filter(|_| !pcm.is_empty()) {
                            tap(pcm);
                        }
                    }
                    Err(e) => tracing::debug!("audio playback: nothing concealed: {e}"),
                }
            }
            let pcm = match decoder.decode(&packet) {
                Ok(f) => f,
                Err(e) => {
                    skipped += 1;
                    crate::diag::decode_error();
                    // The 1st, 2nd, 4th, 8th...: a steady stream of them does not flood the log.
                    if skipped.is_power_of_two() {
                        tracing::warn!(
                            "audio playback: skipping a packet that does not decode ({skipped} so far): {e}"
                        );
                    }
                    continue;
                }
            };
            if !pcm.is_empty() && pcm.len() != packet_len {
                packet_len = pcm.len();
                changes += 1;
                crate::diag::packet_ms(
                    u32::try_from(packet_len * 1000 / crate::SAMPLE_RATE as usize).unwrap_or(0),
                );
                if changes.is_power_of_two() {
                    tracing::info!(
                        packet_ms = packet_len * 1000 / crate::SAMPLE_RATE as usize,
                        changes,
                        "audio playback: packets decode to"
                    );
                }
            }
            // A 40 or 60 ms packet is two or three frames; the sink takes 20 ms at a time.
            for frame in pcm.chunks(crate::FRAME_SAMPLES) {
                sink.write_frame(frame).await?;
            }
            if let Some(tap) = tap.as_ref().filter(|_| !pcm.is_empty()) {
                tap(pcm);
            }
        }
        sink.finish().await
    })
}

/// The concealment of lost packets so far: each one goes to [`crate::diag`], and the log hears
/// of the 1st, 2nd, 4th, 8th...
#[derive(Default)]
struct Concealed {
    times: u64,
    ms: u64,
}

impl Concealed {
    fn saw(&mut self, samples: usize) {
        let ms = (samples * 1000 / crate::SAMPLE_RATE as usize) as u64;
        self.times += 1;
        self.ms += ms;
        crate::diag::concealed(ms);
        if self.times.is_power_of_two() {
            tracing::info!(
                times = self.times,
                concealed_ms = self.ms,
                "audio playback: concealed lost packets"
            );
        }
    }
}
