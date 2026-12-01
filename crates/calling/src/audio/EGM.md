# audio

## Overview
Microphone and speaker I/O plus the Opus codec for calls. The contract is 48 kHz mono `i16` PCM in 20 ms frames (`Frame = Vec<i16>`, 960 samples). Device access (`cpal`, with device enumeration and choice delegated to the sibling `devices` crate) is behind the `devices` feature and echo cancellation, noise suppression (`sonora`, then RNNoise from `nnnoiseless`) and AGC behind the `aec` feature; a process-wide speaker volume applies to every played frame; the codec, WAV and tone endpoints build without either.

## Interface
- `mod.rs`: `Frame`; re-exports from private submodules. Feature-gated re-exports: `aec` (`AudioProcessor`, `EchoCancelled`, `EchoReference`, `ProcessingOptions`, `echo_cancelled`) and `devices` (`Capture`, `DeviceInfo`, `Playback`, `list_input_devices`, `list_output_devices`).
- `source.rs`: traits `FrameSource` (`next_frame`) and `FrameSink` (`write_frame`, default `finish`); `ToneSource` (`new`, `endless`, `with_amplitude`), `Paced` (one frame per 20 ms), `WavSource::open`, `WavSink::create`.
- `codec.rs`: `OPUS_SILENCE` (`[0xF8, 0xFF, 0xFE]`), `OpusEncoder::{new, encode}`, `OpusDecoder::{new, decode, conceal}`.
- `pipeline.rs`: `spawn_capture_encoder(source) -> mpsc::Receiver<OpusPacket>`, `spawn_decoder_playback(rx, sink) -> JoinHandle<Result<()>>`.
- `resample.rs`: `InputConverter::{new, push, flush}` (device format to 48 kHz mono frames); `OutputConverter` is crate-private.
- `jitter.rs`: `JitterBuffer::{new, push, pop_into, buffered, underruns, dropped_samples}`.
- `latency.rs`: `DEFAULT_STREAM_DELAY_MS` (40), `device_latency()`, `DeviceLatency` setters and getters, `DelaySample`, `DelayEstimator::{new, delay_ms, observe}`.
- `volume.rs`: `set_output_volume(percent)`, `output_volume`, `set_output_off`, `output_off`, `played_volume` (0 while off, else the volume), `gain(percent)` (the squared factor), `scale(frame, percent)` (borrowed at 100). Re-exported from `mod.rs`; always compiled.
- `device.rs` (`devices`): `Capture::start(Option<&str>)`, `Playback::{start, start_with_tap, underruns}`, `DeviceInfo {id, name, is_default}` (built from `devices` entries), `list_input_devices`, `list_output_devices`. Listing and `pick_device` call `devices::audio_inputs`, `audio_outputs` and `pick_audio_device`; the rule for matching a wanted id or name lives in the `devices` crate, and on Linux it picks the sound server's source or sink rather than a raw ALSA card.
- `aec.rs` (`aec`): `AudioProcessor::{new, with_options, set_stream_delay_ms, stream_delay_ms, process_render, process_capture}`, `ProcessingOptions {echo_cancellation, noise_suppression}` (noise suppression also runs RNNoise on every 10 ms capture chunk after the `sonora` chain), `echo_cancelled(source, processor) -> (EchoCancelled<S>, EchoReference)`, `EchoReference::push`.

## Invariants
- PCM is 48 kHz mono in `FRAME_SAMPLES` (960) frames [../types.rs:SAMPLE_RATE, FRAME_SAMPLES].
- `OpusEncoder::encode` takes exactly one frame and caps output at 1275 bytes; the encoder is VoIP, 32 kbit/s, in-band FEC, 10% expected loss, DTX on [codec.rs:OpusEncoder::new, encode, MAX_PACKET].
- `OpusDecoder::decode` returns whole 20 ms frames: one for a 20 ms packet, two or three for the 40/60 ms packets a meeting's media server sends (room for 120 ms, mono or stereo, one frame or several); a packet shorter than 20 ms (10, 5, 2.5 ms, allowed by our `minptime=10`) is held until later packets complete a frame, never padded (padding played it at half speed); an empty packet is concealed as one frame (libopus conceals as much as the buffer holds); `spawn_decoder_playback` writes them to the sink one frame at a time, and skips a packet that does not decode instead of concealing it (SRTP authenticated it, so it is not lost audio; concealing added time that never was) [codec.rs:OpusDecoder::decode, conceal, MAX_PACKET_SAMPLES, pending; pipeline.rs:spawn_decoder_playback].
- `OPUS_SILENCE` is sent instead of microphone audio while muted, because the media server ends a call that carries no RTP [codec.rs:OPUS_SILENCE]. Its packets go out with audio level 127 (silence) and no marker bit after the first (`media::AudioSender`).
- The audio processor accepts only 480 or 960 samples per call (otherwise `Error::Audio`); its stream delay is clamped to 0..=500 ms and set before every capture chunk [aec.rs:check_len, set_stream_delay_ms, process_capture].
- The echo reference queue holds at most 50 frames and `push` never blocks (frames are dropped when full) [aec.rs:REFERENCE_DEPTH, EchoReference::push].
- Delay estimates are clamped to 10..=400 ms, device latencies above 400 ms are ignored, and a change needs more than 10 ms of difference [latency.rs:MIN_DELAY_MS, MAX_DELAY_MS, MAX_DEVICE_LATENCY_MS, HYSTERESIS_MS].
- `Capture` never ends: once its stream delivers nothing for 1 s (an ALSA error that does not clear, the device unplugged; cpal only reports these to a logging callback) it yields silence one frame time (20 ms) apart, so a call keeps sending RTP, and opens the device again (the wanted one, else the default) 3 s later and then every 3 s until frames come (not at once: a Bluetooth headset switching profiles pauses its streams for a second or two) [device.rs:Watched, STALL, REOPEN_EVERY, FRAME_TIME, Capture::start].
- `Playback` counts its output callbacks; when the count has not moved for 1 s while frames are written, and still not 3 s later, `write_frame` opens the device again (the wanted one, else the default) with a playout buffer made for its format and the same tap, retried every 3 s until callbacks come. The playout buffer's lock is taken poisoned or not, so a panic can neither silence the callback nor end the playback task [device.rs:Heartbeat, Output::open, Playback::reopen, lock].
- Capture is bounded to 50 frames; playout starts after 3 frames and drops the oldest audio above 10; an underrun pads with silence and primes again. The playback tap runs on the audio thread and must not block [device.rs:CAPTURE_DEPTH, PLAYOUT_PREFILL_FRAMES, PLAYOUT_MAX_FRAMES, jitter.rs:JitterBuffer].
- Output volume is 0..=100 percent (larger values are 100) and is applied squared; `Playback::write_frame` scales every frame by `played_volume()` before conversion, and the system volume is untouched [volume.rs:gain, set_output_volume, device.rs:Playback::write_frame].
- Unclocked sources should be wrapped in `Paced`; `spawn_capture_encoder` needs a tokio runtime [pipeline.rs:spawn_capture_encoder].
- `WavSource` reads the whole file up front and accepts integer WAVs of 1..=32 bits or float [source.rs:WavSource::open].

## Side Effects
- Opens `cpal` input and output streams on the device chosen through the `devices` crate and starts them; callbacks run on audio threads [device.rs:Capture::start, Playback, pick_device].
- Spawns tokio tasks for capture encoding and decode playback [pipeline.rs]; opening a stopped device again, and dropping the stopped stream, run on tokio's blocking pool [device.rs:Watched::reopen].
- A process-wide static of relaxed atomics holds the device latencies; `device.rs` writes it, `aec.rs` reads it, and dropping `Capture` or `Playback` resets it [latency.rs:DEVICE_LATENCY, device.rs:Drop].
- Two more process-wide atomics hold the output volume (default 100) and the output-off flag; they are never reset by dropping a stream [volume.rs:OUTPUT_PERCENT, OUTPUT_OFF].
- Reads and writes WAV files on disk [source.rs:WavSource::open, WavSink::create].
- `tracing` logs: device name, rate and format at info, the AEC delay at info, warnings on stream errors and dropped frames.
- No environment variables are read.

## Verification
- Run: `cargo test -p calling`
