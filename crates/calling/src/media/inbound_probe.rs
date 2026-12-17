//! Receive-side diagnostics below webrtc-rs's SSRC filter.
//!
//! webrtc-rs (rtc 0.21) gives an inbound RTP packet to a track only when a media section declared
//! its SSRC (`a=ssrc`), when the session has a single RTP section, or when the packet carries a
//! `rid` header extension. A Teams media server declares a range per line (`a=x-ssrc-range`), and
//! [`super::sdp`] declares only the range's first SSRC, so a stream the server sends from another
//! SSRC of the range is dropped at debug level and the line never starts: seen live 2026-12-01 as
//! a share that showed "Waiting for the shared screen…" for ever in a 1:1 call a third person had
//! moved to a conference. UNVERIFIED which SSRC the server sends from; this probe logs it.
//!
//! The probe is an interceptor at the wire end of the chain. The interceptors see every packet,
//! bound to a track or not, and learn the bound streams from `bind_remote_stream`. Each SSRC's first
//! packet is logged once (INFO, target `calling::media::inbound_probe`): SSRC, payload type,
//! sequence number, whether a line declared it and the header extensions (the `sdes:mid` value
//! names the line it was meant for). One no line declared is logged at WARN: that stream is
//! dropped. At most [`MAX_REPORTED`] SSRCs are logged per session. Such a stream is logged again
//! at most every [`super::wire_log::REPEAT_EVERY`] (INFO, with its packet count and payload size)
//! while it keeps coming.
//!
//! The probe also logs the RTCP the other side sends and our video source requests as they reach
//! the wire end of the chain ([`super::wire_log::RtcpLog`]): a peer-to-peer share that never
//! arrives (2026-12-09 to 12-16) can then be told apart as "not sent" or "sent and dropped".
//!
//! The probe also reads the round-trip time off the other side's receiver reports (RFC 3550
//! §6.4.1: now - LSR - DLSR, against the NTP time of our sender report, which webrtc-rs stamps
//! with the wall clock) into the session's [`RoundTrip`] for its stats ([`super::stats`]):
//! webrtc-rs's own stats leave the round trip at 0.

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};

use rtc::interceptor::{Interceptor, Packet, StreamInfo, TaggedPacket};
use rtc::rtcp::receiver_report::ReceiverReport;
use rtc::rtcp::reception_report::ReceptionReport;
use rtc::rtcp::sender_report::SenderReport;
use rtc::rtp::Header;
use rtc::sansio::Protocol;
use rtc::shared::error::Error;

use super::stats::RoundTrip;
use super::wire_log::{RtcpLog, Throttle};

/// At most this many SSRCs are reported per session (a media server can use many).
pub const MAX_REPORTED: usize = 64;

/// Where the probe sits in the chain: below every named slot, so it reads each packet first.
pub const SLOT: usize = 500;

/// What the probe tells about an SSRC's first packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstPacket {
    pub ssrc: u32,
    pub payload_type: u8,
    pub sequence: u16,
    /// A line declared the SSRC (webrtc-rs bound it to a track).
    pub bound: bool,
    /// The header extensions, `id=value` (a printable value as text, else its length in bytes).
    pub extensions: String,
}

/// Remembers which SSRCs were reported and which are bound.
#[derive(Debug, Default)]
pub struct FirstSeen {
    bound: HashSet<u32>,
    reported: HashSet<u32>,
}

impl FirstSeen {
    pub fn bind(&mut self, ssrc: u32) {
        self.bound.insert(ssrc);
    }

    pub fn unbind(&mut self, ssrc: u32) {
        self.bound.remove(&ssrc);
    }

    /// Whether a line declared `ssrc` (webrtc-rs bound it to a track).
    pub fn is_bound(&self, ssrc: u32) -> bool {
        self.bound.contains(&ssrc)
    }

    /// The report for `header`'s SSRC the first time it arrives, while fewer than
    /// [`MAX_REPORTED`] were reported.
    pub fn packet(&mut self, header: &Header) -> Option<FirstPacket> {
        if self.reported.len() >= MAX_REPORTED || !self.reported.insert(header.ssrc) {
            return None;
        }
        Some(FirstPacket {
            ssrc: header.ssrc,
            payload_type: header.payload_type,
            sequence: header.sequence_number,
            bound: self.bound.contains(&header.ssrc),
            extensions: extensions(header),
        })
    }
}

fn extensions(header: &Header) -> String {
    header
        .extensions
        .iter()
        .map(|e| {
            let text = std::str::from_utf8(&e.payload)
                .ok()
                .filter(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_graphic()));
            match text {
                Some(t) => format!("{}={t}", e.id),
                None => format!("{}=<{} bytes>", e.id, e.payload.len()),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Seconds between the NTP epoch (1900) and the Unix epoch.
const NTP_UNIX_OFFSET: u64 = 2_208_988_800;

/// `t` as RTCP's compact NTP time: the middle 32 bits of the 64-bit NTP timestamp (16 bits of
/// seconds, 16 of fraction), what a reception report's LSR holds.
pub fn ntp_compact(t: SystemTime) -> u32 {
    let d = t.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = (d.as_secs() + NTP_UNIX_OFFSET) & 0xFFFF;
    let fraction = (u64::from(d.subsec_nanos()) << 32) / 1_000_000_000;
    ((secs << 16) | (fraction >> 16)) as u32
}

/// The round trip a reception report gives, in ms, at compact NTP time `now`: `now - lsr - dlsr`
/// (RFC 3550 §6.4.1). `None` when the report has no LSR (no sender report of ours reached them
/// yet) or the result is not plausible (over 10 s: a wrapped or stale value).
pub fn round_trip_ms(now: u32, lsr: u32, dlsr: u32) -> Option<u32> {
    if lsr == 0 {
        return None;
    }
    let rtt = now.wrapping_sub(lsr).wrapping_sub(dlsr);
    (rtt <= 10 * 65_536).then(|| (u64::from(rtt) * 1000 / 65_536) as u32)
}

/// The interceptor: passes everything on unchanged, logs each SSRC's first packet and keeps the
/// round trip the other side's reports give.
#[derive(Default)]
pub struct InboundProbe {
    seen: FirstSeen,
    /// The RTP of SSRCs no line declared, logged again while it keeps coming.
    undeclared: Throttle<u32>,
    /// The RTCP both ways, for the log.
    rtcp: RtcpLog,
    read: VecDeque<TaggedPacket>,
    write: VecDeque<TaggedPacket>,
    rtt: Option<RoundTrip>,
}

impl InboundProbe {
    /// A probe that also keeps the round trip in `rtt` (in ms + 1; 0 until the first).
    pub fn with_round_trip(rtt: RoundTrip) -> Self {
        Self {
            rtt: Some(rtt),
            ..Self::default()
        }
    }

    fn reports(&self, packet: &Packet) {
        let (Packet::Rtcp(packets), Some(rtt)) = (packet, &self.rtt) else {
            return;
        };
        for p in packets {
            let any = p.as_any();
            let reports: &[ReceptionReport] = if let Some(rr) = any.downcast_ref::<ReceiverReport>()
            {
                &rr.reports
            } else if let Some(sr) = any.downcast_ref::<SenderReport>() {
                &sr.reports
            } else {
                continue;
            };
            let now = ntp_compact(SystemTime::now());
            for r in reports {
                if let Some(ms) = round_trip_ms(now, r.last_sender_report, r.delay) {
                    rtt.store(ms.saturating_add(1), Ordering::Relaxed);
                }
            }
        }
    }
}

impl Protocol<TaggedPacket, TaggedPacket, ()> for InboundProbe {
    type Rout = TaggedPacket;
    type Wout = TaggedPacket;
    type Eout = ();
    type Error = Error;
    type Time = std::time::Instant;

    fn handle_read(&mut self, msg: TaggedPacket) -> Result<(), Self::Error> {
        self.reports(&msg.message.packet);
        if let Packet::Rtcp(packets) = &msg.message.packet {
            self.rtcp.read(packets, msg.now);
        }
        if let Packet::Rtp(p) = &msg.message.packet {
            let first = self.seen.packet(&p.header);
            match &first {
                Some(first) if first.bound => tracing::info!(
                    ssrc = first.ssrc,
                    pt = first.payload_type,
                    seq = first.sequence,
                    extensions = %first.extensions,
                    "first RTP packet of a declared stream"
                ),
                Some(first) => tracing::warn!(
                    ssrc = first.ssrc,
                    pt = first.payload_type,
                    seq = first.sequence,
                    len = p.payload.len(),
                    extensions = %first.extensions,
                    "RTP packets from an SSRC no media line declared: dropped"
                ),
                None => {}
            }
            if !self.seen.is_bound(p.header.ssrc)
                && let Some(count) = self.undeclared.hit(p.header.ssrc, msg.now)
                && first.is_none()
            {
                tracing::info!(
                    ssrc = p.header.ssrc,
                    pt = p.header.payload_type,
                    len = p.payload.len(),
                    count,
                    "RTP from an SSRC no media line declared: still coming, dropped"
                );
            }
        }
        self.read.push_back(msg);
        Ok(())
    }

    fn poll_read(&mut self) -> Option<Self::Rout> {
        self.read.pop_front()
    }

    fn handle_write(&mut self, msg: TaggedPacket) -> Result<(), Self::Error> {
        if let Packet::Rtcp(packets) = &msg.message.packet {
            self.rtcp.write(packets, msg.now);
        }
        self.write.push_back(msg);
        Ok(())
    }

    fn poll_write(&mut self) -> Option<Self::Wout> {
        self.write.pop_front()
    }
}

impl Interceptor for InboundProbe {
    fn bind_local_stream(&mut self, _info: &StreamInfo) {}
    fn unbind_local_stream(&mut self, _info: &StreamInfo) {}
    fn bind_remote_stream(&mut self, info: &StreamInfo) {
        self.seen.bind(info.ssrc);
    }
    fn unbind_remote_stream(&mut self, info: &StreamInfo) {
        self.seen.unbind(info.ssrc);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;
    use rtc::rtp::header::Extension;

    fn header(ssrc: u32, extensions: Vec<Extension>) -> Header {
        Header {
            version: 2,
            extension: !extensions.is_empty(),
            payload_type: 122,
            sequence_number: 7,
            ssrc,
            extensions,
            ..Default::default()
        }
    }

    #[test]
    fn each_ssrc_is_reported_once_and_says_whether_a_line_declared_it() {
        let mut s = FirstSeen::default();
        s.bind(1101);
        let mid = Extension {
            id: 7,
            payload: Bytes::from_static(b"2"),
        };
        let level = Extension {
            id: 1,
            payload: Bytes::from_static(&[0x7f]),
        };
        let first = s.packet(&header(1101, vec![])).unwrap();
        assert!(first.bound);
        assert_eq!(s.packet(&header(1101, vec![])), None, "once");
        let other = s.packet(&header(1150, vec![mid, level])).unwrap();
        assert_eq!(
            other,
            FirstPacket {
                ssrc: 1150,
                payload_type: 122,
                sequence: 7,
                bound: false,
                extensions: "7=2 1=<1 bytes>".into(),
            }
        );
        s.unbind(1101);
        assert_eq!(s.packet(&header(1101, vec![])), None, "already reported");
    }

    #[test]
    fn the_round_trip_is_now_less_the_last_report_and_its_delay() {
        // Our sender report left at 1.000 s, theirs came back 0.250 s later, held 0.200 s.
        let sent = 1 << 16;
        let now = sent + (65_536 / 4);
        assert_eq!(round_trip_ms(now, sent, 65_536 / 5 + 1), Some(49));
        assert_eq!(round_trip_ms(now, sent, 0), Some(250));
        // No sender report reached them yet; a delay past now (clocks wrapped) is not a round trip.
        assert_eq!(round_trip_ms(now, 0, 0), None);
        assert_eq!(round_trip_ms(now, sent, 65_536), None);
        // Across the 16-bit seconds wrap.
        assert_eq!(round_trip_ms(100, u32::MAX - 6_453, 0), Some(100));
    }

    #[test]
    fn compact_ntp_time_is_the_middle_of_the_ntp_timestamp() {
        let t = UNIX_EPOCH + std::time::Duration::from_millis(1_500);
        // (2_208_988_800 + 1) & 0xFFFF = 0x7E81; half a second is 0x8000.
        assert_eq!(ntp_compact(t), 0x7E81_8000);
    }

    #[test]
    fn no_more_than_max_reported_ssrcs_are_reported() {
        let mut s = FirstSeen::default();
        let n = (0..MAX_REPORTED as u32 + 10)
            .filter(|ssrc| s.packet(&header(*ssrc, vec![])).is_some())
            .count();
        assert_eq!(n, MAX_REPORTED);
    }
}
