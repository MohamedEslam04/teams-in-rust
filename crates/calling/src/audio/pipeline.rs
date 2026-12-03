use super::{FrameSink, FrameSource, OpusDecoder, OpusEncoder};
use crate::{OpusPacket, Result};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// Channel depth between stages: one second of audio.
const DEPTH: usize = 50;

/// Pull frames from `source`, Opus-encode them, and hand the packets out. The task ends (and
/// the channel closes) when the source ends or the receiver is dropped. Needs a tokio runtime.
///
/// A source that is not tied to a clock (tone, file) should be wrapped in
/// [`Paced`](super::Paced) when the packets go out live.
pub fn spawn_capture_encoder<S>(mut source: S) -> mpsc::Receiver<OpusPacket>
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
            match encoder.encode(&frame) {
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

/// Decode packets from `packets` into `sink`. An empty packet means "lost" and is concealed as
/// one 20 ms frame; a 40 or 60 ms packet of a meeting's media server gives two or three. A packet
/// that does not decode is skipped: SRTP authenticated it, so it is not damaged audio but
/// something else on the line, and concealing it added 20 ms that never was (the playout fell
/// behind and dropped real speech). When `packets` closes the sink is finished and the result
/// is returned through the handle.
pub fn spawn_decoder_playback<K>(
    mut packets: mpsc::Receiver<OpusPacket>,
    mut sink: K,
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
        while let Some(packet) = packets.recv().await {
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
        }
        sink.finish().await
    })
}
