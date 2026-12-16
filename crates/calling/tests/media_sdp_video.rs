//! The SDP rewrites for a session with video lines (screen share; the camera later): which
//! sections webrtc-rs is given, how a media server's re-offer is bundled onto the audio transport,
//! and the directions and labels Teams sees.

use calling::media::sdp::{
    RequestedLine, answer_direction, bundle_summary, direct_answer, directions, from_teams,
    from_teams_with, live_role_direction, mid_of_role, non_audio_payload_types,
    share_outside_bundle, source_request_lines, source_stream_ids, to_teams_answer_with,
    to_teams_offer, to_teams_reoffer, with_role_direction,
};
use calling::video::VideoRole;

/// The media servers' re-offer after a lobby admission (shape from a live ironteams run).
const FULL_REOFFER: &str = include_str!("fixtures/media/teams_meeting_full_reoffer.sdp");
const SHARE: &[VideoRole] = &[VideoRole::ApplicationSharing];

fn sections(sdp: &str) -> Vec<Vec<&str>> {
    let mut out: Vec<Vec<&str>> = Vec::new();
    for line in sdp.lines().filter(|l| !l.is_empty()) {
        if line.starts_with("m=") {
            out.push(vec![line]);
        } else if let Some(s) = out.last_mut() {
            s.push(line);
        }
    }
    out
}

fn value<'a>(section: &[&'a str], name: &str) -> Option<&'a str> {
    section
        .iter()
        .find_map(|l| l.strip_prefix(&format!("a={name}:")))
}

fn has(section: &[&str], line: &str) -> bool {
    section.contains(&line)
}

#[test]
fn audio_only_sessions_still_drop_every_video_line() {
    let browser = from_teams(FULL_REOFFER).unwrap();
    assert!(
        sections(&browser)
            .iter()
            .all(|s| s[0].starts_with("m=audio"))
    );
}

#[test]
fn a_share_session_keeps_audio_and_the_first_sharing_line_only() {
    let browser = from_teams_with(FULL_REOFFER, SHARE, true).unwrap();
    let kept = sections(&browser);
    assert_eq!(kept.len(), 2, "{browser}");
    assert!(kept[0][0].starts_with("m=audio"));
    assert!(kept[1][0].starts_with("m=video"));
    assert_eq!(value(&kept[1], "label"), Some("applicationsharing-video"));
    assert_eq!(value(&kept[1], "mid"), Some("3"));
    assert!(browser.contains("a=group:BUNDLE 1 3\r\n"), "{browser}");
}

/// webrtc-rs declines every offered line its BUNDLE group leaves out, and a native caller's
/// share re-offer (live 2026-12-06) added its sharing line, which was declined: a kept live line
/// joins the group; a line not kept or declined does not.
#[test]
fn a_kept_line_the_offer_s_bundle_leaves_out_joins_it() {
    let offer = FULL_REOFFER.replace(
        "a=group:BUNDLE 1 2 5 6 7 8 9 10 11 12 13 3 4",
        "a=group:BUNDLE 1 2 5 6 7 8 9 10 11 12 13 4",
    );
    let browser = from_teams_with(&offer, SHARE, true).unwrap();
    assert!(browser.contains("a=group:BUNDLE 1 3\r\n"), "{browser}");
    let audio_only = from_teams_with(&offer, &[], true).unwrap();
    assert!(audio_only.contains("a=group:BUNDLE 1\r\n"), "{audio_only}");
}

#[test]
fn the_sharing_line_is_bundled_onto_the_audio_transport() {
    let browser = from_teams_with(FULL_REOFFER, SHARE, true).unwrap();
    let kept = sections(&browser);
    let audio_ufrag = value(&kept[0], "ice-ufrag").unwrap();
    assert_eq!(value(&kept[1], "ice-ufrag"), Some(audio_ufrag));
    assert_eq!(value(&kept[1], "ice-pwd"), value(&kept[0], "ice-pwd"));
    assert!(
        !kept[1].iter().any(|l| l.starts_with("a=candidate:")),
        "the sharing transport's own candidates go"
    );
    assert!(!kept[1].iter().any(|l| l.starts_with("a=rtcp:")));
    assert!(kept[0].iter().any(|l| l.starts_with("a=candidate:")));
}

#[test]
fn a_sendonly_sharing_offer_is_read_as_sendrecv_so_we_can_send_later() {
    let browser = from_teams_with(FULL_REOFFER, SHARE, true).unwrap();
    let share = &sections(&browser)[1];
    assert!(has(share, "a=sendrecv"), "{share:?}");
    assert!(!has(share, "a=sendonly"));
    // An answer is taken as it is.
    let answer = from_teams_with(FULL_REOFFER, SHARE, false).unwrap();
    assert!(has(&sections(&answer)[1], "a=sendonly"));
}

#[test]
fn the_camera_role_takes_the_first_main_video_line() {
    let browser = from_teams_with(FULL_REOFFER, &[VideoRole::MainVideo], true).unwrap();
    let kept = sections(&browser);
    assert_eq!(kept.len(), 2);
    assert_eq!(value(&kept[1], "mid"), Some("2"));
    assert_eq!(value(&kept[1], "label"), Some("main-video"));
}

fn ssrc_lines(section: &[&str]) -> Vec<String> {
    section
        .iter()
        .filter(|l| l.starts_with("a=ssrc:"))
        .map(|l| (*l).to_owned())
        .collect()
}

#[test]
fn a_range_is_declared_as_its_first_ssrc() {
    // webrtc-rs routes an undeclared SSRC only with a single RTP line: next to the camera line
    // the audio line's SSRC must be declared, or every packet of it is dropped.
    let browser = from_teams_with(FULL_REOFFER, &[VideoRole::MainVideo], false).unwrap();
    let kept = sections(&browser);
    assert_eq!(kept.len(), 2, "{browser}");
    assert_eq!(
        ssrc_lines(&kept[0]),
        ["a=ssrc:1000 cname:1000"],
        "{browser}"
    );
    // The camera line's range is 2200-2299: the stream starts at its first SSRC.
    assert_eq!(
        ssrc_lines(&kept[1]),
        ["a=ssrc:2200 cname:2200"],
        "{browser}"
    );
    // A section that declares its own SSRC keeps just that one.
    let own = FULL_REOFFER.replace(
        "a=x-ssrc-range:1000-1000",
        "a=x-ssrc-range:1000-1000\na=ssrc:1000 cname:own",
    );
    let browser = from_teams_with(&own, &[VideoRole::MainVideo], false).unwrap();
    assert_eq!(
        ssrc_lines(&sections(&browser)[0]),
        ["a=ssrc:1000 cname:own"]
    );
}

/// The media server's answer in a 1:1 call whose media it took over (`x-plaza-msi-range`,
/// `x-source-streamid` on each line, its own SSRC ranges), after a resume (live 2026-11-25,
/// scrubbed).
const DIRECT_SERVER_ANSWER: &str =
    include_str!("fixtures/media/teams_direct_media_server_answer.sdp");

#[test]
fn a_media_server_s_one_to_one_answer_declares_each_line_s_first_ssrc() {
    // The other side's share came on the sharing line's 89104-89203; with nothing declared,
    // webrtc-rs dropped it (live 2026-11-25: "Waiting for the shared screen" forever).
    let roles = [VideoRole::MainVideo, VideoRole::ApplicationSharing];
    let browser = from_teams_with(DIRECT_SERVER_ANSWER, &roles, false).unwrap();
    let kept = sections(&browser);
    assert_eq!(kept.len(), 3, "{browser}");
    assert_eq!(ssrc_lines(&kept[0]), ["a=ssrc:1102 cname:1102"]);
    assert_eq!(value(&kept[1], "mid"), Some("2"));
    assert_eq!(ssrc_lines(&kept[1]), ["a=ssrc:89004 cname:89004"]);
    assert_eq!(value(&kept[2], "mid"), Some("3"));
    assert_eq!(ssrc_lines(&kept[2]), ["a=ssrc:89104 cname:89104"]);
    assert_eq!(source_stream_ids(DIRECT_SERVER_ANSWER).get("3"), Some(&854));
}

#[test]
fn the_payload_types_of_the_video_and_data_lines_are_named_for_the_audio_to_drop() {
    // Live 2026-12-03: a share's H.264 (pt 107) reached the audio track and the Opus decoder,
    // which takes any payload type it does not know. The live non-audio lines' payload types,
    // sorted, without the ones the audio line also lists (the sharing line's 101 is the audio
    // line's telephone-event).
    assert_eq!(
        non_audio_payload_types(FULL_REOFFER),
        [99, 107, 114, 115, 116, 122, 123, 125, 126, 127]
    );
    // Declined lines (port 0) name nothing.
    assert_eq!(non_audio_payload_types(DIRECT_SERVER_ANSWER), [107]);
    // An audio-only session names none.
    let audio_only: String = FULL_REOFFER
        .split_inclusive('\n')
        .take_while(|l| !l.starts_with("m=video"))
        .collect();
    assert!(non_audio_payload_types(&audio_only).is_empty());
}

#[test]
fn each_line_declared_from_its_range_names_its_own_track() {
    // webrtc-rs keys a remote track by its track id, read from `a=msid`, which media servers
    // never send: with one empty id for every line, a share that started while the audio played
    // went to the audio track (live 2026-12-03).
    let roles = [VideoRole::MainVideo, VideoRole::ApplicationSharing];
    let browser = from_teams_with(DIRECT_SERVER_ANSWER, &roles, false).unwrap();
    let kept = sections(&browser);
    let tracks: Vec<&str> = kept
        .iter()
        .map(|s| {
            let msid = value(s, "msid").unwrap_or_else(|| panic!("no a=msid in {s:?}"));
            let (_, track) = msid.split_once(' ').expect("a=msid:<stream> <track>");
            track
        })
        .collect();
    assert_eq!(tracks, ["teams-1102", "teams-89004", "teams-89104"]);
    // `a=msid` comes before the `a=ssrc` webrtc-rs reads it for.
    for s in &kept {
        let msid = s.iter().position(|l| l.starts_with("a=msid:")).unwrap();
        let ssrc = s.iter().position(|l| l.starts_with("a=ssrc:")).unwrap();
        assert!(msid < ssrc, "{s:?}");
    }
    // A line that names its own track keeps it.
    let own = DIRECT_SERVER_ANSWER.replacen(
        "a=x-ssrc-range:1102-1102",
        "a=x-ssrc-range:1102-1102\na=msid:theirs their-audio",
        1,
    );
    let browser = from_teams_with(&own, &roles, false).unwrap();
    let audio = &sections(&browser)[0];
    assert_eq!(
        value(audio, "msid"),
        Some("theirs their-audio"),
        "{audio:?}"
    );
    assert_eq!(audio.iter().filter(|l| l.starts_with("a=msid:")).count(), 1);
}

#[test]
fn the_placeholder_range_of_a_line_that_sends_nothing_declares_no_ssrc() {
    let quiet = DIRECT_SERVER_ANSWER.replace("89104-89203", "1-1");
    let browser = from_teams_with(&quiet, SHARE, false).unwrap();
    assert!(ssrc_lines(&sections(&browser)[1]).is_empty(), "{browser}");
}

#[test]
fn a_role_named_n_times_keeps_its_first_n_lines() {
    let roles = [
        VideoRole::MainVideo,
        VideoRole::MainVideo,
        VideoRole::MainVideo,
    ];
    let browser = from_teams_with(FULL_REOFFER, &roles, false).unwrap();
    let kept = sections(&browser);
    let mids: Vec<_> = kept[1..].iter().map(|s| value(s, "mid").unwrap()).collect();
    assert_eq!(mids, ["2", "5", "6"]);
}

#[test]
fn each_line_s_source_stream_id_is_read_by_mid() {
    let answer = "v=0\r\ns=-\r\nt=0 0\r\n\
m=audio 3478 RTP/SAVP 111\r\na=mid:0\r\na=x-source-streamid:100\r\n\
m=video 3478 RTP/SAVP 107\r\na=mid:1\r\na=label:main-video\r\na=x-source-streamid: 2001\r\n\
m=video 3478 RTP/SAVP 107\r\na=mid:3\r\na=label:main-video\r\n\
m=video 3478 RTP/SAVP 107\r\na=mid:4\r\na=label:main-video\r\na=x-source-streamid:2004\r\n";
    let ids = source_stream_ids(answer);
    assert_eq!(ids.get("1"), Some(&2001));
    assert_eq!(ids.get("4"), Some(&2004));
    assert_eq!(ids.get("3"), None, "no x-source-streamid");
    assert_eq!(ids.get("0"), Some(&100));
}

#[test]
fn answer_directions_follow_what_the_offer_allows() {
    assert_eq!(answer_direction("sendonly", "sendrecv"), "recvonly");
    assert_eq!(answer_direction("recvonly", "sendrecv"), "sendonly");
    assert_eq!(answer_direction("sendrecv", "sendrecv"), "sendrecv");
    assert_eq!(answer_direction("inactive", "sendrecv"), "inactive");
    assert_eq!(answer_direction("sendrecv", "recvonly"), "recvonly");
}

/// A webrtc-rs answer to the share session's reading of `FULL_REOFFER` (shape only).
const OUR_ANSWER: &str = "v=0\r\no=- 1 1 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\n\
a=fingerprint:sha-256 AA:BB\r\na=group:BUNDLE 1 3\r\n\
m=audio 9 UDP/TLS/RTP/SAVPF 111\r\nc=IN IP4 0.0.0.0\r\na=setup:active\r\na=mid:1\r\n\
a=ice-ufrag:ours\r\na=ice-pwd:ourpassword\r\na=rtcp-mux\r\na=rtpmap:111 opus/48000/2\r\n\
a=ssrc:1111 cname:ironteams\r\na=sendrecv\r\n\
a=candidate:1 1 udp 2130706431 192.0.2.10 50000 typ host\r\n\
m=video 9 UDP/TLS/RTP/SAVPF 107\r\nc=IN IP4 0.0.0.0\r\na=setup:active\r\na=mid:3\r\n\
a=ice-ufrag:ours\r\na=ice-pwd:ourpassword\r\na=rtcp-mux\r\na=rtpmap:107 H264/90000\r\n\
a=fmtp:107 level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f\r\n\
a=msid:applicationsharing-video ironteams-share\r\na=ssrc:2222 cname:ironteams\r\na=sendrecv\r\n";

#[test]
fn the_answer_has_every_offered_line_and_a_recvonly_sharing_line() {
    let teams = to_teams_answer_with(OUR_ANSWER, FULL_REOFFER, SHARE);
    let ours = sections(&teams);
    assert_eq!(ours.len(), sections(FULL_REOFFER).len(), "{teams}");
    let share = ours
        .iter()
        .find(|s| value(s, "mid") == Some("3"))
        .expect("sharing line answered");
    assert!(!share[0].starts_with("m=video 0 "), "{share:?}");
    assert!(has(share, "a=recvonly"), "{share:?}");
    assert_eq!(value(share, "label"), Some("applicationsharing-video"));
    assert_eq!(value(share, "x-ssrc-range"), Some("2222-2222"));
    // The gallery lines are declined.
    let gallery = ours.iter().find(|s| value(s, "mid") == Some("2")).unwrap();
    assert!(gallery[0].starts_with("m=video 0 "));
}

/// A webrtc-rs offer of a share session (shape only).
const OUR_OFFER: &str = "v=0\r\no=- 1 1 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\n\
a=fingerprint:sha-256 AA:BB\r\na=group:BUNDLE 0 1\r\n\
m=audio 9 UDP/TLS/RTP/SAVPF 111\r\nc=IN IP4 0.0.0.0\r\na=setup:actpass\r\na=mid:0\r\n\
a=ice-ufrag:ours\r\na=ice-pwd:ourpassword\r\na=rtcp-mux\r\na=rtpmap:111 opus/48000/2\r\n\
a=msid:ironteams-1111 ironteams-audio\r\na=ssrc:1111 cname:ironteams\r\na=sendrecv\r\n\
a=candidate:1 1 udp 2130706431 192.0.2.10 50000 typ host\r\n\
m=video 9 UDP/TLS/RTP/SAVPF 107\r\nc=IN IP4 0.0.0.0\r\na=setup:actpass\r\na=mid:1\r\n\
a=ice-ufrag:ours\r\na=ice-pwd:ourpassword\r\na=rtcp-mux\r\na=rtpmap:107 H264/90000\r\n\
a=msid:applicationsharing-video ironteams-share\r\na=ssrc:2222 cname:ironteams\r\na=sendrecv\r\n";

#[test]
fn our_offer_labels_the_sharing_line_from_its_stream() {
    let teams = to_teams_offer(OUR_OFFER);
    let ours = sections(&teams);
    assert_eq!(value(&ours[0], "label"), Some("main-audio"));
    assert_eq!(value(&ours[1], "label"), Some("applicationsharing-video"));
    assert_eq!(value(&ours[1], "x-ssrc-range"), Some("2222-2222"));
    assert!(
        ours[1][0].starts_with("m=video 50000 RTP/SAVP 107"),
        "{:?}",
        ours[1]
    );
    assert_eq!(
        mid_of_role(&teams, VideoRole::ApplicationSharing).as_deref(),
        Some("1")
    );
    assert_eq!(mid_of_role(&teams, VideoRole::MainVideo), None);
}

#[test]
fn a_re_offer_states_the_sharing_direction() {
    let teams = to_teams_offer(OUR_OFFER);
    let sharing = with_role_direction(&teams, VideoRole::ApplicationSharing, "sendonly");
    let ours = sections(&sharing);
    assert!(has(&ours[1], "a=sendonly") && !has(&ours[1], "a=sendrecv"));
    assert!(has(&ours[0], "a=sendrecv"), "audio untouched");
    let stopped = with_role_direction(&sharing, VideoRole::ApplicationSharing, "inactive");
    assert!(has(&sections(&stopped)[1], "a=inactive"));
    assert_eq!(stopped.lines().count(), sharing.lines().count());
}

/// A webrtc-rs offer as one went out live on a 1:1 call ironteams answered: an extra `main-video`
/// receiver took mid 2, the sharing line moved to mid 3, and the declined `x-data` is missing.
const MOVED_REOFFER: &str = "v=0\r\no=- 1 2 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\n\
a=fingerprint:sha-256 AA:BB\r\na=group:BUNDLE 0 1 2 3\r\n\
m=audio 9 UDP/TLS/RTP/SAVPF 111\r\nc=IN IP4 0.0.0.0\r\na=mid:0\r\na=sendrecv\r\n\
m=video 9 UDP/TLS/RTP/SAVPF 107\r\nc=IN IP4 0.0.0.0\r\na=mid:1\r\n\
a=msid:main-video ironteams-1\r\na=sendonly\r\n\
m=video 9 UDP/TLS/RTP/SAVPF 107\r\nc=IN IP4 0.0.0.0\r\na=mid:2\r\na=recvonly\r\n\
m=video 9 UDP/TLS/RTP/SAVPF 107\r\nc=IN IP4 0.0.0.0\r\na=mid:3\r\n\
a=msid:applicationsharing-video ironteams-2\r\na=sendrecv\r\n";

/// Our answer to the browser's offer: mid 0-2 bundled, the `x-data` line declined.
const NEGOTIATED: &str = "v=0\r\no=- 1 2 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\n\
a=group:BUNDLE 0 1 2\r\n\
m=audio 9 RTP/SAVP 111\r\na=mid:0\r\na=sendrecv\r\na=label:main-audio\r\n\
m=video 9 RTP/SAVP 107\r\na=mid:1\r\na=sendonly\r\na=label:main-video\r\n\
m=video 9 RTP/SAVP 107\r\na=mid:2\r\na=inactive\r\na=label:applicationsharing-video\r\n\
m=x-data 0 RTP/SAVP 34\r\nc=IN IP4 0.0.0.0\r\na=mid:3\r\na=label:data\r\n";

#[test]
fn a_re_offer_keeps_the_negotiated_lines_and_their_labels() {
    let offer = to_teams_reoffer(MOVED_REOFFER, NEGOTIATED);
    let s = sections(&offer);
    let shape: Vec<(&str, Option<&str>, Option<&str>)> = s
        .iter()
        .map(|x| {
            (
                x[0].split(' ').next().unwrap(),
                value(x, "mid"),
                value(x, "label"),
            )
        })
        .collect();
    assert_eq!(
        shape,
        [
            ("m=audio", Some("0"), Some("main-audio")),
            ("m=video", Some("1"), Some("main-video")),
            ("m=video", Some("2"), Some("applicationsharing-video")),
            ("m=x-data", Some("3"), Some("data")),
        ],
        "{offer}"
    );
    assert_eq!(s[3][0], "m=x-data 0 RTP/SAVP 34");
    assert!(offer.contains("a=group:BUNDLE 0 1 2\r\n"), "{offer}");
}

/// A webrtc-rs re-offer on a 1:1 call answered to a native caller (`audio_0`, `video_1`, no
/// sharing line): the sharing line, never placed by the caller's offer, took mid 0.
const NATIVE_SHARE_REOFFER: &str = "v=0\r\no=- 1 2 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\n\
a=fingerprint:sha-256 AA:BB\r\na=group:BUNDLE audio_0 video_1 0\r\n\
m=audio 9 UDP/TLS/RTP/SAVPF 111\r\nc=IN IP4 0.0.0.0\r\na=mid:audio_0\r\n\
a=candidate:1 1 udp 2130706431 192.0.2.10 50000 typ host\r\na=sendrecv\r\n\
m=video 9 UDP/TLS/RTP/SAVPF 107\r\nc=IN IP4 0.0.0.0\r\na=mid:video_1\r\n\
a=msid:main-video ironteams-1\r\na=ssrc:1111 cname:x\r\na=sendrecv\r\n\
m=video 9 UDP/TLS/RTP/SAVPF 107\r\nc=IN IP4 0.0.0.0\r\na=mid:0\r\n\
a=msid:applicationsharing-video ironteams-2\r\na=ssrc:2222 cname:x\r\na=sendrecv\r\n";

/// Our answer to the native caller's offer: its two lines, bundled.
const NATIVE_NEGOTIATED: &str = "v=0\r\no=- 1 2 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\n\
a=group:BUNDLE audio_0 video_1\r\n\
m=audio 9 RTP/SAVP 111\r\na=mid:audio_0\r\na=sendrecv\r\na=label:main-audio\r\n\
m=video 9 RTP/SAVP 107\r\na=mid:video_1\r\na=inactive\r\na=label:main-video\r\n";

/// Live 2026-12-15: our share on a 1:1 call a native caller placed (no sharing line in its offer)
/// went out on a re-offer with no sharing line, and the caller declined its video. The re-offer
/// adds the sharing line after the negotiated ones, with its own range, and leaves the camera
/// line as it was.
#[test]
fn a_re_offer_adds_the_sharing_line_the_negotiation_never_had() {
    let offer = to_teams_reoffer(NATIVE_SHARE_REOFFER, NATIVE_NEGOTIATED);
    let s = sections(&offer);
    let shape: Vec<(Option<&str>, Option<&str>, bool)> = s
        .iter()
        .map(|x| {
            (
                value(x, "mid"),
                value(x, "label"),
                x[0].split(' ').nth(1) == Some("0"),
            )
        })
        .collect();
    assert_eq!(
        shape,
        [
            (Some("audio_0"), Some("main-audio"), false),
            (Some("video_1"), Some("main-video"), false),
            (Some("0"), Some("applicationsharing-video"), false),
        ],
        "{offer}"
    );
    assert_eq!(value(&s[2], "x-ssrc-range"), Some("2222-2222"), "{offer}");
    assert_eq!(value(&s[1], "x-ssrc-range"), Some("1111-1111"), "{offer}");
    assert!(
        has(
            &s[2],
            "a=x-signaling-fb:* x-message app send:src recv:src,vc"
        ),
        "{offer}"
    );
    assert!(
        offer.contains("a=group:BUNDLE audio_0 video_1 0\r\n"),
        "{offer}"
    );
    assert_eq!(
        mid_of_role(&offer, VideoRole::ApplicationSharing).as_deref(),
        Some("0")
    );
    // The share sends on it; the camera line keeps what the re-offer says for the camera.
    let sharing = with_role_direction(&offer, VideoRole::ApplicationSharing, "sendonly");
    let s = sections(&sharing);
    assert!(has(&s[2], "a=sendonly"), "{sharing}");
    assert!(has(&s[1], "a=sendrecv"), "{sharing}");
}

/// Once the sharing line was negotiated, a later re-offer keeps it on its mid: no second one.
#[test]
fn a_re_offer_keeps_the_sharing_line_it_added() {
    let negotiated = to_teams_reoffer(NATIVE_SHARE_REOFFER, NATIVE_NEGOTIATED);
    let offer = to_teams_reoffer(NATIVE_SHARE_REOFFER, &negotiated);
    assert_eq!(offer, negotiated);
}

#[test]
fn a_first_offer_has_no_negotiated_lines_to_keep() {
    let offer = to_teams_offer(MOVED_REOFFER);
    assert_eq!(sections(&offer).len(), 4, "{offer}");
    assert!(offer.contains("a=group:BUNDLE 0 1 2 3\r\n"), "{offer}");
}

/// A browser's 1:1 offer: camera `recvonly` (mid 1), sharing `inactive` (mid 2).
const WEB_VIDEO_OFFER: &str = include_str!("fixtures/media/teams_web_video_offer.sdp");

/// Our answer to it as webrtc-rs wrote it on a live 1:1 call (see `NEGOTIATED`): a line with a
/// track says it sends, camera on or not, and the declined `x-data` line is a stub.
const WEBRTC_ANSWER: &str = "v=0\r\no=- 1 2 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\n\
a=group:BUNDLE 0 1 2\r\n\
m=audio 9 RTP/SAVP 111\r\na=mid:0\r\na=sendrecv\r\na=label:main-audio\r\n\
m=video 9 RTP/SAVP 107\r\na=mid:1\r\na=sendonly\r\na=ssrc:1111 cname:x\r\n\
a=label:main-video\r\n\
m=video 9 RTP/SAVP 107\r\na=mid:2\r\na=sendonly\r\na=ssrc:2222 cname:x\r\n\
a=label:applicationsharing-video\r\n\
m=x-data 0 RTP/SAVP 34\r\nc=IN IP4 0.0.0.0\r\na=mid:3\r\na=label:data\r\n";

/// After IronTeams stopped a share (camera off the whole time), Teams web showed IronTeams's tile
/// as an empty video box: our SDP said a video line sends. A 1:1 answer says what we send: the
/// camera line receives only while the camera is off, the sharing line sends only while we
/// share, each within what the offer allows.
#[test]
fn a_direct_answer_sends_only_on_the_lines_we_send_on() {
    let dirs = |sdp: &str| -> Vec<String> {
        sections(sdp)
            .iter()
            .map(|s| {
                ["sendrecv", "sendonly", "recvonly", "inactive"]
                    .into_iter()
                    .find(|d| has(s, &format!("a={d}")))
                    .unwrap_or("-")
                    .to_owned()
            })
            .collect()
    };
    // The browser sends neither: nothing flows on either line.
    let idle = direct_answer(WEBRTC_ANSWER, WEB_VIDEO_OFFER, false, false);
    assert_eq!(dirs(&idle), ["sendrecv", "inactive", "inactive", "-"]);
    assert_eq!(
        sections(&idle)[3],
        sections(WEBRTC_ANSWER)[3],
        "a stub stays a stub"
    );
    // Our camera on, sharing: we send on both lines the browser receives on.
    let sending = direct_answer(WEBRTC_ANSWER, WEB_VIDEO_OFFER, true, true);
    assert_eq!(dirs(&sending), ["sendrecv", "sendonly", "inactive", "-"]);
    // The browser's camera on and it watches our share: its camera comes, ours does not go.
    let theirs = WEB_VIDEO_OFFER
        .replacen("a=recvonly", "a=sendrecv", 1)
        .replacen("a=inactive", "a=recvonly", 1);
    let watching = direct_answer(WEBRTC_ANSWER, &theirs, false, false);
    assert_eq!(dirs(&watching), ["sendrecv", "recvonly", "inactive", "-"]);
    let shared = direct_answer(WEBRTC_ANSWER, &theirs, false, true);
    assert_eq!(dirs(&shared), ["sendrecv", "recvonly", "sendonly", "-"]);
    assert_eq!(
        idle.lines().count(),
        WEBRTC_ANSWER.lines().count(),
        "only the direction lines change"
    );
}

/// What the live log prints of each 1:1 SDP: mid, label, direction and SSRC range per line.
#[test]
fn directions_name_each_line() {
    assert_eq!(
        directions(WEB_VIDEO_OFFER),
        "0 main-audio sendrecv 12345678-12345678, 1 main-video recvonly 20000-20099, \
         2 applicationsharing-video inactive 30000-30099, 3 data sendrecv 40000-40000"
    );
    assert_eq!(
        directions(WEBRTC_ANSWER),
        "0 main-audio sendrecv -, 1 main-video sendonly -, \
         2 applicationsharing-video sendonly -, 3 data declined"
    );
}

/// What a 1:1 call's live sharing line says: whether a share can still arrive on it (live
/// 2026-11-30: our answer to the media server's re-offer said it `inactive`, so nothing came).
#[test]
fn the_live_sharing_line_s_direction_is_read() {
    let share = VideoRole::ApplicationSharing;
    assert_eq!(
        live_role_direction(WEB_VIDEO_OFFER, share).as_deref(),
        Some("inactive")
    );
    assert_eq!(
        live_role_direction(WEB_VIDEO_OFFER, VideoRole::MainVideo).as_deref(),
        Some("recvonly")
    );
    assert_eq!(
        live_role_direction(WEBRTC_ANSWER, share).as_deref(),
        Some("sendonly")
    );
    // A declined sharing line is no line at all.
    let declined = WEB_VIDEO_OFFER.replacen("m=video 50000", "m=video 0", 2);
    assert_eq!(live_role_direction(&declined, share), None);
    // No direction attribute: `sendrecv`, as SDP reads it.
    let unsaid = WEB_VIDEO_OFFER.replacen("a=inactive\n", "", 1);
    assert_eq!(
        live_role_direction(&unsaid, share).as_deref(),
        Some("sendrecv")
    );
}

/// What the web client offers on every video line, and rusty-teams answers a media server's with.
const SIGNALING_FB: &str = "a=x-signaling-fb:* x-message app send:src recv:src,vc";

fn signaling_fb(section: &[&str]) -> usize {
    section
        .iter()
        .filter(|l| l.starts_with("a=x-signaling-fb:"))
        .count()
}

/// rusty-teams (live) answers a media server's video lines with the signalling feedback the web
/// client offers: the media controller drives video (source requests, `vc`) through it. The
/// sharing line gets it too, though the offer's own sharing line states none; audio and the
/// declined stubs get none.
#[test]
fn a_media_server_s_video_lines_are_answered_with_signaling_feedback() {
    let teams = to_teams_answer_with(OUR_ANSWER, FULL_REOFFER, SHARE);
    let ours = sections(&teams);
    let share = ours
        .iter()
        .find(|s| value(s, "mid") == Some("3"))
        .expect("sharing line answered");
    assert!(has(share, SIGNALING_FB), "{share:?}");
    assert_eq!(signaling_fb(share), 1, "{share:?}");
    assert_eq!(signaling_fb(&ours[0]), 0, "audio: {:?}", ours[0]);
    let gallery = ours.iter().find(|s| value(s, "mid") == Some("2")).unwrap();
    assert!(gallery[0].starts_with("m=video 0 "));
    assert_eq!(signaling_fb(gallery), 0, "a stub stays a stub");
}

/// A browser's 1:1 offer states no signalling feedback on its video lines: its answer is as before.
#[test]
fn a_browser_s_video_lines_are_answered_without_signaling_feedback() {
    let roles = [VideoRole::MainVideo, VideoRole::ApplicationSharing];
    let teams = to_teams_answer_with(WEBRTC_ANSWER, WEB_VIDEO_OFFER, &roles);
    for s in sections(&teams) {
        assert_eq!(signaling_fb(&s), 0, "{s:?}");
    }
}

/// A native Teams caller's 1:1 offer (named mids, a 100-SSRC range per video line, RTCP source
/// requests `a=rtcp-fb:* x-message app send:src,x-pli recv:src,x-pli`).
const NATIVE_OFFER: &str = include_str!("fixtures/media/teams_native_ngc05_offer.sdp");

/// The native caller's re-offer that starts its share, in the shape of the live 2026-12-14 one
/// (values invented): its camera line `inactive`, the sharing line `appsharing_3` added
/// `sendonly` on its own SSRC range.
fn native_share_reoffer() -> String {
    let share = "m=video 3480 RTP/SAVP 107 99\nc=IN IP4 192.0.2.1\n\
a=x-ssrc-range:32649-32748\na=rtcp-fb:* x-message app send:src,x-pli recv:src,x-pli\n\
a=rtcp-fb:* nack\na=rtcp-fb:* nack pli\na=label:applicationsharing-video\n\
a=mid:appsharing_3\na=sendonly\na=rtpmap:107 H264/90000\na=rtpmap:99 rtx/90000\n\
a=fmtp:99 apt=107\n";
    format!(
        "{}\n{share}",
        NATIVE_OFFER
            .replace(
                "a=group:BUNDLE audio_0 video_1",
                "a=group:BUNDLE audio_0 video_1 appsharing_3"
            )
            .replace("a=recvonly", "a=inactive")
    )
}

/// webrtc-rs's answer to it (shape only): the camera line idle, the sharing line received.
const NATIVE_WEBRTC_ANSWER: &str = "v=0\r\no=- 1 2 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\n\
a=group:BUNDLE audio_0 video_1 appsharing_3\r\n\
m=audio 9 UDP/TLS/RTP/SAVPF 102\r\nc=IN IP4 0.0.0.0\r\na=mid:audio_0\r\na=sendrecv\r\n\
a=rtpmap:102 opus/48000/2\r\na=ssrc:1111 cname:x\r\n\
m=video 9 UDP/TLS/RTP/SAVPF 107\r\nc=IN IP4 0.0.0.0\r\na=mid:video_1\r\na=inactive\r\n\
a=rtpmap:107 H264/90000\r\na=rtcp-fb:107 nack pli\r\na=ssrc:2222 cname:x\r\n\
m=video 9 UDP/TLS/RTP/SAVPF 107\r\nc=IN IP4 0.0.0.0\r\na=mid:appsharing_3\r\na=recvonly\r\n\
a=rtpmap:107 H264/90000\r\na=rtcp-fb:107 nack pli\r\n";

/// The web client, rusty-teams, NoSlacking and mautrix-teams declare the signalling feedback on
/// every video line of every SDP they write, a 1:1 answer to a native caller included. Live
/// 2026-12-14 a native caller's share (`appsharing_3`, `sendonly`) sent no packet to our answer,
/// which declared none: our answer to a native caller's offer (its video lines state RTCP source
/// requests) declares it on each live video line now; audio and declined lines get none.
#[test]
fn a_native_caller_s_video_lines_are_answered_with_signaling_feedback() {
    let offer = native_share_reoffer();
    let roles = [VideoRole::MainVideo, VideoRole::ApplicationSharing];
    // webrtc-rs takes the sharing line (named in the BUNDLE group handed to it).
    let browser = from_teams_with(&offer, &roles, true).unwrap();
    assert!(browser.contains("a=mid:appsharing_3"), "{browser}");
    let teams = to_teams_answer_with(NATIVE_WEBRTC_ANSWER, &offer, &roles);
    let ours = sections(&teams);
    let share = ours
        .iter()
        .find(|s| value(s, "mid") == Some("appsharing_3"))
        .expect("sharing line answered");
    assert!(!share[0].starts_with("m=video 0 "), "{share:?}");
    assert!(has(share, "a=recvonly"), "{share:?}");
    assert_eq!(signaling_fb(share), 1, "{share:?}");
    assert!(has(share, SIGNALING_FB), "{share:?}");
    let camera = ours
        .iter()
        .find(|s| value(s, "mid") == Some("video_1"))
        .expect("camera line answered");
    assert_eq!(signaling_fb(camera), 1, "{camera:?}");
    assert_eq!(signaling_fb(&ours[0]), 0, "audio: {:?}", ours[0]);
    // Microsoft's extended PLI is not ours to claim: IronTeams sends RFC 4585's.
    assert!(!teams.contains("x-pli"), "{teams}");
}

/// What our answer to a native caller declares on each live video line: we send RTCP video
/// source requests (and take theirs), reduced-size as [MS-SDPEXT] §3.1.5.30.3 requires.
const SOURCE_REQUEST_FB: &str = "a=rtcp-fb:* x-message app send:src recv:src";

fn source_request_fb(section: &[&str]) -> usize {
    section
        .iter()
        .filter(|l| l.starts_with("a=rtcp-fb:* x-message"))
        .count()
}

/// Live 2026-12-15 a native caller's share (`appsharing_3`, `sendonly`, our answer `recvonly`
/// with the signalling feedback) still sent not one packet: a native sender sends a line's video
/// once asked by an RTCP video source request, which its offer takes (`recv:src`) and our answer
/// never declared it sends. Our answer to a native caller now declares it, with
/// `a=rtcp-rsize`, on each live video line; audio gets none.
#[test]
fn a_native_caller_s_video_lines_are_answered_with_source_request_feedback() {
    let offer = native_share_reoffer();
    let roles = [VideoRole::MainVideo, VideoRole::ApplicationSharing];
    let teams = to_teams_answer_with(NATIVE_WEBRTC_ANSWER, &offer, &roles);
    let ours = sections(&teams);
    for mid in ["video_1", "appsharing_3"] {
        let line = ours
            .iter()
            .find(|s| value(s, "mid") == Some(mid))
            .expect("video line answered");
        assert!(has(line, SOURCE_REQUEST_FB), "{mid}: {line:?}");
        assert_eq!(source_request_fb(line), 1, "{mid}: {line:?}");
        assert_eq!(
            line.iter().filter(|l| **l == "a=rtcp-rsize").count(),
            1,
            "{mid}: {line:?}"
        );
    }
    assert_eq!(source_request_fb(&ours[0]), 0, "audio: {:?}", ours[0]);
    assert!(!has(&ours[0], "a=rtcp-rsize"), "audio: {:?}", ours[0]);
}

/// A browser's and a media server's offers take no source request: their answers declare none.
#[test]
fn browser_and_media_server_answers_declare_no_source_requests() {
    let roles = [VideoRole::MainVideo, VideoRole::ApplicationSharing];
    let browser = to_teams_answer_with(WEBRTC_ANSWER, WEB_VIDEO_OFFER, &roles);
    let server = to_teams_answer_with(OUR_ANSWER, FULL_REOFFER, SHARE);
    for teams in [browser, server] {
        for s in sections(&teams) {
            assert_eq!(source_request_fb(&s), 0, "{s:?}");
            assert!(!has(&s, "a=rtcp-rsize"), "{s:?}");
        }
    }
}

/// The native caller's sharing line, sent and received, is the one asked for: their first SSRC
/// (the one webrtc-rs takes) and the H.264 payload type our answer took. Their camera line,
/// `inactive`, is not.
#[test]
fn a_native_share_received_is_asked_for_by_a_source_request() {
    let offer = native_share_reoffer();
    let answer = direct_answer(
        &to_teams_answer_with(
            NATIVE_WEBRTC_ANSWER,
            &offer,
            &[VideoRole::MainVideo, VideoRole::ApplicationSharing],
        ),
        &offer,
        false,
        false,
    );
    assert_eq!(
        source_request_lines(&offer, &answer),
        [RequestedLine {
            mid: "appsharing_3".to_owned(),
            role: VideoRole::ApplicationSharing,
            ssrc: 32649,
            payload_type: 107,
        }]
    );
}

/// A native caller's share re-offer leaves its sharing line out of its BUNDLE group (live
/// 2026-12-06): a line on a transport of its own, which webrtc-rs cannot give it. Not one packet
/// of such a share came (live 2026-12-10 to 2026-12-16), where the same peer's share on a line
/// our offer bundled always did. That line, sent and received, is named by its first SSRC so a
/// re-offer of ours can bring it into the bundle.
#[test]
fn a_native_share_outside_the_offer_s_bundle_is_named() {
    let roles = [VideoRole::MainVideo, VideoRole::ApplicationSharing];
    let offer = native_share_reoffer().replace(
        "a=group:BUNDLE audio_0 video_1 appsharing_3",
        "a=group:BUNDLE audio_0 video_1",
    );
    let answer = direct_answer(
        &to_teams_answer_with(NATIVE_WEBRTC_ANSWER, &offer, &roles),
        &offer,
        false,
        false,
    );
    assert_eq!(share_outside_bundle(&offer, &answer), Some(32649));
    // A line that names its SSRC is named by it.
    let named = offer.replace(
        "a=x-ssrc-range:32649-32748\n",
        "a=x-ssrc-range:32649-32748\na=ssrc:32700 cname:x\n",
    );
    assert_eq!(share_outside_bundle(&named, &answer), Some(32700));
    assert_eq!(
        bundle_summary(&offer),
        "[audio_0 video_1] outside [appsharing_3 port 3480 ufrag -]"
    );
    // Inside the group (as our own offer puts it), nothing to bring in.
    let bundled = native_share_reoffer();
    let answer = direct_answer(
        &to_teams_answer_with(NATIVE_WEBRTC_ANSWER, &bundled, &roles),
        &bundled,
        false,
        false,
    );
    assert_eq!(share_outside_bundle(&bundled, &answer), None);
    assert_eq!(
        bundle_summary(&bundled),
        "[audio_0 video_1 appsharing_3] outside []"
    );
}

/// Nothing to bring into the bundle where nothing would come: their line not sending, our answer
/// not receiving (held), or an offer with no BUNDLE group at all.
#[test]
fn no_share_outside_the_bundle_unless_sent_and_received() {
    let roles = [VideoRole::MainVideo, VideoRole::ApplicationSharing];
    let offer = native_share_reoffer().replace(
        "a=group:BUNDLE audio_0 video_1 appsharing_3",
        "a=group:BUNDLE audio_0 video_1",
    );
    let answer = direct_answer(
        &to_teams_answer_with(NATIVE_WEBRTC_ANSWER, &offer, &roles),
        &offer,
        false,
        false,
    );
    let stopped = offer.replace("a=sendonly", "a=inactive");
    assert_eq!(share_outside_bundle(&stopped, &answer), None);
    let held = answer.replace("a=recvonly", "a=inactive");
    assert_eq!(share_outside_bundle(&offer, &held), None);
    let ungrouped = offer.replace("a=group:BUNDLE audio_0 video_1\n", "");
    assert!(!ungrouped.contains("a=group:BUNDLE"), "{ungrouped}");
    assert_eq!(share_outside_bundle(&ungrouped, &answer), None);
}

/// Their camera, sent, is asked for the same way, at the first SSRC of its range (its FID
/// group's media SSRC), H.264 and not their X-H264UC listed first.
#[test]
fn a_native_camera_received_is_asked_for_too() {
    let offer = NATIVE_OFFER.replace("a=recvonly", "a=sendonly");
    let answer = "v=0\r\no=- 1 2 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\n\
a=group:BUNDLE audio_0 video_1\r\n\
m=audio 9 UDP/TLS/RTP/SAVPF 102\r\nc=IN IP4 0.0.0.0\r\na=mid:audio_0\r\na=sendrecv\r\n\
a=rtpmap:102 opus/48000/2\r\na=ssrc:1111 cname:x\r\n\
m=video 9 UDP/TLS/RTP/SAVPF 107\r\nc=IN IP4 0.0.0.0\r\na=mid:video_1\r\na=recvonly\r\n\
a=rtpmap:107 H264/90000\r\na=ssrc:2222 cname:x\r\n";
    let teams = to_teams_answer_with(answer, &offer, &[VideoRole::MainVideo]);
    let lines = source_request_lines(&offer, &teams);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].mid, "video_1");
    assert_eq!(lines[0].role, VideoRole::MainVideo);
    assert_eq!(lines[0].ssrc, 32449);
    assert_eq!(lines[0].payload_type, 107);
}

/// Nothing is asked for where nothing would come or nobody takes the request: a held call (our
/// answer `inactive`), their line not sending, a browser's offer, a media server's.
#[test]
fn no_source_request_without_a_native_line_sent_and_received() {
    let offer = native_share_reoffer();
    let roles = [VideoRole::MainVideo, VideoRole::ApplicationSharing];
    let answer = to_teams_answer_with(NATIVE_WEBRTC_ANSWER, &offer, &roles);
    let held = answer.replace("a=recvonly", "a=inactive");
    assert!(source_request_lines(&offer, &held).is_empty(), "{held}");
    let stopped = offer.replace("a=sendonly", "a=inactive");
    assert!(source_request_lines(&stopped, &answer).is_empty());
    let browser = to_teams_answer_with(WEBRTC_ANSWER, WEB_VIDEO_OFFER, &roles);
    assert!(source_request_lines(WEB_VIDEO_OFFER, &browser).is_empty());
    let server = to_teams_answer_with(OUR_ANSWER, FULL_REOFFER, SHARE);
    assert!(source_request_lines(FULL_REOFFER, &server).is_empty());
}

/// The native caller's first offer (no sharing line yet) is answered with the feedback too.
#[test]
fn a_native_caller_s_first_offer_is_answered_with_signaling_feedback() {
    let answer = "v=0\r\no=- 1 2 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\n\
a=group:BUNDLE audio_0 video_1\r\n\
m=audio 9 UDP/TLS/RTP/SAVPF 102\r\nc=IN IP4 0.0.0.0\r\na=mid:audio_0\r\na=sendrecv\r\n\
a=rtpmap:102 opus/48000/2\r\na=ssrc:1111 cname:x\r\n\
m=video 9 UDP/TLS/RTP/SAVPF 107\r\nc=IN IP4 0.0.0.0\r\na=mid:video_1\r\na=inactive\r\n\
a=rtpmap:107 H264/90000\r\na=ssrc:2222 cname:x\r\n";
    let teams = to_teams_answer_with(answer, NATIVE_OFFER, &[VideoRole::MainVideo]);
    let ours = sections(&teams);
    assert_eq!(signaling_fb(&ours[1]), 1, "{teams}");
    assert_eq!(signaling_fb(&ours[0]), 0, "{teams}");
}
