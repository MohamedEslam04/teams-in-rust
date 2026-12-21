//! One WebRTC peer (webrtc-rs) carrying a call's audio: Opus over ICE/TURN and DTLS-SRTP.
//!
//! [`MediaSession`] wraps one peer connection with a single sendrecv audio transceiver, plus one
//! sendrecv H.264 video line per [`VideoRole`] in [`MediaOptions::video`] (a screen share today;
//! the camera through the same [`VideoSender`] later). ICE is
//! not trickled: the NGC service carries one SDP blob per direction, so [`MediaSession::create_offer`]
//! and [`MediaSession::accept_offer`] wait for candidate gathering to finish before they return
//! the SDP. Every SDP crosses [`sdp`]'s rewrites on the way out and in, so the strings this module
//! takes and returns are in Teams' dialect, ready for (and straight from) an [`crate::SdpBlob`].
//!
//! Keying is DTLS-SRTP only, as the Teams web client (a browser) does it; webrtc-rs has no
//! SDES. Audio is Opus 48 kHz/2 at payload type 111 with `minptime=10;useinbandfec=1`, as the
//! web client offers it (teams-lite `NATIVE-CALLING.md` §2.5); an offer naming Opus under
//! another payload type (a desktop client's 102) is answered with that one. G.711 (PCMU 0, PCMA 8)
//! and telephone-event follow Opus in our offer for the endpoints that take nothing else (Teams
//! voicemail); Opus is taken whenever the other side has it ([`codec`]). Encoding and decoding
//! belong to [`crate::audio`]; this module moves [`OpusPacket`]s, and transcodes them at its edge
//! when G.711 was negotiated.
//!
//! With [`MediaOptions::data_channel`] the session also opens the meeting's SCTP data channel
//! (Teams' `x-data` line, [`crate::captions::DATA_CHANNEL_LABEL`]) and hands every message on it
//! to [`MediaEvents::data`], still in Teams' framing ([`crate::captions::Depacketizer`]).

pub mod codec;
pub mod dtmf;
pub mod feedback;
pub mod inbound_probe;
mod local_addrs;
pub mod sdp;
pub mod source_request;
pub mod stats;
pub mod wire_log;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use bytes::Bytes;
use rtc::ice::mdns::MulticastDnsMode;
use rtc::interceptor::{Registry, Slot};
use rtc::media::Sample;
use rtc::media_stream::MediaStreamTrack;
use rtc::peer_connection::configuration::RTCOfferOptions;
use rtc::peer_connection::configuration::interceptor_registry::register_default_interceptors;
use rtc::peer_connection::configuration::media_engine::MIME_TYPE_H264;
use rtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication;
use rtc::rtp;
use rtc::rtp::extension::audio_level_extension::AudioLevelExtension;
use rtc::rtp_transceiver::rtp_sender::{
    RTCPFeedback, RTCRtpCodec, RTCRtpCodecParameters, RTCRtpCodingParameters,
    RTCRtpEncodingParameters, RTCRtpHeaderExtensionCapability, RtpCodecKind,
};
use rtc::rtp_transceiver::{RTCRtpTransceiverDirection, RTCRtpTransceiverInit};
use rtc::sdp::extmap::AUDIO_LEVEL_URI;
use tokio::sync::{mpsc, watch};
use webrtc::data_channel::{DataChannel, DataChannelEvent, RTCDataChannelInit};
use webrtc::media_stream::track_local::TrackLocal;
use webrtc::media_stream::track_local::static_rtp::TrackLocalStaticRTP;
use webrtc::media_stream::track_local::static_sample::TrackLocalStaticSample;
use webrtc::media_stream::track_remote::{TrackRemote, TrackRemoteEvent};
use webrtc::peer_connection::{
    MediaEngine, PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler,
    RTCConfigurationBuilder, RTCIceConnectionState, RTCIceGatheringState, RTCIceServer,
    RTCIceTransportPolicy, RTCPeerConnectionState, RTCSessionDescription, SettingEngineBuilder,
};
use webrtc::rtp_transceiver::{RtpSender, RtpTransceiver};

use self::codec::{
    AudioCodec, AudioFormat, FromG711, LevelMeter, RtpClock, ToG711, incoming_codec,
};
use crate::audio::{MAX_CONCEALED_PACKETS, Released, Reorder};
use crate::video::receive::{KeyframeRequest, VideoPacket};
use crate::video::send::{KeyframeReason, SenderRequest};
use crate::video::{VideoRole, h264};
use crate::{Error, IceServer, OpusPacket, Result};

pub use self::codec::OPUS_PAYLOAD_TYPE;
/// Our audio track's id, by which its line is found among the transceivers.
const AUDIO_TRACK_ID: &str = "ironteams-audio";
/// How long an offer or answer waits for ICE gathering (a TURN allocation that never answers must
/// not hold up a ringing call); after it, the candidates gathered so far go out.
const GATHER_TIMEOUT: Duration = Duration::from_secs(10);
/// Incoming packets buffered for the audio module: 5 s of 20 ms frames.
const AUDIO_QUEUE: usize = 250;
/// Incoming data-channel messages buffered for the call.
const DATA_QUEUE: usize = 256;
/// Incoming video packets waiting for the decoder: about a second of 640x360.
const VIDEO_QUEUE: usize = 512;
/// Incoming keypad keys nobody read yet.
const DTMF_QUEUE: usize = 64;
/// How often at most a remote video track is asked for a keyframe (PLI) while its decoder wants
/// one.
const KEYFRAME_ASK: Duration = Duration::from_secs(2);
/// After a negotiation placed our video lines, a second keyframe this much later: the first may
/// go out before webrtc-rs bound the line's track.
const NEGOTIATED_KEYFRAME_AGAIN: Duration = Duration::from_secs(1);

/// Where the peer binds its UDP sockets, and which candidates it may use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaOptions {
    /// Local UDP addresses; a wildcard (`0.0.0.0:0`, `[::]:0`) means one socket per interface,
    /// loopback and link-local excluded. Tests bind `127.0.0.1:0`.
    pub udp_addrs: Vec<String>,
    /// Gather and use relayed (TURN) candidates only (ICE transport policy `relay`), to prove
    /// the relay path. Building the session fails when no TURN server is given.
    pub relay_only: bool,
    /// The video lines the session offers and answers, one per role, each sendrecv H.264. Empty
    /// (the default) is the audio-only session that was verified live.
    pub video: Vec<VideoRole>,
    /// Open the data channel `main-channel` (ordered, announced in-band, as rusty-teams opens
    /// it) and answer the `x-data` line with it, for a meeting's live captions. Off (the default)
    /// the `x-data` line is declined.
    pub data_channel: bool,
    /// Answer a native Teams client's 1:1 data line (`data_2`, [`sdp::native_data_offer`]) with
    /// SCTP instead of declining it, and log every data channel it opens and every message on
    /// it (nothing is handed on). An experiment: a native caller's share never sent in a
    /// peer-to-peer call, and it asks for this line each time. Off (the default) it is declined.
    pub native_data: bool,
    /// Receive-only `main-video` lines after the video lines: a meeting's gallery, one
    /// participant's camera each once subscribed (`applyChannelParameters`). 0 (the default):
    /// none. Only for our own offer (a meeting join); UNVERIFIED live.
    pub receive_slots: usize,
    /// Where the sharing line goes among the receive slots (only with [`Self::receive_slots`]).
    pub layout: VideoLayout,
}

/// The order of a meeting join's video lines, which fixes their mids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VideoLayout {
    /// The web client's: the camera (mid 1), the gallery (2-10), the sharing line (11), as its
    /// join and mautrix-teams' openapi (`TeamsSdp`, mid 11 before a renegotiation) show.
    #[default]
    WebClient,
    /// The camera, the sharing line, then the gallery: IronTeams's first join layout (refused live
    /// 2026-11-20 with the join that declared no video), kept to try against the other.
    SharingSecond,
}

impl Default for MediaOptions {
    fn default() -> Self {
        Self {
            udp_addrs: default_udp_addrs(),
            relay_only: false,
            video: Vec::new(),
            data_channel: false,
            native_data: false,
            receive_slots: 0,
            layout: VideoLayout::default(),
        }
    }
}

/// Every real IPv4 interface (not Docker's or a VM's bridges, see `local_addrs.rs`), and every IPv6
/// one when the system has an IPv6 route out. On IPv4 only,
/// a network that gives IPv6 alone (or a peer reachable over IPv6 alone) had no host candidate
/// and no use for an IPv6 relay (calls audit 2026-12-16, edge #9). Not bound where there is no
/// IPv6 route: webrtc-rs would bind the wildcard itself and offer `::` as a candidate.
pub fn default_udp_addrs() -> Vec<String> {
    let mut addrs = vec!["0.0.0.0:0".to_owned()];
    if has_ipv6_route() {
        addrs.push("[::]:0".to_owned());
    }
    addrs
}

/// Whether the system routes to a global IPv6 address (2000::1; a UDP connect sends nothing).
fn has_ipv6_route() -> bool {
    let global = std::net::Ipv6Addr::new(0x2000, 0, 0, 0, 0, 0, 0, 1);
    std::net::UdpSocket::bind((std::net::Ipv6Addr::UNSPECIFIED, 0))
        .and_then(|s| {
            s.connect((global, 9))?;
            s.local_addr()
        })
        .is_ok_and(|local| !local.ip().is_unspecified())
}

/// The peer connection's state, as RTCPeerConnection names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaState {
    New,
    Connecting,
    Connected,
    Disconnected,
    Failed,
    Closed,
}

/// What a session reports: its state changes and the Opus packets the other side sends.
pub struct MediaEvents {
    pub state: mpsc::UnboundedReceiver<MediaState>,
    /// The payload of each incoming Opus RTP packet, in arrival order (incoming G.711 arrives
    /// here as Opus, see [`codec`]). Packets are dropped, not queued without bound, when the
    /// reader falls behind.
    pub audio: mpsc::Receiver<OpusPacket>,
    /// Who is heard right now: the CSRCs of the latest audio packet (the meeting mixer names each
    /// speaker's `sourceId`), or its SSRC when it names none (one sender). Updated on change only.
    pub speakers: watch::Receiver<Vec<u32>>,
    /// Each message on the data channel (any channel the media server opens, and our own
    /// `main-channel`), as sent: Teams' framing, not yet joined. Dropped when the reader falls
    /// behind. Never yields without [`MediaOptions::data_channel`].
    pub data: mpsc::Receiver<Vec<u8>>,
    /// Every RTP packet of the other side's video tracks (see [`crate::video::receive`]).
    /// Dropped, not queued without bound, when nobody reads them.
    pub video: mpsc::Receiver<VideoPacket>,
    /// Each keypad key the other side sent as a telephone-event ([`dtmf`]), once it ended.
    /// Dropped when nobody reads them.
    pub dtmf: mpsc::Receiver<dtmf::DtmfKey>,
}

/// One call's media peer.
pub struct MediaSession {
    pc: Arc<dyn PeerConnection>,
    /// The loopback shim to the relay over TLS that the ICE servers name, kept as long as the
    /// session ([`Self::with_relay`]): dropping it ends the session's allocations.
    turn_shim: Option<crate::relay::tls::TlsShim>,
    sender: AudioSender,
    video: Vec<VideoSender>,
    /// The receive-only gallery lines ([`MediaOptions::receive_slots`]).
    slots: Vec<Arc<dyn RtpTransceiver>>,
    gathered: watch::Receiver<bool>,
    state: Arc<StateTx>,
    /// Whether the session has the data channel (and answers the `x-data` line with it).
    data: bool,
    /// [`MediaOptions::native_data`].
    native_data: bool,
    /// The data channel, for sending (remote control input, UNVERIFIED).
    data_channel: Option<Arc<dyn DataChannel>>,
    /// The Teams SDP that last settled the session (our answer, or the answer to our offer):
    /// the m-lines a re-offer keeps ([`sdp::to_teams_reoffer`]).
    negotiated: Mutex<Option<String>>,
    /// The other side's offer this session answered as the call was accepted, and our answer as
    /// it went out ([`Self::set_answered`]): logged when the caller refuses that answer.
    answered: Mutex<Option<(String, String)>>,
    /// Our latest offer as it went out, logged with the answer to it.
    offered: Mutex<Option<String>>,
    /// Negotiations so far (offer and answer applied, either way), for the log.
    negotiations: AtomicU64,
    /// The audio formats that negotiation settled on.
    formats: Formats,
    /// The payload types of the video and data lines ([`sdp::non_audio_payload_types`]).
    not_audio: NotAudio,
    /// Our audio line's sender, and the codec its track states (see [`Self::set_formats`]).
    audio_rtp_sender: Arc<dyn RtpSender>,
    audio_track_codec: Mutex<AudioCodec>,
    /// The RTCP video source requests going out, by mid: the line asked for, and the task that
    /// sends the request's copies ([`Self::request_video_sources`]).
    source_requests: Mutex<HashMap<String, (sdp::RequestedLine, tokio::task::JoinHandle<()>)>>,
    /// The next source request's id.
    source_request_id: AtomicU16,
}

/// The negotiated audio formats ([`sdp::audio_formats`] of the SDP in force), shared by the
/// session, its [`AudioSender`] and the tasks reading the other side's audio. Empty until the
/// first negotiation.
type Formats = Arc<Mutex<Vec<AudioFormat>>>;

/// The payload types of the SDP in force that are no audio, shared with the tasks reading the
/// other side's audio: a packet of one of them that reaches the audio track is dropped.
type NotAudio = Arc<Mutex<Vec<u8>>>;

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Sends whole messages on the session's data channel. Cheap to clone.
#[derive(Clone)]
pub struct DataSender {
    channel: Arc<dyn DataChannel>,
}

impl DataSender {
    /// Queues one message; it does not wait for the peer.
    pub async fn send(&self, message: &[u8]) -> Result<()> {
        self.channel
            .send(bytes::BytesMut::from(message))
            .await
            .map_err(media_err("data channel send"))
    }
}

/// Sends our Opus packets, one 20 ms frame each, in the negotiated codec. Cheap to clone into
/// the audio task.
#[derive(Clone)]
pub struct AudioSender {
    track: Arc<TrackLocalStaticRTP>,
    ssrc: u32,
    formats: Formats,
    outgoing: Arc<Mutex<Outgoing>>,
    /// The audio line's sender, whose negotiated parameters say whether the audio level may go
    /// out; `None` in tests, which send no level.
    rtp_sender: Option<Arc<dyn RtpSender>>,
    /// The telephone-event format negotiated, for the keypad's tones ([`Self::send_dtmf`]).
    dtmf: dtmf::Negotiated,
}

/// Our outgoing audio stream: its RTP clock, the Opus-to-G.711 transcoder once G.711 is
/// negotiated, the meter of each packet's audio level, whether the next packet starts a
/// talkspurt, and how many sends in a row have failed.
struct Outgoing {
    clock: RtpClock,
    g711: Option<ToG711>,
    meter: Option<LevelMeter>,
    talkspurt: bool,
    failed: u64,
    /// Keypad tones waiting or going out in place of the voice ([`dtmf::DtmfSender`]).
    keys: dtmf::DtmfSender,
}

/// Sends encoded video (Annex-B H.264 access units) on the session's line for one [`VideoRole`].
/// Cheap to clone into a capture task. Frames written before the line is negotiated go nowhere.
#[derive(Clone)]
pub struct VideoSender {
    role: VideoRole,
    track: Arc<TrackLocalStaticSample>,
    rtp_sender: Arc<dyn RtpSender>,
    ssrc: u32,
    /// Where the feedback about this line goes ([`Self::feedback`]).
    routes: feedback::Routes,
    /// The line's `x-source-streamid` in the other side's SDP, once a negotiation named it (0:
    /// not known): what the media controller's sender controls name it by.
    source_id: Arc<AtomicU64>,
}

fn h264_codec(profile_level_id: &str) -> RTCRtpCodec {
    let fb = |typ: &str, parameter: &str| RTCPFeedback {
        typ: typ.to_owned(),
        parameter: parameter.to_owned(),
    };
    RTCRtpCodec {
        mime_type: MIME_TYPE_H264.to_owned(),
        clock_rate: 90_000,
        channels: 0,
        sdp_fmtp_line: h264::fmtp(profile_level_id),
        rtcp_feedback: vec![fb("nack", ""), fb("nack", "pli"), fb("ccm", "fir")],
    }
}

fn media_err(context: &str) -> impl FnOnce(webrtc::error::Error) -> Error + '_ {
    move |e| Error::Media(format!("{context}: {e}"))
}

impl MediaSession {
    /// A peer using `ice_servers` (TURN from `trap/tokens`), bound on every interface.
    pub async fn new(ice_servers: Vec<IceServer>) -> Result<(Self, MediaEvents)> {
        Self::with_options(ice_servers, MediaOptions::default()).await
    }

    /// [`Self::with_options`] on the relay [`crate::relay::resolve`] found. Over TLS the session
    /// keeps the relay's shim until it is dropped, so the relay lasts as long as the call.
    pub async fn with_relay(
        relay: crate::relay::Relay,
        options: MediaOptions,
    ) -> Result<(Self, MediaEvents)> {
        let (ice_servers, shim) = relay.into_parts();
        let (mut session, events) = Self::with_options(ice_servers, options).await?;
        session.turn_shim = shim;
        Ok((session, events))
    }

    pub async fn with_options(
        ice_servers: Vec<IceServer>,
        options: MediaOptions,
    ) -> Result<(Self, MediaEvents)> {
        let mut media_engine = MediaEngine::default();
        for audio_codec in codec::offered() {
            media_engine
                .register_codec(audio_codec, RtpCodecKind::Audio)
                .map_err(media_err("register audio codec"))?;
        }
        // RFC 6464 audio levels on the audio line, as the web client offers them: what a media
        // server can read who speaks from ([`AudioSender::send`] writes each packet's level).
        media_engine
            .register_header_extension(
                RTCRtpHeaderExtensionCapability {
                    uri: AUDIO_LEVEL_URI.to_owned(),
                },
                RtpCodecKind::Audio,
                None,
            )
            .map_err(media_err("register audio level"))?;
        if !options.video.is_empty() || options.receive_slots > 0 {
            for (payload_type, profile) in h264::PAYLOADS {
                media_engine
                    .register_codec(
                        RTCRtpCodecParameters {
                            rtp_codec: h264_codec(profile),
                            payload_type,
                        },
                        RtpCodecKind::Video,
                    )
                    .map_err(media_err("register H.264"))?;
            }
        }
        // The round trip the other side's receiver reports give, for the session's stats.
        let rtt: stats::RoundTrip = Arc::new(AtomicU32::new(0));
        let routes = feedback::Routes::default();
        let registry = register_default_interceptors(Registry::new(), &mut media_engine)
            .map_err(media_err("interceptors"))?
            // Logs each inbound SSRC's first packet, and the ones no line declared (dropped).
            .with(
                Slot::Custom(inbound_probe::SLOT),
                inbound_probe::InboundProbe::with_round_trip(Arc::clone(&rtt)),
            )
            // The other side's PLI, FIR, REMB and loss about our video, to its encoder.
            .with(
                Slot::Custom(feedback::SLOT),
                feedback::SenderFeedback::new(routes.clone()),
            );
        let configuration = RTCConfigurationBuilder::new()
            .with_ice_servers(ice_servers.into_iter().map(ice_server).collect())
            .with_ice_transport_policy(if options.relay_only {
                RTCIceTransportPolicy::Relay
            } else {
                RTCIceTransportPolicy::All
            })
            .build();
        let settings = SettingEngineBuilder::new()
            // Teams cannot resolve `.local` names, and reads a fingerprint per section.
            .with_multicast_dns_mode(MulticastDnsMode::Disabled)
            .with_sdp_media_level_fingerprints(true)
            .build();

        let (state_tx, state_rx) = mpsc::unbounded_channel();
        let state = Arc::new(StateTx {
            tx: state_tx,
            closed: AtomicBool::new(false),
        });
        let (audio_tx, audio_rx) = mpsc::channel(AUDIO_QUEUE);
        let (gathered_tx, gathered) = watch::channel(false);
        let (speakers_tx, speakers_rx) = watch::channel(Vec::new());
        let (data_tx, data_rx) = mpsc::channel(DATA_QUEUE);
        let (video_tx, video_rx) = mpsc::channel(VIDEO_QUEUE);
        let formats = Formats::default();
        let not_audio = NotAudio::default();
        let dtmf_format = dtmf::Negotiated::default();
        let (dtmf_tx, dtmf_rx) = mpsc::channel(DTMF_QUEUE);
        let pc_cell: Arc<OnceLock<Weak<dyn PeerConnection>>> = Arc::new(OnceLock::new());
        // Our audio's SSRC, which also signs the keyframe requests we send.
        let ssrc = rand::random::<u32>();
        let handler = Handler {
            pc: Arc::clone(&pc_cell),
            state: Arc::clone(&state),
            audio: audio_tx,
            video: video_tx,
            gathered: gathered_tx,
            speakers: Arc::new(speakers_tx),
            data: options.data_channel.then(|| data_tx.clone()),
            native_data: options.native_data,
            formats: Arc::clone(&formats),
            not_audio: Arc::clone(&not_audio),
            dtmf_format: Arc::clone(&dtmf_format),
            dtmf: dtmf_tx,
            born: Instant::now(),
            routes: routes.clone(),
            ssrc,
        };
        let pc = PeerConnectionBuilder::new()
            .with_configuration(configuration)
            .with_media_engine(media_engine)
            .with_setting_engine(settings)
            .with_interceptor_registry(registry)
            .with_handler(Arc::new(handler))
            .with_udp_addrs(
                options
                    .udp_addrs
                    .into_iter()
                    .map(local_addrs::Bind)
                    .collect(),
            )
            .build()
            .await
            .map_err(media_err("build peer connection"))?;
        let pc: Arc<dyn PeerConnection> = Arc::new(pc);
        let _ = pc_cell.set(Arc::downgrade(&pc));
        // The session's stats, every few seconds while it lives (logged, and for the window).
        let closed = Arc::downgrade(&state);
        let codec_formats = Arc::clone(&formats);
        tokio::spawn(stats::monitor(
            Arc::downgrade(&pc),
            move || {
                closed
                    .upgrade()
                    .is_none_or(|s| s.closed.load(Ordering::SeqCst))
            },
            rtt,
            move || {
                AudioFormat::preferred(&lock(&codec_formats))
                    .map(|f| format!("{:?} {}", f.codec, f.payload_type))
            },
        ));

        let track = audio_track(ssrc, AudioCodec::Opus);
        let audio_rtp_sender = pc
            .add_track(Arc::clone(&track) as Arc<dyn TrackLocal>)
            .await
            .map_err(media_err("add audio track"))?;
        // `add_track` gives the line its track's one codec, Opus; offer G.711 and DTMF after it.
        for t in pc.get_transceivers().await {
            let Ok(Some(s)) = t.sender().await else {
                continue;
            };
            if s.track().track_id().await == AUDIO_TRACK_ID {
                t.set_codec_preferences(codec::offered())
                    .await
                    .map_err(media_err("audio codecs"))?;
            }
        }
        let sender = AudioSender::new(
            track,
            ssrc,
            Arc::clone(&formats),
            Some(Arc::clone(&audio_rtp_sender)),
            dtmf_format,
        );
        // The web client's join puts the sharing line after the gallery (see `VideoLayout`).
        let sharing_last = options.receive_slots > 0 && options.layout == VideoLayout::WebClient;
        let after_slots = |role: VideoRole| sharing_last && role == VideoRole::ApplicationSharing;
        let mut video = Vec::new();
        for role in options.video.iter().copied() {
            if !after_slots(role) {
                video.push(VideoSender::add_to(&pc, role, &routes).await?);
            }
        }
        let mut data_channel = None;
        if options.data_channel {
            let channel = pc
                .create_data_channel(
                    crate::captions::DATA_CHANNEL_LABEL,
                    Some(RTCDataChannelInit::default()),
                )
                .await
                .map_err(media_err("data channel"))?;
            data_channel = Some(Arc::clone(&channel));
            tokio::spawn(read_data_channel(channel, data_tx));
        }
        let mut slots = Vec::new();
        for _ in 0..options.receive_slots {
            let init = RTCRtpTransceiverInit {
                direction: RTCRtpTransceiverDirection::Recvonly,
                ..Default::default()
            };
            slots.push(
                pc.add_transceiver_from_kind(RtpCodecKind::Video, Some(init))
                    .await
                    .map_err(media_err("add receive slot"))?,
            );
        }
        for role in options.video.iter().copied() {
            if after_slots(role) {
                video.push(VideoSender::add_after_slots(&pc, role, &routes).await?);
            }
        }
        Ok((
            Self {
                pc,
                turn_shim: None,
                sender,
                video,
                slots,
                gathered,
                state,
                data: options.data_channel,
                native_data: options.native_data,
                data_channel,
                negotiated: Mutex::new(None),
                answered: Mutex::new(None),
                offered: Mutex::new(None),
                negotiations: AtomicU64::new(0),
                formats,
                not_audio,
                audio_rtp_sender,
                audio_track_codec: Mutex::new(AudioCodec::Opus),
                source_requests: Mutex::new(HashMap::new()),
                source_request_id: AtomicU16::new(rand::random()),
            },
            MediaEvents {
                state: state_rx,
                audio: audio_rx,
                speakers: speakers_rx,
                data: data_rx,
                video: video_rx,
                dtmf: dtmf_rx,
            },
        ))
    }

    /// Our offer (for an outgoing call or a meeting join), with every candidate in it. Once the
    /// session is negotiated it is a re-offer (hold, camera, share) with the negotiated m-lines.
    pub async fn create_offer(&self) -> Result<String> {
        let offer = self
            .pc
            .create_offer(None)
            .await
            .map_err(media_err("create offer"))?;
        let local = self.set_local(offer).await?;
        let offer = match self.negotiated() {
            Some(negotiated) => sdp::to_teams_reoffer(&local, &negotiated),
            None => sdp::to_teams_offer(&local),
        };
        *lock(&self.offered) = Some(offer.clone());
        Ok(offer)
    }

    /// Our re-offer that restarts ICE on this session (new ufrag and password, the candidates
    /// gathered again; the DTLS session and the m-lines stay), for a call whose media went away
    /// while signalling still works. The other side's answer goes to [`Self::set_answer`] as any
    /// re-offer's does. Unlike [`Self::create_offer`] it waits for the gathering this offer starts,
    /// not the first one's, so a new relay or server reflexive address is in it.
    pub async fn create_ice_restart_offer(&self) -> Result<String> {
        let offer = self
            .pc
            .create_offer(Some(RTCOfferOptions { ice_restart: true }))
            .await
            .map_err(media_err("create ice restart offer"))?;
        // Every gathering ends with `Complete` (the handler sends it again each time): wait for
        // the next one.
        let mut gathered = self.gathered.clone();
        gathered.mark_unchanged();
        self.pc
            .set_local_description(offer)
            .await
            .map_err(media_err("set local description"))?;
        if tokio::time::timeout(GATHER_TIMEOUT, gathered.changed())
            .await
            .is_err()
        {
            tracing::warn!(
                "ICE gathering after a restart still running after {GATHER_TIMEOUT:?}; sending what we have"
            );
        }
        let local = self
            .pc
            .local_description()
            .await
            .map(|d| d.sdp)
            .ok_or_else(|| Error::Media("no local description".into()))?;
        let offer = match self.negotiated() {
            Some(negotiated) => sdp::to_teams_reoffer(&local, &negotiated),
            None => sdp::to_teams_offer(&local),
        };
        *lock(&self.offered) = Some(offer.clone());
        Ok(offer)
    }

    /// Notes that the offer in flight went on the wire as `wire`: the application rewrote the
    /// directions of [`Self::create_offer`]'s offer (hold, camera and share lines), and the
    /// negotiation's log says what the other side was sent, not the session's own offer.
    /// Nothing is noted when no offer is in flight.
    pub fn note_offer_sent(&self, wire: &str) {
        if let Some(offered) = lock(&self.offered).as_mut() {
            *offered = wire.to_owned();
        }
    }

    /// The offer in flight, as [`Self::create_offer`] made it or [`Self::note_offer_sent`] says it
    /// was sent; `None` once answered or when none was made.
    pub fn offer_in_flight(&self) -> Option<String> {
        lock(&self.offered).clone()
    }

    /// Logs a negotiation that just settled ([`sdp::log_negotiation`]).
    fn log_negotiation(&self, what: &str, offer: &str, answer: &str) {
        let n = self.negotiations.fetch_add(1, Ordering::Relaxed) + 1;
        sdp::log_negotiation(what, n, offer, answer);
    }

    /// Withdraws our offer when the other side refused it (`call/rejection` to a re-offer): the
    /// session is back as the last negotiation left it, and can answer the other side's offer.
    /// Nothing to do when no offer of ours is pending.
    pub async fn rollback_offer(&self) -> Result<()> {
        if self.pc.pending_local_description().await.is_none() {
            return Ok(());
        }
        let rollback = RTCSessionDescription::rollback(None).map_err(media_err("rollback"))?;
        self.pc
            .set_local_description(rollback)
            .await
            .map_err(media_err("roll back offer"))
    }

    fn negotiated(&self) -> Option<String> {
        self.negotiated.lock().ok()?.clone()
    }

    fn set_negotiated(&self, sdp: &str) {
        if let Ok(mut n) = self.negotiated.lock() {
            *n = Some(sdp.to_owned());
        }
    }

    /// Keeps the caller's `offer` and our `answer` to it as it went on the wire (after the 1:1
    /// direction rewrite), for [`Self::answered`].
    pub fn set_answered(&self, offer: &str, answer: &str) {
        if let Ok(mut a) = self.answered.lock() {
            *a = Some((offer.to_owned(), answer.to_owned()));
        }
    }

    /// What [`Self::set_answered`] kept: `(offer, answer)`. A native caller that refuses our
    /// answer ends the call with 406/4122 `FinalAnswerError`; the two SDPs are what says why.
    pub fn answered(&self) -> Option<(String, String)> {
        self.answered.lock().ok()?.clone()
    }

    /// Takes the audio formats of `sdp`, the answer now in force. One that names none we speak
    /// (a declined audio line) leaves the ones before it.
    async fn set_formats(&self, sdp: &str) {
        let formats = sdp::audio_formats(sdp);
        let Some(chosen) = AudioFormat::preferred(&formats) else {
            return;
        };
        tracing::info!(codec = ?chosen.codec, payload_type = chosen.payload_type, "audio codec");
        *lock(&self.formats) = formats;
        *lock(&self.not_audio) = sdp::non_audio_payload_types(sdp);
        let keypad = dtmf::negotiated(sdp);
        tracing::info!(payload_type = ?keypad.map(|f| f.payload_type), "telephone-event");
        *lock(&self.sender.dtmf) = keypad;
        // webrtc-rs binds the sender's RTCP (sender reports) to the negotiated codec that matches
        // the codec its track states: with G.711 alone, an Opus track would get none. Only the
        // track's description changes (before the transport starts, on a first negotiation);
        // our packets keep going out through the same track.
        let stated = std::mem::replace(&mut *lock(&self.audio_track_codec), chosen.codec);
        if stated != chosen.codec {
            let track = audio_track(self.sender.ssrc, chosen.codec) as Arc<dyn TrackLocal>;
            if let Err(e) = self.audio_rtp_sender.replace_track(track).await {
                tracing::warn!(%e, "audio track codec not updated");
            }
        }
    }

    /// The format our audio goes out in ([`AudioFormat::preferred`]), once negotiated.
    pub fn audio_format(&self) -> Option<AudioFormat> {
        AudioFormat::preferred(&lock(&self.formats))
    }

    /// The video roles this session has lines for.
    pub fn video_roles(&self) -> Vec<VideoRole> {
        self.video.iter().map(|v| v.role).collect()
    }

    /// The roles of every video line webrtc-rs is given: [`Self::video_roles`], then one
    /// `main-video` per receive slot.
    fn kept_roles(&self) -> Vec<VideoRole> {
        let mut roles = self.video_roles();
        roles.extend(std::iter::repeat_n(VideoRole::MainVideo, self.slots.len()));
        roles
    }

    /// The negotiated mids of the receive-only gallery lines, in order (a slot not placed by an
    /// offer or answer yet is left out).
    pub async fn slot_mids(&self) -> Vec<String> {
        let mut mids = Vec::new();
        for t in &self.slots {
            if let Ok(Some(mid)) = t.mid().await {
                mids.push(mid);
            }
        }
        mids
    }

    /// Takes the other side's answer to [`Self::create_offer`].
    pub async fn set_answer(&self, answer: &str) -> Result<()> {
        let roles = self.kept_roles();
        // A native peer's data line we took ([`Self::accept_offer`]) is in our re-offer, and its
        // answer must keep it.
        let data = self.data
            || (self.native_data
                && lock(&self.offered)
                    .as_deref()
                    .is_some_and(sdp::has_live_data_line));
        let desc =
            RTCSessionDescription::answer(sdp::from_teams_with_data(answer, &roles, false, data)?)
                .map_err(media_err("parse answer"))?;
        self.pc
            .set_remote_description(desc)
            .await
            .map_err(media_err("set answer"))?;
        self.set_negotiated(answer);
        self.set_formats(answer).await;
        let offer = lock(&self.offered).take().unwrap_or_default();
        self.log_negotiation("they answered our offer", &offer, answer);
        self.video_negotiated(answer).await;
        Ok(())
    }

    /// Whether `offer` starts a new media session rather than renegotiating this one: its audio
    /// section's mid or ICE ufrag differs from the remote description in force. The media
    /// servers do this when a lobby participant is admitted (audio mid 0 -> 1, new credentials
    /// per kind); answer such an offer on a fresh [`MediaSession`]. `false` before anything was
    /// negotiated, and for an offer with no audio section.
    pub async fn offer_restarts(&self, offer: &str) -> bool {
        let Some(current) = self.pc.remote_description().await else {
            return false;
        };
        match (
            sdp::audio_transport(&current.sdp),
            sdp::audio_transport(offer),
        ) {
            (Some(current), Some(offered)) => current != offered,
            _ => false,
        }
    }

    /// Answers the other side's offer (an incoming call or a renegotiation), with every candidate
    /// in the answer. Refuses an offer that [`Self::offer_restarts`] this session, leaving it as
    /// it was: webrtc-rs would answer its new audio mid with a fresh recvonly transceiver that
    /// carries none of our audio.
    pub async fn accept_offer(&self, offer: &str) -> Result<String> {
        if self.offer_restarts(offer).await {
            return Err(Error::Media(
                "offer restarts the media session (audio mid or ICE ufrag changed); answer it on a new MediaSession".into(),
            ));
        }
        let roles = self.kept_roles();
        let native_data = !self.data && self.native_data && sdp::native_data_offer(offer);
        if native_data {
            tracing::info!("native peer's data line answered with SCTP (IRONTEAMS_P2P_DATA)");
        }
        let data = self.data || native_data;
        let desc =
            RTCSessionDescription::offer(sdp::from_teams_with_data(offer, &roles, true, data)?)
                .map_err(media_err("parse offer"))?;
        // webrtc-rs gives an offered line to a receive-only line of ours first: the gallery slots
        // would take the first `main-video` lines and the camera the last. The web client and
        // rusty-teams (libwebrtc) send the camera on the first, so while the offer places the
        // lines the camera (made before the slots) reads as receive-only, and sends again before
        // the answer.
        let camera = self.unplaced_camera(offer).await;
        if let Some(t) = &camera {
            t.set_direction(RTCRtpTransceiverDirection::Recvonly)
                .await
                .map_err(media_err("camera first"))?;
        }
        let placed = self.pc.set_remote_description(desc).await;
        if let Some(t) = &camera {
            t.set_direction(RTCRtpTransceiverDirection::Sendrecv)
                .await
                .map_err(media_err("camera sends"))?;
        }
        placed.map_err(media_err("set offer"))?;
        let answer = self
            .pc
            .create_answer(None)
            .await
            .map_err(media_err("create answer"))?;
        let local = self.set_local(answer).await?;
        let answer = sdp::to_teams_answer_with_data(&local, offer, &roles, data);
        self.set_negotiated(&answer);
        self.set_formats(&answer).await;
        // As webrtc-rs answered: a 1:1 call's lines are rewritten after (`sdp::direct_answer`).
        self.log_negotiation("we answered their offer", offer, &answer);
        self.video_negotiated(offer).await;
        Ok(answer)
    }

    /// A negotiation was applied; `theirs` is the other side's SDP in it. Each of our video lines
    /// it keeps live learns its `x-source-streamid` there, and its encoder (when one runs) sends
    /// a keyframe now and again shortly after: the first keyframe of a share or camera started
    /// before the answer went out before the other side could read it (share audit
    /// 2026-12-16 #1: our 1:1 share stayed black).
    async fn video_negotiated(&self, theirs: &str) {
        let live = self.live_video_mids();
        let ids = sdp::source_stream_ids(theirs);
        for v in &self.video {
            let Some(mid) = self.video_mid(v.role).await else {
                continue;
            };
            if let Some(id) = ids.get(&mid) {
                v.source_id.store(u64::from(*id), Ordering::Relaxed);
            }
            if !live.contains(&mid) {
                continue;
            }
            let ask = SenderRequest::Keyframe(KeyframeReason::Negotiated);
            if v.request(ask) {
                tracing::info!(role = ?v.role, mid = %mid, "keyframe asked after the negotiation");
                let v = v.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(NEGOTIATED_KEYFRAME_AGAIN).await;
                    v.request(ask);
                });
            }
        }
    }

    /// The camera's line while no negotiation has placed it, in a session with gallery slots,
    /// when `offer`'s first `main-video` line is one it could take receive-only (not `recvonly`:
    /// such a line only a sending line of ours can take).
    async fn unplaced_camera(&self, offer: &str) -> Option<Arc<dyn RtpTransceiver>> {
        if self.slots.is_empty()
            || sdp::live_role_direction(offer, VideoRole::MainVideo).is_none_or(|d| d == "recvonly")
        {
            return None;
        }
        for t in self.pc.get_transceivers().await {
            let Ok(Some(sender)) = t.sender().await else {
                continue;
            };
            if sender.track().stream_id().await == VideoRole::MainVideo.label() {
                return matches!(t.mid().await, Ok(None)).then_some(t);
            }
        }
        None
    }

    /// A handle for sending on the data channel, when the session has one.
    pub fn data_sender(&self) -> Option<DataSender> {
        self.data_channel
            .clone()
            .map(|channel| DataSender { channel })
    }

    /// A handle for sending our Opus packets from another task.
    pub fn audio_sender(&self) -> AudioSender {
        self.sender.clone()
    }

    /// The negotiated mid of `role`'s video line (what `UpdateMediaDescriptions` names), once
    /// an offer or answer placed it.
    pub async fn video_mid(&self, role: VideoRole) -> Option<String> {
        for t in self.pc.get_transceivers().await {
            let Ok(Some(sender)) = t.sender().await else {
                continue;
            };
            if sender.track().stream_id().await == role.label() {
                return t.mid().await.ok().flatten();
            }
        }
        None
    }

    /// [`Self::video_mid`] when the line is live in the negotiation in force: an answer that
    /// refused it (port 0, as the media servers answer a line they will not carry) leaves `None`,
    /// and so does a session not negotiated yet. Nothing may be switched on such a line.
    pub async fn live_video_mid(&self, role: VideoRole) -> Option<String> {
        let mid = self.video_mid(role).await?;
        self.live_video_mids().contains(&mid).then_some(mid)
    }

    /// The mids of every video line the negotiation in force carries (port not 0), in order.
    pub fn live_video_mids(&self) -> Vec<String> {
        self.negotiated()
            .map(|sdp| sdp::video_mids(&sdp))
            .unwrap_or_default()
    }

    /// The sender for `role`'s video line, if the session has one.
    pub fn video_sender(&self, role: VideoRole) -> Option<VideoSender> {
        self.video.iter().find(|v| v.role == role).cloned()
    }

    /// Asks a native Teams peer for the video of each line of its 1:1 `offer` it sends on and our
    /// `answer` (as it went on the wire) receives on ([`sdp::source_request_lines`]), with an
    /// RTCP video source request ([`source_request`]) on [`source_request::SCHEDULE`]: a native
    /// sender sends a line's video only once asked, and in a call no media server routes nobody
    /// else asks (live 2026-12-15). A line asked for before is not asked again while it stays
    /// the same; a new share or camera (a new line, SSRC or payload type) gets a new request,
    /// and a line that stops sending or receiving has its request stopped. Nothing for a browser's
    /// or a media server's offer.
    pub fn request_video_sources(&self, offer: &str, answer: &str) {
        let wanted = sdp::source_request_lines(offer, answer);
        let mut running = lock(&self.source_requests);
        running.retain(|_, (line, task)| {
            let keep = wanted.contains(line);
            if !keep {
                task.abort();
            }
            keep
        });
        if wanted.iter().any(|l| !running.contains_key(&l.mid)) {
            // Both SDPs whole (secrets and addresses left out) for each new request: a native
            // peer's share never came in a peer-to-peer call (12-09 to 12-16), and the summary
            // lines leave out the attributes it may hang on.
            tracing::info!(
                offer = ?sdp::redacted(offer),
                answer = ?sdp::redacted(answer),
                "video asked of a native peer: the negotiation in full"
            );
        }
        for line in wanted {
            if running.contains_key(&line.mid) {
                continue;
            }
            // From our line's sender when we have one for the role, else from our audio's; the
            // packet goes out on the bundle either way (through the audio track, whose line
            // always sends).
            let sender_ssrc = self
                .video
                .iter()
                .find(|v| v.role == line.role)
                .map_or(self.sender.ssrc, |v| v.ssrc);
            let request = source_request::VideoSourceRequest {
                sender_ssrc,
                media_ssrc: line.ssrc,
                msi: source_request::SOURCE_ANY,
                request_id: self.source_request_id.fetch_add(1, Ordering::Relaxed),
                keyframe: true,
                role: line.role,
                payload_type: line.payload_type,
            };
            let track = Arc::clone(&self.sender.track);
            let mid = line.mid.clone();
            let task = tokio::spawn(async move {
                let start = tokio::time::Instant::now();
                for (n, at) in source_request::SCHEDULE.iter().enumerate() {
                    tokio::time::sleep_until(start + *at).await;
                    let sent = track.write_rtcp(vec![Box::new(request.packet())]).await;
                    match sent {
                        Ok(()) => tracing::info!(
                            mid = %mid,
                            ssrc = request.media_ssrc,
                            request_id = request.request_id,
                            attempt = n + 1,
                            "video source request sent"
                        ),
                        Err(e) => tracing::warn!(
                            mid = %mid,
                            request_id = request.request_id,
                            %e,
                            "video source request not sent"
                        ),
                    }
                }
            });
            running.insert(line.mid.clone(), (line, task));
        }
    }

    /// Queues keypad tones; see [`AudioSender::send_dtmf`].
    pub fn send_dtmf(&self, keys: &str) -> Result<()> {
        self.sender.send_dtmf(keys)
    }

    /// Sends one 20 ms Opus packet; see [`AudioSender::send`].
    pub async fn send_audio(&self, packet: OpusPacket) -> Result<()> {
        self.sender.send(packet).await
    }

    /// Ends the session: ICE, DTLS and the sockets are released and the state goes `Closed`.
    pub async fn close(&self) -> Result<()> {
        for (_, task) in lock(&self.source_requests).values() {
            task.abort();
        }
        self.pc.close().await.map_err(media_err("close"))?;
        // webrtc-rs does not report its own close to the handler.
        self.state.send(MediaState::Closed);
        Ok(())
    }

    async fn set_local(&self, desc: RTCSessionDescription) -> Result<String> {
        self.pc
            .set_local_description(desc)
            .await
            .map_err(media_err("set local description"))?;
        let mut gathered = self.gathered.clone();
        if tokio::time::timeout(GATHER_TIMEOUT, gathered.wait_for(|done| *done))
            .await
            .is_err()
        {
            tracing::warn!(
                "ICE gathering still running after {GATHER_TIMEOUT:?}; sending what we have"
            );
        }
        self.pc
            .local_description()
            .await
            .map(|d| d.sdp)
            .ok_or_else(|| Error::Media("no local description".into()))
    }
}

/// Our audio track (stream `ironteams-<ssrc>`, track [`AUDIO_TRACK_ID`], label `main-audio`)
/// stating `codec`. RTP, not samples: a sample track's packetizer counts time at its codec's
/// clock, and the codec is only known once negotiated (`AudioSender::packetize`).
fn audio_track(ssrc: u32, codec: AudioCodec) -> Arc<TrackLocalStaticRTP> {
    Arc::new(TrackLocalStaticRTP::new(MediaStreamTrack::new(
        format!("ironteams-{ssrc:08x}"),
        AUDIO_TRACK_ID.to_owned(),
        "main-audio".to_owned(),
        RtpCodecKind::Audio,
        vec![RTCRtpEncodingParameters {
            rtp_coding_parameters: RTCRtpCodingParameters {
                ssrc: Some(ssrc),
                ..Default::default()
            },
            codec: codec.rtp_codec(),
            ..Default::default()
        }],
    )))
}

/// Writes `level` into `rtp` under the id the line negotiated for the audio-level extension
/// (`negotiated`: each extension's URI and id), and nothing when the line did not negotiate it.
/// The id comes from the negotiation, not from the track: webrtc-rs binds a track before the
/// answer and keeps every registered extension, while its sender drops each packet with an
/// extension id the answer did not take.
fn write_level<'a>(
    rtp: &mut rtp::Packet,
    negotiated: impl IntoIterator<Item = (&'a str, u16)>,
    level: AudioLevelExtension,
) {
    let Some(id) = negotiated
        .into_iter()
        .find_map(|(uri, id)| (uri == AUDIO_LEVEL_URI).then_some(id))
    else {
        return;
    };
    let Ok(id) = u8::try_from(id) else {
        return;
    };
    let header = &mut rtp.header;
    if !header.extension {
        header.extension = true;
        header.extension_profile = if (1..=14).contains(&id) {
            rtp::header::EXTENSION_PROFILE_ONE_BYTE
        } else {
            rtp::header::EXTENSION_PROFILE_TWO_BYTE
        };
    }
    // RFC 6464: the voice flag in the top bit, the level (-dBov, 0..=127) below it.
    let byte = (u8::from(level.voice) << 7) | level.level.min(127);
    if header.set_extension(id, Bytes::from(vec![byte])).is_err() && header.extensions.is_empty() {
        header.extension = false;
        header.extension_profile = 0;
    }
}

/// The format our audio goes out in: the preferred one ([`AudioFormat::preferred`]) among the
/// negotiated `formats` whose payload type the line's sender `accepted` (its negotiated codecs),
/// or among all of them when there is no sender to ask. webrtc-rs's sender drops each packet of
/// a payload type its line did not negotiate and only logs it ("Failed to send RTP"), the way it
/// dropped every packet carrying the audio level a meeting's answer left out.
fn sendable(formats: &[AudioFormat], accepted: Option<&[u8]>) -> Option<AudioFormat> {
    let Some(accepted) = accepted else {
        return AudioFormat::preferred(formats);
    };
    let taken: Vec<AudioFormat> = formats
        .iter()
        .copied()
        .filter(|f| accepted.contains(&f.payload_type))
        .collect();
    AudioFormat::preferred(&taken)
}

impl AudioSender {
    fn new(
        track: Arc<TrackLocalStaticRTP>,
        ssrc: u32,
        formats: Formats,
        rtp_sender: Option<Arc<dyn RtpSender>>,
        dtmf: dtmf::Negotiated,
    ) -> Self {
        Self {
            track,
            ssrc,
            formats,
            outgoing: Arc::new(Mutex::new(Outgoing {
                clock: RtpClock::random(),
                g711: None,
                meter: None,
                talkspurt: true,
                failed: 0,
                keys: dtmf::DtmfSender::default(),
            })),
            rtp_sender,
            dtmf,
        }
    }

    /// Queues keypad tones (`0`-`9`, `*`, `#`, `A`-`D`): each goes out as RFC 4733
    /// telephone-events in place of 200 ms of voice, 100 ms apart ([`dtmf`]), carried by the
    /// packets [`Self::send`] is given every 20 ms (so not while the call is on hold). An error
    /// when the other side took no telephone-event or a character is no key; nothing is queued
    /// then.
    pub fn send_dtmf(&self, keys: &str) -> Result<()> {
        if lock(&self.dtmf).is_none() {
            return Err(Error::Media(
                "the other side takes no keypad tones (telephone-event)".into(),
            ));
        }
        lock(&self.outgoing).keys.push(keys)?;
        tracing::info!(keys = keys.chars().count(), "keypad tones queued");
        Ok(())
    }

    /// The telephone-event packets that go out instead of this frame's voice while a keypad
    /// tone plays, in a payload type the line's sender `accepted` (when known); `None` when the
    /// voice goes out. Tones the line cannot carry are dropped.
    fn dtmf_packets(&self, accepted: Option<&[u8]>) -> Option<Vec<rtp::Packet>> {
        let format = *lock(&self.dtmf);
        let voice = sendable(&lock(&self.formats), accepted)?;
        let mut out = lock(&self.outgoing);
        if out.keys.idle() {
            return None;
        }
        let Some(format) = format.filter(|f| accepted.is_none_or(|a| a.contains(&f.payload_type)))
        else {
            tracing::warn!("keypad tones dropped: the audio line takes no telephone-event");
            out.keys.clear();
            return None;
        };
        let Outgoing {
            clock,
            keys,
            talkspurt,
            ..
        } = &mut *out;
        let packets = keys.frame(clock, voice.codec, format, self.ssrc)?;
        // The voice after the tone starts a talkspurt again.
        *talkspurt = true;
        Some(packets)
    }

    /// Sends one Opus packet as one 20 ms frame, transcoded when G.711 was negotiated, with its
    /// RFC 6464 audio level only when the other side took the extension: webrtc-rs drops a
    /// packet whose extension the line did not negotiate, and a meeting's media server answers
    /// without it. Before the session is negotiated this is an error; before the connection is
    /// up the packet goes nowhere. A failing send is also logged (see [`Self::tell`]), since the
    /// callers that send each captured packet have nobody to hand the error to.
    pub async fn send(&self, packet: OpusPacket) -> Result<()> {
        let sent = self.write(packet).await;
        self.tell(&sent);
        sent
    }

    async fn write(&self, packet: OpusPacket) -> Result<()> {
        // Looked up per packet, not cached: a renegotiation can change the line's payload types
        // and add or drop the extension.
        let params = match &self.rtp_sender {
            Some(sender) => sender.get_parameters().await.ok(),
            None => None,
        };
        let accepted: Option<Vec<u8>> = params.as_ref().map(|p| {
            p.rtp_parameters
                .codecs
                .iter()
                .map(|c| c.payload_type)
                .collect()
        });
        if let Some(tones) = self.dtmf_packets(accepted.as_deref()) {
            for rtp in tones {
                self.track
                    .write_rtp_with_extensions(rtp, &[])
                    .await
                    .map_err(media_err("send keypad tone"))?;
            }
            return Ok(());
        }
        let Some((mut rtp, level)) = self.packetize(packet, accepted.as_deref())? else {
            return Ok(());
        };
        if let Some(params) = &params {
            let negotiated = &params.rtp_parameters.header_extensions;
            write_level(
                &mut rtp,
                negotiated.iter().map(|e| (e.uri.as_str(), e.id)),
                level,
            );
        }
        self.track
            .write_rtp_with_extensions(rtp, &[])
            .await
            .map_err(media_err("send audio"))
    }

    /// Logs a failing send at a falling rate (the 1st, 2nd, 4th... in a row) and the first one
    /// that works after them. The audio task drops each send's error, so a sender that failed
    /// every packet was a call nobody heard, with nothing in the log.
    fn tell(&self, sent: &Result<()>) {
        let mut out = lock(&self.outgoing);
        match sent {
            Err(e) => {
                out.failed += 1;
                match send_failure_log(e, out.failed) {
                    FailureLog::Warn => {
                        tracing::warn!(failed = out.failed, "audio not sent: {e}");
                    }
                    FailureLog::Info => {
                        tracing::info!(failed = out.failed, "audio not sent: {e}");
                    }
                    FailureLog::Silent => {}
                }
            }
            Ok(()) if out.failed > 0 => {
                tracing::info!(failed = out.failed, "audio sends again");
                out.failed = 0;
            }
            Ok(()) => {}
        }
    }

    /// The RTP packet that carries `packet` in the negotiated format, and the audio level of what
    /// it carries; `None` for an empty frame, whose time passes unsent. The format is one whose
    /// payload type the line's sender `accepted` ([`sendable`]). Only the first packet of
    /// a talkspurt has the marker bit (RFC 3551 §4.1: the first after a time nothing was sent):
    /// IronTeams marked every packet, the silence it sends while muted included, so each one
    /// told the media server a talkspurt began.
    fn packetize(
        &self,
        packet: OpusPacket,
        accepted: Option<&[u8]>,
    ) -> Result<Option<(rtp::Packet, AudioLevelExtension)>> {
        let format = {
            let formats = lock(&self.formats);
            match sendable(&formats, accepted) {
                Some(format) => format,
                None if formats.is_empty() => {
                    return Err(Error::Media(AUDIO_NOT_NEGOTIATED.into()));
                }
                None => {
                    return Err(Error::Media(format!(
                        "the audio line's sender takes none of the negotiated formats {:?}",
                        *formats
                    )));
                }
            }
        };
        let mut out = lock(&self.outgoing);
        let meter = match out.meter.take() {
            Some(m) => out.meter.insert(m),
            None => out.meter.insert(LevelMeter::new()?),
        };
        let level = meter.level(&packet);
        let payload = match format.codec {
            AudioCodec::Opus => packet,
            law => {
                let to = match out.g711.take().filter(|t| t.codec() == law) {
                    Some(t) => out.g711.insert(t),
                    None => out.g711.insert(ToG711::new(law)?),
                };
                to.transcode(&packet)?
            }
        };
        if payload.is_empty() {
            out.clock.skip(format.codec);
            out.talkspurt = true;
            return Ok(None);
        }
        let (sequence_number, timestamp) = out.clock.next(format.codec);
        // The talkspurt's first packet takes the marker; the ones after it do not.
        let marker = std::mem::take(&mut out.talkspurt);
        let rtp = rtp::Packet {
            header: rtp::Header {
                version: 2,
                marker,
                payload_type: format.payload_type,
                sequence_number,
                timestamp,
                ssrc: self.ssrc,
                ..Default::default()
            },
            payload: Bytes::from(payload),
        };
        Ok(Some((rtp, level)))
    }
}

impl VideoSender {
    /// A sendrecv video line for `role` on `pc`. The track's stream id is the role's label, which
    /// is how [`sdp::to_teams_offer`] labels the line.
    async fn add_to(
        pc: &Arc<dyn PeerConnection>,
        role: VideoRole,
        routes: &feedback::Routes,
    ) -> Result<Self> {
        let (track, ssrc) = Self::track(role)?;
        let rtp_sender = pc
            .add_track(Arc::clone(&track) as Arc<dyn TrackLocal>)
            .await
            .map_err(media_err("add video track"))?;
        Ok(VideoSender {
            role,
            track,
            rtp_sender,
            ssrc,
            routes: routes.clone(),
            source_id: Arc::default(),
        })
    }

    /// [`Self::add_to`] on a line of its own after the receive slots: `add_track` would take the
    /// first slot (a video transceiver with no sender) instead.
    async fn add_after_slots(
        pc: &Arc<dyn PeerConnection>,
        role: VideoRole,
        routes: &feedback::Routes,
    ) -> Result<Self> {
        let (track, ssrc) = Self::track(role)?;
        let init = RTCRtpTransceiverInit {
            direction: RTCRtpTransceiverDirection::Sendrecv,
            ..Default::default()
        };
        let transceiver = pc
            .add_transceiver_from_track(Arc::clone(&track) as Arc<dyn TrackLocal>, Some(init))
            .await
            .map_err(media_err("add video line"))?;
        let rtp_sender = transceiver
            .sender()
            .await
            .map_err(media_err("video line sender"))?
            .ok_or_else(|| Error::Media("video line has no sender".into()))?;
        Ok(VideoSender {
            role,
            track,
            rtp_sender,
            ssrc,
            routes: routes.clone(),
            source_id: Arc::default(),
        })
    }

    fn track(role: VideoRole) -> Result<(Arc<TrackLocalStaticSample>, u32)> {
        let ssrc = rand::random::<u32>();
        let track = Arc::new(
            TrackLocalStaticSample::new(
                Instant::now(),
                MediaStreamTrack::new(
                    role.label().to_owned(),
                    format!("ironteams-{ssrc:08x}"),
                    role.label().to_owned(),
                    RtpCodecKind::Video,
                    vec![RTCRtpEncodingParameters {
                        rtp_coding_parameters: RTCRtpCodingParameters {
                            ssrc: Some(ssrc),
                            ..Default::default()
                        },
                        codec: h264_codec(h264::PAYLOADS[0].1),
                        ..Default::default()
                    }],
                ),
            )
            .map_err(media_err("video track"))?,
        );
        Ok((track, ssrc))
    }

    pub fn role(&self) -> VideoRole {
        self.role
    }

    /// The SSRC this line sends from.
    pub fn ssrc(&self) -> u32 {
        self.ssrc
    }

    /// What the other side's RTCP asks of this line (PLI, FIR, REMB, loss) and the session's own
    /// keyframe asks, from now on: the encoder sending on it reads them. A later call takes them
    /// over.
    pub fn feedback(&self) -> mpsc::UnboundedReceiver<SenderRequest> {
        self.routes.subscribe(self.ssrc)
    }

    /// Hands `request` to the encoder reading [`Self::feedback`]; false when none does.
    pub fn request(&self, request: SenderRequest) -> bool {
        self.routes.send(self.ssrc, request)
    }

    /// The line's `x-source-streamid` once a negotiation named it (0 until then).
    pub fn source_id(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.source_id)
    }

    /// Sends one H.264 access unit (Annex-B) that lasts `duration`; the payloader splits it into
    /// RTP packets (FU-A, STAP-A) with one timestamp.
    pub async fn send(&self, access_unit: Vec<u8>, duration: Duration) -> Result<()> {
        // Looked up per frame, not cached: before negotiation the sender lists every registered
        // H.264 payload type, and a renegotiation can change which one the line uses.
        let params = self
            .rtp_sender
            .get_parameters()
            .await
            .map_err(media_err("sender parameters"))?;
        let payload_type = params
            .rtp_parameters
            .codecs
            .iter()
            .find(|c| c.rtp_codec.mime_type.eq_ignore_ascii_case(MIME_TYPE_H264))
            .map(|c| c.payload_type)
            .ok_or_else(|| Error::Media("video is not negotiated yet".into()))?;
        let sample = Sample {
            data: Bytes::from(access_unit),
            duration,
            ..Sample::new(Instant::now())
        };
        self.track
            .write_sample(self.ssrc, payload_type, &sample, &[])
            .await
            .map_err(media_err("send video"))
    }
}

fn ice_server(server: IceServer) -> RTCIceServer {
    RTCIceServer {
        urls: server.urls,
        username: server.username.unwrap_or_default(),
        credential: server.credential.unwrap_or_default(),
    }
}

/// State events, with `Closed` sent once whether the peer or [`MediaSession::close`] reports it.
struct StateTx {
    tx: mpsc::UnboundedSender<MediaState>,
    closed: AtomicBool,
}

impl StateTx {
    fn send(&self, state: MediaState) {
        if state == MediaState::Closed && self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        let _ = self.tx.send(state);
    }
}

/// Who a packet carries: the mixer's CSRC list, or the sender itself.
pub fn heard_sources(csrc: &[u32], ssrc: u32) -> Vec<u32> {
    if csrc.is_empty() {
        vec![ssrc]
    } else {
        csrc.to_vec()
    }
}

/// Hands each message of `channel` to `to` until either closes. A full queue drops the message.
async fn read_data_channel(channel: Arc<dyn DataChannel>, to: mpsc::Sender<Vec<u8>>) {
    let label = channel.label().await.unwrap_or_default();
    while let Some(event) = channel.poll().await {
        match event {
            DataChannelEvent::OnOpen => tracing::info!(%label, "data channel open"),
            DataChannelEvent::OnMessage(m) => {
                if let Err(mpsc::error::TrySendError::Closed(_)) = to.try_send(m.data.to_vec()) {
                    break;
                }
            }
            DataChannelEvent::OnClose => break,
            _ => {}
        }
    }
    tracing::debug!(%label, "data channel closed");
}

/// How much of a native peer's data channel message [`log_data_channel`] writes.
const DATA_LOG_BYTES: usize = 200;
/// [`log_data_channel`] writes every message up to this many, then one in [`DATA_LOG_EVERY`].
const DATA_LOG_ALL: u64 = 1000;
const DATA_LOG_EVERY: u64 = 100;

/// Logs a channel a native peer opened on its 1:1 data line ([`MediaOptions::native_data`]):
/// what it is, when it opens and closes, and each message (size and its first
/// [`DATA_LOG_BYTES`], as text, and in hex unless it is UTF-8). Nothing is answered or handed
/// on: what Teams sends there is unknown (it may be how a native sender is asked for its share).
async fn log_data_channel(channel: Arc<dyn DataChannel>) {
    let label = channel.label().await.unwrap_or_default();
    let protocol = channel.protocol().await.unwrap_or_default();
    let ordered = channel.ordered().await.unwrap_or_default();
    let negotiated = channel.negotiated().await.unwrap_or_default();
    tracing::info!(
        %label,
        %protocol,
        ordered,
        negotiated,
        "native peer data channel: opened by them"
    );
    let mut count = 0u64;
    while let Some(event) = channel.poll().await {
        match event {
            DataChannelEvent::OnOpen => {
                tracing::info!(%label, %protocol, "native peer data channel: open");
            }
            DataChannelEvent::OnMessage(m) => {
                count += 1;
                if count > DATA_LOG_ALL && !count.is_multiple_of(DATA_LOG_EVERY) {
                    continue;
                }
                let head = &m.data[..m.data.len().min(DATA_LOG_BYTES)];
                // Text when the whole message is UTF-8, else its first bytes in hex (and as text,
                // undecodable bytes replaced, for any JSON inside Teams' framing).
                let hex = if std::str::from_utf8(&m.data).is_ok() {
                    String::new()
                } else {
                    wire_log::hex(head)
                };
                tracing::info!(
                    %label,
                    n = count,
                    size = m.data.len(),
                    is_string = m.is_string,
                    text = ?String::from_utf8_lossy(head),
                    %hex,
                    "native peer data channel: message"
                );
            }
            DataChannelEvent::OnError => {
                tracing::info!(%label, "native peer data channel: error");
            }
            DataChannelEvent::OnClose => break,
            _ => {}
        }
    }
    tracing::info!(%label, messages = count, "native peer data channel: closed");
}

struct Handler {
    /// The peer connection, once built: a remote track's line (its mid) is looked up there.
    pc: Arc<OnceLock<Weak<dyn PeerConnection>>>,
    state: Arc<StateTx>,
    audio: mpsc::Sender<OpusPacket>,
    video: mpsc::Sender<VideoPacket>,
    gathered: watch::Sender<bool>,
    speakers: Arc<watch::Sender<Vec<u32>>>,
    /// Where data-channel messages go, when the session has the data channel.
    data: Option<mpsc::Sender<Vec<u8>>>,
    /// [`MediaOptions::native_data`]: a channel a native peer opens is logged.
    native_data: bool,
    /// What the incoming audio is, by payload type.
    formats: Formats,
    /// Payload types that are no audio, dropped on the audio track.
    not_audio: NotAudio,
    /// The telephone-event format: its packets are keypad keys, not audio.
    dtmf_format: dtmf::Negotiated,
    /// Where the other side's keypad keys go.
    dtmf: mpsc::Sender<dtmf::DtmfKey>,
    /// When the session was built: its ICE and connection states are logged with the time
    /// since.
    born: Instant,
    /// Our video lines' encoders: each sends a keyframe once the media connects.
    routes: feedback::Routes,
    /// Our audio's SSRC: the sender of our keyframe requests.
    ssrc: u32,
}

impl Handler {
    fn since_ms(&self) -> u64 {
        u64::try_from(self.born.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

#[async_trait::async_trait]
impl PeerConnectionEventHandler for Handler {
    async fn on_ice_gathering_state_change(&self, state: RTCIceGatheringState) {
        tracing::info!(?state, since_ms = self.since_ms(), "ice gathering");
        if state == RTCIceGatheringState::Complete {
            self.gathered.send_replace(true);
        }
    }

    /// Logged so a session that never connects shows how far ICE got (checking, failed), and
    /// how long each step took from the session's start.
    async fn on_ice_connection_state_change(&self, state: RTCIceConnectionState) {
        tracing::info!(?state, since_ms = self.since_ms(), "ice state");
    }

    /// ICE and DTLS together: `connected` once the DTLS handshake is done.
    async fn on_connection_state_change(&self, state: RTCPeerConnectionState) {
        tracing::info!(?state, since_ms = self.since_ms(), "peer connection state");
        let state = match state {
            RTCPeerConnectionState::New => MediaState::New,
            RTCPeerConnectionState::Connecting => MediaState::Connecting,
            RTCPeerConnectionState::Connected => MediaState::Connected,
            RTCPeerConnectionState::Disconnected => MediaState::Disconnected,
            RTCPeerConnectionState::Failed => MediaState::Failed,
            RTCPeerConnectionState::Closed => MediaState::Closed,
            _ => return,
        };
        if state == MediaState::Connected {
            // What went out before the transport was up never arrived.
            self.routes
                .send_all(SenderRequest::Keyframe(KeyframeReason::Connected));
        }
        self.state.send(state);
    }

    async fn on_data_channel(&self, channel: Arc<dyn DataChannel>) {
        if let Some(to) = self.data.clone() {
            tokio::spawn(read_data_channel(channel, to));
        } else if self.native_data {
            tokio::spawn(log_data_channel(channel));
        }
    }

    async fn on_track(&self, track: Arc<dyn TrackRemote>) {
        // Teams' SDP names no SSRCs (only `a=x-ssrc-range`), so a remote track can arrive before
        // its kind is known. Only audio is negotiated, so every track is drained as audio; a
        // track nobody polls fills webrtc-rs's queue and its packets are dropped.
        let kind = track.kind().await;
        let id = track.track_id().await.to_string();
        tracing::info!(?kind, track = %id, "remote track");
        if kind == RtpCodecKind::Video {
            // Always drained, or the driver logs a full queue for every packet.
            let pc = self.pc.get().cloned();
            let video = self.video.clone();
            let ssrc = self.ssrc;
            tokio::spawn(async move {
                let mid = match pc {
                    Some(pc) => mid_of(&pc, &track, &id).await,
                    None => None,
                };
                tracing::info!(track = %id, mid = ?mid, "remote video line");
                forward_video(track, id.into(), mid.map(Arc::from), video, ssrc).await;
            });
            return;
        }
        let audio = self.audio.clone();
        let speakers = Arc::clone(&self.speakers);
        let formats = Arc::clone(&self.formats);
        let not_audio = Arc::clone(&self.not_audio);
        let (dtmf_format, keys) = (Arc::clone(&self.dtmf_format), self.dtmf.clone());
        tokio::spawn(async move {
            let mut from_g711: Option<FromG711> = None;
            let mut keypad = dtmf::DtmfReceiver::default();
            let mut foreign = 0u64;
            let mut arrivals = Arrivals::default();
            // Puts packets back in sequence order and says which never came, for the decoder
            // to conceal: (payload type, payload).
            let mut reorder: Reorder<(u8, Bytes)> = Reorder::default();
            loop {
                // While a packet waits for a missing one, wait for the next packet only until
                // it has waited long enough (polling is cancel-safe: a channel receive).
                let event = match reorder.deadline() {
                    Some(at) => match tokio::time::timeout_at(at.into(), track.poll()).await {
                        Ok(event) => event,
                        Err(_) => {
                            let late = reorder.expire(Instant::now());
                            if !play_audio(late, &mut from_g711, &formats, &audio) {
                                break;
                            }
                            continue;
                        }
                    },
                    None => track.poll().await,
                };
                let Some(event) = event else { break };
                match event {
                    // Padding-only packets (no payload) go through the reordering too: they take a
                    // sequence number, and missing it would look like a lost packet.
                    TrackRemoteEvent::OnRtpPacket(packet) => {
                        let payload_type = packet.header.payload_type;
                        // Video that webrtc-rs delivered to the audio track (live 2026-12-03:
                        // a share's H.264): not decoded, and not taken for a speaker.
                        if lock(&not_audio).contains(&payload_type) {
                            foreign += 1;
                            if foreign.is_power_of_two() {
                                tracing::warn!(
                                    payload_type,
                                    ssrc = packet.header.ssrc,
                                    dropped = foreign,
                                    "audio track: dropping packets of a video or data payload type"
                                );
                            }
                            continue;
                        }
                        // A keypad key, not audio: the Opus decoder would take it for a frame.
                        let te = (*lock(&dtmf_format)).filter(|f| f.payload_type == payload_type);
                        if let Some(te) = te {
                            let h = &packet.header;
                            if let Some(key) =
                                keypad.packet(h.ssrc, h.timestamp, &packet.payload, te.clock_rate)
                            {
                                tracing::info!("keypad key received");
                                let _ = keys.try_send(key);
                            }
                            continue;
                        }
                        arrivals.see(packet.header.ssrc, packet.header.sequence_number);
                        if !packet.payload.is_empty() {
                            let heard = heard_sources(&packet.header.csrc, packet.header.ssrc);
                            speakers.send_if_modified(|now| {
                                let changed = *now != heard;
                                if changed {
                                    *now = heard;
                                }
                                changed
                            });
                        }
                        let late_before = reorder.late();
                        let ready = reorder.push(
                            packet.header.ssrc,
                            packet.header.sequence_number,
                            (payload_type, packet.payload),
                            Instant::now(),
                        );
                        if reorder.late() > late_before {
                            crate::diag::late_dropped();
                        }
                        if !play_audio(ready, &mut from_g711, &formats, &audio) {
                            break;
                        }
                    }
                    TrackRemoteEvent::OnEnded => break,
                    _ => {}
                }
            }
        });
    }
}

/// Hands the packets the reordering let out to the decoder: Opus as it is, G.711 through the
/// track's transcoder, and an empty packet for each lost one of a gap short enough to conceal.
/// A full queue drops the packet (late audio is worth nothing). `false` once nobody plays.
fn play_audio(
    released: Vec<Released<(u8, Bytes)>>,
    from_g711: &mut Option<FromG711>,
    formats: &Mutex<Vec<AudioFormat>>,
    audio: &mpsc::Sender<OpusPacket>,
) -> bool {
    for r in released {
        let packets = match r {
            Released::Lost(n) if n <= MAX_CONCEALED_PACKETS => vec![Vec::new(); usize::from(n)],
            Released::Lost(_) => continue,
            // Padding: nothing to play.
            Released::Packet((_, payload)) if payload.is_empty() => continue,
            Released::Packet((payload_type, payload)) => {
                match incoming_codec(&lock(formats), payload_type) {
                    Some(AudioCodec::Opus) => vec![payload.to_vec()],
                    Some(law) => match to_opus(from_g711, law, &payload) {
                        Ok(packets) => packets,
                        Err(e) => {
                            tracing::debug!(%e, "G.711 packet dropped");
                            continue;
                        }
                    },
                    // telephone-event, comfort noise: nothing to play.
                    None => continue,
                }
            }
        };
        let closed = packets
            .into_iter()
            .any(|p| matches!(audio.try_send(p), Err(mpsc::error::TrySendError::Closed(_))));
        if closed {
            return false;
        }
    }
    true
}

/// How an incoming RTP packet's sequence number follows the one before it of the same source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SeqStep {
    Next,
    /// This many packets in between never came (yet).
    Lost(u16),
    /// Behind the newest one, or the same again: it came late, or twice.
    Late,
    /// Too far ahead to be loss: the source started over.
    Jump,
}

/// Further ahead than this counts as a source that started over, not as loss: 20 s of 20 ms
/// packets.
const MAX_GAP: u16 = 1000;

fn seq_step(last: u16, seq: u16) -> SeqStep {
    match seq.wrapping_sub(last) {
        1 => SeqStep::Next,
        0 | 0x8000.. => SeqStep::Late,
        ahead if ahead <= MAX_GAP => SeqStep::Lost(ahead - 1),
        _ => SeqStep::Jump,
    }
}

/// Watches the sequence numbers of an audio track's packets as they arrive (before
/// [`Reorder`] puts them in order and has the lost ones concealed): logs packets lost and late
/// at 1, 2, 4, 8..., and a switch to another source (two interleaved on one decoder would
/// garble it).
#[derive(Debug, Default)]
struct Arrivals {
    /// The source and newest sequence number seen.
    last: Option<(u32, u16)>,
    lost: u64,
    late: u64,
    switches: u64,
}

impl Arrivals {
    fn see(&mut self, ssrc: u32, seq: u16) -> Option<SeqStep> {
        let step = match self.last {
            Some((source, last)) if source == ssrc => seq_step(last, seq),
            Some(_) => {
                self.switches += 1;
                if self.switches.is_power_of_two() {
                    tracing::info!(
                        ssrc,
                        switches = self.switches,
                        "audio track: packets of another source"
                    );
                }
                self.last = Some((ssrc, seq));
                return None;
            }
            None => {
                self.last = Some((ssrc, seq));
                return None;
            }
        };
        match step {
            SeqStep::Lost(n) => {
                let before = self.lost;
                self.lost += u64::from(n);
                if before == 0 || self.lost.ilog2() > before.ilog2() {
                    tracing::warn!(ssrc, lost = self.lost, "audio track: packets lost");
                }
            }
            SeqStep::Late => {
                self.late += 1;
                if self.late.is_power_of_two() {
                    tracing::warn!(
                        ssrc,
                        late = self.late,
                        "audio track: a packet came late or twice"
                    );
                }
                // The newest stays the newest.
                return Some(step);
            }
            SeqStep::Next | SeqStep::Jump => {}
        }
        self.last = Some((ssrc, seq));
        Some(step)
    }
}

/// Incoming G.711 of `codec` as Opus packets, through the track's transcoder (made at its first
/// G.711 packet).
fn to_opus(
    slot: &mut Option<FromG711>,
    codec: AudioCodec,
    payload: &[u8],
) -> Result<Vec<OpusPacket>> {
    let from = match slot.take() {
        Some(from) => slot.insert(from),
        None => slot.insert(FromG711::new()?),
    };
    from.transcode(codec, payload)
}

/// The mid of the line (transceiver) whose receiver carries `track`: the same track, else the
/// same track id. `None` when the connection is gone or no line matches.
async fn mid_of(
    pc: &Weak<dyn PeerConnection>,
    track: &Arc<dyn TrackRemote>,
    id: &str,
) -> Option<String> {
    let pc = pc.upgrade()?;
    let transceivers = pc.get_transceivers().await;
    let same = |other: &Arc<dyn TrackRemote>| {
        std::ptr::eq(
            Arc::as_ptr(other) as *const u8,
            Arc::as_ptr(track) as *const u8,
        )
    };
    let mut by_id = None;
    for t in &transceivers {
        let Ok(Some(receiver)) = t.receiver().await else {
            continue;
        };
        if same(receiver.track()) {
            return t.mid().await.ok().flatten();
        }
        if by_id.is_none() && !id.is_empty() && receiver.track().track_id().await == id {
            by_id = t.mid().await.ok().flatten();
        }
    }
    by_id
}

/// The keyframe request (an RTCP PLI) we send for the other side's stream `media_ssrc`, signed
/// with our own SSRC: a sender that matches requests to its receivers ignores one from SSRC 0.
fn keyframe_request(our_ssrc: u32, media_ssrc: u32) -> PictureLossIndication {
    PictureLossIndication {
        sender_ssrc: our_ssrc,
        media_ssrc,
    }
}

/// Reads one remote video track into `video` until it ends. Asks the sender for a keyframe (an
/// RTCP PLI from `our_ssrc`) at the first packet, so a picture shows soon after the track starts,
/// and whenever the decoder asks (a picture it cannot decode), at most every [`KEYFRAME_ASK`].
/// Padding-only packets go too: the depacketizer counts them in the sequence, or it takes each
/// for a loss.
async fn forward_video(
    track: Arc<dyn TrackRemote>,
    id: Arc<str>,
    mid: Option<Arc<str>>,
    video: mpsc::Sender<VideoPacket>,
    our_ssrc: u32,
) {
    let keyframe = KeyframeRequest::default();
    keyframe.request();
    let mut asked: Option<Instant> = None;
    while let Some(event) = track.poll().await {
        match event {
            TrackRemoteEvent::OnRtpPacket(packet) => {
                if asked.is_none_or(|t| t.elapsed() >= KEYFRAME_ASK) && keyframe.take() {
                    asked = Some(Instant::now());
                    tracing::debug!(ssrc = packet.header.ssrc, "keyframe asked");
                    let pli = keyframe_request(our_ssrc, packet.header.ssrc);
                    if let Err(e) = track.write_rtcp(vec![Box::new(pli)]).await {
                        tracing::debug!(%e, "keyframe request not sent");
                    }
                }
                let p = VideoPacket {
                    track: Arc::clone(&id),
                    mid: mid.clone(),
                    ssrc: packet.header.ssrc,
                    sequence: packet.header.sequence_number,
                    timestamp: packet.header.timestamp,
                    marker: packet.header.marker,
                    payload: packet.payload.to_vec(),
                    keyframe: keyframe.clone(),
                };
                // Full: the decoder is behind and this packet is lost (it recovers at the next
                // keyframe). Closed: nobody shows video; keep draining.
                let _ = video.try_send(p);
            }
            TrackRemoteEvent::OnEnded => break,
            _ => {}
        }
    }
}

/// The error of an audio send before the media answer has come (the microphone opens a moment
/// before it does, on every join).
const AUDIO_NOT_NEGOTIATED: &str = "audio is not negotiated yet";

/// An audio send takes about this many packets per second.
const PACKETS_PER_SECOND: u64 = 50;

/// How a failed audio send is logged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureLog {
    Warn,
    Info,
    Silent,
}

/// What the `failed`-th send in a row that ended in `e` is logged as. Sends before the media
/// answer are expected and last well under a second (nothing can leave before ICE connects, and
/// the join logs "audio sends again" when they work): one INFO line, and a warning only when
/// they go on for seconds. Any other failure warns on the 1st, 2nd, 4th... in a row.
fn send_failure_log(e: &Error, failed: u64) -> FailureLog {
    let waiting = matches!(e, Error::Media(m) if m == AUDIO_NOT_NEGOTIATED);
    if !waiting {
        return if failed.is_power_of_two() {
            FailureLog::Warn
        } else {
            FailureLog::Silent
        };
    }
    if failed == 1 {
        FailureLog::Info
    } else if failed >= 5 * PACKETS_PER_SECOND && failed.is_power_of_two() {
        FailureLog::Warn
    } else {
        FailureLog::Silent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::OPUS_SILENCE;

    #[test]
    fn sends_before_the_media_answer_are_one_info_line_not_a_warning_storm() {
        let waiting = Error::Media(AUDIO_NOT_NEGOTIATED.into());
        assert_eq!(send_failure_log(&waiting, 1), FailureLog::Info);
        for failed in [2, 4, 8, 16, 32, 64, 128] {
            assert_eq!(send_failure_log(&waiting, failed), FailureLog::Silent);
        }
        for failed in [3, 12, 100] {
            assert_eq!(send_failure_log(&waiting, failed), FailureLog::Silent);
        }
    }

    #[test]
    fn sends_still_not_negotiated_after_seconds_warn_again() {
        let waiting = Error::Media(AUDIO_NOT_NEGOTIATED.into());
        assert_eq!(send_failure_log(&waiting, 256), FailureLog::Warn);
        assert_eq!(send_failure_log(&waiting, 512), FailureLog::Warn);
        assert_eq!(send_failure_log(&waiting, 300), FailureLog::Silent);
    }

    #[test]
    fn any_other_failed_send_warns_on_the_first_second_fourth() {
        let broken = Error::Media("send audio: closed".into());
        assert_eq!(send_failure_log(&broken, 1), FailureLog::Warn);
        assert_eq!(send_failure_log(&broken, 2), FailureLog::Warn);
        assert_eq!(send_failure_log(&broken, 3), FailureLog::Silent);
        assert_eq!(send_failure_log(&broken, 4), FailureLog::Warn);
    }

    /// Camera audit #10: our PLIs said they came from SSRC 0.
    #[test]
    fn our_keyframe_requests_carry_our_ssrc() {
        let pli = keyframe_request(0x1234_5678, 99);
        assert_eq!((pli.sender_ssrc, pli.media_ssrc), (0x1234_5678, 99));
    }

    #[test]
    fn an_audio_tracks_sequence_shows_loss_lateness_and_switches() {
        assert_eq!(seq_step(10, 11), SeqStep::Next);
        assert_eq!(seq_step(65_535, 0), SeqStep::Next, "wraps");
        assert_eq!(seq_step(10, 13), SeqStep::Lost(2));
        assert_eq!(seq_step(10, 9), SeqStep::Late);
        assert_eq!(seq_step(10, 10), SeqStep::Late);
        assert_eq!(seq_step(10, 5_000), SeqStep::Jump);
        let mut a = Arrivals::default();
        assert_eq!(a.see(7, 100), None);
        assert_eq!(a.see(7, 103), Some(SeqStep::Lost(2)));
        assert_eq!(a.see(7, 102), Some(SeqStep::Late));
        assert_eq!(
            a.see(7, 104),
            Some(SeqStep::Next),
            "a late one keeps the newest"
        );
        assert_eq!(a.see(9, 1), None);
        assert_eq!((a.lost, a.late, a.switches), (2, 1, 1));
    }

    fn opus_sender() -> AudioSender {
        let formats = Formats::default();
        lock(&formats).push(AudioFormat {
            codec: AudioCodec::Opus,
            payload_type: codec::OPUS_PAYLOAD_TYPE,
        });
        AudioSender::new(
            audio_track(7, AudioCodec::Opus),
            7,
            formats,
            None,
            Default::default(),
        )
    }

    /// A meeting's media server answered our audio line without the audio-level extension, and
    /// webrtc-rs drops every packet that carries an extension the line did not negotiate
    /// ("Failed to send RTP: extension not found", live 2026-12-01): nobody heard us, and the
    /// service ended the call (410/301005 MediaConnectivityFailure). The level goes out only
    /// when the answer took it.
    #[test]
    fn the_audio_level_goes_out_only_when_the_answer_took_it() {
        let sender = opus_sender();
        let packet = || {
            sender
                .packetize(OPUS_SILENCE.to_vec(), None)
                .unwrap()
                .unwrap()
                .0
        };
        let level = AudioLevelExtension {
            level: 127,
            voice: false,
        };

        let mut none = packet();
        write_level(&mut none, [], level);
        assert!(!none.header.extension && none.header.extensions.is_empty());

        let mut other = packet();
        write_level(
            &mut other,
            [("urn:ietf:params:rtp-hdrext:sdes:mid", 3)],
            level,
        );
        assert!(
            other.header.extensions.is_empty(),
            "another extension is not the audio level"
        );

        // Under the id the answer gave it, whatever id the track was bound with.
        let mut taken = packet();
        write_level(
            &mut taken,
            [
                ("urn:ietf:params:rtp-hdrext:sdes:mid", 3),
                (AUDIO_LEVEL_URI, 1),
            ],
            level,
        );
        assert_eq!(taken.header.get_extension(1).as_deref(), Some(&[127u8][..]));
        assert_eq!(
            taken.header.extension_profile,
            rtp::header::EXTENSION_PROFILE_ONE_BYTE
        );

        let mut loud = packet();
        write_level(
            &mut loud,
            [(AUDIO_LEVEL_URI, 2)],
            AudioLevelExtension {
                level: 20,
                voice: true,
            },
        );
        assert_eq!(
            loud.header.get_extension(2).as_deref(),
            Some(&[0x80 | 20u8][..])
        );
    }

    /// webrtc-rs's sender drops, and only logs, each packet whose payload type its line did not
    /// negotiate, the same invisible failure as the audio level's: the call stays up and nobody
    /// hears us. Audio goes out in a format whose payload type the sender took, and an error
    /// (which `send` logs) when it took none of ours.
    #[test]
    fn audio_goes_out_in_a_payload_type_the_sender_took() {
        let formats = Formats::default();
        lock(&formats).extend([
            AudioFormat {
                codec: AudioCodec::Opus,
                payload_type: 111,
            },
            AudioFormat {
                codec: AudioCodec::Pcmu,
                payload_type: 0,
            },
        ]);
        let sender = AudioSender::new(
            audio_track(7, AudioCodec::Opus),
            7,
            formats,
            None,
            Default::default(),
        );
        let payload_type = |accepted: Option<&[u8]>| {
            sender
                .packetize(OPUS_SILENCE.to_vec(), accepted)
                .unwrap()
                .unwrap()
                .0
                .header
                .payload_type
        };
        assert_eq!(payload_type(None), 111);
        assert_eq!(payload_type(Some(&[111u8, 0, 8][..])), 111);
        // The sender took PCMU but not Opus: the audio goes out as PCMU, not as Opus to be
        // dropped.
        assert_eq!(payload_type(Some(&[0u8, 101][..])), 0);
        assert!(
            sender
                .packetize(OPUS_SILENCE.to_vec(), Some(&[8u8][..]))
                .is_err()
        );
    }

    /// Keypad tones take the place of the voice frames and keep the stream's sequence: voice,
    /// the tone's events at the negotiated payload type, then voice again, marked as a new
    /// talkspurt. A line that took no telephone-event refuses them.
    #[test]
    fn keypad_tones_replace_the_voice_and_keep_the_stream_s_sequence() {
        let sender = opus_sender();
        assert!(
            sender.send_dtmf("1").is_err(),
            "no telephone-event negotiated"
        );
        *lock(&sender.dtmf) = Some(dtmf::DtmfFormat {
            payload_type: 101,
            clock_rate: 8_000,
        });
        assert!(sender.send_dtmf("1x").is_err(), "not a key");
        let (voice, _) = sender
            .packetize(OPUS_SILENCE.to_vec(), None)
            .unwrap()
            .unwrap();
        sender.send_dtmf("9").unwrap();
        let mut tones = Vec::new();
        for _ in 0..10 {
            tones.extend(sender.dtmf_packets(Some(&[111u8, 101][..])).unwrap());
        }
        assert!(
            sender.dtmf_packets(None).is_none(),
            "the gap's voice goes out"
        );
        let (after, _) = sender
            .packetize(OPUS_SILENCE.to_vec(), None)
            .unwrap()
            .unwrap();
        assert_eq!(tones.len(), 12);
        assert!(tones.iter().all(|p| p.header.payload_type == 101));
        assert_eq!(
            tones[0].header.sequence_number,
            voice.header.sequence_number.wrapping_add(1)
        );
        assert_eq!(
            after.header.sequence_number,
            voice.header.sequence_number.wrapping_add(13)
        );
        assert_eq!(
            tones[0].header.timestamp,
            voice.header.timestamp.wrapping_add(960)
        );
        assert_eq!(
            after.header.timestamp,
            voice.header.timestamp.wrapping_add(11 * 960)
        );
        assert!(
            after.header.marker,
            "the voice after a tone starts a talkspurt"
        );
        let end = dtmf::TelephoneEvent::parse(&tones[11].payload).unwrap();
        assert_eq!((end.event, end.end, end.duration), (9, true, 1600));
        // A line whose sender took no telephone-event drops the tones, the voice goes on.
        sender.send_dtmf("1").unwrap();
        assert!(sender.dtmf_packets(Some(&[111u8][..])).is_none());
        assert!(lock(&sender.outgoing).keys.idle());
    }

    #[test]
    fn the_mixer_names_its_speakers_and_a_lone_sender_names_itself() {
        assert_eq!(heard_sources(&[7, 9], 1), [7, 9]);
        assert_eq!(heard_sources(&[], 42), [42]);
    }

    /// While muted we send a steady stream of silence: it must not claim a talkspurt with every
    /// packet (it did: the marker bit was set on all of them), and its level is silence.
    #[test]
    fn only_a_talkspurt_start_is_marked_and_silence_says_silence() {
        let sender = opus_sender();
        let send = |p: &[u8]| sender.packetize(p.to_vec(), None).unwrap();
        let (first, _) = send(&OPUS_SILENCE).unwrap();
        let (second, level) = send(&OPUS_SILENCE).unwrap();
        assert!(
            first.header.marker,
            "the stream's first packet starts a talkspurt"
        );
        assert!(!second.header.marker, "a steady stream is one talkspurt");
        assert_eq!(
            level,
            AudioLevelExtension {
                level: 127,
                voice: false
            }
        );
        // An empty frame goes unsent: the next packet follows a gap.
        assert!(send(b"").is_none());
        let (after_gap, _) = send(&OPUS_SILENCE).unwrap();
        assert!(after_gap.header.marker);
        assert_eq!(
            after_gap.header.sequence_number,
            second.header.sequence_number.wrapping_add(1)
        );
    }
}
