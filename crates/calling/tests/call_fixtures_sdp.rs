//! Regression fixtures for call SDP: the offers, re-offers and answers a real 1:1 or group call
//! carried, anonymized (`tests/fixtures/sdp/README.md`), and what our code derives from each today.
//!
//! These pin current, correct behaviour so a later change to `media::sdp` that breaks a call
//! shape shows up here first. They are not a spec: when the code is meant to change, change the
//! expected line with it.

use calling::media::codec::{AudioCodec, AudioFormat};
use calling::media::sdp::{
    RequestedLine, answer_direction, audio_format, audio_formats, codecs, direct_answer,
    directions, from_teams_with, from_teams_with_data, live_mid_of_role, live_role_direction,
    mid_of_role, native_data_offer, non_audio_payload_types, redacted, send_capable_video_mids,
    source_request_lines, to_teams_answer_with, transport_summary, video_mids,
};
use calling::video::VideoRole;
use std::net::Ipv4Addr;

/// A native Teams desktop client's first 1:1 offer: `audio_0` and a receive-only `video_1`.
const NATIVE_OFFER: &str = include_str!("fixtures/sdp/native_ngc05_offer_audio_video.sdp");
/// Their re-offer when they start sharing: camera `inactive`, the share line `appsharing_3`
/// `sendonly`, the data line declined.
const SHARE_REOFFER: &str = include_str!("fixtures/sdp/native_share_reoffer.sdp");
/// Their re-offer that adds the data line `data_2`.
const DATA_REOFFER: &str = include_str!("fixtures/sdp/native_data_reoffer.sdp");
/// Their re-offer that closes the camera line and the data line, our share received.
const CLOSE_VIDEO_REOFFER: &str = include_str!("fixtures/sdp/native_close_video_reoffer.sdp");
/// The media server's offer of a group chat's call ring.
const GROUP_RING_OFFER: &str = include_str!("fixtures/sdp/group_ring_offer.sdp");
/// The media server's answer to our outgoing 1:1 offer.
const OUTGOING_ANSWER: &str = include_str!("fixtures/sdp/media_server_answer_outgoing_1to1.sdp");

const ALL: [(&str, &str); 6] = [
    ("native_ngc05_offer_audio_video", NATIVE_OFFER),
    ("native_share_reoffer", SHARE_REOFFER),
    ("native_data_reoffer", DATA_REOFFER),
    ("native_close_video_reoffer", CLOSE_VIDEO_REOFFER),
    ("group_ring_offer", GROUP_RING_OFFER),
    ("media_server_answer_outgoing_1to1", OUTGOING_ANSWER),
];

const CAMERA_AND_SHARE: [VideoRole; 2] = [VideoRole::MainVideo, VideoRole::ApplicationSharing];

/// webrtc-rs's answer to a native caller's share re-offer, in shape only (its own SDP: DTLS, one
/// SSRC per line): the camera line idle, the sharing line received.
const WEBRTC_ANSWER: &str = "v=0\r\no=- 1 2 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\n\
a=group:BUNDLE audio_0 video_1 appsharing_3\r\n\
m=audio 9 UDP/TLS/RTP/SAVPF 102\r\nc=IN IP4 0.0.0.0\r\na=mid:audio_0\r\na=sendrecv\r\n\
a=rtpmap:102 opus/48000/2\r\na=ssrc:1111 cname:x\r\n\
m=video 9 UDP/TLS/RTP/SAVPF 107\r\nc=IN IP4 0.0.0.0\r\na=mid:video_1\r\na=inactive\r\n\
a=rtpmap:107 H264/90000\r\na=rtcp-fb:107 nack pli\r\na=ssrc:2222 cname:x\r\n\
m=video 9 UDP/TLS/RTP/SAVPF 107\r\nc=IN IP4 0.0.0.0\r\na=mid:appsharing_3\r\na=recvonly\r\n\
a=rtpmap:107 H264/90000\r\na=rtcp-fb:107 nack pli\r\n";

fn lines(sdp: &str) -> Vec<&str> {
    sdp.lines().filter(|l| !l.is_empty()).collect()
}

fn opus(payload_type: u8) -> AudioFormat {
    AudioFormat {
        codec: AudioCodec::Opus,
        payload_type,
    }
}

fn g711(codec: AudioCodec, payload_type: u8) -> AudioFormat {
    AudioFormat {
        codec,
        payload_type,
    }
}

// --- the fixtures themselves ---

/// Every address in a fixture is in a documentation range (RFC 5737), so nothing real can be in
/// one: a new fixture built from a log has to be scrubbed before it is added.
#[test]
fn every_address_in_a_fixture_is_a_documentation_address() {
    for (name, sdp) in ALL {
        for token in sdp.split(|c: char| c.is_whitespace() || c == '/') {
            let Ok(ip) = token.parse::<Ipv4Addr>() else {
                continue;
            };
            let [a, b, c, _] = ip.octets();
            assert!(
                matches!((a, b, c), (192, 0, 2) | (198, 51, 100) | (203, 0, 113)),
                "{name}: {ip} is not a documentation address"
            );
        }
    }
}

/// The log copy of an SDP (`redacted`) must drop every secret and address a fixture has: the same
/// function runs on the SDP that goes into problem reports.
#[test]
fn the_log_copy_of_each_fixture_holds_no_secret_and_no_address() {
    for (name, sdp) in ALL {
        let log = redacted(sdp);
        for line in sdp.lines() {
            for (prefix, what) in [("a=ice-pwd:", "password"), ("a=ice-ufrag:", "ufrag")] {
                if let Some(secret) = line.strip_prefix(prefix) {
                    assert!(
                        !log.contains(secret),
                        "{name}: the {what} is in the log copy"
                    );
                }
            }
            if let Some(key) = line
                .strip_prefix("a=crypto:")
                .and_then(|l| l.split("inline:").nth(1))
            {
                let key = key.split('|').next().unwrap();
                assert!(!log.contains(key), "{name}: an SDES key is in the log copy");
            }
        }
        for prefix in ["198.51.100.", "203.0.113.", "192.0.2."] {
            assert!(
                !log.contains(prefix),
                "{name}: an address is in the log copy"
            );
        }
        assert!(log.contains("a=ice-ufrag:<redacted>"), "{name}");
    }
}

// --- a native Teams desktop 1:1: first offer ---

#[test]
fn a_native_first_offer_is_audio_and_a_receive_only_camera() {
    assert_eq!(
        directions(NATIVE_OFFER),
        "audio_0 main-audio sendrecv 48210-48210, video_1 main-video recvonly 48211-48310"
    );
    assert_eq!(
        codecs(NATIVE_OFFER),
        "audio_0 SATINFB/SATIN/SILK/opus/G722/SIREN/G729/PCMU/PCMA/RED/CN/telephone-event, \
         video_1 X-MSAV1/rtx/X-H264UC/H264/H265v2/x-ulpfecuc"
    );
    // No `a=setup` (the native client states none); host, server reflexive and relay candidates,
    // two components each.
    assert_eq!(
        transport_summary(NATIVE_OFFER),
        "mid audio_0 ufrag #39b85d setup - candidates [relay udp, relay udp, host udp, host udp, \
         srflx udp, srflx udp, relay udp, relay udp]"
    );
}

#[test]
fn a_native_first_offer_gives_us_opus_and_g711_and_a_camera_we_only_receive() {
    // The native-only codecs (SATIN, SILK, SIREN, G729...) are not ours; Opus comes first.
    assert_eq!(
        audio_formats(NATIVE_OFFER),
        [
            opus(102),
            g711(AudioCodec::Pcmu, 0),
            g711(AudioCodec::Pcma, 8)
        ]
    );
    assert_eq!(audio_format(NATIVE_OFFER), Some(opus(102)));
    assert_eq!(video_mids(NATIVE_OFFER), ["video_1"]);
    assert!(send_capable_video_mids(NATIVE_OFFER).is_empty());
    assert_eq!(
        live_mid_of_role(NATIVE_OFFER, VideoRole::MainVideo).as_deref(),
        Some("video_1")
    );
    assert_eq!(
        live_role_direction(NATIVE_OFFER, VideoRole::MainVideo).as_deref(),
        Some("recvonly")
    );
    // No sharing line until they present.
    assert_eq!(
        mid_of_role(NATIVE_OFFER, VideoRole::ApplicationSharing),
        None
    );
    assert_eq!(
        non_audio_payload_types(NATIVE_OFFER),
        [99, 100, 107, 114, 115, 119, 122, 123, 125]
    );
}

// --- their share re-offer: appsharing_3 sendonly ---

#[test]
fn a_native_share_reoffer_adds_a_sendonly_sharing_line_and_idles_the_camera() {
    assert_eq!(
        directions(SHARE_REOFFER),
        "audio_0 main-audio sendrecv 48210-48210, video_1 main-video inactive 48211-48310, \
         - x-data declined, appsharing_3 applicationsharing-video sendonly 48411-48510"
    );
    assert_eq!(
        codecs(SHARE_REOFFER),
        "audio_0 opus/telephone-event, video_1 H264, - declined, \
         appsharing_3 X-MSAV1/rtx/X-H264UC/H264/H265v2/x-ulpfecuc"
    );
    // A re-offer states its role (`passive`) and a single peer reflexive candidate.
    assert_eq!(
        transport_summary(SHARE_REOFFER),
        "mid audio_0 ufrag #39b85d setup passive candidates [prflx udp]"
    );
    assert_eq!(video_mids(SHARE_REOFFER), ["video_1", "appsharing_3"]);
    assert_eq!(send_capable_video_mids(SHARE_REOFFER), ["appsharing_3"]);
    assert_eq!(
        live_mid_of_role(SHARE_REOFFER, VideoRole::ApplicationSharing).as_deref(),
        Some("appsharing_3")
    );
    assert_eq!(
        live_role_direction(SHARE_REOFFER, VideoRole::ApplicationSharing).as_deref(),
        Some("sendonly")
    );
    assert_eq!(
        live_role_direction(SHARE_REOFFER, VideoRole::MainVideo).as_deref(),
        Some("inactive")
    );
}

/// What we answer a line offered in each direction (we receive a share, and idle a camera).
#[test]
fn a_line_is_answered_in_the_direction_the_offer_allows() {
    assert_eq!(answer_direction("sendonly", "recvonly"), "recvonly");
    assert_eq!(answer_direction("sendonly", "sendrecv"), "recvonly");
    assert_eq!(answer_direction("inactive", "sendrecv"), "inactive");
    assert_eq!(answer_direction("recvonly", "sendrecv"), "sendonly");
    assert_eq!(answer_direction("sendrecv", "recvonly"), "recvonly");
}

#[test]
fn a_native_share_reoffer_is_read_into_webrtc_with_the_share_line_bundled() {
    let ours = from_teams_with(SHARE_REOFFER, &CAMERA_AND_SHARE, true).unwrap();
    let ours = lines(&ours);
    assert!(
        ours.contains(&"a=group:BUNDLE audio_0 video_1 appsharing_3"),
        "{ours:?}"
    );
    assert!(ours.contains(&"a=mid:appsharing_3"), "{ours:?}");
    // The declined data line is not handed to webrtc-rs.
    assert!(!ours.iter().any(|l| l.contains("x-data")), "{ours:?}");
    // webrtc-rs sees every offered line as one it may send on, and each line's first SSRC is
    // declared (Teams names only a range).
    assert!(!ours.contains(&"a=sendonly") && !ours.contains(&"a=inactive"));
    for ssrc in [48210, 48211, 48411] {
        assert!(
            ours.contains(&format!("a=ssrc:{ssrc} cname:{ssrc}").as_str()),
            "{ssrc} not declared: {ours:?}"
        );
    }
    assert!(ours.contains(&"a=msid:teams-48411 teams-48411"), "{ours:?}");
}

/// A native caller's share is asked for by an RTCP video source request: their sharing line,
/// at the first SSRC of its range and H.264's payload type. Their idle camera is not asked for.
#[test]
fn a_native_share_received_is_asked_for_at_its_first_ssrc() {
    let roles = CAMERA_AND_SHARE;
    let answer = direct_answer(
        &to_teams_answer_with(WEBRTC_ANSWER, SHARE_REOFFER, &roles),
        SHARE_REOFFER,
        false,
        false,
    );
    assert_eq!(
        source_request_lines(SHARE_REOFFER, &answer),
        [RequestedLine {
            mid: "appsharing_3".to_owned(),
            role: VideoRole::ApplicationSharing,
            ssrc: 48411,
            payload_type: 107,
        }]
    );
}

// --- their re-offer that adds data_2 ---

#[test]
fn a_native_reoffer_can_add_the_data_line_next_to_an_idle_camera() {
    assert_eq!(
        directions(DATA_REOFFER),
        "audio_0 main-audio sendrecv 48210-48210, video_1 main-video inactive 48211-48310, \
         data_2 data sendrecv 48311-48410"
    );
    assert_eq!(
        codecs(DATA_REOFFER),
        "audio_0 opus/telephone-event, video_1 H264, data_2 x-data/rtx"
    );
    assert_eq!(
        transport_summary(DATA_REOFFER),
        "mid audio_0 ufrag #39b85d setup active candidates [relay udp, relay udp, host udp, \
         host udp, srflx udp, srflx udp, relay udp, relay udp]"
    );
    // The data line has no video role: it is neither a video mid nor a payload type of audio.
    assert_eq!(video_mids(DATA_REOFFER), ["video_1"]);
    assert_eq!(non_audio_payload_types(DATA_REOFFER), [107, 126, 127]);
    assert_eq!(
        live_mid_of_role(DATA_REOFFER, VideoRole::ApplicationSharing),
        None
    );
}

/// With the data channel the `x-data` line becomes WebRTC's SCTP line; without it the line is
/// not handed to webrtc-rs and leaves the bundle.
#[test]
fn the_data_line_is_an_sctp_line_for_webrtc_only_when_the_session_has_data() {
    let roles = [VideoRole::MainVideo];
    let with = from_teams_with_data(DATA_REOFFER, &roles, true, true).unwrap();
    let with = lines(&with);
    assert!(
        with.contains(&"m=application 3480 UDP/DTLS/SCTP webrtc-datachannel"),
        "{with:?}"
    );
    assert!(with.contains(&"a=sctp-port:5000"), "{with:?}");
    assert!(with.contains(&"a=group:BUNDLE audio_0 video_1 data_2"));

    let without = from_teams_with(DATA_REOFFER, &roles, true).unwrap();
    let without = lines(&without);
    assert!(!without.iter().any(|l| l.starts_with("m=application")));
    assert!(without.contains(&"a=group:BUNDLE audio_0 video_1"));
}

/// Only a native client's offer with a live data line has its data line answered (the
/// `IRONTEAMS_P2P_DATA` experiment): not its re-offers with the line declined, nor a media
/// server's offers or answers, which carry one too.
#[test]
fn only_a_native_offer_with_a_live_data_line_is_a_native_data_offer() {
    assert!(native_data_offer(DATA_REOFFER));
    assert!(!native_data_offer(NATIVE_OFFER));
    assert!(!native_data_offer(SHARE_REOFFER));
    assert!(!native_data_offer(CLOSE_VIDEO_REOFFER));
    assert!(!native_data_offer(GROUP_RING_OFFER));
    assert!(!native_data_offer(OUTGOING_ANSWER));
}

// --- their re-offer that closes video ---

#[test]
fn a_native_reoffer_that_closes_the_camera_declines_it_and_keeps_the_share() {
    assert_eq!(
        directions(CLOSE_VIDEO_REOFFER),
        "audio_0 main-audio sendrecv 48210-48210, - video declined, - x-data declined, \
         appsharing_3 applicationsharing-video recvonly 48411-48510"
    );
    assert_eq!(
        codecs(CLOSE_VIDEO_REOFFER),
        "audio_0 opus/telephone-event, - declined, - declined, \
         appsharing_3 X-MSAV1/rtx/X-H264UC/H264/H265v2/x-ulpfecuc"
    );
    assert_eq!(
        transport_summary(CLOSE_VIDEO_REOFFER),
        "mid audio_0 ufrag #39b85d setup passive candidates [prflx udp]"
    );
}

/// A declined camera line names no camera: the live lookups skip it, so a share that follows
/// finds its own line, and nothing is asked for on a line they only receive on.
#[test]
fn a_declined_camera_line_is_no_camera_line() {
    assert_eq!(video_mids(CLOSE_VIDEO_REOFFER), ["appsharing_3"]);
    assert!(send_capable_video_mids(CLOSE_VIDEO_REOFFER).is_empty());
    assert_eq!(
        live_mid_of_role(CLOSE_VIDEO_REOFFER, VideoRole::MainVideo),
        None
    );
    assert_eq!(
        live_role_direction(CLOSE_VIDEO_REOFFER, VideoRole::MainVideo),
        None
    );
    assert_eq!(
        live_role_direction(CLOSE_VIDEO_REOFFER, VideoRole::ApplicationSharing).as_deref(),
        Some("recvonly")
    );
    let ours = from_teams_with(CLOSE_VIDEO_REOFFER, &CAMERA_AND_SHARE, true).unwrap();
    let ours = lines(&ours);
    assert!(
        ours.contains(&"a=group:BUNDLE audio_0 appsharing_3"),
        "{ours:?}"
    );
    assert!(!ours.iter().any(|l| l.contains("video_1")), "{ours:?}");
    let answer = direct_answer(
        &to_teams_answer_with(WEBRTC_ANSWER, CLOSE_VIDEO_REOFFER, &CAMERA_AND_SHARE),
        CLOSE_VIDEO_REOFFER,
        false,
        false,
    );
    assert!(source_request_lines(CLOSE_VIDEO_REOFFER, &answer).is_empty());
}

// --- the media server's group-ring offer ---

#[test]
fn a_group_ring_offer_has_a_gallery_of_ten_camera_lines_a_share_and_data() {
    assert_eq!(
        directions(GROUP_RING_OFFER),
        "1 main-audio sendrecv 7001-7001, 2 main-video sendrecv 7002-7101, \
         5 main-video sendrecv 7102-7201, 6 main-video sendrecv 7202-7301, \
         7 main-video sendrecv 7302-7401, 8 main-video sendrecv 7402-7501, \
         9 main-video sendrecv 7502-7601, 10 main-video sendrecv 7602-7701, \
         11 main-video sendrecv 7702-7801, 12 main-video sendrecv 7802-7901, \
         13 main-video sendrecv 7902-8001, 3 applicationsharing-video sendrecv 27002-27101, \
         4 data sendrecv 28002-28101"
    );
    let gallery = "H265v2/x-h264uc/H264/x-ulpfecuc/rtx";
    let expected = format!(
        "1 x-much3/x-much2/SATINFB/SATIN/SILK/OPUS/G722/SIREN/G729/PCMU/PCMA/RED/telephone-event/CN, \
         2 {gallery}, 5 {gallery}, 6 {gallery}, 7 {gallery}, 8 {gallery}, 9 {gallery}, \
         10 {gallery}, 11 {gallery}, 12 {gallery}, 13 {gallery}, \
         3 H265v2/x-h264uc/H264/AV1/x-ulpfecuc/rtx, 4 x-data/rtx"
    );
    assert_eq!(codecs(GROUP_RING_OFFER), expected);
    // A media server's offer states no `a=setup`, and each kind has its own credentials.
    assert_eq!(
        transport_summary(GROUP_RING_OFFER),
        "mid 1 ufrag #47f459 setup - candidates [relay udp, relay tcp-pass]"
    );
}

#[test]
fn a_group_ring_offer_names_the_camera_share_and_audio_we_take() {
    assert_eq!(
        video_mids(GROUP_RING_OFFER),
        ["2", "5", "6", "7", "8", "9", "10", "11", "12", "13", "3"]
    );
    assert_eq!(
        send_capable_video_mids(GROUP_RING_OFFER),
        video_mids(GROUP_RING_OFFER)
    );
    assert_eq!(
        live_mid_of_role(GROUP_RING_OFFER, VideoRole::MainVideo).as_deref(),
        Some("2")
    );
    assert_eq!(
        live_mid_of_role(GROUP_RING_OFFER, VideoRole::ApplicationSharing).as_deref(),
        Some("3")
    );
    assert_eq!(
        audio_formats(GROUP_RING_OFFER),
        [
            opus(111),
            g711(AudioCodec::Pcmu, 0),
            g711(AudioCodec::Pcma, 8)
        ]
    );
    assert_eq!(audio_format(GROUP_RING_OFFER), Some(opus(111)));
}

/// Of the gallery only the camera line and the share line go to webrtc-rs, on the audio
/// transport (each kind's own credentials would be "multiple conflicting ice-ufrag values").
#[test]
fn a_group_ring_offer_keeps_audio_camera_and_share_on_the_audio_transport() {
    let ours = from_teams_with(GROUP_RING_OFFER, &CAMERA_AND_SHARE, true).unwrap();
    let ours = lines(&ours);
    assert!(ours.contains(&"a=group:BUNDLE 1 2 3"), "{ours:?}");
    assert!(
        !ours
            .iter()
            .any(|l| l.contains("vIdE") || l.contains("sHaR")),
        "{ours:?}"
    );
    assert_eq!(
        ours.iter().filter(|l| **l == "a=ice-ufrag:aUdI").count(),
        3,
        "{ours:?}"
    );
    for ssrc in [7001, 7002, 27002] {
        assert!(
            ours.contains(&format!("a=ssrc:{ssrc} cname:{ssrc}").as_str()),
            "{ssrc} not declared: {ours:?}"
        );
    }
    assert_eq!(
        ours.iter().filter(|l| l.starts_with("m=video")).count(),
        2,
        "the other nine gallery lines are not handed to webrtc-rs"
    );
}

// --- the media server's answer to our outgoing 1:1 ---

#[test]
fn the_media_server_answers_our_outgoing_offer_line_by_line() {
    assert_eq!(
        directions(OUTGOING_ANSWER),
        "0 main-audio sendrecv 52100-52100, 1 main-video sendonly 52101-52200, \
         2 applicationsharing-video sendonly 52201-52300, 3 data sendrecv 52301-52400"
    );
    assert_eq!(
        codecs(OUTGOING_ANSWER),
        "0 OPUS/PCMU/PCMA/telephone-event, 1 H264, 2 H264, 3 x-data/rtx"
    );
    assert_eq!(
        transport_summary(OUTGOING_ANSWER),
        "mid 0 ufrag #e049f5 setup passive candidates [relay udp, relay tcp-pass, relay udp, \
         relay tcp-pass]"
    );
    assert_eq!(
        audio_formats(OUTGOING_ANSWER),
        [
            opus(102),
            g711(AudioCodec::Pcmu, 0),
            g711(AudioCodec::Pcma, 8)
        ]
    );
    assert_eq!(video_mids(OUTGOING_ANSWER), ["1", "2"]);
    assert_eq!(send_capable_video_mids(OUTGOING_ANSWER), ["1", "2"]);
    assert_eq!(
        live_role_direction(OUTGOING_ANSWER, VideoRole::ApplicationSharing).as_deref(),
        Some("sendonly")
    );
}

/// The answer is read as it stands (a media server's answer is not an offer: no direction is
/// rewritten), keeps only its UDP RTP candidates, and the bundle is the audio line's transport.
#[test]
fn the_media_server_s_answer_is_read_into_webrtc_with_udp_candidates_only() {
    let ours = from_teams_with(OUTGOING_ANSWER, &CAMERA_AND_SHARE, false).unwrap();
    let ours = lines(&ours);
    assert!(ours.contains(&"a=group:BUNDLE 0 1 2"), "{ours:?}");
    assert!(ours.contains(&"a=sendonly"), "{ours:?}");
    assert!(ours.contains(&"a=setup:passive"), "{ours:?}");
    let candidates: Vec<&&str> = ours
        .iter()
        .filter(|l| l.starts_with("a=candidate:"))
        .collect();
    assert_eq!(candidates.len(), 2, "{candidates:?}");
    assert!(
        candidates.iter().all(|c| c.contains(" udp ")),
        "{candidates:?}"
    );
    for ssrc in [52100, 52101, 52201] {
        assert!(
            ours.contains(&format!("a=ssrc:{ssrc} cname:{ssrc}").as_str()),
            "{ssrc} not declared: {ours:?}"
        );
    }
}
