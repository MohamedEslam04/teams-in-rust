//! The other side's RTCP feedback about the video we send, to the encoder that sends it.
//!
//! webrtc-rs 0.21 passes inbound RTCP to no track unless an interceptor marks it for the
//! application, so a viewer's PLI and FIR never reached our encoder: our own 1:1 share showed
//! nothing until the next timed keyframe (share audit 2026-12-16 #1). [`SenderFeedback`] sits at
//! the wire end of the interceptor chain, reads every RTCP packet and sends what concerns one of
//! our video SSRCs to the encoder registered for it in [`Routes`]: a keyframe for a PLI or a FIR
//! (a FIR repeated with the same sequence number is one), the estimate of a REMB, the loss of
//! a receiver report, and the keyframe and limits of an MS video source request (a native Teams
//! viewer's, [`super::source_request::ReceivedRequest`]; its copies, with the same request id,
//! ask once). Everything passes on unchanged.
//!
//! webrtc-rs 0.21 parsed every PSFB FMT=15 as REMB, failed on a video source request, and dropped
//! the whole RTCP datagram before any interceptor saw it (`rtc-rtcp` `packet::unmarshaller`, `rtc`
//! `SrtpHandler`), a PLI in the same datagram too. Our patched `rtc-rtcp`
//! (`third_party/rtc-rtcp-0.21.1-patched`) hands such a packet over raw instead.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use rtc::interceptor::{Interceptor, Packet, StreamInfo, TaggedPacket};
use rtc::rtcp;
use rtc::rtcp::payload_feedbacks::full_intra_request::FullIntraRequest;
use rtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication;
use rtc::rtcp::payload_feedbacks::receiver_estimated_maximum_bitrate::ReceiverEstimatedMaximumBitrate;
use rtc::rtcp::raw_packet::RawPacket;
use rtc::rtcp::receiver_report::ReceiverReport;
use rtc::rtcp::reception_report::ReceptionReport;
use rtc::rtcp::sender_report::SenderReport;
use rtc::sansio::Protocol;
use rtc::shared::error::Error;
use tokio::sync::mpsc;

use super::source_request::ReceivedRequest;
use crate::video::send::{KeyframeReason, SenderRequest};

/// Where the interceptor sits: just after [`super::inbound_probe`], before every named slot.
pub const SLOT: usize = 510;

/// Each of our video SSRCs with the channel of the encoder sending on it.
type Senders = HashMap<u32, mpsc::UnboundedSender<SenderRequest>>;

/// Our video SSRCs, each with the channel of the encoder sending on it. Shared by the session's
/// [`super::VideoSender`]s (they register) and its interceptor (it sends). Cheap to clone.
#[derive(Clone, Default)]
pub struct Routes(Arc<Mutex<Senders>>);

impl Routes {
    fn lock(&self) -> std::sync::MutexGuard<'_, Senders> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The requests for `ssrc` from now on; an encoder that subscribed before gets no more.
    pub fn subscribe(&self, ssrc: u32) -> mpsc::UnboundedReceiver<SenderRequest> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.lock().insert(ssrc, tx);
        rx
    }

    /// Whether an encoder is subscribed for `ssrc`.
    pub fn has(&self, ssrc: u32) -> bool {
        self.lock().get(&ssrc).is_some_and(|tx| !tx.is_closed())
    }

    /// Hands `request` to the encoder of `ssrc`; false when none listens.
    pub fn send(&self, ssrc: u32, request: SenderRequest) -> bool {
        let mut routes = self.lock();
        match routes.get(&ssrc) {
            Some(tx) if tx.send(request).is_ok() => true,
            Some(_) => {
                routes.remove(&ssrc);
                false
            }
            None => false,
        }
    }

    /// Hands `request` to every encoder listening.
    pub fn send_all(&self, request: SenderRequest) {
        self.lock().retain(|_, tx| tx.send(request).is_ok());
    }
}

/// Reads feedback packets; remembers each FIR source's last sequence number and each source's
/// last video source request id, so a repeated FIR or a request's copies ask once.
#[derive(Debug, Default)]
pub struct Feedback {
    fir_seen: HashMap<u32, u8>,
    request_seen: HashMap<u32, u16>,
}

impl Feedback {
    /// What `packets` ask of the sources `ours` says are ours: `(our SSRC, request)`, in order.
    pub fn read(
        &mut self,
        packets: &[Box<dyn rtcp::Packet>],
        ours: impl Fn(u32) -> bool,
    ) -> Vec<(u32, SenderRequest)> {
        let mut out = Vec::new();
        let reports = |reports: &[ReceptionReport], out: &mut Vec<(u32, SenderRequest)>| {
            for r in reports.iter().filter(|r| ours(r.ssrc)) {
                out.push((r.ssrc, SenderRequest::Loss(r.fraction_lost)));
            }
        };
        for p in packets {
            let any = p.as_any();
            if let Some(pli) = any.downcast_ref::<PictureLossIndication>() {
                if ours(pli.media_ssrc) {
                    out.push((pli.media_ssrc, SenderRequest::Keyframe(KeyframeReason::Pli)));
                }
            } else if let Some(fir) = any.downcast_ref::<FullIntraRequest>() {
                for entry in fir.fir.iter().filter(|e| ours(e.ssrc)) {
                    if self.fir_seen.insert(entry.ssrc, entry.sequence_number)
                        != Some(entry.sequence_number)
                    {
                        out.push((entry.ssrc, SenderRequest::Keyframe(KeyframeReason::Fir)));
                    }
                }
            } else if let Some(remb) = any.downcast_ref::<ReceiverEstimatedMaximumBitrate>() {
                let bps = remb.bitrate.clamp(0.0, u32::MAX as f32) as u32;
                for ssrc in remb.ssrcs.iter().copied().filter(|s| ours(*s)) {
                    out.push((ssrc, SenderRequest::Estimate(bps)));
                }
            } else if let Some(rr) = any.downcast_ref::<ReceiverReport>() {
                reports(&rr.reports, &mut out);
            } else if let Some(sr) = any.downcast_ref::<SenderReport>() {
                reports(&sr.reports, &mut out);
            } else if let Some(raw) = any.downcast_ref::<RawPacket>()
                && let Some(request) = ReceivedRequest::parse(&raw.0)
            {
                self.source_request(&request, &ours, &mut out);
            }
        }
        out
    }

    /// A video source request for one of ours: a keyframe when it asks for one, and its limits.
    fn source_request(
        &mut self,
        request: &ReceivedRequest,
        ours: impl Fn(u32) -> bool,
        out: &mut Vec<(u32, SenderRequest)>,
    ) {
        let ssrc = request.media_ssrc;
        if !ours(ssrc) {
            tracing::debug!(
                ssrc,
                request_id = request.request_id,
                "video source request not for our video"
            );
            return;
        }
        if self.request_seen.insert(ssrc, request.request_id) == Some(request.request_id) {
            return;
        }
        let limits = request.limits();
        tracing::info!(
            ssrc,
            request_id = request.request_id,
            keyframe = request.keyframe,
            entries = request.entries.len(),
            ?limits,
            "video source request for our video"
        );
        if request.keyframe {
            out.push((ssrc, SenderRequest::Keyframe(KeyframeReason::SourceRequest)));
        }
        if let Some(limits) = limits {
            out.push((ssrc, SenderRequest::Requested(limits)));
        }
    }
}

/// The interceptor: passes everything on unchanged, and the feedback about our video to its
/// encoder.
pub struct SenderFeedback {
    routes: Routes,
    feedback: Feedback,
    read: VecDeque<TaggedPacket>,
    write: VecDeque<TaggedPacket>,
}

impl SenderFeedback {
    pub fn new(routes: Routes) -> Self {
        Self {
            routes,
            feedback: Feedback::default(),
            read: VecDeque::new(),
            write: VecDeque::new(),
        }
    }
}

impl Protocol<TaggedPacket, TaggedPacket, ()> for SenderFeedback {
    type Rout = TaggedPacket;
    type Wout = TaggedPacket;
    type Eout = ();
    type Error = Error;
    type Time = std::time::Instant;

    fn handle_read(&mut self, msg: TaggedPacket) -> Result<(), Self::Error> {
        if let Packet::Rtcp(packets) = &msg.message.packet {
            let routes = &self.routes;
            for (ssrc, request) in self.feedback.read(packets, |s| routes.has(s)) {
                routes.send(ssrc, request);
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

impl Interceptor for SenderFeedback {
    fn bind_local_stream(&mut self, _info: &StreamInfo) {}
    fn unbind_local_stream(&mut self, _info: &StreamInfo) {}
    fn bind_remote_stream(&mut self, _info: &StreamInfo) {}
    fn unbind_remote_stream(&mut self, _info: &StreamInfo) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::source_request::CAMERA_REQUEST;
    use crate::video::send::SendLimits;
    use rtc::interceptor::AttributedPacket;
    use rtc::rtcp::payload_feedbacks::full_intra_request::FirEntry;
    use rtc::shared::{TransportContext, TransportMessage};

    const OURS: u32 = 4100;
    const THEIRS: u32 = 77;

    fn ours(ssrc: u32) -> bool {
        ssrc == OURS
    }

    fn report(ssrc: u32, fraction_lost: u8) -> ReceptionReport {
        ReceptionReport {
            ssrc,
            fraction_lost,
            ..ReceptionReport::default()
        }
    }

    #[test]
    fn a_pli_or_fir_for_our_video_asks_its_encoder_for_a_keyframe() {
        let mut f = Feedback::default();
        let fir = |sequence_number| FullIntraRequest {
            sender_ssrc: THEIRS,
            media_ssrc: 0,
            fir: vec![FirEntry {
                ssrc: OURS,
                sequence_number,
            }],
        };
        let packets: Vec<Box<dyn rtcp::Packet>> = vec![
            Box::new(PictureLossIndication {
                sender_ssrc: THEIRS,
                media_ssrc: OURS,
            }),
            Box::new(PictureLossIndication {
                sender_ssrc: THEIRS,
                media_ssrc: THEIRS + 1,
            }),
            Box::new(fir(3)),
            Box::new(fir(3)),
        ];
        assert_eq!(
            f.read(&packets, ours),
            [
                (OURS, SenderRequest::Keyframe(KeyframeReason::Pli)),
                (OURS, SenderRequest::Keyframe(KeyframeReason::Fir)),
            ],
            "another source's PLI is not ours; a repeated FIR asks once"
        );
        let next: Vec<Box<dyn rtcp::Packet>> = vec![Box::new(fir(4))];
        assert_eq!(
            f.read(&next, ours),
            [(OURS, SenderRequest::Keyframe(KeyframeReason::Fir))]
        );
    }

    #[test]
    fn remb_and_receiver_reports_reach_the_encoder_as_estimate_and_loss() {
        let mut f = Feedback::default();
        let packets: Vec<Box<dyn rtcp::Packet>> = vec![
            Box::new(ReceiverEstimatedMaximumBitrate {
                sender_ssrc: THEIRS,
                bitrate: 640_000.0,
                ssrcs: vec![OURS, THEIRS],
            }),
            Box::new(ReceiverReport {
                ssrc: THEIRS,
                reports: vec![report(OURS, 40), report(THEIRS, 200)],
                ..ReceiverReport::default()
            }),
            Box::new(SenderReport {
                ssrc: THEIRS,
                reports: vec![report(OURS, 2)],
                ..SenderReport::default()
            }),
        ];
        assert_eq!(
            f.read(&packets, ours),
            [
                (OURS, SenderRequest::Estimate(640_000)),
                (OURS, SenderRequest::Loss(40)),
                (OURS, SenderRequest::Loss(2)),
            ]
        );
    }

    /// What [`CAMERA_REQUEST`] (for [`OURS`]) asks of our encoder.
    fn camera_request() -> [SenderRequest; 2] {
        [
            SenderRequest::Keyframe(KeyframeReason::SourceRequest),
            SenderRequest::Requested(SendLimits {
                max_fs: Some(40 * 23),
                max_fps: Some(1500),
                max_bitrate: Some(600_000),
            }),
        ]
    }

    /// A native Teams viewer's RTCP: a receiver report, a video source request (PSFB FMT=15, no
    /// REMB) and a PLI in one compound datagram. webrtc-rs 0.21 failed on the request and dropped
    /// the datagram, the PLI with it; through the patched `rtc-rtcp` all of it reaches the
    /// encoder's channel.
    #[test]
    fn a_compound_with_a_source_request_and_a_pli_reaches_the_encoder() {
        let rr: [u8; 32] = [
            0x81, 0xc9, 0x00, 0x07, // RR, one report block
            0x00, 0x00, 0x00, 0x4d, // sender: THEIRS
            0x00, 0x00, 0x10, 0x04, // about OURS
            0x0a, 0x00, 0x00, 0x00, // 10/256 lost
            0x00, 0x00, 0x00, 0x00, //
            0x00, 0x00, 0x00, 0x00, //
            0x00, 0x00, 0x00, 0x00, //
            0x00, 0x00, 0x00, 0x00, //
        ];
        let pli: [u8; 12] = [
            0x81, 0xce, 0x00, 0x02, // PLI
            0x00, 0x00, 0x00, 0x4d, // THEIRS
            0x00, 0x00, 0x10, 0x04, // OURS
        ];
        let datagram = [&rr[..], &CAMERA_REQUEST, &pli].concat();
        let packets = rtcp::packet::unmarshal(&mut bytes::Bytes::from(datagram))
            .expect("the whole compound parses");
        assert_eq!(packets.len(), 3);

        let routes = Routes::default();
        let mut encoder = routes.subscribe(OURS);
        let mut interceptor = SenderFeedback::new(routes);
        interceptor
            .handle_read(TransportMessage {
                now: std::time::Instant::now(),
                transport: TransportContext::default(),
                message: AttributedPacket::new(Packet::Rtcp(packets)),
            })
            .unwrap();
        assert!(interceptor.poll_read().is_some(), "passed on");
        let mut got = Vec::new();
        while let Ok(request) = encoder.try_recv() {
            got.push(request);
        }
        let [keyframe, limits] = camera_request();
        assert_eq!(
            got,
            [
                SenderRequest::Loss(10),
                keyframe,
                limits,
                SenderRequest::Keyframe(KeyframeReason::Pli),
            ]
        );
    }

    #[test]
    fn a_source_requests_copies_ask_once_and_another_sources_none() {
        let mut f = Feedback::default();
        let request = || -> Vec<Box<dyn rtcp::Packet>> {
            vec![Box::new(RawPacket(bytes::Bytes::from_static(
                &CAMERA_REQUEST,
            )))]
        };
        let asked: Vec<(u32, SenderRequest)> =
            camera_request().into_iter().map(|r| (OURS, r)).collect();
        assert_eq!(f.read(&request(), ours), asked);
        assert!(
            f.read(&request(), ours).is_empty(),
            "a copy, same request id"
        );

        let mut next = CAMERA_REQUEST;
        next[21] = 43;
        let next: Vec<Box<dyn rtcp::Packet>> =
            vec![Box::new(RawPacket(bytes::Bytes::copy_from_slice(&next)))];
        assert_eq!(f.read(&next, ours), asked, "a new request");

        let mut theirs = CAMERA_REQUEST;
        theirs[8..12].copy_from_slice(&THEIRS.to_be_bytes());
        let theirs: Vec<Box<dyn rtcp::Packet>> =
            vec![Box::new(RawPacket(bytes::Bytes::copy_from_slice(&theirs)))];
        assert!(f.read(&theirs, ours).is_empty(), "not our video");
    }

    #[test]
    fn a_route_goes_to_the_latest_encoder_of_its_ssrc() {
        let routes = Routes::default();
        let pli = SenderRequest::Keyframe(KeyframeReason::Pli);
        assert!(!routes.has(OURS));
        assert!(!routes.send(OURS, pli), "nobody listens");
        let mut old = routes.subscribe(OURS);
        let mut new = routes.subscribe(OURS);
        assert!(routes.has(OURS));
        assert!(routes.send(OURS, pli));
        assert_eq!(new.try_recv().ok(), Some(pli));
        assert!(old.try_recv().is_err(), "taken over");
        routes.send_all(SenderRequest::Keyframe(KeyframeReason::Connected));
        assert_eq!(
            new.try_recv().ok(),
            Some(SenderRequest::Keyframe(KeyframeReason::Connected))
        );
        drop(new);
        assert!(!routes.has(OURS), "its encoder ended");
        assert!(!routes.send(OURS, pli));
    }
}
