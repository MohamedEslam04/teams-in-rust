//! Keypad tones (DTMF) as RFC 4733 telephone-events on the call's audio stream, for the menus of
//! phone systems (an IVR, a voicemail, an auto attendant) that listen for them.
//!
//! The Teams web client sends them through the browser's `RTCDTMFSender.insertDTMF` with a
//! 200 ms tone and a 100 ms gap (its `dtmf: {toneDuration: 200, toneGap: 100}` config, read from
//! the web client's code), so they leave as RFC 4733 packets on the audio line, never as audio.
//! IronTeams does the same: [`DtmfSender`] replaces the voice frames of the tone's time with
//! telephone-event packets on the audio stream's SSRC and sequence (RFC 4733 §2.5): the first
//! packet of an event carries the marker bit, every packet of it the event's start timestamp
//! and the time so far, and the last one (the end bit set) goes out three times (§2.5.1.4).
//!
//! The event's duration counts at the telephone-event's clock (8 kHz, the only one IronTeams
//! registers); the timestamp is the stream's, which runs at 48 kHz under Opus. RFC 4733 wants one
//! clock for both, but the payload type the other side's SDP pairs with Opus is 8 kHz too (Teams'
//! media servers and native clients offer `101 telephone-event/8000` next to Opus), and the key
//! and its end are what a menu reads. UNVERIFIED live against a Teams IVR.
//!
//! The keys pressed are never logged (they can be a PIN); only how many.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use rtc::rtp;

use super::codec::{AudioCodec, RtpClock};
use crate::{Error, Result};

/// 20 ms frames a tone lasts: 200 ms, as the web client sends them.
const TONE_FRAMES: u32 = 10;
/// 20 ms frames of voice between two tones: 100 ms, as the web client.
const GAP_FRAMES: u32 = 5;
/// How many times the packet that ends an event goes out (RFC 4733 §2.5.1.4).
const END_REPEATS: usize = 3;
/// The power level the packets name: -10 dBm0, what libwebrtc sends.
const VOLUME: u8 = 10;
/// The most keys waiting to be sent (a pasted number, say); more is refused.
const MAX_QUEUED: usize = 64;

/// The telephone-event format a negotiation settled on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DtmfFormat {
    pub payload_type: u8,
    pub clock_rate: u32,
}

/// The telephone-event format of the SDP in force, shared by the session, its sender and the
/// task reading the other side's audio. `None` until negotiated, or when the other side has none.
pub(crate) type Negotiated = Arc<Mutex<Option<DtmfFormat>>>;

/// The telephone-event format of `sdp`'s first live audio line: the 8 kHz one when it lists
/// several (the clock IronTeams registers with webrtc-rs), else the first.
pub fn negotiated(sdp: &str) -> Option<DtmfFormat> {
    let mut formats: Vec<&str> = Vec::new();
    let mut in_audio = false;
    let mut found: Vec<DtmfFormat> = Vec::new();
    for line in sdp.lines().map(str::trim_end) {
        if let Some(m) = line.strip_prefix("m=") {
            // Only the first live audio line counts.
            if in_audio {
                break;
            }
            let mut parts = m.split(' ');
            let (kind, port) = (parts.next(), parts.next());
            in_audio = kind == Some("audio") && port != Some("0");
            formats = if in_audio {
                parts.skip(1).collect()
            } else {
                Vec::new()
            };
            continue;
        }
        if !in_audio {
            continue;
        }
        let Some(map) = line.strip_prefix("a=rtpmap:") else {
            continue;
        };
        let Some((pt, encoding)) = map.split_once(' ') else {
            continue;
        };
        let mut enc = encoding.split('/');
        if !enc
            .next()
            .is_some_and(|n| n.eq_ignore_ascii_case("telephone-event"))
            || !formats.contains(&pt)
        {
            continue;
        }
        let (Ok(payload_type), Some(Ok(clock_rate))) = (pt.parse(), enc.next().map(str::parse))
        else {
            continue;
        };
        found.push(DtmfFormat {
            payload_type,
            clock_rate,
        });
    }
    found
        .iter()
        .find(|f| f.clock_rate == 8_000)
        .or(found.first())
        .copied()
}

/// RFC 4733 §3.2's event code of a keypad key: `0`-`9`, `*` (10), `#` (11), `A`-`D` (12-15).
pub fn event_code(key: char) -> Option<u8> {
    match key.to_ascii_uppercase() {
        k @ '0'..='9' => Some(k as u8 - b'0'),
        '*' => Some(10),
        '#' => Some(11),
        k @ 'A'..='D' => Some(k as u8 - b'A' + 12),
        _ => None,
    }
}

/// The keypad key of an event code: the inverse of [`event_code`].
pub fn key_of(event: u8) -> Option<char> {
    match event {
        0..=9 => Some(char::from(b'0' + event)),
        10 => Some('*'),
        11 => Some('#'),
        12..=15 => Some(char::from(b'A' + event - 12)),
        _ => None,
    }
}

/// Whether every character of `keys` is a keypad key (and there is one).
pub fn are_keys(keys: &str) -> bool {
    !keys.is_empty() && keys.chars().all(|k| event_code(k).is_some())
}

/// One telephone-event payload (RFC 4733 §2.3): the event, the end bit, the volume and the
/// duration so far in the format's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TelephoneEvent {
    pub event: u8,
    pub end: bool,
    pub volume: u8,
    pub duration: u16,
}

impl TelephoneEvent {
    pub fn to_bytes(self) -> [u8; 4] {
        let [hi, lo] = self.duration.to_be_bytes();
        [
            self.event,
            (u8::from(self.end) << 7) | (self.volume & 0x3f),
            hi,
            lo,
        ]
    }

    pub fn parse(payload: &[u8]) -> Option<Self> {
        let [event, flags, hi, lo, ..] = *payload else {
            return None;
        };
        Some(Self {
            event,
            end: flags & 0x80 != 0,
            volume: flags & 0x3f,
            duration: u16::from_be_bytes([hi, lo]),
        })
    }
}

/// A key the other side sent, once its event ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DtmfKey {
    pub key: char,
    /// How long it was held, in milliseconds.
    pub duration_ms: u32,
}

/// The keys waiting to go out and the one going out now. Driven by the audio stream: each 20 ms
/// frame asks [`Self::frame`] whether a tone takes its place.
#[derive(Debug, Default)]
pub(crate) struct DtmfSender {
    queue: VecDeque<u8>,
    playing: Option<Playing>,
    /// Frames of voice left before the next tone.
    gap: u32,
}

#[derive(Debug, Clone, Copy)]
struct Playing {
    event: u8,
    /// The stream's timestamp when the tone began: every packet of the event carries it.
    start: u32,
    frames: u32,
}

impl DtmfSender {
    /// Queues `keys` (each a keypad key, else nothing is queued) after the ones waiting.
    pub(crate) fn push(&mut self, keys: &str) -> Result<()> {
        let events: Option<Vec<u8>> = keys.chars().map(event_code).collect();
        let events = events
            .filter(|e| !e.is_empty())
            .ok_or_else(|| Error::Media("not keypad keys".into()))?;
        if self.queue.len() + events.len() > MAX_QUEUED {
            return Err(Error::Media("too many keypad tones waiting".into()));
        }
        self.queue.extend(events);
        Ok(())
    }

    /// Nothing is playing or waiting.
    pub(crate) fn idle(&self) -> bool {
        self.playing.is_none() && self.queue.is_empty()
    }

    /// Drops what waits and what plays (the other side takes no telephone-event).
    pub(crate) fn clear(&mut self) {
        self.queue.clear();
        self.playing = None;
        self.gap = 0;
    }

    /// One 20 ms frame of the stream whose voice is `codec`: the telephone-event packets that go
    /// out instead of the frame's voice, or `None` when the voice goes out. The stream's clock
    /// moves on by the frame either way (here when a tone takes it).
    pub(crate) fn frame(
        &mut self,
        clock: &mut RtpClock,
        codec: AudioCodec,
        format: DtmfFormat,
        ssrc: u32,
    ) -> Option<Vec<rtp::Packet>> {
        if self.playing.is_none() {
            if self.gap > 0 {
                self.gap -= 1;
                return None;
            }
            let event = self.queue.pop_front()?;
            self.playing = Some(Playing {
                event,
                start: clock.timestamp(),
                frames: 0,
            });
        }
        let p = self.playing.as_mut()?;
        p.frames += 1;
        let duration = u16::try_from(p.frames * (format.clock_rate / 50)).unwrap_or(u16::MAX);
        let end = p.frames >= TONE_FRAMES;
        let payload = TelephoneEvent {
            event: p.event,
            end,
            volume: VOLUME,
            duration,
        };
        let (first, start) = (p.frames == 1, p.start);
        let copies = if end { END_REPEATS } else { 1 };
        let packets = (0..copies)
            .map(|i| rtp::Packet {
                header: rtp::Header {
                    version: 2,
                    marker: first && i == 0,
                    payload_type: format.payload_type,
                    sequence_number: clock.next_sequence(),
                    timestamp: start,
                    ssrc,
                    ..Default::default()
                },
                payload: Bytes::copy_from_slice(&payload.to_bytes()),
            })
            .collect();
        clock.skip(codec);
        if end {
            self.playing = None;
            self.gap = GAP_FRAMES;
        }
        Some(packets)
    }
}

/// Reads the other side's telephone-events: each key once, at the first packet that ends it.
#[derive(Debug, Default)]
pub(crate) struct DtmfReceiver {
    /// The source and start timestamp of the last event reported, so its repeats are not.
    last: Option<(u32, u32)>,
}

impl DtmfReceiver {
    /// The key an incoming telephone-event packet (of `ssrc`, starting at `timestamp`) ends, in
    /// a format of `clock_rate`.
    pub(crate) fn packet(
        &mut self,
        ssrc: u32,
        timestamp: u32,
        payload: &[u8],
        clock_rate: u32,
    ) -> Option<DtmfKey> {
        let ev = TelephoneEvent::parse(payload)?;
        if !ev.end || self.last == Some((ssrc, timestamp)) {
            return None;
        }
        self.last = Some((ssrc, timestamp));
        Some(DtmfKey {
            key: key_of(ev.event)?,
            duration_ms: u32::from(ev.duration) * 1000 / clock_rate.max(1),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TE: DtmfFormat = DtmfFormat {
        payload_type: 101,
        clock_rate: 8_000,
    };

    #[test]
    fn keys_map_to_rfc_4733_event_codes_and_back() {
        let keys = "0123456789*#ABCD";
        let codes: Vec<u8> = keys.chars().map(|k| event_code(k).unwrap()).collect();
        assert_eq!(codes, (0..=15).collect::<Vec<u8>>());
        assert_eq!(event_code('a'), Some(12));
        assert_eq!(event_code('E'), None);
        assert_eq!(event_code(' '), None);
        let back: String = codes.iter().map(|&c| key_of(c).unwrap()).collect();
        assert_eq!(back, keys);
        assert_eq!(key_of(16), None);
        assert!(are_keys("12#"));
        assert!(!are_keys(""));
        assert!(!are_keys("1,2"));
    }

    #[test]
    fn a_payload_is_four_bytes_and_reads_back() {
        let ev = TelephoneEvent {
            event: 11,
            end: true,
            volume: 10,
            duration: 1600,
        };
        assert_eq!(ev.to_bytes(), [11, 0x8a, 0x06, 0x40]);
        assert_eq!(TelephoneEvent::parse(&ev.to_bytes()), Some(ev));
        assert_eq!(TelephoneEvent::parse(&[1, 2, 3]), None);
    }

    #[test]
    fn the_sdp_names_its_telephone_event_and_the_8_khz_one_wins() {
        let web = "v=0\r\nm=audio 50000 RTP/SAVP 111 9 0 8 13 110 126\r\n\
            a=rtpmap:111 opus/48000/2\r\na=rtpmap:110 telephone-event/48000\r\n\
            a=rtpmap:126 telephone-event/8000\r\nm=video 9 RTP/SAVP 107\r\n\
            a=rtpmap:107 telephone-event/8000\r\n";
        assert_eq!(
            negotiated(web),
            Some(DtmfFormat {
                payload_type: 126,
                clock_rate: 8_000
            })
        );
        let server =
            "v=0\r\nm=audio 3480 RTP/SAVP 109 111 13 101\r\na=rtpmap:101 telephone-event/8000\r\n";
        assert_eq!(negotiated(server), Some(TE));
        // Not on the line, a declined line, or none at all.
        let unlisted = "v=0\r\nm=audio 3480 RTP/SAVP 111\r\na=rtpmap:101 telephone-event/8000\r\n";
        assert_eq!(negotiated(unlisted), None);
        let declined = "v=0\r\nm=audio 0 RTP/SAVP 101\r\na=rtpmap:101 telephone-event/8000\r\n";
        assert_eq!(negotiated(declined), None);
        assert_eq!(negotiated("v=0\r\nm=audio 9 RTP/SAVP 111\r\n"), None);
    }

    /// Runs `frames` frames of an Opus stream, collecting what the sender puts in their place
    /// (`None`: the frame's voice went out, through the clock as a voice packet would).
    fn run(
        s: &mut DtmfSender,
        clock: &mut RtpClock,
        frames: usize,
    ) -> Vec<Option<Vec<rtp::Packet>>> {
        (0..frames)
            .map(|_| {
                let out = s.frame(clock, AudioCodec::Opus, TE, 7);
                if out.is_none() {
                    clock.next(AudioCodec::Opus);
                }
                out
            })
            .collect()
    }

    #[test]
    fn a_key_is_ten_frames_of_events_then_its_end_three_times() {
        let mut s = DtmfSender::default();
        let mut clock = RtpClock::new(100, 48_000);
        assert!(
            s.frame(&mut clock, AudioCodec::Opus, TE, 7).is_none(),
            "nothing queued"
        );
        clock.next(AudioCodec::Opus);
        s.push("5").unwrap();
        let out = run(&mut s, &mut clock, 11);
        let packets: Vec<rtp::Packet> = out[..10].iter().flatten().flatten().cloned().collect();
        assert_eq!(packets.len(), 12, "9 packets, then the end three times");
        assert!(out[10].is_none(), "voice again after the tone");
        // One event: the start timestamp throughout, a new sequence number each.
        assert!(packets.iter().all(|p| p.header.timestamp == 48_960));
        assert!(
            packets
                .iter()
                .all(|p| p.header.payload_type == 101 && p.header.ssrc == 7)
        );
        let seqs: Vec<u16> = packets.iter().map(|p| p.header.sequence_number).collect();
        assert_eq!(seqs, (101..113).collect::<Vec<u16>>());
        // Only the first is marked.
        assert!(packets[0].header.marker);
        assert!(packets[1..].iter().all(|p| !p.header.marker));
        let evs: Vec<TelephoneEvent> = packets
            .iter()
            .map(|p| TelephoneEvent::parse(&p.payload).unwrap())
            .collect();
        assert!(evs.iter().all(|e| e.event == 5 && e.volume == 10));
        let durations: Vec<u16> = evs.iter().map(|e| e.duration).collect();
        assert_eq!(
            durations,
            [
                160, 320, 480, 640, 800, 960, 1120, 1280, 1440, 1600, 1600, 1600
            ],
            "20 ms more per packet at 8 kHz, 200 ms in all"
        );
        assert!(evs[..9].iter().all(|e| !e.end));
        assert!(evs[9..].iter().all(|e| e.end));
        // The stream's clock went on through the tone and the frame of voice after it.
        assert_eq!(clock.next(AudioCodec::Opus), (114, 48_960 + 11 * 960));
        assert!(s.idle());
    }

    #[test]
    fn keys_are_100_ms_apart_and_bad_keys_queue_nothing() {
        let mut s = DtmfSender::default();
        let mut clock = RtpClock::new(0, 0);
        assert!(s.push("1x").is_err());
        assert!(s.push("").is_err());
        assert!(s.idle());
        s.push("1#").unwrap();
        let out = run(&mut s, &mut clock, 30);
        let tone = |o: &Option<Vec<rtp::Packet>>| o.is_some();
        let pattern: String = out
            .iter()
            .map(|o| if tone(o) { 'T' } else { 'v' })
            .collect();
        assert_eq!(
            pattern,
            format!(
                "{}{}{}{}",
                "T".repeat(10),
                "v".repeat(5),
                "T".repeat(10),
                "v".repeat(5)
            )
        );
        let first = |i: usize| TelephoneEvent::parse(&out[i].as_ref().unwrap()[0].payload).unwrap();
        assert_eq!(first(0).event, 1);
        assert_eq!(first(15).event, 11);
        // The second event starts where the stream was, 15 frames after the first.
        let ts = |i: usize| out[i].as_ref().unwrap()[0].header.timestamp;
        assert_eq!(ts(15) - ts(0), 15 * 960);
        assert!(out[15].as_ref().unwrap()[0].header.marker);
        assert!(s.push(&"1".repeat(65)).is_err(), "too many");
        s.push("2").unwrap();
        s.clear();
        assert!(s.idle());
    }

    #[test]
    fn the_receiver_reports_each_key_once_at_its_end() {
        let mut r = DtmfReceiver::default();
        let ev = |end, duration| {
            TelephoneEvent {
                event: 11,
                end,
                volume: 10,
                duration,
            }
            .to_bytes()
        };
        assert_eq!(r.packet(7, 500, &ev(false, 160), 8_000), None);
        let key = Some(DtmfKey {
            key: '#',
            duration_ms: 200,
        });
        assert_eq!(r.packet(7, 500, &ev(true, 1600), 8_000), key);
        assert_eq!(r.packet(7, 500, &ev(true, 1600), 8_000), None, "a repeat");
        assert_eq!(
            r.packet(7, 900, &ev(true, 800), 8_000).unwrap().duration_ms,
            100
        );
        assert_eq!(r.packet(7, 1300, &[1], 8_000), None);
    }
}
