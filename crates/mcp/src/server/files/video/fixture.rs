//! Videos made at test time, so no binary fixture is checked in: H.264 from OpenH264's encoder,
//! the sound of the speed test's voice clip (`stt::SPEED_TEST_CLIP`, AAC), written by `mp4`.

use super::{Cursor, Tables, Track, samples, tracks};

/// What [`movie`] makes.
#[derive(Debug, Clone, Copy)]
pub struct Spec {
    /// How many pictures, at `fps` a second.
    pub frames: u32,
    pub fps: u32,
    /// A sync picture every this many pictures.
    pub keyframe_every: u32,
    /// Even sides (the encoder's input).
    pub width: usize,
    pub height: usize,
    /// Add the voice clip's sound as a second track.
    pub sound: bool,
}

impl Default for Spec {
    fn default() -> Self {
        Spec {
            frames: 40,
            fps: 10,
            keyframe_every: 10,
            width: 64,
            height: 48,
            sound: true,
        }
    }
}

/// An MP4 of `spec`: picture `i` is one colour that brightens with `i`.
pub fn movie(spec: Spec) -> Vec<u8> {
    use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, IntraFramePeriod};
    use openh264::formats::{RgbSliceU8, YUVBuffer};
    use openh264::{OpenH264API, Timestamp};

    let config = EncoderConfig::new()
        .bitrate(BitRate::from_bps(400_000))
        .max_frame_rate(FrameRate::from_hz(spec.fps as f32))
        .skip_frames(false)
        .intra_frame_period(IntraFramePeriod::from_num_frames(spec.keyframe_every));
    let mut encoder = Encoder::with_api_config(OpenH264API::from_source(), config).unwrap();
    let step = 1000 / spec.fps;
    let mut params: Vec<Vec<u8>> = Vec::new();
    let mut pictures = Vec::new();
    for i in 0..spec.frames {
        let level = (40 + i * 5).min(250) as u8;
        let rgb = vec![level; spec.width * spec.height * 3];
        let yuv = YUVBuffer::from_rgb_source(RgbSliceU8::new(&rgb, (spec.width, spec.height)));
        let encoded = encoder
            .encode_at(&yuv, Timestamp::from_millis(u64::from(i * step)))
            .unwrap();
        let sync = matches!(
            encoded.frame_type(),
            openh264::encoder::FrameType::IDR | openh264::encoder::FrameType::I
        );
        let mut sample = Vec::new();
        for nal in openh264::nal_units(&encoded.to_vec()) {
            let start = nal.iter().position(|&b| b == 1).unwrap() + 1;
            let unit = &nal[start..];
            match unit[0] & 0x1f {
                7 | 8 => {
                    if !params.iter().any(|p| p == unit) {
                        params.push(unit.to_vec());
                    }
                }
                _ => {
                    sample.extend_from_slice(&(unit.len() as u32).to_be_bytes());
                    sample.extend_from_slice(unit);
                }
            }
        }
        pictures.push((sample, sync));
    }
    let sps = params.iter().find(|p| p[0] & 0x1f == 7).unwrap().clone();
    let pps = params.iter().find(|p| p[0] & 0x1f == 8).unwrap().clone();
    let brand = |s: &str| s.parse::<mp4::FourCC>().unwrap();
    let mut w = mp4::Mp4Writer::write_start(
        Cursor::new(Vec::new()),
        &mp4::Mp4Config {
            major_brand: brand("isom"),
            minor_version: 512,
            compatible_brands: vec![brand("isom"), brand("iso2"), brand("avc1"), brand("mp41")],
            timescale: 1000,
        },
    )
    .unwrap();
    w.add_track(&mp4::TrackConfig {
        track_type: mp4::TrackType::Video,
        timescale: 1000,
        language: "und".into(),
        media_conf: mp4::MediaConfig::AvcConfig(mp4::AvcConfig {
            width: spec.width as u16,
            height: spec.height as u16,
            seq_param_set: sps,
            pic_param_set: pps,
        }),
    })
    .unwrap();
    for (i, (sample, sync)) in pictures.into_iter().enumerate() {
        w.write_sample(
            1,
            &mp4::Mp4Sample {
                start_time: u64::from(i as u32 * step),
                duration: step,
                rendering_offset: 0,
                is_sync: sync,
                bytes: bytes::Bytes::from(sample),
            },
        )
        .unwrap();
    }
    if spec.sound {
        let clip = stt::SPEED_TEST_CLIP;
        let (track, samples) = clip_sound(clip);
        let a = track.aac.as_ref().unwrap();
        w.add_track(&mp4::TrackConfig {
            track_type: mp4::TrackType::Audio,
            timescale: track.timescale,
            language: "und".into(),
            media_conf: mp4::MediaConfig::AacConfig(mp4::AacConfig {
                bitrate: a.bitrate,
                profile: mp4::AudioObjectType::try_from(a.profile).unwrap(),
                freq_index: mp4::SampleFreqIndex::try_from(a.freq_index).unwrap(),
                chan_conf: mp4::ChannelConfig::try_from(a.chan_conf).unwrap(),
            }),
        })
        .unwrap();
        for s in samples {
            w.write_sample(
                2,
                &mp4::Mp4Sample {
                    start_time: s.dts,
                    duration: s.duration,
                    rendering_offset: 0,
                    is_sync: true,
                    bytes: bytes::Bytes::copy_from_slice(&clip[s.offset..s.offset + s.size]),
                },
            )
            .unwrap();
        }
    }
    w.write_end().unwrap();
    w.into_writer().into_inner()
}

/// The sound track of the voice clip `clip` and its samples.
fn clip_sound(clip: &[u8]) -> (Track, Vec<super::Sample>) {
    let movie = mp4::Mp4Reader::read_header(Cursor::new(clip), clip.len() as u64).unwrap();
    let track = tracks(&movie)
        .into_iter()
        .find(|t| &t.handler == b"soun")
        .unwrap();
    let all = samples(&track.tables, clip.len()).unwrap();
    (track, all)
}

/// `movie` with the codec of its video track's sample entry renamed to `codec` (an `hvc1`
/// stands for an iPhone's HEVC video): `mp4` then no longer reads it as H.264.
pub fn renamed_codec(mut movie: Vec<u8>, codec: &[u8; 4]) -> Vec<u8> {
    let moov = movie.windows(4).rposition(|w| w == b"moov").unwrap();
    let at = moov + movie[moov..].windows(4).position(|w| w == b"avc1").unwrap();
    movie[at..at + 4].copy_from_slice(codec);
    movie
}

/// The tables of the video track of `movie`, for tests that change them.
pub(super) fn video_tables(movie: &[u8]) -> Tables {
    let m = mp4::Mp4Reader::read_header(Cursor::new(movie), movie.len() as u64).unwrap();
    tracks(&m)
        .into_iter()
        .find(|t| &t.handler == b"vide")
        .unwrap()
        .tables
}
