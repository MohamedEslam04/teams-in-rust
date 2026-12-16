# Native calling: what was verified live

`crates/calling` joins Teams meetings natively (NGC signalling over `epconv`, WebRTC media through
webrtc-rs, Opus). This page records what was **measured against the live service**. Everything
else in the crate comes from the references in `docs/research/open-source.md` §3.15 and is still
unverified.

Test rig: IronTeams, signed in with a work account, joins a "Meet now" meeting hosted by a personal
(Teams free) account. The tenant blocks 1:1 calls to personal accounts, but it allows joining
their meetings. Command: `ironteams-cli call join --secs 60 --out <wav> --dump <dir>`.

## Verified (2026-11-18)

1. **Discovery.**
   - authz `regionGtms` names the conversation service, e.g. `api-noam.flightproxy.teams.microsoft.com`. IronTeams reads it with its own authz POST.
   - `trap/tokens` returns one TURN credential that is valid for 604800 s.
2. **Calling trouter.**
   - A trouter connection of IronTeams's own registers `NextGenCalling` with `DesktopNgc_2.5:SkypeNgc` on `<surl>NGCallManagerWin` and is accepted.
   - Call callbacks arrive on that connection.
3. **Join target.**
   - The CSA chat entry of the meeting (`chatType: meeting`, `productContext: TFL`) carries `activeMeetup` while the call runs, plus `meetingInformation`.
   - A personal account's meeting has the all-zero tenant id and an upper-case cid as `organizerId`.
   - The join by meeting code (`meetingData{meetingCode, passcode}`, two POSTs) works.
   - The meeting's conversation lives on the consumer service: `api.flightproxy.skype.com/api/v2/cp/…conv.skype.com`.
4. **Lobby.**
   - A work account joining a personal account's meeting lands in the lobby.
   - The service still answers (`call/acceptance` with a media answer), and media reaches Connected. That connection carries no meeting audio.
5. **Admission restarts the media session.**
   - After the organizer clicks Admit, the service sends a roster update and then a `mediaRenegotiation`. This is a full new offer:
     - the audio mid changes (0 → 1) and every section has new ICE credentials
     - one audio section, ten `main-video` gallery sections, one `applicationsharing-video` section and an `x-data` section, each with its own `ice-ufrag`
     - profile `RTP/AVP`
     - Opus at payload type **102**; 111 is SIREN here
   - Answering it on the connected peer connection leaves IronTeams mute: webrtc-rs adds a new `recvonly` transceiver. IronTeams answers it on a **fresh** `MediaSession`, as audio only, with port-0 stubs for every other section, and closes the old one.
6. **Two-way audio.**
   - A 440 Hz tone sent by IronTeams was heard in the meeting.
   - The organizer's voice was received and decoded: 1046 packets, about 21 s, confirmed by ear.
   - webrtc-rs's DTLS-SRTP works with the Teams media server.
   - Leaving through the `leave` link ends the call cleanly.
7. **Real devices.**
   - Same run shape with `--mic --speaker`: the laptop's built-in mic through cpal/ALSA (PipeWire), output to Bluetooth earbuds (A2DP).
   - The organizer heard IronTeams's mic, and IronTeams played the organizer's voice: 4510 packets sent over 90 s, 1466 received, no underruns or errors.
   - With the phone (organizer) near the laptop, its speaker leaked into the laptop mic and came back distorted. IronTeams has no echo cancellation yet.
8. **TURN.**
   - Every trap relay gateway answers the first, unauthenticated Allocate with `300 Try Alternate`. The answer carries `ALTERNATE-SERVER`, `REALM=rtcmedia` and a `NONCE`.
   - The alternate address answers `401` and then allocates with the `trap/tokens` credentials: one hop.
   - webrtc-rs does not follow the 300: it signs a retry to the same gateway and fails. So IronTeams probes first (`relay::resolve_ice_servers`) and gives webrtc-rs the alternate's `turn:<ip>:3478?transport=udp`.
   - Gateways that resolve in DNS: `gateway-{eu,us,in,world}.az.relay.teams.cloud.microsoft`. IronTeams maps the authz region to one of them.
   - A relay-only run (`--relay-only`: only `typ relay` candidates) reached Connected in the lobby and in the meeting.
9. **Echo cancellation.**
   - `calling::audio` runs AEC3, noise suppression and AGC2 through `sonora` (a pure-Rust port of WebRTC's audio processing) on the mic path. The far-end reference is tapped from the playback device callback.
   - Live check: the far end, on earbuds in another room, heard no echo of themselves while IronTeams played them on the laptop speaker into the laptop mic.
   - With `--no-aec` the echo came back.
   - Two endpoints in the same room still howl, as they do with the official clients: IronTeams cancels only its own playback.
10. **Remote tracks.**
   - Teams' SDP names no SSRCs, only `a=x-ssrc-range`, so a remote track can arrive with an unknown kind.
   - Every track must be drained. Otherwise webrtc-rs's queue fills and the packets are dropped.
   - webrtc-rs routes an SSRC no `a=ssrc` declares only while the session has a single RTP line. With the camera or sharing line next to audio (the default since 2026-11-21), every remote audio packet was dropped (live on 6c725624: participants shown, nobody heard). The inbound rewrite now declares a one-SSRC range (`N-N`, the audio line's) as `a=ssrc:N`. A video line's 100-SSRC range is still undeclared. Since 2026-11-25 a video line's range is declared by its first SSRC too, and since 2026-12-03 each declared line also gets its own `a=msid:teams-N teams-N`: webrtc-rs keys remote tracks by the msid track id, and media servers send none, so with one empty id for every line a meeting share that started after the audio went to the audio track (the share never showed; its H.264 hit the Opus decoder and everyone's audio cut).

## Live 2026-11-19: invitation without offer; offerer path unverified until next live test

A 1:1 call from a Teams web guest to the work account reached ironteams: the toast showed, and
Accept failed with "the call carries no media offer". The ring's shape (no values recorded):

- push url `<surl>NGCallManagerWin`
- `callNotification`
  - `from` / `to`: `displayName`, `displayNameSource`, `endpointId`, `id`, `participantId`,
    `tenantId`, `languageId`, `hidden`, `propertyBag`; `from.region`
  - `links`: `attach`, `progress`, `reject` (on the call controller's `forked` leg),
    `udpTransport` (`udp://…`) and `mediaAnswer: "cc://ma"`, a placeholder, not a URL
  - `mediaContent: null`, `udpKey: null`, `replaces: null`, `clientEndpointCapabilities`
  - no `callModalities` (IronTeams assumes audio)
- `conversationInvitation`: `conversationController`, `isMultiParty`, `isBroadcast`
- `debugContent`: `callId`, `participantId`, `callStartTime`, `ProcessingCallControllerInstance`,
  `ecsEtag`, `potentialCallNotificationSent`
- `groupContext: null`; no `groupChat`

Second live test (same day, GUI Accept, `IRONTEAMS_CALL_DUMP`), shape only:

- No SDP was exchanged: IronTeams dumped none, so its answer stopped at or before the attach.
- Callbacks reached IronTeams's attached session: `call/progress` with `status: forwarded` and
  `forwardingDestinationType: voicemail`; then `call/end` from a `voicemail` endpoint with
  `callEnd {code: 1000, subCode: 7106, phrase: SdpParsingFailure, resultCategories:
  [UnexpectedServerError]}`; then `conversation/conversationEnd` (`subCode` 5002, "all
  participants left") carrying the same 7106 as `callControllerTransactionEnd`.
- Reading: the ring went to voicemail unanswered, and the voicemail leg failed on SDP. No SDP of
  IronTeams's reached the service, so 7106 says nothing about IronTeams's SDP. The bodies IronTeams sent
  were not recorded; they are now.

What IronTeams does now (`calling::incoming`, used by the GUI accept and by
`ironteams-cli call listen --accept-audio`; the mode is `IRONTEAMS_CALL_NO_OFFER` in the GUI and
`--no-offer` in the CLI):

1. **`fetch`** (default). `attach` with `requireMediaContent: true`, bounded to 15 s. An offer in the
   attach answer's `callInvitation.mediaContent` (with `mediaLegId`) is answered: ringing, then
   `acceptance` with our SDP answer. Evidence: rusty-teams (MIT, `engine.rs` `ring_task`) does
   exactly this, and the mautrix-teams OpenAPI says the web client sends `false` "because the offer
   came in the ring". Without an offer it continues as `new-offer`.
2. **`new-offer`** (UNVERIFIED). Attach as the web client does (`requireMediaContent: false`), then
   POST our offer as `{"mediaNegotiation": {callModalities, sender, links {mediaAnswer, rejection},
   mediaContent {…, newOffer: true}}}` (rusty-teams' shape for a client's own offer) to the attach
   answer's `newOffer` link, accept with `mediaContent: null`, and apply the caller's answer
   (inline, or on `call/mediaAnswer/` within 20 s).
3. **`accept-offer`** (UNVERIFIED, likely wrong). Our offer as the acceptance's `mediaContent`. That
   slot carries an answer everywhere else, and an answer with offer-only lines draws
   `SdpParsingFailure` (teams-lite).
4. **`attach-offer`** (UNVERIFIED). Our offer inside the attach, then accept with `mediaContent: null`.

Every offer of ours is built and labelled as `call dial`'s, which the service took live:
`application/sdp-ngc-1.0`, plain SDP text, `requiredFeatures: nonByPass`, our `mediaLegId`.

`--ring-only` prints whether the attach answer carried an offer. `IRONTEAMS_CALL_DUMP=<dir>` makes the
GUI write every raw calling push, every request it sends to the conversation service with its
answer (`ngc-<op>.json`), each step of an answer (`step.txt`), every SDP envelope as received
before decoding (`*-blob.txt`) and every SDP (`.sdp`). `call listen --dump` writes the same. All
hold real ids and addresses: keep them out of the repo.

## Live captions, recording and transcription (research, 2026-11-19)

Nothing in this section was run live by ironteams. Everything is from the references below, read at
these commits: rusty-teams `21da0e2` (MIT), eisbaw/ost `0892144` (MIT), mautrix-teams `e1d3018`
(AGPL, facts only, no code copied). Code: `calling::signaling::recorder` (bodies, roster, state,
flow) and `calling::captions` (caption framing and text).

### All three go through the recorder bot

Teams web's More › "Record and transcribe" › Start recording / Start transcription, and More ›
"Language and speech" › Show live captions, all drive one service bot.

1. **Invite the bot.**
   - Request: `POST` on the conversation's `addParticipantAndModality` link. A call without a chat
     thread uses `addParticipant`. The credential is the usual IC3 bearer.
   - Body:
     - `participants.to[0].id` = `28:bdd75849-e0a6-4cce-8fc1-d7c0d4da43e5`, with a fresh
       `participantId`;
     - `participantInvitationData.botData`: `clientInfo: Teams-R4`, `callId` (the chain id),
       `threadId`, `recorderFeatures {…, useUnmixedAudio: true}`,
       `mode: RecordingAndTranscription`, `consumerType: Teams`, `meetingOrganizer`, and
       `initiatorUserToken`;
     - `groupChat {threadId}`;
     - `links.addParticipantSuccess` / `addParticipantFailure` (our callback URLs).
   - `initiatorUserToken` is a token for resource `4580fd1d-e5a3-4f56-9ad1-aab0e3bf8f76`, the
     recorder service.
   - Sources: rusty-teams `captions.rs` `add_bot_body`, `signaling.rs` `add_caption_bot`; ost
     `recording.rs` `add_recorder_bot` ("payload matches real Teams web client capture");
     mautrix-teams `teams-webclient.yaml` `callAddBotParticipant` (it notes this flow "is not in
     the captures").
2. **The command URL.**
   - The bot's roster entry (a `28:` participant) has, under an endpoint's `endpointMetadata`:
     - `commandUrl`, e.g. `https://api.flightproxy.teams.microsoft.com/api/v2/ep/…/v2/oncommand/<id>`;
     - `processingModes.closedCaptions.state` and `processingModes.recording.state`
       (`Active` while running).
   - Source: rusty-teams `roster.rs` `caption_bot`. ost instead builds
     `<recorder host>/v2/oncommand/<conversation id>` from the `addParticipantSuccess` push.
3. **Commands.**
   - Request: `POST <commandUrl>` with `Authorization: Bearer <recorder token>` and
     `X-Skypetoken: <skypetoken>`.
   - Body: `{timestamp, participantMri, participantLegId, action: start|stop, mode?,
     processingModes, participantSkypeToken, actionParameters?}`.
   - Variants (rusty-teams `captions.rs` `command_body`, `recording.rs` `start_body`/`stop_body`,
     "match the capture"):

     | What | `mode` | `processingModes` | `actionParameters` |
     |---|---|---|---|
     | Captions on / off | `transcription` | `[closedCaptions]` | none |
     | Start recording | none | `[recording, realTimeTranscript]` | `type: start`, `recordingMode: Normal`, `recordingStorageSettings [{StorageType: OnedriveForBusiness, StorageLocation: Recordings, FileName}]`, `meetingTitle`, `correlationId`, `recordingFeatures` |
     | Start transcription | `transcription` | `[realTimeTranscript]` | the same, without `recordingMode` |
     | Stop recording | `recording` | `[recording]` | none |
     | Stop transcription | `transcription` | `[realTimeTranscript]` | none |

   - Recording file name: `<title>-<YYYYMMDD_HHMMSS>-Meeting Recording`.
   - ost sends `participantSkypeToken: ""` and `spokenLanguage: en-us`. rusty-teams sends the real
     token and `""`. IronTeams sends the real token and the meeting's spoken language when the user
     chose one (`""` otherwise), see "Caption languages" below.
   - rusty-teams retries a stop that the recorder answers while it "still settles".
4. **Caption preference.** rusty-teams also sends `PUT updateEndpointMetadata`
   `{participants.from, endpointMetadata {holographicCapabilities: 3, transcriptionPrefs
   {closedCaptions: true|false}}}` with each captions start and stop.

### Caption languages (2026-12-03, UNVERIFIED live)

Read from the Teams web client's own code in its cached bundle (the web host profile's service
worker cache: `sendCaptionsBotRequestLanguageCommand`, `setSpokenLanguageForActiveCaptions`,
`requestClosedCaptionSubtitleAsync`, `botRestClientService.sendCommand`, the calling settings
`spokenLanguages` and `subtitleLanguages`). Facts only, no code copied. Code:
`calling::signaling::recorder` (`LanguageCommand`, `language_command_body`) and IronTeams's
`backend/call/caption_language.rs`.

- **The meeting's spoken language** (one for everyone; the bot recognises speech in it):
  - with the invitation: `botData.spokenLanguage` (lowercase BCP 47, e.g. `ar-sa`);
  - once the bot runs the captions: `POST <commandUrl>`, the usual command body with
    `action: setLanguage`, `mode: transcription`, `processingModes: [closedCaptions]` and
    `actionParameters: {spokenLanguage, type: setLanguage}`;
  - a recording or transcription start carries it as `actionParameters.spokenLanguage`;
  - the bot's roster entry names it: `endpointMetadata.spokenLanguage`.
  - Who may change it (the web client's `canChangeMeetingSpokenLanguage`): anyone while the
    meeting is not transcribed, else the organizer or whoever started the transcription
    (`processingModes.realTimeTranscript.userId`). IronTeams applies the rule before sending.
  - The languages: `ar-ae ar-sa da-dk de-de en-au en-ca en-gb en-in en-nz en-us es-es es-mx fi-fi
    fil-ph fr-ca fr-fr hi-in is-is it-it ja-jp kk-kz ko-kr ms-my mt-mt nb-no nl-be nl-nl pl-pl
    pt-br ru-ru sv-se zh-cn zh-hk cs-cz pt-pt tr-tr vi-vn th-th he-il uk-ua el-gr hu-hu ro-ro
    sk-sk sq-al zh-tw cy-gb de-ch ca-es lt-lt bg-bg lv-lv et-ee hr-hr sl-si id-id sr-rs` (57).
- **Translated captions** (ours only; the meeting setting `allowTranslatedCaptions`, Teams
  Premium): the same command, `actionParameters: {applyForAllParticipants: false,
  subtitleLanguages: [<code>], type: setLanguage}`; an empty list turns it off. The web client
  sends it once the bot is in the meeting, without waiting for the captions mode. Codes: `ar da
  de en es fi fr fr-ca hi it ja ko nb nl pl pt pt-pt ru sv zh-Hans zh-Hant cs tr vi th he uk el hu
  ro sk` (31).
- The web client also has a per-user spoken language (`actionParameters.userSpokenLanguage`,
  multilingual meetings); IronTeams does not send it.
- UNVERIFIED: how the translated text arrives on the data channel. The web client keeps the
  bot's `endpointMetadata.textTracks[]` (`{lang, source, translations[]}`) and reads a
  `trackLanguage` on each entry; IronTeams shows whatever caption entries arrive, so a translated
  entry of the same speaker replaces the open line in place.
- UNVERIFIED: the shape of a refusal (no Premium, policy): it is shown as the call's error, with
  a note that translated captions need Teams Premium.

### State and consent

- Recording and transcription show in conversation updates for everyone:
  - `meetingStates.cloudRecording` and `meetingStates.transcription`, each
    `{value: {State: Active|…}, sequenceNumber}`;
  - an update with a lower `sequenceNumber` is stale.
  - Source: rusty-teams `recording.rs` `RecordingStatus::apply`.
- When the meeting requires explicit consent, `meetingDetails.recordingConsentDetails
  .consentActivelyRequired` is true. Each attendee then publishes `consentToRecording` or
  `denyConsentToRecording` (`POST publishState`, user level, `content: "{}"`).
  - Source: rusty-teams `recording.rs` `consent_body`.
  - IronTeams does not publish consent yet. It shows Teams' notice ("Recording has started. By
    attending this meeting, you consent to being included.") when the state turns on.

### Caption text

- **Not on trouter.** The text arrives on the media connection's SCTP data channel
  `main-channel`, which is the SDP's `x-data` section (`a=x-data-protocol:sctp`).
- **Framing.** Each frame has a header of 11 or more bytes:
  - byte 0 (low nibble) and byte 1: the header length;
  - byte 2: the data id (`& 0x3f`), with `0x80` marking the first fragment;
  - bytes 3–4: the sequence;
  - byte 5: the fragments left;
  - bytes 6–9: the source id;
  - byte 10: the recipient count, then the recipients.
- **Payload.** Captions use data id 3. The payload is JSON `recognitionResults[]` or
  `textTracks[]`, each entry `{id|utteranceId, text|rawText, isFinal, userId, displayName}`.
  Live 2026-12-14: the `id` is `<guid>/<sequence>` and the sequence grows with EVERY message
  (partials and the final all differ), so it is not an utterance id. A speaker's (`userId`, else
  `displayName`) results since their last final are one line: each partial replaces it, the final
  replaces it and closes it.
- Sources: rusty-teams `data_channel.rs`, `captions.rs` `parse_caption_message`, `call/mod.rs`
  (`DATA_CHANNEL_LABEL = "main-channel"`, `CAPTIONS_DATA_ID`). rusty-teams' ROADMAP says this
  works live with speech from guests.
- **In IronTeams (2026-11-19, not run live yet).** A meeting's media session
  (`MediaOptions::data_channel`) opens `main-channel` itself, ordered and announced in-band
  (DCEP), as rusty-teams does (`call/peer_sdp.rs` `open_data_channel`, `DataChannelInit::default()`:
  no fixed stream id). It also reads any channel the media server opens. `media/sdp.rs` maps the
  lines both ways (rusty-teams `sdp.rs` `signal_data_line`, `browser_data_from_teams`):
  - Teams → webrtc-rs: `m=x-data <port> RTP/AVP 127 126` becomes
    `m=application <port> UDP/DTLS/SCTP webrtc-datachannel` with its transport lines (or the
    bundle's credentials), `a=sctp-port:5000` and `a=max-message-size:262144`; the rtpmaps,
    `a=x-*`, `a=rtcp*`, `a=label` and the direction go. A declined line in an answer stays as a
    port-0 `m=application`, so the answer still matches our offer.
  - webrtc-rs → Teams: `m=x-data <bundle port> RTP/SAVP 127 126` with `a=x-data-protocol:sctp`,
    a random `a=x-ssrc-range:N-N`, `a=rtpmap:127 x-data/90000`, `a=rtpmap:126 rtx/90000`,
    `a=fmtp:126 apt=127`, `a=rtcp-mux`, `a=sendrecv`, `a=label:data`, keeping webrtc-rs's
    `a=sctp-port` and `a=max-message-size` (rusty-teams keeps them too). No `a=rtcp:<port>`.
  - Calls that are no meeting (1:1) keep the old port-0 stub.
  - `live.rs` joins each frame with `Depacketizer`, keeps data id 3 and sends `Event::Caption`.
    A result without `displayName` takes the roster's name for its `userId`.
- **Live (2026-11-20), meeting join.** The media server accepted the `x-data` line (port 3478,
  `a=label:data`, mid 12, inside `a=group:BUNDLE`) and answered `a=setup:passive` with no
  `a=sctp-port`. So IronTeams is the DTLS client. The log, at the default `warn` level, shows one
  `rtc_sctp::endpoint: refusing first packet due to empty server_config` right after the DTLS
  handshake, and no caption text arrived.
  - What the warning means (rtc 0.21.1 `transport/sctp/mod.rs` `start`, rtc-sctp
    `endpoint/mod.rs` `handle_first_packet`): as DTLS client, webrtc-rs builds its SCTP endpoint
    without a server config and sends its own INIT once DTLS completes. The media server sent
    an INIT too (simultaneous open). The endpoint routes an INIT to an existing association only
    by our own tag, so the server's INIT is refused. No `SettingEngine` option changes this.
  - That alone does not keep the channel shut: the association comes up when the server
    answers our INIT, as RFC 4960 §5.2.1 requires while its own INIT is out
    (`tests/media_data_channel.rs` covers IronTeams's side with these roles). The server did not
    send its INIT again in the next three minutes (a retransmit would log the warning again),
    which suggests it did answer ours.
  - The `warn` log cannot show whether `main-channel` opened. Next run:
    `IRONTEAMS_LOG=warn,calling=info,rtc::peer_connection::handler::sctp=debug,rtc_sctp=debug`.
    A working channel logs `association_handle … is connected`, then
    `calling::media: data channel open label=main-channel`.
  - If the server never answers our INIT, IronTeams must accept the server's: either patch rtc-sctp
    so an INIT that collides with our own goes to our association (the association already
    handles INIT in COOKIE-WAIT), or offer `a=setup:passive` so IronTeams is the DTLS (and SCTP)
    server. The second changes DTLS for audio too.

### UNVERIFIED

- Whether IronTeams's refresh token can mint a token for the recorder resource
  (`Audience::App("4580fd1d-…")`, scope `<resource>/.default`). rusty-teams gets one in the web
  page with the Teams client, ost with its own OAuth.
- The shape of `addParticipantFailure`, and of a command's error answer when policy refuses.
  IronTeams reads the first `{code, subCode, phrase}`, else an error `message`, and shows it as the
  banner text.
- Whether a 1:1 call (no meeting) accepts the bot. rusty-teams adds it threadless with
  `addParticipant`. Captions may need a meeting.
- Whether the web client sends the `updateEndpointMetadata` preference. Only rusty-teams does;
  IronTeams sends it after each captions start and stop, as rusty-teams does.
- The data channel as IronTeams opens it: whether webrtc-rs's SCTP association comes up with the
  media server's (the `x-data` line is accepted, see "Live (2026-11-20)" above), and whether it
  needs our own `main-channel` or opens its own.
- Whether a caption's `userId` is a full MRI (`8:orgid:<id>`) or the bare id: IronTeams looks up
  both.

## 1:1 call controls: add a person, hold, transfer (built 2026-11-19, UNVERIFIED live)

`calling::signaling::call_ops` builds these; the GUI sends them from the call window (People
panel invite box, Hold / Resume, Transfer). No HAR backs them: each shape comes from the
reference named, and none has been run against the service yet.

Where the links come from (live 1:1 dump, names only):

- the attach answer's `additionalActionResponses[].output` carries the conversation controller
  and the conversation's `links` (`addParticipant`, `addParticipantAndModality`, `admit`, ...).
  IronTeams keeps the controller and the two add links; it does not take the conversation's `leave`,
  so a 1:1 call still hangs up on its leg (`DELETE callLeg`).
- the acceptance acknowledgement's links carry `hold`, `transfer`, `replacement`,
  `retargetCompletion`, `startOutgoingNegotiation`, `callLeg` and `mediaRenegotiation`.

1. **Add a person** (UNVERIFIED). `POST addParticipant` (the link, else
   `<controller>/addParticipant`):
   `{disableUnmute: false, participants: {from, to: [{id, displayName, participantId: <new uuid>}]},
   participantInvitationData: {}, replacementDetails: null, debugContent: {},
   links: {addParticipantSuccess, addParticipantFailure}}` (our `conversation/` callbacks).
   - mautrix-teams `calls.go` `AddParticipant` and `teams-webclient.yaml` `/add` (AGPL, facts
     only): without a known group chat thread the web client posts to `/addParticipant` with
     `debugContent: {}` instead of `groupContext`/`groupChat`. Read from the web client's code;
     no capture shows it.
   - rusty-teams `organizer.rs` `add_participants_body` (MIT): the same fields plus
     `displayName`. For a 1:1 call rusty-teams first creates a group chat and posts to
     `addParticipantAndModality` with `groupChat: {threadId, messageId: null}`; IronTeams does not
     create that chat yet. If the plain add is refused, that is the next shape to try.
   - The answer comes on `conversation/addParticipantSuccess` or `addParticipantFailure`
     (the GUI shows an error on failure). The move to a conference is the service's: IronTeams
     answers its re-offer as it answers the lobby's (a fresh media session when ICE restarts).
     rusty-teams instead re-offers on a new peer connection itself and waits for
     `retargetCompletion`; IronTeams does not.
2. **Hold / Resume** (UNVERIFIED). A re-offer on the same peer connection, `POST
   mediaRenegotiation` with `{mediaNegotiation: {callModalities, sender, links {mediaAnswer,
   rejection}, mediaContent {blob, contentType, mediaLegId, requiredFeatures: nonByPass,
   newOffer: false}}}`. To hold, every media line of our offer says `a=inactive`; to resume, the
   offer is sent as the session makes it. The answer (inline or on `call/mediaAnswer/`) is applied
   with our own directions mirrored back, so the local media never stops; IronTeams stops sending
   and playing audio itself while on hold. A media answer that names `mediaAcknowledgement` is
   acknowledged with an empty POST.
   - rusty-teams (MIT): `hold.rs` `all_inactive` / `keep_media_running`, `call/peer_sdp.rs`
     `offer_same_peer` (`newOffer: false`) and `call/mod.rs` (`POST mediaAcknowledgement` after
     applying an answer). Its roadmap lists hold as "renegotiates every line inactive", not run
     with a second person.
   - Teams on the web (live, 2026-11-19, network log only): opening Transfer puts the call on
     hold; Resume showed only a media answer acknowledgement
     (`.../cc/v1/mediaAnswers/<id>/<n>/t/<n>/acknowledge`), no separate hold or resume URL.
   - Neither reference posts to the acknowledgement's `hold` link; IronTeams does not either.
   - A refused re-offer leaves webrtc-rs with a pending local offer (IronTeams cannot roll it back
     outside `crates/calling/src/media`); the GUI puts the hold state back and shows an error.
   - Live 2026-11-23 (IronTeams placed the call, Teams web answered): Hold worked; Resume went out
     on the browser session and, instead of an answer, the service sent a `mediaRenegotiation`
     from a media server (audio mid 0 -> 1, ten `main-video` lines, sharing and `x-data`, new
     ufrags), which IronTeams answered on a fresh media session. About 6 s later
     `call/rejection` refused the resume. IronTeams applied that to the new session: hold back on
     (it stopped sending), "Couldn't resume the call.", and Teams web kept showing it on hold.
     The new session never connected (no selected ICE pair, so no DTLS and no SRTP context) and
     the call dropped 30 s later (ICE's 5 s + 25 s timeouts). Now: the other side's offer
     supersedes our pending re-offer (rolled back unless the media restarts), the answer says what
     the re-offer asked for (every line `inactive` while held), and the superseded re-offer's
     answer or rejection changes nothing. A refused re-offer's reason is read from
     `mediaNegotiationFailure` (rusty-teams; glare is 491), which the log showed as code 0.
     Why the new session's ICE never connected is open; the info log now names hold and resume
     re-offers and answers (directions, audio mid, ufrag, `setup`, candidate kinds, `ice-lite`),
     each media request's status, the restart, the new session's TURN server count, and ICE and
     peer state changes. From the code: the restart offer's candidates are inline (no trickle
     callback exists), webrtc-rs reads them from the audio section, TURN from `trap/tokens` goes
     into the new session, and a remote `a=ice-lite` would make us controlling (we logged
     controlled, so the offer had none).
   - A restart's session no longer replaces the current one at once: it waits beside it and
     takes over (audio sender, events, links) only once connected (ICE and DTLS), as rusty-teams
     keeps its old peer. If it fails, the call stays on the current session; the call ends only
     when both are gone. A follow-up offer that matches the waiting session is answered on it,
     and Hold or Resume meanwhile is refused with a message.
   - The new leg's links are kept: a restart push's sibling `links` objects (rusty-teams
     `nested_links`) and those in the response to our media answer become the call's links when
     the session takes over, so a later hold or resume goes to the new leg's
     `mediaRenegotiation`.
3. **Transfer now** (blind; UNVERIFIED). `POST transfer` (the acknowledgement's link):
   `{callTransfer: {target: {id: <MRI>}, transferor: {details: {id, endpointId, participantId,
   languageId}, authorizationToken: null}, links: {transferAcceptance, transferCompletion}
   (our `call/` callbacks), replacementDetails: null, disableForwardingAndUnanswered: false,
   transferContext: null}}`.
   - rusty-teams `transfer.rs` `transfer_body` and `completion` (MIT).
   - `call/transferCompletion` with `code` 0 or 2xx means done: IronTeams ends the call ("You
     transferred the call to ...") and still ends its leg. Any other code keeps the call on hold
     with an error.
   - The GUI opens Transfer with the call on hold, as Teams on the web does. Consult first (a
     second call, then `replacementDetails` naming its leg) is not built.

## Keypad tones, phone numbers, park and consult transfer (2026-12-03, UNVERIFIED live)

Facts from the Teams web client's code (its service-worker cache of the calling stack, read for
facts only) and RFC 4733. Nothing here was captured on the wire yet.

### Keypad tones (DTMF)

- The web client sends keys through the browser: `RTCRtpSender.dtmf.insertDTMF(keys,
  toneDuration, toneGap)` with its config `dtmf: {toneDuration: 200, toneGap: 100}`. So a key is
  RFC 4733 telephone-events on the audio line, never an NGC request and never audio.
- IronTeams does the same in `calling::media::dtmf`: a key replaces 10 voice frames (200 ms) with
  telephone-event packets on the audio SSRC and sequence (the first marked, each carrying the
  event's start timestamp and the duration so far, the end packet three times), 100 ms of voice
  between keys, at the negotiated telephone-event payload type (101/8000 from Teams' media
  servers and native clients, 126/8000 from the web client). Verified in a loopback test
  (`media_loopback.rs`), not against a Teams IVR.
- webrtc-rs's sender drops every packet of a payload type its line did not negotiate, so
  telephone-event is no longer hidden from it next to Opus (G.711 still is). Our answers to an
  Opus offer now list the offer's telephone-event too, as a browser's do.
- The call window's Keypad (1:1 calls) sends `dtmf <key>`; the keys are not logged.

### Calling a phone number (PSTN)

- A number is a participant whose MRI is `4:` + the number (`Pstn="4:"`, `PstnExtension=";ext="`
  in the web client; a contact's phone becomes `4:` + the number without dashes or spaces). The
  web client rings it like a person: the same conversation POST, the offer marked
  `requiredFeatures` whenever the call is not a conference, `pstnContent` as for every call
  (`emergencyCallCountry` from the tenant's emergency-calling policy). IronTeams sends E.164
  (`4:+201001234567`) through `place_call`, with no `groupChat`.
- The web client checks the user's policy before placing the call (`handlePstnNotAllowed`,
  reason `PstnCallingNotAllowed`, and a "VoIP user PSTN call" dialog). The service-side refusal is
  mapped by slimcore to `EnterprisePstnForbidden` / `PstnNumberForbidden` /
  `EnterprisePstnInvalidNumber`; the HTTP codes behind those are not in the JS. IronTeams reads a
  403 or a licence/forbidden phrase as "You need a Teams Phone licence", 404/484 or an
  invalid-number phrase as a bad number, and logs the end's code, sub-code and phrase (numbers
  masked) so a live refusal can pin them down.
- Emergency numbers are refused before dialling (`calling::emergency`).

### Call park and consult transfer (not built)

- Park: `POST <call's park link>` with `{"hold": {"holdType": "callPark", "links":
  {"holdCompletion": <callback .../call/holdCompletion/>}}}` (`holdType` is `musicOnHold` for
  server hold, `sharedLineAppearance` for a shared line). The answer's
  `holdResponse.links.resume` is the unpark link; the pickup code is expected on
  `holdCompletion` (UNVERIFIED).
- Retrieve a parked call by code: a new call to `4:*14` (call park; `4:*13` is server hold) whose
  add-participant carries `replacementType: ReplaceCallWithPickupCode` and
  `pickupCode: <number>`; a transfer to `4:*13` carries `unparkContent: {pickupCode}`.
- Park by transfer: `POST <transfer link>` with `transferType` `TransferTypeTeamPark`,
  `TransferTypeSharedLinePark` or `TransferTypeServerHold`.
- Consult then transfer: `consultTransferCallAsync(targetCallId, targetMri, legId)` sends a
  standard transfer (`TransferTypeStandard`) of the first call whose target is the consulted
  call's other party, with that call's `replacementDetails` (and `isConsultative`), so the
  consulted call is replaced rather than a new one rung.
- All of these need a Teams Phone tenant with a call park policy to test; IronTeams has blind
  transfer only.

## Live reactions (built 2026-11-21; receiving verified live, sending fixed per a Teams web capture)

- **Not a published state.** Raise hand is `POST publishState` (`raiseHands`) with a `removeState`
  later; a reaction is a one-off message that floats and goes, so it has no state to remove.
- **Send:** `POST <conversation>/sendMessage` with `{from, messageContent: [{operationId, type:
  "Reaction", scope: "all", to: [], payload: {values: [{id, name, count: 1, attributes:
  {skinTone: null}}]}}]}`. Names: `like`, `heart`, `laugh`, `surprised`, `applause`.
  - Teams web, captured live 2026-11-21 (ids replaced): `POST
    https://api.flightproxy.teams.microsoft.com/api/v2/ep/<conv-host>.conv.skype.com/conv/<conversation-id>/sendMessage?i=…&e=…`,
    `from {displayName, endpointId, id, languageId, participantId}`, Laugh as `name: "laugh"` with
    `skinTone: null`. IronTeams sends the same body (no skin tone on any reaction; rusty-teams sent
    2 for like and applause).
  - First live run (build efca219): IronTeams floated its own reaction, but the Teams web
    participant saw none and IronTeams logged nothing (success was logged at debug). The URL
    came from the call's merged link map, which also holds the call leg's links (acceptance, media
    answer, renegotiation); IronTeams now takes a `sendMessage` link only when it names the same
    `conv/<id>` as the controller, else `<controller>/sendMessage`.
  - IronTeams: `controls::reaction_body`, `controls::send_message_url`, `NgcClient::send_reaction`,
    which logs each send at info (`reaction sent`, with the status and the URL's path); a refusal
    is a warning (`reaction not sent`) with the status and the start of the answer.
  - Second live run (2026-11-23, a 1:1 call IronTeams placed to a Teams web guest): again IronTeams
    floated its own reaction, Teams web saw none, and no refusal was logged. A placed 1:1 call
    was handed on with its links alone and no controller (only an attach answer's links named
    it), so `send_message_url` fell back to the link map's `sendMessage`: the call leg's, which
    answers 2xx and shows the reaction to no one. A conversation answer's links now name its
    controller (`conversationController`, as the attach answer's do), and with no controller
    known only a `conv/` link is taken (else the send fails as a refusal). `reaction sent` also
    logs the `participantId`/`endpointId` that `from` named, a failed send logs `reaction
    refused`, and our own reaction coming back on `receiveMessage` logs `own reaction echoed by
    the conversation` at info: the service took it and fanned it out.
  - To confirm live: that the Teams web participant now sees IronTeams's reaction, in a meeting
    and in a placed and an answered 1:1 call.
- **Receive:** the `conversation/receiveMessage` callback (already in our callback links) with
  the same `messageContent` items; the sender is the item's `from.id`, else the message's.
  Verified live 2026-11-21: a Teams web Like floated in IronTeams with the sender's name.
  - Source: rusty-teams `trouter_events.rs` (`receiveMessage` → `parse_reactions`).
  - IronTeams: `controls::parse_reactions`; the live driver logs each body at debug level and
    drops our own echo.
- **The window:** at most one reaction a second; each rises over the stage for 2.5 s (2 s standing
  still with reduced motion) and shows on the sender's tile and People row meanwhile.

## Open

- **TURN over TCP/TLS.** webrtc-rs 0.21.1 only relays over UDP. A network that blocks UDP 3478 needs a TLS shim to `turns:<gateway>:443`.
- **1:1 calls.** An outgoing 1:1 call to a Teams web guest worked both ways (2026-11-19, `call dial` and the GUI). Accepting a ring without an offer is built (above) but not verified; declining is not verified.
- **1:1 calls, live 2026-11-25 (0.1.9).** Placed and answered calls both failed; on 2026-11-24 (0.1.8, same 1:1 code) both worked.
  - Placed twice: no callback was logged and the screen stayed "Calling…" until it closed in under 60 s. The second call could be placed, so the first was over: the service ended it before any `progress`, or Cancel was pressed. The loop logged neither then.
  - Answered (a ring with no offer, so `fetch`): the attach answer's offer had two lines with named mids (`audio_0`, `video_1`) and a 100-SSRC video range. The 2026-11-24 offers had `0/1/2`. Our answer went in the acceptance, and 1.4 s later the call ended with 406, 4122 `FinalAnswerError`.
  - Live 2026-11-25 11:53 with a native (desktop) caller: the offer (`application/sdp-ngc-0.5`) has SDES `a=crypto` and a fingerprint but no `a=setup`. RFC 4145 §4.1 makes that offerer `active`; we answered `a=setup:active` too, and 0.3 s after the acceptance the caller ended the call (406/4122 `FinalAnswerError`), before ICE could finish. IronTeams now answers such an offer `a=setup:passive` and is the DTLS server (an answer without `a=setup` reads as `passive`). The working 2026-11-24 offers (Teams web) stated `a=setup:actpass`. Not yet verified live.
  - Live 2026-11-30 11:38, the same offer shape (`sdp-ngc-0.5`, `audio_0`/`video_1`): the `a=setup:passive` answer was refused the same way 1.2 s later, so the DTLS role was not (or not the only) cause. Every refused answer was labelled `application/sdp-ngc-1.0`; every `sdp-ngc-1.0` offer (numeric mids, a data line) answered with that label worked (2026-11-25 13:49 to 2026-11-26). IronTeams now labels an answer with the offer's NGC version (`SdpBlob::ngc_answer`), and when the service ends a call with 406/4122 it logs the caller's offer and our answer at info (ICE password and SDES keys redacted). Not yet verified live; if the label is not it, that log line shows the two SDPs to compare, and `IRONTEAMS_CALL_NO_OFFER=new-offer` tries the web client's way (attach without asking for the offer, then offer ourselves).
  - Placed to the same native user: no `ringing`, after 30 s `forwarded` to voicemail, which ended the call: `CannotSupportAnyMedia`, "Invalid SDP offer: no media acceptable". Our offer has only Opus (111) and DTLS; the web client also offers G722, PCMU and PCMA, and native clients add SDES `a=crypto`. Which one voicemail misses is not known. IronTeams can carry neither yet (Opus is the only codec in the pipeline; webrtc-rs has no SDES).
  - Our offer and answer put a docker bridge host (`172.17.0.1`, `172.18.0.1`) on the m-line and `c=`; the native offer names its relay there. IronTeams now writes the relay candidate there (else server reflexive, else host; RFC 8445 §5.1.4). Both sides do ICE, so this is unlikely to be why the callee did not ring.
  - The bursts of TURN `CreatePermission` 403 come in working calls too (2026-11-24, both directions), so they are not the cause.
  - Every 1:1 callback is now logged at info as one line: its kind, status or end code, whether it had an SDP, and its link names. Also logged: the outgoing screen's state changes and why its loop ended, the ring's caller kind and tenants, each side's transport and BUNDLE in the answer, and callbacks that came while answering. A callback that came during the acceptance POST never reaches the adopted call.
- **A meeting participant's call (ring), live 2026-12-03.** The ring was `multiParty` with `meetingProperties`; the attach answer's offer (`application/sdp-ngc-0.5`, no `a=setup`) had the media server's meeting lines (audio 1, `main-video` 2 and 5-13, sharing 3, data 4), every one `sendrecv`. Answered as a meeting participant, the service ended the call 0.2 s after the acceptance: 410/301000 `SdpParsingFailure`. Our answer's nine receive-only gallery lines stated no `a=x-ssrc-range`; every live line of every SDP the service took from us had one (the join offer's `1-1`, the 1:1 media-server answer's `N-N` on 2026-11-25), and rusty-teams answers a media server's receive-only line with `1-1`. IronTeams now answers such a line `a=x-ssrc-range:1-1`, and an `Sdp…` end logs the offer and our answer (redacted). Not yet verified live. Our camera also lands on the last `main-video` line (13), not the first: webrtc-rs gives the offered lines to the receive-only gallery lines first.
- **AEC delay.** The stream delay starts at a fixed 40 ms (AEC3 estimates the rest). It is not yet taken from cpal's measured latency.
- **Disconnected.** One short `Disconnected` → `Connected` blip was seen before leaving.

## Screen sharing: what the references say (research 2026-11-19, nothing verified live yet)

Sources, facts only: rusty-teams (MIT, `crates/calling/src/{video_layout,hold,signaling,sdp}.rs`,
`call/mod.rs`, test fixtures), mautrix-teams (AGPL, `docs/openapi/teams-webclient.yaml` from
captures of the web client, `pkg/msteams/{video,calls}.go`, `pkg/teamsmedia/{direct,sdp}.go`). No
code was copied from either.

1. **The sharing line.** A screen share is an ordinary `m=video` section with
   `a=label:applicationsharing-video`; the camera and the gallery are `a=label:main-video`
   (rusty-teams `sdp.rs` `LineRole`, mautrix-teams `teamsmedia/sdp.go`). There is no separate
   VBSS transport or protocol on the wire the web client uses; "applicationsharing" names the
   line. The session level of a media server's SDP announces it with
   `a=x-mediabw:applicationsharing-video send=8100;recv=8100` (rusty-teams fixture
   `teams_answer.sdp`; IronTeams's own live re-offer, fixture `teams_meeting_full_reoffer.sdp`).
2. **Codec.** H.264, `packetization-mode=1`. The media server's answer to a client offer names
   `H264/90000` with `profile-level-id=42C01E;packetization-mode=1;max-mbps=108000;max-fs=3600;
   max-br=2000;max-fps=3000`, `rtx` (apt) and AV1 as an alternative, `b=AS:2400`,
   `a=x-source-streamid:212` and its own `a=x-ssrc-range` (rusty-teams `teams_answer.sdp`). The
   media server's own re-offer lists `X-H264UC`, `H264` (107, `profile-level-id=42C02A`), `H265v2`,
   `x-ulpfecuc`, `VP8` and `rtx` on the sharing line (IronTeams live re-offer). The web client offers
   the sharing line with H.264 `profile-level-id=64001f` and screen limits
   `max-fs=8160;max-mbps=135000;max-fps=1500` and `a=x-signaling-fb:* x-message app send:src
   recv:src,vc` (rusty-teams `teams_offer.sdp`; `video_layout.rs` `SCREEN_REQUEST`). A
   constrained-baseline stream (42e01f) is the safe choice to send.
3. **Meetings: no renegotiation.** The web client offers the sharing line up front (sendrecv)
   when it joins, and switches sharing on or off by POSTing `UpdateMediaDescriptions` to the
   call leg's `updateMediaDescriptions` link:
   `{"UpdateMediaDescriptions": {"mediaDescriptions": {"descriptions": [{mid, direction, label?}…],
   "negotiationTag": "<participantId>;ss_1", "requestId": n}}}` — the sharing line
   `direction: sendonly, label: applicationsharing-video`, every other send-capable line
   `recvonly`; `requestId` increments per change and reappears as the roster streams'
   `mdRequestId`; answered 200 with `{code: 0, phrase: "Success."}`. Before a renegotiation the
   sharing mid is 11, after the media server's re-offer it is 3 (mautrix-teams openapi
   `/updateMediaDescriptions`, from captures; mautrix-teams `video.go` `SetVideo`). rusty-teams
   sends the same body with `direction: sendrecv` (`video_layout.rs` `MediaDescription`).
   The link arrives in the acceptance's or `call/mediaAcknowledgement/` callback's `links`; the
   client also publishes its own `updateMediaDescriptions` and `controlVideoStreaming` callback
   links in its acceptance (mautrix-teams `calls.go` `acceptanceLinks`; IronTeams already does).
4. **Meetings: who shares.** The enterprise web client also POSTs `updateParticipantProperties`
   on the conversation with `propertyBag.screenSharerAttributes {sequenceNumber, value {source:
   1}}` (202; the consumer client did not; mautrix-teams openapi). Roster endpoints list
   `call.mediaStreams[]` with `type: applicationsharing-video`, `sourceId` and a `send…`
   direction while someone shares (mautrix-teams `calls.go`; rusty-teams `roster.rs`); the
   meeting join's `callModalities` include `ScreenViewer` in mautrix-teams (`videoMedia`).
5. **Sender control.** The media controller tells the sender what to send through the
   `call/controlVideoStreaming/` callback: `controlInfo[{sourceId, fmtParams}]`, where
   `fmtParams` carries `max-fs`, `max-fps`, `max-br` and `KeyFrame=1` for a keyframe request.
   mautrix-teams routes the one naming its own sharing `sourceId` to the share encoder and waits
   up to 2 s for it before encoding (`video.go` `handleControl`, `connector/rtcvideo.go`).
6. **1:1 (direct) calls: renegotiation.** A person-to-person call has no media server to flip
   lines, so the client sends a new offer: POST to the call's `mediaRenegotiation` link
   `{"mediaNegotiation": {"callModalities": ["Audio", ("Video",) "ScreenSharer"], "sender",
   "links": {mediaAnswer, rejection}, "mediaContent": {blob, contentType, "requiredFeatures":
   "nonByPass", "negotiationTag": "<participantId>;ss_1", mediaLegId, …}}}`; the answer comes on
   `call/mediaAnswer/` (mautrix-teams `calls.go` `Renegotiate`; rusty-teams `hold.rs`
   `offer_modalities`, `signaling.rs` `renegotiation_body`). The web client's 1:1 offer has
   audio (mid 0), camera `main-video` (mid 1) and `applicationsharing-video` (mid 2); the
   sharing line is `sendonly` while sharing, `recvonly` while the other side shares, else
   `inactive` (mautrix-teams `direct.go`). A rejected sharing line is offered again under a new
   mid with the camera line's payload type.
7. **Bundling a media server's re-offer.** The media servers' re-offer gives audio, video and
   sharing different ICE credentials (and the sharing line its own port) yet lists every mid in
   one `a=group:BUNDLE`. mautrix-teams answers it with the accepted video lines bundled onto the
   audio transport (`teamsmedia/sdp.go` `answerSDP`). rusty-teams rewrites the directions of the
   answers it gets so its own sending is not stopped (`hold.rs` `keep_media_running`).

What IronTeams does with this (`calling::video`, `calling::media`, `calling::signaling::video`,
`ironteams/src/backend/call/share.rs`):

- **On by default** (shipped before a live run confirmed every media server takes it):
  `IRONTEAMS_SCREEN_SHARE=0` is the kill switch that goes back to the audio-only offer.
- A `MediaSession` built with `MediaOptions::video = [VideoRole::ApplicationSharing]` registers
  H.264 (`packetization-mode=1`, constrained baseline as `42c01f` at payload type 107 and
  `42e01f` at 108: webrtc-rs pairs H.264 by the first two bytes of `profile-level-id`, and the
  media servers write `42C0..` where browsers write `42e0..`) and offers one sendrecv video line
  labelled `applicationsharing-video` (the label comes from the track's stream id). It answers a
  media server's re-offer with audio plus the first sharing line, bundled on the audio transport
  (the line's own ICE credentials and candidates are replaced by the audio line's before
  webrtc-rs reads them). A `sendonly` sharing line is read as `sendrecv`, so our sender stays
  able to send, and answered `recvonly` on the wire (the direction the offer allows).
  `VideoRole::MainVideo` is the seam for the camera: same encoder, same `VideoSender`, the
  first `main-video` line.
- Meeting: start/stop is `UpdateMediaDescriptions` (`sendonly` + label, tag `;ss_1`), on the
  `updateMediaDescriptions` link, else `{callLeg}/updateMediaDescriptions`.
  1:1: start/stop is a `mediaNegotiation` re-offer with `ScreenSharer`, the sharing line
  `sendonly` (stop: `inactive`) and the camera line as the camera is (`recvonly` off). A browser
  that refused the sharing line (a port-0 stub with its label and no mid, seen after a hold on
  2026-11-20) gets it offered again on its own mid and label; the stub kept for a line not
  offered again keeps its label.
- 1:1, every SDP says what we send (2026-11-23: after IronTeams stopped a share, camera off the
  whole time, Teams web showed IronTeams's tile as an empty video box). webrtc-rs offers and
  answers every line it has a track for as sending. So the first offer of a 1:1 call (placed, or
  answering a ring without an offer) has the camera line `recvonly` and the sharing line
  `recvonly` (it said `inactive`, as the web client's own offer, until live 2026-11-30: a media
  server that took a placed call over mirrored the `inactive` sharing line in its re-offer, and
  the callee's share never arrived although its subscription was taken; the Teams client's own
  sharing line said `recvonly` until it presented). When their offer still leaves the sharing
  line `inactive` and someone presents on a call a media server routes, one re-offer of ours
  says it `recvonly` again (`live::reoffers` `reopen_due`; UNVERIFIED live that the server
  accepts it and then forwards the share); and every answer to the other side's offer (the
  ring's, and its re-offers mid-call) says on the camera line `sendrecv` only while the camera is
  on, on the sharing line `sendonly` only while we share, else `recvonly`, within what the offer
  allows (`sdp::direct_answer`). The answer to a browser's ring said the camera line `sendonly`
  before. Each 1:1 offer and answer logs its lines at info (`1:1 call offered`, `1:1 call
  answered`, `1:1 re-offer sent` with `callModalities` and the negotiation tag, `1:1 re-offer
  answered`, `1:1 media answer applied`) as `<mid> <label> <direction> <x-ssrc-range>`.
  UNVERIFIED that this was the empty box: the log of a share start and stop shows which SDP
  still said a video line sends.
- A keyframe goes out when the other side's receiver asks (RTCP PLI or FIR), when a
  `controlVideoStreaming` callback says `KeyFrame=1`, and when a negotiation places our line
  (again 1 s later); otherwise every 2 s by the clock, the last picture again when the source is
  still. The callback's `max-fs`, `max-fps` and `max-br` (units of 1200 bit/s) limit the encoder
  and 0 pauses it; REMB and the loss in receiver reports step the bitrate down (`calling::video::send`).
  An MS video source request (RTCP PSFB FMT=15) is dropped by webrtc-rs 0.21 before we see it.
- Capture: the ScreenCast portal (`ashpd`, monitors and windows, cursor embedded), the PipeWire
  node read by a `gst-launch-1.0 pipewiresrc` child (the portal's fd is its stdin) as raw I420
  at up to 1280x720 (the media server's answer allows `max-fs=3600`) and 15 frames a second,
  encoded in-process by OpenH264 at 1.5 Mbit/s (screen-content mode). Runtime needs GStreamer's
  PipeWire plugin (`pipewire-gstreamer` on Fedora). Windows has no portal: Screen or Window opens
  Windows' own share picker (`GraphicsCapturePicker`, initialized with one of the app's windows
  through `IInitializeWithWindow`, on a single-threaded-apartment thread of its own; cancel shares
  nothing), and the `GraphicsCaptureItem` it returns is read in-process with Windows Graphics
  Capture (`calling::video::win_capture`, `wgc`), scaled to I420 with black borders; a picked item
  that cannot be read is an error (there is no handle for another way). Where that picker is
  missing or failed to open, the app's own Share picker lists the monitors and the taskbar's
  windows with a picture of each (`calling::video::screencast::sources`, the command says
  `screen:<HMONITOR>` or `window:<HWND>`): a screen tries GDI (`BitBlt` plus the cursor), then
  Windows Graphics Capture, then `gst-launch-1.0 d3d11screencapturesrc` if GStreamer is
  installed; a window tries Windows Graphics Capture (reads it while covered; yellow border off
  where Windows 11 allows), then `PrintWindow`; with nothing listed, the main screen. A closed
  window or picked item ends the share with a note, an unplugged monitor gives way to the main
  one, a picture black for 3 s (protected video) shows a note, a slow capture lowers its frame
  rate to 5 at the least. macOS runs `gst-launch-1.0 avfvideosrc`. The capture spike:
  `cargo run -p calling --example screencast -- 5 /tmp/share.h264`, then `ffprobe` the file.

UNVERIFIED (each needs a live run with the official client watching): that the media server
accepts IronTeams's join offer with a sharing line but no `main-video` line; that a browser peer of a
1:1 call binds our `42c01f` track when it answers `42e01f`; that a sharing line
answered `recvonly` can then be flipped to sending by `UpdateMediaDescriptions`; that the media
server forwards a share without `updateParticipantProperties`; whether `controlVideoStreaming`
must be waited for before the first keyframe; the 1:1 re-offer's answer path.

## Camera video: what the references say (research 2026-11-19, nothing verified live yet)

Sources, facts only, as for screen sharing: rusty-teams (`video_layout.rs`, `roster.rs`,
`push.rs`, `hold.rs`, `send_control.rs`, `call/mod.rs`, fixtures `teams_offer.sdp`,
`teams_answer.sdp`, `teams_p2p_offer.sdp`, `meeting_join_answer.json`), mautrix-teams
(`docs/openapi/teams-webclient.yaml` from web-client captures, `pkg/msteams/{video,calls}.go`,
`pkg/teamsmedia/{direct,sdp,video}.go`, `pkg/connector/rtcvideo.go`). No code was copied.

1. **The camera line.** The camera is sent on the first `a=label:main-video` line: mid 1 in a
   meeting offer and in a 1:1 offer (audio 0, main-video 1, applicationsharing-video 2); after a
   media server's re-offer it is mid 2 (rusty-teams `video_layout.rs` `CAMERA_MID`;
   mautrix-teams `direct.go`; openapi `/updateMediaDescriptions`). The web client's meeting offer
   has main-video mids 1-6 `sendrecv` and more `recvonly` gallery lines; only the camera line
   carries a 100-SSRC `a=x-ssrc-range` (rusty-teams `teams_offer.sdp`). The 1:1 offer writes
   `a=x-source:main-video` on it (`teams_p2p_offer.sdp`; mautrix-teams `sdp.go`).
2. **Codec.** Plain H.264 `packetization-mode=1` (payload type 107 in the media servers'
   answers: `profile-level-id=42C01E;max-mbps=108000;max-fs=3600;max-br=2000;max-fps=3000`, with
   `rtx`, `b=AS:2400`, `a=x-source-streamid` per line). No VP8, VP9 or X-H264UC in a captured
   meeting SDP; a 1:1 peer offers X-H264UC and X-MSAV1 next to plain H.264 107. `max-fps` is in
   hundredths, `max-br` in units of 1200 bit/s (rusty-teams `send_control.rs`).
3. **Meetings: on and off.** `UpdateMediaDescriptions` on the call leg's
   `updateMediaDescriptions` link, as for a share: camera on is the camera mid `sendrecv` with
   `label: main-video` and tag `;v_2`; off is that mid `recvonly`, no label, tag `;v_1`
   (openapi; mautrix-teams `video.go`). The web client first POSTs `applyChannelParameters` with
   `maxVideoSendCapabilities` (`max-width`, `max-height`, `max-fps: 30`, `max-streams`,
   `max-layers`); rusty-teams sends it without the `caps` wrapper mautrix-teams uses.
4. **1:1 calls: on and off.** A re-offer on `mediaRenegotiation` with `callModalities` `["Audio",
   "Video"]` (plus `ScreenSharer` while sharing), the main-video line `sendrecv` when on and
   `recvonly` when off (mautrix-teams `calls.go` `Renegotiate`, `direct.go`). There is no
   camera counterpart to `ScreenSharer`; the modalities are `Audio`, `Video`, `ScreenSharer`,
   `ScreenViewer`.
5. **Receiving in a meeting** needs a subscription: `applyChannelParameters` on our `recvonly`
   gallery mid with `mediaParameter` a JSON string of `{"controlVideoStreaming": {sequenceNumber,
   controlInfo: {sourceId: <participant's MSI>, streamMsid: <that line's x-source-streamid>,
   fmtParams: [{max-fs, max-mbps, max-fps, profile-level-id}]}}}`; `sourceId: -1` unsubscribes
   (rusty-teams `video_layout.rs`; mautrix-teams `video.go`). A participant's MSI is the
   `sourceId` of a `main-video` stream in the roster's `endpoints[*].call.mediaStreams[]` whose
   direction sends; an incoming SSRC maps to its line by `a=x-ssrc-range`.
6. **Receiving in a 1:1 call**: the other side's camera arrives on the main-video line with no
   subscription ("the one camera line carries both ends' cameras", mautrix-teams `video.go`
   comment; no capture).
7. **Keyframes.** Teams asks us with `controlVideoStreaming` `KeyFrame=1` (mautrix-teams rate
   limits to one a second); we ask with RTCP PLI (and FIR) on a new stream's SSRC.
8. **Incoming video calls.** A call is a video call when the trouter event is 109, when
   `callNotification.callModalities` has `Video`, or when the offer's main-video line sends
   (rusty-teams `push.rs`). Accepting with video names `acceptedCallModalities: ["Audio",
   "Video"]` and answers the main-video line `sendrecv` (rusty-teams `call/mod.rs`);
   mautrix-teams accepts with `["Audio"]` and turns video on afterwards with a re-offer.

What IronTeams does with this (`calling::video::{camera, receive}`, `ironteams/src/backend/call/camera.rs`):

- **On by default**: the main-video line is offered unless `IRONTEAMS_CAMERA=0` (like
  `IRONTEAMS_SCREEN_SHARE=0`), first among the video lines, so it is mid 1. With the kill switch the
  Camera buttons stay disabled. Without GStreamer the camera (and, on Linux and macOS, the share)
  fails with a calm "needs GStreamer, which isn't installed" message instead of the OS error.
- Capture: the Camera portal (`ashpd` `desktop::camera`: `IsCameraPresent`, `AccessCamera`,
  `OpenPipeWireRemote`); a `gst-launch-1.0 pipewiresrc fd=0` child with no node named reads the
  first camera on that remote. When the portal is missing or sees no camera, `v4l2src` reads
  `IRONTEAMS_CAMERA_DEVICE`, else the camera chosen in Settings > Devices, else `/dev/video0`. A
  refused portal request is an error, not a V4L2 fallback. `decodebin` handles MJPEG cameras;
  frames are I420 640x360 (letterboxed) at 15 fps, encoded by OpenH264 in camera mode at
  600 kbit/s, a keyframe every 2 s or on `KeyFrame=1`.
- Meeting: on/off is `UpdateMediaDescriptions` (`sendrecv` + label with `;v_2`, `recvonly` with
  `;v_1`). No `applyChannelParameters` yet. 1:1: on/off is a re-offer with `Video`, the line
  `sendrecv`/`recvonly`, the sharing line kept as it is.
- Self-view: every second camera frame, mirrored and reduced to at most 320 px wide, drawn in our
  own tile.
- Receiving: every remote video track's RTP goes to `MediaEvents::video`; a PLI goes out at its
  first packet, after a decode failure, and when the depacketizer drops an access unit on a
  sequence gap (so a concealed loss, which OpenH264 does not report as an error, still triggers a
  fresh keyframe; the per-track request is debounced to 500 ms and the sender PLI throttled to one
  every 2 s). The first track that sends a keyframe is depacketized (single NAL, STAP-A, FU-A; a
  lost packet drops its access unit), decoded by OpenH264 on a thread of its own, area-average
  downscaled to the tile's width (not point-sampled, so no aliasing; the 1:1 remote camera is
  decoded up to 1280 wide) and drawn in one person's tile: the other person in a 1:1 call, in a
  meeting the person heard now, else the first other person. Each line logs `remote video stats`
  every 5 s (decoded/drawn WxH, step, fps, kbit/s, packets, lost, au_dropped, queue_full, plis).
- "Accept with video" answers with audio (as mautrix-teams) and turns the camera on once the call
  runs. The pre-join Camera switch does the same for a meeting join.
- Video call (a 1:1 chat header's call dropdown, Alt+Shift+V; built 2026-11-23, UNVERIFIED live):
  `place_call` with `callModalities` `["Audio", "Video"]` and the first offer's main-video line
  `sendrecv` (sharing line `recvonly`), so the callee should ring it as "Incoming video call". Once
  connected the camera opens as after "Accept with video" and the usual 1:1 camera re-offer
  follows. With `IRONTEAMS_CAMERA=0` (or no main-video line) the call goes ahead as the audio
  call, with a banner. Not yet checked live: how Teams shows our tile between the connect and the
  camera's first frame, and what it shows when the camera then fails to open (the first offer
  said `sendrecv`; no re-offer switches it to `recvonly`).

UNVERIFIED (each needs a live run): that a meeting's media server accepts IronTeams's join offer with
one sendrecv main-video line and no gallery lines; whether `applyChannelParameters`
`maxVideoSendCapabilities` must precede `;v_2`; that the media server forwards our camera without
it; that `pipewiresrc` with no node picks a portal camera (and which one when there are several);
what a meeting's main-video line receives without a subscription (likely nothing: meeting video
needs the `controlVideoStreaming` subscription and MSI mapping, not built); that a 1:1 peer's
camera arrives on our main-video line and decodes; that a browser peer takes our `42c01f` stream;
the bitrate and size the web client sends.

## Remote video: viewing a share and the meeting gallery (2026-11-19, everything UNVERIFIED)

Facts only, from rusty-teams (`video_layout.rs` `SourceRequest::body`, `SlotTable`,
`plan_receive`; `video_receive.rs` `reselect`; `roster.rs` `video_candidates`, `screen_share`;
`sdp.rs` `stream_lines`) and mautrix-teams (`pkg/msteams/video.go`). No code was copied and
nothing here ran against a live call yet.

1. **Who shares, who sends a camera.** A participant's endpoint in the call lists
   `call.mediaStreams[]`; a stream of `type` (or `label`) `applicationsharing-video` whose
   `direction` is `sendonly` or `sendrecv` is a share, a `video`/`main-video` stream that sends is a
   camera. Its `sourceId` is the MSI a subscription names.
2. **Receive lines.** The web client's meeting offer has the camera line, receive-only
   `main-video` gallery lines (rusty-teams offers nine) and the sharing line. The media server's
   answer gives each line an `a=x-source-streamid`: the line's `streamMsid`.
3. **Subscription.** `POST <applyChannelParameters>` (a call-leg link) with
   `{"applyChannelParameters": {"multiChannelParameter": {"mids": [<our mid>], "mediaParameter":
   "<JSON string>"}}}`, the string being `{"controlVideoStreaming": {"sequenceNumber": n,
   "controlInfo": {"sourceId": <MSI or -1>, "streamMsid": <x-source-streamid>, "fmtParams":
   [{"max-fs", "max-mbps", "max-fps", "profile-level-id": "64001f"}]}}}`. `sourceId: -1` frees
   the line. A share is subscribed the same way on the sharing line (rusty-teams asks
   `max-fs=8160`, `max-fps=1500`); a gallery tile with `max-fs=920` (640x360).
4. **1:1 calls** need no subscription: the other side's camera comes on the main-video line and
   its share on the sharing line after its re-offer with `ScreenSharer`. The receiver answers
   that line `recvonly` with `callModalities` naming `ScreenViewer` (NoSlacking
   `docs/research/teams-calls.md` §C.6, recorded from the web client; its `sdp.rs` `modalities`
   derives them from its own lines: `Video` while the camera line sends, `ScreenSharer` while the
   sharing line sends, `ScreenViewer` while it receives), and every video line of the answer
   states `a=x-signaling-fb:* x-message app send:src recv:src,vc` (the web client's shape in
   mautrix-teams `teamsmedia/sdp.go` `writeVideoLine`, rusty-teams `sdp.rs` `signal_rtp_line`,
   NoSlacking `video_line`; all three write it on every answer, a 1:1 one included). No source
   request (`sr`, `controlVideoStreaming`) and no data-channel message appears in a recorded 1:1
   call (NoSlacking §F.4, stages 4 and 5). See "A native caller's share in a 1:1 call" below.
   Not when a media server took the call's media over (live 2026-11-25, a Teams web user in
   the same tenant called IronTeams): its media restart offer has `a=x-plaza-msi-range`, ten
   `main-video` lines and `a=x-source-streamid` on each line, the server's answers give our lines
   their own SSRC ranges, the roster names the other side's share by `sourceId`, and while
   IronTeams shared, `controlVideoStreaming` asked it for that share's MSI: the receiver
   subscribes. IronTeams now subscribes in any call whose lines carry stream ids
   (`RemoteVideo::subscribes`), and declares the first SSRC of each `a=x-ssrc-range` so
   webrtc-rs (rtc 0.21.1) keeps the packets (it binds an undeclared SSRC only with a single RTP
   line, or by a `rid`). UNVERIFIED live: that the server answers the subscription and sends from
   the range's first SSRC.

What IronTeams does (`calling::signaling::{roster, video}`, `calling::media`,
`ironteams/src/backend/call/remote_video.rs`):

- Every remote video packet carries the mid of its line (webrtc-rs's receiver for the track,
  looked up in the peer connection's transceivers). One OpenH264 decoder per line: the sharing
  line draws on the stage (`VideoSlot::Content`), a gallery line in the tile of whom it is
  subscribed to (`VideoSlot::Gallery`), anything else (`VideoSlot::Remote`) in the other
  person's tile: in a 1:1 call the other side, in a meeting only when there is one other person.
  With more, that picture is a stream the media server sent unasked, and nothing maps it to a
  person yet (the video packets' CSRCs are not read), so no tile shows it: live 2026-11-25 in a
  meeting of five it showed in the tile of whoever spoke, under that person's name, whoever sent
  it. Not showing it was chosen over an unnamed tile on the stage, which would be a picture of
  nobody in particular next to everyone's avatars. A line quiet for 10 s is cleared.
- A meeting join offers nine receive-only `main-video` lines after the video lines when
  `IRONTEAMS_CAMERA` not `0` (`MediaOptions::receive_slots`); `from_teams_with` keeps that many main-video
  sections of the answer. A media restart (lobby admission: a full new offer) is answered on a
  fresh session built as the join's (`talk::media_options`), with the slots capped at the offer's
  `main-video` lines beyond the camera's: webrtc-rs gives each offered line to a line of ours not
  placed yet, a receive-only one first, in order, so a spare slot would take the sharing line.
  The camera takes the offer's first `main-video` line, as the web client and rusty-teams
  (libwebrtc) place it: `MediaSession::accept_offer` has the not yet placed camera read as
  receive-only while the offer places the lines (it was made before the slots) and sending again
  before the answer, unless that first line is offered `recvonly`. On the admission offer the
  camera takes mid 2, the slots 5-13 and the sharing line stays 3 (`calling` test
  `a_fresh_meeting_session_places_its_gallery_lines_on_the_restart_offer`; until 2026-12-03 the
  slots took 2 and 5-12 and the camera 13). A multi-party ring answered as a meeting participant
  caps its slots the same way when the ring carries the offer (`participant_media_options`); an
  offer that only comes with the attach answer gets the join's nine. Until 2026-11-25 the
  fresh session had no slots: `remote video lines slots=0 share=false`, nothing subscribed. Its
  lines' stream ids are read from that offer once it takes over, and every subscription is sent
  again. A re-offer on the same session keeps the stream ids it leaves out. UNVERIFIED: that the
  admission offer carries `a=x-source-streamid` on its lines (the running meeting's re-offer
  does; the captured admission offer's shape in `teams_meeting_full_reoffer.sdp` has none).
- The log says what each negotiation left (INFO): `remote video lines phase=join|reoffer|restart|direct
  slots=N slot_lines=N share=bool share_mid=…` (`slots`: gallery lines that can be subscribed,
  placed and with a stream id; `slot_lines`: placed at all), then per line `remote video line
  started mid=… slot=…`, and per subscription `video subscription sent`, then `video subscribed`
  or (WARN) `video subscription refused`, each with mid, source, stream and sequence. After each
  negotiation it also logs `negotiated video feedback` once per `m=video` line (the `rtcp-fb`
  types, the extmaps, and any `b=`/`max-fs`/`max-br`/`max-fps`), so a live run can confirm from the
  SDP actually negotiated whether transport-cc/REMB is present (measurement only, no SDP change).
- A join that offers video lines is laid out as the web client's (camera mid 1, gallery 2-10,
  sharing mid 11; `IRONTEAMS_MEETING_VIDEO_LAYOUT=sharing-second` puts the sharing line at mid 2,
  IronTeams's first layout), every video line states `a=x-signaling-fb:* x-message app send:src
  recv:src,vc` and an `a=x-ssrc-range` (`1-1` when it sends nothing). Our answer to a media
  server's offer (one whose video lines state `a=x-signaling-fb`: a restart, a re-offer, a
  multi-party ring) states the same feedback on each live video line, the sharing line included,
  as rusty-teams answers (live there); a browser's 1:1 offer states none and its answer is
  unchanged. UNVERIFIED live in IronTeams. The join declares
  `callModalities: ["Audio"]` and no `mediaDescriptions`: a join that declared only `Audio` kept
  audio up but had every video line answered with port 0, and a join that declared the lines
  (`ScreenViewer`, `mediaDescriptions` naming every video mid 1-11 `recvonly`, `requestId` 1,
  `applyChannelParameters` `sendSideBWSeed`) was taken (201) and ended within 1.5 s by a
  `conversationEnd` and `callEnd` of 410, subCode 301999, "InvalidFinalAnswerMediaDescriptions"
  (both live 2026-11-20, the second on `b1d38a7`; the offer had 13 lines, data at mid 12).
- UNVERIFIED, ON by default since 2026-11-21 (`IRONTEAMS_MEETING_VIDEO_DESCRIBE=0` is the kill
  switch; see "Audio-only fallback" below): the join names `ScreenViewer` and
  declares only its send-capable video lines (`sendrecv`/`sendonly` in the offer: camera mid 1,
  sharing mid 11), each `recvonly`, plus the bandwidth seed; a receive-only gallery line is never
  named, and with no send-capable line the list is empty. Why: the web client's captured join
  names mids 1-6 and 11, exactly the lines its SDP offers `sendrecv`, and never its `recvonly`
  7-10 (mautrix-teams openapi `TeamsSdp`, `MediaDescriptions` "the send-capable m-lines");
  rusty-teams joins with `descriptions: []`; mautrix-teams names every video mid, but offers
  every video line `sendrecv`. IronTeams's refused join named nine `recvonly` gallery lines. Certain:
  the phrase names the join's media descriptions, the only body change. Guessed: that the
  receive-only lines are what made them invalid. Not yet run live: the new offer (layout,
  `x-signaling-fb`, `1-1` ranges, all from the same commit) joined without descriptions; the last
  good join had IronTeams's earlier offer.
- A meeting may switch only the lines its join declared (`calling::signaling::bodies::
  declared_video_mids`, kept on the call): after the default join (no `mediaDescriptions`)
  Share and Camera stay disabled ("Sharing/Video isn't available in meetings yet") and no
  `UpdateMediaDescriptions` is ever posted, whatever ports the answer gave the lines (the
  audio-only fallback below joins like this, with no video lines at all). With the lines declared
  (the default) the update names only the declared lines (camera mid 1,
  sharing mid 11) that are also live, as the web client's updates name only its send-capable
  mids, with a call-wide `requestId` (UNVERIFIED live). A declared line the media server answered
  with port 0 is never named either ("Sharing/Video isn't available in this meeting").
- **Live 2026-11-20 (binary `89dbf86`, `IRONTEAMS_CAMERA=1 IRONTEAMS_SCREEN_SHARE=1`), why.** The
  default join (`callModalities: ["Audio"]`, no `mediaDescriptions`) had its video lines answered
  live (`remote video lines slots=9 share=true`), so the old gate (port liveness) enabled Share.
  Sharing posted `UpdateMediaDescriptions` naming mids 1-10 `recvonly` and 11 `sendonly`
  (`applicationsharing-video`, tag `;ss_1`, `requestId` 2): 400, subCode 10146, media
  controller `operationFailure` 1047 "Invalid MediaDescriptions". About 0.2 s later, before IronTeams
  sent anything else, `call/end` came: 410, subCode 301999, "InvalidUpdatedMediaDescriptions"
  (`clientError`, `MidCallFailure`). IronTeams's `contentSharingLeave` went out after that (0.5 s)
  and was 404 ("could not be resolved"): the 400 itself ends the call, not a follow-up of ours.
  So a refused update is unrecoverable; the only safe path is never to send one the join did not
  set up. (A failed update still stops the share locally with the error banner.)
- On every roster change (and a new answer) the gallery is re-planned: the others whose camera
  sends, latest speakers first; a slot keeps its person while they still send. Changed slots are
  subscribed in order through one queue (`sequenceNumber` rising per call), on the
  `applyChannelParameters` link, else `{callLeg}/applyChannelParameters`.
- Someone else's share (roster) is subscribed on our sharing line (needs
  `IRONTEAMS_SCREEN_SHARE` not `0`), and named: the call window's View menu enables "Focus on content",
  switches to it when a share starts (and back to the gallery when it ends) and shows
  "<name> is presenting". In a 1:1 call the share's first picture does the same, named after the
  call.

UNVERIFIED (each needs a live run): that the media server accepts the nine receive-only lines in
IronTeams's join offer; that the answer carries `x-source-streamid` on them; that
`applyChannelParameters` is among the call leg's links (or the `callLeg` fallback works); that
the server sends on a slot after the subscription and that webrtc-rs reports it on that line's
receiver (Teams names no SSRCs); whether a subscription must precede the first keyframe or
answer a `controlVideoStreaming`; that the sharing line, which is also our sending line, receives
someone else's share once subscribed; that a 1:1 peer's share arrives on our sharing line. Not
done: answering an RTCP PLI on our own lines with a keyframe (webrtc-rs delivers inbound RTCP to
the application only through an interceptor that marks it; IronTeams still sends a keyframe every
2 s and on `KeyFrame=1`).

## A native caller's share in a 1:1 call (live 2026-12-14 and 2026-12-15; fix UNVERIFIED live)

- **Seen.** A 1:1 call from a colleague on the Teams desktop client, answered as a direct call
  (`answer_as=Direct`), audio only, 0.2.23. Their offers are the native client's
  (`application/sdp-ngc-0.5`, mids `audio_0`/`video_1`, a 100-SSRC range per video line,
  `a=rtcp-fb:* x-message app send:src,x-pli recv:src,x-pli`). When they presented, their
  re-offer added `appsharing_3` (`applicationsharing-video`, `sendonly`, its own SSRC range);
  IronTeams answered it `recvonly` (H.264), the `media_answer` POST got 202, the next re-offer
  re-added their `x-data` line (declined) and offered the sharing line with H.264 alone, and then
  nothing: not one RTP packet of the share arrived (`video_in=0/0`; the inbound probe, which sees
  every packet bound or not, logged only the audio SSRC). Teams web showed them presenting.
- **Every earlier 1:1 share from a native client failed; every one from a browser worked.**
  The logs since 2026-11-24: Teams web peers (`sdp-ngc-1.0`, numeric mids, one SSRC per line)
  re-offered their share on mid 2 or 4 and it drew (2026-12-02 19:24, 2026-12-06 11:39,
  `video_in=1457`). A native caller on 2026-12-06 07:46 re-offered `appsharing_3` three times;
  our answer declined it each time (the BUNDLE group handed to webrtc-rs left it out, fixed by PR
  #223) and it never drew. 2026-12-14 was the first native share after that fix: accepted, and
  still no packet.
- **What differed from the web client's answer.** Our answer said `callModalities: ["Audio"]`
  (a fixed constant for every 1:1 media answer) where the web client says `["Audio",
  "ScreenViewer"]` while it receives the share, and it stated no `a=x-signaling-fb` on its video
  lines (only answers to a media server did) where every reference client states it on every
  answer. A browser sender sends on a negotiated `sendonly` line whatever the answer's
  modalities say; a native sender evidently does not. UNVERIFIED which of the two (or both) the
  native client waits for: both now match the web client.
- **What IronTeams does now.** A 1:1 media answer names its modalities from our answer SDP
  (`calling::signaling::video::direct_modalities`; a meeting's stay `["Audio"]`), and an answer
  to a native client's offer (its video lines state RTCP source requests) states
  `a=x-signaling-fb:* x-message app send:src recv:src,vc` on each live video line
  (`media::sdp::to_teams`, `video_source_request_fb`); a browser's answer is unchanged.
  The live log says `1:1 media answer modalities modalities=[Audio, ScreenViewer]`.
- **Who presents.** A 1:1 roster names no media stream and no content-sharing session, so
  nothing ever said the peer presented (`someone else's share presenting=true` never appeared).
  `share=false` in `remote video lines` only means no sharing line carries an
  `x-source-streamid` (none can be subscribed: never in a person-to-person call); the line was
  routed to the stage (`share_mid=Some("appsharing_3")`), and the stage shows a share as soon as
  frames arrive (`has-content`). Now a 1:1 call that no media server routes takes the presenter
  from the re-offer too: their live sharing line sends and our answer receives on it
  (`remote_video::peer_shares`), so the stage names the other person (`the other side's share,
  by its re-offer shares=true`) and clears when their stop declines the line.
- **Still nothing (live 2026-12-15, 0.2.24).** With both of the above (`modalities=[Audio,
  ScreenViewer]`, `a=x-signaling-fb` on our lines), a native caller's share re-offer
  (`appsharing_3 applicationsharing-video sendonly 46347-46446`) answered `recvonly` still sent
  not one packet (`video_in=0/0` for the whole call; `remote video lines phase=reoffer slots=0
  slot_lines=0 share=false share_mid=Some("appsharing_3")`). The same morning a call IronTeams
  placed to the same person went through a media server: when they presented, our subscription
  (`video subscription sent mid=2 source=Some(415)`, then `video subscribed`) made the server ask
  them, and the first packet came about 20 s later (1920x1080). In a call no media server routes,
  nobody asked the native sender.
- **The RTCP video source request (fix UNVERIFIED live).** A native Teams sender's offer declares
  `a=rtcp-fb:* x-message app send:src,x-pli recv:src,x-pli`: it takes Microsoft's Video Source
  Request ([MS-RTP] §2.2.12.2, an RTCP application-layer feedback message: PT=PSFB 206, FMT=15,
  AFB type 1; [MS-SDPEXT] §3.1.5.30), "notify the sender that the receiver wants to watch a
  specific video source with the video parameters in the message", which the media server sends
  the real source on a subscriber's behalf (§4.13). IronTeams now sends it itself: on each 1:1
  re-offer answered on the running session, for each line of their offer that takes the request
  (`recv:src`), that they send on and our answer receives on (`media::sdp::source_request_lines`),
  one request (`media::source_request::VideoSourceRequest`): sender SSRC ours on that line,
  media source SSRC the first of their line's `a=x-ssrc-range` (the one webrtc-rs takes),
  requested MSI `SOURCE_ANY` (0xFFFFFFFE, "the sender selects the video source"), K=1, one entry
  (H.264 at the line's payload type, constrained baseline; a share up to 1920x1080 with the
  1080 preferred resolution and 1.875 to 15 fps, a camera up to 1280x720), sent reduced-size
  (RFC 5506) at 0, then 4 times every 190 ms, then 5 times every 3 s with the same request id
  (§3.2.2, §4.13). A new share (new line, SSRC or payload type) gets a new request id; a line that
  stops is no longer asked. The answer to a native offer declares `a=rtcp-fb:* x-message app
  send:src recv:src` and `a=rtcp-rsize` on each live video line (§3.1.5.30.3: required with
  `a=rtcp-fb`); not `x-pli` (Microsoft's extended PLI, which IronTeams neither sends nor reads).
  The live log says `video source request sent mid=appsharing_3 ssrc=… request_id=… attempt=1`
  through `attempt=10`, and the inbound probe's `first RTP packet of a declared stream` on the
  share's SSRC once it works. UNVERIFIED: that the native sender answers it; which MSI and media
  source SSRC it expects (the spec names no value for the latter in a 1:1 call); whether it sends
  from the range's first SSRC (webrtc-rs keeps only that one); the entry's values (no capture of a
  reference client's request). A camera line they send is asked for the same way. Not done: the
  call's first answer (a native caller whose camera is on from the start) and a re-offer answered
  on a fresh session (a restart) send no request.
- **Not done, no reference evidence.** Their `x-data` line is still declined in a 1:1 call (the
  references open the data channel only in meetings, NoSlacking aside).

## Our share in a 1:1 call a native caller placed (live 2026-12-15; fix UNVERIFIED live)

- **Seen.** 0.2.24, an incoming 1:1 call from a native Teams user, answered as a direct call. His
  offer had `audio_0` (`main-audio`) and `video_1` (`main-video`, `recvonly`) and no sharing line.
  When the user shared a window, our re-offer said `ScreenSharing` (`callModalities [Audio,
  ScreenSharing]`, tag `;ss_1`) but carried no sharing line: `offered=audio_0 main-audio sendrecv,
  video_1 main-video recvonly …, - data declined`. He answered `- video declined`, 9 video packets
  left (to a line nobody negotiated) and he saw nothing. A call IronTeams placed the same day had
  `applicationsharing-video` in our first offer, and our share reached the same person.
- **Root cause.** The session has a sharing line (webrtc-rs transceiver) from the start, but his
  offer had none, so nothing placed it. Our next offer adds it (webrtc-rs gives it the next numeric
  mid, `0` next to his named mids), and `media::sdp::to_teams_reoffer` then dropped every line
  beyond the negotiated set (`in_negotiated_order`), so the re-offer went without it.
- **What IronTeams does now.** A re-offer keeps the negotiated lines as before and adds, after
  them, a video line of ours whose role no negotiated line carries, on its own mid, labelled from
  its stream (`applicationsharing-video`), with its own `a=x-ssrc-range` and
  `a=x-signaling-fb`, in the BUNDLE group: as a native client adds its own `appsharing_3` line
  when it presents. The share re-offer says it `sendonly` and stopping says it `recvonly` (as every
  1:1 re-offer says the sharing line, `share::direct_offer`); the camera line `video_1` is as it
  was. Once answered the line is negotiated, so later re-offers (hold, camera, a new share, the
  re-offer that reopens the sharing line) keep it on the same mid. A camera line is added the same
  way on a call whose offer had no video line. Calls IronTeams placed already offer both lines
  and are unchanged. Every 1:1 re-offer after answering such a call (hold and camera too) now
  carries the added line, `recvonly` or `inactive` while not sharing.
- **UNVERIFIED live:** that the native client accepts a line it did not offer, on a numeric mid
  (`0`) next to its named ones, and receives our share on it; that it then re-offers with that line
  kept (a re-offer of his without it would be refused by webrtc-rs); and whether it needs our
  re-offer to declare the RTCP video source request (`a=rtcp-fb:* x-message app send:src
  recv:src`) on the line before it asks for our share (our re-offers state only
  `a=x-signaling-fb`).
- **Logs.** The `re-offer sent` line's `offered=` is our re-offer as it went on the wire. The `SDP
  negotiated: they answered our offer` line shows our offer as webrtc-rs made it, before the 1:1
  direction rewrite (`video_1 main-video sendrecv` there, `recvonly` on the wire).

## A native 1:1 call that never connected: no server reflexive candidate (live 2026-12-15; fix UNVERIFIED live)

- **2026-12-15 10:49:04.** An incoming 1:1 call from a native Teams user was answered, ICE stayed
  `Checking`, and 12.5 s later the service ended it: 410/3808 `MediaError`. His offer had relay,
  host and TCP server reflexive candidates but no UDP server reflexive one: his only UDP path was
  his relay. Ours had host and relay only (`before=host=7 relay=7 after=host=7 relay=1`): IronTeams
  never had a server reflexive candidate. So the pairs were our relay to his relay, refused
  (`CreatePermission` 403 from our relay, 19 of them; UNVERIFIED which remote candidates they were
  for, since webrtc-rs logs the 403 without the peer address), and our host to his relay, which
  his relay does not let in (it permits only the addresses we advertised: private hosts and our
  relay). A call at 10:03 that worked had the same 19 403s and connected `relay -> srflx`, our
  relay to his server reflexive address; other calls that day connected `host -> relay`.
- **Root cause.** webrtc-rs 0.21.1 gathers server reflexive candidates only from `stun:` URLs
  (`RTCStunGatherer::gather_srflx_candidates`), never from a TURN allocation, and IronTeams gave it
  `turn:` URLs only.
- **Fix.** The relay `resolve_ice_servers` finds over UDP is also named as a STUN server
  (`stun:<relay address>:3478`, no credentials; `relay::udp_ice_servers`). The relays answer an
  unauthenticated Binding with XOR-MAPPED-ADDRESS (probed by hand 2026-12-15 against
  `52.115.153.39:3478` and `gateway-us`). The relay's address, not a gateway name: webrtc-rs takes
  a Binding answer only from the address it asked. Not over the TLS shim (a Binding through it
  would report the TLS connection's mapping) and not when no relay was found (the plain gateway
  name). webrtc-rs sends one Binding per local socket, so our SDP keeps the first server reflexive
  candidate per transport, as it does relays; the relay stays on the m-line.
- **UNVERIFIED live:** that the next such caller connects (`srflx -> relay` or `relay -> srflx`
  in the selected-pair log); that the server reflexive candidates show up in
  `candidates for Teams SDP` (`srflx=1` after the cut); our NAT's behaviour (a symmetric NAT
  would still leave no path); the effect with Cloudflare WARP on (the server reflexive address is
  then WARP's egress, which may not take unsolicited packets).

## A running 1:1 call that dropped after a short network break (live 2026-12-15; fix UNVERIFIED live)

- **2026-12-15 13:11 (v0.2.24).** An incoming native 1:1 call connected at 13:11:47
  (`relay -> srflx over udp`, 0% loss). At 13:12:53 ICE went `Disconnected` and the call showed
  Reconnecting: audio in fell to 36 packets, then 0, per 12 s, while audio out kept 600. No
  signalling either way for 25 s: no `mediaRenegotiation` from the peer, nothing from us. At
  13:13:18 webrtc-rs said `Failed`, and IronTeams logged `media lost`, ended the call
  (`lost=true`) and left its leg (`end_call_leg`). The peer called back 13 s later and that call
  worked; the local network showed no change (no WARP drop, wifi up).
- **Root cause (in code).** IronTeams never restarted ICE itself: only the other side's restart
  offer was answered (on a fresh session, `live/renegotiate.rs`). And the run loop ended a 1:1
  call on the first `Failed` (`live/run.rs`), which webrtc-rs 0.21.1 reports 25 s after
  `Disconnected` (its defaults: `Disconnected` after 5 s without traffic, `Failed` 25 s later,
  keep-alive every 2 s; IronTeams does not change them). Why the old path died is not known: the
  log shows no local change.
- **Now (`call/reconnect.rs`, `live/run.rs`, `live/reoffers.rs`).** A connected 1:1 call whose media
  goes `Disconnected` (or `Failed`) opens a reconnect window of 60 s (`RECONNECT_WINDOW`). At 3,
  10 and 20 s (`RESTARTS`) we send our own ICE-restart re-offer: `MediaSession::create_ice_restart_offer`
  (webrtc-rs `create_offer` with `ice_restart: true` on the same peer connection: new ufrag and
  password, candidates gathered again and waited for, same m-lines and DTLS) through the same
  `mediaRenegotiation` request and the same one-at-a-time re-offer queue as camera and share
  re-offers. Its answer (inline or `call/mediaAnswer`) is applied as any re-offer's. `Failed`
  inside the window is waited out; the call ends (`lost=true`, leg left) only when the window
  passes without the media connecting again.
- **Same session, not a fresh one.** The peer's restart is answered on a fresh `MediaSession`
  because webrtc-rs would answer a media server's new audio mid with a receive-only line. For our
  own restart the m-lines stay, and a fresh session would bring a new DTLS certificate the peer's
  running DTLS association would likely not take
  (UNVERIFIED); webrtc-rs restarts ICE in place (and rebinds nothing:
  local candidates are kept and new ones added).
- **Glare.** No restart of ours goes out while the other side's restart session waits
  (`Call::next`) or another re-offer of ours waits for its answer (up to 30 s); that attempt is
  skipped and the next one waits for its time. Their offer supersedes our pending restart as it
  supersedes any re-offer of ours. A refused restart is rolled back and the next attempt goes at
  its time.
- **Meetings and group calls** are unchanged: their lost media ends in a rejoin (`ending::connection_lost`,
  the join loop).
- **Logs (INFO):** `media disconnected; reconnecting window_s=60`, `ice restart sent attempt=N
  after_ms=… id=…` (with `re-offer sent … ice_restart=true`), `ice restart skipped: …`,
  `ice restart answered id=…`, `ice restart refused: backing off`, `media failed; still
  reconnecting`, `reconnected after_ms=…`, `reconnect window over after_ms=…`.
- **UNVERIFIED live:** that native Teams (desktop or web) takes an ICE-restart re-offer from us on
  a direct call and answers it with new credentials; which `negotiationTag` and `callModalities`
  it expects for one (we send the camera re-offer's: `;v_1`/`;v_2` with the lines' modalities, or
  none while held); glare when both sides restart at once (our own client answers a peer's
  restart on a fresh session, so two IronTeams clients restarting together are untested); that the
  call comes back after a real network break.

## Restricted networks: UDP blocked, proxy only, IPv6 (2026-12-16, UNVERIFIED live)

Calls audit 2026-12-16, edge #1, #2, #9, #11.

- **UDP blocked.** Every call path now uses `relay::resolve`. It probes the region's gateways over UDP and, 1.5 s later, over TLS on port 443; the first relay found wins. Over TLS, webrtc-rs talks to a loopback shim (`relay::tls::TlsShim`) that the call's `MediaSession` owns. The search gives up after 8 s, so an answer no longer waits 10-21 s for a silent UDP probe. The relay found is cached per region for as long as the grant lasts, at most one hour, and only while the system routes to it from the same local address.
- **Proxy only.** Both trouter websockets (chat and calling) and the TLS relay connection now go through the system proxy, chosen the way reqwest's `system-proxy` chooses it: `HTTPS_PROXY`/`ALL_PROXY`/`NO_PROXY`, else the OS settings. They use an HTTP CONNECT tunnel (`teams_proto::proxy`). Only `http://` proxies are spoken. The relay's address still comes from local DNS.
- **IPv6.** Media binds `[::]` next to `0.0.0.0` when the system has an IPv6 route. Relays are still probed over IPv4 first.
- **Region `apac`.** No `gateway-apac` exists. `gateway-world` is a Traffic Manager name that resolves to the nearest relays (Japan West, Australia Southeast, Southeast Asia and Central India were seen), so `apac` tries `world`, then `in`, then `eu`.

How to test live on Linux:

1. **UDP blocked.** Drop all outgoing UDP except loopback and DNS, place a 1:1 call and answer one, then remove the table:

   ```sh
   sudo nft add table inet ironteams_test
   sudo nft add chain inet ironteams_test out '{ type filter hook output priority 0; }'
   sudo nft add rule inet ironteams_test out oifname lo accept
   sudo nft add rule inet ironteams_test out udp dport != 53 drop
   # ... test ...
   sudo nft delete table inet ironteams_test
   ```

   Expect `TURN relay resolved transport=Tls` in the log within about 2-3 s, two-way audio, and only `typ relay` candidates that connect.
2. **Proxy only.** Run tinyproxy (its default config allows CONNECT to 443) on `127.0.0.1:8888`. Block everything your own user sends off the machine, so only tinyproxy (its own user) gets out, then start IronTeams with the proxy:

   ```sh
   sudo nft add table inet ironteams_test
   sudo nft add chain inet ironteams_test out '{ type filter hook output priority 0; }'
   sudo nft add rule inet ironteams_test out oifname lo accept
   sudo nft add rule inet ironteams_test out meta skuid $(id -u) drop
   HTTPS_PROXY=http://127.0.0.1:8888 ironteams
   # ... test ...
   sudo nft delete table inet ironteams_test
   ```

   Expect an incoming call to ring, tinyproxy's log to show `CONNECT` to the trouter host and to a relay address on 443, and `transport=Tls` for the relay.
3. **IPv6.** On a dual-stack network, the offer's `a=candidate` lines include IPv6 host candidates.

## The content-sharing session: presenting in a meeting (2026-11-20, everything UNVERIFIED)

Facts only from teams-lite (`NATIVE-CALLING.md` § 10.3-10.6 and its measured notes of 2026-08-06
and 2026-09-04, `src/calling.rs`). teams-lite has **no licence file**, so no code was copied; only
the facts below were taken.

1. **A screen is a session before it is a track.** A meeting rejected a sharing section outright
   (no mid, no label, port 0) from an endpoint that had not asked to present. The web client asks
   first: `startScreenSharing` → `startContentSharingAsync` → `ContentSharingSession.start`, a
   `POST` to the conversation's `addModality` link with a `ContentSharingCorrelationId` header:
   `{"participants": {"from": <us>, "to": []}, "contentSharing": {"identifier", "subject": null,
   "sessionState": null, "sequenceNumber": 1, "links": {"sessionUpdate":
   <cb>/conversation/contentSharingUpdate/, "sessionEnd": <cb>/conversation/contentSharingEnd/}},
   "links": {"addModalitySuccess", "addModalityFailure"}}`.
2. **The grant comes on a callback.** The POST answers `{}`. The session's six links
   (`contentSharingController`, `takeControl`, `updateSessionState`, `sync`,
   `notificationLinks`, `leave`; some spellings prefix them with `contentSharing`) arrive on
   `addModalitySuccess`, and on teams-lite's later runs only on `contentSharingUpdate`
   (`addModalitySuccess` never came). The id is `contentSharingSessionId`.
3. **Its `leave` is not the call's.** Merging the session's links into the call's would make
   "Stop sharing" hang the call up. Giving it back: `POST <session leave>` with
   `{"participants": {"from"}, "contentSharing": {"links": {sessionUpdate, sessionEnd}}}`.
4. **One presenter.** Taking the session takes the role off whoever presents (their section
   comes back at port 0); real Teams does the same and asks nobody.
5. **Who presents.** The client reads a `contentSharing` object on a roster participant;
   teams-lite's tenant never sent one (it read the `applicationsharing-video` stream's
   `sendonly` direction instead). The roster's own entry shows `role: presenter` once granted.

What IronTeams does (`calling::signaling::content_sharing`, `ironteams/src/backend/call/share.rs`):

- In a meeting, after the picker and before `UpdateMediaDescriptions`, Share POSTs the start body
  to the call's `addModality` link (when the conversation names one; without it the share goes
  out as before). A grant in the answer sends the share at once; otherwise it waits for
  `addModalitySuccess` / `contentSharingUpdate`, and after 5 s sends it anyway.
  `addModalityFailure` stops the capture ("The meeting didn't let you present.");
  `contentSharingEnd` while we share stops it ("someone else is presenting now").
- The grant's links are the deepest `links` object of the frame, kept in the share's own
  `SharingSession`, never in the call's `Links`. Stop sharing posts the leave body to the
  session's `leave` (also when the media restarted or the share was refused).
- The roster's `contentSharing` object (on the participant, an endpoint or its call) marks the
  presenter; `remote_video::presenter_mri` takes the sending share first, then that.

UNVERIFIED: that IronTeams's conversation answer carries `addModality`; that the service accepts the
body without a `payload` envelope (teams-lite says it refuses one); whether the grant must
precede `UpdateMediaDescriptions` (IronTeams waits up to 5 s); the leave body.

## Remote control (2026-11-20): what is known, what is guessed, what needs a capture

**On by default since 2026-11-29** (it was opt-in with `IRONTEAMS_REMOTE_CONTROL=1`): nobody
should have to set a variable for a feature to appear. `IRONTEAMS_REMOTE_CONTROL=0` (`false`, `no`,
`off`) is the kill switch. The consent steps did not change: a viewer's request shows "<name> wants
control of your screen" (Allow / Deny), and the desktop's own input consent comes before any input
is injected. What did not change either: **the wire format below is still a guess and was never
seen on the wire**, so against a real Teams client "Give control" and "Request control" may do
nothing or be refused. First live check, with your own second account: one meeting, share a
screen, request control from the other side, and read the log lines of the control channel.

"Give control" (the presenter hands mouse and keyboard to a participant) and "Request control"
(a viewer asks for it). **The protocol is not known.** Searched: teams-lite (notes, `src/`,
`web/`), rusty-teams (MIT: `ROADMAP.md`, `crates/calling`, `docs/research`), mautrix-teams
(`pkg/`, `docs/`), ost (`src/`, `docs/`), and the loose captures, for `takeControl`,
`contentSharing` session states, `RemoteControl`, `controller`, input events on the data
channel, "give/request control".

**Known (facts):**
- The presenter's content-sharing session answer names a `takeControl` link and an
  `updateSessionState` link (teams-lite § 10.4, from the web client's bundle). teams-lite never
  posted to either and says nothing measured shows what they do.
- rusty-teams' roadmap lists "Give and take control: Missing — Protocol known (main-channel data
  channel, action codes 0-11); needs a second person and a security review". Its code has no
  implementation, no message shape, no data id and no names for the twelve codes.
- The `main-channel` SCTP data channel framing is known (captions, data id 3; an 11-byte header
  with a start flag, sequence, fragments left and a source id) and IronTeams reads it.
- None of the references implements control, and none has a capture of it. The Teams web client
  may not offer "Give control" at all (Microsoft documents it for the desktop clients), which
  would explain why browser-based captures have nothing.

**Guessed (IronTeams's implementation, every message UNVERIFIED, `calling::remote_control`):**
- Messages: `Request {from}`, `Grant {to}`, `Deny {to}`, `Revoke`, `Release`, and input
  (`PointerMove {x, y}` normalized 0..1 of the shared picture, `PointerButton`, `Axis {dx, dy}`,
  `Key {keysym}` as an X keysym), behind one trait, `ControlChannel`.
- Transport (`NgcControlChannel`): the presenter's Grant / Deny / Revoke as `POST
  <updateSessionState>` of its own session with `{"participants": {"from"}, "contentSharing":
  {"sequenceNumber", "sessionState": {"controlState": granted|denied|revoked, "controller"}}}`;
  a viewer's Request / Release as `POST <takeControl>` from the presenter's roster
  `contentSharing.links` with `"controlAction": "request"|"release"` when the roster names one;
  everything else, and all input, on the data channel as one frame of data id **9** (invented)
  carrying `{"remoteControl": {"action": n, ...}}` with action codes 0-10 **invented** to fit
  the "0-11" range (0 request, 1 grant, 2 deny, 3 revoke, 4 release, 5 move, 6/7 button
  down/up, 8 axis, 9/10 key down/up). Incoming: `contentSharingUpdate` bodies and data-id-9
  frames are read in both shapes.

**Local half (built, independent of the wire):**
- Share never asks for control, as Teams (regardless of `IRONTEAMS_REMOTE_CONTROL`): it is always
  the plain ScreenCast picker (`screencast::pick`, `ShareKind::Any` = monitor or window, one
  source, cursor embedded). Input consent is asked LATER, when control is granted ("Give
  control" or Allow on a viewer's request; `Machine::needs_input_consent`), once per share:
  `calling::video::remote_input::request_control` opens a RemoteDesktop session
  (`select_devices` keyboard + pointer). The portal only accepts `NotifyPointerMotionAbsolute`
  for a stream of the SAME RemoteDesktop session, so that session also selects a screen source
  (it cannot reuse the share's ScreenCast stream, which belongs to another session); its stream
  is never captured, only used as the pointer's coordinate space. `control_target` places the
  shared picture inside it: same size (the user picked the same screen or window again) is the
  picture itself; a monitor inside a bigger stream (KDE hands the whole desktop when it shows no
  picker) is offset by the difference of the two stream positions; anything else (a window in a
  bigger stream) is refused, so no click lands where the viewer can't see. If the user declines
  the dialog the grant is not made ("IronTeams needs permission to control your screen") and a
  viewer's request is denied. The session ends with the share. `InputInjector` sends buttons
  (evdev `BTN_*`), scrolling and keys (keysyms). Injection runs on its own task.
  UNVERIFIED live (KDE Plasma Wayland, two monitors): whether KDE shows its picker for the
  second session or a bare Approve dialog (the earlier combined session showed no picker and
  shared both monitors, 3840x1080); that the second session leaves the share running; that
  stream sizes (pixels) and positions (logical) share units for the monitor offset; a second
  "sharing" indicator while controlled. A window share can only be controlled if the user picks
  that same window again.
- Share sources: screens (one monitor) and windows, whatever the desktop's picker offers (on
  Windows, Windows' own share picker; without it, the app's own list: every monitor and the
  windows the taskbar shows, not IronTeams's own).
  Sharing a single browser TAB is a browser-only feature (Teams web captures with
  `getDisplayMedia`); a native app can only offer screens and windows.
- The controller's own cursor (as Teams): while someone controls our screen, their pointer is
  drawn as a separate arrow with their name and photo (`calling::video::control_overlay`), on a
  wlr-layer-shell surface on the overlay layer (click-through: empty input region, no keyboard
  focus), drawn in software on its own thread. Our real pointer stays ours: a remote move only
  moves the drawn cursor; a remote button or scroll first moves the real pointer to the
  controller's point (`NotifyPointerMotionAbsolute` on the stream node) and then happens there;
  while a remote button is held (a drag) moves drive the real pointer too; keys go wherever the
  focus is (`calling::remote_control::PointerPolicy`). Points outside 0..1 of the stream are
  dropped and hide the drawn cursor; a click or scroll off the stream does nothing; a held
  button's release always goes through. The cursor goes away on Release, Revoke, Take back, the
  share stopping and the call ending. LIMITS: Wayland can't read or restore the pointer's
  position, so after a remote click our pointer stays where they clicked. A monitor share's
  cursor covers the output the portal names by position (else by size, else the first); a window
  share is known only by its size, so its area is centered on that output and the drawn cursor is
  off by the window's offset from center (clicks still land right: the portal maps them onto the
  window). Wayland can't tell what is on top of a shared window, so a click inside the stream
  lands on whatever covers that spot. Without layer-shell (GNOME) there is no drawn cursor,
  logged. The overlay also shows in the shared picture. The label is not shaped (Arabic names
  show unjoined).
- Safety: while someone controls our screen, any key pressed in IronTeams's window that is not the
  echo of a key we injected in the last 300 ms, or Escape twice within 1 s, takes control back
  (Revoke). Stopping the share ends control. LIMIT: Wayland gives IronTeams no keys pressed in other
  windows, so the take-back keys work only while IronTeams has focus; the banner's Take back and the
  desktop's own remote-control indicator always work. A global shortcut (GlobalShortcuts portal)
  is the follow-up.
- Request / take control: the stage's "Request control"; once granted, the stage captures the
  pointer (a TouchArea: moves, buttons, wheel) and keys (a FocusScope) and sends them as
  normalized events. Banners: "<name> is controlling your screen" (Take back), "You're
  controlling <name>'s screen" (Release), "<name> wants control of your screen" (Allow / Deny);
  the Share chevron has "Give control › <person>" and "Take back control".
- Only in meetings (the presenter comes from the roster; a 1:1 call has none).

**Needs a capture from a Teams desktop client** (new Teams on Windows or macOS, presenter and a
viewer, with the web client's or the desktop client's network log): the request a viewer's
"Request control" sends and where; what the presenter's "Give control" posts (`takeControl`?
`updateSessionState`?) and its body; the session-state values the other side receives on
`contentSharingUpdate`; whether input rides the `main-channel` data channel, its data id, the
twelve action codes, the coordinate space (normalized, pixels, per monitor) and the key codes
(Windows virtual keys, scancodes or keysyms); and how the presenter's client confirms or ends
control.

## External and guest labels (2026-11-21, the roster fields are UNVERIFIED)

People, the tiles, the lobby, the profile card and 1:1 chat titles and headers add "(External)" or
"(Guest)" like Teams (`backend/outsider.rs`). The decision, in order: `8:teamsvisitor:` is a
guest, `8:live:` (a consumer account) is external, anything else that is not `8:orgid:` has no
label; an `8:orgid:` user is a guest when the roster flags them (`details.isGuest`, or
`details.userType` `Guest`) or their stored sign-in name has `#EXT#`, and external when their
tenant id differs from ours. The roster's `details.tenantId` is a guess (the call invitation's
`from` carries a `tenantId`, a roster entry may not); our own tenant id is the `tid` claim of our
token. Without a tenant id for them nothing is claimed. Chats and cards only know the MRI and the
stored sign-in name (no tenant id is stored), so they label consumer accounts and `#EXT#` guests
but not another organization's `8:orgid:` users.

Live 2026-11-21: a B2B guest of our tenant joined with the plain `8:orgid:` MRI and no label,
because the roster carried no guest flag or tenant id for them. So the call, and the chat list,
headers and participants panel, look each `8:orgid:` person up once per session with
`fetchShortProfile` (`Client::profiles`, already used for names): `userType` `Guest`, or `#EXT#` in
`userPrincipalName` or `email`, makes a guest (a guest's `email` may be their home address, so the
sign-in name is read too); a `tenantId` in the answer, if the service sends one (UNVERIFIED), lets
a call label another organization's user external. The lookup answers asynchronously: the label
appears when it lands. A failed lookup is not retried in the same call or session.

## Participants on hold in a meeting (2026-11-29, the roster signal is UNVERIFIED)

Someone who joins another meeting or call is put on hold in the first one by Teams. They stay in
the roster, so IronTeams showed them like anyone else (seen live in a stand-up, two people).

- **Guess:** the participant's endpoint in the call has every `call.mediaStreams[].direction`
  `inactive`, as a held IronTeams call offers every line `a=inactive` (see the 1:1 hold above).
  `RosterEndpoint::held` is that and a stream list that is not empty; `RosterParticipant::held`
  needs every endpoint in the call held (one device on hold, the other not, is not on hold). Our
  own row is never held in the UI (our hold has the "On hold" bar). The tile is dimmed and says
  "On hold"; the People row shows a pause icon.
- **No capture exists** of a held participant's roster entry. `[⚠️ UNVERIFIED]` that a muted
  participant keeps an audio stream `sendrecv`, that a participant who joined without audio does
  not show every stream `inactive`, and that Teams keeps the `call` leg of a held participant.
  A participant still negotiating media may flash "On hold" (accepted).
- **How to verify:** in a real meeting where someone is on hold, read `ironteams.log` for lines
  starting `roster hold:`. Each says, per participant whose hold state or stream layout is new or
  changed: the last 6 characters of the MRI (no name), `held`, `self_muted`, the endpoint count,
  and per endpoint `in_call`, `held`, the `type:direction` of every stream, and the key names (no
  values) of the endpoint and of its `call` object. Pass: the held person has every stream
  `inactive` and no control (muted, camera off, joined without audio) does. Otherwise the key
  names show where the signal is. Remove this UNVERIFIED note, or fix the guess, with that line.

## Our mute state as others see it (2026-11-30, fix UNVERIFIED live)

Live report, "Velents All-Hands" meeting, 2026-11-30 ~16:08 UTC: the user watched their own
tile from Teams mobile while IronTeams was in the meeting. With IronTeams muted (the toolbar said
"Unmute"), the tile showed the muted-mic icon and the speaking ring at once; while talking
unmuted, the tile showed the muted icon. The log held no mute line at all.

What IronTeams sent, from the code:

- **Signalled mute**: `POST updateEndpointState` with `endpointState.state.isMuted` on every
  toggle, unmute included (`isMuted: false`, never inverted), with an
  `endpointStateSequenceNumber` that rises from 1 (the join announced 0). Only the answer to an
  admission re-offer repeats it. Nothing about this logged unless the POST failed.
- **Audio while muted**: every captured packet is replaced by `OPUS_SILENCE` (`F8 FF FE`, a 20 ms
  CELT silence frame), on every path (meeting, 1:1, AEC on or off, after a device change: one send
  task, one `muted` flag). No microphone audio leaves while muted.
- **Audio level**: **none**. The audio line offered no `urn:ietf:params:rtp-hdrext:ssrc-audio-level`
  (the web client's offer has it at `extmap:1`), so no RFC 6464 level, from the microphone or
  otherwise, ever went out, and the media server could not read our silence from a level.
- **Marker bit**: set on **every** audio packet (a leftover of the sample packetizer). RFC 3551
  §4.1 sets it on the first packet of a talkspurt only; our steady stream of silence claimed a new
  talkspurt 50 times a second.

The media server picks the speakers it shows (the ring) itself, and which signal it reads is not
known. A browser's muted stream differs from ours in exactly the two last points, so IronTeams now
does what a browser does: the audio line offers the audio-level extension and each packet carries
the level of what it carries (measured by decoding the sent packet, so the silence sent while
muted is level 127 with no voice flag), and only a talkspurt's first packet is marked.

The muted icon while talking is not explained by the code: the unmute goes out. The log's
`roster hold:` lines for our own account show the service had IronTeams `self_muted=true` right
after each join (16:06:50 and 16:07:57: the joined-muted update was taken), and the phone joining
at 16:09:36 (`endpoints=2`, both muted); IronTeams left at 16:10:10, so the screenshot falls in
those 34 seconds with the account in the meeting twice. The roster's mute state is per device
(`endpoints.<id>.endpointState`), and a tile drawn per account may show the phone's mute. And the service may have muted IronTeams itself (`serverMuted` on our
audio stream: an all-hands organizer's "mute all"), which IronTeams neither shows on its own tile
(the window draws it from the local state) nor follows. The log now says which:

- `mute state why=set|repeat muted=… sequence=… sent_to=<updateEndpointState> status=…` for each
  update we post (`mute state: refused` when it fails);
- `mute state as the service shows it self_muted=… server_muted=… sequence=… devices=…
  signalled_muted=… sending_silence=…` whenever our own device's roster entry changes.

**How to verify:** join a meeting with IronTeams only (no second device of the same account),
watch from another account. Muted: no ring while you talk, muted icon. Unmuted: ring while you
talk, no muted icon. Then read the two log lines: `self_muted` must follow `muted` within a
roster update; `server_muted=true` or a service `sequence` above ours names the next fix.

## Audio-only fallback of a meeting join (2026-11-21, UNVERIFIED live)

Meeting joins declare their video lines by default (`IRONTEAMS_MEETING_VIDEO_DESCRIBE=0` goes back
to the audio-only declaration). `call/fallback.rs` is the safety net for the refusals seen live
2026-11-20 (a join ended 1.5 s in with 410, subCode 301999, "InvalidFinalAnswerMediaDescriptions";
an update refused with 400, 10146, then the call ended with 410, 301999,
"InvalidUpdatedMediaDescriptions"):

- A join that fails with an error naming `MediaDescriptions`, or a call the service ends (or
  rejects) with a phrase naming `MediaDescriptions` at any time, or with subCode 301999 in the
  first 20 s, is redone once, audio only: no video lines in the offer, no gallery slots, no
  `ScreenViewer`, no `mediaDescriptions`. The call shows "Video isn't working in this meeting yet,
  so you joined with audio." and the camera stays off.
- The refusal is remembered for the hub's session: later meeting joins are audio only at once.
- The refusal (join error, end code, subCode and phrase, the refused update's error) is logged at
  info level, so a live run shows why.
- The rejoin declares no lines, so a refusal there ends the call as before (no loop).

## A meeting join whose media answer never came (live 2026-12-07 and 2026-12-08; fix UNVERIFIED live)

A meeting's media answer comes inline in the join's 200, or as a `call/acceptance` callback on the
calling trouter. In the six meeting joins logged on 2026-12-07 and 2026-12-08, the 200 never
carried it. In the four that connected, the acceptance came 0.4 to 2.8 s after the 200. No endpoint with live evidence returns the answer
again (rusty-teams has none either), and nothing re-sends a callback the trouter did not deliver.

- **2026-12-07 14:10:36.** The meeting dropped (ICE failed after "Network is unreachable") and the
  rejoin's join was taken (200). The calling trouter's socket was already dead: the last callback
  came at 14:09:38, and the trouter was found "silent for 119 s" only at 14:11:42. No callback came,
  so no answer, no ICE and no audio ("audio is not negotiated yet", failed=1024). The user left 40 s
  later.
- **2026-12-08 09:24:15.** The join's 200 came at 09:24:15.705. Both trouter links were reset
  ("Connection reset by peer") at 09:24:15.955, and the calling trouter registered again at
  09:24:19 on a new allocation. The acceptance, sent to the old address, never came, and the call
  sat at Connecting (failed=2048) until the user left. The next manual join had its acceptance
  2.8 s after the 200 and connected 9 s later.

What IronTeams does now (`call/answer_wait.rs`):

- It waits 15 s after the join for the answer. When the calling trouter registers on another address
  first, it gives up at once, because the join's callback links name the old address.
- It then leaves that leg and joins once more. After a timeout it first restarts the calling
  trouter, unless another call is live, since a half-open socket is found only after two silent
  minutes. The window shows "Reconnecting…" and "IronTeams couldn't connect to the meeting, so it
  is joining again."
- If the second join gets no answer either, the call ends with "You couldn't join the meeting:
  Teams didn't finish connecting the call. Check your connection and join again." There is no
  further retry.
- Each step is logged at info or warn (`meeting join: …`).

Still open: a call that is already connected loses its callbacks (roster, re-offers, end) when the
calling trouter reconnects on a new address. Nothing re-arms them yet.

## The meeting's own time in the call header (2026-11-23)

The header timer used to count from our join, so every rejoin restarted it at 00:00. It now counts
the meeting's own time: from the "Meeting started" message of the meeting chat (an `Event/Call`
`callStarted` row, its `compose_ms`) when the chat's running call has one, else from our join.

- What the join answer, `conversation/rosterUpdate` pushes and the meeting's `activeMeetup` carry
  has no start time of a running meeting that any capture or fixture shows. `meetingInformation.startTime`
  is the scheduled start, not the real one. `callStartTime` is in an incoming 1:1 call's `debugContent`
  only (the ring), and IronTeams does not read it: a 1:1 call counts from its connect, as before.
- The start is read once, when the call connects (a started message that arrives later is missed,
  the timer then counts from our join). A start in the future of our join (clock skew) or over 24 h
  old (a start whose end was never seen) is ignored: `call::head_start`.

## A running call's live state, read before joining (verified 2026-11-23)

Captured live on a scheduled meeting's chat (`19:meeting_…@thread.v2`) with its call going on.
`GET /v1/users/ME/conversations/<id>?view=msnp24Equivalent` (chat service) carries it as
`threadProperties["awareness_conversationLiveState:0"]`, a JSON **string**:

```text
{"conversationUrl": "https://api.flightproxy.teams.microsoft.com/api/v2/ep/conv-<region>.conv.skype.com/conv/<id>?i=<ip>&e=<n>",
 "conversationId": "<guid>", "groupCallInitiator": "8:orgid:<guid>", "expiration": <unix seconds>,
 "status": "Active", "callStartTime": "<RFC 3339, seven fractional digits, Z>",
 "conversationType": "scheduledMeeting", "isHostless": true,
 "meetingInfo": {"organizerId": "<guid>", "tenantId": "<guid>", "isBroadcast": false},
 "meetingData": {"meetingCode": "<digits>", "passcode": "<text>"}, "iCalUid": "<hex>"}
```

- `callStartTime` is the running meeting's real start: the chat header's live-call strip and the
  call header's timer count from it, and fall back to the "Meeting started" message (above) when the
  chat's live state was not read or has none (`teams_proto::live_call`, `backend/ongoing_call.rs`).
  The timer's 24 h and clock-skew rules (`call::head_start`) apply to it as well.
- It names the initiator, not who is in the call: no participant list is in it, and no request is
  known that returns a running call's roster without joining it.
- Next to it: `threadProperties.hasMoreAwareness`, and `threadProperties.ongoingCallChatEnforcement`
  (`"true"`/`"false"`), which non-meeting chats carry too, so it is no sign of a call. Channel
  threads (`@thread.tacv2`) carry `threadProperties.rosterSummary` (shape not captured).
- Not yet seen: the live state of a group chat's call, a 1:1 call or a channel's Meet now.

## A 1:1 call that never rang the callee (2026-11-29, live check pending)

- Symptom: a 1:1 call from IronTeams to a colleague in the same tenant rang none of the callee's
  devices. After about 30.5 s the controller sent `call/progress` with `status: forwarded`, the
  callee's rule for unanswered calls sending it to voicemail. The same person called from Teams web
  rang at once. Other callees sometimes rang, so the effect depends on the callee.
- Cause (the likeliest one): the official 1:1 ring carries the 1:1 chat as
  `groupChat {threadId: 19:<a>_<b>@unq.gbl.spaces}` (`crates/calling/tests/fixtures/signaling/call_invitation.json`),
  and IronTeams sent `groupChat: null` for a direct call.
- Fix: `place_call_body` sends `groupChat {threadId, messageId: null}` whenever a thread is given,
  for a direct call too, and the 1:1 call passes its 1:1 chat id (callees outside `8:orgid` have
  none and still get `null`). A `forwardingDestinationType: voicemail` progress is logged and the
  ringing screen shows "Forwarded to voicemail" instead of "Ringing…".
- Live check pending: call the same colleague from IronTeams; the call should ring within ~2 s.
- Next suspects if it still does not ring (all unverified, unchanged): no `tenantId` on our
  `participants.to`, the `clientEndpointCapabilities` of a direct call, and G.711 offered after Opus.
- The log of the 2026-11-29 calls (13:11, 14:09, both cancelled at 25-27 s) shows no callback at
  all, yet the calling trouter was registered and delivered the same calls' later callbacks: the
  server sends nothing until the 30 s forward when no device rings, so the retries that waited got
  `forwarded` at 30.5 s. A callee whose devices ring sends `progress status=ringing` within ~2 s
  (2026-11-25 13:52).
- The voicemail answers under the callee's own MRI; only `acceptedBy.endpointType: voicemail`
  (and `callEnd.sender.endpointType`) tells it from the person (call dump 2026-11-25). It answers
  with `m=audio … 0 8 101` (G.711 only), which is why our Opus-only offer of 2026-11-25 11:52 and
  13:49 ended `1000 "CannotSupportAnyMedia … Invalid SDP offer: no media acceptable"`; the offer
  has carried `111 0 8 101` since 1b67fa86 and was taken with PCMU from 18:09 on. IronTeams now
  titles such a call "<name> (voicemail)" and logs the endpoint type, the offered audio formats,
  whether the 1:1 chat went with the ring and the conversation's region.

## A group chat's call rings like a 1:1 call (live 2026-12-02; fix UNVERIFIED live)

Someone started a call ("Meet now") in an external group chat of four. The message the call left in
the chat says `conversationType: huddleGroupCall`, `meetingType: Adhoc`, and names the running
conversation's URL; no meeting code or `meetingInfo`.

- The ring came like a 1:1 ring: `from=8:orgid tenants=different offer=none modalities=[Audio]`,
  `attach` with `requireMediaContent: true` brought the offer.
- That offer was the media server's: audio (mid 1), eleven `main-video` lines (2, 5-13), the
  sharing line (3) and data (4), every one `sendrecv` with an `x-ssrc-range`.
- IronTeams answered it as a 1:1 call: `callModalities: ["Audio"]`, no `mediaDescriptions`, the
  camera and sharing lines `recvonly`, every other video line and data declined.
- 7 s later, as soon as audio flowed, the media server re-offered audio alone: every video line,
  the sharing line and data at port 0. The call stayed audio only. When someone presented, the
  roster said so (`applicationsharing-video:sendonly`) and the stage waited for good.
- This is what the meeting join without descriptions got on 2026-11-20 (every video line at
  port 0), and the join with `ScreenViewer` and `mediaDescriptions` fixed it for meetings.
- Who was in the call: the roster updates that came while the ring was answered were dropped, so
  the window showed only the people whose state changed afterwards.

What IronTeams does now:

1. A ring is multi-party when `conversationInvitation.isMultiParty` is true or it names a group
   chat (`groupChat.threadId` / `groupContext.threadId`, not a 1:1 chat's). The ring's log line
   says `multiParty=`, `groupChat=yes|no` and the ring's top-level keys (no values).
2. A multi-party ring is answered as a meeting participant (`AnswerAs::Participant`): the media
   session has a meeting join's lines (gallery, camera, sharing, data), the answer keeps them as
   webrtc-rs answers them, and the acceptance names `Audio` and `ScreenViewer` and declares the
   send-capable video lines receive-only (`mediaDescriptions`, `applyChannelParameters`), as a
   meeting join does.
3. If the service refuses that acceptance, it is sent once more as a 1:1 acceptance (audio), and
   the window says the call is audio only. If the call later ends refusing the declared lines
   (410, `...MediaDescriptions`), the ended screen says so and later rings in this session are
   answered audio only.
4. The call runs as a meeting does: gallery and share subscriptions from the offer's stream ids,
   camera and share through `UpdateMediaDescriptions`, the group chat as the window's chat.
5. Roster updates that came during the answer seed the call's roster.
6. When someone presents and no sharing line is open, the window says so and points to Teams on
   the web, instead of waiting.

Still unknown: whether the service takes the participant acceptance (the live check), whether the
first roster update lists everyone already in the call, and how to rejoin a group chat's call
(no join by thread is known for a `huddleGroupCall`).

## The call log and Call health (2026-12-03, UNVERIFIED live)

Every call writes enough to the log file to diagnose it afterwards, and the call window has a
Call health panel (More > Call health, as in Teams). Nothing in the log names a person: ids are
their last six characters (`..15b1d8`, `calling::diag::short`); display names, addresses, message
text, tokens and SDP secrets are never written.

What is logged, at INFO unless noted (search the log for the quoted text):

- **Signaling.** Each conversation-service request: `ngc request` with `op`, `method`, `status`,
  `latency_ms` (retries included) and `call` (the short chain id); a request lost on the network
  is `ngc request failed` at WARN. Each callback of a call (meetings too): `call callback` with
  `CallEvent::summary` (kind, status, end code/subCode/phrase, link names), `meeting` and
  `since_ms`. The service ending the call: `call ended by the service` (code, sub, phrase).
- **Call state.** `call phase` (from, to, link, in_lobby, since_ms), `hold`, `mute state` (sent)
  and `mute state as the service shows it`, `recording state` / `recorder state`, `call over`
  (after_s, left_by_us, lost, video_refused).
- **Roster.** `roster: count=3 lobby=0 joined=[..0000a1(organizer)] left=[..000c01]
  changed=[..0000a2 unmuted+hand down]`: who joined (with role, `lobby` while waiting), who left,
  and each role, lobby, mute, hand, hold or presenting change.
- **SDP.** Every negotiation of a media session, either way: `SDP negotiated: we answered their
  offer` / `they answered our offer` with `n`, each side's lines (`directions`: mid, label,
  direction, `x-ssrc-range`), codecs (`codecs`) and transport (`transport_summary`: mid, a short hash of the ufrag (`ufrag #47f459`: an ICE restart shows as another hash, the ufrag itself is not logged),
  setup, candidate kinds; no address). At DEBUG the same negotiation in full, through
  `media::sdp::redacted`: ice-pwd, ice-ufrag (and a candidate's `ufrag`), the fingerprint's hash
  and SDES keys are `<redacted>`, every IPv4/IPv6 address is `<ip>`; ports and candidate kinds
  stay. A 1:1 answer is logged as webrtc-rs made it; the wire answer's directions are in
  `1:1 call answered`.
- **ICE and DTLS.** `ice gathering`, `ice state`, `peer connection state` (connected once DTLS is
  done), each with `since_ms` from the session's start; `ice candidate pair chosen` with the
  route (`relay -> host over udp (TURN over tcp)`: candidate kinds and transports only) when it is
  chosen or changes; a restarted session's takeover (`the restarted media session connected`).
- **Media, every 10 s per session** (`media stats <stream>: ...`, from webrtc-rs `getStats` and our
  own pipeline; nothing before the first packet):
  - `audio in: packets= loss=% jitter=ms kbps= underruns= overflows= decode_errors= packet_ms=`
  - `audio out: packets= loss=% jitter=ms kbps= rtt=` (loss and jitter as the other side's
    receiver reports give them)
  - `video in: packets= loss=% kbps= nacks= plis=` and `video out: ... camera=1280x720@30fps
    share=-`, each only while video moves. Per remote line, the decoder's `remote video stats`
    (every 5 s), `remote video decoding` (first picture, size changes) and `remote video not
    decoding` stay as they were.
  - At the end: `media session summary: duration= packets/lost audio_in= audio_out= video_in=
    video_out= underruns= overflows= decode_errors= video_sent camera= share=
    unstable_windows=n/m worst=[at= loss_in= loss_out= rtt= jitter= underruns=]`.
- **Network warning.** `network unstable for 10s` (WARN) and `network stable again`.
- **Share and video.** `own screen share` (sending, meeting), `someone else's share` (presenting,
  can_show), `screen capture started` with its `backend` (`portal+pipewire`), `keyframe asked
  of our video` (1st, 2nd, 4th...), `video frame not encoded` / `not sent` (1st, 2nd, 4th... in a
  row), the existing `video subscription …` and `remote video …` lines.
- **Audio playout** (from the crackle fix): `audio playout: ran dry`, `over its cap`, `last 30s`,
  `audio playback: packets decode to`, `audio track: packets lost` / `came late or twice`.

The round trip: webrtc-rs 0.21 leaves every RTT in its stats at 0, so the receive probe
(`media::inbound_probe`) computes it from the RTCP receiver and sender reports the other side
sends: now - LSR - DLSR (RFC 3550 §6.4.1), our sender report's NTP time being the wall clock.
Jitter from `getStats` is in RTP clock units and is converted with the codec's clock. Loss of
what we receive is from our own receiver reports (cumulative lost); loss of what we send is what
the other side's reports say.

Call health shows the latest 2 s sample (`media::stats::latest()`, read by the call's 1 s timer):
Network (sent and received bitrate, round-trip time, packet loss received and sent, jitter,
connection Relay or Direct and UDP/TCP), Audio (codec and payload type, packet length, bitrates,
playout underruns, packets not decoded) and Video and screen sharing (your camera and screen:
size and fps; video sent; each incoming line: size, fps, bitrate). Values past the thresholds are
marked. The banner "Your network is unstable. Others may not hear or see you well." shows while
connected once loss either way is over 5% or the round trip over 500 ms for 10 s
(`UNSTABLE_LOSS_PCT`, `UNSTABLE_RTT_MS`, `UNSTABLE_AFTER`), and goes after 10 good seconds;
Dismiss hides it until the next time.

Live checks still to do: that the media server sends receiver reports with an LSR (else the round
trip stays `-`), that the loss and jitter numbers match what Teams' own Call health shows in the
same meeting, and that the banner appears on a throttled network (for example
`tc qdisc add dev <if> root netem loss 8%`) and goes when the throttle is removed.

## Breakout rooms (built 2026-12-03, everything UNVERIFIED live)

Sources: rusty-teams `crates/calling/src/breakout.rs` (MIT; parsing unit tested there, never run
live with an organizer) and the Teams web client's code (read for facts, not copied). No capture
of a real move exists yet.

A room is a meeting of its own (its own `19:meeting_...` thread and join link). A participant
**leaves** the main meeting's call and **joins** the room's (Teams web: `leaveMainMeetingForParticipant`
once the room call connects); coming back is the reverse. IronTeams leaves first, then joins.

**Participant side** (`calling::signaling::breakout`, `backend/call/live/breakout.rs`):

- *Assignment*: the main meeting's `conversation/localParticipantUpdate` carries
  `breakoutDetails.mainMeetingProperties` with `breakoutRoomVersion`, `breakoutRoomManagers`,
  `allBreakoutRooms` and `assignedBreakoutRooms[0]` (`name`, `isOpen`, `meetingJoinUrl`,
  `invitees`, `eTag`, `moveJitter`). Teams web's move rule (between the last assignment and this
  one): closed→open, none→open = into the room; open→closed, open→gone = back; open→open with
  another link = across. An older `breakoutRoomVersion` is ignored.
- *Invite*: a `replaces` call (`callNotification.callType: "replaces"`, maybe as
  `call/replacement` on the call's own callbacks, maybe as a ring; both are taken, and the Hub never
  rings it) with `invitationData.breakoutRoomData`: `isRoomInvite` + `meetingName`, or
  `isMainMeetingInvite`; `relatedMeetingCoords` (`<tenantId>/<organizerId>/<thread, first : as _>/<messageId>`
  per rusty-teams, or an object with the four fields as Teams web builds it); `shouldAutoAcceptInvite`
  (`allowMoveParticipantsAutomatically`; false: the window offers "Join room").
- *In the room*: its `conversationUpdate` has `meetingDetails.breakoutDetails.breakoutRoomProperties`
  (`mainMeetingJoinUrl`, `remainingRoomDuration` as `[-]hh:mm:ss`, `remainingRoomDurationMs`,
  `isRoomAutoJoinEnabled`, `allowUsersToSelectBreakoutRoom`) and `breakoutDetails.additionalData`, a
  JSON string with `allowJoinBackToMainMeeting: "true"` ("Return to main meeting").
- *Room closed*: the room call ends with `callControllerSubCode` **4097** (closed by the organizer,
  Teams' "KickedFromBreakoutRoom") or **5030** (its timer ran out). IronTeams then joins the main
  meeting again; Teams web does so after a jitter delay, on the timer only with auto-join.
- IronTeams counts a move down for 5 s ("Moving you to Room 1 in 5 s…" in the notice bar), joins
  with the same mic, devices and camera, then says "You've been moved to Room 1." The room's name
  and time left show in a bar under the top bar. Moves log at info as `breakout: …` with six-character
  thread ids.

**Organizer side** (`teams_proto::breakout_rooms`, no UI yet): the middle tier's
`beta/breakoutRoom` service, every path ending in the main meeting's
`<tenantId>/<organizerId>/<thread with every : as _>/<messageId>`, changes with `?newVersion=<n>`:
`GET bulk/` (list), `POST <coords>` (create: `breakoutRoomConfigurations.roomCount`,
`preconfiguration`, `settings`), `PUT bulk/` (assign: rooms with `coordinates`, `roomName`,
`participants`, `settings.restrictChatAccess`), `POST open/` and `POST close/` (`rooms[].coordinates`,
`useNewTimerFlow`, `totalParticipantCount`), `GET|PUT settings/` (`roomDuration` `hh:mm:ss`,
`allowUsersToSelectBreakoutRoom`, `managers`, `extensionData.allowJoinBackToMainMeeting` and
`allowMoveParticipantsAutomatically` as `"true"`/`"false"`), `POST announce/` (`roomThreadIds`,
`message`), `POST add/`, `GET details/`, `PUT|DELETE <room coords>`, `DELETE rooms/all/`,
`GET assignees/`. Teams web sends them with auth source `CMDStable` and no skypetoken; IronTeams
sends its Spaces token (a guess). Not built: taking control of the rooms
(`takeControlToManageBreakoutRooms`, a `publishState` of type `ManageBreakoutRooms`), presenter
assist, and the organizer joining a room.

**Live test** (needs an organizer in Teams and the IronTeams user as a participant): the organizer
creates 2 rooms, assigns the user, opens the rooms (auto-move on, "return to main" on, a 5-minute
timer); IronTeams should count down, join the room, show its name and timer, and offer "Return to
main meeting"; then try Return, the organizer's "Join room"-style reopen, and Close rooms (back to
the main meeting by itself). Save the log (`breakout:` lines) and `IRONTEAMS_CALL_DUMP` pushes.

## Organizer and presenter controls (built 2026-12-03, UNVERIFIED live in IronTeams)

`calling::signaling::organizer` builds each request; `backend/call/live/moderate.rs` sends it and
logs `organizer action` at info (action, the person's MRI shortened to its last six characters,
the HTTP status; never a name). The result shows in the roster that follows, not in the answer:
nothing in the window changes until the roster (or a conversation update) says so, except the
lock, which flips on a 2xx (rusty-teams does the same).

Who may: a presenter or an organizer mutes, removes, denies, spotlights and lowers hands; only an
organizer (a co-organizer counts) locks, changes roles and ends the meeting for everyone. Our role
is read from the roster as Teams web reads it: `meetingRole` (else `role`), the participant's
`meetingRoles` list and our endpoint's `endpointMeetingRoles`; an attendee in any of them is an
attendee (Teams web's own check, read in its code).

| Action | Request | Source |
|---|---|---|
| Mute one, Mute all | `POST mute` `{from, scope: "specified", muteParticipants: [{id}], mediaTypes: ["audio"]}`; Mute all lists everyone else in the call (not the lobby, not bots) | rusty-teams, live with guests (`all` answers 202 and mutes nobody); Teams web code builds the same body |
| Remove, Deny (lobby) | `POST removeParticipant` `{participants: {from, to: [{id, displayName}]}, links: {removeParticipantSuccess, removeParticipantFailure}}` | rusty-teams, live (remove and deny) |
| Spotlight | `POST publishState` `{from, publishedState: {stateType: "spotlight", level: "user", content: {}, sequenceNumber}, scope: "specified", to: [{id}]}` | rusty-teams, live (on and off) |
| Stop spotlight, lower someone's hand | `POST removeState` `{from, sequenceNumber, scope: "specified", stateIds: [<their spotlight or raiseHands stateId from the roster>]}` | rusty-teams, live |
| Lower all hands | `POST removeState` `{from, sequenceNumber, scope: "all", stateType: "raiseHands"}` | rusty-teams, live |
| Lock, Unlock | `PUT updateMeetingSettings` `{from, meetingSettings: {lockMeeting}, sequenceNumber}`; a conversation update's `meetingCapability.lockMeeting` is read back | rusty-teams, live (a new guest sees "This meeting is locked"); Teams web code: PUT with `lockMeeting` |
| Make presenter, Make attendee | `POST updateParticipantRole` `{from, scope: "specified", to: [{id, meetingRole}]}` | rusty-teams, live for "make attendee"; "make presenter" UNVERIFIED |
| End meeting | `DELETE <conversationController>` `{participants: {from}, conversationTransactionEnd: {reason: "noError", code: 0, phrase: "ConversationEndForAllInitiated"}, callTransactionEnd: {code: 0, phrase: "CallEndReasonLocalUserInitiated"}}` | rusty-teams, live; Teams web code deletes the controller with that phrase |

Each operation goes to the conversation's link of its name (Teams web reads `mute`,
`removeParticipant`, `publishState`, `removeState`, `updateMeetingSettings` and
`updateParticipantRole` from a joined conversation), else to `<controller>/<name>`. Published-state
requests share one rising `sequenceNumber` with our own hand.

Also (2026-12-03, UNVERIFIED live in IronTeams):
- An organizer's Mute all asks first, as Teams does, with a "Don't allow attendees to unmute"
  switch. With it on, after the mute the meeting option `AttendeeRestrictions` is written with
  the mic off and the camera as it was: the options are read (`meetings/v1/options`, the
  Meeting options dialog's service), then the one change is written (`Moderate::NoUnmute`,
  `live/moderate.rs` `no_unmute`; rusty-teams writes `OptionWrite::restrictions`, live with
  guests). It needs the meeting's tenant, organizer and thread from the join; a group call has
  none and says "Couldn't stop attendees from unmuting." Logged as `organizer action` with
  `action=no_unmute` and the status only.
- The join's answer is read for `meetingCapability.lockMeeting` (`meeting_locked`), so a meeting
  that was locked before we joined shows "Locked" at once (logged `the join's answer says whether
  the meeting is locked`); UNVERIFIED that the answer carries it (rusty-teams reads only
  conversation updates).
- A `conversation/removeParticipantFailure` callback (a Remove or Deny the service took, then
  could not do) shows "Teams couldn't remove that person from the meeting." (it names nobody).
- Lower all hands shows only while someone else's hand is up (`CallData::hands_up`).

Not built: the per-attendee mic and camera switches (`attendeeAudioRestricted` states) and the
People panel's attendee mic/camera switches for everyone.

## Make a test call: Teams' echo bot (built 2026-12-03, UNVERIFIED live in IronTeams)

Settings > Devices > "Make a test call" (`DirectCallStore.command("test-call")`) calls Teams' echo
bot, which plays a prompt, records you and plays it back, then hangs up. Ported from rusty-teams
(MIT), where it runs live (`ROADMAP.md` "Test call (Echo bot)", `scripts/call-echo-e2e.mjs`, commits
00d18bb3 and 81cf74f4); `calling::signaling::echo` builds each request:

1. The 1:1 chat with the bot (`echo_bot_threads`: `19:<our oid>_<bot id>@unq.gbl.spaces` or the
   reverse) is looked up (`GET <chat service>/v1/users/ME/conversations/<id>`), else created as a
   unique-roster chat (`POST /v1/threads`, `echo_chat_body`: both members `Admin`,
   `fixedRoster`, `uniquerosterthread`). `backend/test_call.rs`.
2. The conversation rings nobody: the outgoing call's body with `participants.to: []`,
   `conversationRequest.scenario: "UserInitiatedTestCall"` and `suppressDialout: true`
   (`test_call_body`), audio only. The media server answers it like a placed call.
3. Once the call runs, the bot is added on the conversation's `addParticipantAndModality` link
   with `participants.to: [{id: 28:cf28171e-fcfd-47e4-a1d6-79460b0b3ca0, participantId}]` (no
   display name) and `groupChat: {threadId: <the chat>, messageId: null}` (`echo_bot_request`).
   A refused add hangs up with a banner.
4. The call ends (we hang up, the ended screen says "The test call ended.") once the bot, seen in
   the roster, is no longer in it (`EchoWatch`, run loop `echo_left`).

`docs/research/calls.md` named `8:echo123`: that is the Skype echo service of the Azure
Communication Services samples, not the bot Teams' test call adds. The logs say `test call asked
for`, `test call: the chat with the echo bot exists|created`, `test call: the echo bot is asked
in`, `test call: adding the echo bot failed` (WARN) and `test call: the echo bot left, the call
ends`, with no ids.

## Call settings: forwarding, also ring, unanswered, call group, delegates, voicemail (2026-12-03, everything UNVERIFIED live)

Source: the Teams web client's code in the web host's cache (facts only), plus rusty-teams (MIT,
`chatsvc/src/sound_settings.rs`), which reads its ringtones from the same aggregate answer. No
request below has been sent to a tenant: the test account has no Teams Phone license, and calls
are not allowed on the work account. Code: `crates/teams-proto/src/call_settings.rs`.

All go to the middle tier (`{mt}` = `https://teams.microsoft.com/api/mt/<region>`) with the
Teams (`api.spaces.skype.com`) token and the skypetoken, the pair `http::headers_for` sends to
`teams.microsoft.com` (the voicemail write is the one the web client marks as needing the
skypetoken too). `{me}` is my MRI, unencoded, as the web client builds it.

| What | Request | Body |
|---|---|---|
| Read everything | `POST {mt}/beta/users/useraggregatesettings` | `{"voiceAdminSettings": true}`; answer `voiceAdminSettings.value` = `{callRedirectionSettings, electedSettings, delegationSettings, callGroupMembershipSettings, isEvEnabled, …}` (also `GET {mt}/beta/usersettings/{me}/voicesettings`, same object) |
| Forwarding, also ring, unanswered, call group | `POST {mt}/beta/usersettings/{me}/callredirectionsettings` | the whole `callRedirectionSettings` |
| Voicemail | `POST {mt}/beta/usersettings/{me}/voicemailsettings` | the `vm*` fields of `electedSettings` |
| Add a delegate | `POST {mt}/beta/usersettings/{me}/delegate` | `{userMri, isActive: true, allowedActions: {makeCalls: true, receiveCalls: true, manageSettings: false}}` (the web client's default) |
| Change a delegate | `PATCH {mt}/beta/usersettings/{me}/delegate/{mri}` | `{isActive, allowedActions}` |
| Remove a delegate | `DELETE {mt}/beta/usersettings/{me}/delegate/{mri}` | none |

`callRedirectionSettings`:

- `callForwardingSettings` `{isEnabled, forwardingType: Immediate | Simultaneous, targetType:
  Voicemail | SingleTarget | MyDelegates | Group | DoNothing, target, delaySeconds}`. Immediate
  = "Forward my calls"; Simultaneous with `isEnabled` = "Also ring" (`delaySeconds` = ring them
  after 0, 5, 10, 15 or 20 s); disabled = calls ring me. No `forwardingType` and enabled reads as
  Immediate.
- `unansweredCallSettings` `{isEnabled, targetType, target, delaySeconds (default 20), safeForward}`.
  An empty object is Teams' default: voicemail after 20 s.
- `callGroupDetails` `{callOrder: simultaneous | inOrder, targets: [mri or number], delaySeconds}`,
  at most 25 people, in order only for 2 to 5 (else the web client switches to simultaneous).
- `favoriteTargets` `{targets}` (the quick menu's recent targets, at most 3): kept as read.
- A person target is an MRI (`8:orgid:…`; the web client tells people from numbers by that prefix);
  a number is sent as typed without separators (the `+` E.164 form is assumed, UNVERIFIED).
- A `DoNothing` target type is left out of the body, as the web client does.

What the web client refuses before sending (`call_settings::check`): immediate forwarding with a
delay or with the unanswered rule on (unless to delegates); also ringing voicemail; a
`SingleTarget` without a target; unanswered to voicemail after 0 s; forwarding to delegates unless
the unanswered rule is fully on (`isEnabled` and `safeForward`, a target other than delegates) or
fully off (no type).

`electedSettings` (voicemail): `vmEnabled`, `vmCallAnswerRule` (`RegularVoicemail`,
`VoicemailWithTransferOption`, `PromptOnly`, `PromptOnlyWithTransfer`, `DeclineCall`; the two
transfer rules need `vmTransferTarget` `{tenantId, sipUri, telUri, objectId, type}`, which
IronTeams does not edit), `vmAudioLang` (`ar-EG`, written `xx-YY`), `vmDefaultGreetingPromptOverwrite`
(the text-to-speech greeting, empty for the default one), `vmDefaultOofGreetingPromptOverwrite`,
`vmUseOof`, `vmUseAutoRepliesForOof`, `vmUseCalForOof`. The web client posts its `VoicemailSettings`
type (only the `vm*` fields), whole, with the one change.

Not settings writes: recording a greeting is a call to the user's own id with `isVoicemail` (an
IVR records it), so Settings › Calls keeps "Record a greeting" disabled and says why; uploading a
greeting file exists only for call queues and auto attendants (admin). Listing, playing and
deleting voicemails is the Graph mail route above.

In IronTeams: the settings are read with the other Teams settings (a refusal shows on the page and
is no page error); every change goes to the engine (`SettingsCmd::CallRules`), which looks up a
typed name (`search_people`), reads the settings fresh, makes the one change, sends it, logs
`setting`, `value` (people as `..` and the last 6 characters of the MRI, numbers with all but the
last two digits masked, greetings as their length) and `outcome` at INFO, then reads them back. The
page shows a pick at once and the read-back puts back what Teams kept.

Live test steps (a tenant user with Teams Phone, or at least Teams calling):

1. Settings › Calls: the rules show what teams.microsoft.com › Settings › Calls shows (forwarding,
   also ring, unanswered and its ring time, call group, delegates, voicemail rule, language,
   greetings). Log: `call settings: read`.
2. "When I get a call: Forward my calls" (voicemail). Teams web shows "Forward to voicemail"; a call
   from the second account goes straight to voicemail. "Ring me" undoes it.
3. "Also ring: A person or number", type a mobile number, Set. The mobile rings with the Teams
   client; "Ring them after: 10 seconds" delays it.
4. "If unanswered: A person or number" with a colleague's email; "Ring for: 10 seconds". An
   unanswered call moves after 10 s.
5. Call group: add two people, "Ring order: In the order above"; "Also ring: My call group".
6. Delegates: add one, untick "Take my calls", remove them.
7. Voicemail: "Greeting language: Arabic (Egypt)", a typed greeting, then "Use the default
   greeting"; leave a voicemail from the second account and listen.
8. A refused change (no license) shows "Teams did not take the change: …" and the page goes back.

