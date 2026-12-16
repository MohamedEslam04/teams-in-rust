use super::*;

#[test]
fn prejoin_then_join_then_lobby_then_connected() {
    let t0 = Instant::now();
    let mut m = ready();
    assert_eq!(m.phase, Phase::PreJoin);
    assert!(m.mic_on);
    m.mic_on = false;
    let (target, opts) = m.joining().unwrap();
    assert_eq!(target, JoinTarget::Link("l".into()));
    assert_eq!(opts.name, "Me");
    assert!(!opts.mic_on);
    assert_eq!(opts.mic.as_deref(), Some("mic-builtin"));
    assert_eq!(m.phase, Phase::Connecting);
    assert!(m.muted, "joining with the mic off joins muted");
    assert!(m.joining().is_none(), "join runs once");

    assert!(m.apply(Event::Lobby, t0));
    assert_eq!(m.phase, Phase::Lobby);
    // The admit re-offer: connecting again, then connected.
    assert!(m.apply(Event::Connecting, t0));
    assert!(m.apply(Event::Connected, t0));
    assert_eq!(m.phase, Phase::Connected);
    assert_eq!(m.data(t0 + Duration::from_secs(65)).timer, "01:05");
}

#[test]
fn reconnecting_only_from_connected_and_the_timer_keeps_running() {
    let t0 = Instant::now();
    let mut m = ready();
    m.joining();
    assert!(!m.apply(Event::Reconnecting, t0), "not before connecting");
    m.apply(Event::Connected, t0);
    assert!(m.apply(Event::Reconnecting, t0 + Duration::from_secs(5)));
    assert_eq!(m.phase, Phase::Reconnecting);
    assert!(
        !m.apply(Event::Connecting, t0),
        "a reconnect is not a new join"
    );
    m.apply(Event::Connected, t0 + Duration::from_secs(9));
    assert_eq!(m.connected_at, Some(t0));
    assert_eq!(m.data(t0 + Duration::from_secs(3700)).timer, "1:01:40");
}

#[test]
fn leave_ends_the_call_and_close_and_rejoin_follow() {
    let t0 = Instant::now();
    let mut m = ready();
    m.joining();
    m.apply(Event::Connected, t0);
    m.hand = true;
    assert!(m.leave(t0 + Duration::from_secs(30)));
    assert_eq!(m.phase, Phase::Ended);
    assert_eq!(m.ended, YOU_LEFT_MEETING);
    assert!(!m.hand);
    let d = m.data(t0 + Duration::from_secs(99));
    assert_eq!((d.phase, d.timer.as_str()), ("ended", "00:30"));
    assert!(
        !m.apply(Event::Connected, t0),
        "a stale event after the end"
    );
    assert!(!m.leave(t0));
    assert!(m.rejoin(devices()));
    assert_eq!(m.phase, Phase::PreJoin);
    assert!(m.cancel());
    assert_eq!(m.phase, Phase::Idle);
    assert!(!m.close());
}

#[test]
fn the_service_ending_the_call_shows_why() {
    let mut m = ready();
    m.joining();
    assert!(m.apply(Event::Ended("The meeting ended.".into()), Instant::now()));
    assert_eq!(m.data(Instant::now()).ended, "The meeting ended.");
    assert_eq!(m.duration, None, "never connected");
    assert!(m.close());
    assert_eq!(m.data(Instant::now()).phase, "");
}

#[test]
fn a_second_join_is_refused_while_a_call_runs() {
    let mut m = ready();
    m.joining();
    let r = m.prejoin(
        meeting(),
        JoinTarget::Chat("19:x".into()),
        String::new(),
        devices(),
    );
    assert_eq!(r, Err(ALREADY_IN_CALL));
    assert_eq!(m.phase, Phase::Connecting);
    assert_eq!(m.error, ALREADY_IN_CALL);
    assert!(!m.adopted(meeting(), devices(), Instant::now()));
}

#[test]
fn share_is_asked_only_in_a_call_that_can_share_and_follows_the_driver() {
    let mut m = ready();
    let sharp = ShareOptions::default();
    assert_eq!(m.toggle_share(sharp), None, "not on the pre-join screen");
    m.joining();
    assert_eq!(m.toggle_share(sharp), None, "no sharing line negotiated");
    let now = Instant::now();
    assert!(m.apply(
        Event::Share {
            available: true,
            sharing: false
        },
        now
    ));
    assert_eq!(m.toggle_share(sharp), Some(Control::Share(Some(sharp))));
    // What the picker chose goes to the driver.
    let chosen = ShareOptions {
        source: ShareSource::Window,
        motion: true,
    };
    assert_eq!(m.toggle_share(chosen), Some(Control::Share(Some(chosen))));
    assert!(!m.sharing, "the picker may still be cancelled");
    m.apply(
        Event::Share {
            available: true,
            sharing: true,
        },
        now,
    );
    assert_eq!(
        m.toggle_share(chosen),
        Some(Control::Share(None)),
        "stopping needs no options"
    );
    assert!(m.data(now).sharing && m.data(now).can_share);
    m.leave(now);
    assert!(!m.sharing && !m.can_share);
    assert_eq!(m.toggle_share(sharp), None);
}

/// A share whose picture turns black (protected video) says so once in the notice bar; the
/// note goes when the picture shows again or the share ends, and never takes another note away.
#[test]
fn a_hidden_shared_picture_is_noted_until_it_shows_again_or_the_share_ends() {
    let now = Instant::now();
    let mut m = ready();
    m.joining();
    let sharing = |on| Event::Share {
        available: true,
        sharing: on,
    };
    m.apply(sharing(true), now);
    assert!(m.apply(Event::ShareHidden(true), now));
    assert_eq!(m.notice, SHARE_HIDDEN_NOTICE);
    assert!(!m.apply(Event::ShareHidden(true), now), "said once");
    assert!(m.apply(Event::ShareHidden(false), now));
    assert_eq!(m.notice, "");
    // Shown again when the picture shows something else: another note stays.
    m.apply(Event::Notice("Joined with audio.".into()), now);
    assert!(!m.apply(Event::ShareHidden(false), now));
    assert_eq!(m.notice, "Joined with audio.");
    // The share ends: its note goes with it.
    m.apply(Event::ShareHidden(true), now);
    m.apply(sharing(false), now);
    assert_eq!(m.notice, "");
}

#[test]
fn the_camera_is_chosen_before_joining_and_follows_the_driver_in_a_call() {
    let mut m = ready();
    assert_eq!(m.toggle_camera(), None);
    assert!(m.prejoin_camera && m.data(Instant::now()).prejoin_camera);
    let (_, opts) = m.joining().unwrap();
    assert!(opts.camera, "the driver starts it once it can");
    assert_eq!(m.toggle_camera(), None, "no video line negotiated");
    let now = Instant::now();
    assert!(m.apply(
        Event::Camera {
            available: true,
            on: false
        },
        now
    ));
    assert_eq!(m.toggle_camera(), Some(Control::Camera(true)));
    assert!(!m.camera, "the portal may still refuse");
    m.apply(
        Event::Camera {
            available: true,
            on: true,
        },
        now,
    );
    assert_eq!(m.toggle_camera(), Some(Control::Camera(false)));
    assert!(m.data(now).camera && m.data(now).can_camera);
    m.leave(now);
    assert!(!m.camera && !m.can_camera);
    assert_eq!(m.toggle_camera(), None);
}

#[test]
fn remote_control_is_on_by_default_with_a_kill_switch_and_its_commands_parse() {
    // Nothing to set: it is on.
    assert!(remote_control_wanted_by(None));
    assert!(remote_control_wanted_by(Some("".as_ref())));
    assert!(remote_control_wanted_by(Some("1".as_ref())));
    // The kill switch, in any case and with spaces.
    for off in ["0", "false", "FALSE", "No", "off", " 0 "] {
        assert!(!remote_control_wanted_by(Some(off.as_ref())), "{off:?}");
    }
    assert_eq!(
        CallCmd::parse("control-request", ""),
        Some(CallCmd::Control(ControlAction::Request))
    );
    assert_eq!(
        CallCmd::parse("control-allow", ""),
        Some(CallCmd::Control(ControlAction::Answer(true)))
    );
    assert_eq!(CallCmd::parse("control-give", ""), None);
    assert_eq!(
        CallCmd::parse("control-input", "move 0.5 1.7"),
        Some(CallCmd::Control(ControlAction::Input(ControlInput::Move {
            x: 5000,
            y: 10000
        })))
    );
    assert_eq!(
        ControlInput::parse("down 1"),
        Some(ControlInput::Button {
            button: 1,
            pressed: true
        })
    );
    assert_eq!(
        ControlInput::parse("scroll 0 -40.4"),
        Some(ControlInput::Scroll { dx: 0, dy: -40 })
    );
    assert_eq!(
        ControlInput::parse("key-up  "),
        Some(ControlInput::Key {
            text: " ".into(),
            pressed: false
        }),
        "the space key"
    );
    assert_eq!(ControlInput::parse("key-down"), None);
    assert_eq!(ControlInput::parse("move 0.5"), None);
    assert_eq!(ControlInput::parse("move NaN 0"), None);
    assert_eq!(ControlInput::parse("jump"), None);
}

#[test]
fn give_control_names_the_person_and_the_banner_follows_the_driver() {
    let now = Instant::now();
    let mut m = CallModel::default();
    assert_eq!(m.remote_control(ControlAction::TakeBack), None, "no call");
    m.adopted(
        CallKind::Direct {
            peer_name: "Ada".into(),
            chat_id: String::new(),
        },
        Devices::default(),
        now,
    );
    m.apply(
        Event::Roster(vec![Person {
            mri: "8:a".into(),
            name: "Ada".into(),
            ..Default::default()
        }]),
        now,
    );
    let give = |mri: &str| ControlAction::Give {
        mri: mri.into(),
        name: String::new(),
    };
    assert_eq!(
        m.remote_control(give("8:a")),
        Some(Control::Remote(ControlAction::Give {
            mri: "8:a".into(),
            name: "Ada".into()
        }))
    );
    assert_eq!(m.remote_control(give("8:nobody")), None);
    assert!(m.apply(
        Event::Control {
            mode: "controlled",
            name: "Ada".into()
        },
        now
    ));
    assert_eq!(m.data(now).control_mode, "controlled");
    assert_eq!(m.data(now).control_name, "Ada");
    m.leave(now);
    assert_eq!(m.data(now).control_mode, "");
}

/// Audit 2026-12-16: a 1:1 call without a data channel cannot carry remote control, so its
/// choices are hidden (never shown dead); a meeting, or a call with a data channel, keeps them.
#[test]
fn remote_control_is_hidden_in_a_call_with_no_way_to_carry_it() {
    assert!(remote_control::channel_available(true, false), "a meeting");
    assert!(
        remote_control::channel_available(false, true),
        "a data channel"
    );
    assert!(
        !remote_control::channel_available(false, false),
        "a 1:1 call"
    );

    let now = Instant::now();
    let mut m = ready();
    m.joining().unwrap();
    // Until told otherwise the choices follow the switch alone.
    assert_eq!(m.data(now).remote_control, remote_control_wanted());
    assert!(m.apply(Event::ControlChannel(false), now));
    assert!(!m.data(now).remote_control, "hidden");
    assert!(!m.apply(Event::ControlChannel(false), now), "said once");
    assert!(m.apply(Event::ControlChannel(true), now));
    assert_eq!(m.data(now).remote_control, remote_control_wanted());

    // The call tells the window once, and again only when it changes.
    let mut rc = remote_control::RemoteControl::default();
    assert_eq!(
        rc.channel_changed(false),
        Some(Event::ControlChannel(false))
    );
    assert_eq!(rc.channel_changed(false), None);
    assert_eq!(rc.channel_changed(true), Some(Event::ControlChannel(true)));
}

#[test]
fn the_presenter_follows_the_driver_and_clears_when_the_call_ends() {
    let mut m = ready();
    m.joining().unwrap();
    let now = Instant::now();
    assert!(m.apply(Event::Presenter("Ada".into()), now));
    assert!(!m.apply(Event::Presenter("Ada".into()), now), "no change");
    assert_eq!(m.data(now).presenter, "Ada");
    assert!(m.apply(Event::Presenter(String::new()), now));
    assert_eq!(m.data(now).presenter, "");
    m.apply(Event::Presenter("Bo".into()), now);
    m.leave(now);
    assert_eq!(m.data(now).presenter, "");
}

#[test]
fn no_one_else_presents_while_we_share() {
    let mut m = ready();
    m.joining().unwrap();
    let now = Instant::now();
    m.apply(Event::Presenter("Ada".into()), now);
    m.apply(
        Event::Share {
            available: true,
            sharing: true,
        },
        now,
    );
    assert_eq!(m.data(now).presenter, "", "our share is not Ada's");
    m.apply(
        Event::Share {
            available: true,
            sharing: false,
        },
        now,
    );
    assert_eq!(m.data(now).presenter, "Ada");
}

#[test]
fn camera_commands_parse() {
    assert_eq!(CallCmd::parse("camera", ""), Some(CallCmd::ToggleCamera));
    assert_eq!(
        CallCmd::parse("prejoin-camera", "on"),
        Some(CallCmd::PrejoinCamera(true))
    );
    assert_eq!(
        CallCmd::parse("prejoin-camera", "off"),
        Some(CallCmd::PrejoinCamera(false))
    );
}

/// A voice message or a dictation mutes a call whose microphone is on and unmutes it at its end;
/// a call already muted, a mute the user changed meanwhile, or a call that ended stay as they are.
#[test]
fn a_recording_mutes_the_call_until_it_ends() {
    let mut m = ready();
    assert_eq!(m.mute_for_recording(), None, "not in a call");
    m.joining();
    m.muted = false;
    assert_eq!(m.mute_for_recording(), Some(true));
    assert!(m.muted);
    assert_eq!(m.unmute_after_recording(), Some(false));
    assert!(!m.muted);
    assert_eq!(m.unmute_after_recording(), None, "once");

    // Muted already: the recording leaves it muted.
    m.muted = true;
    assert_eq!(m.mute_for_recording(), None);
    assert_eq!(m.unmute_after_recording(), None);
    assert!(m.muted);

    // The user unmutes (or mutes again) while recording: their choice stays.
    m.muted = false;
    assert_eq!(m.mute_for_recording(), Some(true));
    assert_eq!(m.toggle_mute(), Some(false));
    assert_eq!(m.unmute_after_recording(), None);
    assert!(!m.muted);
    assert_eq!(m.mute_for_recording(), Some(true));
    assert_eq!(m.toggle_mute(), Some(false));
    assert_eq!(m.toggle_mute(), Some(true));
    assert_eq!(m.unmute_after_recording(), None);
    assert!(m.muted);

    // Push to talk while recording: held it speaks, released it mutes again, and the end of the
    // recording still unmutes.
    m.muted = false;
    assert_eq!(m.mute_for_recording(), Some(true));
    assert_eq!(m.push_to_talk(true), Some(false));
    assert_eq!(m.push_to_talk(false), Some(true));
    assert_eq!(m.unmute_after_recording(), Some(false));

    // A new call never inherits the old call's recording mute.
    m.muted = false;
    assert_eq!(m.mute_for_recording(), Some(true));
    let mut next = ready();
    next.muted_for_recording = m.muted_for_recording;
    next.mic_on = false;
    next.joining();
    assert_eq!(next.unmute_after_recording(), None);
    assert!(next.muted);
}

/// Push to talk (Teams' "Keyboard shortcut to unmute", hold Ctrl+Space): pressed while muted it
/// unmutes, released it mutes again, as a normal toggle would signal; key repeat sends one unmute.
#[test]
fn push_to_talk_unmutes_while_held() {
    let mut m = ready();
    assert_eq!(m.push_to_talk(true), None, "not in a call");
    m.joining();
    m.muted = true;
    assert_eq!(m.push_to_talk(true), Some(false));
    assert!(!m.muted);
    assert_eq!(m.push_to_talk(true), None, "key repeat");
    assert_eq!(m.push_to_talk(false), Some(true));
    assert!(m.muted);
    assert_eq!(m.push_to_talk(false), None, "released already");
    // Not muted: the key does nothing, and its release leaves the mic open.
    m.muted = false;
    assert_eq!(m.push_to_talk(true), None);
    assert_eq!(m.push_to_talk(false), None);
    assert!(!m.muted);
    // The mute button while held: the click wins, the release changes nothing.
    m.muted = true;
    assert_eq!(m.push_to_talk(true), Some(false));
    assert_eq!(m.toggle_mute(), Some(true));
    assert_eq!(m.push_to_talk(false), None);
    assert!(m.muted);
    assert_eq!(
        CallCmd::parse("ptt", "down"),
        Some(CallCmd::PushToTalk(true))
    );
    assert_eq!(
        CallCmd::parse("ptt", "up"),
        Some(CallCmd::PushToTalk(false))
    );
}

#[test]
fn controls_toggle_only_in_a_call() {
    let mut m = ready();
    assert_eq!(m.toggle_mute(), None);
    assert!(
        !m.mic_on,
        "on the pre-join screen mute flips the mic choice"
    );
    assert_eq!(m.toggle_hand(), None);
    m.mic_on = true;
    m.joining();
    assert_eq!(m.toggle_mute(), Some(true));
    assert_eq!(m.toggle_mute(), Some(false));
    assert_eq!(m.toggle_hand(), Some(true));
    assert_eq!(m.toggle_hand(), Some(false));
    assert_eq!(m.pick_device(true, 0), None, "already picked");
    assert_eq!(m.pick_device(true, 9), None, "no such device");
    assert_eq!(
        m.pick_device(false, 1),
        Some(Control::Devices {
            mic: Some("mic-builtin".into()),
            speaker: Some("spk-usb".into())
        })
    );
}

#[test]
fn the_self_preview_never_sends_and_apply_turns_the_video_on() {
    // Pre-join: the preview is the camera shown to us; Apply flips the switch we join with.
    let mut m = ready();
    assert!(m.set_video_preview(true));
    assert!(!m.set_video_preview(true), "no change");
    assert!(!m.prejoin_camera, "a preview is not the camera switch");
    assert_eq!(m.apply_video(), None);
    assert!(m.prejoin_camera && !m.video_preview);

    // In a call that can send video: Apply asks the driver, a preview asks nothing.
    let mut m = ready();
    m.joining();
    m.apply(Event::Connected, Instant::now());
    m.apply(
        Event::Camera {
            available: true,
            on: false,
        },
        Instant::now(),
    );
    assert!(m.set_video_preview(true));
    assert_eq!(m.apply_video(), Some(Control::Camera(true)));
    assert!(!m.video_preview, "the preview lets go of the camera first");
    // Once it is on there is nothing more to turn on; turning it on by the toolbar ends a preview.
    m.apply(
        Event::Camera {
            available: true,
            on: true,
        },
        Instant::now(),
    );
    assert_eq!(m.apply_video(), None);
    m.camera = false;
    m.set_video_preview(true);
    assert_eq!(m.toggle_camera(), Some(Control::Camera(true)));
    assert!(!m.video_preview);

    // Joining ends a preview left running on the pre-join screen.
    let mut m = ready();
    m.set_video_preview(true);
    m.joining();
    assert!(!m.video_preview);
}

#[test]
fn the_audio_devices_open_again_only_in_a_call() {
    let mut m = ready();
    assert_eq!(m.refresh_audio(), None, "nothing runs before joining");
    m.joining();
    assert_eq!(
        m.refresh_audio(),
        Some(Control::Devices {
            mic: Some("mic-builtin".into()),
            speaker: Some("spk-builtin".into())
        })
    );
    assert_eq!(
        CallCmd::parse("audio-refresh", ""),
        Some(CallCmd::AudioRefresh)
    );
    assert_eq!(
        CallCmd::parse("video-preview", "on"),
        Some(CallCmd::VideoPreview(true))
    );
    assert_eq!(
        CallCmd::parse("video-preview", "off"),
        Some(CallCmd::VideoPreview(false))
    );
    assert_eq!(CallCmd::parse("video-apply", ""), Some(CallCmd::VideoApply));
    assert_eq!(
        CallCmd::parse("computer-sound", "on"),
        Some(CallCmd::ComputerSound(true))
    );
    assert_eq!(
        CallCmd::parse("computer-sound", "off"),
        Some(CallCmd::ComputerSound(false))
    );
}

#[test]
fn photos_are_looked_up_by_mri_for_the_people_who_have_one() {
    let px = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(2, 2);
    let looked: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let found = photos(
        ["8:example-ada", "", "8:example-bo", "8:example-ada"],
        |mri| {
            looked.lock().unwrap().push(mri.to_owned());
            (mri == "8:example-ada").then(|| px.clone())
        },
    );
    assert_eq!(found.keys().collect::<Vec<_>>(), ["8:example-ada"]);
    assert_eq!(
        *looked.lock().unwrap(),
        ["8:example-ada", "8:example-bo"],
        "no MRI is not looked up, nobody twice"
    );
}

#[test]
fn the_roster_shows_our_own_state_and_the_lobby_last() {
    let t0 = Instant::now();
    let mut m = ready();
    m.joining();
    m.apply(Event::Connected, t0);
    let p = |name: &str, lobby, me| Person {
        name: name.into(),
        lobby,
        me,
        ..Default::default()
    };
    m.apply(
        Event::Roster(vec![
            p("Guest", true, false),
            p("Me", false, true),
            p("Ada", false, false),
        ]),
        t0,
    );
    m.toggle_mute();
    m.toggle_hand();
    let d = m.data(t0);
    let names: Vec<&str> = d.people.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Me", "Ada", "Guest"]);
    assert!(d.people[0].muted && d.people[0].hand);
    assert_eq!((d.in_call, d.in_lobby), (2, 1));
    assert!(!m.apply(Event::Recording(false), t0));
    assert!(m.apply(Event::Recording(true), t0));
    assert!(m.data(t0).recording);
}

#[test]
fn head_start_is_the_server_start_before_our_join() {
    let joined = 1_795_000_000_000;
    let min = 60_000;
    let ran = |start| head_start(start, joined);
    assert_eq!(ran(Some(joined - 21 * min)), Duration::from_secs(21 * 60));
    assert_eq!(ran(None), Duration::ZERO, "no server time: the join time");
    assert_eq!(ran(Some(joined)), Duration::ZERO);
    assert_eq!(
        ran(Some(joined + 5 * min)),
        Duration::ZERO,
        "a start after our join is clock skew"
    );
    assert_eq!(
        ran(Some(joined - 23 * 3600 * 1000)),
        Duration::from_secs(23 * 3600)
    );
    assert_eq!(
        ran(Some(joined - 25 * 3600 * 1000)),
        Duration::ZERO,
        "too old to be this meeting's"
    );
    assert_eq!(ran(Some(i64::MIN)), Duration::ZERO, "no overflow");
}

#[test]
fn the_timer_counts_the_meetings_head_start() {
    let t0 = Instant::now();
    let mut m = ready();
    m.joining();
    m.apply(Event::Connected, t0);
    m.head_start = Duration::from_secs(21 * 60);
    assert_eq!(m.data(t0 + Duration::from_secs(5)).timer, "21:05");
    assert!(m.leave(t0 + Duration::from_secs(30)));
    let d = m.data(t0 + Duration::from_secs(99));
    // "Call duration" on the ended screen is how long we were in it, not the meeting's age.
    assert_eq!((d.phase, d.timer.as_str()), ("ended", "00:30"));
    assert_eq!(m.duration, Some(Duration::from_secs(30)), "our own time");
}

#[test]
fn the_meeting_chat_is_where_its_start_is_looked_up() {
    let mut m = ready();
    assert_eq!(m.meeting_chat().as_deref(), Some("19:c"));
    m.chat_id.clear();
    assert_eq!(m.meeting_chat(), None, "a link with no thread");
    m.target = Some(JoinTarget::Chat("19:meeting_x@thread.v2".into()));
    assert_eq!(m.meeting_chat().as_deref(), Some("19:meeting_x@thread.v2"));
    m.target = Some(JoinTarget::Link(
        "https://teams.microsoft.com/l/meetup-join/19%3ameeting_y%40thread.v2/0?context=%7b%7d"
            .into(),
    ));
    assert_eq!(m.meeting_chat().as_deref(), Some("19:meeting_y@thread.v2"));
    m.target = Some(JoinTarget::Code {
        id: "1".into(),
        passcode: "p".into(),
    });
    assert_eq!(m.meeting_chat(), None);
    m.kind = CallKind::Direct {
        peer_name: "N".into(),
        chat_id: "19:d".into(),
    };
    m.chat_id = "19:d".into();
    assert_eq!(m.meeting_chat(), None, "a 1:1 call has no meeting start");
}

#[test]
fn the_next_meeting_starts_with_the_mic_and_camera_as_last_left_on_pre_join() {
    let mut m = ready();
    assert!(
        m.mic_on && !m.prejoin_camera,
        "first time: mic on, camera off"
    );
    // The user mutes and turns the camera on before joining, then joins and leaves.
    assert_eq!(m.toggle_mute(), None);
    assert_eq!(m.toggle_camera(), None);
    m.joining().unwrap();
    m.apply(Event::Connected, Instant::now());
    // Unmuting in the call is not the pre-join choice.
    m.toggle_mute();
    m.leave(Instant::now());
    m.close();
    m.prejoin(
        meeting(),
        JoinTarget::Link("l2".into()),
        "19:d".into(),
        devices(),
    )
    .unwrap();
    assert!(!m.mic_on, "joins muted again");
    assert!(m.prejoin_camera, "with the camera on again");
    assert!(!m.data(Instant::now()).prejoin_mic);

    // "Don't use audio" turns the mic off for this join only.
    m.toggle_mute();
    assert!(m.mic_on);
    m.prejoin_audio(false);
    assert!(!m.mic_on);
    m.cancel();
    m.prejoin(
        meeting(),
        JoinTarget::Link("l3".into()),
        "19:e".into(),
        devices(),
    )
    .unwrap();
    assert!(m.mic_on, "the last switch the user flipped was mic on");
}
