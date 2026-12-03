# media

## Overview
One WebRTC peer per call, built on webrtc-rs. `MediaSession` speaks Opus audio, optional H.264 video lines, and an optional SCTP data channel over ICE/TURN with DTLS-SRTP. `sdp.rs` translates between webrtc-rs SDP and the dialect Teams expects (NGC blobs, `m=x-data`, labels, `x-ssrc-range`).

## Interface
- `media/mod.rs`
  - `OPUS_PAYLOAD_TYPE` (111), `heard_sources(csrc, ssrc) -> Vec<u32>`, `pub mod sdp`.
  - Config: `MediaOptions {udp_addrs, relay_only, video, data_channel, receive_slots, layout}` (with `Default`), `VideoLayout {WebClient, SharingSecond}`.
  - Events: `MediaState {New, Connecting, Connected, Disconnected, Failed, Closed}`, `MediaEvents {state, audio, speakers, data, video}`.
  - `MediaSession`: `new(ice_servers)`, `with_options(ice_servers, options) -> (Self, MediaEvents)`, `create_offer`, `rollback_offer`, `set_answer`, `offer_restarts`, `accept_offer`, `video_roles`, `slot_mids`, `set_answered`/`answered` (the caller's offer and our wire answer, kept for the log of a refusal), `data_sender`, `audio_sender`, `video_mid`, `live_video_mid`, `live_video_mids`, `video_sender`, `send_audio`, `close`.
  - Senders: `DataSender::send`, `AudioSender::send` (one 20 ms Opus packet, with its RFC 6464 audio level), `VideoSender::{role, send}` (Annex-B H.264 access unit and duration).
- `media/inbound_probe.rs`
  - `InboundProbe` (an rtc interceptor at `Slot::Custom(SLOT)` = 500, the wire end of the chain, registered by `with_options`): passes every packet on unchanged and logs each inbound SSRC's first RTP packet once (INFO `first RTP packet of a declared stream`, or WARN `RTP packets from an SSRC no media line declared: dropped`) with payload type, sequence number and header extensions (`id=value`; the `sdes:mid` value names the line); at most `MAX_REPORTED` (64) SSRCs per session. `FirstSeen` is its pure bookkeeping. Diagnoses a media server sending from an SSRC of a line's `x-ssrc-range` other than the one `sdp.rs` declares, which webrtc-rs drops (live 2026-12-01: a share in a 1:1 call moved to a conference never showed; UNVERIFIED which SSRC).
- `media/sdp.rs`
  - Constants `CONTENT_TYPE_SDP` (`application/sdp`), `CONTENT_TYPE_NGC` (`application/sdp-ngc-1.0`).
  - `SdpBlob::{sdp, ngc, ngc_answer, decode, decode_with_dictionary}`; `ngc_answer(offer, sdp)` labels an answer with the offer's `application/sdp-ngc-*` version (else `sdp-ngc-1.0`).
  - Inbound: `from_teams`, `from_teams_with`, `from_teams_with_data`.
  - Outbound: `to_teams_offer`, `to_teams_reoffer`, `to_teams_answer`, `to_teams_answer_with`, `to_teams_answer_with_data`.
  - Helpers: `answer_direction`, `with_role_direction` (delegates to a private `set_direction`), `direct_answer(answer, offer, camera_on, sharing)` (per-line directions of a 1:1 answer: the camera line sends only while `camera_on`, the sharing line only while `sharing`, each within what the offer allows), `directions(sdp)` and `transport_summary(sdp)` (one-line summaries for live logs; no password or address), `redacted(sdp)` (`a=ice-pwd` and SDES `inline:` keys replaced by `<redacted>`), `source_stream_ids`, `video_mids`, `send_capable_video_mids`, `mid_of_role`, `live_mid_of_role`, `live_role_direction(sdp, role)` (the direction of the first non-declined section for `role`, `sendrecv` when unsaid); `pub(crate) audio_transport`.

## Invariants
- Opus is registered at payload type 111, 48 kHz, 2 channels, fmtp `minptime=10;useinbandfec=1`; each packet is one 20 ms sample [mod.rs:OPUS_FMTP, FRAME, AudioSender::send].
- The audio line offers `urn:ietf:params:rtp-hdrext:ssrc-audio-level` (as the web client does); when the answer takes it, every audio packet carries the level of what it carries, measured by decoding the sent packet (`codec::LevelMeter`, -dBov, V flag above -50 dBov), so the silence sent while muted says 127 (silence) [mod.rs:with_options, AudioSender::packetize, codec.rs:LevelMeter, audio_level]. The level is written under the id the sender's negotiated parameters give it, and not at all when the answer left it out (a meeting's media server does): webrtc-rs binds the track before the answer with every registered extension, and its sender drops each packet carrying an id the answer did not take, which silenced IronTeams in meetings and got the call ended with 410/301005 MediaConnectivityFailure [mod.rs:write_level, AudioSender::send].
- Audio goes out in the preferred negotiated format whose payload type the audio line's sender took (its negotiated codecs, looked up per packet); when it took none of them the send is an error rather than a packet webrtc-rs's sender would drop and only log. A failing send is logged at warn on the 1st, 2nd, 4th... failure in a row, and at info when sending works again, because the audio task drops the error [mod.rs:sendable, AudioSender::packetize, AudioSender::tell].
- Only the first audio packet of a talkspurt (the stream's first, and the first after an unsent empty frame) has the RTP marker bit (RFC 3551 §4.1); every packet had it before 2026-11-30 [mod.rs:AudioSender::packetize].
- Keying is DTLS-SRTP only; mDNS is disabled and a fingerprint is written per section. A remote SDP with no `a=fingerprint` is rejected [mod.rs:with_options, sdp.rs:from_teams_with_data].
- A remote SDP that states no `a=setup` (a native client's 1:1 offer) takes the RFC 4145 default role: `active` in an offer, `passive` in an answer. We answer such an offer `a=setup:passive` and are the DTLS server [sdp.rs:OFFER_DEFAULT_SETUP, from_teams_with_data, to_teams].
- An answer goes out in the offer's NGC version: a native caller's `sdp-ngc-0.5` offer is answered `sdp-ngc-0.5`, `sdp-ngc-1.0` and anything else `sdp-ngc-1.0` [sdp.rs:SdpBlob::ngc_answer].
- ICE is not trickled: offers and answers wait up to 10 s for gathering, then continue with the candidates found [mod.rs:GATHER_TIMEOUT, set_local].
- H.264 codecs are registered only when video roles or receive slots exist; the line order is audio, then video, with the ApplicationSharing line after the receive slots under `VideoLayout::WebClient` [mod.rs:with_options].
- An offer whose audio mid or ICE ufrag differs from the remote description in force is a restart; `accept_offer` rejects it with `Error::Media` [mod.rs:offer_restarts, accept_offer].
- The first offer uses `to_teams_offer`; once an answer has been applied, `to_teams_reoffer` keeps the negotiated section order [mod.rs:create_offer].
- `MediaState::Closed` is emitted at most once [mod.rs:StateTx::send].
- Queues are bounded (audio 250, data 256, video 512); a full queue drops the item [mod.rs:AUDIO_QUEUE, DATA_QUEUE, VIDEO_QUEUE].
- A blob starting with `v=` is plain SDP, anything else must be base64; inflated output is capped at 1 MiB and must start with `v=`. Teams' preset deflate dictionary is not shipped [sdp.rs:decode, inflate, MAX_INFLATED].
- Wire profile is `RTP/SAVP` towards Teams; inbound profiles are restored to `UDP/TLS/RTP/SAVPF`. Port-0 sections become stubs in answers [sdp.rs:MS_PROFILE, to_teams].
- `from_teams_with_data` adds a synthetic `a=ssrc:<n> cname:<n>` to every non-declined section that has no `a=ssrc`, `<n>` being the first SSRC of its `a=x-ssrc-range` (`N-N` or a video line's hundred; not the placeholder `1-1`), because webrtc-rs drops undeclared SSRCs (audio, and a share or camera on a video line) when the session has more than one RTP line [sdp.rs:from_teams_with_data, range_ssrc]. A section with no `a=msid` also gets `a=msid:teams-<n> teams-<n>` before it: webrtc-rs keys remote tracks by the msid track id, and with the same empty id on every line a share that started while the audio played was delivered to the audio track and decoded as Opus (live 2026-12-03: "Waiting for the shared screen…" and everyone's audio cut) [sdp.rs:from_teams_with_data].
- Offers carry `b=CT:4000`, `a=msid-semantic: WMS *`, one `a=label` per section and `a=x-ssrc-range` from the first `a=ssrc` [sdp.rs:SESSION_BANDWIDTH, to_teams].
- Offers and answers give a live video line with no `a=ssrc` of its own (a receive-only gallery line) the placeholder `a=x-ssrc-range:1-1`; only offers add `a=x-signaling-fb`. A meeting ring's answer whose gallery lines had no range was refused (410/301000 `SdpParsingFailure`, live 2026-12-03) [sdp.rs:NO_SSRC_RANGE, to_teams].
- Sections with a different ice-ufrag are folded onto the first section's transport lines [sdp.rs:BundleTransport].
- The m-line port and `c=` of every live section (offer and answer) are the first section's default candidate: its first UDP relay candidate, else server reflexive, else host (RFC 8445 §5.1.4) [sdp.rs:bundle_transport].

## Side Effects
- Binds UDP sockets for `udp_addrs`, uses STUN/TURN servers from `IceServer`, and registers the default interceptors [mod.rs:with_options].
- Spawns tokio tasks per remote track and per data channel; `forward_video` sends an RTCP PLI at the first packet of a video track and afterwards only when the decoder wants a keyframe (`KeyframeRequest::take`), at most one per `KEYFRAME_ASK` (2 s); padding-only packets are forwarded too, and each `VideoPacket` carries the `keyframe` handle [mod.rs:Handler::on_track, forward_video, KEYFRAME_ASK].
- An audio track drops every packet whose payload type belongs to a live video or data line and not to the audio line (`sdp::non_audio_payload_types`, refreshed by `set_formats`), with a WARN at each power-of-two count: `incoming_codec` hands unknown payload types to the Opus decoder, so video webrtc-rs delivered to the audio track (live 2026-12-03, a meeting share under the same empty track id as the audio) decoded as garbage and cut everyone's audio [mod.rs:Handler::on_track, NotAudio, sdp.rs:non_audio_payload_types].
- An audio track's packets are decoded in the order they arrive and nothing is concealed; `Arrivals` watches their sequence numbers per source (`seq_step`: next, lost, late or repeated, or a jump of more than `MAX_GAP` (1000) taken as a source starting over) and logs packets lost and late at WARN (`audio track: packets lost`, `audio track: a packet came late or twice`) and a switch to another SSRC at INFO, each at its 1st, 2nd, 4th, 8th... [mod.rs:Arrivals, seq_step, Handler::on_track].
- Mutates peer connection descriptions and the stored negotiated SDP [mod.rs:create_offer, set_answer, accept_offer, rollback_offer].
- `close` closes the peer connection and emits `MediaState::Closed` [mod.rs:MediaSession::close].
- `tracing` logs at info, debug and warn levels; `Handler` logs ICE connection state changes at info [mod.rs:Handler::on_ice_connection_state_change].
- Randomness: SSRCs and the x-data SSRC are random [mod.rs:with_options, sdp.rs:sctp_to_teams].

## Verification
- Run: `cargo test -p calling`
