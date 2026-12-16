//! Microsoft's RTCP Video Source Request (VSR, [MS-RTP] §2.2.12.2): how a receiver asks a
//! native Teams sender for video. A native Teams client's 1:1 SDP declares it on each video line
//! (`a=rtcp-fb:* x-message app send:src,x-pli recv:src,x-pli`, [MS-SDPEXT] §3.1.5.30), and in a
//! call no media server routes nobody else asks: live 2026-12-15 a native caller's share
//! (`appsharing_3`, `sendonly`, our answer `recvonly`) sent not one RTP packet, where the same
//! person's share through a media server came once our subscription made the server ask.
//! UNVERIFIED live that the native sender answers this request.
//!
//! The packet is an application-layer feedback message (RFC 4585 §6.4: PT=PSFB 206, FMT=15)
//! sent reduced-size (RFC 5506, [MS-RTP] §2.2.12), every integer in network byte order:
//!
//! - the feedback header: sender SSRC (ours on that line), media source SSRC (the first of their
//!   line's `a=x-ssrc-range`, the one webrtc-rs is told to take; the spec names no value for it);
//! - the VSR header (20 bytes): AFB type 1, the FCI length with type and length (88), the
//!   requested MSI ([`SOURCE_ANY`]: in a 1:1 call there is one source per line, and no MSI of
//!   theirs is known), the request id (the same on every retransmission), the version 0, the
//!   key frame bit, one entry of 0x44 bytes;
//! - one entry: what we take ([`Entry`]).
//!
//! It goes out as [MS-RTP] §3.2.2's timers send it ([`SCHEDULE`]): once, 4 more times every
//! 190 ms, then 5 more times every 3 s.
//!
//! The other way, a native Teams viewer asks our video with the same packet: [`ReceivedRequest`]
//! reads it (the feedback interceptor, [`super::feedback`], hands it to the encoder of the SSRC it
//! names). webrtc-rs 0.21 dropped every such packet, with the whole RTCP datagram it came in,
//! until our patched `rtc-rtcp` (`third_party/rtc-rtcp-0.21.1-patched`) kept it raw.

use std::time::Duration;

use bytes::Bytes;
use rtc::rtcp::raw_packet::RawPacket;

use crate::video::VideoRole;
use crate::video::send::SendLimits;

/// The requested MSI that lets the sender pick the source ([MS-RTP] §2.2.12.2).
pub const SOURCE_ANY: u32 = 0xFFFF_FFFE;
/// The requested MSI of a receiver that asks for no source.
pub const SOURCE_NONE: u32 = 0xFFFF_FFFF;
/// RTCP payload-specific feedback (RFC 4585).
const PSFB: u8 = 206;
/// Application-layer feedback (RFC 4585 §6.4).
const AFB_FMT: u8 = 15;
/// The VSR's AFB type.
const VSR_TYPE: u16 = 1;
/// The key frame flag, in the VSR header's byte after the version.
const KEYFRAME_BIT: u8 = 0x80;
/// The feedback header: V/P/FMT, PT, length, sender SSRC, media source SSRC.
const FEEDBACK_HEADER: usize = 12;
/// The VSR header, AFB type and length included.
const VSR_HEADER: usize = 20;
/// Each entry's size, as the spec fixes it.
const ENTRY_LEN: u8 = 0x44;
/// When each copy of a request goes out, from the first: [MS-RTP] §3.2.2's fast timer (190 ms,
/// 4 times), then its slow one (3 s, 5 times), and §4.13: "resent 4 times every 190ms, then
/// resent 5 more times every 3s".
pub const SCHEDULE: [Duration; 10] = [
    Duration::ZERO,
    Duration::from_millis(190),
    Duration::from_millis(380),
    Duration::from_millis(570),
    Duration::from_millis(760),
    Duration::from_millis(3_760),
    Duration::from_millis(6_760),
    Duration::from_millis(9_760),
    Duration::from_millis(12_760),
    Duration::from_millis(15_760),
];

/// One request for the video of a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoSourceRequest {
    /// Ours: the SSRC of our sender on that line (else our audio's).
    pub sender_ssrc: u32,
    /// Theirs: the first SSRC of their line's range.
    pub media_ssrc: u32,
    /// The source asked for ([`SOURCE_ANY`]).
    pub msi: u32,
    /// The same on every copy of one request, new for the next request.
    pub request_id: u16,
    /// Ask for a key frame (the first request of a share or camera).
    pub keyframe: bool,
    /// What the line carries: a share's entry differs from a camera's.
    pub role: VideoRole,
    /// The H.264 payload type negotiated on the line.
    pub payload_type: u8,
}

impl VideoSourceRequest {
    /// The whole RTCP packet, as it goes on the wire (before SRTCP).
    pub fn to_bytes(&self) -> Vec<u8> {
        let size = FEEDBACK_HEADER + VSR_HEADER + usize::from(ENTRY_LEN);
        let mut out = Vec::with_capacity(size);
        // V=2, no padding, FMT=15; PT=206; length in 32-bit words minus one.
        out.push(0x80 | AFB_FMT);
        out.push(PSFB);
        out.extend_from_slice(&u16::try_from(size / 4 - 1).unwrap_or(0).to_be_bytes());
        out.extend_from_slice(&self.sender_ssrc.to_be_bytes());
        out.extend_from_slice(&self.media_ssrc.to_be_bytes());
        // The VSR header.
        out.extend_from_slice(&VSR_TYPE.to_be_bytes());
        let fci = u16::try_from(VSR_HEADER + usize::from(ENTRY_LEN)).unwrap_or(0);
        out.extend_from_slice(&fci.to_be_bytes());
        out.extend_from_slice(&self.msi.to_be_bytes());
        out.extend_from_slice(&self.request_id.to_be_bytes());
        out.extend_from_slice(&[0, 0]); // Reserve1
        out.push(0); // Version
        out.push(if self.keyframe { KEYFRAME_BIT } else { 0 }); // K, Reserve2
        out.push(1); // Number of entries
        out.push(ENTRY_LEN);
        out.extend_from_slice(&[0; 4]); // Reserve3
        Entry::for_role(self.role, self.payload_type).write(&mut out);
        out
    }

    /// The packet for webrtc-rs's `write_rtcp`, which writes it as it is.
    pub fn packet(&self) -> RawPacket {
        RawPacket(Bytes::from(self.to_bytes()))
    }
}

/// One VSR entry: the video we take. No reference client's values are known; these say what
/// IronTeams decodes and draws (OpenH264, constrained baseline; a share on the stage up to
/// 1920x1080, a camera in a tile up to 1280x720), one receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    payload_type: u8,
    /// Bit 1: constrained baseline (or its scalable form) only.
    flags: u8,
    /// A camera: the aspect ratios taken (bit 0 4:3, bit 1 16:9). A share: the shorter side of
    /// the preferred resolution (bit 3: 1080).
    aspect_or_resolution: u8,
    max_width: u16,
    max_height: u16,
    /// Bits per second.
    min_bitrate: u32,
    /// A share: the macroblock rates per second taken (bits 0-7: 2812 up to 135000, 1080p at
    /// 15 fps); a camera: reserved.
    macroblock_rates: u32,
    /// The width of each of the bit rate histogram's ten levels.
    bitrate_per_level: u32,
    /// Bits 0-4: 7.5, 12.5, 15, 25, 30 fps; a share's bits 7 and 8: 1.875 and 3.75 fps.
    frame_rates: u32,
}

/// UCConfig mode 1, the only one the spec allows.
const UC_CONFIG_MODE: u8 = 1;
const CONSTRAINED_BASELINE_ONLY: u8 = 0x02;

impl Entry {
    fn for_role(role: VideoRole, payload_type: u8) -> Self {
        match role {
            VideoRole::ApplicationSharing => Self {
                payload_type,
                flags: CONSTRAINED_BASELINE_ONLY,
                aspect_or_resolution: 1 << 3,
                max_width: 1920,
                max_height: 1080,
                min_bitrate: 150_000,
                macroblock_rates: 0xFF,
                bitrate_per_level: 250_000,
                frame_rates: 0b1_1000_0111,
            },
            VideoRole::MainVideo => Self {
                payload_type,
                flags: CONSTRAINED_BASELINE_ONLY,
                aspect_or_resolution: 0b11,
                max_width: 1280,
                max_height: 720,
                min_bitrate: 50_000,
                macroblock_rates: 0,
                bitrate_per_level: 150_000,
                frame_rates: 0b1_1111,
            },
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        out.push(self.payload_type);
        out.push(UC_CONFIG_MODE);
        out.push(self.flags);
        out.push(self.aspect_or_resolution);
        out.extend_from_slice(&self.max_width.to_be_bytes());
        out.extend_from_slice(&self.max_height.to_be_bytes());
        out.extend_from_slice(&self.min_bitrate.to_be_bytes());
        out.extend_from_slice(&self.macroblock_rates.to_be_bytes());
        out.extend_from_slice(&self.bitrate_per_level.to_be_bytes());
        // The bit rate histogram, ten levels: our one receiver wants the top one.
        let mut histogram = [0u16; 10];
        histogram[9] = 1;
        for level in histogram {
            out.extend_from_slice(&level.to_be_bytes());
        }
        out.extend_from_slice(&self.frame_rates.to_be_bytes());
        // Receivers that take this payload type only (us), and that take others.
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        // The quality report histogram, eight levels: none reported.
        out.extend_from_slice(&[0; 16]);
        let pixels = u32::from(self.max_width) * u32::from(self.max_height);
        out.extend_from_slice(&pixels.to_be_bytes());
    }
}

/// A video source request the other side sent: what one of its receivers (or, through a media
/// server, all of them together) asks of our video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivedRequest {
    /// Theirs.
    pub sender_ssrc: u32,
    /// Ours: the SSRC of the video asked for.
    pub media_ssrc: u32,
    /// The source asked for: ours, [`SOURCE_ANY`] or [`SOURCE_NONE`].
    pub msi: u32,
    /// The same on every copy of one request.
    pub request_id: u16,
    /// A key frame is asked for.
    pub keyframe: bool,
    /// Each set of video parameters asked for, one a payload type.
    pub entries: Vec<RequestedVideo>,
}

/// One entry of a [`ReceivedRequest`]: the video a set of receivers takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestedVideo {
    pub payload_type: u8,
    pub max_width: u16,
    pub max_height: u16,
    /// Bits per second.
    pub min_bitrate: u32,
    /// The width of each of the bit rate histogram's levels, bits per second.
    pub bitrate_per_level: u32,
    /// How many receivers want each level: level `i` is up to `min_bitrate + (i + 1) *
    /// bitrate_per_level`.
    pub bitrate_histogram: [u16; 10],
    /// Bits 0-6: 7.5, 12.5, 15, 25, 30, 50, 60 fps; a share's bits 7 and 8: 1.875 and 3.75 fps.
    pub frame_rates: u32,
    /// The most pixels in one picture.
    pub max_pixels: u32,
}

/// Each frame rate bit with its rate, in hundredths of a frame a second (as [`SendLimits`]).
const FRAME_RATES: [(u32, u32); 9] = [
    (0, 750),
    (1, 1250),
    (2, 1500),
    (3, 2500),
    (4, 3000),
    (5, 5000),
    (6, 6000),
    (7, 188),
    (8, 375),
];

fn be_u16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn be_u32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

impl ReceivedRequest {
    /// Reads one RTCP packet (as webrtc-rs hands it over, decrypted): `None` when it is no video
    /// source request. Entries that do not fit the packet are left out.
    pub fn parse(packet: &[u8]) -> Option<Self> {
        let first = *packet.first()?;
        if first >> 6 != 2 || first & 0x1F != AFB_FMT || *packet.get(1)? != PSFB {
            return None;
        }
        let mut len = (usize::from(be_u16(packet, 2)?) + 1) * 4;
        if len > packet.len() {
            return None;
        }
        if first & 0x20 != 0 {
            len = len.saturating_sub(usize::from(packet[len - 1]));
        }
        let packet = &packet[..len];
        if be_u16(packet, FEEDBACK_HEADER)? != VSR_TYPE {
            return None;
        }
        let header = FEEDBACK_HEADER;
        let count = usize::from(*packet.get(header + 14)?);
        let entry_len = usize::from(*packet.get(header + 15)?);
        let mut entries = Vec::new();
        if entry_len >= usize::from(ENTRY_LEN) {
            let start = header + VSR_HEADER;
            for n in 0..count {
                match packet
                    .get(start + n * entry_len..)
                    .and_then(RequestedVideo::parse)
                {
                    Some(entry) => entries.push(entry),
                    None => break,
                }
            }
        }
        Some(Self {
            sender_ssrc: be_u32(packet, 4)?,
            media_ssrc: be_u32(packet, 8)?,
            msi: be_u32(packet, header + 4)?,
            request_id: be_u16(packet, header + 8)?,
            keyframe: packet.get(header + 13)? & KEYFRAME_BIT != 0,
            entries,
        })
    }

    /// The limits the request puts on our video: those of its largest entry (a media server's
    /// may carry one per payload type, and which one our H.264 is is not known here). `None`
    /// when it asks for no source, names no entry, or the entry names no limit.
    pub fn limits(&self) -> Option<SendLimits> {
        if self.msi == SOURCE_NONE {
            return None;
        }
        let entry = self
            .entries
            .iter()
            .max_by_key(|e| u32::from(e.max_width) * u32::from(e.max_height))?;
        Some(entry.limits()).filter(|l| !l.is_empty())
    }
}

impl RequestedVideo {
    /// One entry from its first byte on.
    fn parse(b: &[u8]) -> Option<Self> {
        if b.len() < usize::from(ENTRY_LEN) {
            return None;
        }
        let mut bitrate_histogram = [0u16; 10];
        for (i, level) in bitrate_histogram.iter_mut().enumerate() {
            *level = be_u16(b, 20 + 2 * i)?;
        }
        Some(Self {
            payload_type: b[0],
            max_width: be_u16(b, 4)?,
            max_height: be_u16(b, 6)?,
            min_bitrate: be_u32(b, 8)?,
            bitrate_per_level: be_u32(b, 16)?,
            bitrate_histogram,
            frame_rates: be_u32(b, 40)?,
            max_pixels: be_u32(b, 64)?,
        })
    }

    /// What the entry lets our video send. Nothing here is ever 0, so a request never pauses a
    /// line: a field the entry leaves 0 is no limit.
    pub fn limits(&self) -> SendLimits {
        SendLimits {
            max_fs: self.max_fs(),
            max_fps: self.max_fps(),
            max_bitrate: self.max_bitrate(),
        }
    }

    /// The width and height asked for, in 16x16 macroblocks (as `max-fs`).
    fn max_fs(&self) -> Option<u32> {
        let blocks = |px: u16| u32::from(px).div_ceil(16);
        (self.max_width > 0 && self.max_height > 0)
            .then(|| blocks(self.max_width) * blocks(self.max_height))
    }

    /// The highest frame rate asked for.
    fn max_fps(&self) -> Option<u32> {
        FRAME_RATES
            .iter()
            .filter(|(bit, _)| self.frame_rates & (1u32 << bit) != 0)
            .map(|(_, hundredths)| *hundredths)
            .max()
    }

    /// The top of the highest bit rate level a receiver wants.
    fn max_bitrate(&self) -> Option<u32> {
        if self.bitrate_per_level == 0 {
            return None;
        }
        let top = self.bitrate_histogram.iter().rposition(|n| *n > 0)?;
        let levels = u64::try_from(top + 1).ok()?;
        let bps = u64::from(self.min_bitrate) + levels * u64::from(self.bitrate_per_level);
        Some(u32::try_from(bps).unwrap_or(u32::MAX))
    }
}

/// A camera's request as [MS-RTP] §2.2.12.2 lays it out, field by field: a viewer that asks
/// for a key frame and for at most 640x360 at 15 fps, up to 600 kbit/s.
#[cfg(test)]
pub(crate) const CAMERA_REQUEST: [u8; 100] = [
    // RTCP: V=2, FMT=15; PT=206 (PSFB); length 24 (100 bytes).
    0x8f, 0xce, 0x00, 0x18, //
    0x00, 0x00, 0x00, 0x4d, // sender SSRC (theirs): 77
    0x00, 0x00, 0x10, 0x04, // media source SSRC (ours): 4100
    // VSR header: AFB type 1, length 88 (header and one entry).
    0x00, 0x01, 0x00, 0x58, //
    0xff, 0xff, 0xff, 0xfe, // requested MSI: SOURCE_ANY
    0x00, 0x2a, 0x00, 0x00, // request id 42, Reserve1
    0x00, 0x80, 0x01, 0x44, // version 0, K=1, 1 entry of 0x44 bytes
    0x00, 0x00, 0x00, 0x00, // Reserve3
    // The entry: payload type 122, UCConfig mode 1, constrained baseline, 16:9.
    0x7a, 0x01, 0x02, 0x02, //
    0x02, 0x80, 0x01, 0x68, // max width 640, max height 360
    0x00, 0x01, 0x86, 0xa0, // min bit rate 100000
    0x00, 0x00, 0x00, 0x00, // Reserve
    0x00, 0x01, 0x86, 0xa0, // bit rate per level 100000
    // Bit rate histogram: one receiver at level 5 (up to 100000 + 5 x 100000).
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, //
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
    0x00, 0x00, 0x00, 0x07, // frame rates: 7.5, 12.5, 15
    0x00, 0x01, 0x00, 0x00, // 1 MUST instance, 0 MAY
    // Quality report histogram: none.
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
    0x00, 0x03, 0x84, 0x00, // max pixels 230400 (640 x 360)
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_viewers_request_reads_as_the_spec_lays_it_out() {
        let request = ReceivedRequest::parse(&CAMERA_REQUEST).expect("a VSR");
        let mut bitrate_histogram = [0; 10];
        bitrate_histogram[4] = 1;
        assert_eq!(
            request,
            ReceivedRequest {
                sender_ssrc: 77,
                media_ssrc: 4100,
                msi: SOURCE_ANY,
                request_id: 42,
                keyframe: true,
                entries: vec![RequestedVideo {
                    payload_type: 122,
                    max_width: 640,
                    max_height: 360,
                    min_bitrate: 100_000,
                    bitrate_per_level: 100_000,
                    bitrate_histogram,
                    frame_rates: 0b111,
                    max_pixels: 640 * 360,
                }],
            }
        );
        assert_eq!(
            request.limits(),
            Some(SendLimits {
                max_fs: Some(40 * 23),
                max_fps: Some(1500),
                max_bitrate: Some(600_000),
            })
        );
    }

    #[test]
    fn what_we_send_reads_back() {
        for role in [VideoRole::ApplicationSharing, VideoRole::MainVideo] {
            let sent = VideoSourceRequest {
                sender_ssrc: 1,
                media_ssrc: 2,
                msi: SOURCE_ANY,
                request_id: 9,
                keyframe: true,
                role,
                payload_type: 107,
            };
            let got = ReceivedRequest::parse(&sent.to_bytes()).expect("a VSR");
            assert_eq!(
                (got.sender_ssrc, got.media_ssrc, got.msi, got.request_id),
                (1, 2, SOURCE_ANY, 9)
            );
            assert!(got.keyframe);
            assert_eq!(got.entries.len(), 1);
            let entry = got.entries[0];
            let want = Entry::for_role(role, 107);
            assert_eq!(
                (entry.payload_type, entry.max_width, entry.max_height),
                (107, want.max_width, want.max_height)
            );
            assert_eq!(entry.frame_rates, want.frame_rates);
            assert_eq!(
                entry.max_pixels,
                u32::from(want.max_width) * u32::from(want.max_height)
            );
        }
    }

    #[test]
    fn other_packets_and_requests_for_no_source_ask_nothing() {
        let mut remb = CAMERA_REQUEST;
        remb[12..16].copy_from_slice(b"REMB");
        assert_eq!(ReceivedRequest::parse(&remb), None, "not a VSR");
        assert_eq!(
            ReceivedRequest::parse(&CAMERA_REQUEST[..40]),
            None,
            "cut short"
        );
        let mut pli = CAMERA_REQUEST;
        pli[0] = 0x81;
        assert_eq!(ReceivedRequest::parse(&pli), None, "a PLI");

        let mut none = CAMERA_REQUEST;
        none[16..20].copy_from_slice(&SOURCE_NONE.to_be_bytes());
        let request = ReceivedRequest::parse(&none).unwrap();
        assert_eq!(request.limits(), None);

        let mut empty = CAMERA_REQUEST;
        empty[26] = 0;
        let request = ReceivedRequest::parse(&empty).unwrap();
        assert!(request.keyframe && request.entries.is_empty());
        assert_eq!(request.limits(), None);
    }

    #[test]
    fn a_zero_in_an_entry_is_no_limit_not_a_pause() {
        let mut open = CAMERA_REQUEST;
        // No size, no frame rate, no histogram.
        open[36..40].fill(0);
        open[60..72].fill(0);
        open[72..76].fill(0);
        let request = ReceivedRequest::parse(&open).unwrap();
        assert_eq!(request.limits(), None);
        assert!(!request.entries[0].limits().paused());
    }
}
