//! ElevenLabs speech to text lives in the `transcribe` crate (`transcribe::elevenlabs`), shared
//! with the MCP server's `transcribe_voice`. This module keeps the app's paths to it: the client
//! (`Cloud`), the failure classes, `Audio`, `HOSTS`, `MODEL` and `region_name`; under `cfg(test)`
//! `tests` is the crate's loopback server and fixtures (its `testing` feature).

pub(super) use transcribe::elevenlabs::*;

#[cfg(test)]
pub(super) mod tests {
    pub(in crate::backend) use transcribe::elevenlabs::testing::*;
}
