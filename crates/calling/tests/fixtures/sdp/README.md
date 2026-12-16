# Call SDP fixtures (regression)

Six SDPs in the shapes real calls carried, for `tests/call_fixtures_sdp.rs`. Built from the
negotiation summaries in the live logs (mids, labels, directions, SSRC range lengths, codec lists,
candidate kinds, DTLS role) and from what `media/sdp.rs` reads and writes; the rest is invented.
Every id, address, ufrag, password, fingerprint, SDES key, TURN id and range number is made up:
addresses are documentation ranges (192.0.2.0/24, 198.51.100.0/24, 203.0.113.0/24), the SDES key
decodes to plain text. A test fails if a new fixture has any other IPv4 address.

- `native_ngc05_offer_audio_video.sdp`: a native Teams desktop client's first 1:1 offer
  (`application/sdp-ngc-0.5`): `audio_0` and a receive-only `video_1`, SDES and a fingerprint, no
  `a=setup`, host, server reflexive and relay candidates.
- `native_share_reoffer.sdp`: their re-offer when they share: camera `inactive`, data line
  declined (no mid), `appsharing_3` `sendonly` on its own range; `a=setup:passive`, one peer
  reflexive candidate, audio and camera reduced to Opus and H.264.
- `native_data_reoffer.sdp`: their re-offer that adds `data_2` (`m=x-data`, SCTP) next to the idle
  camera; `a=setup:active`.
- `native_close_video_reoffer.sdp`: their re-offer that declines the camera and data lines
  (`m=video 0`, `m=x-data 0`, no mid) while `appsharing_3` stays `recvonly` (they receive our share).
- `group_ring_offer.sdp`: the media server's offer on a group chat's call ring: audio (mid 1),
  ten `main-video` lines (2, 5 to 13), sharing (3) and data (4), each kind with its own ICE
  credentials, every line `sendrecv`, no `a=setup`.
- `media_server_answer_outgoing_1to1.sdp`: the media server's answer to our outgoing 1:1 offer:
  audio, camera and share `sendonly`, data, `a=setup:passive`, relay candidates (UDP and `tcp-pass`).

Add a fixture the same way: take the shape from a log, replace every value, and add a test that
asserts what the code derives from it today.
