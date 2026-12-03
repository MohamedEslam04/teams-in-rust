//! Resampling to the 16 kHz the helper reads (design section 4).
//!
//! The repository's other resamplers are linear and unfiltered, so they would fold noise into the
//! speech band; this one is a windowed sinc.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Async, FixedAsync, Resampler, SincInterpolationParameters, WindowFunction};

/// The rate the helper reads.
const TARGET_RATE: u32 = 16_000;
/// Input frames per resampler chunk.
const CHUNK: usize = 1024;

/// Resamples mono `samples` at `rate` Hz to 16 kHz. Equal rates pass through. The output has
/// exactly `len × 16000 / rate` samples: the resampler's start-up delay is trimmed and the tail is
/// padded to whole chunks inside `process_all`. A zero rate or a resampler error gives an empty
/// vector (logged), never samples at the wrong rate.
pub fn to_16k(samples: &[f32], rate: u32) -> Vec<f32> {
    if rate == TARGET_RATE {
        return samples.to_vec();
    }
    if rate == 0 || samples.is_empty() {
        tracing::warn!(
            rate,
            samples = samples.len(),
            "stt: nothing to resample (zero rate or no samples)"
        );
        return Vec::new();
    }
    let want = (samples.len() as u64 * u64::from(TARGET_RATE) / u64::from(rate)) as usize;
    match resample(samples, rate) {
        Ok(mut out) => {
            out.resize(want, 0.0);
            out
        }
        Err(e) => {
            tracing::warn!("resampling {rate} Hz to 16 kHz failed: {e}");
            Vec::new()
        }
    }
}

fn resample(samples: &[f32], rate: u32) -> Result<Vec<f32>, Box<dyn std::error::Error>> {
    let params = SincInterpolationParameters::new(256, WindowFunction::BlackmanHarris2);
    let ratio = f64::from(TARGET_RATE) / f64::from(rate);
    let mut resampler = Async::<f32>::new_sinc(ratio, 1.0, &params, CHUNK, 1, FixedAsync::Input)?;
    let input = InterleavedSlice::new(samples, 1, samples.len())?;
    let out = resampler.process_all(&input, samples.len(), None)?;
    Ok(out.take_data())
}
