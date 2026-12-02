//! The speech-to-text section of the diagnostic bundle, as plain text (design section 12): the
//! installed files, the stored speed-test choice and counts of stored transcripts. It holds no
//! transcript text, no object id and no conversation name. The desktop app passes the text to
//! `diag::write_bundle_with`, which redacts it like every other entry.

use crate::db::TranscriptDb;
use crate::pins::{self, Build};
use crate::runner::Device;
use crate::speed;
use std::fmt::Write as _;
use std::path::Path;

/// The folder of the models and `choice.json`, below the data dir (design section 2).
const MODELS_DIR: &str = "models/whisper";
/// The folder of the helper builds, below the data dir; one `ironteams-whisper-<version>` each.
const TOOLS_DIR: &str = "tools";
const HELPER_PREFIX: &str = "ironteams-whisper-";

/// The `speech.txt` text: the helper version the app expects and the installed builds, the model
/// and its size, the stored speed-test choice with seconds per 30 s message and whether the GPU
/// is off, then the transcripts by status and the median job time per 30 s of audio.
/// `transcripts` is the file of the active account, or `None` when there is no account.
pub fn bundle_text(data_dir: &Path, transcripts: Option<&Path>) -> String {
    let mut out = String::from("Speech to text (on this computer)\n");
    files_text(&mut out, data_dir);
    choice_text(&mut out, &data_dir.join(MODELS_DIR));
    counts_text(&mut out, transcripts);
    out
}

fn files_text(out: &mut String, data_dir: &Path) {
    let _ = writeln!(out, "helper version expected: {}", pins::HELPER_VERSION);
    let mut folders: Vec<String> = std::fs::read_dir(data_dir.join(TOOLS_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with(HELPER_PREFIX))
        .collect();
    folders.sort();
    if folders.is_empty() {
        out.push_str("helper builds installed: none\n");
    }
    for folder in folders {
        let mut builds: Vec<String> = std::fs::read_dir(data_dir.join(TOOLS_DIR).join(&folder))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        builds.sort();
        let version = folder.trim_start_matches(HELPER_PREFIX);
        let _ = writeln!(
            out,
            "helper builds installed ({version}): {}",
            if builds.is_empty() {
                "none".to_owned()
            } else {
                builds.join(", ")
            }
        );
    }
    let model = data_dir.join(MODELS_DIR).join(pins::MODEL.name);
    match std::fs::metadata(&model) {
        Ok(m) => {
            let _ = writeln!(
                out,
                "model: {} ({} bytes, expected {})",
                pins::MODEL.name,
                m.len(),
                pins::MODEL.bytes
            );
        }
        Err(_) => {
            let _ = writeln!(out, "model: {} not installed", pins::MODEL.name);
        }
    }
}

fn choice_text(out: &mut String, models_dir: &Path) {
    let Some(c) = speed::load_choice(models_dir) else {
        out.push_str(
            "speed test: no stored choice (not run, or made for another helper or model)\n",
        );
        return;
    };
    let pick = |p: &speed::Pick| {
        let device = match p.device {
            Device::Cpu => "cpu".to_owned(),
            Device::Gpu(n) => format!("gpu {n}"),
        };
        let build = match p.build {
            Build::Cpu => "cpu",
            Build::Vulkan => "vulkan",
            Build::Metal => "metal",
        };
        format!("{build} build on {device}")
    };
    let _ = writeln!(out, "speed test: {:.1} s per 30 s message", c.secs_per_30s);
    let _ = writeln!(out, "  short messages: {}", pick(&c.short));
    let _ = writeln!(out, "  long messages: {}", pick(&c.long));
    let _ = writeln!(
        out,
        "  gpu off: {} (failures in a row: {})",
        if c.gpu_off { "yes" } else { "no" },
        c.gpu_failures
    );
}

fn counts_text(out: &mut String, transcripts: Option<&Path>) {
    let Some(path) = transcripts else {
        out.push_str("transcripts: no account\n");
        return;
    };
    let db = match TranscriptDb::open_ro(path) {
        Ok(Some(db)) => db,
        Ok(None) => {
            out.push_str("transcripts: none stored\n");
            return;
        }
        Err(e) => {
            let _ = writeln!(out, "transcripts: unreadable ({e})");
            return;
        }
    };
    match db.count_by_status() {
        Ok((done, no_speech)) => {
            let _ = writeln!(out, "transcripts: done {done}, no speech {no_speech}");
        }
        Err(e) => {
            let _ = writeln!(out, "transcripts: unreadable ({e})");
            return;
        }
    }
    match db.count_by_engine() {
        Ok(engines) if engines.is_empty() => out.push_str("transcripts by engine: none\n"),
        Ok(engines) => {
            let list: Vec<String> = engines.iter().map(|(e, n)| format!("{e} {n}")).collect();
            let _ = writeln!(out, "transcripts by engine: {}", list.join(", "));
        }
        Err(e) => {
            let _ = writeln!(out, "transcripts by engine: unreadable ({e})");
        }
    }
    match db.median_wall_per_30s() {
        Ok(Some(ms)) => {
            let _ = writeln!(
                out,
                "median job time: {:.1} s per 30 s of audio",
                ms / 1000.0
            );
        }
        Ok(None) => out.push_str("median job time: no data\n"),
        Err(e) => {
            let _ = writeln!(out, "median job time: unreadable ({e})");
        }
    }
}

#[cfg(test)]
mod tests;
