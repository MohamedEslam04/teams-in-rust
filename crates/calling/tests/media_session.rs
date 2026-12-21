//! A `MediaSession` negotiating against Teams-shaped SDP, offline (host candidates only, nothing
//! is ever dialled).

use calling::media::codec::{AudioCodec, AudioFormat};
use calling::media::sdp::{
    direct_answer, has_live_data_line, source_request_lines, with_role_direction,
};
use calling::media::{MediaOptions, MediaSession};
use calling::video::VideoRole;

const P2P_OFFER: &str = include_str!("fixtures/media/teams_p2p_offer.sdp");
const NATIVE_OFFER: &str = include_str!("fixtures/media/teams_native_ngc05_offer.sdp");
const WEB_OFFER: &str = include_str!("fixtures/media/teams_web_offer.sdp");
const MEETING_ANSWER: &str = include_str!("fixtures/media/teams_meeting_answer.sdp");
const MEETING_REOFFER: &str = include_str!("fixtures/media/teams_meeting_reoffer.sdp");
const FULL_REOFFER: &str = include_str!("fixtures/media/teams_meeting_full_reoffer.sdp");
/// A native caller's first 1:1 offer, and its re-offer that adds the data line `data_2`
/// (`tests/fixtures/sdp/README.md`; same ICE credentials, so one session takes both).
const NATIVE_FIRST_OFFER: &str = include_str!("fixtures/sdp/native_ngc05_offer_audio_video.sdp");
const NATIVE_DATA_REOFFER: &str = include_str!("fixtures/sdp/native_data_reoffer.sdp");

fn local() -> MediaOptions {
    MediaOptions {
        udp_addrs: vec!["127.0.0.1:0".into()],
        ..Default::default()
    }
}

fn section_lines(sdp: &str) -> Vec<&str> {
    sdp.split("\r\n").filter(|l| !l.is_empty()).collect()
}

#[tokio::test]
async fn offer_is_complete_and_in_the_teams_dialect() {
    let (session, _events) = MediaSession::with_options(vec![], local()).await.unwrap();
    let offer = session.create_offer().await.unwrap();
    let l = section_lines(&offer);
    let m = l
        .iter()
        .find(|x| x.starts_with("m=audio "))
        .expect("audio line");
    assert!(m.contains(" RTP/SAVP "), "{m}");
    assert!(m.split(' ').nth(3).is_some_and(|pt| pt == "111"), "{m}");
    // Opus first, then G.711 for the endpoints that take nothing else (Teams voicemail), and
    // DTMF.
    assert_eq!(m.splitn(4, ' ').nth(3), Some("111 0 8 101"), "{m}");
    assert!(l.contains(&"a=rtpmap:111 opus/48000/2"));
    assert!(l.contains(&"a=fmtp:111 minptime=10;useinbandfec=1"));
    assert!(l.contains(&"a=rtpmap:0 PCMU/8000"), "{offer}");
    assert!(l.contains(&"a=rtpmap:8 PCMA/8000"), "{offer}");
    assert!(l.contains(&"a=rtpmap:101 telephone-event/8000"), "{offer}");
    assert!(l.contains(&"a=fmtp:101 0-16"), "{offer}");
    assert!(l.contains(&"a=setup:actpass"));
    assert!(l.iter().any(|x| x.starts_with("a=fingerprint:sha-256 ")));
    assert!(l.contains(&"a=label:main-audio"));
    assert!(l.iter().any(|x| x.starts_with("a=x-ssrc-range:")));
    // Non-trickle: the candidates are inside the one blob.
    assert!(
        l.iter()
            .any(|x| x.starts_with("a=candidate:") && x.contains("127.0.0.1")),
        "{offer}"
    );
    session.close().await.unwrap();
}

#[tokio::test]
async fn answers_a_native_teams_p2p_offer() {
    let (session, _events) = MediaSession::with_options(vec![], local()).await.unwrap();
    let answer = session.accept_offer(P2P_OFFER).await.unwrap();
    let l = section_lines(&answer);
    let audio = l
        .iter()
        .find(|x| x.starts_with("m=audio "))
        .unwrap_or_else(|| panic!("no audio line in {answer}"));
    assert!(audio.contains(" RTP/SAVP "), "{audio}");
    // Opus is 102 in a desktop client's offer (111 is SIREN there): the answer follows it.
    assert_eq!(audio.split(' ').nth(3), Some("102"), "{answer}");
    // Opus and the keypad's telephone-event (as a browser answers): the offer's PCMU/PCMA are
    // not answered.
    assert_eq!(audio.splitn(4, ' ').nth(3), Some("102 101"), "{answer}");
    assert_eq!(
        session.audio_format(),
        Some(AudioFormat {
            codec: AudioCodec::Opus,
            payload_type: 102
        })
    );
    assert!(l.contains(&"a=rtpmap:102 opus/48000/2"), "{answer}");
    assert!(l.contains(&"a=mid:audio_0"));
    // The offer states no `a=setup`, so the native offerer is `active` (RFC 4145 §4.1) and we
    // are the DTLS server. An `active` answer was refused live (406/4122 `FinalAnswerError`).
    assert!(l.contains(&"a=setup:passive"), "{answer}");
    assert!(!l.contains(&"a=setup:active"), "{answer}");
    assert!(l.iter().any(|x| x.starts_with("a=candidate:")));
    // The video line is declined: port 0.
    assert!(l.iter().any(|x| x.starts_with("m=video 0 ")), "{answer}");
    session.close().await.unwrap();
}

#[tokio::test]
async fn answers_a_native_ngc05_offer_on_its_named_mids() {
    // The offer every refused answer (406/4122 `FinalAnswerError`, live 2026-11-25 and
    // 2026-11-30) was given, answered as the GUI does: a camera and a sharing line in the
    // session, the answer through `direct_answer` with the camera off.
    let options = MediaOptions {
        video: vec![VideoRole::MainVideo, VideoRole::ApplicationSharing],
        ..local()
    };
    let (session, _events) = MediaSession::with_options(vec![], options).await.unwrap();
    let answer = session.accept_offer(NATIVE_OFFER).await.unwrap();
    let wire = direct_answer(&answer, NATIVE_OFFER, false, false);
    let l = section_lines(&wire);
    let mids: Vec<&str> = l.iter().filter_map(|x| x.strip_prefix("a=mid:")).collect();
    assert_eq!(mids, ["audio_0", "video_1"], "{wire}");
    assert!(l.contains(&"a=group:BUNDLE audio_0 video_1"), "{wire}");
    // The camera line is answered (not declined) and, offered `recvonly` with our camera off,
    // `inactive`, as the live log showed.
    assert!(
        l.iter()
            .any(|x| x.starts_with("m=video ") && !x.starts_with("m=video 0 ")),
        "{wire}"
    );
    assert!(l.contains(&"a=label:main-video"), "{wire}");
    assert!(l.contains(&"a=inactive"), "{wire}");
    // No `a=setup` in the offer: we are the DTLS server, keyed with DTLS only.
    assert!(l.contains(&"a=setup:passive"), "{wire}");
    assert!(!l.contains(&"a=setup:active"), "{wire}");
    assert!(!l.iter().any(|x| x.starts_with("a=crypto:")), "{wire}");
    // Kept for the log of a refusal.
    assert_eq!(session.answered(), None);
    session.set_answered(NATIVE_OFFER, &wire);
    assert_eq!(session.answered(), Some((NATIVE_OFFER.to_owned(), wire)));
    session.close().await.unwrap();
}

/// The sharing line a native caller adds once it presents (live 2026-12-06): `appsharing_3`
/// `sendonly` with the camera line's codecs and larger caps, on the bundled transport (no
/// candidates of its own).
const NATIVE_SHARE_LINE: &str = "m=video 3480 RTP/SAVP 119 100 122 125 107 99 114 115 123
c=IN IP4 192.0.2.1
a=x-ssrc-range:32549-32648
a=rtcp-fb:* x-message app send:src,x-pli recv:src,x-pli
a=rtcp-fb:* nack
a=rtcp-fb:* nack pli
a=rtcp-fb:* goog-remb
a=rtcp-fb:* transport-cc
a=rtcp-rsize
a=label:applicationsharing-video
a=x-source:applicationsharing-video
a=ice-ufrag:eP7I
a=ice-pwd:abcdefghijklmnopqrstuvwx
a=fingerprint:sha-256 AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99
a=rtcp:3481
a=mid:appsharing_3
a=sendonly
a=rtpmap:119 X-MSAV1/90000
a=rtpmap:100 rtx/90000
a=fmtp:100 apt=119
a=rtpmap:122 X-H264UC/90000
a=fmtp:122 packetization-mode=1;mst-mode=NI-TC
a=rtpmap:125 rtx/90000
a=fmtp:125 apt=122
a=rtpmap:107 H264/90000
a=fmtp:107 profile-level-id=42C02A;packetization-mode=1;max-mbps=30600;max-fs=8160;max-br=3333;max-fps=375
a=rtpmap:99 rtx/90000
a=fmtp:99 apt=107
a=rtpmap:114 H265v2/90000
a=rtpmap:115 rtx/90000
a=fmtp:115 apt=114
a=rtpmap:123 x-ulpfecuc/90000
a=rtcp-mux
";

/// The native caller's re-offer once it shares, on the call `NATIVE_OFFER` started: the camera
/// line `inactive`, the data line it dropped (port 0, no mid), then [`NATIVE_SHARE_LINE`], with
/// `bundle` as its BUNDLE group (the live log names the lines, not the group).
fn native_share_reoffer(bundle: &str) -> String {
    let mut sdp = NATIVE_OFFER
        .replace(
            "a=group:BUNDLE audio_0 video_1",
            &format!("a=group:BUNDLE {bundle}"),
        )
        .replace("a=recvonly", "a=inactive");
    if !sdp.ends_with('\n') {
        sdp.push('\n');
    }
    sdp.push_str("m=x-data 0 RTP/SAVP 127 126\nc=IN IP4 0.0.0.0\n");
    sdp.push_str(NATIVE_SHARE_LINE);
    sdp
}

/// The section of `sdp` with `a=mid:<mid>`.
fn section_of<'a>(sdp: &'a str, mid: &str) -> Vec<&'a str> {
    let lines = section_lines(sdp);
    let mut out: Vec<&str> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for line in lines {
        if line.starts_with("m=") {
            if current.contains(&format!("a=mid:{mid}").as_str()) {
                out = current;
            }
            current = Vec::new();
        }
        current.push(line);
    }
    if current.contains(&format!("a=mid:{mid}").as_str()) {
        out = current;
    }
    out
}

/// A native caller of an incoming 1:1 call shares its screen: its re-offer adds a `sendonly`
/// sharing line, which our answer must take `recvonly` (live 2026-12-06 it was declined, and the
/// share never showed). Answered as the GUI does (`direct_answer`, camera off, not sharing).
async fn answers_a_native_share_reoffer(bundle: &str) {
    let options = MediaOptions {
        video: vec![VideoRole::MainVideo, VideoRole::ApplicationSharing],
        ..local()
    };
    let (session, _events) = MediaSession::with_options(vec![], options).await.unwrap();
    session.accept_offer(NATIVE_OFFER).await.unwrap();
    let reoffer = native_share_reoffer(bundle);
    let answer = session.accept_offer(&reoffer).await.unwrap();
    let wire = direct_answer(&answer, &reoffer, false, false);
    let share = section_of(&wire, "appsharing_3");
    assert!(!share.is_empty(), "{wire}");
    assert!(!share[0].starts_with("m=video 0 "), "declined: {wire}");
    assert!(share.contains(&"a=recvonly"), "{wire}");
    assert!(
        share.contains(&"a=label:applicationsharing-video"),
        "{wire}"
    );
    assert!(share.iter().any(|l| l.ends_with(" H264/90000")), "{wire}");
    // As the web client answers every video line (live 2026-12-14: the share sent no packet to
    // an answer without it).
    assert!(
        share.contains(&"a=x-signaling-fb:* x-message app send:src recv:src,vc"),
        "{wire}"
    );
    let bundle_line = section_lines(&wire)
        .into_iter()
        .find(|l| l.starts_with("a=group:BUNDLE "))
        .unwrap_or_default();
    assert!(
        bundle_line.split(' ').any(|m| m == "appsharing_3"),
        "{wire}"
    );
    // A native sender sends once asked by an RTCP video source request (live 2026-12-15: no
    // packet without one): the answer declares we send them, and the share is the line asked
    // for, at the first SSRC of its range, in the H.264 payload type webrtc-rs took.
    assert!(
        share.contains(&"a=rtcp-fb:* x-message app send:src recv:src"),
        "{wire}"
    );
    assert!(share.contains(&"a=rtcp-rsize"), "{wire}");
    let asked = source_request_lines(&reoffer, &wire);
    assert_eq!(asked.len(), 1, "{asked:?} {wire}");
    assert_eq!(asked[0].mid, "appsharing_3");
    assert_eq!(asked[0].role, VideoRole::ApplicationSharing);
    assert_eq!(asked[0].ssrc, 32549);
    let h264 = format!("a=rtpmap:{} H264/90000", asked[0].payload_type);
    assert!(share.contains(&h264.as_str()), "{asked:?} {wire}");
    // Not connected: the request's copies go nowhere, and closing stops them.
    session.request_video_sources(&reoffer, &wire);
    // The camera line and the dropped data line stay as they were.
    let camera = section_of(&wire, "video_1");
    assert!(!camera[0].starts_with("m=video 0 "), "{wire}");
    assert!(wire.contains("m=x-data 0 "), "{wire}");
    session.close().await.unwrap();
}

/// Our answer (as it goes on the wire) to the native caller's re-offer that adds `data_2`, on a
/// session answered its first offer, with [`MediaOptions::native_data`] on or off.
async fn answer_to_native_data_reoffer(native_data: bool) -> (String, Option<String>) {
    let options = MediaOptions {
        video: vec![VideoRole::MainVideo, VideoRole::ApplicationSharing],
        native_data,
        ..local()
    };
    let (session, _events) = MediaSession::with_options(vec![], options).await.unwrap();
    session.accept_offer(NATIVE_FIRST_OFFER).await.unwrap();
    let answer = session.accept_offer(NATIVE_DATA_REOFFER).await.unwrap();
    let wire = direct_answer(&answer, NATIVE_DATA_REOFFER, false, false);
    // With the data line taken, our next re-offer (a share, a hold) carries it too.
    let reoffer = if native_data {
        Some(session.create_offer().await.unwrap())
    } else {
        None
    };
    session.close().await.unwrap();
    (wire, reoffer)
}

fn bundle_of(sdp: &str) -> Vec<&str> {
    section_lines(sdp)
        .into_iter()
        .find_map(|l| l.strip_prefix("a=group:BUNDLE "))
        .unwrap_or_default()
        .split(' ')
        .collect()
}

/// Live 2026-12-21 (and every failing share since 12-09): a native caller re-offers `data_2`
/// (`m=x-data`, SCTP) and we declined it; its share's sender never sent. With
/// `IRONTEAMS_P2P_DATA` on, the line is answered live, as Teams' `x-data` SCTP line, in the
/// BUNDLE.
#[tokio::test]
async fn answers_a_native_caller_s_data_line_with_sctp_when_switched_on() {
    let (wire, reoffer) = answer_to_native_data_reoffer(true).await;
    let data = section_of(&wire, "data_2");
    assert!(!data.is_empty(), "{wire}");
    assert!(data[0].starts_with("m=x-data "), "{wire}");
    assert!(!data[0].starts_with("m=x-data 0 "), "declined: {wire}");
    assert!(data.contains(&"a=x-data-protocol:sctp"), "{wire}");
    assert!(bundle_of(&wire).contains(&"data_2"), "{wire}");
    assert!(has_live_data_line(&wire), "{wire}");
    // The other lines are answered as before.
    let audio = section_of(&wire, "audio_0");
    assert!(!audio[0].starts_with("m=audio 0 "), "{wire}");
    let camera = section_of(&wire, "video_1");
    assert!(!camera[0].starts_with("m=video 0 "), "{wire}");
    let reoffer = reoffer.unwrap();
    assert!(has_live_data_line(&reoffer), "{reoffer}");
    assert!(bundle_of(&reoffer).contains(&"data_2"), "{reoffer}");
}

/// `IRONTEAMS_P2P_DATA=0`: the data line is declined as before (a port-0 stub, out of the
/// BUNDLE).
#[tokio::test]
async fn declines_a_native_caller_s_data_line_when_switched_off() {
    let (wire, _) = answer_to_native_data_reoffer(false).await;
    let data = section_of(&wire, "data_2");
    assert!(data[0].starts_with("m=x-data 0 "), "{wire}");
    assert!(!bundle_of(&wire).contains(&"data_2"), "{wire}");
    assert!(!has_live_data_line(&wire), "{wire}");
}

#[tokio::test]
async fn takes_a_native_caller_s_share_listed_in_its_bundle() {
    answers_a_native_share_reoffer("audio_0 video_1 appsharing_3").await;
}

#[tokio::test]
async fn takes_a_native_caller_s_share_its_bundle_does_not_list() {
    answers_a_native_share_reoffer("audio_0 video_1").await;
}

/// Our share on a 1:1 call a native caller placed (its offer has `audio_0` and `video_1`, no
/// sharing line): the re-offer adds our sharing line after the caller's, on its own mid, with
/// its own range, and the camera line stays. Live 2026-12-15 the re-offer went without it and
/// the caller declined its video. Once answered, the next re-offer keeps it on the same mid.
#[tokio::test]
async fn our_share_on_a_native_call_adds_a_sharing_line() {
    let options = MediaOptions {
        video: vec![VideoRole::MainVideo, VideoRole::ApplicationSharing],
        ..local()
    };
    let (session, _events) = MediaSession::with_options(vec![], options.clone())
        .await
        .unwrap();
    session.accept_offer(NATIVE_OFFER).await.unwrap();
    let ours = session.create_offer().await.unwrap();
    let share = with_role_direction(&ours, VideoRole::ApplicationSharing, "sendonly");
    let mids: Vec<String> = section_lines(&share)
        .iter()
        .filter_map(|x| x.strip_prefix("a=mid:"))
        .map(str::to_owned)
        .collect();
    assert_eq!(mids.len(), 3, "{share}");
    assert_eq!(mids[..2], ["audio_0", "video_1"], "{share}");
    let line = section_of(&share, &mids[2]);
    assert!(
        line[0].starts_with("m=video ") && !line[0].starts_with("m=video 0 "),
        "{share}"
    );
    assert!(
        line.contains(&"a=label:applicationsharing-video"),
        "{share}"
    );
    assert!(line.contains(&"a=sendonly"), "{share}");
    assert!(
        line.iter()
            .any(|l| l.starts_with("a=msid:applicationsharing-video ")),
        "the screen goes out on the sharing line: {share}"
    );
    let range = |s: &[&str]| {
        s.iter()
            .find_map(|l| l.strip_prefix("a=x-ssrc-range:"))
            .map(str::to_owned)
    };
    let camera = section_of(&share, "video_1");
    assert!(camera.contains(&"a=label:main-video"), "{share}");
    assert!(!camera[0].starts_with("m=video 0 "), "{share}");
    assert!(range(&line).is_some_and(|r| r != "1-1"), "{share}");
    assert_ne!(range(&line), range(&camera), "{share}");
    let bundle = section_lines(&share)
        .into_iter()
        .find(|l| l.starts_with("a=group:BUNDLE "))
        .unwrap_or_default();
    assert!(bundle.split(' ').any(|m| m == mids[2]), "{share}");
    // The caller answers it (a session of ours stands in for it); the next re-offer keeps the
    // line on its mid.
    let (peer, _peer_events) = MediaSession::with_options(vec![], options).await.unwrap();
    let answer = peer.accept_offer(&share).await.unwrap();
    session.set_answer(&answer).await.unwrap();
    let again = session.create_offer().await.unwrap();
    let again_mids: Vec<String> = section_lines(&again)
        .iter()
        .filter_map(|x| x.strip_prefix("a=mid:"))
        .map(str::to_owned)
        .collect();
    assert_eq!(again_mids, mids, "{again}");
    assert_eq!(
        session.video_mid(VideoRole::ApplicationSharing).await,
        Some(mids[2].clone())
    );
    peer.close().await.unwrap();
    session.close().await.unwrap();
}

#[tokio::test]
async fn answers_a_teams_web_offer() {
    let (session, _events) = MediaSession::with_options(vec![], local()).await.unwrap();
    let answer = session.accept_offer(WEB_OFFER).await.unwrap();
    let l = section_lines(&answer);
    let audio = l.iter().find(|x| x.starts_with("m=audio ")).unwrap();
    assert_eq!(audio.split(' ').nth(3), Some("111"), "{answer}");
    // Opus and telephone-event/8000 once (the offer's 48000 one is not answered).
    assert_eq!(audio.splitn(4, ' ').nth(3), Some("111 126"), "{answer}");
    assert!(l.contains(&"a=label:main-audio"));
    session.close().await.unwrap();
}

/// Our audio line offers RFC 6464 audio levels as the web client's does (`a=extmap:1
/// urn:ietf:params:rtp-hdrext:ssrc-audio-level`), and an answer keeps the id the offer chose: a
/// media server can read from it who is speaking. Without it a muted IronTeams showed the
/// speaking ring in a meeting (live 2026-11-30).
#[tokio::test]
async fn the_audio_line_offers_and_answers_audio_levels() {
    const AUDIO_LEVEL: &str = " urn:ietf:params:rtp-hdrext:ssrc-audio-level";
    let (session, _events) = MediaSession::with_options(vec![], local()).await.unwrap();
    let offer = session.create_offer().await.unwrap();
    assert!(
        section_lines(&offer)
            .iter()
            .any(|l| l.starts_with("a=extmap:") && l.ends_with(AUDIO_LEVEL)),
        "{offer}"
    );
    session.close().await.unwrap();

    let (session, _events) = MediaSession::with_options(vec![], local()).await.unwrap();
    let answer = session.accept_offer(WEB_OFFER).await.unwrap();
    let want = format!("a=extmap:1{AUDIO_LEVEL}");
    assert!(section_lines(&answer).contains(&want.as_str()), "{answer}");
    session.close().await.unwrap();
}

#[tokio::test]
async fn takes_a_teams_media_server_answer() {
    let (session, _events) = MediaSession::with_options(vec![], local()).await.unwrap();
    session.create_offer().await.unwrap();
    assert_eq!(session.audio_format(), None, "nothing negotiated yet");
    session.set_answer(MEETING_ANSWER).await.unwrap();
    // The answer lists G.711 too, after Opus: Opus it is.
    assert_eq!(
        session.audio_format(),
        Some(AudioFormat {
            codec: AudioCodec::Opus,
            payload_type: 111
        })
    );
    session.close().await.unwrap();
}

#[tokio::test]
async fn rejects_garbage() {
    let (session, _events) = MediaSession::with_options(vec![], local()).await.unwrap();
    assert!(session.accept_offer("hello").await.is_err());
    session.close().await.unwrap();
}

#[tokio::test]
async fn answers_repeated_service_renegotiations_with_stubs() {
    let (session, _events) = MediaSession::with_options(vec![], local()).await.unwrap();
    session.create_offer().await.unwrap();
    session.set_answer(MEETING_ANSWER).await.unwrap();
    // The service renegotiates every few seconds on the running call.
    for _ in 0..3 {
        let answer = session.accept_offer(MEETING_REOFFER).await.unwrap();
        let m: Vec<&str> = section_lines(&answer)
            .into_iter()
            .filter(|l| l.starts_with("m="))
            .collect();
        assert_eq!(m.len(), 3, "{answer}");
        assert!(
            m[0].starts_with("m=audio ") && !m[0].starts_with("m=audio 0 "),
            "{answer}"
        );
        assert_eq!(m[1], "m=video 0 RTP/SAVP 34");
        assert_eq!(m[2], "m=x-data 0 RTP/SAVP 34");
        assert!(answer.contains("a=mid:4\r\na=label:data\r\n"), "{answer}");
        assert!(answer.contains("a=candidate:"), "{answer}");
    }
    session.close().await.unwrap();
}

#[tokio::test]
async fn answers_the_full_meeting_offer_on_a_fresh_session() {
    let (session, _events) = MediaSession::with_options(vec![], local()).await.unwrap();
    let answer = session.accept_offer(FULL_REOFFER).await.unwrap();
    let l = section_lines(&answer);
    let m: Vec<&str> = l.iter().copied().filter(|x| x.starts_with("m=")).collect();
    assert_eq!(m.len(), 13, "{answer}");
    assert!(
        // Opus and the keypad's telephone-event, both offered by the conference.
        m[0].starts_with("m=audio ") && m[0].ends_with(" RTP/SAVP 111 101"),
        "{answer}"
    );
    assert!(!m[0].starts_with("m=audio 0 "));
    assert!(m[1..12].iter().all(|x| *x == "m=video 0 RTP/SAVP 34"));
    assert_eq!(m[12], "m=x-data 0 RTP/SAVP 34");
    let mids: Vec<&str> = l.iter().filter_map(|x| x.strip_prefix("a=mid:")).collect();
    assert_eq!(
        mids,
        [
            "1", "2", "5", "6", "7", "8", "9", "10", "11", "12", "13", "3", "4"
        ]
    );
    assert!(l.contains(&"a=group:BUNDLE 1"), "{answer}");
    assert!(l.iter().any(|x| x.starts_with("a=candidate:")));
    session.close().await.unwrap();
}

#[tokio::test]
async fn tells_a_restarting_offer_from_a_renegotiation() {
    let (session, _events) = MediaSession::with_options(vec![], local()).await.unwrap();
    // Nothing negotiated yet: any offer is a first offer, not a restart.
    assert!(!session.offer_restarts(FULL_REOFFER).await);
    session.create_offer().await.unwrap();
    session.set_answer(MEETING_ANSWER).await.unwrap();
    // Same audio mid and ufrag: answer on this session.
    assert!(!session.offer_restarts(MEETING_REOFFER).await);
    // Audio mid 0 -> 1 and a new ufrag: a new session.
    assert!(session.offer_restarts(FULL_REOFFER).await);
    assert!(
        session
            .offer_restarts(&MEETING_REOFFER.replace("ice-ufrag:tEsT", "ice-ufrag:nEwU"))
            .await
    );
    session.close().await.unwrap();
}
