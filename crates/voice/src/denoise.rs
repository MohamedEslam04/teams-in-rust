//! Noise suppression for the recorder: RNNoise (`nnnoiseless`), the same model calls run after
//! WebRTC's suppressor. It is a trained model that takes out mouse clicks, key presses and
//! background sound that is not speech.
//!
//! RNNoise works on 10 ms frames (480 samples at 48 kHz, the recorder's rate) scaled to the 16-bit
//! range, so [`Denoiser`] buffers what it is given and hands out whole frames; [`Denoiser::flush`]
//! gives back the partial one left at the end.

use nnnoiseless::DenoiseState;

/// Samples in one RNNoise frame.
const FRAME: usize = DenoiseState::FRAME_SIZE;
/// RNNoise wants samples as 16-bit values held in `f32`; the recorder's are -1.0..=1.0.
const SCALE: f32 = 32768.0;

pub(crate) struct Denoiser {
    state: Box<DenoiseState<'static>>,
    /// Input not yet enough for a frame (always fewer than [`FRAME`] samples between calls).
    pending: Vec<f32>,
}

impl Denoiser {
    pub(crate) fn new() -> Self {
        let mut state = DenoiseState::new();
        // The first output frame carries a fade-in; spend it on silence.
        state.process_frame(&mut [0.0; FRAME], &[0.0; FRAME]);
        Self {
            state,
            pending: Vec::with_capacity(FRAME),
        }
    }

    /// Denoise `mono` (48 kHz). Returns every complete frame there is room for, which is up to
    /// 10 ms behind what was given: the rest waits for the next call or [`Denoiser::flush`].
    pub(crate) fn process(&mut self, mono: &[f32]) -> Vec<f32> {
        self.pending.extend_from_slice(mono);
        let frames = self.pending.len() / FRAME;
        let mut out = Vec::with_capacity(frames * FRAME);
        for frame in self.pending.as_chunks::<FRAME>().0 {
            run(&mut self.state, frame, &mut out);
        }
        self.pending.drain(..frames * FRAME);
        out
    }

    /// The audio still waiting for a full frame, denoised (padded with silence for RNNoise and
    /// cut back to its real length). Nothing is left waiting afterwards.
    pub(crate) fn flush(&mut self) -> Vec<f32> {
        let real = self.pending.len();
        if real == 0 {
            return Vec::new();
        }
        self.pending.resize(FRAME, 0.0);
        let mut out = Vec::with_capacity(FRAME);
        run(&mut self.state, &self.pending, &mut out);
        self.pending.clear();
        out.truncate(real);
        out
    }
}

/// One frame through RNNoise, appended to `out`.
fn run(state: &mut DenoiseState<'static>, frame: &[f32], out: &mut Vec<f32>) {
    let mut input = [0.0f32; FRAME];
    for (scaled, &s) in input.iter_mut().zip(frame) {
        *scaled = s * SCALE;
    }
    let mut cleaned = [0.0f32; FRAME];
    state.process_frame(&mut cleaned, &input);
    out.extend(cleaned.iter().map(|&s| (s / SCALE).clamp(-1.0, 1.0)));
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: usize = 48_000;

    /// Short bursts of noise (a mouse click) every 150 ms over silence: `seconds` of them.
    fn clicks(seconds: usize) -> Vec<f32> {
        let mut seed = 12_345u32;
        let mut out = vec![0.0; seconds * RATE];
        for start in (RATE / 10..out.len() - 200).step_by(RATE * 15 / 100) {
            for (n, s) in out[start..start + 120].iter_mut().enumerate() {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (seed >> 8) as f32 / (1u32 << 23) as f32 - 1.0;
                *s = 0.8 * noise * (1.0 - n as f32 / 120.0);
            }
        }
        out
    }

    fn energy(samples: &[f32]) -> f32 {
        samples.iter().map(|s| s * s).sum()
    }

    fn all_at_once(input: &[f32]) -> Vec<f32> {
        let mut denoiser = Denoiser::new();
        let mut out = denoiser.process(input);
        out.extend(denoiser.flush());
        out
    }

    #[test]
    fn clicks_lose_most_of_their_energy() {
        let input = clicks(3);
        let out = all_at_once(&input);
        assert_eq!(out.len(), input.len());
        let (before, after) = (energy(&input), energy(&out));
        assert!(after < before * 0.5, "before {before}, after {after}");
    }

    #[test]
    fn silence_stays_silent() {
        let out = all_at_once(&vec![0.0; RATE]);
        assert!(out.iter().all(|s| s.abs() < 1e-3));
    }

    #[test]
    fn output_is_as_long_as_the_input_with_any_chunking() {
        for chunk in [1, 100, 480, 1000, 4800] {
            let input = clicks(1);
            let mut denoiser = Denoiser::new();
            let mut len = 0;
            for piece in input.chunks(chunk) {
                len += denoiser.process(piece).len();
                assert!(len <= input.len());
            }
            len += denoiser.flush().len();
            assert_eq!(len, input.len(), "chunks of {chunk}");
        }
    }

    #[test]
    fn chunking_does_not_change_the_sound() {
        let input = clicks(1);
        let whole = all_at_once(&input);
        let mut denoiser = Denoiser::new();
        let mut pieces = Vec::new();
        for piece in input.chunks(333) {
            pieces.extend(denoiser.process(piece));
        }
        pieces.extend(denoiser.flush());
        assert_eq!(pieces, whole);
    }

    #[test]
    fn a_partial_frame_waits_then_flush_returns_it() {
        let mut denoiser = Denoiser::new();
        assert!(denoiser.process(&[0.1; FRAME - 1]).is_empty());
        assert_eq!(denoiser.process(&[0.1; 2]).len(), FRAME);
        assert_eq!(denoiser.flush().len(), 1);
        assert!(denoiser.flush().is_empty(), "nothing left to give");
    }
}
