//! The setup gate and the speed test (design section 3). The app gathers the machine's facts and
//! runs the trials; this module decides and keeps `choice.json`.

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::pins::{self, Build};
use crate::runner::Device;

/// Messages up to this long use the "short" pick; GPU start-up and model upload cost the most there.
pub const SHORT_MAX_MS: u64 = 10_000;
/// The file name of the stored choice, inside the models folder.
pub const CHOICE_FILE: &str = "choice.json";

/// "usable" up to this many seconds per 30-second message.
const USABLE_MAX: f32 = 16.0;
/// "slow" up to this many; over it, "too slow". The bands only describe; nothing is blocked.
const SLOW_MAX: f32 = 40.0;

/// What the app tells stage 1. `stt` makes no disk call, so the app measures the disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineFacts {
    pub missing_instructions: Vec<&'static str>,
    pub free_disk: u64,
    pub needed_disk: u64,
    /// Whether the helper list for this target is not empty.
    pub helpers_pinned: bool,
}

/// The instruction sets the CPU build uses and this CPU lacks. Empty elsewhere than x86_64.
pub fn missing_instructions() -> Vec<&'static str> {
    #[cfg(target_arch = "x86_64")]
    {
        let mut missing = Vec::new();
        if !is_x86_feature_detected!("avx2") {
            missing.push("avx2");
        }
        if !is_x86_feature_detected!("fma") {
            missing.push("fma");
        }
        if !is_x86_feature_detected!("f16c") {
            missing.push("f16c");
        }
        if !is_x86_feature_detected!("bmi2") {
            missing.push("bmi2");
        }
        missing
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        Vec::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    Instructions(Vec<&'static str>),
    Disk { free: u64, needed: u64 },
}

/// The answer of stage 1, before any download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    Supported,
    NotSupported(Reason),
    /// No helper is published for this system yet.
    NotAvailable,
}

/// "Not supported" for missing instructions, then for too little disk (the files' total plus
/// 10%, which the app puts in `needed_disk`); "not available" when no helper is published;
/// otherwise "supported".
pub fn stage1(f: &MachineFacts) -> Gate {
    let gate = stage1_gate(f);
    if gate == Gate::Supported {
        tracing::debug!("stt: this machine is supported");
    } else {
        tracing::info!(?gate, "stt: this machine cannot run speech-to-text now");
    }
    gate
}

fn stage1_gate(f: &MachineFacts) -> Gate {
    if !f.missing_instructions.is_empty() {
        return Gate::NotSupported(Reason::Instructions(f.missing_instructions.clone()));
    }
    if f.free_disk < f.needed_disk {
        return Gate::NotSupported(Reason::Disk {
            free: f.free_disk,
            needed: f.needed_disk,
        });
    }
    if !f.helpers_pinned {
        return Gate::NotAvailable;
    }
    Gate::Supported
}

/// One timed run of an installed build on the bundled clip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trial {
    pub build: Build,
    pub device: Device,
    /// How much audio the run covered: the first 5 s ("short") or the whole clip ("long").
    pub audio_ms: u64,
    /// The whole job, start to `done`, with the model load.
    pub wall_ms: u64,
    pub load_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pick {
    pub build: Build,
    pub device: Device,
}

/// What the speed test decided, stored as `choice.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub helper_version: String,
    pub model_sha256: String,
    /// For messages up to `SHORT_MAX_MS`.
    pub short: Pick,
    pub long: Pick,
    /// The long pick's time for 30 seconds of audio.
    pub secs_per_30s: f32,
    /// GPU jobs that failed in a row; at 3 the GPU is switched off.
    pub gpu_failures: u32,
    pub gpu_off: bool,
}

/// The fastest trial of each length. The short pick comes from the trials of at most
/// `SHORT_MAX_MS`, the long pick from the longer ones. A tie goes to the CPU. `None` when no trial
/// is long, since the page cannot say how long a message takes then. Without a short trial the
/// long pick serves short messages too.
pub fn stage2(trials: &[Trial]) -> Option<Choice> {
    let fastest = |long: bool| {
        trials
            .iter()
            .filter(|t| t.audio_ms > 0 && (t.audio_ms > SHORT_MAX_MS) == long)
            .min_by_key(|t| (t.wall_ms, t.device != Device::Cpu))
    };
    let Some(long) = fastest(true) else {
        tracing::warn!(
            trials = trials.len(),
            "stt: speed test has no long trial, no choice made"
        );
        return None;
    };
    let short = fastest(false).unwrap_or(long);
    let choice = Choice {
        helper_version: pins::HELPER_VERSION.to_owned(),
        model_sha256: pins::MODEL.sha256.to_owned(),
        short: Pick {
            build: short.build,
            device: short.device,
        },
        long: Pick {
            build: long.build,
            device: long.device,
        },
        secs_per_30s: (long.wall_ms as f64 / long.audio_ms as f64 * 30.0) as f32,
        gpu_failures: 0,
        gpu_off: false,
    };
    tracing::info!(
        short = ?choice.short,
        long = ?choice.long,
        secs_per_30s = choice.secs_per_30s,
        "stt: speed test decided the engine"
    );
    Some(choice)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Band {
    Usable,
    Slow,
    TooSlow,
}

/// Up to 16.0 seconds per 30-second message is usable, over 16.0 up to 40.0 slow, over 40.0 too
/// slow.
pub fn band(secs_per_30s: f32) -> Band {
    if secs_per_30s <= USABLE_MAX {
        Band::Usable
    } else if secs_per_30s <= SLOW_MAX {
        Band::Slow
    } else {
        Band::TooSlow
    }
}

/// The stored choice in `dir` (the models folder). `None` when the file is missing or unreadable,
/// or was made for another helper version or model: the test then runs again.
pub fn load_choice(dir: &Path) -> Option<Choice> {
    let text = match std::fs::read_to_string(dir.join(CHOICE_FILE)) {
        Ok(text) => text,
        Err(err) => {
            if err.kind() == io::ErrorKind::NotFound {
                tracing::debug!("stt: no stored speed choice yet");
            } else {
                tracing::warn!(%err, "stt: cannot read the stored speed choice");
            }
            return None;
        }
    };
    let choice: Choice = match serde_json::from_str(&text) {
        Ok(choice) => choice,
        Err(err) => {
            tracing::warn!(%err, "stt: the stored speed choice is corrupt, the test runs again");
            return None;
        }
    };
    if choice.helper_version == pins::HELPER_VERSION && choice.model_sha256 == pins::MODEL.sha256 {
        tracing::debug!(
            short = ?choice.short,
            long = ?choice.long,
            gpu_off = choice.gpu_off,
            "stt: stored speed choice loaded"
        );
        Some(choice)
    } else {
        tracing::info!(
            "stt: the stored speed choice is for another helper or model, the test runs again"
        );
        None
    }
}

/// Writes `choice.json` to a temporary file, then renames it over the old one.
pub fn save_choice(dir: &Path, c: &Choice) -> io::Result<()> {
    let json = serde_json::to_vec_pretty(c).map_err(io::Error::other)?;
    let tmp = dir.join(format!("{CHOICE_FILE}.tmp"));
    let saved =
        std::fs::write(&tmp, json).and_then(|()| std::fs::rename(&tmp, dir.join(CHOICE_FILE)));
    match &saved {
        Ok(()) => tracing::debug!("stt: speed choice saved"),
        Err(err) => tracing::warn!(%err, "stt: saving the speed choice failed"),
    }
    saved
}
