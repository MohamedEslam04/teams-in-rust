//! On-device speech-to-text for voice messages (docs/designs/speech-to-text.md).
//!
//! This crate never knows about Teams, the store or the UI. It holds the pure and process-level
//! parts of transcription: the table of pinned downloads, the 16 kHz resampler, the runner that
//! drives the `ironteams-whisper` helper over stdin and stdout, the rules that mark uncertain
//! text, and the setup gate and speed-test choice. The `db` feature adds the transcripts database;
//! with both features, `summary` writes the diagnostic text.

#[cfg(feature = "engine")]
pub mod audio;
#[cfg(feature = "db")]
pub mod db;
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

/// About 30 s of Egyptian Arabic with English terms: the clip every installed helper build is
/// timed on (`speed::stage2`).
#[cfg(feature = "engine")]
pub const SPEED_TEST_CLIP: &[u8] = include_bytes!("../assets/speed-test.m4a");

#[cfg(all(test, feature = "engine"))]
mod tests;
