use std::collections::VecDeque;

/// A call's playout starts once this many 20 ms frames are queued, beyond the first 20 ms of
/// what the device's callback takes.
const PLAYOUT_PREFILL_FRAMES: usize = 3;
/// Each underrun raises that by a frame, up to this many: a network that once delivered later
/// than the buffer was deep gets the depth it needs.
const PLAYOUT_PREFILL_LIMIT_FRAMES: usize = 7;
/// Above this many queued frames a call's playout drops the oldest audio.
const PLAYOUT_MAX_FRAMES: usize = 15;
/// The audio faded out when the buffer runs dry and in when it plays again: an eighth of a
/// 20 ms frame, 2.5 ms. A cut from speech straight to silence (or back) is a click.
const FADE_DIVISOR: usize = 8;

/// Playout buffer between the decoder and an output device callback.
///
/// Playback starts only once `prefill` frames are queued, plus whatever the device's callback
/// takes beyond one frame (a sound server's period can be 40 ms or more), so small arrival
/// jitter does not cause stutter. When the device asks for more than is queued, the shortfall
/// is filled with silence and the buffer re-primes (an *underrun*), one frame deeper each time
/// up to its prefill limit. Above `max` frames the oldest audio is dropped, which bounds
/// latency when the network delivers a burst. The last 2.5 ms before an underrun fade out, and
/// the first 2.5 ms when playing starts (or starts again) fade in, so neither clicks.
///
/// Units are interleaved samples of the *device* format; `frame_len` is one 20 ms frame of it.
pub struct JitterBuffer {
    queue: VecDeque<i16>,
    frame_len: usize,
    prefill: usize,
    /// How far underruns may raise `prefill`.
    prefill_limit: usize,
    max: usize,
    playing: bool,
    underruns: usize,
    dropped: usize,
    /// Pushes that dropped audio above `max`.
    overflows: usize,
    /// The samples the device's last callback asked for.
    callback_len: usize,
    /// The fewest samples queued at a callback while playing, since [`stats`](Self::stats).
    low_water: Option<usize>,
    /// The next audio played comes after silence: fade it in.
    fade_in: bool,
}

/// What a playout buffer went through, for the log. Durations in ms; counts since it was made.
#[cfg_attr(not(feature = "devices"), allow(dead_code))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PlayoutStats {
    pub underruns: usize,
    pub overflows: usize,
    pub dropped_ms: usize,
    pub buffered_ms: usize,
    /// The least queued at a callback while playing since the last look, if it played.
    pub lowest_ms: Option<usize>,
    pub prefill_ms: usize,
    pub callback_ms: usize,
}

impl JitterBuffer {
    pub fn new(frame_len: usize, prefill_frames: usize, max_frames: usize) -> Self {
        Self {
            queue: VecDeque::new(),
            frame_len,
            prefill: prefill_frames * frame_len,
            prefill_limit: prefill_frames * frame_len,
            max: max_frames.max(prefill_frames) * frame_len,
            playing: false,
            underruns: 0,
            dropped: 0,
            overflows: 0,
            callback_len: 0,
            low_water: None,
            fade_in: true,
        }
    }

    /// The playout buffer of a call's speaker, for a device whose 20 ms frame is `frame_len`
    /// interleaved samples.
    pub fn for_playout(frame_len: usize) -> Self {
        let mut jb = Self::new(frame_len, PLAYOUT_PREFILL_FRAMES, PLAYOUT_MAX_FRAMES);
        jb.prefill_limit = PLAYOUT_PREFILL_LIMIT_FRAMES * frame_len;
        jb
    }

    pub fn push(&mut self, samples: &[i16]) {
        self.queue.extend(samples);
        if self.queue.len() > self.max {
            let excess = self.queue.len() - self.max;
            self.queue.drain(..excess);
            self.dropped += excess;
            self.overflows += 1;
        }
    }

    /// Fill `out` from the queue, padding with silence while priming or on underrun.
    pub fn pop_into(&mut self, out: &mut [i16]) {
        self.callback_len = out.len();
        // A callback takes `out` at once: start with that much queued beyond the prefill's first
        // frame, or a callback longer than a frame finds the queue short at its first packet.
        let start_at = (self.prefill + out.len().saturating_sub(self.frame_len)).min(self.max);
        if !self.playing && self.queue.len() >= start_at.max(1) {
            self.playing = true;
        }
        if !self.playing {
            out.fill(0);
            return;
        }
        let queued = self.queue.len();
        self.low_water = Some(self.low_water.map_or(queued, |low| low.min(queued)));
        let n = out.len().min(queued);
        for (o, s) in out.iter_mut().zip(self.queue.drain(..n)) {
            *o = s;
        }
        let fade = self.frame_len / FADE_DIVISOR;
        if std::mem::take(&mut self.fade_in) {
            ramp(&mut out[..n.min(fade)], true);
        }
        if n < out.len() {
            ramp(&mut out[n.saturating_sub(fade)..n], false);
            self.fade_in = true;
            out[n..].fill(0);
            self.playing = false;
            self.underruns += 1;
            self.prefill =
                (self.prefill + self.frame_len).min(self.prefill_limit.max(self.prefill));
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

    /// The counts and depths so far, starting the next look's lowest depth afresh.
    #[cfg_attr(not(feature = "devices"), allow(dead_code))]
    pub(crate) fn stats(&mut self) -> PlayoutStats {
        let ms = |samples: usize| (samples * 20).checked_div(self.frame_len).unwrap_or(0);
        PlayoutStats {
            underruns: self.underruns,
            overflows: self.overflows,
            dropped_ms: ms(self.dropped),
            buffered_ms: ms(self.queue.len()),
            lowest_ms: self.low_water.take().map(ms),
            prefill_ms: ms(self.prefill),
            callback_ms: ms(self.callback_len),
        }
    }
}

/// Fades `samples` linearly in from silence (`up`) or out to it. The ramp reaches neither end:
/// its first sample in is above zero and its last sample out below full.
fn ramp(samples: &mut [i16], up: bool) {
    let len = samples.len() as i32 + 1;
    for (i, s) in samples.iter_mut().enumerate() {
        let step = i as i32 + 1;
        let gain = if up { step } else { len - step };
        *s = (i32::from(*s) * gain / len) as i16;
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

    /// Underruns deepen the buffer a frame at a time, never past its limit: latency stays
    /// bounded on a network that keeps arriving late.
    #[test]
    fn underruns_deepen_the_playout_up_to_its_limit() {
        let mut jb = JitterBuffer::for_playout(FRAME_SAMPLES);
        let mut out = vec![0i16; FRAME_SAMPLES];
        for _ in 0..20 {
            // Prime to whatever it waits for now, play it all, then run dry once.
            loop {
                jb.pop_into(&mut out);
                if out.iter().any(|&s| s != 0) {
                    break;
                }
                jb.push(&[1; FRAME_SAMPLES]);
            }
            while jb.buffered() > 0 {
                jb.pop_into(&mut out);
            }
            jb.pop_into(&mut out);
        }
        let stats = jb.stats();
        assert_eq!(stats.underruns, 20);
        assert_eq!(stats.prefill_ms, PLAYOUT_PREFILL_LIMIT_FRAMES * 20);
        assert_eq!(stats.callback_ms, 20);
        assert_eq!(stats.lowest_ms, Some(0));
        assert_eq!(jb.stats().lowest_ms, None, "each look starts afresh");
    }

    /// A callback longer than the buffer's cap still starts playing once the cap is reached.
    #[test]
    fn a_callback_longer_than_the_cap_still_plays() {
        let mut jb = JitterBuffer::new(FRAME_SAMPLES, 1, 2);
        jb.push(&[7; FRAME_SAMPLES * 2]);
        let mut out = vec![0i16; FRAME_SAMPLES * 4];
        jb.pop_into(&mut out);
        let fade = FRAME_SAMPLES / FADE_DIVISOR;
        assert!(out[fade..FRAME_SAMPLES * 2 - fade].iter().all(|&s| s == 7));
    }

    /// Playing starts from silence with a short fade in: no click.
    #[test]
    fn playout_fades_in_when_it_starts() {
        let fade = FRAME_SAMPLES / FADE_DIVISOR;
        let mut jb = JitterBuffer::new(FRAME_SAMPLES, 1, 10);
        jb.push(&[10_000; FRAME_SAMPLES * 2]);
        let mut out = vec![0i16; FRAME_SAMPLES];
        jb.pop_into(&mut out);
        assert!(out[0] > 0 && out[0] < 200, "first sample {}", out[0]);
        assert!(out[..fade].windows(2).all(|w| w[0] <= w[1]), "rises");
        assert!(out[fade..].iter().all(|&s| s == 10_000));
        // The next callback plays on at full level.
        jb.pop_into(&mut out);
        assert!(out.iter().all(|&s| s == 10_000));
    }

    /// Running dry fades the last audio out to the silence that follows, and the audio after it
    /// fades in again: neither edge clicks.
    #[test]
    fn playout_fades_out_when_it_runs_dry_and_in_when_it_resumes() {
        let fade = FRAME_SAMPLES / FADE_DIVISOR;
        let mut jb = JitterBuffer::new(FRAME_SAMPLES, 1, 10);
        let mut out = vec![0i16; FRAME_SAMPLES];
        jb.push(&[10_000; FRAME_SAMPLES * 3 / 2]);
        jb.pop_into(&mut out);
        // Half a frame left: it plays, fading out, then silence.
        jb.pop_into(&mut out);
        let half = FRAME_SAMPLES / 2;
        assert_eq!(jb.underruns(), 1);
        assert!(out[..half - fade].iter().all(|&s| s == 10_000));
        let tail = &out[half - fade..half];
        assert!(tail.windows(2).all(|w| w[0] >= w[1]), "falls");
        assert!(
            tail[fade - 1] > 0 && tail[fade - 1] < 200,
            "last {}",
            tail[fade - 1]
        );
        assert!(out[half..].iter().all(|&s| s == 0));
        // Primed again: the audio fades in.
        jb.push(&[10_000; FRAME_SAMPLES * 2]);
        jb.pop_into(&mut out);
        assert!(out[0] < 200 && out[fade..].iter().all(|&s| s == 10_000));
    }
}
