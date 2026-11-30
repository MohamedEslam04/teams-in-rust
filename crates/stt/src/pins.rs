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

/// The builds of the `whisper-helper-v1.9.6-1` release, as its `pins.txt` lists them. An empty list
/// for a target means "not available on this system"; there is no separate switch.
pub static HELPERS: &[HelperPin] = &[
    HelperPin {
        target: Target::LinuxX64,
        build: Build::Cpu,
        pin: Pin {
            name: "ironteams-whisper-1.9.6-1-linux-x86_64-cpu.tar.xz",
            url: "https://github.com/MohamedEslam04/teams-in-rust/releases/download/whisper-helper-v1.9.6-1/ironteams-whisper-1.9.6-1-linux-x86_64-cpu.tar.xz",
            bytes: 994_920,
            sha256: "497158a1ad9a3b988507c413446447f215ab5f75097671decd64feac5bc148a3",
        },
    },
    HelperPin {
        target: Target::LinuxX64,
        build: Build::Vulkan,
        pin: Pin {
            name: "ironteams-whisper-1.9.6-1-linux-x86_64-vulkan.tar.xz",
            url: "https://github.com/MohamedEslam04/teams-in-rust/releases/download/whisper-helper-v1.9.6-1/ironteams-whisper-1.9.6-1-linux-x86_64-vulkan.tar.xz",
            bytes: 5_215_388,
            sha256: "a0a047f7ed64e8b120c60e9eb3e07b9602aed041a377b9f247807e8babbcf82e",
        },
    },
    HelperPin {
        target: Target::MacArm64,
        build: Build::Metal,
        pin: Pin {
            name: "ironteams-whisper-1.9.6-1-macos-arm64-metal.tar.xz",
            url: "https://github.com/MohamedEslam04/teams-in-rust/releases/download/whisper-helper-v1.9.6-1/ironteams-whisper-1.9.6-1-macos-arm64-metal.tar.xz",
            bytes: 752_900,
            sha256: "a79fb8f9184d6456132290a6566e022e47101f2c2b0e1194f26f51fd3185acde",
        },
    },
    HelperPin {
        target: Target::MacX64,
        build: Build::Cpu,
        pin: Pin {
            name: "ironteams-whisper-1.9.6-1-macos-x86_64-cpu.tar.xz",
            url: "https://github.com/MohamedEslam04/teams-in-rust/releases/download/whisper-helper-v1.9.6-1/ironteams-whisper-1.9.6-1-macos-x86_64-cpu.tar.xz",
            bytes: 759_224,
            sha256: "93f9c845005b87ffb3a9fc19f910d2637f4be04dd05acd815c5c1d2547bcf5b4",
        },
    },
    HelperPin {
        target: Target::MacX64,
        build: Build::Metal,
        pin: Pin {
            name: "ironteams-whisper-1.9.6-1-macos-x86_64-metal.tar.xz",
            url: "https://github.com/MohamedEslam04/teams-in-rust/releases/download/whisper-helper-v1.9.6-1/ironteams-whisper-1.9.6-1-macos-x86_64-metal.tar.xz",
            bytes: 987_396,
            sha256: "1576210032d98a98e7f0d39141f01c556ed80fbdd6ecbb74b7daac305eca300f",
        },
    },
    HelperPin {
        target: Target::WindowsX64,
        build: Build::Cpu,
        pin: Pin {
            name: "ironteams-whisper-1.9.6-1-windows-x86_64-cpu.tar.xz",
            url: "https://github.com/MohamedEslam04/teams-in-rust/releases/download/whisper-helper-v1.9.6-1/ironteams-whisper-1.9.6-1-windows-x86_64-cpu.tar.xz",
            bytes: 686_712,
            sha256: "efef80dff810a7dc7c72f7d2ce7df63c1e6caaf0ec7b3cf877e53821124018d3",
        },
    },
    HelperPin {
        target: Target::WindowsX64,
        build: Build::Vulkan,
        pin: Pin {
            name: "ironteams-whisper-1.9.6-1-windows-x86_64-vulkan.tar.xz",
            url: "https://github.com/MohamedEslam04/teams-in-rust/releases/download/whisper-helper-v1.9.6-1/ironteams-whisper-1.9.6-1-windows-x86_64-vulkan.tar.xz",
            bytes: 4_757_128,
            sha256: "1314a3eb8bfa1d4fcee9a9f7585464659a75f0121830b6847a223423a4504790",
        },
    },
];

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
