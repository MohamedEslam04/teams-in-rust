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
//! dropped. At most [`MAX_REPORTED`] SSRCs are logged per session.

use std::collections::{HashSet, VecDeque};

use rtc::interceptor::{Interceptor, Packet, StreamInfo, TaggedPacket};
use rtc::rtp::Header;
use rtc::sansio::Protocol;
use rtc::shared::error::Error;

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

/// The interceptor: passes everything on unchanged and logs each SSRC's first packet.
#[derive(Default)]
pub struct InboundProbe {
    seen: FirstSeen,
    read: VecDeque<TaggedPacket>,
    write: VecDeque<TaggedPacket>,
}

impl Protocol<TaggedPacket, TaggedPacket, ()> for InboundProbe {
    type Rout = TaggedPacket;
    type Wout = TaggedPacket;
    type Eout = ();
    type Error = Error;
    type Time = std::time::Instant;

    fn handle_read(&mut self, msg: TaggedPacket) -> Result<(), Self::Error> {
        if let Packet::Rtp(p) = &msg.message.packet
            && let Some(first) = self.seen.packet(&p.header)
        {
            if first.bound {
                tracing::info!(
                    ssrc = first.ssrc,
                    pt = first.payload_type,
                    seq = first.sequence,
                    extensions = %first.extensions,
                    "first RTP packet of a declared stream"
                );
            } else {
                tracing::warn!(
                    ssrc = first.ssrc,
                    pt = first.payload_type,
                    seq = first.sequence,
                    extensions = %first.extensions,
                    "RTP packets from an SSRC no media line declared: dropped"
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
    fn no_more_than_max_reported_ssrcs_are_reported() {
        let mut s = FirstSeen::default();
        let n = (0..MAX_REPORTED as u32 + 10)
            .filter(|ssrc| s.packet(&header(*ssrc, vec![])).is_some())
            .count();
        assert_eq!(n, MAX_REPORTED);
    }
}
