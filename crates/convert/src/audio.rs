//! Audio to MP3 or WAV. The input is read to 16-bit-able PCM first: Ogg Opus (the `ogg` crate
//! reads the packets, `opus` decodes them), WAV (`hound`), and AAC in MP4 or MP3 through
//! `voice::decode` (symphonia, mono). Output WAV is 16-bit PCM with the sample rate and channels of
//! the input; output MP3 is 128 kbps from LAME.

use crate::{Error, Format, Result};
use std::io::Cursor;

/// Decoded audio: interleaved samples in -1.0..=1.0.
struct Pcm {
    samples: Vec<f32>,
    rate: u32,
    channels: u16,
}

pub(crate) fn convert(bytes: Vec<u8>, format: Format) -> Result<Vec<u8>> {
    match format {
        Format::Wav if is_wav(&bytes) => return Ok(bytes),
        Format::Mp3 if is_mp3(&bytes) => return Ok(bytes),
        _ => {}
    }
    let pcm = decode(&bytes)?;
    if pcm.samples.is_empty() || pcm.rate == 0 {
        return Err(Error::Decode("no audio".into()));
    }
    match format {
        Format::Wav => to_wav(&pcm),
        Format::Mp3 => to_mp3(&pcm),
        _ => Ok(bytes),
    }
}

fn is_wav(bytes: &[u8]) -> bool {
    bytes.starts_with(b"RIFF") && bytes.get(8..).is_some_and(|rest| rest.starts_with(b"WAVE"))
}

/// An ID3 tag, or an MPEG audio frame header (sync, and a layer other than AAC's `00`).
fn is_mp3(bytes: &[u8]) -> bool {
    bytes.starts_with(b"ID3")
        || (bytes.len() > 2 && bytes[0] == 0xFF && bytes[1] & 0xE0 == 0xE0 && bytes[1] & 0x06 != 0)
}

/// An Ogg file whose first packet is Opus' header.
fn is_ogg_opus(bytes: &[u8]) -> bool {
    bytes.starts_with(b"OggS")
        && bytes
            .get(28..)
            .is_some_and(|rest| rest.starts_with(b"OpusHead"))
}

fn decode(bytes: &[u8]) -> Result<Pcm> {
    if is_wav(bytes) {
        decode_wav(bytes)
    } else if is_ogg_opus(bytes) {
        decode_opus(bytes)
    } else {
        let clip = voice::decode(bytes).map_err(|e| Error::Decode(e.to_string()))?;
        Ok(Pcm {
            samples: clip.samples,
            rate: clip.sample_rate,
            channels: 1,
        })
    }
}

fn decode_wav(bytes: &[u8]) -> Result<Pcm> {
    let bad = |e: hound::Error| Error::Decode(e.to_string());
    let mut reader = hound::WavReader::new(Cursor::new(bytes)).map_err(bad)?;
    let spec = reader.spec();
    if !(1..=2).contains(&spec.channels) {
        return Err(Error::Decode("more than two channels".into()));
    }
    let samples = match spec.sample_format {
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(bad)?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample.clamp(1, 32) - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|s| s as f32 * scale))
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(bad)?
        }
    };
    Ok(Pcm {
        samples,
        rate: spec.sample_rate,
        channels: spec.channels,
    })
}

/// Opus always decodes at 48 kHz. The pre-skip the header names is dropped from the start.
fn decode_opus(bytes: &[u8]) -> Result<Pcm> {
    let bad = |e: ogg::OggReadError| Error::Decode(e.to_string());
    let mut reader = ogg::PacketReader::new(Cursor::new(bytes));
    let head = reader.read_packet_expected().map_err(bad)?;
    let h = &head.data;
    if h.len() < 19 || !h.starts_with(b"OpusHead") {
        return Err(Error::Decode("not an Opus file".into()));
    }
    let (channels, pre_skip, family) = (h[9] as usize, u16::from_le_bytes([h[10], h[11]]), h[18]);
    let layout = match (family, channels) {
        (0, 1) => opus::Channels::Mono,
        (0, 2) => opus::Channels::Stereo,
        _ => return Err(Error::Decode("this Opus layout is not supported".into())),
    };
    // The comment header.
    reader.read_packet_expected().map_err(bad)?;
    let mut decoder =
        opus::Decoder::new(48_000, layout).map_err(|e| Error::Decode(e.to_string()))?;
    // The longest Opus frame is 120 ms.
    let mut frame = vec![0f32; 5760 * channels];
    let mut samples: Vec<f32> = Vec::new();
    loop {
        let packet = match reader.read_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            // A truncated file keeps what was decoded.
            Err(_) if !samples.is_empty() => break,
            Err(e) => return Err(bad(e)),
        };
        if packet.data.is_empty() {
            continue;
        }
        let n = decoder
            .decode_float(&packet.data, &mut frame, false)
            .map_err(|e| Error::Decode(e.to_string()))?;
        samples.extend_from_slice(&frame[..n * channels]);
    }
    samples.drain(..(pre_skip as usize * channels).min(samples.len()));
    Ok(Pcm {
        samples,
        rate: 48_000,
        channels: channels as u16,
    })
}

fn to_i16(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

fn to_wav(pcm: &Pcm) -> Result<Vec<u8>> {
    let bad = |e: hound::Error| Error::Encode(e.to_string());
    let spec = hound::WavSpec {
        channels: pcm.channels,
        sample_rate: pcm.rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut out = Cursor::new(Vec::with_capacity(pcm.samples.len() * 2 + 44));
    {
        let mut writer = hound::WavWriter::new(&mut out, spec).map_err(bad)?;
        for &s in &pcm.samples {
            writer.write_sample(to_i16(s)).map_err(bad)?;
        }
        writer.finalize().map_err(bad)?;
    }
    Ok(out.into_inner())
}

fn to_mp3(pcm: &Pcm) -> Result<Vec<u8>> {
    use mp3lame_encoder::{Bitrate, Builder, DualPcm, FlushNoGap, Mode, MonoPcm, Quality};
    let bad = |what: &str, e: &dyn std::fmt::Display| Error::Encode(format!("{what}: {e}"));
    let mut builder = Builder::new().ok_or_else(|| Error::Encode("no LAME encoder".into()))?;
    let mono = pcm.channels == 1;
    builder
        .set_num_channels(pcm.channels as u8)
        .map_err(|e| bad("channels", &e))?;
    builder
        .set_sample_rate(pcm.rate)
        .map_err(|e| bad("sample rate", &e))?;
    builder
        .set_mode(if mono { Mode::Mono } else { Mode::JointStereo })
        .map_err(|e| bad("mode", &e))?;
    builder
        .set_brate(Bitrate::Kbps128)
        .map_err(|e| bad("bitrate", &e))?;
    builder
        .set_quality(Quality::Good)
        .map_err(|e| bad("quality", &e))?;
    let mut encoder = builder.build().map_err(|e| bad("setup", &e))?;

    // Whole frames only: a stray last sample of a stereo file is dropped.
    let whole = pcm.samples.len() / pcm.channels as usize * pcm.channels as usize;
    let ints: Vec<i16> = pcm.samples[..whole].iter().map(|&s| to_i16(s)).collect();
    let mut out: Vec<u8> = Vec::new();
    // About a second at a time keeps the output buffer small.
    const FRAMES: usize = 32 * 1152;
    for chunk in ints.chunks(FRAMES * pcm.channels as usize) {
        out.reserve(mp3lame_encoder::max_required_buffer_size(chunk.len()));
        if mono {
            encoder
                .encode_to_vec(MonoPcm(chunk), &mut out)
                .map_err(|e| bad("encode", &e))?;
        } else {
            let left: Vec<i16> = chunk.iter().step_by(2).copied().collect();
            let right: Vec<i16> = chunk.iter().skip(1).step_by(2).copied().collect();
            encoder
                .encode_to_vec(
                    DualPcm {
                        left: &left,
                        right: &right,
                    },
                    &mut out,
                )
                .map_err(|e| bad("encode", &e))?;
        }
    }
    out.reserve(mp3lame_encoder::max_required_buffer_size(0));
    encoder
        .flush_to_vec::<FlushNoGap>(&mut out)
        .map_err(|e| bad("encode", &e))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `frames` frames of a 440 Hz tone at `rate`, `channels` interleaved copies.
    fn sine(frames: usize, rate: u32, channels: u16) -> Pcm {
        let mut samples = Vec::new();
        for i in 0..frames {
            let s = (i as f32 / rate as f32 * 440.0 * std::f32::consts::TAU).sin() * 0.5;
            samples.extend(std::iter::repeat_n(s, channels as usize));
        }
        Pcm {
            samples,
            rate,
            channels,
        }
    }

    /// A one-second Ogg Opus file of the tone, built the way an Opus recorder writes one.
    fn ogg_opus(channels: u16) -> Vec<u8> {
        use ogg::writing::{PacketWriteEndInfo, PacketWriter};
        let layout = if channels == 1 {
            opus::Channels::Mono
        } else {
            opus::Channels::Stereo
        };
        let mut encoder = opus::Encoder::new(48_000, layout, opus::Application::Audio).unwrap();
        let tone = sine(48_000, 48_000, channels);
        let mut writer = PacketWriter::new(Cursor::new(Vec::new()));
        let mut head = b"OpusHead".to_vec();
        head.extend([1, channels as u8, 0, 0]);
        head.extend(48_000u32.to_le_bytes());
        head.extend([0, 0, 0]);
        writer
            .write_packet(head, 1, PacketWriteEndInfo::EndPage, 0)
            .unwrap();
        let mut tags = b"OpusTags".to_vec();
        tags.extend(0u32.to_le_bytes());
        tags.extend(0u32.to_le_bytes());
        writer
            .write_packet(tags, 1, PacketWriteEndInfo::EndPage, 0)
            .unwrap();
        let frame = 960 * channels as usize;
        let frames: Vec<&[f32]> = tone.samples.chunks_exact(frame).collect();
        let mut buf = vec![0u8; 4000];
        for (i, chunk) in frames.iter().enumerate() {
            let n = encoder.encode_float(chunk, &mut buf).unwrap();
            let end = if i + 1 == frames.len() {
                PacketWriteEndInfo::EndStream
            } else {
                PacketWriteEndInfo::NormalPacket
            };
            writer
                .write_packet(buf[..n].to_vec(), 1, end, (i as u64 + 1) * 960)
                .unwrap();
        }
        writer.into_inner().into_inner()
    }

    fn wav_spec(bytes: &[u8]) -> (hound::WavSpec, u32) {
        let reader = hound::WavReader::new(Cursor::new(bytes)).expect("a valid WAV file");
        (reader.spec(), reader.duration())
    }

    #[test]
    fn an_opus_file_becomes_a_wav_with_its_rate_and_channels() {
        for channels in [1u16, 2] {
            let wav = convert(ogg_opus(channels), Format::Wav).unwrap();
            assert_eq!(&wav[..4], b"RIFF");
            assert_eq!(&wav[8..12], b"WAVE");
            let (spec, frames) = wav_spec(&wav);
            assert_eq!(spec.sample_rate, 48_000);
            assert_eq!(spec.channels, channels);
            assert_eq!(spec.bits_per_sample, 16);
            // One second, give or take the codec's frame rounding.
            assert!((47_000..=49_000).contains(&frames), "{frames} frames");
        }
    }

    #[test]
    fn the_wav_of_an_opus_file_is_not_silent() {
        let wav = convert(ogg_opus(1), Format::Wav).unwrap();
        let mut reader = hound::WavReader::new(Cursor::new(wav)).unwrap();
        let peak = reader
            .samples::<i16>()
            .map(|s| s.unwrap().unsigned_abs())
            .max()
            .unwrap();
        assert!(peak > 5_000, "peak {peak}");
    }

    #[test]
    fn an_opus_file_becomes_an_mp3() {
        let mp3 = convert(ogg_opus(2), Format::Mp3).unwrap();
        assert!(
            is_mp3(&mp3),
            "starts with {:02x?}",
            &mp3[..4.min(mp3.len())]
        );
        assert!(mp3.len() > 4_000, "{} bytes", mp3.len());
    }

    #[test]
    fn a_wav_becomes_an_mp3_and_an_mp3_becomes_a_wav() {
        let wav = to_wav(&sine(44_100, 44_100, 1)).unwrap();
        let mp3 = convert(wav.clone(), Format::Mp3).unwrap();
        assert!(is_mp3(&mp3));
        let back = convert(mp3, Format::Wav).unwrap();
        let (spec, frames) = wav_spec(&back);
        assert_eq!(spec.sample_rate, 44_100);
        assert_eq!(spec.channels, 1);
        assert!((43_000..=47_000).contains(&frames), "{frames} frames");
    }

    #[test]
    fn a_file_already_in_the_format_is_not_converted_again() {
        let wav = to_wav(&sine(4_410, 44_100, 2)).unwrap();
        assert_eq!(convert(wav.clone(), Format::Wav).unwrap(), wav);
        let mp3 = to_mp3(&sine(44_100, 44_100, 2)).unwrap();
        assert_eq!(convert(mp3.clone(), Format::Mp3).unwrap(), mp3);
    }

    #[test]
    fn an_empty_recording_is_an_error() {
        let silent_nothing = to_wav(&Pcm {
            samples: Vec::new(),
            rate: 48_000,
            channels: 1,
        })
        .unwrap();
        assert!(convert(silent_nothing, Format::Mp3).is_err());
    }
}
