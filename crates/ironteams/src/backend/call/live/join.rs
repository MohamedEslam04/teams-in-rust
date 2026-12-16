use super::*;

pub(super) async fn run_meeting(
    hub: Arc<Hub>,
    target: JoinTarget,
    opts: JoinOptions,
    sink: EventSink,
    ctl: mpsc::UnboundedReceiver<Control>,
) {
    sink.send(Event::Connecting);
    meeting_loop(hub, target, opts, sink, ctl, None).await
}

/// A call that dropped (`ending`, on hold when `held`) and is joined again at `target`: the
/// window already shows "Reconnecting…" ([`forget_call`]). The drop uses up one of its
/// [`ending::REJOINS`] ([`Ending::rejoins_used`]).
async fn rejoin_meeting(
    hub: Arc<Hub>,
    target: JoinTarget,
    opts: JoinOptions,
    sink: EventSink,
    ctl: mpsc::UnboundedReceiver<Control>,
    ending: Ending,
    held: bool,
) {
    meeting_loop(hub, target, opts, sink, ctl, Some((ending, held))).await
}

/// Joins `target` and runs it until it is over, joining again after a drop, a breakout move or a
/// join whose answer never came. `dropped`: the call starts as a rejoin after that drop.
async fn meeting_loop(
    hub: Arc<Hub>,
    mut target: JoinTarget,
    mut opts: JoinOptions,
    sink: EventSink,
    mut ctl: mpsc::UnboundedReceiver<Control>,
    dropped: Option<(Ending, bool)>,
) {
    // The join declares its video lines unless a refusal was seen in this session; a refusal
    // makes one more, audio-only attempt (see [`fallback`]).
    let mut video = hub.video.video_allowed() && (camera::wanted() || share::wanted());
    // The drop being rejoined, how many more rejoins this meeting may make, and whether it was
    // on hold when it dropped (see [`ending`]).
    let mut rejoins = ending::REJOINS;
    let (mut dropped, mut held) = match dropped {
        Some((end, held)) => {
            rejoins = rejoins.saturating_sub(end.rejoins_used());
            (Some(end), held)
        }
        None => (None, false),
    };
    // A rejoin that fails on the network tries again, backing off ([`ending::RejoinBackoff`]).
    let mut backoff = ending::RejoinBackoff::default();
    let mut rejoin_wait = ending::REJOIN_AFTER;
    // How many more times a join whose media answer never came is redone ([`answer_wait`]).
    let mut retries = answer_wait::RETRIES;
    // Breakout rooms: where this meeting's moves stand, and whether the call joined next is the
    // end of one (`target` is then the room, or the main meeting again).
    let mut rooms = breakout::Rooms::main(target.clone());
    let mut moved = false;
    loop {
        let wait = if dropped.is_some() {
            rejoin_wait
        } else {
            Duration::ZERO
        };
        let left = Arc::new(AtomicBool::new(false));
        let setup = {
            let (hub, target, opts) = (hub.clone(), target.clone(), opts.clone());
            let left = left.clone();
            async move {
                tokio::time::sleep(wait).await;
                join_meeting(hub, target, opts, video, &left).await
            }
        };
        tokio::pin!(setup);
        // Controls pressed while joining wait; Leave (or closing the window) gives up the join.
        let mut early = Vec::new();
        if std::mem::take(&mut held) {
            early.push(Control::Hold(true));
        }
        let joined = loop {
            tokio::select! {
                r = &mut setup => break r,
                c = ctl.recv() => match c {
                    None | Some(Control::Leave) => {
                        left.store(true, Ordering::Relaxed);
                        give_up_join(&mut setup).await;
                        return;
                    }
                    Some(c) => early.push(c),
                },
            }
        };
        match joined {
            Ok((mut call, events, pushes)) => {
                call.rooms = rooms.clone();
                if std::mem::take(&mut moved) {
                    breakout::arrived(&call.rooms, &sink);
                }
                if dropped.take().is_some() {
                    // A later drop backs off from the start again.
                    backoff = ending::RejoinBackoff::default();
                    rejoin_wait = ending::REJOIN_AFTER;
                    tracing::info!(left = rejoins, "rejoined the meeting after a drop");
                    sink.send(Event::Notice(ending::REJOINED.into()));
                }
                match call
                    .run(events, pushes, opts.clone(), sink.clone(), &mut ctl, early)
                    .await
                {
                    Outcome::Over => return,
                    Outcome::VideoRefused => {}
                    Outcome::Moved { go, opts: now } => {
                        breakout::leaving(&go, &sink);
                        rooms = rooms.after(&go);
                        target = go.target;
                        (opts, rejoins, moved) = (now, ending::REJOINS, true);
                        continue;
                    }
                    Outcome::Dropped {
                        ending: end,
                        opts: now,
                        held: was_held,
                    } => {
                        if !end.rejoins(rejoins) {
                            sink.send(Event::Ended(end.text().to_owned()));
                            return;
                        }
                        rejoins = rejoins.saturating_sub(end.rejoins_used());
                        tracing::info!(left = rejoins, "the meeting dropped; rejoining");
                        (opts, held) = (now, was_held);
                        forget_call(&sink);
                        sink.send(Event::Notice(ending::REJOINING.into()));
                        dropped = Some(end);
                        continue;
                    }
                    Outcome::NoAnswer {
                        why,
                        opts: now,
                        held: was_held,
                    } => match answer_wait::next(why, retries) {
                        answer_wait::Next::GiveUp => {
                            tracing::warn!(?why, "meeting join: no media answer again; giving up");
                            sink.send(Event::Ended(answer_wait::FAILED.into()));
                            return;
                        }
                        answer_wait::Next::Rejoin { fresh_trouter } => {
                            retries -= 1;
                            // Its connection may be dead without knowing it yet: the next join's
                            // callbacks go to a new one.
                            let restarted = fresh_trouter && hub.restart_trouter();
                            tracing::info!(
                                ?why,
                                fresh_trouter,
                                restarted,
                                "meeting join: no media answer; joining again"
                            );
                            (opts, held) = (now, was_held);
                            forget_call(&sink);
                            sink.send(Event::Notice(answer_wait::RETRYING.into()));
                            continue;
                        }
                    },
                }
            }
            Err(e) => {
                let text = format!("{e:#}");
                if !fallback::join_refused_video(video, &text) {
                    tracing::warn!("join failed: {}", teams_proto::logsafe::text(&text));
                    match dropped.take() {
                        // The window still shows "Reconnecting…": the network may still be
                        // coming back, so the rejoin tries again for a while.
                        Some(d) => match backoff.retry(&text, &mut rejoins) {
                            Some(after) => {
                                tracing::info!(
                                    wait_s = after.as_secs(),
                                    left = rejoins,
                                    "rejoin failed; trying again"
                                );
                                dropped = Some(d);
                                rejoin_wait = after;
                                continue;
                            }
                            // Its end says why.
                            None => sink.send(Event::Ended(d.rejoin_failed())),
                        },
                        None => {
                            sink.send(Event::Error(format!("Couldn't join: {text}")));
                            sink.send(Event::Ended("Couldn't join the meeting.".into()));
                        }
                    }
                    return;
                }
                tracing::info!(refusal = %text, "the meeting refused the join's video lines");
            }
        }
        hub.video.remember_refusal();
        video = false;
        // Nothing to turn on in an audio-only call.
        opts.camera = false;
        sink.send(Event::Connecting);
        sink.send(Event::Notice(fallback::NOTE.into()));
    }
}

/// The window between a call that is gone and the one joined next: what the old one had going
/// is gone with it, and the next call says its own.
fn forget_call(sink: &EventSink) {
    sink.send(Event::Reconnecting);
    sink.send(Event::Hand(false));
    sink.send(Event::Presenter(String::new()));
    sink.send(Event::Captions(false));
    sink.send(Event::Share {
        available: false,
        sharing: false,
    });
    sink.send(Event::Camera {
        available: false,
        on: false,
    });
}

pub(super) type Joined = (Call, MediaEvents, mpsc::UnboundedReceiver<CallPush>);

/// How long a join given up (Leave while "Connecting…") may still take to finish, so that what it
/// joined can be left.
const GIVE_UP_WAIT: Duration = Duration::from_secs(45);

/// Leave (or the window closed) while joining. The join is not dropped half-way: its request may
/// have reached the service, which then kept us in the meeting, silent, and its callback session
/// kept the calling trouter from ever restarting. A join that has not asked yet stops before it
/// does (`left`, see [`join_meeting`]); one that has finishes (for [`GIVE_UP_WAIT`] at most) and
/// is left at once, its media closed.
async fn give_up_join(setup: impl Future<Output = anyhow::Result<Joined>>) {
    match tokio::time::timeout(GIVE_UP_WAIT, setup).await {
        Ok(Ok((call, _, _))) => {
            tracing::info!("left while joining: leaving the meeting the join reached");
            call.abandon().await;
        }
        Ok(Err(e)) => tracing::info!("left while joining: the join stopped ({e:#})"),
        Err(_) => tracing::warn!(
            wait_s = GIVE_UP_WAIT.as_secs(),
            "left while joining: the join did not finish in time; dropped"
        ),
    }
}

/// What a join given up stopped with before asking the service.
pub(super) const LEFT_WHILE_JOINING: &str = "left while joining";

/// A call's callback session in the hub, removed when this is dropped unless [`Self::keep`]
/// was called: a join dropped half-way does not leave it behind (the calling trouter is not
/// restarted while any session is there).
pub(super) struct SessionGuard {
    hub: Arc<Hub>,
    id: Option<String>,
}

impl SessionGuard {
    pub(super) fn new(hub: &Arc<Hub>, id: &str) -> Self {
        SessionGuard {
            hub: hub.clone(),
            id: Some(id.to_owned()),
        }
    }

    /// The call owns the session from now on ([`Call::run`] removes it when the call is over).
    pub(super) fn keep(mut self) {
        self.id = None;
    }
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            self.hub.remove_session(&id);
        }
    }
}

impl Call {
    /// A call joined by a join given up ([`give_up_join`]): our leg is left and its media and
    /// callback session closed, as at the end of [`Call::run`].
    pub(super) async fn abandon(self) {
        match tokio::time::timeout(super::run::LOST_LEAVE_WAIT, self.leave_request()).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!(%e, "leaving the given-up join failed"),
            Err(_) => tracing::warn!("leaving the given-up join timed out"),
        }
        let _ = self.media.close().await;
        self.hub.remove_session(self.s.callbacks.session_id());
    }
}

/// Discover, TURN, trouter, media offer, join (the first half of `call join`).
///
/// `left`: the join was given up ([`give_up_join`]). It is looked at before anything starts and
/// again just before the join request, the last moment the join can stop without having reached
/// the service.
pub(super) async fn join_meeting(
    hub: Arc<Hub>,
    target: JoinTarget,
    opts: JoinOptions,
    with_video: bool,
    left: &AtomicBool,
) -> anyhow::Result<Joined> {
    if left.load(Ordering::Relaxed) {
        anyhow::bail!(LEFT_WHILE_JOINING);
    }
    let target = hub.resolve(target).await?;
    let ngc = hub.ngc_client().await?;
    let surl = hub
        .connected_surl()
        .await
        .context("the calling connection didn't come up")?;
    let relay = hub.relay(&ngc.endpoints().region).await;
    // A meeting join also offers the gallery's receive-only lines (UNVERIFIED), unless `with_video`
    // is off: the audio-only rejoin after the media servers refused the video lines.
    let options = media_options(true, with_video);
    let (media, events) = MediaSession::with_relay(relay, options).await?;
    let offer = media.create_offer().await?;
    let modalities = remote_video::join_modalities(with_video);
    let declared = declared_video_mids(&offer, modalities);
    tracing::info!(?declared, "meeting join declares its video lines");
    let me = hub.client.self_mri().await?;
    let s = CallSession::new(&surl, &me, &opts.name);
    if left.load(Ordering::Relaxed) {
        let _ = media.close().await;
        anyhow::bail!(LEFT_WHILE_JOINING);
    }
    // Callbacks can arrive before the join answers.
    let pushes = hub.add_session(s.callbacks.session_id());
    let session = SessionGuard::new(&hub, s.callbacks.session_id());
    let conv = match ngc
        .join(&s, &target, &SdpBlob::ngc(offer), modalities)
        .await
    {
        Ok(c) => c,
        Err(e) => {
            drop(session);
            let _ = media.close().await;
            return Err(e.into());
        }
    };
    let meeting_ref = match (&target.tenant_id, &target.organizer_id, &target.thread_id) {
        (Some(tenant), Some(organizer), Some(thread)) => Some(MeetingRef {
            tenant_id: tenant.clone(),
            organizer_id: organizer.clone(),
            thread_id: thread.clone(),
        }),
        _ => None,
    };
    let mut roster = Roster::default();
    let mut bots = Bots::new(target.thread_id.clone(), true);
    if let Some(snapshot) = roster_snapshot(&conv.raw) {
        roster.apply_snapshot(snapshot);
        talk::log_hold(&Roster::default(), &roster, snapshot);
        bots.roster(snapshot);
    }
    let mut answered = false;
    let mut video = RemoteVideo::default();
    if let Some(ans) = find_blob(&conv.raw) {
        match ans.decode() {
            Ok(sdp) => match media.set_answer(&sdp).await {
                Ok(()) => {
                    answered = true;
                    video
                        .negotiated(&media, &sdp, remote_video::Phase::Join)
                        .await;
                }
                Err(e) => tracing::warn!(%e, "inline media answer refused"),
            },
            Err(e) => tracing::warn!(%e, "undecodable inline answer"),
        }
    }
    if answered {
        tracing::info!("meeting join: its media answer came inline");
    } else {
        tracing::info!(
            wait_s = answer_wait::ANSWER_WAIT.as_secs(),
            "meeting join: waiting for its media answer"
        );
    }
    let call = Call {
        hub,
        ngc,
        s,
        links: conv.links.clone(),
        controller: conv.controller.clone(),
        media,
        answered,
        roster,
        controls: Controls::default(),
        meeting: true,
        video_lines: with_video,
        declared,
        keep_alive: None,
        reoffers: Reoffers::default(),
        content_type: calling::media::sdp::CONTENT_TYPE_NGC.to_owned(),
        next: None,
        transferring: None,
        link: Link::New,
        share: Share::default(),
        bots,
        camera: Camera::default(),
        video,
        control: RemoteControl::default(),
        echo: EchoWatch::default(),
        meeting_ref,
        join_locked: meeting_locked(&conv.raw),
        rooms: breakout::Rooms::default(),
        answer_wait: AnswerWait::joined(Instant::now(), &surl, answered),
        adopted: false,
        one_on_one: false,
        rejoinable: true,
    };
    session.keep();
    Ok((call, events, pushes))
}

/// Runs a connected call handed over by the ringing flows: a 1:1 call, or (`group`) a multi-party
/// call whose ring was answered as a meeting participant. `early`: the roster updates that came
/// while the ring was being answered (the first ones list who is already in the call; before
/// 2026-12-02 they were dropped, and a group call showed only the people who changed something
/// later). `content_type`: the NGC version the call's session negotiated, which labels our
/// re-offers.
#[allow(clippy::too_many_arguments)]
pub fn adopt(
    hub: Arc<Hub>,
    session: CallSession,
    links: Links,
    media: MediaSession,
    events: MediaEvents,
    opts: JoinOptions,
    sink: EventSink,
    group: Option<Participating>,
    early: Vec<serde_json::Value>,
    content_type: String,
) -> Box<dyn CallHandle> {
    let (tx, rx) = mpsc::unbounded_channel();
    let pushes = hub.add_session(session.callbacks.session_id());
    tokio::spawn(async move {
        let ngc = match hub.ngc_client().await {
            Ok(n) => n,
            Err(e) => {
                hub.remove_session(session.callbacks.session_id());
                let _ = media.close().await;
                sink.send(Event::Error(format!("{e:#}")));
                sink.send(Event::Ended("The call ended.".into()));
                return;
            }
        };
        // An answered 1:1 call has its controller from the attach answer; a placed one may learn
        // it from its conversation push.
        let controller = links
            .get(calling::signaling::bodies::CONVERSATION_CONTROLLER)
            .unwrap_or_default()
            .to_owned();
        let meeting = group.is_some();
        let mut group = group.unwrap_or_default();
        // A group call that drops is joined again through its chat.
        let thread = group.thread.clone();
        let snapshot = group.roster.take();
        let roster = adopted_roster(snapshot.as_ref(), &early);
        tracing::info!(
            meeting,
            declared = ?group.declared,
            snapshot = snapshot.is_some(),
            early_roster_updates = early.len(),
            people = roster.participants().len(),
            %content_type,
            "answered call adopted"
        );
        let mut call = Call {
            hub: hub.clone(),
            ngc,
            s: session,
            links,
            controller,
            media,
            answered: true,
            roster,
            controls: Controls::default(),
            meeting,
            video_lines: true,
            declared: group.declared,
            keep_alive: None,
            reoffers: Reoffers::default(),
            content_type,
            next: None,
            transferring: None,
            link: Link::Connected,
            share: Share::default(),
            bots: adopted_bots(group.thread, meeting, snapshot.as_ref()),
            camera: Camera::default(),
            video: RemoteVideo::default(),
            control: RemoteControl::default(),
            echo: EchoWatch::default(),
            meeting_ref: None,
            join_locked: None,
            rooms: breakout::Rooms::default(),
            answer_wait: AnswerWait::done(),
            adopted: true,
            one_on_one: meeting && group.one_on_one,
            rejoinable: meeting && thread.is_some(),
        };
        // A test call's echo bot may be in the roster already (the updates that came with the
        // add): seen now, its leaving ends the call.
        call.echo_left();
        match group.offer.as_deref().filter(|_| meeting) {
            // The media server's offer names each line's stream ids: the gallery and the shared
            // screen are subscribed as in a meeting.
            Some(offer) => {
                call.video
                    .negotiated(&call.media, offer, remote_video::Phase::Join)
                    .await
            }
            // A direct call's sharing line shows the other side's screen (no subscription).
            None => {
                call.video
                    .negotiated(&call.media, "", remote_video::Phase::Direct)
                    .await
            }
        }
        call.start_keep_alive(None);
        let mut rx = rx;
        match call
            .run(events, pushes, opts, sink.clone(), &mut rx, vec![])
            .await
        {
            // An answered call follows no breakout moves, and has its answer already.
            Outcome::Over | Outcome::Moved { .. } | Outcome::NoAnswer { .. } => {}
            // The audio-only join after a refusal is not redone here: the ended screen says what
            // happened.
            Outcome::VideoRefused => {
                tracing::info!(
                    "the group call refused our video lines; next rings answer audio only"
                );
                hub.video.remember_refusal();
                sink.send(Event::Ended(GROUP_VIDEO_REFUSED.into()));
            }
            // A group call gets back in through its chat, as Join on the chat joins it; any
            // other shows why it ended.
            Outcome::Dropped { ending, opts, held } => {
                match rejoin_target(thread.as_deref(), &ending) {
                    Some(target) => {
                        tracing::info!(
                            "the answered group call dropped; rejoining through its chat"
                        );
                        forget_call(&sink);
                        sink.send(Event::Notice(ending::REJOINING.into()));
                        rejoin_meeting(hub, target, opts, sink, rx, ending, held).await;
                    }
                    None => sink.send(Event::Ended(ending.text().to_owned())),
                }
            }
        }
    });
    Box::new(LiveHandle(tx))
}

/// Where an answered call that dropped (`ending`) gets back in: a group call through its chat
/// (`thread`), as Join on the chat joins it (meetings #4 / one-to-one #5: an answered group call
/// had no recovery, every drop ended it). `None` for a call without a group chat (a 1:1 call, a
/// ring that named none) or a drop that does not rejoin: its ended screen says why.
pub(super) fn rejoin_target(thread: Option<&str>, ending: &Ending) -> Option<JoinTarget> {
    let thread = thread.filter(|t| !t.is_empty())?;
    ending
        .rejoins(ending::REJOINS)
        .then(|| JoinTarget::Chat(thread.to_owned()))
}

/// The roster an answered call starts with: the attach answer's snapshot (everyone already in
/// the call), then the roster updates that came while the ring was being answered. Updates only
/// name who changes, so without the snapshot a group call showed only us until the others
/// changed something (live 2026-12-06: the caller showed 6.5 minutes in).
pub(super) fn adopted_roster(
    snapshot: Option<&serde_json::Value>,
    early: &[serde_json::Value],
) -> Roster {
    let mut roster = Roster::default();
    if let Some(s) = snapshot {
        roster.apply_snapshot(s);
    }
    for delta in early {
        roster.apply(delta);
    }
    roster
}

/// An answered call's bots, seeded from its roster snapshot as a meeting join's are.
fn adopted_bots(
    thread: Option<String>,
    meeting: bool,
    snapshot: Option<&serde_json::Value>,
) -> Bots {
    let mut bots = Bots::new(thread, meeting);
    if let Some(s) = snapshot {
        bots.roster(s);
    }
    bots
}

/// The first `{contentType, blob}` object anywhere in `v` (a join answer may carry the media
/// answer inline). As in `ironteams-cli`.
pub(super) fn find_blob(v: &serde_json::Value) -> Option<SdpBlob> {
    use serde_json::Value;
    match v {
        Value::Object(m) => {
            if let (Some(ct), Some(b)) = (
                m.get("contentType").and_then(Value::as_str),
                m.get("blob").and_then(Value::as_str),
            ) && !b.is_empty()
            {
                return Some(SdpBlob {
                    content_type: ct.to_owned(),
                    blob: b.to_owned(),
                });
            }
            m.values().find_map(find_blob)
        }
        Value::Array(a) => a.iter().find_map(find_blob),
        _ => None,
    }
}
