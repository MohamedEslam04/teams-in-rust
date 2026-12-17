//! What crosses the wire, for the log: the RTCP the other side sends, the RTP of SSRCs no line
//! declared, and the video source requests both ways, each kind logged once and then at most every
//! [`REPEAT_EVERY`] with a count, so a long call stays readable.
//!
//! Why: a native Teams caller's share in a peer-to-peer 1:1 call never reached us (12-09 to 12-16,
//! three fixes guessed and failed), and the log could not tell "nothing was sent" from "it was
//! sent and dropped". A sender report from their share SSRC with a rising packet count says they
//! send; a receiver report about our SSRCs, a PLI, or a video source request of theirs says what
//! a native client asks for in such a call; our own request seen at the wire end
//! ([`super::inbound_probe`]) says it left the interceptor chain. Nothing here names a person or
//! an address: SSRCs, payload types and sizes only.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt::Write as _;
use std::hash::Hash;
use std::time::{Duration, Instant};

use rtc::rtcp;
use rtc::rtcp::raw_packet::RawPacket;
use rtc::rtcp::receiver_report::ReceiverReport;
use rtc::rtcp::reception_report::ReceptionReport;
use rtc::rtcp::sender_report::SenderReport;
use rtc::shared::marshal::Marshal;

use super::source_request::ReceivedRequest;

/// A kind already logged is logged again at most this often, with how many came since.
pub const REPEAT_EVERY: Duration = Duration::from_secs(60);
/// At most this many kinds are followed per session (a media server's call has many SSRCs).
pub const MAX_KINDS: usize = 64;

/// Counts each kind of thing and says when to log it: the first time, then once per
/// [`REPEAT_EVERY`].
#[derive(Debug)]
pub struct Throttle<K> {
    kinds: HashMap<K, Seen>,
}

#[derive(Debug, Clone, Copy)]
struct Seen {
    logged_at: Instant,
    since: u64,
}

impl<K> Default for Throttle<K> {
    fn default() -> Self {
        Self {
            kinds: HashMap::new(),
        }
    }
}

impl<K: Eq + Hash> Throttle<K> {
    /// Counts one more `key` at `now`. `Some(n)` when it is to be logged now: `n` is how many
    /// came since the last line, this one included (1 the first time). A new kind past
    /// [`MAX_KINDS`] is never logged.
    pub fn hit(&mut self, key: K, now: Instant) -> Option<u64> {
        let followed = self.kinds.len();
        let seen = match self.kinds.entry(key) {
            Entry::Vacant(_) if followed >= MAX_KINDS => return None,
            Entry::Vacant(v) => {
                v.insert(Seen {
                    logged_at: now,
                    since: 0,
                });
                return Some(1);
            }
            Entry::Occupied(o) => o.into_mut(),
        };
        seen.since += 1;
        if now.saturating_duration_since(seen.logged_at) < REPEAT_EVERY {
            return None;
        }
        let n = seen.since;
        *seen = Seen {
            logged_at: now,
            since: 0,
        };
        Some(n)
    }
}

/// One kind of RTCP packet: its type, its FMT (or report count), who sent it and what it is about
/// (the media source of a feedback packet, else 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RtcpKind {
    pub packet_type: u8,
    pub fmt: u8,
    pub sender: u32,
    pub media: u32,
}

/// RTCP packet types (RFC 3550, RFC 4585).
const SR: u8 = 200;
const RTPFB: u8 = 205;
const PSFB: u8 = 206;

/// What one RTCP packet is, as its bytes say: `None` when it has no room for a sender SSRC.
pub fn rtcp_kind(bytes: &[u8]) -> Option<RtcpKind> {
    let ssrc = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let packet_type = *bytes.get(1)?;
    let media = match packet_type {
        RTPFB | PSFB => ssrc(8).unwrap_or(0),
        _ => 0,
    };
    Some(RtcpKind {
        packet_type,
        fmt: bytes.first()? & 0x1F,
        sender: ssrc(4)?,
        media,
    })
}

/// A short name for a kind: `SR`, `RR`, `PLI`, `VSR`, `REMB`, `NACK` and the like, else `pt/fmt`.
pub fn rtcp_name(kind: &RtcpKind, bytes: &[u8]) -> String {
    let afb_type = bytes.get(12..14).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let name = match (kind.packet_type, kind.fmt) {
        (SR, _) => "SR",
        (201, _) => "RR",
        (202, _) => "SDES",
        (203, _) => "BYE",
        (204, _) => "APP",
        (RTPFB, 1) => "NACK",
        (RTPFB, 15) => "transport-cc",
        (PSFB, 1) => "PLI",
        (PSFB, 4) => "FIR",
        (PSFB, 15) if bytes.get(12..16) == Some(b"REMB") => "REMB",
        (PSFB, 15) if afb_type == Some(1) => "VSR",
        (PSFB, 15) if afb_type == Some(3) => "DSH",
        (207, _) => "XR",
        _ => return format!("{}/{}", kind.packet_type, kind.fmt),
    };
    name.to_owned()
}

fn reports(reports: &[ReceptionReport]) -> String {
    let mut out = String::new();
    for r in reports {
        let _ = write!(
            out,
            "{}{}:lost={}/256",
            if out.is_empty() { "" } else { " " },
            r.ssrc,
            r.fraction_lost
        );
    }
    out
}

/// What is worth logging of a packet beyond its kind: a sender report's counts (a rising packet
/// count means its SSRC sends), the SSRCs a report is about, a video source request's fields.
pub fn rtcp_detail(packet: &dyn rtcp::Packet, bytes: &[u8]) -> String {
    let any = packet.as_any();
    if let Some(sr) = any.downcast_ref::<SenderReport>() {
        return format!(
            "packets={} octets={} about=[{}]",
            sr.packet_count,
            sr.octet_count,
            reports(&sr.reports)
        );
    }
    if let Some(rr) = any.downcast_ref::<ReceiverReport>() {
        return format!("about=[{}]", reports(&rr.reports));
    }
    if any.downcast_ref::<RawPacket>().is_some()
        && let Some(request) = ReceivedRequest::parse(bytes)
    {
        return format!("{request:?}");
    }
    format!("len={}", bytes.len())
}

/// The packet's bytes as RTCP writes them (`None` when it does not encode).
pub fn rtcp_bytes(packet: &dyn rtcp::Packet) -> Option<Vec<u8>> {
    packet.marshal().ok().map(|b| b.to_vec())
}

/// `bytes` in hex, for a packet logged whole (a video source request is 100 bytes).
pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// The RTCP of one session, both ways, for the log ([`super::inbound_probe`] calls it).
#[derive(Debug, Default)]
pub struct RtcpLog {
    inbound: Throttle<RtcpKind>,
    /// Each video source request logged whole, by sender and request id.
    requests: Throttle<(bool, u32, u16)>,
}

impl RtcpLog {
    /// Logs what deserves it of `packets`, read from the other side at `now`.
    pub fn read(&mut self, packets: &[Box<dyn rtcp::Packet>], now: Instant) {
        for p in packets {
            let Some(bytes) = rtcp_bytes(p.as_ref()) else {
                continue;
            };
            let Some(kind) = rtcp_kind(&bytes) else {
                continue;
            };
            let name = rtcp_name(&kind, &bytes);
            if name == "VSR" {
                self.request(false, &bytes, now);
            }
            if let Some(count) = self.inbound.hit(kind, now) {
                tracing::info!(
                    kind = %name,
                    sender = kind.sender,
                    media = kind.media,
                    count,
                    detail = %rtcp_detail(p.as_ref(), &bytes),
                    "RTCP from the other side"
                );
            }
        }
    }

    /// Logs each video source request of ours that reaches the wire end of the interceptor
    /// chain, once per request id.
    pub fn write(&mut self, packets: &[Box<dyn rtcp::Packet>], now: Instant) {
        for p in packets {
            if p.as_any().downcast_ref::<RawPacket>().is_none() {
                continue;
            }
            if let Some(bytes) = rtcp_bytes(p.as_ref()) {
                self.request(true, &bytes, now);
            }
        }
    }

    /// One video source request, whole, the first time its sender and id are seen.
    fn request(&mut self, ours: bool, bytes: &[u8], now: Instant) {
        let Some(request) = ReceivedRequest::parse(bytes) else {
            return;
        };
        let key = (ours, request.sender_ssrc, request.request_id);
        if self.requests.hit(key, now) != Some(1) {
            return;
        }
        if ours {
            tracing::info!(?request, bytes = %hex(bytes), "our video source request on the wire");
        } else {
            tracing::info!(?request, bytes = %hex(bytes), "video source request from the other side");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::source_request::CAMERA_REQUEST;
    use rtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication;

    #[test]
    fn a_kind_is_logged_first_then_once_per_period_with_its_count() {
        let start = Instant::now();
        let mut t = Throttle::default();
        assert_eq!(t.hit(1u32, start), Some(1));
        assert_eq!(t.hit(1, start + Duration::from_secs(1)), None);
        assert_eq!(t.hit(1, start + Duration::from_secs(2)), None);
        assert_eq!(
            t.hit(2, start + Duration::from_secs(2)),
            Some(1),
            "another kind"
        );
        assert_eq!(t.hit(1, start + REPEAT_EVERY), Some(3));
        assert_eq!(
            t.hit(1, start + REPEAT_EVERY + Duration::from_secs(1)),
            None
        );
    }

    #[test]
    fn no_more_than_max_kinds_are_followed() {
        let now = Instant::now();
        let mut t = Throttle::default();
        let logged = (0..MAX_KINDS as u32 + 5)
            .filter(|k| t.hit(*k, now).is_some())
            .count();
        assert_eq!(logged, MAX_KINDS);
    }

    #[test]
    fn a_packet_says_its_type_sender_and_media_source() {
        let kind = rtcp_kind(&CAMERA_REQUEST).unwrap();
        assert_eq!(
            kind,
            RtcpKind {
                packet_type: 206,
                fmt: 15,
                sender: 77,
                media: 4100,
            }
        );
        assert_eq!(rtcp_name(&kind, &CAMERA_REQUEST), "VSR");

        let pli = PictureLossIndication {
            sender_ssrc: 5,
            media_ssrc: 6,
        };
        let bytes = rtcp_bytes(&pli).unwrap();
        let kind = rtcp_kind(&bytes).unwrap();
        assert_eq!((kind.sender, kind.media), (5, 6));
        assert_eq!(rtcp_name(&kind, &bytes), "PLI");
        assert_eq!(rtcp_kind(&[0x80, 0xc8]), None, "too short");
    }

    #[test]
    fn a_sender_report_says_how_much_its_ssrc_sent() {
        let sr = SenderReport {
            ssrc: 19635,
            packet_count: 120,
            octet_count: 90_000,
            reports: vec![ReceptionReport {
                ssrc: 42,
                fraction_lost: 3,
                ..Default::default()
            }],
            ..Default::default()
        };
        let bytes = rtcp_bytes(&sr).unwrap();
        let kind = rtcp_kind(&bytes).unwrap();
        assert_eq!((kind.packet_type, kind.sender), (200, 19635));
        assert_eq!(rtcp_name(&kind, &bytes), "SR");
        assert_eq!(
            rtcp_detail(&sr, &bytes),
            "packets=120 octets=90000 about=[42:lost=3/256]"
        );
    }

    #[test]
    fn a_raw_video_source_request_is_read_whole() {
        let raw = RawPacket(bytes::Bytes::from_static(&CAMERA_REQUEST));
        let bytes = rtcp_bytes(&raw).unwrap();
        assert_eq!(bytes, CAMERA_REQUEST.to_vec(), "written as it came");
        let detail = rtcp_detail(&raw, &bytes);
        assert!(detail.contains("request_id: 42"), "{detail}");
        assert!(detail.contains("max_width: 640"), "{detail}");
        assert_eq!(&hex(&bytes)[..8], "8fce0018");
    }
}
