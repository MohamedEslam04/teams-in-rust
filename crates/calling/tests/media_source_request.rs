//! The RTCP video source request (VSR, [MS-RTP] §2.2.12.2) IronTeams sends a native Teams peer:
//! its bytes, field by field, and the schedule its copies go out on.

use std::time::Duration;

use calling::media::source_request::{SCHEDULE, SOURCE_ANY, VideoSourceRequest};
use calling::video::VideoRole;
use rtc::rtcp::Packet;
use rtc::rtcp::header::PacketType;

fn share_request() -> VideoSourceRequest {
    VideoSourceRequest {
        sender_ssrc: 0x0102_0304,
        media_ssrc: 46347,
        msi: SOURCE_ANY,
        request_id: 0x1234,
        keyframe: true,
        role: VideoRole::ApplicationSharing,
        payload_type: 107,
    }
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// RFC 4585 application-layer feedback (PSFB 206, FMT 15), reduced size: the feedback header,
/// the 20-byte VSR header and one 0x44-byte entry, 100 bytes in all.
#[test]
fn a_source_request_is_one_application_layer_feedback_packet() {
    let b = share_request().to_bytes();
    assert_eq!(b.len(), 100);
    assert_eq!(b[0], 0x8F, "V=2, no padding, FMT=15");
    assert_eq!(b[1], 206, "PSFB");
    assert_eq!(u16_at(&b, 2), 24, "length in words minus one");
    assert_eq!(u32_at(&b, 4), 0x0102_0304, "sender SSRC");
    assert_eq!(u32_at(&b, 8), 46347, "media source SSRC");
}

#[test]
fn the_vsr_header_names_the_source_the_request_and_one_entry() {
    let b = share_request().to_bytes();
    let h = &b[12..32];
    assert_eq!(u16_at(h, 0), 1, "AFB type: VSR");
    assert_eq!(u16_at(h, 2), 88, "FCI length, type and length included");
    assert_eq!(u32_at(h, 4), 0xFFFF_FFFE, "SOURCE_ANY");
    assert_eq!(u16_at(h, 8), 0x1234, "request id");
    assert_eq!(u16_at(h, 10), 0, "Reserve1");
    assert_eq!(h[12], 0, "version");
    assert_eq!(h[13], 0x80, "K: a key frame, then Reserve2");
    assert_eq!(h[14], 1, "entries");
    assert_eq!(h[15], 0x44, "entry length");
    assert_eq!(&h[16..20], &[0; 4], "Reserve3");
    let no_key = VideoSourceRequest {
        keyframe: false,
        ..share_request()
    }
    .to_bytes();
    assert_eq!(no_key[25], 0);
}

/// A share's entry: H.264 at the line's payload type, constrained baseline, the 1080 preferred
/// resolution, up to 1920x1080 and the share's frame rates.
#[test]
fn a_share_s_entry_asks_for_up_to_1080p() {
    let b = share_request().to_bytes();
    let e = &b[32..];
    assert_eq!(e.len(), 0x44);
    assert_eq!(e[0], 107, "payload type");
    assert_eq!(e[1], 1, "UCConfig mode 1");
    assert_eq!(e[2], 0x02, "constrained baseline only");
    assert_eq!(e[3], 1 << 3, "preferred resolution: 1080");
    assert_eq!(u16_at(e, 4), 1920);
    assert_eq!(u16_at(e, 6), 1080);
    assert_eq!(u32_at(e, 8), 150_000, "minimum bit rate");
    assert_eq!(u32_at(e, 12), 0xFF, "macroblock rates up to 135000/s");
    assert_eq!(u32_at(e, 16), 250_000, "bit rate per level");
    let histogram: Vec<u16> = (0..10).map(|i| u16_at(e, 20 + 2 * i)).collect();
    assert_eq!(histogram, [0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
    let fps = u32_at(e, 40);
    assert_eq!(fps & 0b111, 0b111, "7.5, 12.5 and 15 fps");
    assert_eq!(fps & (0b11 << 7), 0b11 << 7, "1.875 and 3.75 fps");
    assert_eq!(u16_at(e, 44), 1, "MUST instances");
    assert_eq!(u16_at(e, 46), 0, "MAY instances");
    assert_eq!(&e[48..64], &[0; 16], "quality report histogram");
    assert_eq!(u32_at(e, 64), 1920 * 1080, "maximum pixels");
}

#[test]
fn a_camera_s_entry_asks_for_up_to_720p_in_common_aspect_ratios() {
    let b = VideoSourceRequest {
        role: VideoRole::MainVideo,
        ..share_request()
    }
    .to_bytes();
    let e = &b[32..];
    assert_eq!(e[3], 0b11, "4:3 and 16:9");
    assert_eq!((u16_at(e, 4), u16_at(e, 6)), (1280, 720));
    assert_eq!(u32_at(e, 12), 0, "reserved for a camera");
    assert_eq!(u32_at(e, 40), 0b1_1111, "7.5 to 30 fps, no share rates");
    assert_eq!(u32_at(e, 64), 1280 * 720);
}

/// webrtc-rs writes the packet as it is: its header reads back as PSFB with FMT 15.
#[test]
fn the_packet_webrtc_rs_writes_is_the_request_s_bytes() {
    let request = share_request();
    let packet = request.packet();
    let header = packet.header();
    assert_eq!(header.packet_type, PacketType::PayloadSpecificFeedback);
    assert_eq!(header.count, 15);
    assert_eq!(header.length, 24);
    assert_eq!(packet.raw_size(), 100);
    assert_eq!(&packet.0[..], request.to_bytes().as_slice());
}

/// [MS-RTP] §3.2.2 and §4.13: sent, then 4 more times every 190 ms, then 5 more every 3 s.
#[test]
fn copies_go_out_on_the_fast_then_the_slow_timer() {
    assert_eq!(SCHEDULE.len(), 10);
    assert_eq!(SCHEDULE[0], Duration::ZERO);
    for pair in SCHEDULE[..5].windows(2) {
        assert_eq!(pair[1] - pair[0], Duration::from_millis(190));
    }
    for pair in SCHEDULE[4..].windows(2) {
        assert_eq!(pair[1] - pair[0], Duration::from_secs(3));
    }
}
