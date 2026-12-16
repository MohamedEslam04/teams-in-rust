# Calls: live checklist for every release

Run this on the release build before publishing, with two real accounts (and a phone with Teams
mobile). Tick a box only when the proof line is in the log. A call that "seemed fine" but has no
proof line is not a pass. Paste the result table at the bottom into the release PR.

Log: `~/.local/share/ironteams/logs/ironteams.log` (rotated files are `.1.gz`...). Search with
`grep -E "<text>" ironteams.log`. Times in a line are `since_ms` from the start of that media session.

## Proof lines every call has

| Id | Line (message text) | Means |
|---|---|---|
| R | `answering a call step="ring: from=<kind> tenants=<same/different/?> ... multiParty=<..> groupChat=<..>"`, then `answering a ring multi_party=.. answer_as=Direct/Participant` | The ring arrived and was read. `from=` is `8:orgid`, `8:teamsvisitor`, `8:live`, `4` (phone), `28` (bot). |
| P | `1:1 call placed; waiting for the callee's callbacks` | Our outgoing call reached Teams. Then `1:1 outgoing call: callback event=progress status=ringing` and `event=acceptance`. |
| S | `SDP negotiated: we answered their offer n=1` (they call) or `they answered our offer n=1` (we call) | Offer and answer agreed. `offer=`/`answer=` list each line (`audio_0 main-audio sendrecv`, `video_1 main-video ...`). Later `n=` are re-offers (hold, share, camera). |
| I | `ice state state=Connected` and `ice candidate pair chosen route=<a> -> <b> over <transport> relayed=<bool>`, then `peer connection state state=Connected` | Media path is up. `since_ms` should be under about 10000. |
| A | `media stats audio in: packets=<n> ...` and `media stats audio out: packets=<n> ...` every few seconds, `n` growing | Audio flows both ways. `loss` stays low. |
| E | `call over after_s=.. left_by_us=.. lost=false` or `call ended by the service code=.. sub=.. phrase=..`, then `media session summary: duration=.. packets/lost audio_in=.. audio_out=.. video_in=.. video_out=..` | How it ended. A good end is `left_by_us=true lost=false` or code 0. |

Any `code=410`, `406` or `1000` in an end line, or `WARN`/`ERROR` lines from `calling::`, is a fail
until explained. The one you must never see after a hold is `code=410 sub=301028` (`OfferContentTypeNotConsistent`).

## 1. One-to-one, six combinations

Place or take a call, talk 30 s both ways, hang up once from each side (two calls per combination
are fine). Passes with R or P, S, I, A, E.

| | Teams desktop | Teams web | Teams mobile |
|---|---|---|---|
| We call them | [ ] | [ ] | [ ] |
| They call us | [ ] | [ ] | [ ] |

- Also read `call answered offer_type=application/sdp-ngc-<v> answer_type=...`: desktop is `-0.5`, web `-1.0`. Note what mobile sends.
- The ring and call window show the person's name, never a raw id (`8:orgid:...`).
- Outgoing: ringing stays until they answer (the window must not say Connected while it rings).

## 2. Share and camera

Do each in a 1:1 with a native desktop peer, then once with web and once with mobile as the viewer.

| Check | Do | Proof | Fail sign |
|---|---|---|---|
| We share, they see it | Start a screen share, then stop it | `screen share started options=..`, `own screen share sending=true meeting=false`, `1:1 media answer applied theirs=` naming `appsharing_3 applicationsharing-video recvonly`, `media stats video out: packets=<n>` growing with `share=<W>x<H>@<fps>`; they see a picture within 2 s | `theirs=` shows the sharing line `inactive` or `declined` (our share was refused but the window says presenting); `video out packets` stuck |
| They share, we see it | They start a share | `the other side's share, by its re-offer`, `video source request sent mid=appsharing_3 ssrc=<n> request_id=<n> attempt=1`, `first RTP packet of a declared stream ssrc=<n in their range>`, `media stats video in: packets=<n>` growing, `remote video decoding mid=Some("appsharing_3")` | `video source request sent ... attempt=10` with no `first RTP packet`; `someone presents, but no sharing line is open to show it` |
| Camera on | Turn the camera on mid-call, then off | `camera started source=.. size=..`, an `SDP negotiated` with `video_1 main-video` not inactive, `media stats video out: ... camera=<W>x<H>@<fps>`; theirs: `remote video decoding mid=Some("video_1")` | `camera not opened` / `camera not started` (WARN); `camera=-` while on |
| Camera off | Turn it off | next `SDP negotiated` has `video_1 main-video inactive`, `video out camera=-` | their tile stays an empty video box |
| Share plus camera | Camera on, then share, then stop the share | one `media stats video out` line with both `camera=<..>` and `share=<..>` set; after the stop `share=-` and the camera still set | camera drops when the share starts or stops |
| Both ways at once | They share while our camera is on | `video in` and `video out` both growing | either stays at 0 |

## 3. Hold, waiting, drops, lobby

| Check | Do | Proof | Fail sign |
|---|---|---|---|
| Hold and resume | Hold, wait 10 s, resume (1:1 answered from a desktop ring, and once in a group call) | `hold on=true`, `re-offer answered held=true`, then `hold on=false`, `re-offer answered held=false`; `audio in packets` grows again within 5 s | `call ended by the service code=410 sub=301028`; call ends on hold |
| Call waiting | During a call, a second person rings | second `ring:` line, short beep; "Hold and accept": first call `held=true`, second connects (R, S, I, A); swap back; "End and accept" | `incoming call ignored: another call is in progress` for the second call (only a third may show it) |
| Network drop, 1:1 | Turn Wi-Fi off 10 s, on again | `ice state state=Disconnected`, `ice restart sent attempt=1`, `ice restart answered`, `ice state state=Connected`, audio packets growing | `ice restart refused: backing off`, `call over ... lost=true` |
| Network drop, meeting | Same in a meeting | `the meeting dropped; rejoining`, then `rejoined the meeting after a drop`, audio back | `join failed:`; known gap: a group call answered as Participant has no recovery, expect `lost=true` today |
| Meeting lobby | Join a meeting that has a lobby; the organizer admits after 30 s | `call phase .. in_lobby=true`, `meeting join: waiting for its media answer`, then `in_lobby=false`, `media state state=Connected`, A | `meeting join: no media answer; joining again` or `giving up` before the admit |

## 4. Who is on the other end

| Check | Do | Proof | Fail sign |
|---|---|---|---|
| Guest | A guest (Teams web, not signed in) calls us; and we join a meeting as a guest of another company | `from=8:teamsvisitor`; name shown; R, S, I, A, E | name is a raw id; no audio |
| Other company | 1:1 both ways with a user of another tenant | `tenants=different` on their ring; for ours P, S, I, A | end line `code=403` (federation) or `code=480` |
| Teams free | A Teams free (personal) user calls us; we call a Teams free contact from a work account | `from=8:live tenants=?`; name shown; our call: P with `chat=true`, then ringing and A | our call rings nobody (`chat=false`); known gap: a Teams free account itself gets no ring |
| Phone and bot | Call the echo bot (test call); take a call from a phone number if available | echo bot: S, I, A; phone ring: `from=4`, number shown | `code=403` latching "no licence" for every later call |

## 5. UDP blocked

Put the machine behind a firewall that drops UDP except DNS, then place and take one call and join
one meeting.

```
sudo nft add table inet blockudp
sudo nft add chain inet blockudp out '{ type filter hook output priority 0; }'
sudo nft add rule inet blockudp out udp dport != 53 drop
# afterwards:
sudo nft delete table inet blockudp
```

| Proof | Fail sign |
|---|---|
| `TURN relay over TLS found host=.. relay=..`, then `ice candidate pair chosen ... relayed=true` (not `over udp`) and `ice state state=Connected` within about 15 s, then A | `TURN relay found` (UDP only) or `no TURN relay; host candidates only`, then `ice state state=Failed` or `call over ... lost=true`. Known gap today: TURN over TLS is built but no call path asks for it. |

## Result table

| Section | Build | Date | Tester | Pass / fail and the failing proof line |
|---|---|---|---|---|
| 1 One-to-one (6) | | | | |
| 2 Share and camera | | | | |
| 3 Hold, waiting, drops, lobby | | | | |
| 4 Who is on the other end | | | | |
| 5 UDP blocked | | | | |

Log lines checked against `19c4aa44` (origin/dev, 2026-12-16). When a log message changes, change it here.
The fixtures behind the offline half of this list are in `crates/calling/tests/fixtures/sdp/` and `rings/`.
