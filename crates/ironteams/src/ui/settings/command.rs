use super::*;
use appearance::themes::{self, Switch, ThemeChoice};

/// The user's trail: the settings command by name (never its argument, which can be a name or
/// text), and the page for "open" and "page". Typing and sliders log at DEBUG only.
fn log_action(name: &str, arg: &str) {
    match name {
        "open" | "page" => {
            tracing::info!(target: "ironteams::user", page = arg, "user: settings {name}")
        }
        "query" | "speaker-volume-live" | "theme-time" => {
            tracing::debug!(target: "ironteams::user", "user: settings {name}")
        }
        _ => tracing::info!(target: "ironteams::user", "user: settings {name}"),
    }
}

/// One command from the page. Runs on the UI thread.
pub(super) fn command(shared: &Shared, w: &AppWindow, name: &str, arg: &str) {
    // Settings writes its files here, on the UI thread: a freeze names this line.
    let _doing = crate::support::watchdog::doing_here();
    if super::themes::command(shared, w, name, arg) {
        return;
    }
    let g = w.global::<SettingsStore>();
    let parts: Vec<&str> = arg.split('\u{1f}').collect();
    log_action(name, arg);
    if super::look::command(shared, w, name, arg) {
        return;
    }
    // A new action makes an old refusal under a box stale.
    if !matches!(name, "query" | "speaker-volume-live" | "mic-level") {
        field_error(w, "", "");
    }
    match name {
        "open" | "page" => {
            notice(w, "");
            {
                let mut c = shared.borrow_mut();
                if name == "open" {
                    push_local(w, &c);
                    push_accounts(w, &c);
                    request_load(&mut c, false);
                }
                if arg != "devices" && c.mic.is_some() {
                    stop_mic(w, &mut c);
                }
            }
            if arg == "devices" {
                list_devices(w, shared);
            }
            if arg == "storage" {
                open_storage(w, shared);
            }
            if arg == "reports-sent" {
                push_reports_sent(w, &shared.borrow());
            }
            if arg == "speech" {
                open_speech(w, shared);
            }
            if arg == "appearance" {
                push_font_families(w);
                super::look::push_look(w, &shared.borrow());
            }
        }
        "close" => {
            let mut c = shared.borrow_mut();
            stop_mic(w, &mut c);
        }
        "profile" => {
            let mut c = shared.borrow_mut();
            push_profile(w, &c);
            // The menu's Accounts section, with the unread counts saved since.
            push_accounts(w, &c);
            request_load(&mut c, false);
        }
        "query" => {
            g.set_found(model(
                st::find(arg)
                    .into_iter()
                    .map(|f| SFind {
                        page: f.page.into(),
                        page_title: f.page_title.into(),
                        label: f.label.into(),
                    })
                    .collect(),
            ));
        }
        // --- Appearance ---
        "theme" | "theme-pick" | "theme-mode" | "theme-slot" | "theme-time" | "reset-theme" => {
            let mut c = shared.borrow_mut();
            let current = c.local.theme_choice();
            let slot = parts.first().copied().unwrap_or("");
            let value = parts.get(1).copied().unwrap_or("");
            let choice = match name {
                // The palette's "Toggle dark/light theme" and the screenshot tests.
                "theme" => match arg {
                    "light" => Some(ThemeChoice::Fixed(themes::LIGHT_ID.into())),
                    "dark" => Some(ThemeChoice::Fixed(themes::DARK_ID.into())),
                    _ => Some(themes::default_choice()),
                },
                "theme-pick" => Some(ThemeChoice::Fixed(arg.to_string())),
                "theme-mode" => {
                    let drawn = c
                        .last_look
                        .as_ref()
                        .map(|l| l.theme_id.clone())
                        .unwrap_or_else(|| themes::DARK_ID.into());
                    Some(mode_choice(&current, arg, drawn, &c.local.themes))
                }
                "theme-slot" => match current {
                    ThemeChoice::Pair {
                        light,
                        dark,
                        switch,
                    } => Some(match slot {
                        "light" => ThemeChoice::Pair {
                            light: value.to_string(),
                            dark,
                            switch,
                        },
                        _ => ThemeChoice::Pair {
                            light,
                            dark: value.to_string(),
                            switch,
                        },
                    }),
                    fixed => Some(fixed),
                },
                "theme-time" => {
                    let Some(m) = crate::send_options::parse_time(value).map(|m| m as u16) else {
                        push_themes(w, &c);
                        notice(w, "Write the time like 8:00 AM or 08:00.");
                        return;
                    };
                    match current {
                        ThemeChoice::Pair {
                            light,
                            dark,
                            switch:
                                Switch::Schedule {
                                    light_from,
                                    dark_from,
                                },
                        } => Some(ThemeChoice::Pair {
                            light,
                            dark,
                            switch: if slot == "light" {
                                Switch::Schedule {
                                    light_from: m,
                                    dark_from,
                                }
                            } else {
                                Switch::Schedule {
                                    light_from,
                                    dark_from: m,
                                }
                            },
                        }),
                        other => Some(other),
                    }
                }
                _ => None,
            };
            match choice {
                Some(choice) => c.local.themes.choice = Some(choice),
                None => {
                    let account = c.account.clone();
                    c.local.themes.reset(account.as_deref());
                }
            }
            let r = c.local.save_themes();
            look_changed(w, &mut c);
            push_themes(w, &c);
            match r {
                Ok(()) if name == "reset-theme" => notice(w, "Theme reset."),
                r => saved(w, r),
            }
        }
        // A family name, or "" for the default font.
        "font-code" | "font-ui" => {
            let mut c = shared.borrow_mut();
            let family = Some(arg.to_string()).filter(|f| !f.is_empty());
            if name == "font-code" {
                c.local.themes.font_code = family;
            } else {
                c.local.themes.font_ui = family;
            }
            let r = c.local.save_themes();
            look_changed(w, &mut c);
            push_themes(w, &c);
            saved(w, r);
        }
        // The theme of one account (label, id or "" for the app's) and of the call screen (id or "").
        // The active account's theme shows at once; another account's at its next start.
        "account-theme" | "call-theme" => {
            let mut c = shared.borrow_mut();
            if name == "call-theme" {
                c.local.themes.call = if arg.is_empty() {
                    appearance::CallChoice::SameAsApp
                } else {
                    appearance::CallChoice::Fixed(arg.to_string())
                };
            } else {
                let id = parts.get(1).copied().unwrap_or("");
                c.local
                    .themes
                    .set_account(parts[0], (!id.is_empty()).then_some(id));
            }
            let r = c.local.save_themes();
            look_changed(w, &mut c);
            push_themes(w, &c);
            push_accounts(w, &c);
            saved(w, r);
        }
        "accent" | "font-step" | "font-scale" | "show-avatars" | "show-timestamps"
        | "show-reactions" => {
            let mut c = shared.borrow_mut();
            let a = &mut c.local.appearance;
            match name {
                "accent" => a.accent = Rgb::from_hex(arg),
                "show-avatars" => a.show_avatars = bit(arg),
                "show-timestamps" => a.show_timestamps = bit(arg),
                "show-reactions" => a.show_reactions = bit(arg),
                "font-step" => {
                    let v = st::step_font_scale(a.font_scale, arg.parse().unwrap_or(0));
                    a.set_font_scale(v);
                }
                _ => a.set_font_scale(arg.parse().unwrap_or(1.0)),
            }
            let r = c.local.save_appearance();
            look_changed(w, &mut c);
            push_local(w, &c);
            saved(w, r);
        }
        "skin-tone" => {
            let t = arg.parse::<i32>().unwrap_or(0).clamp(0, 5);
            w.set_skin_tone(t);
            g.set_skin_tone(t);
            // The engine keeps the skin tone with the other chat preferences.
            w.invoke_skin_tone_changed(t);
            notice(w, "Saved.");
        }
        // --- General ---
        "language" | "date-format" | "time-format" | "time-zone" | "startup" => {
            let mut c = shared.borrow_mut();
            let gp = &mut c.local.general;
            let mut autostart = None;
            match name {
                "language" => gp.language = appearance::general::normalize_tag(arg),
                "date-format" => gp.date_format = st::date_from_slug(arg).unwrap_or_default(),
                "time-format" => gp.time_format = st::time_from_slug(arg).unwrap_or_default(),
                "time-zone" => {
                    let z = arg.trim();
                    gp.time_zone = (!z.is_empty()).then(|| z.to_string());
                }
                _ => {
                    let on = bit(parts.get(1).copied().unwrap_or(""));
                    let key = parts[0];
                    st::set_startup(gp, key, on);
                    if key == "auto-start" {
                        autostart = Some(on);
                    }
                }
            }
            let formats_changed = matches!(name, "date-format" | "time-format");
            let mut r = c.local.save_general();
            if c.env.apply_globals {
                apply_general(&c.local.general);
            }
            if formats_changed && let Some(tx) = &c.tx {
                // Rows already drawn show the old format until the engine draws them again.
                let _ = tx.send(Cmd::Settings(SettingsCmd::Redraw));
            }
            // The 24-hour clock is part of the look: every window's time labels follow it.
            look_changed(w, &mut c);
            if let Some(on) = autostart
                && r.is_ok()
            {
                r = (c.env.hooks.autostart.set)(on).map_err(|e| anyhow::anyhow!(e));
            }
            push_local(w, &c);
            saved(w, r);
        }
        // Graphics: saved now, used by the next start (the renderer cannot change while running).
        "renderer" => {
            let mut c = shared.borrow_mut();
            c.local.general.renderer = appearance::Renderer::parse(arg).unwrap_or_default();
            let r = c.local.save_general();
            push_local(w, &c);
            saved(w, r);
        }
        // --- App bar: `rail-move` (key, up|down, rail), `rail-show` (key, 0|1), `rail-auto` ---
        // "rail" after the direction: a move from the rail's menu jumps over the hidden entries.
        "rail-move" | "rail-show" | "rail-auto" => {
            let mut c = shared.borrow_mut();
            let key = parts[0];
            let arg1 = parts.get(1).copied().unwrap_or("");
            match name {
                "rail-move" => {
                    let from_rail = parts.get(2) == Some(&"rail");
                    c.local.rail.move_item(key, arg1 == "up", from_rail);
                }
                "rail-show" => c.local.rail.set_hidden(key, !bit(arg1)),
                _ => c.local.rail.auto_collapse = bit(arg),
            }
            let r = c.local.save_rail();
            push_rail(w, &c.local.rail);
            saved(w, r);
        }
        // --- Accessibility ---
        "high-contrast" | "reduced-motion" | "larger-text" | "a11y" => {
            let mut c = shared.borrow_mut();
            let x = &mut c.local.a11y;
            match name {
                "high-contrast" => x.high_contrast = st::switch_from_slug(arg).unwrap_or_default(),
                "reduced-motion" => {
                    x.reduced_motion = st::switch_from_slug(arg).unwrap_or_default()
                }
                "larger-text" => x.larger_text = bit(arg),
                _ => {
                    st::set_a11y_flag(x, parts[0], bit(parts.get(1).copied().unwrap_or("")));
                }
            }
            let r = c.local.save_a11y();
            look_changed(w, &mut c);
            push_local(w, &c);
            saved(w, r);
        }
        // --- Notifications (Teams: dry run) ---
        "notify-sound" | "meeting-chat" => {
            let mut c = shared.borrow_mut();
            let Some((base, current)) = with_server_note(&c) else {
                notice(
                    w,
                    "Your Teams settings were not read, so nothing can be changed.",
                );
                push_server(w, &c);
                return;
            };
            let req = if name == "notify-sound" {
                let Some(field) = SoundField::from_slug(parts[0]) else {
                    return;
                };
                st::dry_run_sound(
                    &base,
                    &current,
                    field,
                    bit(parts.get(1).copied().unwrap_or("")),
                )
            } else {
                let Some(mode) = MeetingChatMode::from_slug(arg) else {
                    return;
                };
                st::dry_run_meeting_chat(&base, &current, mode)
            };
            write_or_plan(w, &mut c, req);
        }
        "notify" | "pause" => {
            let mut c = shared.borrow_mut();
            let Some((base, current)) = with_server_note(&c) else {
                notice(
                    w,
                    "Your Teams settings were not read, so nothing can be changed.",
                );
                push_server(w, &c);
                return;
            };
            let req = if name == "notify" {
                let kind = Kind::from_slug(parts[0]);
                let delivery = parts.get(1).and_then(|d| Delivery::from_slug(d));
                let (Some(kind), Some(delivery)) = (kind, delivery) else {
                    return;
                };
                st::dry_run_notify(&base, &current, kind, delivery)
            } else {
                // `off`, `1h`, `2h`, `tomorrow` or `custom` U+001F text. The first switch only
                // knew 0 and 1: 1 meant a day.
                let (choice, custom) = match parts[0] {
                    "0" | "" => ("off", ""),
                    "1" => ("tomorrow", ""),
                    c => (c, parts.get(1).copied().unwrap_or("")),
                };
                let until = if choice == "off" {
                    None
                } else {
                    match expiry::expiry_iso(choice, custom) {
                        Ok(t) => t,
                        Err(why) => {
                            field_error(w, "pause-until", why);
                            push_server(w, &c);
                            return;
                        }
                    }
                };
                g.set_pause_custom_open(false);
                st::dry_run_pause(&base, &current, until)
            };
            write_or_plan(w, &mut c, req);
        }
        "test-notification" => {
            (shared.borrow().env.hooks.test_notification)();
            notice(w, "Sent a test notification to your desktop.");
        }
        // --- Calls (Teams: answering rules, call group, delegates, voicemail) ---
        "call-rule" => call_rule(shared, w, &parts),
        // --- Privacy (Teams; a dry run without an engine) ---
        "privacy" | "unblock" | "priority-remove" => {
            let mut c = shared.borrow_mut();
            let Some(d) = c.server.as_ref().filter(|d| d.privacy.is_some()) else {
                notice(
                    w,
                    "Your Teams settings were not read, so nothing can be changed.",
                );
                push_server(w, &c);
                return;
            };
            let req = match name {
                "privacy" => {
                    let Some(flag) = PrivacyFlag::from_slug(parts[0]) else {
                        return;
                    };
                    let on = bit(parts.get(1).copied().unwrap_or(""));
                    st::dry_run_privacy(&d.chat_service, flag, on)
                }
                "unblock" => st::dry_run_remove(&d.middle_tier, ContactList::Blocked, arg),
                _ => st::dry_run_remove(&d.middle_tier, ContactList::Priority, arg),
            };
            write_or_plan(w, &mut c, req);
        }
        // --- Translation (Teams: the account's language settings) ---
        "translate-target"
        | "translate-mode"
        | "translate-never-add"
        | "translate-never-remove" => {
            let mut c = shared.borrow_mut();
            let Some(req) = c.server.as_ref().and_then(|d| {
                let t = d.translation.as_ref()?;
                st::translation_write(&d.middle_tier, t, name, arg)
            }) else {
                notice(
                    w,
                    "Your Teams translation settings were not read, so nothing can be changed.",
                );
                push_server(w, &c);
                return;
            };
            write_or_plan(w, &mut c, req);
        }
        // --- Devices (local) ---
        "speaker" | "mic" | "camera" => {
            let mut c = shared.borrow_mut();
            let v = (!arg.is_empty()).then(|| arg.to_string());
            match name {
                "speaker" => c.local.devices.speaker = v,
                "mic" => c.local.devices.microphone = v,
                _ => c.local.devices.camera = v,
            }
            let r = c.local.save_devices();
            if name == "mic" && c.mic.is_some() {
                stop_mic(w, &mut c);
            }
            push_local(w, &c);
            saved(w, r);
        }
        // Teams' levels: `off` is the switch off, the others turn it on at that level.
        "noise-level" => {
            let mut c = shared.borrow_mut();
            let d = &mut c.local.devices;
            d.noise_suppression = arg != "off";
            if let Some(level) = devices::NoiseLevel::from_slug(arg) {
                d.noise_level = level;
            }
            let r = c.local.save_devices();
            push_local(w, &c);
            saved(w, r);
        }
        "noise-suppression" | "echo-cancellation" => {
            let mut c = shared.borrow_mut();
            if name == "noise-suppression" {
                c.local.devices.noise_suppression = bit(arg);
            } else {
                c.local.devices.echo_cancellation = bit(arg);
            }
            let r = c.local.save_devices();
            push_local(w, &c);
            saved(w, r);
        }
        // The call speaker's slider: `-live` while it moves (the call's playback follows, nothing
        // is written), the plain one when it is let go (kept in the devices file).
        "speaker-volume" | "speaker-volume-live" => {
            let percent = arg.parse::<u8>().unwrap_or(100).min(100);
            #[cfg(feature = "calls")]
            calling::audio::set_output_volume(percent);
            if name == "speaker-volume" {
                let mut c = shared.borrow_mut();
                c.local.devices.speaker_volume = percent;
                if let Err(e) = c.local.save_devices() {
                    tracing::warn!(error = %e, "the speaker volume was not saved");
                }
            }
        }
        "all-devices" => {
            g.set_all_devices(bit(arg));
            push_devices(w, &shared.borrow());
        }
        // The speaker's level bar shows while it plays; a second press waits for the first.
        "test-sound" if g.get_speaker_testing() => {}
        "test-sound" => {
            let c = shared.borrow();
            let out = c.local.devices.speaker.clone();
            let play = c.env.hooks.test_sound.clone();
            g.set_speaker_testing(true);
            if c.env.background {
                notice(w, "Playing a test sound…");
                let weak = w.as_weak();
                let meter = speaker_meter(weak.clone());
                std::thread::spawn(move || {
                    let r = play(out, meter);
                    let _ = weak.upgrade_in_event_loop(move |w| {
                        let g = w.global::<SettingsStore>();
                        g.set_speaker_testing(false);
                        g.set_speaker_level(0.0);
                        if let Err(e) = r {
                            notice(&w, format!("Could not play the test sound: {e}"));
                        }
                    });
                });
            } else {
                let level = Arc::new(std::sync::Mutex::new(0.0f32));
                let heard = Arc::clone(&level);
                let r = play(
                    out,
                    Box::new(move |peak| {
                        let mut l = heard.lock().unwrap_or_else(|e| e.into_inner());
                        *l = l.max(peak);
                    }),
                );
                g.set_speaker_testing(false);
                // Nothing is drawn while it plays here: the loudest it got stays on the bar.
                g.set_speaker_level(*level.lock().unwrap_or_else(|e| e.into_inner()));
                match r {
                    Ok(()) => notice(w, "Played a test sound."),
                    Err(e) => notice(w, format!("Could not play the test sound: {e}")),
                }
            }
        }
        "mic-test" => {
            let mut c = shared.borrow_mut();
            if bit(arg) {
                start_mic(w, &mut c);
            } else {
                stop_mic(w, &mut c);
            }
        }
        "push-to-talk" => {
            let mut c = shared.borrow_mut();
            c.local.calls.push_to_talk = bit(arg);
            tracing::info!(on = c.local.calls.push_to_talk, "push to talk setting");
            let r = c.local.save_calls();
            push_local(w, &c);
            saved(w, r);
        }
        // General > Meetings "Ask me to confirm when I leave a meeting".
        "confirm-leave" => {
            let mut c = shared.borrow_mut();
            c.local.calls.confirm_leave = bit(arg);
            tracing::info!(on = c.local.calls.confirm_leave, "confirm leave setting");
            let r = c.local.save_calls();
            push_local(w, &c);
            saved(w, r);
        }
        // General > Prayer times: the switch, the city (as the picker shows it), and the Starts and
        // Lasts choices.
        "prayer-on" | "prayer-city" | "prayer-start" | "prayer-lasts" => {
            let mut c = shared.borrow_mut();
            let p = &mut c.local.prayer;
            let minutes = |choices: &[u32]| arg.parse::<u32>().ok().filter(|m| choices.contains(m));
            match name {
                "prayer-on" => p.enabled = bit(arg),
                "prayer-city" => {
                    if let Some(city) = cities::by_shown(arg) {
                        p.city = city.name.into();
                    }
                }
                "prayer-start" => {
                    if let Some(m) = minutes(&prayer::STARTS) {
                        p.start_after_min = m;
                    }
                }
                _ => {
                    if let Some(m) = minutes(&prayer::LASTS) {
                        p.lasts_min = m;
                    }
                }
            }
            tracing::info!(
                on = p.enabled,
                city = %p.city,
                starts_after_min = p.start_after_min,
                lasts_min = p.lasts_min,
                "prayer times setting"
            );
            let r = c.local.save_prayer();
            push_local(w, &c);
            saved(w, r);
        }
        // Calls > Call window: the desktop call window while the main window is out of sight.
        "desktop-call-window" => {
            let on = bit(arg);
            {
                let mut c = shared.borrow_mut();
                c.local.calls.desktop_window = on;
                tracing::info!(on, "desktop call window setting");
                let r = c.local.save_calls();
                push_local(w, &c);
                saved(w, r);
            }
            crate::ui::desktop_call::setting_changed(w, on);
        }
        // The desktop call window was dragged: where it opens next time. Not a change on the page,
        // so nothing is said there.
        "desktop-call-place" => {
            if let Some(place) = st::CallWindowPlace::from_arg(arg) {
                let mut c = shared.borrow_mut();
                c.local.calls.desktop_window_place = Some(place.clone());
                if let Err(e) = c.local.save_calls() {
                    tracing::warn!(error = %e, "the desktop call window's place could not be saved");
                }
                crate::ui::desktop_call::set_place(Some(place));
            }
        }
        "call-feedback" => {
            let mut c = shared.borrow_mut();
            c.local.calls.ask_feedback = Ask::from_slug(arg).unwrap_or_default();
            let r = c.local.save_calls();
            push_local(w, &c);
            saved(w, r);
        }
        "ringtone" | "message-sound" | "urgent-sound" => {
            let choice = RingtoneChoice::from_slug(arg).unwrap_or_default();
            let needs_file = {
                let mut c = shared.borrow_mut();
                let (r, has_file) = match name {
                    "ringtone" => {
                        c.local.calls.ringtone = choice;
                        (c.local.save_calls(), c.local.calls.ringtone_file.is_some())
                    }
                    "urgent-sound" => {
                        c.local.sounds.urgent = choice;
                        (c.local.save_sounds(), true)
                    }
                    _ => {
                        c.local.sounds.message = choice;
                        (c.local.save_sounds(), c.local.sounds.message_file.is_some())
                    }
                };
                push_local(w, &c);
                saved(w, r);
                choice == RingtoneChoice::Custom && !has_file
            };
            // A Teams sound that is not on disk yet is fetched now; until then its synthesized
            // equivalent plays.
            sounds::fetch_picked(
                choice,
                match name {
                    "ringtone" => Slot::Ring,
                    "urgent-sound" => Slot::Urgent,
                    _ => Slot::Message,
                },
            );
            // Custom with no file yet: ask for one right away.
            if needs_file {
                let which = if name == "ringtone" {
                    SoundFor::Ringtone
                } else {
                    SoundFor::Message
                };
                choose_sound_file(shared, w, which);
            }
        }
        "teams-sounds" => {
            let on = bit(arg);
            let r = {
                let mut c = shared.borrow_mut();
                c.local.sounds.download_teams_sounds = on;
                let r = c.local.save_sounds();
                push_local(w, &c);
                r
            };
            saved(w, r);
            if on {
                // Fetch what is missing now rather than at the next start.
                sounds::fetch_teams_sounds();
            }
        }
        "ringtone-file" => choose_sound_file(shared, w, SoundFor::Ringtone),
        "message-sound-file" => choose_sound_file(shared, w, SoundFor::Message),
        "ringtone-preview" | "message-sound-preview" | "urgent-sound-preview" => {
            let c = shared.borrow();
            let choice = RingtoneChoice::from_slug(arg).unwrap_or_default();
            let (kind, file) = match name {
                "ringtone-preview" => (SoundKind::Ringtone, c.local.calls.ringtone_file.clone()),
                "urgent-sound-preview" => (SoundKind::Urgent, None),
                _ => (SoundKind::Message, c.local.sounds.message_file.clone()),
            };
            (c.env.hooks.play_sound)(kind, choice, file);
        }
        // --- Files and app permissions (local) ---
        "open-files" => {
            let mut c = shared.borrow_mut();
            c.local.files.open_office_in = OpenFilesIn::from_slug(arg).unwrap_or_default();
            let r = c.local.save_files();
            push_local(w, &c);
            saved(w, r);
        }
        // --- Storage (the engine measures and clears; it answers with a notice and the sizes) ---
        "media-cache-limit" => {
            let Some(mb) = limit_from_slug(arg) else {
                return;
            };
            let c = shared.borrow();
            let r = c.env.paths.update_config(|cfg| {
                cfg.media_cache_mb = mb;
                Ok(())
            });
            if r.is_ok()
                && let Some(tx) = &c.tx
            {
                let _ = tx.send(Cmd::Settings(SettingsCmd::ApplyMediaLimit));
            }
            saved(w, r.map_err(|e| anyhow::anyhow!(e.to_string())));
        }
        "clear-media-cache" | "clear-all-cache" | "delete-update-backups" => {
            let c = shared.borrow();
            let Some(tx) = &c.tx else {
                notice(w, "Not signed in, so there is nothing to clear.");
                return;
            };
            let (cmd, text) = match name {
                "clear-media-cache" => (Cmd::ClearMediaCache, "Clearing the media cache…"),
                "clear-all-cache" => (Cmd::ClearAllCache, "Clearing the cached data…"),
                _ => (
                    Cmd::Settings(SettingsCmd::DeleteUpdateBackups),
                    "Deleting the old update backups…",
                ),
            };
            let _ = tx.send(cmd);
            notice(w, text);
        }
        // --- Speech to text (the engine checks, downloads and tests; it answers with the page) ---
        "speech-download"
        | "speech-cancel"
        | "speech-remove"
        | "speech-test"
        | "speech-delete-transcripts" => {
            use crate::backend::SpeechCmd;
            let c = shared.borrow();
            let Some(tx) = &c.tx else {
                notice(
                    w,
                    "Sign in first: speech to text is set up by the running IronTeams.",
                );
                return;
            };
            let cmd = match name {
                "speech-download" => SpeechCmd::Download,
                "speech-cancel" => SpeechCmd::CancelDownload,
                "speech-remove" => SpeechCmd::Remove,
                "speech-test" => SpeechCmd::RunSpeedTest,
                _ => SpeechCmd::DeleteTranscripts,
            };
            let _ = tx.send(Cmd::Speech(cmd));
        }
        // The ElevenLabs key and engine (the engine keeps the key and decides; the key is never
        // logged or kept by the page).
        "stt-key-save" | "stt-key-remove" | "stt-engine" | "stt-notice-accept" => {
            use crate::backend::SpeechCmd;
            use appearance::general::SttEngine;
            let c = shared.borrow();
            let Some(tx) = &c.tx else {
                notice(
                    w,
                    "Sign in first: speech to text is set up by the running IronTeams.",
                );
                return;
            };
            let cmd = match name {
                "stt-key-save" => SpeechCmd::SaveKey(crate::backend::SecretKey::new(arg)),
                "stt-key-remove" => SpeechCmd::RemoveKey,
                "stt-notice-accept" => SpeechCmd::AcceptNotice,
                _ => match SttEngine::from_slug(arg) {
                    Some(engine) => SpeechCmd::SetEngine(engine),
                    None => return,
                },
            };
            let _ = tx.send(Cmd::Speech(cmd));
        }
        "perm" => {
            let mut c = shared.borrow_mut();
            let (Some(app), Some(p)) = (
                parts.first(),
                parts.get(1).and_then(|p| DevicePermission::parse(p)),
            ) else {
                return;
            };
            let on = bit(parts.get(2).copied().unwrap_or(""));
            let r = c.local.set_grant(app, p, on);
            push_perms(w, &c);
            saved(w, r);
        }
        // --- Accounts ---
        // Relaunches on the choice, after asking when something would be cut short (`switch`).
        "switch-account" => switch::start(shared, w, Some(arg), None),
        "switch-org" => switch::start(shared, w, None, Some(arg)),
        "switch-entry" | "open-window" => {
            let label = parts.first().copied().unwrap_or_default();
            let tenant = parts.get(1).copied().filter(|t| !t.is_empty());
            if name == "switch-entry" {
                switch::entry(shared, w, label, tenant);
            } else {
                switch::open_window(shared, w, label, tenant);
            }
        }
        "switch-confirm" => switch::confirm(shared, w),
        "switch-cancel" => switch::cancel(shared, w),
        // --- Updates (always on; only the beta channel is a choice; local) ---
        "notification-style" => {
            let mut c = shared.borrow_mut();
            c.local.general.notification_style = match arg {
                "system" => appearance::NotificationStyle::System,
                _ => appearance::NotificationStyle::Cards,
            };
            let r = c.local.save_general();
            push_local(w, &c);
            saved(w, r);
        }
        "banner-photo" | "banner-actions" => {
            let mut c = shared.borrow_mut();
            if name == "banner-photo" {
                c.local.general.banner_photo = bit(arg);
            } else {
                c.local.general.banner_actions = bit(arg);
            }
            let r = c.local.save_general();
            push_local(w, &c);
            saved(w, r);
        }
        // --- Quiet hours, Focus mode and keyword alerts (local; see backend/quiet.rs) ---
        "quiet-on" | "quiet-day" | "quiet-start" | "quiet-end" => {
            let mut c = shared.borrow_mut();
            let q = &mut c.local.general.quiet_hours;
            match name {
                "quiet-on" => q.enabled = bit(arg),
                "quiet-day" => {
                    if let Some(d) = arg.parse::<usize>().ok().and_then(|i| q.days.get_mut(i)) {
                        *d = !*d;
                    }
                }
                _ => match crate::send_options::parse_time(arg).map(|m| m as u16) {
                    Some(m) if name == "quiet-start" => q.start_min = m,
                    Some(m) => q.end_min = m,
                    None => {
                        push_local(w, &c);
                        notice(w, "Write the time like 10:00 PM or 22:00.");
                        return;
                    }
                },
            }
            let r = c.local.save_general();
            push_local(w, &c);
            saved(w, r);
        }
        "focus" => {
            let mut c = shared.borrow_mut();
            let now = chrono::Local::now();
            let until = bit(arg).then(|| {
                crate::support::quiet::focus_end(
                    c.local.general.focus_duration,
                    now.naive_local(),
                    now.timestamp_millis(),
                )
            });
            crate::support::quiet::set_focus(until);
            c.local.general.focus_until_ms = until;
            let r = c.local.save_general();
            push_local(w, &c);
            crate::tray_wiring::apply_focus(w, until);
            saved(w, r);
        }
        "focus-duration" => {
            use appearance::general::FocusDuration as D;
            let Some(d) = [D::Hour1, D::Hour2, D::Tomorrow, D::Manual]
                .into_iter()
                .find(|d| focus_slug(*d) == arg)
            else {
                return;
            };
            let mut c = shared.borrow_mut();
            c.local.general.focus_duration = d;
            let r = c.local.save_general();
            push_local(w, &c);
            saved(w, r);
        }
        "keyword-add" | "keyword-remove" => {
            let mut c = shared.borrow_mut();
            let words = &mut c.local.general.keyword_alerts;
            let word = arg.split_whitespace().collect::<Vec<_>>().join(" ");
            if name == "keyword-add" {
                let known = words.iter().any(|k| {
                    crate::support::quiet::normalise(k) == crate::support::quiet::normalise(&word)
                });
                if word.is_empty() || known {
                    return;
                }
                words.push(word);
            } else {
                words.retain(|k| *k != word);
            }
            let r = c.local.save_general();
            push_local(w, &c);
            saved(w, r);
        }
        "check-spelling" => {
            let mut c = shared.borrow_mut();
            c.local.general.check_spelling = bit(arg);
            let r = c.local.save_general();
            push_local(w, &c);
            saved(w, r);
        }
        // General > Spell check languages: add an installed dictionary by its readable name (up
        // to three), or remove one by its file name (never the last one). The list saved is the
        // whole list in use, so a first change keeps the default English and Arabic.
        "spell-language-add" | "spell-language-remove" => {
            let mut c = shared.borrow_mut();
            let installed = crate::spell::installed(&c.local.dir);
            let mut langs = crate::spell::in_use(&c.local.general.spell_languages, &installed);
            let changed = if name == "spell-language-add" {
                match installed.iter().find(|i| i.name == arg) {
                    Some(i)
                        if !langs.contains(&i.stem)
                            && langs.len() < appearance::general::SPELL_LANGUAGES_MAX =>
                    {
                        langs.push(i.stem.clone());
                        true
                    }
                    _ => false,
                }
            } else {
                let before = langs.len();
                langs.retain(|l| l != arg);
                before > 1 && langs.len() < before
            };
            if changed {
                tracing::info!(count = langs.len(), "spell check languages changed");
                c.local.general.spell_languages = langs;
                let r = c.local.save_general();
                push_local(w, &c);
                saved(w, r);
            }
        }
        // General > Keyboard "Use Enter or Spacebar to show content".
        "enter-shows" => {
            let mut c = shared.borrow_mut();
            c.local.general.enter_shows_content = bit(arg);
            tracing::info!(
                on = c.local.general.enter_shows_content,
                "enter to show content setting"
            );
            let r = c.local.save_general();
            push_local(w, &c);
            saved(w, r);
        }
        // Settings > Speech to text "Dictation in the message box": the composer's button and
        // Ctrl+Shift+S show only while it is on.
        "dictation" => {
            let mut c = shared.borrow_mut();
            c.local.general.dictation = bit(arg);
            let r = c.local.save_general();
            push_local(w, &c);
            saved(w, r);
        }
        "check-now" => {
            let mut c = shared.borrow_mut();
            if c.env.hooks.updates.is_some() {
                start_update(w, &mut c, None, true);
            } else {
                check_updates(w, &mut c, true);
            }
        }
        "beta-updates" => {
            let mut c = shared.borrow_mut();
            c.local.general.beta_updates = bit(arg);
            let r = c.local.save_general();
            push_local(w, &c);
            saved(w, r);
        }
        // Settings > Privacy "Send problem reports". Off by default; every window re-reads the
        // file before it sends, so the change reaches the other account windows too.
        "problem-reports" => {
            let mut c = shared.borrow_mut();
            c.local.general.send_problem_reports = bit(arg);
            let r = c.local.save_general();
            push_local(w, &c);
            saved(w, r);
        }
        // Settings > Privacy "Send crash reports", and the notice's "Turn off". On by default;
        // every window re-reads the file before it sends, and what waits is deleted then.
        "crash-reports" => {
            let mut c = shared.borrow_mut();
            c.local.general.crash_reports = bit(arg);
            let r = c.local.save_general();
            if c.env.apply_globals {
                apply_general(&c.local.general);
            }
            push_local(w, &c);
            saved(w, r);
        }
        "restart-update" => restart_to_update(w, &mut shared.borrow_mut()),
        "release-notes" => {
            let c = shared.borrow();
            if let Some(url) = &c.update_url {
                (c.env.hooks.open_url)(url);
            }
        }
        // "Add account": the chooser's pick runs a real sign-in (`add`).
        "add-account-start" => add::start(shared, w, arg),
        "add-account-cancel" => add::cancel(shared, w),
        "add-account-open-url" => add::open_url(shared, w),
        "add-account-copy-code" => add::copy_code(shared, w),
        "add-account-switch" => add::switch_now(shared, w),
        "remove-account" => {
            let c = shared.borrow();
            // An account of a kind this version does not know is not listed and never removed.
            let Some(acct) = config(&c)
                .and_then(|cfg| cfg.account_by_label(arg).filter(|a| a.is_usable()).cloned())
            else {
                g.set_accounts_status(s("That account is not in the list."));
                push_accounts(w, &c);
                return;
            };
            // Tokens first: the running engine saves its token every few minutes, and the
            // forget marks the account so a save that is already running skips it.
            let was_active = config(&c).is_some_and(|cfg| cfg.account == arg);
            let tokens = c.env.tokens.clone();
            if c.env.background {
                // A locked keyring waits for its unlock prompt: not on the UI thread.
                drop(c);
                let (done, answer) = tokio::sync::oneshot::channel();
                let forget = acct.clone();
                std::thread::spawn(move || {
                    let _ = done.send(session::forget_account_tokens(&*tokens, &forget));
                });
                let (shared, weak, label) = (shared.clone(), w.as_weak(), arg.to_string());
                let spawned = slint::spawn_local(async move {
                    let r = answer.await.unwrap_or_else(|_| {
                        Err(session::Error::Account("the keyring did not answer".into()))
                    });
                    if let Some(w) = weak.upgrade() {
                        account_removed(&shared, &w, &acct, &label, was_active, r);
                    }
                });
                if let Err(e) = spawned {
                    tracing::warn!(error = %e, "settings: the account removal could not wait");
                }
            } else {
                let r = session::forget_account_tokens(&*tokens, &acct);
                drop(c);
                account_removed(shared, w, &acct, arg, was_active, r);
            }
        }
        // --- Profile menu: out of office, the automatic replies of my mailbox ---
        "oof-save" => {
            let c = shared.borrow();
            let Some(tx) = &c.tx else {
                g.set_oof_error(s("Not signed in, so your automatic replies can't change."));
                return;
            };
            let form = OofForm {
                mode: g.get_oof_mode().to_string(),
                internal: g.get_oof_internal().to_string(),
                external: g.get_oof_external().to_string(),
                audience: g.get_oof_audience().to_string(),
                start: g.get_oof_start().to_string(),
                end: g.get_oof_end().to_string(),
            };
            match form.replies(appearance::formats::time_zone()) {
                Ok(replies) => {
                    g.set_oof_error(s(""));
                    g.set_oof_busy(true);
                    let _ = tx.send(Cmd::Settings(SettingsCmd::SetAutoReplies(replies)));
                }
                Err(why) => g.set_oof_error(s(why)),
            }
        }
        // --- Profile menu: my status and work location (sent to Teams) ---
        "status" | "work-location" | "status-note" | "photo-change" | "photo-remove" => {
            let c = shared.borrow();
            let Some(tx) = &c.tx else {
                notice(w, "Not signed in, so your profile can't change.");
                return;
            };
            let cmd = match name {
                // An empty status resets it; a forced one ends after "Reset status after".
                "status" => {
                    let until = if arg.is_empty() {
                        Ok(None)
                    } else {
                        expiry::expiry_iso(&g.get_status_duration(), &g.get_status_custom())
                    };
                    match until {
                        Ok(until) => SettingsCmd::SetStatus(arg.to_string(), until),
                        Err(why) => {
                            field_error(w, "status-until", why);
                            return;
                        }
                    }
                }
                "status-note" => {
                    let until = if arg.trim().is_empty() {
                        Ok(None)
                    } else {
                        expiry::expiry_iso(&g.get_note_clear_after(), "")
                    };
                    match until {
                        Ok(until) => SettingsCmd::SetStatusNote(
                            arg.to_string(),
                            until,
                            g.get_note_show_when_messaged(),
                        ),
                        Err(why) => {
                            notice(w, why);
                            return;
                        }
                    }
                }
                "photo-change" => SettingsCmd::ChangePhoto,
                "photo-remove" => SettingsCmd::RemovePhoto,
                _ => SettingsCmd::SetWorkLocation(arg.to_string()),
            };
            let picked = match &cmd {
                SettingsCmd::SetStatus(a, until) if !a.is_empty() => Some((
                    a.clone(),
                    until.as_deref().and_then(teams_proto::time::parse_iso_ms),
                )),
                SettingsCmd::SetStatus(..) => Some((String::new(), None)),
                _ => None,
            };
            let _ = tx.send(Cmd::Settings(cmd));
            drop(c);
            // The menu shows the picked status at once (the service's answer and the read after
            // it take seconds); a refusal puts the old one back (`settings_status_failed`).
            if let Some((status, until)) = picked {
                let mut c = shared.borrow_mut();
                c.status_before = Some((
                    g.get_me_presence().to_string(),
                    g.get_me_activity().to_string(),
                    g.get_me_presence_until().to_string(),
                ));
                c.status_until = until.map(|ms| (status.clone(), ms));
                // A reset goes back to the automatic status, which only the service knows.
                if !status.is_empty() {
                    g.set_me_presence_until(s(status_until_line(&c, &status)));
                    show_my_status(&g, &status, people_presence::forced_activity(&status));
                } else {
                    g.set_me_presence_until(s(""));
                }
            }
            // The photo answers with its own notice; the status options close.
            if !name.starts_with("photo") {
                g.set_status_open(false);
            }
            // A picked status closes the menu too; a saved message, its editor.
            if name == "status" {
                g.set_profile_open(false);
            }
            if name == "status-note" {
                g.set_message_open(false);
            }
        }
        // --- Chats (local, and where a chat opens: kept by the engine) ---
        "open-chat-at" => {
            let mut c = shared.borrow_mut();
            let at = if arg == "newest" {
                OpenChatAt::Newest
            } else {
                OpenChatAt::FirstUnread
            };
            c.open_chat_at = at;
            if let Some(tx) = &c.tx {
                let _ = tx.send(Cmd::Settings(SettingsCmd::SetOpenChatAt(at)));
            }
            push_local(w, &c);
            notice(w, "Saved.");
        }
        "wheel-speed" => {
            let mut c = shared.borrow_mut();
            c.local.general.wheel_speed = appearance::general::clamp_wheel_speed(
                arg.parse()
                    .unwrap_or(appearance::general::WHEEL_SPEED_DEFAULT),
            );
            let r = c.local.save_general();
            push_local(w, &c);
            saved(w, r);
        }
        // `<slot>:<reaction key>` from the reaction picker Chats opened for a slot of the hover bar.
        "quick-reaction" => {
            let mut c = shared.borrow_mut();
            if let Some((slot, key)) = arg.split_once(':')
                && let Ok(slot) = slot.parse::<usize>()
                && crate::reactions::is_accepted_key(key)
            {
                let next = appearance::general::with_quick_reaction(
                    &c.local.general.quick_reactions,
                    slot,
                    key,
                );
                c.local.general.quick_reactions = next;
                let r = c.local.save_general();
                push_local(w, &c);
                saved(w, r);
            }
        }
        "quick-reaction-reset" => {
            let mut c = shared.borrow_mut();
            c.local.general.quick_reactions = appearance::general::default_quick_reactions();
            let r = c.local.save_general();
            push_local(w, &c);
            saved(w, r);
        }
        "start-page" => {
            let mut c = shared.borrow_mut();
            c.local.general.start_page =
                appearance::general::StartPage::from_slug(arg).unwrap_or_default();
            let r = c.local.save_general();
            push_local(w, &c);
            saved(w, r);
        }
        "jump-in-list" => {
            let mut c = shared.borrow_mut();
            c.local.general.jump_in_list = bit(arg);
            let r = c.local.save_general();
            push_local(w, &c);
            saved(w, r);
        }
        "link-previews" => {
            let mut c = shared.borrow_mut();
            c.local.general.link_previews = bit(arg);
            let r = c.local.save_general();
            if c.env.apply_globals {
                apply_general(&c.local.general);
            }
            if let Some(tx) = &c.tx {
                // Messages already drawn keep their cards until the engine draws them again.
                let _ = tx.send(Cmd::Settings(SettingsCmd::Redraw));
            }
            push_local(w, &c);
            saved(w, r);
        }
        // The top bar menu's "Check for updates": opens About and checks now.
        "check-updates-menu" => {
            let self_update = shared.borrow().env.hooks.updates.is_some();
            g.invoke_show(s("about"));
            if self_update {
                start_update(w, &mut shared.borrow_mut(), None, true);
            } else {
                check_updates(w, &mut shared.borrow_mut(), true);
            }
        }
        "refresh-license" => {
            let c = shared.borrow();
            let Some(tx) = &c.tx else {
                notice(w, "Not signed in, so there is no license to refresh.");
                return;
            };
            let _ = tx.send(Cmd::Settings(SettingsCmd::RefreshLicense));
            notice(w, "Refreshing your license…");
        }
        "restart" => {
            let mut c = shared.borrow_mut();
            // With an update downloaded, the restart installs it.
            if c.updater.ready().is_some() {
                restart_to_update(w, &mut c);
            } else {
                (c.env.hooks.restart)();
            }
        }
        "sign-out" => {
            let c = shared.borrow();
            let Some(acct) = config(&c).and_then(|cfg| cfg.active_account().cloned()) else {
                notice(w, "Could not read the account to sign out of.");
                return;
            };
            g.set_profile_open(false);
            let tokens = c.env.tokens.clone();
            let paths = c.env.paths.clone();
            if c.env.background {
                let weak = w.as_weak();
                std::thread::spawn(move || {
                    let r = session::forget_account_tokens(&*tokens, &acct);
                    // Signed out: the account's AI access settings go with its token.
                    if r.is_ok() {
                        crate::backend::purge_ai_access(&paths, &acct.label);
                    }
                    let _ = weak.upgrade_in_event_loop(move |w| signed_out(&w, r));
                });
            } else {
                let r = session::forget_account_tokens(&*tokens, &acct);
                if r.is_ok() {
                    crate::backend::purge_ai_access(&paths, &acct.label);
                }
                drop(c);
                signed_out(w, r);
            }
        }
        "view-account" => {
            (shared.borrow().env.hooks.open_url)("https://myaccount.microsoft.com/");
            g.set_profile_open(false);
        }
        "report-problem" => {
            let c = shared.borrow();
            let report = c.env.hooks.report_problem.clone();
            if c.env.background {
                notice(w, "Writing the problem report…");
                let weak = w.as_weak();
                std::thread::spawn(move || {
                    let r = report();
                    let _ = weak.upgrade_in_event_loop(move |w| report_done(&w, r));
                });
            } else {
                report_done(w, report());
            }
        }
        "open-issue" => {
            let url =
                super::issue::issue_url(w.global::<SettingsStore>().get_last_report().as_str());
            (shared.borrow().env.hooks.open_url)(&url);
        }
        other => tracing::debug!(command = other, "settings: unknown command"),
    }
}

/// "remove-account" once the account's tokens are forgotten (`forgotten`): the config, its
/// caches, AI access settings and theme go, and the accounts list shows what happened.
fn account_removed(
    shared: &Shared,
    w: &AppWindow,
    acct: &session::Account,
    arg: &str,
    was_active: bool,
    forgotten: session::Result<()>,
) {
    let g = w.global::<SettingsStore>();
    let mut c = shared.borrow_mut();
    let r = forgotten.and_then(|()| c.env.paths.update_config(|cfg| cfg.remove_account(arg)));
    match r {
        Ok(()) => {
            remove_account_cache_soon(&c, acct.clone());
            // Its AI access settings go with it: a later account of the same name starts
            // Blocked.
            crate::backend::purge_ai_access(&c.env.paths, arg);
            // Its theme goes with it.
            if c.local.themes.remove_account(arg)
                && let Err(e) = c.local.save_themes()
            {
                tracing::warn!(error = %e, "settings: could not save themes.json");
            }
            // The engine runs on the account that was active at start: when that one is gone,
            // IronTeams has to start again on another.
            if was_active {
                let now = config(&c).map(|cfg| cfg.account).unwrap_or_default();
                g.set_restart_needed(true);
                g.set_accounts_status(s(format!(
                    "Removed \"{arg}\" and its saved sign-in. Restart IronTeams: it uses \"{now}\" next."
                )));
            } else {
                g.set_accounts_status(s(format!("Removed \"{arg}\" and its saved sign-in.")));
            }
        }
        Err(e) => g.set_accounts_status(s(format!("Could not remove the account: {e}"))),
    }
    push_accounts(w, &c);
}

/// The choice after "Switch" changed to `mode`. "One theme" keeps the theme drawn now (`drawn`).
/// "Follow the system" and "On a schedule" keep the slots of a pair, or put a fixed theme in its
/// kind's slot with the other IronTeams theme in the other; a schedule keeps its times, or starts
/// at 08:00 and 19:00.
fn mode_choice(
    current: &ThemeChoice,
    mode: &str,
    drawn: String,
    file: &appearance::ThemesFile,
) -> ThemeChoice {
    if mode == "one" {
        return ThemeChoice::Fixed(drawn);
    }
    let (light, dark, times) = match current {
        ThemeChoice::Pair {
            light,
            dark,
            switch,
        } => (
            light.clone(),
            dark.clone(),
            match switch {
                Switch::Schedule {
                    light_from,
                    dark_from,
                } => Some((*light_from, *dark_from)),
                Switch::System => None,
            },
        ),
        ThemeChoice::Fixed(id) => match themes::find(file, id).map(themes::theme_kind) {
            Some(appearance::ResolvedTheme::Light) => (id.clone(), themes::DARK_ID.into(), None),
            Some(appearance::ResolvedTheme::Dark) => (themes::LIGHT_ID.into(), id.clone(), None),
            None => (themes::LIGHT_ID.into(), themes::DARK_ID.into(), None),
        },
    };
    let (light_from, dark_from) = times.unwrap_or(DEFAULT_SCHEDULE);
    ThemeChoice::Pair {
        light,
        dark,
        switch: if mode == "schedule" {
            Switch::Schedule {
                light_from,
                dark_from,
            }
        } else {
            Switch::System
        },
    }
}
