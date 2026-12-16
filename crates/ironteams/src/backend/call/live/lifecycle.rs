use super::*;

impl Call {
    pub(super) fn start_keep_alive(&mut self, interval_s: Option<u64>) {
        if self.keep_alive.is_some() {
            return;
        }
        let (ngc, s, l) = (self.ngc.clone(), self.s.clone(), self.links.clone());
        self.keep_alive = Some(tokio::spawn(async move {
            if let Err(e) = ngc.run_keep_alive(&s, &l, interval_s).await {
                tracing::warn!(%e, "keepAlive stopped");
            }
        }));
    }

    /// Applies the media answer once; true when it was applied now.
    pub(super) async fn apply_answer(&mut self, answer: &SdpBlob) -> bool {
        if self.answered {
            return false;
        }
        match answer.decode() {
            Ok(sdp) => match self.media.set_answer(&sdp).await {
                Ok(()) => {
                    if !self.meeting {
                        let theirs = calling::media::sdp::directions(&sdp);
                        tracing::info!(%theirs, "1:1 media answer applied");
                    }
                    if self.answer_wait.waiting() {
                        tracing::info!("meeting join: its media answer came");
                    }
                    self.answered = true;
                    self.answer_wait.answered();
                    self.video
                        .negotiated(&self.media, &sdp, remote_video::Phase::Join)
                        .await;
                    return true;
                }
                Err(e) => tracing::warn!(%e, "media answer refused"),
            },
            Err(e) => tracing::warn!(%e, "undecodable media answer"),
        }
        false
    }

    /// After a 1:1 answer was applied: our share stops, and says so, when the other side left it
    /// no sharing line (it answered the line with port 0). Without this the call kept saying we
    /// present while nobody could see the screen (live 2026-12-15 13:15 and 14:44). A meeting's
    /// refusal is caught when its update is posted ([`Call::tell_share`]).
    pub(super) async fn check_share_taken(&mut self, sink: &EventSink) {
        if self.meeting || !share::declined(&self.media, self.share.sharing()).await {
            return;
        }
        tracing::warn!("the other side declined our sharing line: the share is stopped");
        self.share.stop().await;
        share::leave_session(&self.ngc, &self.s, &mut self.share).await;
        let name = remote_video::other_name(&self.roster, &self.s.me.mri);
        sink.send(Event::Error(share::cant_see_text(name.as_deref())));
    }

    pub(super) async fn control(&mut self, c: Control, audio: &mut Audio, sink: &EventSink) {
        let (s, links, controller) = (&self.s, &self.links, self.controller.as_str());
        match c {
            Control::Mute(m) => {
                audio.muted.store(m, Ordering::Relaxed);
                if let Err(e) = self
                    .ngc
                    .set_muted(s, links, controller, &mut self.controls, m)
                    .await
                {
                    tracing::warn!(%e, "mute state not published");
                    sink.send(Event::Error(
                        "Others may not see your mute state change.".into(),
                    ));
                }
            }
            Control::RaiseHand => {
                if let Err(e) = self
                    .ngc
                    .raise_hand(s, links, controller, &mut self.controls)
                    .await
                {
                    tracing::warn!(%e, "raise hand failed");
                    sink.send(Event::Error("Couldn't raise your hand.".into()));
                    sink.send(Event::Hand(false));
                }
            }
            Control::LowerHand => {
                let own = self.roster.hand_of(&s.me.mri).map(|h| h.state_id.clone());
                if let Err(e) = self
                    .ngc
                    .lower_hand(s, links, controller, &mut self.controls, own.as_deref())
                    .await
                {
                    tracing::warn!(%e, "lower hand failed");
                    sink.send(Event::Error("Couldn't lower your hand.".into()));
                    sink.send(Event::Hand(true));
                }
            }
            Control::React(name) => match Reaction::parse(name) {
                // The error names the status and the start of the service's answer.
                Some(r) => {
                    if let Err(e) = self.ngc.send_reaction(s, links, controller, r).await {
                        tracing::warn!(%e, "reaction not sent");
                        sink.send(Event::Error("Couldn't send your reaction.".into()));
                    }
                }
                None => tracing::warn!(name, "reaction not sent: not a live reaction"),
            },
            Control::Devices { mic, speaker } => {
                if let Err(e) = audio.start(mic.as_deref(), speaker.as_deref()).await {
                    sink.send(Event::Error(format!("Audio device: {e:#}")));
                }
            }
            // Share and Camera are handled by the run loop, which owns their channels; so are the
            // breakout moves.
            Control::Share(_)
            | Control::Camera(_)
            | Control::Remote(_)
            | Control::JoinRoom
            | Control::ReturnToMain
            | Control::Leave => {}
            // Before the call runs (an early control): kept for the first subscriptions.
            Control::VideoView(view) => {
                self.video.set_view(view);
            }
            Control::VideoSeen(seen) => self.video.set_seen(seen),
            Control::Captions(_)
            | Control::CaptionLanguage { .. }
            | Control::CaptionTranslation(_)
            | Control::Recording(_)
            | Control::Transcription(_) => {
                self.bots.ask(&c);
                self.step_bots(sink).await;
            }
            // Our side goes silent at once; the re-offer goes from the run loop, one at a time
            // ([`Call::sync_reoffer`]), once the media is not moving to a new session.
            Control::Hold(on) => {
                tracing::info!(on, "hold");
                audio.held.store(on, Ordering::Relaxed);
                self.camera.set_held(on);
            }
            Control::Sound(off) => calling::audio::set_output_off(off),
            // The keys are not logged: they can be a PIN.
            Control::Dtmf(keys) => {
                if let Err(e) = self.media.send_dtmf(&keys) {
                    tracing::warn!(%e, "keypad tones not sent");
                    sink.send(Event::Error(
                        "Couldn't send the keypad tones: this call doesn't take them.".into(),
                    ));
                }
            }
            Control::AddPerson { mri, name, thread } => {
                if let Err(e) = self
                    .ngc
                    .add_participant(s, links, controller, &mri, &name, thread.as_deref())
                    .await
                {
                    tracing::warn!(%e, "add person failed");
                    sink.send(Event::Error(format!("Couldn't add {name} to the call.")));
                }
            }
            Control::Admit { mri, name } => self.admit(&[(mri, name)], sink).await,
            Control::AdmitAll => {
                let waiting: Vec<(String, String)> = self
                    .roster
                    .participants()
                    .iter()
                    .filter(|p| p.presence == Presence::Lobby)
                    .map(|p| (p.mri.clone(), p.display_name.clone()))
                    .collect();
                self.admit(&waiting, sink).await;
            }
            // End meeting is the run loop's: the call is over once it went.
            Control::Moderate(m) => {
                self.moderate(m, sink).await;
            }
            Control::Transfer { mri, name } => match self.ngc.transfer(s, links, &mri).await {
                Ok(()) => self.transferring = Some(name),
                Err(e) => {
                    tracing::warn!(%e, "transfer failed");
                    sink.send(Event::Error(format!(
                        "Couldn't transfer the call to {name}."
                    )));
                }
            },
        }
    }

    /// Lets these people in from the lobby, one `admit` each (the service's `admitAll` leaves
    /// anonymous guests waiting). The first refusal stops and shows as the call's error.
    pub(super) async fn admit(&self, people: &[(String, String)], sink: &EventSink) {
        let (s, links, controller) = (&self.s, &self.links, self.controller.as_str());
        for (mri, name) in people {
            if let Err(e) = self.ngc.admit(s, links, controller, mri, name).await {
                tracing::warn!(%e, "admit failed");
                sink.send(Event::Error(if people.len() > 1 {
                    "Couldn't admit everyone from the lobby.".into()
                } else {
                    format!("Couldn't admit {name}.")
                }));
                return;
            }
        }
    }

    /// Lets the recorder bot's side send what it can now.
    pub(super) async fn step_bots(&mut self, sink: &EventSink) {
        let (s, links, controller) = (&self.s, &self.links, self.controller.as_str());
        self.bots.step(&self.ngc, s, links, controller, sink).await;
    }

    /// Puts back what our refused re-offer `sent` changed (`call/rejection`, or its request
    /// failed): webrtc-rs's pending offer is rolled back, so the session can answer the other
    /// side's next offer, and each hold, camera or share change it carried is undone. The call
    /// goes on. What the other side is taken to know is set by [`Reoffers::rejected`] or
    /// [`Reoffers::returned`].
    pub(super) async fn refused(&mut self, sent: &Sent, audio: &Audio, sink: &EventSink) {
        if let Err(e) = self.media.rollback_offer().await {
            tracing::warn!(%e, "refused re-offer not rolled back");
        }
        for change in sent.changes() {
            match change {
                Reoffer::Hold(on) => {
                    audio.held.store(!on, Ordering::Relaxed);
                    self.camera.set_held(!on);
                }
                // Refused either way: not offered again (the camera stays off, or stopped).
                Reoffer::Camera(true) => {
                    self.camera.stop(sink).await;
                }
                Reoffer::Share(true) => {
                    self.share.stop().await;
                    share::leave_session(&self.ngc, &self.s, &mut self.share).await;
                }
                Reoffer::Camera(false) | Reoffer::Share(false) => {}
            }
            for ev in change.refused() {
                sink.send(ev);
            }
        }
    }

    /// Applies the answer to our hold or resume re-offer `ours` (or one said while held), with our
    /// directions mirrored back so the media keeps running locally, and acknowledges it.
    pub(super) async fn apply_reoffer_answer(
        &mut self,
        answer: &SdpBlob,
        ours: &str,
        links: &Links,
        sink: &EventSink,
    ) {
        let applied = match answer.decode() {
            Ok(sdp) => {
                tracing::info!(
                    theirs = %calling::media::sdp::directions(&sdp),
                    transport = %calling::media::sdp::transport_summary(&sdp),
                    "1:1 hold answer"
                );
                self.media
                    .set_answer(&keep_media_running(&sdp, ours))
                    .await
                    .map_err(anyhow::Error::from)
            }
            Err(e) => Err(anyhow::Error::from(e)),
        };
        if let Err(e) = applied {
            tracing::warn!("hold answer not applied: {e:#}");
            sink.send(Event::Error("The call's media update was refused.".into()));
            return;
        }
        if let Some(url) = links.get("mediaAcknowledgement")
            && let Err(e) = self.ngc.acknowledge_media(&self.s, url).await
        {
            tracing::warn!(%e, "media answer not acknowledged");
        }
    }
}
