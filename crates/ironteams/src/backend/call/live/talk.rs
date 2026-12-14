use super::*;

/// Logs, at info, who in the call is on hold or changed how its streams look since `before`
/// (UNVERIFIED shape: this is how the live roster of a participant on hold gets captured).
/// `body` is the delta or snapshot that turned `before` into `after`.
pub(super) fn log_hold(before: &Roster, after: &Roster, body: &serde_json::Value) {
    for line in calling::signaling::roster::hold_trace(before, after, body) {
        tracing::info!("{line}");
    }
}

/// Our own device's mute state as the roster shows it to everyone: what others see, which our
/// window never shows (it draws our tile from the local state). Logged on each change so a live
/// mismatch can be read from the log (others saw us muted while we talked, 2026-11-30).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ServiceMute {
    pub(super) self_muted: bool,
    pub(super) server_muted: bool,
    /// The last `endpointStateSequenceNumber` the service took from us.
    pub(super) sequence: Option<u64>,
    /// Our account's devices in the call (another one is muted or not on its own).
    pub(super) devices: usize,
}

/// Our device (`endpoint_id`) of our account (`me`) in `roster`, when it is listed.
pub(super) fn service_mute(roster: &Roster, me: &str, endpoint_id: &str) -> Option<ServiceMute> {
    let p = roster.get(me)?;
    let e = p.endpoints.iter().find(|e| e.id == endpoint_id)?;
    Some(ServiceMute {
        self_muted: e.self_muted,
        server_muted: e.server_muted,
        sequence: e.state_sequence,
        devices: p.devices(),
    })
}

/// Who is heard: the participants whose audio `sourceId`s the latest packets name, and the order
/// people last spoke in (the floating call shows the latest speakers first).
#[derive(Debug, Default)]
pub(super) struct Talk {
    pub(super) now: std::collections::HashSet<String>,
    pub(super) last: std::collections::HashMap<String, u64>,
    pub(super) tick: u64,
}

impl Talk {
    /// Takes the sources heard now; true when who speaks changed.
    pub(super) fn heard(&mut self, roster: &Roster, sources: &[u32]) -> bool {
        let now: std::collections::HashSet<String> = roster
            .participants()
            .iter()
            .filter(|p| {
                p.endpoints
                    .iter()
                    .any(|e| e.audio_sources.iter().any(|s| sources.contains(s)))
            })
            .map(|p| p.mri.clone())
            .collect();
        if now == self.now {
            return false;
        }
        self.tick += 1;
        for m in &now {
            self.last.insert(m.clone(), self.tick);
        }
        self.now = now;
        true
    }
}

/// A call's media options: [`share::media_options`] (no video lines when `video` is off), plus in
/// a meeting the data channel that carries live captions and, with video, the gallery's
/// receive-only lines ([`remote_video::wanted_slots`], laid out as
/// [`remote_video::wanted_layout`]). The join and a media restart's fresh session (lobby
/// admission) both build theirs here: a restart built without the gallery lines had no slot to
/// subscribe (`slots=0`). With the transcript probe on, any call opens the data channel
/// ([`probe::data_channel`]).
pub(super) fn media_options(meeting: bool, video: bool) -> MediaOptions {
    let mut options = MediaOptions {
        data_channel: probe::data_channel(meeting, probe::on()),
        ..if video {
            share::media_options()
        } else {
            MediaOptions::default()
        }
    };
    if meeting && video {
        options.receive_slots = remote_video::wanted_slots();
        options.layout = remote_video::wanted_layout();
    }
    options
}

/// [`media_options`] for a fresh session answering the media server's restart `offer`: no more
/// gallery lines than the offer has `main-video` lines beyond our camera's. webrtc-rs gives an
/// offered line to a line of ours not placed yet, a receive-only one first, so a spare slot would
/// take the sharing line.
pub(super) fn restart_options(meeting: bool, video: bool, offer: &str) -> MediaOptions {
    let mut options = media_options(meeting, video);
    let camera = options.video.iter().filter(|r| **r == camera::ROLE).count();
    options.receive_slots = options
        .receive_slots
        .min(remote_video::offered_slots(offer, camera));
    options
}

/// The captions in one whole data-channel message (none for another data id). A caption without
/// the speaker's name takes it from the roster by the speaker's id.
pub(super) fn captions_of(msg: DataMessage, roster: &Roster) -> Vec<Caption> {
    if msg.data_id != CAPTIONS_DATA_ID {
        return Vec::new();
    }
    parse_caption_message(&msg.payload)
        .into_iter()
        .map(|l| Caption {
            speaker: if l.speaker.is_empty() {
                speaker_name(roster, &l.user_id)
            } else {
                l.speaker
            },
            id: l.id,
            text: l.text,
        })
        .collect()
}

/// The roster's name for a caption's `userId`: the MRI itself, or (UNVERIFIED which one the
/// service sends) the id after the MRI's prefix.
pub(super) fn speaker_name(roster: &Roster, user_id: &str) -> String {
    if user_id.is_empty() {
        return String::new();
    }
    roster
        .get(user_id)
        .or_else(|| {
            roster.participants().iter().find(|p| {
                p.mri
                    .rsplit_once(':')
                    .is_some_and(|(_, id)| id.eq_ignore_ascii_case(user_id))
            })
        })
        .map(|p| p.display_name.clone())
        .unwrap_or_default()
}

/// The people of the call. `standing` is what profile lookups said about them (the roster alone
/// seldom marks a guest of our organization: same `8:orgid:` MRI and tenant as a colleague).
pub(super) fn people(
    roster: &Roster,
    me: &str,
    own_tenant: Option<&str>,
    standing: &HashMap<String, Standing>,
    talk: &Talk,
    video: &RemoteVideo,
) -> Vec<Person> {
    roster
        .participants()
        .iter()
        .map(|p| Person {
            mri: p.mri.clone(),
            speaking: talk.now.contains(&p.mri),
            spoke: talk.last.get(&p.mri).copied().unwrap_or(0),
            name: if p.display_name.is_empty() {
                "Unknown".into()
            } else {
                p.display_name.clone()
            },
            muted: p.muted(),
            held: p.held && p.mri != me,
            hand: p.hand.is_some(),
            spotlight: p.spotlight.is_some(),
            lobby: p.presence == Presence::Lobby,
            me: p.mri == me,
            elsewhere: p.devices() > 1,
            role: p.role.map(|r| r.name().to_owned()).unwrap_or_default(),
            video_slot: video.slot_of(&p.mri),
            outsider: if p.mri == me {
                None
            } else {
                let looked_up = standing.get(&p.mri);
                classify_outsider(
                    &p.mri,
                    p.tenant_id
                        .as_deref()
                        .or(looked_up.and_then(|s| s.tenant.as_deref())),
                    own_tenant,
                    p.guest || looked_up.is_some_and(|s| s.guest),
                )
            },
        })
        .collect()
}

/// `people`, with our own tile first when a group call's or meeting's roster does not list us
/// yet: our tile (and the camera's self-view, drawn in it) shows from the start, not once the
/// service's roster names us (live 2026-12-06: an answered group call showed no tile of ours
/// until its first roster update, 7 s in, after media had connected). The roster's entry takes
/// over as soon as it comes. A 1:1 call's window is left as it was.
pub(super) fn with_self(
    mut people: Vec<Person>,
    me: &str,
    my_name: &str,
    meeting: bool,
) -> Vec<Person> {
    if meeting && !people.iter().any(|p| p.me) {
        people.insert(
            0,
            Person {
                mri: me.to_owned(),
                name: if my_name.is_empty() {
                    "Unknown".into()
                } else {
                    my_name.to_owned()
                },
                me: true,
                ..Person::default()
            },
        );
    }
    people
}
