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

use std::time::Duration;

use bytes::Bytes;
use rtc::rtcp::raw_packet::RawPacket;

use crate::video::VideoRole;

/// The requested MSI that lets the sender pick the source ([MS-RTP] §2.2.12.2).
pub const SOURCE_ANY: u32 = 0xFFFF_FFFE;
/// RTCP payload-specific feedback (RFC 4585).
const PSFB: u8 = 206;
/// Application-layer feedback (RFC 4585 §6.4).
const AFB_FMT: u8 = 15;
/// The VSR's AFB type.
const VSR_TYPE: u16 = 1;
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
        out.push(if self.keyframe { 0x80 } else { 0 }); // K, Reserve2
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
