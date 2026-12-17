use super::*;
use std::collections::VecDeque;

impl Call {
    /// The rest of `call join`: audio, then controls, media state and callbacks until the call
    /// ends or we leave.
    pub(super) async fn run(
        mut self,
        events: MediaEvents,
        mut pushes: mpsc::UnboundedReceiver<CallPush>,
        mut opts: JoinOptions,
        sink: EventSink,
        ctl: &mut mpsc::UnboundedReceiver<Control>,
        early: Vec<Control>,
    ) -> Outcome {
        if let Some(on) = self.join_locked.take() {
            tracing::info!(
                locked = on,
                "the join's answer says whether the meeting is locked"
            );
            sink.send(Event::Locked(on));
        }
        let (sender_tx, sender_rx) = watch::channel(self.media.audio_sender());
        let (play_tx, play_rx) = watch::channel(None);
        let mut audio = Audio {
            sender: sender_rx,
            muted: Arc::new(AtomicBool::new(!opts.mic_on)),
            held: Arc::new(AtomicBool::new(false)),
            play: play_tx,
            send_task: None,
            playback: None,
        };
        if let Err(e) = audio
            .start(opts.mic.as_deref(), opts.speaker.as_deref())
            .await
        {
            sink.send(Event::Error(format!("Audio device: {e:#}")));
        }
        // "Add this device" joins playing no sound; any other join plays it.
        calling::audio::set_output_off(opts.sound_off);
        let mut forwarders = vec![forward(play_rx.clone(), audio.held.clone(), events.audio)];
        let mut state_rx = events.state;
        let mut speakers_rx = events.speakers;
        let mut data_rx = events.data;
        let mut depacketizer = Depacketizer::default();
        self.video.show(events.video, &sink);
        let mut talk = Talk::default();
        let mut speakers_open = true;
        // The current session's state channel; shut once it failed while a restarted one connects.
        let mut state_open = true;
        // Controls that came while an earlier one's requests ran, in order: the loop takes them
        // before the channel.
        let mut later: VecDeque<Control> = VecDeque::new();
        let mute = (!opts.mic_on).then_some(Control::Mute(true));
        for c in mute.into_iter().chain(early) {
            follow(&mut opts, &c);
            if unless_left(self.control(c, &mut audio, &sink), ctl, &mut later)
                .await
                .is_none()
            {
                // The loop leaves at once.
                later.push_front(Control::Leave);
                break;
            }
        }
        let me = self.s.me.mri.clone();
        // Ours, to tell who is from another organization (the call's own roster entry names it
        // too, when the service sends tenant ids).
        let own_tenant = match self.hub.client.tenant_id().await {
            Ok(t) => Some(t),
            Err(_) => self.roster.get(&me).and_then(|p| p.tenant_id.clone()),
        };
        let started = Instant::now();
        // The service ended the call refusing the video lines we declared: the caller rejoins
        // audio only.
        let mut video_refused = false;
        let (mut in_lobby, mut was_in_call) = (false, false);
        let mut shown: Option<Phase> = None;
        let mut own_hand: Option<bool> = None;
        // Our device's mute state as the roster last showed it (logged on each change).
        let mut shown_mute: Option<ServiceMute> = None;
        // A finished transfer ends the call, and we still leave our leg; so does media that died
        // under us (`lost`), so the call does not keep a dead leg of ours.
        let (mut hang_up, mut lost) = (false, false);
        let (share_tx, mut share_rx) = mpsc::unbounded_channel();
        let (camera_tx, mut camera_rx) = mpsc::unbounded_channel();
        // Our re-offers' requests run off the loop; their results come back here.
        let (posted_tx, mut posted_rx) = mpsc::unbounded_channel();
        // Who the roster leaves unlabelled is looked up once per person (profile lookups run
        // off the loop and come back here).
        let (standing_tx, mut standing_rx) = mpsc::unbounded_channel::<Vec<Profile>>();
        let mut standing: HashMap<String, Standing> = HashMap::new();
        let mut standing_asked: HashSet<String> = HashSet::new();
        // Joined with the camera on: it starts once the call can send it.
        let mut camera_wanted = opts.camera;
        // Looks each second whether the service took the role-sized subscriptions
        // (`RemoteVideo::check_fallback`).
        let mut video_check = tokio::time::interval(std::time::Duration::from_secs(1));
        video_check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // The roster the call starts with (a meeting join's snapshot; an answered call's, with
        // the updates that came while it was answered) is shown at once, and its people's
        // cameras subscribed: not only after the first change, which may come long after (live
        // 2026-12-06: an answered group call showed nobody until media had connected). The
        // first pass ends at once (`video_check`'s first tick is immediate); a pass cut short
        // (`continue`) leaves it for the next.
        let mut first_pass = true;
        // A meeting join waits so long for its media answer, and gives up early when the calling
        // trouter registers on another address ([`answer_wait`]); the join loop joins again.
        let mut trouter = self.hub.surl_watch();
        let mut no_answer: Option<answer_wait::Why> = None;
        // A 1:1 call, or an answered ring, whose media went away restarts ICE itself and waits a
        // while before it ends as lost ([`reconnect`]); a meeting we joined rejoins instead.
        let mut reconnect = Reconnect::for_call(self.meeting, self.adopted);
        let ended: Option<Ending> = loop {
            let mut roster_changed = first_pass;
            let mut standing_changed = false;
            // The window shows other people, or the same ones at other sizes (it sends a
            // settled view, already coalesced: `view_plan::ViewSend`).
            let mut view_changed = false;
            let move_at = self.rooms.deadline();
            tokio::select! {
                c = next_control(&mut later, ctl) => match c {
                    None | Some(Control::Leave) => break None,
                    Some(Control::Share(options)) => self.share_control(options, &share_tx, &sink).await,
                    Some(Control::Camera(on)) => self.camera_control(on, &camera_tx, &sink).await,
                    Some(Control::Remote(a)) => self.control_action(a, &share_tx, &sink).await,
                    Some(Control::VideoView(view)) => view_changed = self.video.set_view(view),
                    Some(Control::VideoSeen(seen)) => self.video.set_seen(seen),
                    Some(Control::Moderate(m @ Moderate::EndForAll)) => {
                        if unless_left(self.moderate(m, &sink), ctl, &mut later).await != Some(false) {
                            break None;
                        }
                    }
                    Some(c @ (Control::JoinRoom | Control::ReturnToMain)) => {
                        if self.rooms.control(&c) {
                            break None;
                        }
                    }
                    // Its requests (mute, hand, reactions, admit, add, the recorder bot...) can
                    // take a minute and more on a bad network: Leave still goes at once.
                    Some(c) => {
                        follow(&mut opts, &c);
                        if unless_left(self.control(c, &mut audio, &sink), ctl, &mut later).await.is_none() {
                            break None;
                        }
                    }
                },
                // A breakout move's countdown is over: we leave, and the join loop joins next.
                _ = breakout::at(move_at), if move_at.is_some() => {
                    if self.rooms.fire() {
                        break None;
                    }
                }
                Some(m) = share_rx.recv() => self.share_msg(m, &share_tx, &sink).await,
                // The join's media answer never came, or can no longer come: this leg is left,
                // and the join loop joins once more.
                _ = breakout::at(self.answer_wait.deadline()), if self.answer_wait.waiting() => {
                    if let Some(why) = self.answer_wait.expired(std::time::Instant::now()) {
                        tracing::warn!(
                            wait_s = answer_wait::ANSWER_WAIT.as_secs(),
                            "meeting join: no media answer came; leaving this leg"
                        );
                        no_answer = Some(why);
                        break Some(Ending::Over(answer_wait::FAILED.into()));
                    }
                }
                // A 1:1 call's media is away: our next ICE restart is due, or the window is over.
                _ = breakout::at(reconnect.deadline()), if reconnect.active() => {
                    match reconnect.step(Instant::now()) {
                        // Its candidates are gathered again (a TURN allocation on a bad
                        // network can take seconds): Leave still goes at once.
                        reconnect::Step::Restart { attempt, after } => {
                            match unless_left(self.ice_restart(attempt, after, &posted_tx), ctl, &mut later).await {
                                None => break None,
                                Some(Some(id)) => reconnect.sent(id),
                                Some(None) => {}
                            }
                        }
                        reconnect::Step::GiveUp { after } => {
                            tracing::info!(
                                after_ms = after.as_millis() as u64,
                                "reconnect window over"
                            );
                            lost = true;
                            break Some(ending::connection_lost(self.meeting));
                        }
                        reconnect::Step::Wait => {}
                    }
                }
                surl = registered(&mut trouter) => {
                    if self.answer_wait.waiting() {
                        if let Some(why) = self.answer_wait.registered(&surl) {
                            tracing::warn!(
                                "meeting join: the calling trouter registered on a new address before the media answer came; leaving this leg"
                            );
                            no_answer = Some(why);
                            break Some(Ending::Over(answer_wait::FAILED.into()));
                        }
                    } else {
                        // Connected: the call's callbacks were built on the old address.
                        let ours = self.s.callbacks.call("callEnd");
                        match answer_wait::moved_while_connected(&ours, &surl, self.rejoinable) {
                            Some(answer_wait::Moved::Rejoin) => {
                                tracing::warn!(
                                    "the calling trouter registered on a new address during the call; joining again on it"
                                );
                                lost = true;
                                break Some(ending::callbacks_moved(self.meeting));
                            }
                            Some(answer_wait::Moved::Restart) => {
                                tracing::warn!(
                                    "the calling trouter registered on a new address during the call; callbacks moved there, restarting ICE"
                                );
                                let session = self.s.callbacks.session_id().to_owned();
                                self.s.callbacks = calling::signaling::CallbackLinks::new(&surl, &session);
                                match unless_left(self.ice_restart(1, Duration::ZERO, &posted_tx), ctl, &mut later).await {
                                    None => break None,
                                    Some(Some(id)) => tracing::info!(id, "callbacks re-armed by an ICE restart"),
                                    Some(None) => {}
                                }
                            }
                            None => {}
                        }
                    }
                }
                // Role sizes refused or a resized line stalled: the slots go back to the gallery
                // size, re-planned below like a view change.
                _ = video_check.tick() => {
                    view_changed = self.video.check_fallback(std::time::Instant::now());
                }
                Some(frame) = data_rx.recv() => {
                    if let Some(msg) = depacketizer.push(&frame) {
                        if msg.data_id == CONTROL_DATA_ID {
                            // Remote control (UNVERIFIED data id and payload).
                            let m = serde_json::from_slice(&msg.payload).ok().and_then(|v| decode(&v));
                            if let Some(m) = m {
                                self.control_message(m, &sink).await;
                            }
                        } else {
                            for c in captions_of(msg, &self.roster) {
                                sink.send(Event::Caption(c));
                            }
                        }
                    }
                }
                Some(m) = camera_rx.recv() => self.camera_msg(m, &camera_tx, &sink).await,
                Some(p) = posted_rx.recv() => {
                    let (id, inline, failed) = (p.id, matches!(p.result, Ok(Some(_))), p.result.is_err());
                    roster_changed |= self.reoffer_posted(p, &audio, &sink).await;
                    if (inline || failed) && reconnect.settled(id) {
                        if inline {
                            tracing::info!(id, "ice restart answered");
                        } else {
                            tracing::info!(id, "ice restart not sent: the next attempt goes at its time");
                        }
                    }
                }
                Some(found) = standing_rx.recv() => {
                    for p in &found {
                        standing.insert(p.mri.clone(), Standing::from(p));
                    }
                    standing_changed = true;
                }
                heard = speakers_rx.changed(), if speakers_open => match heard {
                    Ok(()) => {
                        let sources = speakers_rx.borrow_and_update().clone();
                        roster_changed |= talk.heard(&self.roster, &sources);
                    }
                    Err(_) => speakers_open = false,
                },
                st = state_rx.recv(), if state_open => match st {
                    // The session answering a media restart may still take over.
                    Some(MediaState::Failed | MediaState::Closed) | None if self.next.is_some() => {
                        tracing::info!(state = ?st, "media lost; waiting for the restarted session");
                        state_open = false;
                        self.link = Link::Disconnected;
                        reconnect.lost(Instant::now());
                    }
                    // A 1:1 call whose media failed inside its reconnect window: webrtc-rs gives
                    // up 25 s after `Disconnected`, our ICE restarts go on until the window ends.
                    Some(MediaState::Failed) if reconnect.waits(Instant::now()) => {
                        let opened = reconnect.lost(Instant::now());
                        tracing::info!(opened, "media failed; still reconnecting");
                        self.link = Link::Disconnected;
                    }
                    Some(MediaState::Failed | MediaState::Closed) | None => {
                        tracing::info!(state = ?st, "media lost");
                        lost = true;
                        break Some(ending::connection_lost(self.meeting));
                    }
                    Some(st) => {
                        tracing::info!(state = ?st, "media state");
                        self.link = link_of(st);
                        let now = Instant::now();
                        if st == MediaState::Disconnected && reconnect.lost(now) {
                            tracing::info!(
                                window_s = reconnect::RECONNECT_WINDOW.as_secs(),
                                "media disconnected; reconnecting"
                            );
                        }
                        if st == MediaState::Connected
                            && let Some(after) = reconnect.back(now)
                        {
                            tracing::info!(after_ms = after.as_millis() as u64, "reconnected");
                        }
                    }
                },
                st = next_state(&mut self.next), if self.next.is_some() => match st {
                    // Connected (ICE and DTLS): it takes over the call's media.
                    Some(MediaState::Connected) => {
                        if let Some(NextMedia { media, events: ev, offer, links, since }) = self.next.take() {
                            let old = std::mem::replace(&mut self.media, media);
                            sender_tx.send_replace(self.media.audio_sender());
                            self.links.0.extend(links.0);
                            tracing::info!(
                                after_ms = since.elapsed().as_millis() as u64,
                                "the restarted media session connected and took over"
                            );
                            // The share was sent on the old session's line.
                            if self.share.stop().await {
                                share::leave_session(&self.ngc, &self.s, &mut self.share).await;
                                sink.send(Event::Error("Screen sharing stopped: the call's media restarted.".into()));
                            }
                            // So was the camera: it comes back on the new session's line (and
                            // is offered there again).
                            camera_wanted |= self.camera.stop(&sink).await;
                            self.reoffers.told.camera = false;
                            self.reoffers.told.share = false;
                            let _ = old.close().await;
                            self.video.negotiated(&self.media, &offer, remote_video::Phase::Restart).await;
                            self.video.show(ev.video, &sink);
                            state_rx = ev.state;
                            state_open = true;
                            speakers_rx = ev.speakers;
                            speakers_open = true;
                            data_rx = ev.data;
                            depacketizer = Depacketizer::default();
                            forwarders.push(forward(play_rx.clone(), audio.held.clone(), ev.audio));
                            self.link = Link::Connected;
                            roster_changed = true;
                            if let Some(after) = reconnect.back(Instant::now()) {
                                tracing::info!(
                                    after_ms = after.as_millis() as u64,
                                    "reconnected on their restarted session"
                                );
                            }
                        }
                    }
                    // It never connected: the call stays on its current session, if that is
                    // still up.
                    Some(MediaState::Failed | MediaState::Closed) | None => {
                        if let Some(n) = self.next.take() {
                            tracing::warn!(
                                state = ?st,
                                after_ms = n.since.elapsed().as_millis() as u64,
                                "the restarted media session failed; the call stays on its current one"
                            );
                            let _ = n.media.close().await;
                        }
                        if !state_open {
                            // A 1:1 call inside its reconnect window: its own session may still
                            // come back (our ICE restarts), so its state is read again.
                            if reconnect.waits(Instant::now()) {
                                state_open = true;
                            } else {
                                lost = true;
                                break Some(ending::connection_lost(self.meeting));
                            }
                        }
                    }
                    Some(st) => tracing::info!(state = ?st, "restarted media session state"),
                },
                p = pushes.recv() => {
                    let Some(p) = p else { break Some(Ending::Over(self.ended_text())) };
                    if self.controller.is_empty()
                        && let Some(c) = conversation_controller(&p.body)
                    {
                        self.controller = c;
                    }
                    let pushed = classify(&p.url, &p.body);
                    // A breakout room's (or the main meeting's) invite, a `replaces` call: a move,
                    // not a ring. Only such a push is read for one, not the call's own callbacks.
                    let replaces = match &pushed {
                        NgcPush::Call { event: CallEvent::Other { event, .. }, .. } => event == "replacement",
                        NgcPush::Call { .. } => false,
                        _ => true,
                    };
                    if replaces && self.rooms.invite(&p.body, &sink) {
                        continue;
                    }
                    let NgcPush::Call { event, .. } = pushed else { continue };
                    // Every callback is logged (kinds, codes and link names; no URL, SDP or id), so
                    // a call the service ends shows what came before the end.
                    tracing::info!(
                        event = %event.summary(),
                        meeting = self.meeting,
                        since_ms = started.elapsed().as_millis() as u64,
                        "call callback"
                    );
                    match event {
                        CallEvent::Accepted { answer, links, keep_alive_interval_s, .. } => {
                            self.links.0.extend(links.0);
                            if let Some(a) = answer {
                                // New lines: the subscriptions follow.
                                roster_changed |= self.apply_answer(&a).await;
                            }
                            self.start_keep_alive(keep_alive_interval_s);
                        }
                        // Applied to the re-offer it answers (by its tag, when it names one); the
                        // answer to one their offer superseded changes nothing.
                        CallEvent::MediaAnswer { answer, links } => {
                            let tag = answer_tag(&p.body);
                            match self.reoffers.answer(tag.as_deref()) {
                                Answered::Pending(sent) => {
                                    if reconnect.settled(sent.id) {
                                        tracing::info!(id = sent.id, "ice restart answered");
                                    }
                                    roster_changed |= self.apply_reoffer(&sent, &answer, &links, &sink).await;
                                }
                                Answered::Superseded(sent) => {
                                    tracing::info!(to = ?sent.to, "answer to a superseded re-offer ignored");
                                }
                                Answered::Unknown => {
                                    tracing::info!(?tag, "answer to none of our re-offers ignored");
                                }
                                Answered::Call => roster_changed |= self.apply_answer(&answer).await,
                            }
                            self.links.0.extend(links.0);
                        }
                        CallEvent::MediaRenegotiation { offer, links } => {
                            // Their offer reached us: the join's callbacks come, and the media
                            // is negotiated on it, answer or not.
                            self.answer_wait.answered();
                            let held = audio.held.load(Ordering::Relaxed);
                            // A restart's session takes over once connected (`next_state` above);
                            // `renegotiate` keeps the links.
                            self.renegotiate(&offer, &links, held, &sink).await;
                            // Admission re-offers the media; we are out of the lobby.
                            in_lobby = false;
                            // The lines may have changed: the subscriptions start over.
                            roster_changed = true;
                        }
                        // Our re-offer refused (a browser that can't answer it: 488/3102
                        // `CallEndReasonMediaAnswerError`), not the call: it goes on, and the
                        // other side's recovery offer comes as `call/mediaRenegotiation`. One their
                        // offer superseded (live 2026-11-23: a resume met a media restart, then was
                        // refused) puts nothing back: the answer to theirs said what it asked for.
                        CallEvent::Rejected(r)
                            if self.reoffers.pending.is_some() || self.reoffers.superseded.is_some() =>
                        {
                            tracing::warn!(code = r.code, sub = r.sub_code, phrase = %r.phrase, "re-offer refused");
                            match self.reoffers.rejected() {
                                Some(Refused::Pending(sent)) => {
                                    // Ours refused (glare, or a peer that can't take it): the
                                    // next attempt waits for its time, theirs goes first.
                                    if reconnect.settled(sent.id) {
                                        tracing::info!(id = sent.id, "ice restart refused: backing off");
                                    }
                                    self.refused(&sent, &audio, &sink).await;
                                }
                                Some(Refused::Superseded(sent)) => tracing::info!(
                                    to = ?sent.to,
                                    "the refused re-offer was one their offer superseded: nothing undone"
                                ),
                                None => {}
                            }
                        }
                        CallEvent::Rejected(r) | CallEvent::Ended(r) => {
                            tracing::info!(
                                code = r.code,
                                sub = r.sub_code,
                                phrase = %r.phrase,
                                "call ended by the service"
                            );
                            // The caller refused our answer (native callers, live 2026-11-25 and
                            // 2026-11-30) or the service could not parse it (a meeting ring,
                            // 2026-12-03): the next repro logs both SDPs, secrets redacted.
                            if answer_refused(r.code, r.sub_code, &r.phrase)
                                && let Some((offer, answer)) = self.media.answered()
                            {
                                tracing::info!(
                                    offer = ?calling::media::sdp::redacted(&offer),
                                    answer = ?calling::media::sdp::redacted(&answer),
                                    "answer refused: the offer and our answer"
                                );
                            }
                            video_refused = fallback::call_refused_video(
                                self.video_lines && !self.declared.is_empty(),
                                &r,
                                started.elapsed(),
                            );
                            // A closed breakout room takes us back to the main meeting.
                            self.rooms.ended(r.sub_code);
                            break Some(ending::by_service(self.meeting, &r));
                        }
                        CallEvent::RosterUpdate(delta) => {
                            let before = self.roster.clone();
                            let changed = self.roster.apply(&delta);
                            roster_changed |= changed;
                            if changed {
                                talk::log_hold(&before, &self.roster, &delta);
                                if let Some(d) = calling::diag::roster_delta(&before, &self.roster) {
                                    tracing::info!("roster: {d}");
                                }
                                // Who the window can show: a group call that shows fewer people
                                // than are in it is told apart in the log (counts only).
                                if before.participants().len() != self.roster.participants().len() {
                                    tracing::info!(
                                        listed = delta["participants"].as_object().map_or(0, |m| m.len()),
                                        people = self.roster.participants().len(),
                                        "roster size changed"
                                    );
                                }
                            }
                            self.bots.roster(&delta);
                            self.step_bots(&sink).await;
                            if self.echo_left() {
                                hang_up = true;
                                break Some(Ending::Over(TEST_CALL_OVER.into()));
                            }
                            if let Some(name) = self.other_left(&before) {
                                hang_up = true;
                                break Some(Ending::Over(ending::left_the_call(&name)));
                            }
                        }
                        CallEvent::ConversationUpdate(body) => {
                            if let Some(snapshot) = roster_snapshot(&body) {
                                let before = self.roster.clone();
                                let changed = self.roster.apply_snapshot(snapshot);
                                roster_changed |= changed;
                                if changed {
                                    talk::log_hold(&before, &self.roster, snapshot);
                                    if let Some(d) = calling::diag::roster_delta(&before, &self.roster) {
                                        tracing::info!("roster: {d}");
                                    }
                                }
                                self.bots.roster(snapshot);
                                if self.echo_left() {
                                    hang_up = true;
                                    break Some(Ending::Over(TEST_CALL_OVER.into()));
                                }
                                if let Some(name) = self.other_left(&before) {
                                    hang_up = true;
                                    break Some(Ending::Over(ending::left_the_call(&name)));
                                }
                            }
                            if let Some(on) = recording_state(&body) {
                                tracing::info!(on, "recording state");
                                sink.send(Event::Recording(on));
                            }
                            if let Some(on) = meeting_locked(&body) {
                                sink.send(Event::Locked(on));
                            }
                            for ev in self.bots.conversation(&body) {
                                // Recording or transcription switched on or off.
                                tracing::info!(event = ?ev, "recorder state");
                                sink.send(ev);
                            }
                            self.step_bots(&sink).await;
                            self.rooms.conversation(&body, &sink);
                        }
                        // Our breakout room opened, closed or changed.
                        CallEvent::Other { event, body, .. } if event == "localParticipantUpdate" => {
                            self.rooms.participant_update(&body, &sink);
                        }
                        // Live reactions (verified live 2026-11-21: a Teams web reaction floats
                        // here with its sender's name; see `controls::parse_reactions`).
                        CallEvent::Other { scope, event, body }
                            if scope == "conversation" && event == "receiveMessage" =>
                        {
                            tracing::debug!(%body, "conversation message");
                            let reactions = parse_reactions(&body);
                            // Our own reaction coming back: the conversation took it and fans it
                            // out (a live check that the other side was sent it too).
                            for r in reactions.iter().filter(|r| r.mri == me) {
                                let reaction = r.reaction.wire_name();
                                tracing::info!(reaction, "own reaction echoed by the conversation");
                            }
                            for r in reactions.into_iter().filter(|r| r.mri != me) {
                                if let Some(name) = reaction_named(r.reaction.wire_name()) {
                                    sink.send(Event::Reaction { mri: r.mri, name });
                                }
                            }
                        }
                        CallEvent::Other { scope, event, body }
                            if scope == "conversation" && is_session_event(&event) =>
                        {
                            self.session_frame(&event, &body, &sink).await;
                        }
                        CallEvent::Other { event, .. } if event == "removeParticipantFailure" => {
                            // A Remove or Deny the service took and then could not do.
                            tracing::info!(action = "remove", "organizer action refused by its callback");
                            sink.send(Event::Error(REMOVE_FAILED.into()));
                        }
                        CallEvent::Other { event, body, .. } if event == "addParticipantFailure" => {
                            // The recorder bot's invitation when one is pending, else a person
                            // from the invite box.
                            let refused = self.bots.bot_refused(&body);
                            if refused.is_empty() {
                                tracing::warn!("adding a person failed");
                                sink.send(Event::Error("Couldn't add that person to the call.".into()));
                            }
                            for ev in refused {
                                sink.send(ev);
                            }
                        }
                        CallEvent::Other { scope, event, body }
                            if scope == "call" && event == "transferCompletion" =>
                        {
                            match parse_transfer_completion(&body) {
                                Some(TransferOutcome::Done) => {
                                    let to = self.transferring.take().unwrap_or_default();
                                    hang_up = true;
                                    break Some(Ending::Over(format!("You transferred the call to {to}.")));
                                }
                                Some(TransferOutcome::Failed { code, sub_code }) => {
                                    tracing::warn!(code, sub_code, "transfer failed");
                                    self.transferring = None;
                                    sink.send(Event::Error("The transfer didn't go through. The call is still on hold.".into()));
                                }
                                None => {}
                            }
                        }
                        CallEvent::MediaAcknowledgement { links } => self.links.0.extend(links.0),
                        CallEvent::Other { event, body, .. } if event == "controlVideoStreaming" => {
                            self.share.sender_control(&body);
                            self.camera.sender_control(&body);
                        }
                        CallEvent::Progress { .. } | CallEvent::Other { .. } => {}
                    }
                }
            }
            if standing_changed && !roster_changed {
                sink.send(Event::Roster(with_self(
                    people(
                        &self.roster,
                        &me,
                        own_tenant.as_deref(),
                        &standing,
                        &talk,
                        &self.video,
                    ),
                    &me,
                    &self.s.me.display_name,
                    self.meeting,
                )));
            }
            // Our own share changes who the stage may show (never our own screen).
            let own_share_changed = self.video.set_own_share(self.share.sharing());
            // Only the view changed: the slots follow it (the roster change below does the same
            // with the view it keeps), and the tiles learn their new slots.
            if view_changed && !roster_changed && !own_share_changed && self.video.subscribes() {
                let spoke = |m: &str| talk.last.get(m).copied().unwrap_or(0);
                self.video
                    .reselect(&self.ngc, &self.s, &self.links, &self.roster, spoke, &sink);
                sink.send(Event::Roster(with_self(
                    people(
                        &self.roster,
                        &me,
                        own_tenant.as_deref(),
                        &standing,
                        &talk,
                        &self.video,
                    ),
                    &me,
                    &self.s.me.display_name,
                    self.meeting,
                )));
            }
            if roster_changed || own_share_changed {
                // A meeting, or a 1:1 call whose media a server took over: its lines carry
                // only what we subscribe to.
                if self.video.subscribes() {
                    let spoke = |m: &str| talk.last.get(m).copied().unwrap_or(0);
                    self.video.reselect(
                        &self.ngc,
                        &self.s,
                        &self.links,
                        &self.roster,
                        spoke,
                        &sink,
                    );
                }
                let presenter = self.video.presenter_changed(&self.roster, &me);
                if let Some(name) = &presenter {
                    tracing::info!(
                        presenting = !name.is_empty(),
                        can_show = self.video.can_show_share(),
                        answered = self.answered,
                        "someone else's share"
                    );
                }
                // Nothing can arrive: say so, instead of a stage that waits for good. Not before
                // the join's media answer is applied (its lines are not known yet): the check
                // is kept and made again once it is.
                if let Some(name) = self
                    .video
                    .check_share_line(presenter.as_deref(), self.answered)
                {
                    tracing::warn!("someone presents, but no sharing line is open to show it");
                    sink.send(Event::Notice(share_unavailable_text(&name)));
                }
                if let Some(name) = presenter {
                    sink.send(Event::Presenter(name));
                }
                sink.send(Event::Roster(with_self(
                    people(
                        &self.roster,
                        &me,
                        own_tenant.as_deref(),
                        &standing,
                        &talk,
                        &self.video,
                    ),
                    &me,
                    &self.s.me.display_name,
                    self.meeting,
                )));
                let unknown: Vec<String> = self
                    .roster
                    .participants()
                    .iter()
                    .filter(|p| p.mri != me && p.mri.starts_with("8:orgid:") && !p.guest)
                    .filter(|p| standing_asked.insert(p.mri.clone()))
                    .map(|p| p.mri.clone())
                    .collect();
                if !unknown.is_empty() {
                    let (hub, tx) = (self.hub.clone(), standing_tx.clone());
                    tokio::spawn(async move {
                        match hub.client.profiles(&unknown).await {
                            Ok(found) => {
                                let _ = tx.send(found);
                            }
                            Err(err) => tracing::debug!(%err, "no profiles for the call's people"),
                        }
                    });
                }
                let seen = service_mute(&self.roster, &me, &self.s.me.endpoint_id);
                if let Some(m) = seen.filter(|_| seen != shown_mute) {
                    tracing::info!(
                        self_muted = m.self_muted,
                        server_muted = m.server_muted,
                        sequence = ?m.sequence,
                        devices = m.devices,
                        signalled_muted = self.controls.muted(),
                        sending_silence = audio.muted.load(Ordering::Relaxed),
                        "mute state as the service shows it"
                    );
                    shown_mute = seen;
                }
                if let Some(p) = self.roster.get(&me) {
                    in_lobby = p.presence == Presence::Lobby;
                    // A join's answer comes once someone admits us: no giving up meanwhile.
                    if self.answer_wait.lobby(in_lobby, std::time::Instant::now()) {
                        tracing::info!(
                            in_lobby,
                            "meeting join: the media answer wait follows the lobby"
                        );
                    }
                    let hand = p.hand.is_some();
                    if own_hand.replace(hand).is_some_and(|h| h != hand) {
                        sink.send(Event::Hand(hand));
                    }
                }
            }
            first_pass = false;
            let can_share = self.link == Link::Connected
                && share::available(&self.media, &self.links, self.declared_lines()).await;
            if let Some((available, sharing)) = self.share.changed(can_share) {
                sink.send(Event::Share { available, sharing });
            }
            // A 1:1 call without a data channel cannot carry control: its choices are hidden.
            let channel =
                remote_control::channel_available(self.meeting, self.media.data_sender().is_some());
            if let Some(ev) = self.control.channel_changed(channel) {
                sink.send(ev);
            }
            if remote_control::wanted() {
                if !self.share.sharing() {
                    // The desktop's input consent was for that share.
                    self.control.set_share(None);
                }
                // Control ends with our share, or with the presenter's.
                let step = self.control.machine.context(&self.control_ctx());
                self.apply_control(step, &sink).await;
                self.control_changed(&sink);
            }
            let can_camera = self.link == Link::Connected
                && camera::available(&self.media, &self.links, self.declared_lines()).await;
            if can_camera && std::mem::take(&mut camera_wanted) {
                self.camera.open(&camera_tx);
            }
            // The other side learns the hold, and a 1:1 call's camera and share, one re-offer at
            // a time.
            self.sync_reoffer(&audio, &posted_tx, &sink).await;
            if let Some((available, on)) = self.camera.changed(can_camera) {
                sink.send(Event::Camera { available, on });
            }
            let phase = live_phase(self.link, in_lobby && self.meeting, was_in_call);
            was_in_call |= phase == Phase::Connected;
            if shown != Some(phase) {
                tracing::info!(
                    from = ?shown,
                    to = ?phase,
                    link = ?self.link,
                    in_lobby,
                    since_ms = started.elapsed().as_millis() as u64,
                    "call phase"
                );
                shown = Some(phase);
                sink.send(match phase {
                    Phase::Lobby => Event::Lobby,
                    Phase::Connected => Event::Connected,
                    Phase::Reconnecting => Event::Reconnecting,
                    _ => Event::Connecting,
                });
            }
        };

        tracing::info!(
            after_s = started.elapsed().as_secs(),
            left_by_us = ended.is_none() || hang_up,
            lost,
            video_refused,
            ?no_answer,
            "call over"
        );
        // We leave (Leave, or a finished transfer): the window already shows the end, so nothing
        // more is sent or played while the leave request runs (it can take seconds on a bad
        // network, and the media below stops only after it).
        if ended.is_none() || hang_up {
            audio.held.store(true, Ordering::Relaxed);
        }
        // A join whose answer never came leaves its leg too: the meeting shows us in it meanwhile.
        let gave_up = no_answer.is_some();
        if ended.is_none() || hang_up || lost || gave_up {
            let leave = self.leave_request();
            // With the network gone the request may hang: the ended screen (or the rejoin) does
            // not wait for it long.
            let wait = if lost || gave_up {
                LOST_LEAVE_WAIT
            } else {
                LEAVE_WAIT
            };
            match tokio::time::timeout(wait, leave).await {
                Ok(Ok(())) => {}
                // The server had already ended the call (the meeting was over, or it dropped
                // us): there is nothing left to leave, and the teardown below is the same.
                Ok(Err(e)) if e.is_call_gone() => {
                    tracing::info!(%e, lost, "leave: the call had already ended");
                }
                Ok(Err(e)) => tracing::warn!(%e, lost, "leave failed"),
                Err(_) => tracing::warn!(lost, "leave timed out"),
            }
        }
        if let Some(k) = self.keep_alive.take() {
            k.abort();
        }
        self.share.stop().await;
        self.control.stop();
        let camera_on = self.camera.stop(&sink).await;
        self.video.stop(&sink);
        audio.stop();
        // The next call (a 1:1 one too) plays its sound.
        calling::audio::set_output_off(false);
        let _ = self.media.close().await;
        if let Some(n) = self.next.take() {
            let _ = n.media.close().await;
        }
        for f in forwarders {
            f.abort();
        }
        self.hub.remove_session(self.s.callbacks.session_id());
        // A breakout move: the join loop joins the room or the main meeting next, with the mic
        // and camera as they are now.
        if let Some(go) = self.rooms.go.take() {
            opts.mic_on = !audio.muted.load(Ordering::Relaxed);
            opts.camera = camera_on || camera_wanted;
            return Outcome::Moved { go, opts };
        }
        // The join loop joins once more, or shows the end ([`answer_wait::next`]).
        if let Some(why) = no_answer {
            opts.mic_on = !audio.muted.load(Ordering::Relaxed);
            opts.camera = camera_on || camera_wanted;
            return Outcome::NoAnswer {
                why,
                opts,
                held: audio.held.load(Ordering::Relaxed),
            };
        }
        match ended {
            None => Outcome::Over,
            Some(_) if video_refused => Outcome::VideoRefused,
            // The join loop rejoins, or shows the end: the mic, devices, sound and camera go as
            // they are now.
            Some(ending @ Ending::Dropped { rejoin: true, .. }) => {
                opts.mic_on = !audio.muted.load(Ordering::Relaxed);
                opts.camera = camera_on || camera_wanted;
                Outcome::Dropped {
                    ending,
                    opts,
                    held: audio.held.load(Ordering::Relaxed),
                }
            }
            Some(ending) => {
                sink.send(Event::Ended(ending.text().to_owned()));
                Outcome::Over
            }
        }
    }
}

/// The next control: those that came while an earlier one ran first, then the channel's.
async fn next_control(
    later: &mut VecDeque<Control>,
    ctl: &mut mpsc::UnboundedReceiver<Control>,
) -> Option<Control> {
    match later.pop_front() {
        Some(c) => Some(c),
        None => ctl.recv().await,
    }
}

/// Runs `work` (a control's requests) while still reading the controls: Leave, or the window
/// gone (the channel closed), drops the work at once and gives `None`; any other control waits
/// in `later`, in order, for the loop. The loop awaited each control's requests before reading
/// the next control, so Leave waited up to a minute and more behind a mute on a bad network.
pub(super) async fn unless_left<T>(
    work: impl Future<Output = T>,
    ctl: &mut mpsc::UnboundedReceiver<Control>,
    later: &mut VecDeque<Control>,
) -> Option<T> {
    tokio::pin!(work);
    loop {
        tokio::select! {
            biased;
            out = &mut work => return Some(out),
            c = ctl.recv() => match c {
                None | Some(Control::Leave) => return None,
                Some(c) => later.push_back(c),
            },
        }
    }
}

/// The calling trouter's address each time it registers (again), the current one first; never
/// resolves once the trouter is gone (or before it started).
async fn registered(w: &mut Option<watch::Receiver<Option<String>>>) -> String {
    loop {
        let Some(rx) = w.as_mut() else {
            return std::future::pending().await;
        };
        if rx.changed().await.is_err() {
            *w = None;
            continue;
        }
        if let Some(surl) = rx.borrow_and_update().clone() {
            return surl;
        }
    }
}

/// How long leaving the call may take once it is over: our own Leave (the window already shows
/// the end; quitting waits for it), and a call whose media died (the network may be down).
const LEAVE_WAIT: Duration = Duration::from_secs(60);
pub(super) const LOST_LEAVE_WAIT: Duration = Duration::from_secs(5);

/// Keeps `opts` as the call has them now, for a rejoin ([`Outcome::Dropped`]): the devices and
/// the sound the window switched to. The mic and the camera are read when the call ends.
pub(super) fn follow(opts: &mut JoinOptions, c: &Control) {
    match c {
        Control::Devices { mic, speaker } => {
            opts.mic = mic.clone();
            opts.speaker = speaker.clone();
        }
        Control::Sound(off) => opts.sound_off = *off,
        _ => {}
    }
}

impl Call {
    /// Our leg's leave request: its `leave` or `callLeg` link, else the conversation controller.
    pub(super) async fn leave_request(&self) -> calling::Result<()> {
        if self.links.get("leave").is_some() || self.links.get("callLeg").is_some() {
            self.ngc.hang_up(&self.s, &self.links).await
        } else {
            self.ngc.leave_controller(&self.s, &self.controller).await
        }
    }

    /// A 1:1 chat's call answered as a participant whose other person left (the roster was
    /// `before`): their name, and the call ends as a 1:1 call does. Never for a meeting.
    pub(super) fn other_left(&self, before: &Roster) -> Option<String> {
        if !self.one_on_one {
            return None;
        }
        let name = ending::other_left(before, &self.roster, &self.s.me.mri)?;
        tracing::info!("the other person left the 1:1 chat's call; it ends");
        Some(name)
    }

    /// Whether Teams' echo bot, once in the roster, has left it: the test call is over and we
    /// hang up, as Teams does (rusty-teams, live).
    pub(super) fn echo_left(&mut self) -> bool {
        let left = self
            .echo
            .bot_left(self.roster.participants().iter().map(|p| p.mri.as_str()));
        if left {
            tracing::info!("test call: the echo bot left, the call ends");
        }
        left
    }
}
