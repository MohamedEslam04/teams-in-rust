//! On-device speech-to-text for voice messages (docs/designs/speech-to-text.md) and dictation in
//! the message box.
//!
//! This crate never knows about Teams, the store or the UI. It holds the pure and process-level
//! parts of transcription: the table of pinned downloads, the 16 kHz resampler, the runner that
//! drives the `ironteams-whisper` helper over stdin and stdout, the rules that mark uncertain
//! text, the setup gate and speed-test choice, and dictation's cut at pauses and part runner. The `db` feature adds the transcripts database;
//! with both features, `summary` writes the diagnostic text.

#[cfg(feature = "engine")]
pub mod audio;
#[cfg(feature = "db")]
pub mod db;
#[cfg(feature = "engine")]
pub mod dictation;
#[cfg(feature = "engine")]
pub mod pins;
#[cfg(feature = "engine")]
pub mod rules;
#[cfg(feature = "engine")]
pub mod runner;
#[cfg(feature = "engine")]
pub mod speed;
#[cfg(all(feature = "db", feature = "engine"))]
pub mod summary;

/// A message whose `mean_p` is below this shows one warning. A starting value, set in slice 7
/// after gate D8 passed (docs/egm/stt_probe_plan.md, "Gate D8 results"): that run rated every clip
/// usable and gave no threshold of its own, so the value is revisited once real messages show
/// how `mean_p` spreads. Here rather than in `rules` so the `db`-only build (the MCP server)
/// shows the same warning.
pub const MEAN_P_WARN: f32 = 0.5;

/// Whether a message's `mean_p` earns the one warning for the whole message. It applies to
/// Whisper text only: a reader asks `db::whisper_rules(engine)` first, because a transcript from
/// another engine stores a neutral `mean_p` of 1.
pub fn warn(mean_p: f32) -> bool {
    mean_p < MEAN_P_WARN
}

/// About 30 s of Egyptian Arabic with English terms: the clip every installed helper build is
/// timed on (`speed::stage2`).
#[cfg(feature = "engine")]
pub const SPEED_TEST_CLIP: &[u8] = include_bytes!("../assets/speed-test.m4a");

#[cfg(all(test, feature = "engine"))]
mod tests;
