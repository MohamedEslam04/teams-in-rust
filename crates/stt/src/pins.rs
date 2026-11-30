//! The files the feature downloads, pinned by size and SHA-256 (design section 2). The downloader
//! in `ironteams` checks every file against its pin; nothing here touches the network or the disk.

use serde::{Deserialize, Serialize};

/// One downloadable file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pin {
    pub name: &'static str,
    pub url: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}

/// The systems a helper is published for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    LinuxX64,
    WindowsX64,
    MacArm64,
    MacX64,
}

impl Target {
    /// The target this program was compiled for; `None` where no helper can exist.
    pub fn here() -> Option<Target> {
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            Some(Target::LinuxX64)
        } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
            Some(Target::WindowsX64)
        } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            Some(Target::MacArm64)
        } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
            Some(Target::MacX64)
        } else {
            None
        }
    }
}

/// Which compute backend a helper build uses. Stored in `choice.json`, so the names are fixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Build {
    Cpu,
    Vulkan,
    Metal,
}

/// A helper build for one target.
#[derive(Debug, Clone, Copy)]
pub struct HelperPin {
    pub target: Target,
    pub build: Build,
    pub pin: Pin,
}

/// What `ironteams-whisper --version` prints after its name; the tag of the GitHub release.
pub const HELPER_VERSION: &str = "1.9.6-1";

/// Empty until the helper is published (slice 10). An empty list for a target means "not
/// available on this system"; there is no separate switch.
pub static HELPERS: &[HelperPin] = &[];

/// The helper builds published for `t`.
pub fn helpers_for(t: Target) -> impl Iterator<Item = &'static HelperPin> {
    HELPERS.iter().filter(move |h| h.target == t)
}

pub static MODEL: Pin = Pin {
    name: "ggml-large-v3-turbo-q8_0.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q8_0.bin",
    bytes: 874_188_075,
    sha256: "317eb69c11673c9de1e1f0d459b253999804ec71ac4c23c17ecf5fbe24e259a1",
};

pub static VAD_MODEL: Pin = Pin {
    name: "ggml-silero-v6.2.0.bin",
    url: "https://huggingface.co/ggml-org/whisper-vad/resolve/9ffd54a1e1ee413ddf265af9913beaf518d1639b/ggml-silero-v6.2.0.bin",
    bytes: 885_098,
    sha256: "2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987",
};
