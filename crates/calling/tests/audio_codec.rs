mod audio_common;
use audio_common::*;
use calling::audio::{MAX_CONCEALED_SAMPLES, OPUS_SILENCE, OpusDecoder, OpusEncoder};
use calling::{FRAME_SAMPLES, SAMPLE_RATE};

const RATE: f64 = SAMPLE_RATE as f64;

fn roundtrip(freq: f64, frames: usize) -> Vec<i16> {
    let pcm = sine(freq, RATE, 0.5, FRAME_SAMPLES * frames);
    let mut enc = OpusEncoder::new().unwrap();
    let mut dec = OpusDecoder::new().unwrap();
    let mut out = Vec::new();
    for frame in pcm.chunks(FRAME_SAMPLES) {
        let packet = enc.encode(frame).unwrap();
        assert!(
            !packet.is_empty() && packet.len() < 400,
            "packet {} bytes",
            packet.len()
        );
        let decoded = dec.decode(&packet).unwrap();
        assert_eq!(decoded.len(), FRAME_SAMPLES);
        out.extend(decoded);
    }
    out
}

#[test]
fn tone_survives_opus_roundtrip() {
    let out = roundtrip(1000.0, 25);
    // Skip the codec's start-up transient.
    let steady = &out[FRAME_SAMPLES * 5..];
    assert_eq!(
        dominant(steady, &[500.0, 800.0, 1000.0, 1200.0, 2000.0], RATE),
        1000.0
    );
    let level = rms(steady);
    // A 0.5-amplitude sine has RMS ~0.354.
    assert!((0.2..0.5).contains(&level), "rms {level}");
}

#[test]
fn silence_encodes_small_and_decodes_quiet() {
    let mut enc = OpusEncoder::new().unwrap();
    let mut dec = OpusDecoder::new().unwrap();
    let mut last = Vec::new();
    // DTX kicks in after ~200 ms of silence: 1-byte packets, with an occasional ~20-byte
    // comfort-noise refresh.
    let mut tiny = 0;
    for i in 0..80 {
        let packet = enc.encode(&[0i16; FRAME_SAMPLES]).unwrap();
        if i >= 20 && packet.len() <= 2 {
            tiny += 1;
        }
        last = dec.decode(&packet).unwrap();
    }
    assert!(tiny >= 50, "only {tiny} of 60 packets were DTX-sized");
    assert!(rms(&last) < 0.01);
}

#[test]
fn concealment_returns_full_frame_and_continues_tone() {
    let pcm = sine(1000.0, RATE, 0.5, FRAME_SAMPLES * 12);
    let mut enc = OpusEncoder::new().unwrap();
    let mut dec = OpusDecoder::new().unwrap();
    for frame in pcm.chunks(FRAME_SAMPLES).take(10) {
        dec.decode(&enc.encode(frame).unwrap()).unwrap();
    }
    let concealed = dec.conceal().unwrap();
    assert_eq!(concealed.len(), FRAME_SAMPLES);
    assert!(
        rms(&concealed) > 0.05,
        "PLC should extrapolate the tone, rms {}",
        rms(&concealed)
    );
    // An empty packet means "lost" and is concealed the same way.
    assert_eq!(dec.decode(&[]).unwrap().len(), FRAME_SAMPLES);
}

#[test]
fn encoder_rejects_wrong_frame_length() {
    let mut enc = OpusEncoder::new().unwrap();
    assert!(enc.encode(&[0i16; 100]).is_err());
}

#[test]
fn decoder_rejects_garbage() {
    let mut dec = OpusDecoder::new().unwrap();
    assert!(dec.decode(&[0xff; 3]).is_err());
}

#[test]
fn the_mute_silence_frame_decodes_to_a_silent_20ms_frame() {
    let mut dec = OpusDecoder::new().unwrap();
    // Several in a row, as a muted call sends them.
    for _ in 0..5 {
        let frame = dec.decode(&OPUS_SILENCE).unwrap();
        assert_eq!(frame.len(), FRAME_SAMPLES);
        assert!(frame.iter().all(|&s| s == 0), "not silent: {frame:?}");
    }
}

/// A meeting's media server sends Opus packets of 40 or 60 ms. Decoding one into a 20 ms buffer
/// failed ("buffer too small"), every such packet was concealed and the meeting's audio broke
/// up (live 2026-11-30). A long packet decodes whole, in 20 ms frames.
#[test]
fn a_packet_longer_than_20_ms_decodes_whole() {
    for frames in [2usize, 3] {
        let pcm = sine(1000.0, RATE, 0.5, FRAME_SAMPLES * frames);
        let mut enc =
            opus::Encoder::new(SAMPLE_RATE, opus::Channels::Mono, opus::Application::Voip).unwrap();
        let packet = enc.encode_vec(&pcm, 4000).unwrap();
        let mut dec = OpusDecoder::new().unwrap();
        let decoded = dec.decode(&packet).unwrap();
        assert_eq!(decoded.len(), FRAME_SAMPLES * frames, "{frames} frames");
    }
}

/// Concealing a lost packet still gives one 20 ms frame, whatever came before it.
#[test]
fn a_lost_packet_after_a_long_one_is_concealed_as_one_frame() {
    let pcm = sine(1000.0, RATE, 0.5, FRAME_SAMPLES * 3);
    let mut enc =
        opus::Encoder::new(SAMPLE_RATE, opus::Channels::Mono, opus::Application::Voip).unwrap();
    let packet = enc.encode_vec(&pcm, 4000).unwrap();
    let mut dec = OpusDecoder::new().unwrap();
    dec.decode(&packet).unwrap();
    assert_eq!(dec.conceal().unwrap().len(), FRAME_SAMPLES);
}

/// Opus allows packets up to 120 ms, in one frame or several (code 3), mono or stereo. Every
/// one of them decodes whole (a 120 ms one is six frames), not "buffer too small" or concealed.
#[test]
fn every_opus_packet_up_to_120_ms_decodes_whole() {
    for (channels, interleaved) in [(opus::Channels::Mono, 1), (opus::Channels::Stereo, 2)] {
        for frames in 1..=6usize {
            let pcm = sine(1000.0, RATE, 0.5, FRAME_SAMPLES * frames * interleaved);
            let mut enc =
                opus::Encoder::new(SAMPLE_RATE, channels, opus::Application::Voip).unwrap();
            let packet = enc.encode_vec(&pcm, 4000).unwrap();
            let mut dec = OpusDecoder::new().unwrap();
            let decoded = dec.decode(&packet).unwrap();
            assert_eq!(
                decoded.len(),
                FRAME_SAMPLES * frames,
                "{channels:?}, {frames} frames"
            );
        }
    }
}

/// Our offer says `minptime=10`, so a sender may packetize 10 ms (or 5 and 2.5 ms). Each such
/// packet was padded with silence to a whole 20 ms frame: the speaker played every 10 ms of
/// speech as 20 ms, fell behind twice as fast as the audio came in, and the playout buffer threw
/// away what overflowed. Short packets are now joined into whole frames: as many samples come
/// out as went in.
#[test]
fn packets_shorter_than_20_ms_are_joined_not_padded() {
    for (samples, packets) in [(480usize, 10usize), (240, 20), (120, 40)] {
        let pcm = sine(1000.0, RATE, 0.5, samples * packets);
        let mut enc =
            opus::Encoder::new(SAMPLE_RATE, opus::Channels::Mono, opus::Application::Voip).unwrap();
        let mut dec = OpusDecoder::new().unwrap();
        let mut out = Vec::new();
        for chunk in pcm.chunks(samples) {
            let decoded = dec.decode(&enc.encode_vec(chunk, 4000).unwrap()).unwrap();
            assert!(
                decoded.len().is_multiple_of(FRAME_SAMPLES),
                "whole frames only"
            );
            out.extend(decoded);
        }
        assert_eq!(out.len(), samples * packets, "{samples}-sample packets");
    }
}

/// Lost packets are made up as long as the packet after them (a 60 ms one: three frames each),
/// the last from that packet's in-band FEC, and never more than 120 ms however many were lost.
#[test]
fn lost_packets_are_recovered_as_long_as_the_next_one_up_to_a_cap() {
    let mut enc = OpusEncoder::new().unwrap();
    let mut dec = OpusDecoder::new().unwrap();
    let pcm = sine(1000.0, RATE, 0.5, FRAME_SAMPLES * 12);
    let packets: Vec<Vec<u8>> = pcm
        .chunks(FRAME_SAMPLES)
        .map(|f| enc.encode(f).unwrap())
        .collect();
    for p in &packets[..8] {
        dec.decode(p).unwrap();
    }
    // Packet 8 lost: rebuilt from 9.
    let rebuilt = dec.recover(1, &packets[9]).unwrap();
    assert_eq!(rebuilt.len(), FRAME_SAMPLES);
    assert!(rms(&rebuilt) > 0.05, "rms {}", rms(&rebuilt));
    assert_eq!(dec.decode(&packets[9]).unwrap().len(), FRAME_SAMPLES);
    // Many lost: capped.
    assert_eq!(
        dec.recover(40, &packets[10]).unwrap().len(),
        MAX_CONCEALED_SAMPLES
    );
    assert!(dec.recover(0, &packets[10]).unwrap().is_empty());

    let long = sine(1000.0, RATE, 0.5, FRAME_SAMPLES * 3);
    let mut enc60 =
        opus::Encoder::new(SAMPLE_RATE, opus::Channels::Mono, opus::Application::Voip).unwrap();
    let p60 = enc60.encode_vec(&long, 4000).unwrap();
    let mut dec = OpusDecoder::new().unwrap();
    dec.decode(&p60).unwrap();
    assert_eq!(dec.recover(1, &p60).unwrap().len(), FRAME_SAMPLES * 3);
}
