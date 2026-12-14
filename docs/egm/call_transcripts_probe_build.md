# Call transcripts: the probe build

A measurement build for the live test in `concepts_brief_call_transcripts.md` ("Probe: what it
should also measure", items 3 to 12). It records what Teams' live captions and the call's audio
look like on the wire, so the decision about call transcripts rests on numbers. It is not the
transcript feature: nothing is stored in the app, shown in the window or offered to AI.

## How to run it

1. Download the test build from the `ci/build-call-transcripts-probe` branch's "Test build" run:
   `gh run download <run id> -n ironteams-bin`. It is the debug `ironteams` binary.
2. Quit the IronTeams that is running (only one may run at a time), then start the test build with
   the probe on:

   ```sh
   chmod +x ./ironteams
   IRONTEAMS_TRANSCRIPT_PROBE=~/ironteams-probe ./ironteams
   ```

3. Make the calls of the test plan. Turn captions on from the call's More menu, "Show live
   captions" (in 1:1 calls too).
4. After each call the folder holds that call's files. Quit the app when done, so the last call's
   files are finished.

Without `IRONTEAMS_TRANSCRIPT_PROBE` the build behaves like any other: no folder, no files, and the
data channel opens in meetings only.

With the variable set, the normal log gets one line, `transcript probe on: writing to <folder>`.
Nothing else the probe records goes to the log, a problem report, a crash report or the MCP
server. The files hold names and caption text, so they stay in the folder you named.

## What changes with the probe on

- Every call opens the data channel that carries captions (`main-channel`, the SDP's `x-data`
  line): 1:1 calls (answered and placed) and group calls, not only meetings. Teams' test call
  (the echo bot) does not.
- One call is recorded at a time. A call that starts while another is recorded (call waiting) is
  not recorded.

## Folder layout

```text
~/ironteams-probe/
  20261214-153012-a1b2c3/        <- one folder per call: start (UTC) and the call id's last 6 characters
    events.jsonl
    captions.jsonl
    rtp.jsonl
    mic.wav
    remote.wav
    summary.json
```

A meeting that drops and rejoins, or moves to a breakout room, stays in the folder of its first
join; `events.jsonl` says when it rejoined.

Every line of the `.jsonl` files is one JSON object. `t` is the time in UTC milliseconds,
`mono_ms` the milliseconds since the call's start.

## What each file holds

### events.jsonl

One line per event, with `kind` saying what it is:

- `call_start`, `call_over`, `call_end`: the call's short id, meeting or not, and how it ended
  (left by us, media lost, video refused).
- `sdp`: whether each offer and answer had a data line, and its port (`0` means declined), at
  `our offer`, `their answer`, `their offer`, `our answer`.
- `data_channel`: the data channel opened, failed (`error`), is closing, closed, or ended. The
  WebRTC library reports no separate SCTP connection state, so these events stand for it.
- `data_counts` (every 10 s): data-channel frames so far, and messages per data id in the last
  10 s.
- `audio_counts` (every 10 s): samples and frames written to each WAV file, and frames dropped.
- `bot_token`: whether the recorder token was minted (never the token itself).
- `bot_add_sent`, `bot_add_result`: the recorder bot's invitation and its answer (status, whether
  the body was JSON, the refusal code and phrase).
- `bot_command` (captions on/off, recording, transcription), `caption_preference`,
  `bot_language` (spoken language or translation, with the codes): each command and its result.
- `add_participant_failure`: a refused invitation's code, sub code and phrase.
- `roster`: after each change, everyone in the call: MRI kind (`8:` person, `28:` bot, ...),
  short id, name, role, muted, on hold, and each device's audio source ids (MSIs). `fields` lists
  the state fields of the update as received (`meetingStates`, `callType`, `processingModes`,
  `closedCaptions`, `transcription`, roles, spoken language).
- `conversation_state`: the same fields from conversation updates, which is where a 1:1 call
  turning into a group call should show.
- `callback`: a one-line summary of each call callback.
- `media_state`, `media_renegotiation`, `media_restart`: the media connection's state, the other
  side's new offers, a restarted session taking over or failing.
- `hold`: we put the call on hold or resumed it.
- `rejoin`: a meeting joined again, and why (`dropped`, `no_media_answer`, `video_refused`,
  `breakout_move`).
- `ended_by_service`: the service ended the call, with its code, sub code and phrase.

### captions.jsonl

- Each caption message (data id 3), whole and raw: `{"t", "mono_ms", "data_id": 3, "source_id",
  "payload"}`. `payload` is the JSON exactly as Teams sent it (as text when it is not JSON).
- Each message of another data id, by its length only: `{"data_id", "len", "t"}`.

### rtp.jsonl

- Each second (`"kind": "second"`): received audio packets, bytes, DTX packets (3 bytes or
  less), empty packets, and our sent audio packets and bytes. Enough for Opus MB per hour.
- Each change of the received audio's CSRC list (`"kind": "csrc"`): the SSRC, the RTP timestamp
  and the new list (empty when the packets name no CSRC). Together with the roster's audio source
  ids this is a timeline of who spoke.

### mic.wav and remote.wav

16-bit mono WAV at 48 kHz.

- `remote.wav`: what the other side sent, as decoded and handed to the speaker (lost packets
  concealed).
- `mic.wav`: what we sent, after echo cancellation and noise suppression. While muted or on hold
  it is silence, so both files keep the same timeline.

Each frame is written at the time it arrived. When nothing came for more than 0.2 s, silence fills
the gap, so the two files line up with each other and with `mono_ms`. The header is updated every
10 seconds: after a crash the files still play, missing at most the last 10 seconds.

### summary.json

Written when the call ends: start and end times, duration, line counts of each file (and lines
dropped), RTP totals and CSRC changes, data-channel frames and messages per data id, and for each
WAV file its length, the silence filled in, frames written, frames dropped and write errors.

## Not checked before the live test

Built and unit-tested in CI only. Not tried on a live call yet:

- whether a 1:1 call accepts our offer or answer with the data line in it;
- whether the recorder bot joins a 1:1 call, and whether that turns it into a group call;
- whether Teams' media server sends CSRCs in 1:1 calls.
