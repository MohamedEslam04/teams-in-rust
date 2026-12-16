//! The other side's RTCP feedback about the video we send, to the encoder that sends it.
//!
//! webrtc-rs 0.21 passes inbound RTCP to no track unless an interceptor marks it for the
//! application, so a viewer's PLI and FIR never reached our encoder: our own 1:1 share showed
//! nothing until the next timed keyframe (share audit 2026-12-16 #1). [`SenderFeedback`] sits at
//! the wire end of the interceptor chain, reads every RTCP packet and sends what concerns one of
//! our video SSRCs to the encoder registered for it in [`Routes`]: a keyframe for a PLI or a FIR
//! (a FIR repeated with the same sequence number is one), the estimate of a REMB, and the loss of
//! a receiver report. Everything passes on unchanged.
//!
//! Not here: an MS video source request (PSFB FMT=15 that is no REMB). webrtc-rs parses every
//! PSFB FMT=15 as REMB, fails on it, and drops the whole RTCP datagram before any interceptor sees
//! it (`rtc-rtcp` `packet::unmarshaller`, `rtc` `SrtpHandler`). Reading one needs a patched
//! `rtc-rtcp`; until then the keyframes asked on negotiation and the 2 s clock answer such a
//! viewer ([`crate::video::send`]).

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use rtc::interceptor::{Interceptor, Packet, StreamInfo, TaggedPacket};
use rtc::rtcp;
use rtc::rtcp::payload_feedbacks::full_intra_request::FullIntraRequest;
use rtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication;
use rtc::rtcp::payload_feedbacks::receiver_estimated_maximum_bitrate::ReceiverEstimatedMaximumBitrate;
use rtc::rtcp::receiver_report::ReceiverReport;
use rtc::rtcp::reception_report::ReceptionReport;
use rtc::rtcp::sender_report::SenderReport;
use rtc::sansio::Protocol;
use rtc::shared::error::Error;
use tokio::sync::mpsc;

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

/// Reads feedback packets; remembers each FIR source's last sequence number, so a repeated FIR
/// asks once.
#[derive(Debug, Default)]
pub struct Feedback {
    fir_seen: HashMap<u32, u8>,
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
            }
        }
        out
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
    use rtc::rtcp::payload_feedbacks::full_intra_request::FirEntry;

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
