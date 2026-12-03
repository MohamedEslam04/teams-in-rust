use std::collections::VecDeque;

/// A call's playout starts once this many 20 ms frames are queued.
const PLAYOUT_PREFILL_FRAMES: usize = 3;
/// Above this many queued frames a call's playout drops the oldest audio.
const PLAYOUT_MAX_FRAMES: usize = 10;

/// Playout buffer between the decoder and an output device callback.
///
/// Playback starts only once `prefill` frames are queued, so small arrival jitter does not
/// cause stutter. When the device asks for more than is queued, the shortfall is filled with
/// silence and the buffer re-primes (an *underrun*). Above `max` frames the oldest audio is
/// dropped, which bounds latency when the network delivers a burst.
///
/// Units are interleaved samples of the *device* format; `frame_len` is one 20 ms frame of it.
pub struct JitterBuffer {
    queue: VecDeque<i16>,
    frame_len: usize,
    prefill: usize,
    max: usize,
    playing: bool,
    underruns: usize,
    dropped: usize,
}

impl JitterBuffer {
    pub fn new(frame_len: usize, prefill_frames: usize, max_frames: usize) -> Self {
        Self {
            queue: VecDeque::new(),
            frame_len,
            prefill: prefill_frames * frame_len,
            max: max_frames.max(prefill_frames) * frame_len,
            playing: false,
            underruns: 0,
            dropped: 0,
        }
    }

    /// The playout buffer of a call's speaker, for a device whose 20 ms frame is `frame_len`
    /// interleaved samples.
    pub fn for_playout(frame_len: usize) -> Self {
        Self::new(frame_len, PLAYOUT_PREFILL_FRAMES, PLAYOUT_MAX_FRAMES)
    }

    pub fn push(&mut self, samples: &[i16]) {
        self.queue.extend(samples);
        if self.queue.len() > self.max {
            let excess = self.queue.len() - self.max;
            self.queue.drain(..excess);
            self.dropped += excess;
        }
    }

    /// Fill `out` from the queue, padding with silence while priming or on underrun.
    pub fn pop_into(&mut self, out: &mut [i16]) {
        if !self.playing && self.queue.len() >= self.prefill.max(1) {
            self.playing = true;
        }
        if !self.playing {
            out.fill(0);
            return;
        }
        let n = out.len().min(self.queue.len());
        for (o, s) in out.iter_mut().zip(self.queue.drain(..n)) {
            *o = s;
        }
        if n < out.len() {
            out[n..].fill(0);
            self.playing = false;
            self.underruns += 1;
        }
    }

    pub fn buffered(&self) -> usize {
        self.queue.len()
    }

    pub fn underruns(&self) -> usize {
        self.underruns
    }

    pub fn dropped_samples(&self) -> usize {
        self.dropped
    }

    #[allow(dead_code)]
    pub(crate) fn frame_len(&self) -> usize {
        self.frame_len
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FRAME_SAMPLES;

    /// Plays a meeting through a call's playout buffer for `secs` seconds and returns it: the
    /// media server's 60 ms packets (three frames written at once) arrive up to 20 ms late,
    /// and a sound server's output callback takes `callback` mono samples at a time. Times are
    /// in samples at 48 kHz; at the same instant a packet goes in before the callback.
    fn play_meeting(callback: usize, start: usize, secs: usize) -> JitterBuffer {
        let mut jb = JitterBuffer::for_playout(FRAME_SAMPLES);
        // (when, is the device's callback): `false` sorts first.
        let mut events: Vec<(usize, bool)> = Vec::new();
        for k in 0..secs * 1000 / 60 {
            let late_ms = (k * 37 % 11) * 2;
            events.push((k * 2880 + late_ms * 48, false));
        }
        let mut t = start;
        while t < secs * 48_000 {
            events.push((t, true));
            t += callback;
        }
        events.sort();
        let mut out = vec![0i16; callback];
        for (_, is_callback) in events {
            if is_callback {
                jb.pop_into(&mut out);
            } else {
                for _ in 0..3 {
                    jb.push(&[1; FRAME_SAMPLES]);
                }
            }
        }
        jb
    }

    /// Live 2026-12-03, a meeting of five: everyone's voice had small clicks at intervals. A
    /// meeting's media server sends 60 ms packets, and a sound server (PulseAudio, PipeWire)
    /// asks for its period, ~43 ms here, per callback. Playout started at 60 ms queued, one
    /// packet, whatever the callback takes: just before each packet the queue ran to nothing,
    /// so a packet a few ms later than the one before cut the audio to silence (an underrun, a
    /// click) and the buffer primed again at the same too-small depth, to run dry again.
    #[test]
    fn a_meetings_late_packets_do_not_keep_cutting_the_playout() {
        for start in [0, 17, 500, 1_500] {
            let jb = play_meeting(2048, start, 60);
            assert!(
                jb.underruns() <= 1,
                "start {start}: {} underruns in a minute",
                jb.underruns()
            );
            assert_eq!(jb.dropped_samples(), 0, "start {start}");
        }
    }
}
