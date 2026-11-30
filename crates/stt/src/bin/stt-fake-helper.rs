//! A stand-in for `ironteams-whisper` that prints recorded protocol lines with short pauses, so
//! the runner's tests need neither the model nor the real helper (tests/runner.rs).
//!
//! `--scenario stream|no-speech|error|hang` picks what it prints. The runner has no argument for
//! a scenario, so without `--scenario` the value of `--model` is the scenario. In `hang`, when
//! `--vad-model` is not empty, the helper appends a byte to that file every 20 ms, which shows
//! whether the process is still alive.

use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::process::ExitCode;
use std::thread::sleep;
use std::time::Duration;

const PAUSE: Duration = Duration::from_millis(20);
/// Between the last segment and `done` in `stream`: the segments must reach the caller first.
const SLOW_TAIL: Duration = Duration::from_millis(400);

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    if args.iter().any(|a| a == "--version") {
        println!("ironteams-whisper 1.9.6-1");
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "--list-devices") {
        line(r#"{"t":"device","i":1,"name":"Fake GPU","integrated":false,"mem_mb":4096}"#);
        line(r#"{"t":"device","i":2,"name":"Fake iGPU","integrated":true,"mem_mb":512}"#);
        line(r#"{"t":"done"}"#);
        return ExitCode::SUCCESS;
    }
    let scenario = value("--scenario")
        .or_else(|| value("--model"))
        .unwrap_or_default();
    match scenario.as_str() {
        "stream" => stream(),
        "no-speech" => {
            line(r#"{"t":"ready","load_ms":5}"#);
            read_pcm();
            line(r#"{"t":"done","speech_ms":0,"mean_p":0.0}"#);
            ExitCode::SUCCESS
        }
        "error" => {
            line(r#"{"t":"ready","load_ms":5}"#);
            sleep(PAUSE);
            line(r#"{"t":"error","code":"decode","msg":"the audio could not be read"}"#);
            ExitCode::from(2)
        }
        "hang" => {
            line(r#"{"t":"ready","load_ms":5}"#);
            hang(value("--vad-model").filter(|p| !p.is_empty()))
        }
        other => {
            eprintln!("unknown scenario {other:?}");
            ExitCode::from(64)
        }
    }
}

fn stream() -> ExitCode {
    line(r#"{"t":"ready","load_ms":5}"#);
    let samples = read_pcm();
    // The speech length is the PCM's length, so a test can tell that all of it arrived.
    let speech_ms = samples / 16;
    sleep(PAUSE);
    line(
        r#"{"t":"segment","i":0,"t0_ms":0,"t1_ms":4200,"text":"hello there","p":0.81,"no_speech":0.02}"#,
    );
    line(r#"{"t":"progress","pct":40}"#);
    sleep(PAUSE);
    // A type the runner does not know: it is skipped.
    line(r#"{"t":"future","x":1}"#);
    // An Arabic segment, written in two pieces that split a two-byte character.
    let text = r#"{"t":"segment","i":1,"t0_ms":4200,"t1_ms":9000,"text":"أهلا يا عمر","p":0.5,"no_speech":0.1}"#
        .to_owned()
        + "\n";
    let bytes = text.as_bytes();
    let first_arabic = bytes.iter().position(|b| !b.is_ascii()).unwrap_or(0);
    let cut = first_arabic + 1;
    let mut out = std::io::stdout();
    let _ = out.write_all(&bytes[..cut]);
    let _ = out.flush();
    sleep(PAUSE);
    let _ = out.write_all(&bytes[cut..]);
    let _ = out.flush();
    line(r#"{"t":"progress","pct":100}"#);
    sleep(SLOW_TAIL);
    line(&format!(
        r#"{{"t":"done","speech_ms":{speech_ms},"mean_p":0.74}}"#
    ));
    ExitCode::SUCCESS
}

fn hang(heartbeat: Option<String>) -> ExitCode {
    let mut file =
        heartbeat.and_then(|p| OpenOptions::new().create(true).append(true).open(p).ok());
    loop {
        if let Some(f) = file.as_mut() {
            let _ = f.write_all(b".");
            let _ = f.flush();
        }
        sleep(PAUSE);
    }
}

/// Reads stdin to the end; the number of `f32` samples.
fn read_pcm() -> usize {
    let mut bytes = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut bytes);
    bytes.len() / 4
}

fn line(s: &str) {
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{s}");
    let _ = out.flush();
}
