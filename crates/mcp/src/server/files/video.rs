//! What `read_attachment` hands to the AI for a video file (MP4, MOV, M4V, 3GP): its facts
//! (length, picture size, codecs, file size), pictures of evenly spaced moments, and its sound
//! written again as an audio-only MP4 for the speech-to-text engine. Pure: no network, no policy.
//!
//! - **Reading:** `mp4` reads the boxes; the sample tables are walked here with checked
//!   arithmetic, so a damaged or hostile file gives a note or an error, never a panic or a huge
//!   allocation. The sample entry of each track (`avc1`, `hvc1`, `vp09`, `mp4a`, ...) is read by a
//!   small box walker of its own, so a codec `mp4` does not know is still named.
//! - **Pictures:** H.264 only, through OpenH264 (the decoder of calls). A video is cut into
//!   [`frame_count`] moments, each in the middle of its stretch; one call shows
//!   [`FRAMES_PER_CALL`] of them from the one `page` names. A moment is decoded from the sync
//!   sample before it, at most [`MAX_LEAD`] samples on (else the last one decoded is shown, at its
//!   own time), at most [`MAX_DECODED`] samples a call, and nothing after [`DECODE_BUDGET`].
//! - **Sound:** an AAC track is copied, sample by sample, into a new MP4 with no pictures. The
//!   engines decode it as they decode a voice message (AAC in MP4 too), and nothing of the
//!   pictures reaches a cloud engine.

use crate::gateway::FileFailure;
use crate::server::attachments::{PreparedImage, prepare_rgb};
use std::io::Cursor;
use std::ops::Range;
use std::time::{Duration, Instant};

/// The moments one call shows, from the one `page` names.
pub const FRAMES_PER_CALL: u32 = 6;
/// A video is cut into one moment per this much of it, at least [`FRAMES_PER_CALL`] and at most
/// [`MAX_FRAMES`] moments.
const FRAME_EVERY_MS: u64 = 5_000;
/// The most moments a video is cut into: a long video is shown more sparsely.
pub const MAX_FRAMES: u32 = 120;
/// The most samples decoded for one moment from its sync sample (5 s at 30 frames a second).
const MAX_LEAD: usize = 150;
/// The most samples decoded in one call, every moment together.
const MAX_DECODED: usize = 600;
/// Decoding stops after this; the pictures decoded so far are returned. Below the gateway's own
/// limit (`gateway::PREPARE_TIMEOUT`).
const DECODE_BUDGET: Duration = Duration::from_secs(30);
/// The largest picture decoded (4096 x 2304): a 4K phone video still opens.
const MAX_PIXELS: u64 = 4096 * 2304;
/// The most samples one track may have (over 18 hours at 30 frames a second).
const MAX_SAMPLES: usize = 2_000_000;

/// The bytes are no MP4 or MOV at all.
pub const NOT_A_VIDEO: &str =
    "This file could not be read as a video: it is not an MP4 or MOV file, or it is damaged.";
/// A video track whose tables cannot be read.
const DAMAGED: &str = "The pictures of this video could not be read: the file is damaged.";

/// A video track in a codec OpenH264 does not decode.
fn cannot_decode(codec: &str) -> String {
    format!(
        "This video uses {codec}, which IronTeams cannot decode yet, so it has no pictures here."
    )
}

/// What a video file holds, as far as its boxes say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// Its length; 0 when the file does not say.
    pub duration_ms: u64,
    /// The size of the file.
    pub bytes: usize,
    /// The picture's size, when a video track says.
    pub size: Option<(u32, u32)>,
    /// The video codec by name (`H.264`, `HEVC (H.265)`, ...), when it has a video track.
    pub video: Option<String>,
    /// The sound codec by name (`AAC`, ...), when it has a sound track.
    pub sound: Option<String>,
}

/// One picture of a video and the moment it shows.
#[derive(Debug)]
pub struct Frame {
    pub at_ms: u64,
    pub picture: PreparedImage,
}

/// A video for the AI.
#[derive(Debug)]
pub struct Video {
    pub facts: Facts,
    /// The moments `first..first + tried` (from 1) of `count` were asked of the decoder; `frames`
    /// holds the pictures they gave, in order.
    pub first: u32,
    pub tried: u32,
    pub count: u32,
    pub frames: Vec<Frame>,
    /// Why there are no pictures, or fewer than tried: a sentence for the AI.
    pub note: Option<String>,
    /// Why the sound comes with no text (none, a codec IronTeams cannot send), when the caller
    /// wanted it.
    pub sound_note: Option<String>,
}

/// The video in `bytes`: its facts, the pictures of the moments from `page` (from 1), and, when
/// `want_sound`, its sound as an audio-only MP4. Fails only when the bytes hold no MP4 or no
/// track, or `page` is past the last moment; a codec IronTeams cannot decode still gives the
/// facts and a note.
pub fn read(
    bytes: &[u8],
    page: u32,
    want_sound: bool,
) -> Result<(Video, Option<Vec<u8>>), FileFailure> {
    let started = Instant::now();
    let walked = walk(bytes);
    // `mp4` checks its box sizes, but a parser of other people's files is kept from taking the
    // call down with it all the same.
    let movie = std::panic::catch_unwind(|| {
        mp4::Mp4Reader::read_header(Cursor::new(bytes), bytes.len() as u64)
    })
    .map_err(|_| tracing::warn!("mcp: reading a video's boxes panicked"))
    .ok()
    .and_then(|read| {
        read.inspect_err(|err| tracing::info!(%err, "mcp: a video's boxes could not be read"))
            .ok()
    });
    let tracks = movie.as_ref().map(tracks).unwrap_or_default();
    if tracks.is_empty() && walked.tracks.is_empty() {
        return Err(failure("unreadable", NOT_A_VIDEO));
    }
    let fragmented = movie.as_ref().is_some_and(|m| m.is_fragmented());
    let video_track = tracks.iter().find(|t| &t.handler == b"vide");
    let sound_track = tracks.iter().find(|t| &t.handler == b"soun");
    let walked_video = walked.tracks.iter().find(|e| &e.handler == b"vide");
    let walked_sound = walked.tracks.iter().find(|e| &e.handler == b"soun");
    let duration_ms = video_track
        .and_then(Track::duration_ms)
        .or_else(|| sound_track.and_then(Track::duration_ms))
        .or_else(|| {
            movie.as_ref().and_then(|m| {
                let mvhd = &m.moov.mvhd;
                ms(mvhd.duration, mvhd.timescale)
            })
        })
        .or(walked.duration_ms)
        .unwrap_or(0);
    let facts = Facts {
        duration_ms,
        bytes: bytes.len(),
        size: video_track.and_then(|t| t.size),
        video: walked_video.map(|e| e.codec.map_or_else(unknown_codec, video_name)),
        sound: walked_sound.map(|e| {
            e.codec.map_or_else(unknown_codec, |c| {
                sound_name(
                    c,
                    sound_track
                        .and_then(|t| t.aac.as_ref())
                        .map(|a| a.object_type),
                )
            })
        }),
    };
    let mut video = Video {
        facts,
        first: page.max(1),
        tried: 0,
        count: 0,
        frames: Vec::new(),
        note: None,
        sound_note: None,
    };
    match (video_track, walked_video) {
        (None, None) => video.note = Some("This file has no pictures, only sound.".into()),
        (None, Some(e)) if !matches!(e.codec.as_ref(), Some(b"avc1" | b"avc3")) => {
            let name = video.facts.video.clone().unwrap_or_else(unknown_codec);
            video.note = Some(cannot_decode(&name));
        }
        (None, Some(_)) => video.note = Some(DAMAGED.into()),
        (Some(t), _) => pictures(&mut video, t, bytes, fragmented, started + DECODE_BUDGET)?,
    }
    let sound = if want_sound {
        let made = sound_track
            .filter(|t| t.is_aac())
            .map(|t| sound_m4a(t, bytes));
        video.sound_note = match (&made, video.facts.sound.as_deref()) {
            (Some(Some(_)), _) => None,
            (_, None) => Some("This video has no sound.".into()),
            (Some(None), _) | (None, Some("AAC")) => {
                Some("The sound of this video could not be read, so it has no text.".into())
            }
            (None, Some(name)) => Some(format!(
                "Its sound is {name}, which IronTeams cannot transcribe yet."
            )),
        };
        made.flatten()
    } else {
        None
    };
    tracing::info!(
        frames = video.frames.len(),
        tried = video.tried,
        sound = sound.as_ref().map_or(0, Vec::len),
        elapsed_ms = started.elapsed().as_millis() as u64,
        "mcp: video read"
    );
    Ok((video, sound))
}

/// Fills `video` with the pictures of its moments from `video.first`, or the note saying why
/// there are none. `Err` only for a page past the last moment.
fn pictures(
    video: &mut Video,
    t: &Track,
    bytes: &[u8],
    fragmented: bool,
    deadline: Instant,
) -> Result<(), FileFailure> {
    let Some(avc) = t.avc.as_ref().filter(|a| !a.params.is_empty()) else {
        let name = video.facts.video.clone().unwrap_or_else(unknown_codec);
        video.note = Some(cannot_decode(&name));
        return Ok(());
    };
    if t.size
        .is_some_and(|(w, h)| u64::from(w) * u64::from(h) > MAX_PIXELS)
    {
        video.note = Some(
            "The pictures of this video are larger than 4K, too large for IronTeams to decode."
                .into(),
        );
        return Ok(());
    }
    let samples = match samples(&t.tables, bytes.len()) {
        Some(s) if !s.is_empty() && t.timescale > 0 => s,
        _ if fragmented => {
            video.note = Some(
                "This video is stored in fragments, which IronTeams cannot read yet, so it has no pictures here."
                    .into(),
            );
            return Ok(());
        }
        _ => {
            video.note = Some(DAMAGED.into());
            return Ok(());
        }
    };
    let span = t.span(&samples);
    let count = frame_count(video.facts.duration_ms, samples.len());
    video.count = count;
    if video.first > count {
        return Err(failure(
            "missing",
            &format!(
                "This video is shown as {count} pictures; there is no picture {}.",
                video.first
            ),
        ));
    }
    let last = count.min(video.first.saturating_add(FRAMES_PER_CALL - 1));
    let targets: Vec<usize> = (video.first..=last)
        .map(|n| shown_at(&samples, moment(n - 1, count, span)))
        .collect();
    let steps = plan(&samples, &targets, MAX_LEAD, MAX_DECODED);
    let decoded = decode(avc, &samples, bytes, t.timescale, &steps, deadline);
    video.tried = decoded.tried;
    video.frames = decoded.frames;
    let missing = (video.tried as usize).saturating_sub(video.frames.len());
    video.note = if video.tried > 0 && video.frames.is_empty() {
        Some("IronTeams could not decode the pictures of this video.".into())
    } else if missing > 0 {
        Some(format!(
            "{missing} of these moments could not be decoded, so they have no picture."
        ))
    } else {
        None
    };
    if decoded.stopped || (video.tried as usize) < targets.len() {
        let stop = "IronTeams stopped decoding here to keep this call short.";
        video.note = Some(match video.note.take() {
            Some(n) => format!("{n} {stop}"),
            None => stop.to_string(),
        });
    }
    Ok(())
}

// ---- the tracks ----

/// What the box walker reads of each track, in the order of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    /// `vide`, `soun`, ... (zeros when the track has none).
    handler: [u8; 4],
    /// The type of its first sample entry: the codec.
    codec: Option<[u8; 4]>,
}

#[derive(Debug, Default)]
struct Walked {
    tracks: Vec<Entry>,
    /// The length the movie header gives.
    duration_ms: Option<u64>,
}

/// The boxes directly inside `data`, as (type, body). A box whose size runs past `data` ends
/// the walk.
fn boxes(mut data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let head = data.get(..8)?;
        let size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
        let kind = [head[4], head[5], head[6], head[7]];
        let (header, size) = match size {
            // The box runs to the end.
            0 => (8, data.len()),
            // A 64-bit size follows the type.
            1 => {
                let large = data.get(8..16)?;
                let large = u64::from_be_bytes(large.try_into().ok()?);
                (16, usize::try_from(large).ok()?)
            }
            n => (8, usize::try_from(n).ok()?),
        };
        if size < header || size > data.len() {
            data = &[];
            return None;
        }
        let body = &data[header..size];
        data = &data[size..];
        Some((kind, body))
    })
}

fn child<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data).find(|(k, _)| k == kind).map(|(_, body)| body)
}

fn four(data: &[u8], at: usize) -> Option<[u8; 4]> {
    data.get(at..at.checked_add(4)?)?.try_into().ok()
}

/// The handler and codec of every track, and the movie's length, read box by box.
fn walk(file: &[u8]) -> Walked {
    let Some(moov) = child(file, b"moov") else {
        return Walked::default();
    };
    let tracks = boxes(moov)
        .filter(|(k, _)| k == b"trak")
        .map(|(_, trak)| {
            let mdia = child(trak, b"mdia");
            Entry {
                // hdlr: version and flags, a pre-defined field, then the handler type.
                handler: mdia
                    .and_then(|m| child(m, b"hdlr"))
                    .and_then(|h| four(h, 8))
                    .unwrap_or([0; 4]),
                // stsd: version and flags, the entry count, then the first entry's size and type.
                codec: mdia
                    .and_then(|m| child(m, b"minf"))
                    .and_then(|m| child(m, b"stbl"))
                    .and_then(|s| child(s, b"stsd"))
                    .and_then(|d| four(d, 12)),
            }
        })
        .collect();
    let duration_ms = child(moov, b"mvhd").and_then(|body| {
        let word = |at: usize| four(body, at).map(u32::from_be_bytes);
        let (scale, duration) = match *body.first()? {
            0 => (word(12)?, u64::from(word(16)?)),
            1 => (
                word(20)?,
                u64::from_be_bytes(body.get(24..32)?.try_into().ok()?),
            ),
            _ => return None,
        };
        ms(duration, scale)
    });
    Walked {
        tracks,
        duration_ms,
    }
}

/// `value` units of `scale` per second, in milliseconds; `None` for a zero scale.
fn ms(value: u64, scale: u32) -> Option<u64> {
    (scale > 0)
        .then(|| u64::try_from(u128::from(value) * 1000 / u128::from(scale)).unwrap_or(u64::MAX))
}

/// The video codec of sample entry `c`, by name.
fn video_name(c: [u8; 4]) -> String {
    match &c {
        b"avc1" | b"avc3" => "H.264",
        b"hvc1" | b"hev1" => "HEVC (H.265)",
        b"dvh1" | b"dvhe" | b"dva1" | b"dvav" => "Dolby Vision",
        b"vp08" => "VP8",
        b"vp09" => "VP9",
        b"av01" => "AV1",
        b"mp4v" => "MPEG-4 Part 2",
        b"s263" | b"h263" => "H.263",
        b"apch" | b"apcn" | b"apcs" | b"apco" | b"ap4h" | b"ap4x" => "Apple ProRes",
        b"jpeg" | b"mjpa" | b"mjpb" => "Motion JPEG",
        _ => return fourcc_text(c),
    }
    .to_string()
}

/// The sound codec of sample entry `c` (and, for `mp4a`, its object type), by name.
fn sound_name(c: [u8; 4], object_type: Option<u8>) -> String {
    match &c {
        b"mp4a" => match object_type {
            Some(0x69 | 0x6B) => "MP3",
            _ => "AAC",
        },
        b".mp3" => "MP3",
        b"ac-3" => "AC-3",
        b"ec-3" => "E-AC-3",
        b"Opus" => "Opus",
        b"fLaC" => "FLAC",
        b"alac" => "ALAC",
        b"samr" => "AMR",
        b"sawb" => "AMR-WB",
        b"lpcm" | b"sowt" | b"twos" | b"in24" | b"in32" | b"fl32" | b"raw " => "PCM",
        _ => return fourcc_text(c),
    }
    .to_string()
}

/// A codec IronTeams has no name for: its four letters, when they are letters.
fn fourcc_text(c: [u8; 4]) -> String {
    if c.iter().all(|b| b.is_ascii_alphanumeric() || *b == b' ') {
        format!("the {} codec", String::from_utf8_lossy(&c).trim())
    } else {
        unknown_codec()
    }
}

fn unknown_codec() -> String {
    "an unknown codec".to_string()
}

/// A track's H.264 setup: the length of each NAL unit's size, the SPS and PPS units.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Avc {
    length_size: usize,
    params: Vec<Vec<u8>>,
}

/// A track's AAC setup, from its `esds`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Aac {
    object_type: u8,
    profile: u8,
    freq_index: u8,
    chan_conf: u8,
    bitrate: u32,
}

/// A track's sample tables, as its boxes hold them (counts and numbers from 1, as in MP4).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Tables {
    /// Every sample's size when it is not 0, else `sizes`.
    fixed_size: u32,
    count: u32,
    sizes: Vec<u32>,
    chunk_offsets: Vec<u64>,
    /// (first chunk, samples per chunk).
    stsc: Vec<(u32, u32)>,
    /// (samples, duration of each).
    stts: Vec<(u32, u32)>,
    /// (samples, offset of each from its decode time to its presentation time).
    ctts: Vec<(u32, i32)>,
    /// The sync samples, sorted; `None`: every sample is one.
    stss: Option<Vec<u32>>,
}

#[derive(Debug)]
struct Track {
    handler: [u8; 4],
    timescale: u32,
    /// In `timescale` units.
    duration: u64,
    size: Option<(u32, u32)>,
    tables: Tables,
    avc: Option<Avc>,
    aac: Option<Aac>,
}

impl Track {
    fn duration_ms(&self) -> Option<u64> {
        ms(self.duration, self.timescale).filter(|&d| d > 0)
    }

    /// The length the moments are spread over, in `timescale` units: the track's, else up to the
    /// end of its last sample.
    fn span(&self, samples: &[Sample]) -> u64 {
        if self.duration > 0 {
            return self.duration;
        }
        samples
            .iter()
            .map(|s| s.pts.saturating_add(u64::from(s.duration)))
            .max()
            .unwrap_or(0)
    }

    /// AAC in MPEG-4 (object types 0x40, and 0x66 to 0x68 for MPEG-2 AAC).
    fn is_aac(&self) -> bool {
        self.aac
            .as_ref()
            .is_some_and(|a| matches!(a.object_type, 0x40 | 0x66..=0x68))
    }
}

/// The tracks `mp4` read, with what this file needs of each.
fn tracks(movie: &mp4::Mp4Reader<Cursor<&[u8]>>) -> Vec<Track> {
    movie
        .moov
        .traks
        .iter()
        .map(|trak| {
            let stbl = &trak.mdia.minf.stbl;
            let avc1 = stbl.stsd.avc1.as_ref();
            let (tw, th) = (trak.tkhd.width.value(), trak.tkhd.height.value());
            let size = avc1
                .map(|a| (u32::from(a.width), u32::from(a.height)))
                .or(Some((u32::from(tw), u32::from(th))))
                .filter(|&(w, h)| w > 0 && h > 0);
            let mut stss = stbl.stss.as_ref().map(|s| s.entries.clone());
            if let Some(s) = stss.as_mut() {
                s.sort_unstable();
            }
            Track {
                handler: trak.mdia.hdlr.handler_type.value,
                timescale: trak.mdia.mdhd.timescale,
                duration: trak.mdia.mdhd.duration,
                size,
                tables: Tables {
                    fixed_size: stbl.stsz.sample_size,
                    count: stbl.stsz.sample_count,
                    sizes: stbl.stsz.sample_sizes.clone(),
                    chunk_offsets: match (&stbl.stco, &stbl.co64) {
                        (Some(stco), _) => stco.entries.iter().map(|&o| u64::from(o)).collect(),
                        (None, Some(co64)) => co64.entries.clone(),
                        (None, None) => Vec::new(),
                    },
                    stsc: stbl
                        .stsc
                        .entries
                        .iter()
                        .map(|e| (e.first_chunk, e.samples_per_chunk))
                        .collect(),
                    stts: stbl
                        .stts
                        .entries
                        .iter()
                        .map(|e| (e.sample_count, e.sample_delta))
                        .collect(),
                    ctts: stbl
                        .ctts
                        .as_ref()
                        .map(|c| {
                            c.entries
                                .iter()
                                .map(|e| (e.sample_count, e.sample_offset))
                                .collect()
                        })
                        .unwrap_or_default(),
                    stss,
                },
                avc: avc1.map(|a| Avc {
                    length_size: usize::from(a.avcc.length_size_minus_one & 3) + 1,
                    params: a
                        .avcc
                        .sequence_parameter_sets
                        .iter()
                        .chain(&a.avcc.picture_parameter_sets)
                        .map(|n| n.bytes.clone())
                        .filter(|b| !b.is_empty())
                        .collect(),
                }),
                aac: stbl
                    .stsd
                    .mp4a
                    .as_ref()
                    .and_then(|m| m.esds.as_ref())
                    .map(|e| {
                        let c = &e.es_desc.dec_config;
                        Aac {
                            object_type: c.object_type_indication,
                            profile: c.dec_specific.profile,
                            freq_index: c.dec_specific.freq_index,
                            chan_conf: c.dec_specific.chan_conf,
                            bitrate: c.avg_bitrate,
                        }
                    }),
            }
        })
        .collect()
}

// ---- the samples ----

/// One sample of a track: where its bytes are, when it is decoded and shown (in the track's
/// timescale), and whether decoding can start at it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sample {
    offset: usize,
    size: usize,
    dts: u64,
    duration: u32,
    pts: u64,
    sync: bool,
}

/// The samples of `t`, in decode order, as far as its tables agree with each other and with a
/// file of `file_len` bytes: a sample past the end of the file, or one the time table does not
/// cover, ends the list. `None` for tables that cannot be read at all.
fn samples(t: &Tables, file_len: usize) -> Option<Vec<Sample>> {
    let count = if t.fixed_size > 0 {
        usize::try_from(t.count).ok()?
    } else {
        usize::try_from(t.count).ok()?.min(t.sizes.len())
    };
    if count > MAX_SAMPLES {
        return None;
    }
    let mut out: Vec<Sample> = Vec::with_capacity(count);
    let mut stsc = t.stsc.iter().peekable();
    let mut per_chunk = 0u32;
    'chunks: for (c, &chunk) in t.chunk_offsets.iter().enumerate() {
        if out.len() >= count {
            break;
        }
        let number = u32::try_from(c + 1).ok()?;
        while let Some(&&(first, n)) = stsc.peek() {
            if first > number {
                break;
            }
            per_chunk = n;
            stsc.next();
        }
        let mut at = usize::try_from(chunk).ok()?;
        for _ in 0..per_chunk {
            if out.len() >= count {
                break 'chunks;
            }
            let size = if t.fixed_size > 0 {
                t.fixed_size
            } else {
                *t.sizes.get(out.len())?
            };
            let size = usize::try_from(size).ok()?;
            let end = at.checked_add(size)?;
            if end > file_len {
                break 'chunks;
            }
            out.push(Sample {
                offset: at,
                size,
                dts: 0,
                duration: 0,
                pts: 0,
                sync: true,
            });
            at = end;
        }
    }
    let mut durations = t
        .stts
        .iter()
        .flat_map(|&(n, d)| std::iter::repeat_n(d, n as usize));
    let mut dts = 0u64;
    let mut timed = out.len();
    for (i, s) in out.iter_mut().enumerate() {
        let Some(d) = durations.next() else {
            timed = i;
            break;
        };
        s.dts = dts;
        s.duration = d;
        dts = dts.saturating_add(u64::from(d));
    }
    out.truncate(timed);
    let mut offsets = t
        .ctts
        .iter()
        .flat_map(|&(n, o)| std::iter::repeat_n(o, n as usize));
    for s in out.iter_mut() {
        let o = offsets.next().unwrap_or(0);
        s.pts = s.dts.saturating_add_signed(i64::from(o));
    }
    if let Some(sync) = &t.stss {
        for (i, s) in out.iter_mut().enumerate() {
            s.sync = u32::try_from(i + 1).is_ok_and(|n| sync.binary_search(&n).is_ok());
        }
    }
    Some(out)
}

/// How many moments a video of `duration_ms` with `samples` pictures is cut into.
fn frame_count(duration_ms: u64, samples: usize) -> u32 {
    let by_length = duration_ms
        .div_ceil(FRAME_EVERY_MS)
        .clamp(u64::from(FRAMES_PER_CALL), u64::from(MAX_FRAMES));
    u32::try_from(by_length.min(samples as u64)).unwrap_or(MAX_FRAMES)
}

/// Moment `i` (from 0) of `count` over `span`: the middle of its stretch.
fn moment(i: u32, count: u32, span: u64) -> u64 {
    if count == 0 {
        return 0;
    }
    let at = u128::from(span) * (2 * u128::from(i) + 1) / (2 * u128::from(count));
    u64::try_from(at).unwrap_or(u64::MAX)
}

/// The sample on screen at time `at`: the latest shown at or before it, else the first shown.
fn shown_at(samples: &[Sample], at: u64) -> usize {
    let mut best: Option<(u64, usize)> = None;
    let mut earliest: Option<(u64, usize)> = None;
    for (i, s) in samples.iter().enumerate() {
        if s.pts <= at && best.is_none_or(|(p, _)| s.pts > p) {
            best = Some((s.pts, i));
        }
        if earliest.is_none_or(|(p, _)| s.pts < p) {
            earliest = Some((s.pts, i));
        }
    }
    best.or(earliest).map_or(0, |(_, i)| i)
}

/// The sync sample at or before sample `s` (decode order); the first sample when there is none.
fn sync_before(samples: &[Sample], s: usize) -> usize {
    samples
        .get(..=s)
        .and_then(|before| before.iter().rposition(|x| x.sync))
        .unwrap_or(0)
}

/// What to decode for one moment: the samples `feed` (from the sync sample when `fresh`), and the
/// sample whose picture is shown, the last one fed (an empty `feed`: the picture decoded last).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Step {
    feed: Range<usize>,
    fresh: bool,
    shown: usize,
}

/// The steps that show `targets` (sample numbers, in order): each moment is decoded from the sync
/// sample before it, or on from the previous moment when that is on the way, at most `max_lead`
/// samples for one moment and `budget` in all. A moment cut short shows the last sample decoded;
/// the steps end where the budget does.
fn plan(samples: &[Sample], targets: &[usize], max_lead: usize, budget: usize) -> Vec<Step> {
    let mut steps = Vec::new();
    let mut fed: Option<usize> = None;
    let mut left = budget;
    for &s in targets {
        let sync = sync_before(samples, s);
        let (start, fresh) = match fed {
            Some(d) if d >= sync && d <= s => (d + 1, false),
            _ => (sync, true),
        };
        let want = (s + 1).saturating_sub(start);
        if want == 0 {
            steps.push(Step {
                feed: start..start,
                fresh: false,
                shown: s,
            });
            continue;
        }
        let allowed = want.min(max_lead).min(left);
        if allowed == 0 {
            break;
        }
        let shown = start + allowed - 1;
        steps.push(Step {
            feed: start..start + allowed,
            fresh,
            shown,
        });
        fed = Some(shown);
        left -= allowed;
    }
    steps
}

/// Appends the NAL units of an MP4 sample (each after a `length_size`-byte length) to `out`, each
/// after an Annex B start code. A length running past the sample ends it.
fn annex_b(sample: &[u8], length_size: usize, out: &mut Vec<u8>) {
    if !(1..=4).contains(&length_size) {
        return;
    }
    let mut rest = sample;
    while rest.len() > length_size {
        let (len, tail) = rest.split_at(length_size);
        let n = len.iter().fold(0usize, |a, &b| (a << 8) | usize::from(b));
        let Some(nal) = tail.get(..n) else { break };
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(nal);
        rest = &tail[n..];
    }
}

// ---- the pictures ----

struct Decoded {
    frames: Vec<Frame>,
    /// How many steps were taken (each gave a picture or not).
    tried: u32,
    /// The time ran out before every step was taken.
    stopped: bool,
}

/// Decodes what `steps` name and keeps the picture each step ends on, until `deadline`.
fn decode(
    avc: &Avc,
    samples: &[Sample],
    bytes: &[u8],
    timescale: u32,
    steps: &[Step],
    deadline: Instant,
) -> Decoded {
    use openh264::OpenH264API;
    use openh264::decoder::{Decoder, DecoderConfig};

    let mut out = Decoded {
        frames: Vec::new(),
        tried: 0,
        stopped: false,
    };
    let mut decoder =
        match Decoder::with_api_config(OpenH264API::from_source(), DecoderConfig::new()) {
            Ok(d) => d,
            Err(err) => {
                tracing::warn!(%err, "mcp: no H.264 decoder for a video");
                out.tried = u32::try_from(steps.len()).unwrap_or(0);
                return out;
            }
        };
    let at_ms = |s: usize| {
        samples
            .get(s)
            .and_then(|x| ms(x.pts, timescale))
            .unwrap_or(0)
    };
    let mut last: Option<PreparedImage> = None;
    for step in steps {
        if Instant::now() > deadline {
            out.stopped = true;
            break;
        }
        out.tried += 1;
        if step.feed.is_empty() {
            if let Some(p) = &last {
                out.frames.push(Frame {
                    at_ms: at_ms(step.shown),
                    picture: p.clone(),
                });
            }
            continue;
        }
        let mut picture = None;
        for i in step.feed.clone() {
            let Some(s) = samples.get(i) else { break };
            let Some(data) = bytes.get(s.offset..s.offset.saturating_add(s.size)) else {
                break;
            };
            let mut unit = Vec::with_capacity(data.len() + 64);
            if step.fresh && i == step.feed.start {
                for p in &avc.params {
                    unit.extend_from_slice(&[0, 0, 0, 1]);
                    unit.extend_from_slice(p);
                }
            }
            annex_b(data, avc.length_size, &mut unit);
            let last_one = i + 1 == step.feed.end;
            match decoder.decode(&unit) {
                Ok(Some(yuv)) if last_one => picture = rgb(&yuv),
                Ok(_) => {}
                Err(err) => tracing::debug!(%err, "mcp: a video sample did not decode"),
            }
        }
        if picture.is_none() {
            // The decoder may hold the last picture back.
            if let Ok(held) = decoder.flush_remaining() {
                picture = held.last().and_then(rgb);
            }
        }
        let Some((w, h, pixels)) = picture else {
            continue;
        };
        match prepare_rgb(w, h, pixels) {
            Ok(p) => {
                last = Some(p.clone());
                out.frames.push(Frame {
                    at_ms: at_ms(step.shown),
                    picture: p,
                });
            }
            Err(e) => tracing::debug!(?e, "mcp: a video picture could not be prepared"),
        }
    }
    out
}

/// A decoded picture as RGB pixels, when it is no larger than [`MAX_PIXELS`].
fn rgb(yuv: &openh264::decoder::DecodedYUV<'_>) -> Option<(u32, u32, Vec<u8>)> {
    use openh264::formats::YUVSource;
    let (w, h) = yuv.dimensions();
    if w == 0 || h == 0 || (w as u64).saturating_mul(h as u64) > MAX_PIXELS {
        return None;
    }
    let mut pixels = vec![0; w * h * 3];
    yuv.write_rgb8(&mut pixels);
    Some((u32::try_from(w).ok()?, u32::try_from(h).ok()?, pixels))
}

// ---- the sound ----

/// The AAC track `t` of `bytes` written again as an MP4 of its own (`M4A `), sample by sample:
/// what the speech-to-text engines take. `None` when its setup or samples cannot be read.
fn sound_m4a(t: &Track, bytes: &[u8]) -> Option<Vec<u8>> {
    let a = t.aac.as_ref()?;
    let config = mp4::AacConfig {
        bitrate: a.bitrate,
        profile: mp4::AudioObjectType::try_from(a.profile).ok()?,
        freq_index: mp4::SampleFreqIndex::try_from(a.freq_index).ok()?,
        chan_conf: mp4::ChannelConfig::try_from(a.chan_conf).ok()?,
    };
    let samples = samples(&t.tables, bytes.len())?;
    if samples.is_empty() || t.timescale == 0 {
        return None;
    }
    let brand = |s: &str| s.parse::<mp4::FourCC>().ok();
    let start = mp4::Mp4Config {
        major_brand: brand("M4A ")?,
        minor_version: 0,
        compatible_brands: vec![brand("M4A ")?, brand("mp42")?, brand("isom")?],
        timescale: 1000,
    };
    let mut w = mp4::Mp4Writer::write_start(Cursor::new(Vec::new()), &start).ok()?;
    w.add_track(&mp4::TrackConfig {
        track_type: mp4::TrackType::Audio,
        timescale: t.timescale,
        language: "und".to_string(),
        media_conf: mp4::MediaConfig::AacConfig(config),
    })
    .ok()?;
    for s in &samples {
        let data = bytes.get(s.offset..s.offset.checked_add(s.size)?)?;
        w.write_sample(
            1,
            &mp4::Mp4Sample {
                start_time: s.dts,
                duration: s.duration,
                rendering_offset: 0,
                is_sync: true,
                bytes: bytes::Bytes::copy_from_slice(data),
            },
        )
        .ok()?;
    }
    w.write_end().ok()?;
    Some(w.into_writer().into_inner())
}

/// `1:05`, or `1:02:03` past an hour.
pub fn clock(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn failure(outcome: &'static str, text: &str) -> FileFailure {
    FileFailure {
        outcome,
        text: text.to_string(),
    }
}

#[cfg(test)]
pub(crate) mod fixture;
#[cfg(test)]
mod tests;
