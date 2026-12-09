//! Capture spike: pick a screen or window in the desktop's ScreenCast dialog, encode it as H.264
//! the way a call sends it, and write the Annex-B stream to a file.
//!
//! ```text
//! cargo run -p calling --example screencast -- [seconds] [out.h264] [screen|window|any|this-screen|this-window]
//! ffprobe out.h264        # or: ffplay out.h264
//! ```
//!
//! `this-screen` and `this-window` capture the first screen or window the app's own picker lists
//! (Windows), with no dialog: what `.github/workflows/share-smoke.yml` runs on the hosted
//! runners. Exits non-zero when nothing was captured or encoded.

use std::io::Write;
use std::time::{Duration, Instant};

use calling::video::h264::{EncoderSettings, H264Encoder};
use calling::video::screencast::{CaptureSettings, ShareKind, pick, sources};

#[tokio::main]
async fn main() {
    // Said on stdout: a runner's shell can drop what a program writes to stderr.
    if let Err(e) = run().await {
        println!("FAILED: {e}");
        eprintln!("FAILED: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "calling=info".into()),
        )
        .init();
    let mut args = std::env::args().skip(1);
    let secs: u64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(5);
    let out = args.next().unwrap_or_else(|| "screencast.h264".into());
    let kind = match args.next().as_deref() {
        Some("screen") => ShareKind::Screen,
        Some("window") => ShareKind::Window,
        Some("this-screen") => this_screen(),
        Some("this-window") => this_window(),
        _ => ShareKind::Any,
    };
    let settings = CaptureSettings::default();
    println!("sharing {kind:?}; on a desktop with its own dialog, choose there…");
    // A dialog nobody answers (a runner without a desktop session) must fail, not hang.
    let picked = match tokio::time::timeout(Duration::from_secs(60), pick(kind, settings)).await {
        Ok(Ok(picked)) => picked,
        Ok(Err(e)) => return fail(&format!("pick failed: {e}")),
        Err(_) => return fail("pick did not return within 60 s"),
    };
    let Some(mut capture) = picked else {
        return fail("cancelled");
    };
    println!("capturing {:?} for {secs} s", capture.size);
    let mut encoder = H264Encoder::new(EncoderSettings::screen())?;
    let mut file = std::fs::File::create(&out)?;
    let (mut frames, mut keyframes, mut bytes) = (0u32, 0u32, 0usize);
    let started = Instant::now();
    let deadline = tokio::time::sleep(Duration::from_secs(secs));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => break,
            f = capture.frames.recv() => {
                let Some(frame) = f else { break };
                frames += 1;
                if let Some(e) = encoder.encode(&frame)? {
                    keyframes += u32::from(e.keyframe);
                    bytes += e.data.len();
                    file.write_all(&e.data)?;
                }
            }
        }
    }
    capture.stop().await;
    let secs = started.elapsed().as_secs_f64();
    println!(
        "{frames} frames ({:.1}/s), {keyframes} keyframes, {:.0} kbit/s -> {out}",
        f64::from(frames) / secs,
        bytes as f64 * 8.0 / secs / 1000.0
    );
    if frames == 0 || bytes == 0 {
        return fail(&format!("captured {frames} frames, encoded {bytes} bytes"));
    }
    Ok(())
}

fn fail(why: &str) -> Result<(), Box<dyn std::error::Error>> {
    Err(why.into())
}

/// The first screen the app lists (the main one where it lists none: id 0).
fn this_screen() -> ShareKind {
    let Some(sources) = sources() else {
        println!("this system lists no sources: sharing the main screen");
        return ShareKind::Screen;
    };
    println!(
        "{} screens, {} windows listed",
        sources.screens.len(),
        sources.windows.len()
    );
    for s in &sources.screens {
        println!(
            "  screen {} id={} {:?} main={} picture={}",
            s.number,
            s.id,
            s.size,
            s.main,
            s.picture.is_some()
        );
    }
    sources
        .screens
        .iter()
        .find(|s| s.main)
        .or(sources.screens.first())
        .map_or(ShareKind::Screen, |s| ShareKind::ThisScreen(s.id))
}

/// The first window the app lists that shows a picture.
fn this_window() -> ShareKind {
    let Some(sources) = sources() else {
        println!("this system lists no sources: sharing the main screen");
        return ShareKind::Window;
    };
    println!(
        "{} screens, {} windows listed",
        sources.screens.len(),
        sources.windows.len()
    );
    for w in &sources.windows {
        println!(
            "  window id={} app={:?} title={:?} picture={}",
            w.id,
            w.app,
            w.title,
            w.picture.is_some()
        );
    }
    sources
        .windows
        .iter()
        .find(|w| w.picture.is_some())
        .map_or_else(
            || {
                println!("FAILED: no listed window shows a picture");
                std::process::exit(1)
            },
            |w| ShareKind::ThisWindow(w.id),
        )
}
