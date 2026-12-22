use super::*;
use appearance::tokens::{
    CONTRAST_DARK, CONTRAST_LIGHT, DARK, LIGHT, literal, nav_of_literal, opaque,
};
use appearance::{CallChoice, PortalScheme, ResolvedTheme, Switch, Theme, ThemeChoice, Tokens};
use serde_json::json;

#[test]
fn local_prefs_round_trip_through_their_files() {
    let dir = tempfile_dir("roundtrip");
    let mut l = Local::load(&dir);
    assert_eq!(l.appearance, AppearancePrefs::default());
    l.appearance.theme = Theme::Dark;
    l.general.auto_start = true;
    l.a11y.larger_text = true;
    l.rail.set_hidden("calls", true);
    l.rail.auto_collapse = true;
    l.devices.microphone = Some("alsa:pipewire".into());
    l.files.open_office_in = OpenFilesIn::Desktop;
    l.calls.ask_feedback = call_feedback::Ask::Never;
    l.grants.set("app-1", DevicePermission::Media, true);
    l.save_appearance().unwrap();
    l.save_general().unwrap();
    l.save_a11y().unwrap();
    l.save_rail().unwrap();
    l.save_devices().unwrap();
    l.save_files().unwrap();
    l.save_calls().unwrap();
    l.save_grants().unwrap();
    assert_eq!(Local::load(&dir), l);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_settings_save_keeps_the_speech_engine_the_engine_chose() {
    use appearance::general::SttEngine;
    let dir = tempfile_dir("stt-engine");
    // Settings loaded its copy of the preferences while Whisper was the engine.
    let mut stale = Local::load(&dir);
    assert_eq!(stale.general.stt_engine, SttEngine::Whisper);
    // The engine then switched (`backend/speech_key.rs` writes the file itself).
    let mut chosen = Local::load(&dir).general;
    chosen.stt_engine = SttEngine::ElevenLabs;
    chosen.elevenlabs_notice = 1;
    chosen.elevenlabs_host = Some("api.elevenlabs.io".into());
    chosen
        .save_to(&dir.join(appearance::general::FILE_NAME))
        .unwrap();
    // Saving another switch from the stale copy leaves those three alone.
    stale.general.check_spelling = false;
    stale.save_general().unwrap();
    let saved = Local::load(&dir).general;
    assert!(!saved.check_spelling, "the page's own change is saved");
    assert_eq!(saved.stt_engine, SttEngine::ElevenLabs);
    assert_eq!(saved.elevenlabs_notice, 1);
    assert_eq!(saved.elevenlabs_host.as_deref(), Some("api.elevenlabs.io"));
    let _ = std::fs::remove_dir_all(&dir);
}

fn tempfile_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "ironteams-settings-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn literal_tokens_follow_theme_contrast_and_accent() {
    assert_eq!(literal(ResolvedTheme::Dark, false, None), DARK);
    assert_eq!(literal(ResolvedTheme::Light, false, None), LIGHT);
    assert_eq!(literal(ResolvedTheme::Dark, true, None), CONTRAST_DARK);
    // High contrast keeps its highlights even with an accent.
    assert_eq!(
        literal(ResolvedTheme::Light, true, Some(Rgb::new(1, 2, 3))),
        CONTRAST_LIGHT
    );
    let p = literal(ResolvedTheme::Dark, false, Some(Rgb::new(0x0f, 0x6c, 0xbd)));
    assert_eq!(p.accent_strong, 0x0f6cbdff);
    assert_ne!(p.accent, DARK.accent);
    let l = literal(
        ResolvedTheme::Light,
        false,
        Some(Rgb::new(0x0f, 0x6c, 0xbd)),
    );
    assert_eq!(l.accent, 0x0f6cbdff);
}

/// Every token of the four literal palettes, in `Tokens` order: DARK, LIGHT, CONTRAST_DARK,
/// CONTRAST_LIGHT, as `0xRRGGBBAA` (docs/designs/theme-engine.md, "Values in the four literal
/// palettes"). These are the colours the screens drew before the tokens, except the light
/// palettes' leftovers from the dark one (UI audit 2026-12-17, O1) and the raised dark `fg-subtle`.
#[test]
fn appearance_literal_tokens_keep_todays_colours() {
    let token = |p: &Tokens, name: &str| -> u32 {
        p.get(name).unwrap_or_else(|| panic!("no token {name}"))
    };
    let table: [(&str, [u32; 4]); 49] = [
        ("bg", [0x141414ff, 0xffffffff, 0x000000ff, 0xffffffff]),
        ("surface", [0x292929ff, 0xf0f0f0ff, 0x000000ff, 0xffffffff]),
        (
            "surface-hover",
            [0x333333ff, 0xe0e0e0ff, 0x1f1f1fff, 0xe6e6e6ff],
        ),
        ("selected", [0x2e2e2eff, 0xe8ebfaff, 0x3d3d00ff, 0xd6e4ffff]),
        ("border", [0x3d3d3dff, 0xd1d1d1ff, 0xffffffff, 0x000000ff]),
        ("panel", [0x1f1f1fff, 0xf5f5f5ff, 0x000000ff, 0xffffffff]),
        ("rail", [0x0f0f0fff, 0xebebebff, 0x000000ff, 0xffffffff]),
        ("topbar", [0x0f0f0fff, 0xebebebff, 0x000000ff, 0xffffffff]),
        ("bg-alt", [0x181818ff, 0xf5f5f5ff, 0x181818ff, 0xf5f5f5ff]),
        ("bg-sunk", [0x101010ff, 0xebebebff, 0x101010ff, 0xebebebff]),
        (
            "grid-line",
            [0x3a3a3aff, 0xd1d1d1ff, 0x3a3a3aff, 0x767676ff],
        ),
        (
            "grid-line-soft",
            [0x262626ff, 0xebebebff, 0x262626ff, 0xb3b3b3ff],
        ),
        ("fg", [0xffffffff, 0x242424ff, 0xffffffff, 0x000000ff]),
        ("fg-muted", [0xadadadff, 0x5c5c5cff, 0xffffffff, 0x000000ff]),
        (
            "fg-subtle",
            [0x9a9a9aff, 0x6e6e6eff, 0xe6e6e6ff, 0x1a1a1aff],
        ),
        (
            "fg-strong",
            [0xffffffff, 0x242424ff, 0xffffffff, 0x000000ff],
        ),
        ("accent", [0x7f85f5ff, 0x5b5fc7ff, 0xffff00ff, 0x00009fff]),
        (
            "accent-strong",
            [0x5b5fc7ff, 0x4f52b2ff, 0x1aebffff, 0x00009fff],
        ),
        (
            "on-accent",
            [0xffffffff, 0xffffffff, 0xffffffff, 0xffffffff],
        ),
        (
            "accent-soft",
            [0x3b3d6bff, 0xdfe1faff, 0x3b3d6bff, 0xd6e4ffff],
        ),
        (
            "accent-subtle",
            [0x34365cff, 0xe6e8fbff, 0x34365cff, 0xe0eaffff],
        ),
        (
            "accent-muted",
            [0x2b2d52ff, 0xeeeffcff, 0x2b2d52ff, 0xebf1ffff],
        ),
        (
            "accent-faint",
            [0x17172aff, 0xf6f6fdff, 0x17172aff, 0xf5f8ffff],
        ),
        (
            "accent-wash",
            [0x7f85f526, 0x7f85f526, 0x7f85f526, 0x00009f26],
        ),
        (
            "accent-tint",
            [0x7f85f540, 0x7f85f540, 0x7f85f540, 0x00009f40],
        ),
        (
            "bubble-mine",
            [0x2f2f4aff, 0xe8ebfaff, 0x000000ff, 0xffffffff],
        ),
        (
            "bubble-other",
            [0x292929ff, 0xf5f5f5ff, 0x000000ff, 0xffffffff],
        ),
        (
            "bubble-mention",
            [0x3a3a63ff, 0xdcdff8ff, 0x3a3a63ff, 0xd6e4ffff],
        ),
        ("mention", [0xb4b8ffff, 0x4f52b2ff, 0xffff00ff, 0x00009fff]),
        ("code-bg", [0x1b1b1bff, 0xebebebff, 0x000000ff, 0xffffffff]),
        ("danger", [0xd13438ff, 0xc4314bff, 0xff6b6bff, 0xa80000ff]),
        (
            "danger-hover",
            [0xe04a4fff, 0xa4262cff, 0xe04a4fff, 0x8a0000ff],
        ),
        (
            "on-danger",
            [0xffffffff, 0xffffffff, 0xffffffff, 0xffffffff],
        ),
        (
            "danger-text",
            [0xff8a8dff, 0xb10e1cff, 0xff8a8dff, 0xa80000ff],
        ),
        (
            "danger-soft",
            [0x3b1f22ff, 0xfde7e9ff, 0x3b1f22ff, 0xfde7e9ff],
        ),
        ("warning", [0xffb900ff, 0x8a5a00ff, 0xffb900ff, 0x6b4700ff]),
        (
            "warning-soft",
            [0x3a3320ff, 0xfff4ceff, 0x3a3320ff, 0xfff4ceff],
        ),
        ("success", [0x6bd69bff, 0x237b4bff, 0x6bd69bff, 0x0b6a0bff]),
        (
            "success-soft",
            [0x1e2f27ff, 0xdcf3e5ff, 0x1e2f27ff, 0xdff6ddff],
        ),
        (
            "info-soft",
            [0x1f2a3bff, 0xe6eefaff, 0x1f2a3bff, 0xe6eefaff],
        ),
        (
            "unread-badge",
            [0xc4314bff, 0xc4314bff, 0xffff00ff, 0xa80000ff],
        ),
        ("on-badge", [0xffffffff, 0xffffffff, 0xffffffff, 0xffffffff]),
        (
            "presence-available",
            [0x6bb700ff, 0x6bb700ff, 0x6bb700ff, 0x6bb700ff],
        ),
        (
            "presence-busy",
            [0xc4314bff, 0xc4314bff, 0xc4314bff, 0xc4314bff],
        ),
        (
            "presence-away",
            [0xffaa44ff, 0xffaa44ff, 0xffaa44ff, 0xffaa44ff],
        ),
        (
            "presence-offline",
            [0x8a8886ff, 0x8a8886ff, 0x8a8886ff, 0x8a8886ff],
        ),
        ("scrim", [0x00000080, 0x00000080, 0x00000080, 0x00000080]),
        (
            "overlay-soft",
            [0xffffff10, 0x0000000f, 0xffffff10, 0x0000000f],
        ),
        ("shimmer", [0xffffff14, 0xffffffb0, 0xffffff14, 0xffffffb0]),
    ];
    let palettes = [DARK, LIGHT, CONTRAST_DARK, CONTRAST_LIGHT];
    for (name, values) in table {
        for (p, want) in palettes.iter().zip(values) {
            assert_eq!(
                token(p, name),
                want,
                "{name}: {:08x} != {want:08x}",
                token(p, name)
            );
        }
    }
    assert_eq!(palettes.map(|p| p.dark), [true, false, true, false]);
}

#[test]
fn nav_of_takes_the_panel_as_background() {
    for p in [DARK, LIGHT, CONTRAST_DARK, CONTRAST_LIGHT] {
        let nav = nav_of_literal(&p);
        assert_eq!(nav.bg, p.panel);
        assert_eq!(Tokens { bg: p.bg, ..nav }, p, "only the background moves");
    }
    assert_eq!(nav_of_literal(&DARK).bg, opaque(0x1f1f1f));
}

#[test]
fn look_carries_h24_and_three_regions() {
    let mut l = Local::load(&tempfile_dir("regions"));
    l.appearance.theme = Theme::Light;
    l.appearance.accent = Some(Rgb::new(0x0f, 0x6c, 0xbd));
    let lk = look(&l, None, None, 0);
    assert_eq!(lk.call, lk.content);
    assert_eq!(lk.nav.bg, lk.content.panel);
    assert_eq!(lk.nav, nav_of_literal(&lk.content));
    assert!(!lk.content.dark);
    assert!(!lk.h24, "12-hour is the default");
    l.general.time_format = TimeFormat::H24;
    assert!(look(&l, None, None, 0).h24);
    l.general.time_format = TimeFormat::H12;
    assert!(!look(&l, None, None, 0).h24);
}

#[test]
fn a_code_block_stands_out_from_the_bubble_it_sits_in() {
    for p in [DARK, LIGHT] {
        assert_ne!(p.code_bg, p.bubble_other);
        assert_ne!(p.code_bg, p.bubble_mine);
    }
}

#[test]
fn look_resolves_system_theme_contrast_motion_and_text_scale() {
    let mut l = Local::load(&tempfile_dir("look"));
    let dark_portal = PortalSettings {
        color_scheme: PortalScheme::Dark,
        animations_enabled: Some(false),
        ..Default::default()
    };
    let lk = look(&l, Some(&dark_portal), None, 0);
    assert!(lk.content.dark && lk.reduced_motion && !lk.high_contrast);
    assert!(
        look(&l, None, None, 0).content.dark,
        "no portal: dark, the built-in look"
    );
    l.appearance.theme = Theme::Dark;
    l.appearance.set_font_scale(1.2);
    l.a11y.larger_text = true;
    l.a11y.high_contrast = AutoSwitch::On;
    let lk = look(&l, None, None, 0);
    assert!(lk.content.dark && lk.high_contrast);
    assert!((lk.font_scale - 1.5).abs() < 1e-6);
    assert_eq!(lk.content, CONTRAST_DARK);
}

#[test]
fn local_loads_and_saves_themes() {
    let dir = tempfile_dir("themes");
    let mut l = Local::load(&dir);
    assert_eq!(l.themes, appearance::ThemesFile::default());
    assert_eq!(
        l.theme_choice(),
        appearance::themes::default_choice(),
        "the old System field"
    );
    l.themes.choice = Some(ThemeChoice::Fixed("builtin:dusk".into()));
    l.themes
        .accounts
        .insert("work".into(), "builtin:moss".into());
    l.save_themes().unwrap();
    let back = Local::load(&dir);
    assert_eq!(back.themes, l.themes);
    // Dusk is dark, so a build without themes opens dark.
    assert_eq!(back.appearance.theme, Theme::Dark);
    l.themes.choice = Some(ThemeChoice::Fixed("builtin:harbor".into()));
    l.save_themes().unwrap();
    assert_eq!(Local::load(&dir).appearance.theme, Theme::Light);
    l.themes.choice = Some(appearance::themes::default_choice());
    l.save_themes().unwrap();
    assert_eq!(Local::load(&dir).appearance.theme, Theme::System);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reset_theme_files_resets_choice_account_call_and_fonts() {
    let dir = tempfile_dir("reset-theme");
    let mut l = Local::load(&dir);
    let custom = l
        .themes
        .add("Mine", appearance::themes::builtins()[2].base, false)
        .unwrap();
    l.themes.choice = Some(ThemeChoice::Fixed(custom.clone()));
    l.themes.set_account("work", Some("builtin:moss"));
    l.themes.set_account("home", Some("builtin:ember"));
    l.themes.call = CallChoice::Fixed("builtin:dark".into());
    l.themes.font_ui = Some("Inter".into());
    l.themes.font_code = Some("Fira Code".into());
    l.save_themes().unwrap();
    reset_theme_files(&dir, Some("work")).unwrap();
    let back = Local::load(&dir);
    assert_eq!(
        back.themes.choice,
        Some(appearance::themes::default_choice())
    );
    assert_eq!(back.appearance.theme, Theme::System);
    assert!(!back.themes.accounts.contains_key("work"));
    assert_eq!(
        back.themes.accounts.get("home").map(String::as_str),
        Some("builtin:ember"),
        "another account keeps its theme"
    );
    assert_eq!(back.themes.call, CallChoice::SameAsApp);
    assert_eq!((back.themes.font_ui, back.themes.font_code), (None, None));
    assert_eq!(back.themes.custom.len(), 1, "custom themes stay");
    assert_eq!(back.themes.custom[0].id, custom);
    let _ = std::fs::remove_dir_all(&dir);
}

fn classic_with(messages: Option<appearance::styles::Messages>) -> appearance::StyleChoice {
    appearance::StyleChoice {
        id: appearance::styles::CLASSIC_ID.into(),
        changes: appearance::StyleChanges {
            messages,
            ..Default::default()
        },
    }
}

#[test]
fn an_old_appearance_json_with_compact_gives_classic_with_dense_lines() {
    let dir = tempfile_dir("styles-legacy");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(appearance::prefs::FILE_NAME),
        br#"{"theme": "dark", "message_style": "compact"}"#,
    )
    .unwrap();
    let l = Local::load(&dir);
    assert_eq!(l.styles, appearance::StylesFile::default());
    assert_eq!(
        l.styles.choice, None,
        "no choice yet: derived from today's settings"
    );
    let derived = appearance::styles_file::from_legacy(l.appearance.message_style);
    assert_eq!(
        derived,
        classic_with(Some(appearance::styles::Messages::DenseLines))
    );
    let style = derived.changes.apply(appearance::styles::classic());
    assert_eq!(
        style.choices.messages,
        appearance::styles::Messages::DenseLines
    );
    assert!(
        !dir.join(appearance::styles_file::FILE_NAME).exists(),
        "loading writes nothing"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_downgrade_builds_files_load_unchanged_after_save_styles() {
    let dir = tempfile_dir("styles-downgrade");
    std::fs::create_dir_all(&dir).unwrap();
    // The files an older build wrote, byte for byte.
    let appearance_json = br#"{"theme": "light", "message_style": "flat", "density": "compact"}"#;
    let themes_json = br#"{"choice": {"fixed": "builtin:dusk"}, "custom": []}"#;
    std::fs::write(dir.join(appearance::prefs::FILE_NAME), appearance_json).unwrap();
    std::fs::write(dir.join(appearance::themes::FILE_NAME), themes_json).unwrap();
    let before = Local::load(&dir);
    let mut l = before.clone();
    l.styles.choice = Some(appearance::StyleChoice {
        id: appearance::styles::CALM_ID.into(),
        changes: Default::default(),
    });
    l.save_styles().unwrap();
    assert_eq!(
        std::fs::read(dir.join(appearance::prefs::FILE_NAME)).unwrap(),
        appearance_json,
        "Calm's messages are the Flat already there: appearance.json is not written"
    );
    assert_eq!(
        std::fs::read(dir.join(appearance::themes::FILE_NAME)).unwrap(),
        themes_json
    );
    let back = Local::load(&dir);
    assert_eq!(back.appearance, before.appearance);
    assert_eq!(back.themes, before.themes);
    assert_eq!(back.styles, l.styles);
    let _ = std::fs::remove_dir_all(&dir);
}

/// From L5 the style owns the message style: every save writes it back to appearance.json
/// (Dense lines as `compact`), so an older build shows the same messages; the other fields stay.
#[test]
fn save_styles_writes_the_message_style_back_for_older_builds() {
    use appearance::MessageStyle;
    use appearance::styles::Messages;
    let dir = tempfile_dir("styles-write-back");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(appearance::prefs::FILE_NAME),
        br#"{"theme": "light", "message_style": "bubbles", "show_avatars": false}"#,
    )
    .unwrap();
    let mut l = Local::load(&dir);
    let calm = appearance::StyleChoice {
        id: appearance::styles::CALM_ID.into(),
        changes: Default::default(),
    };
    for (choice, want) in [
        (
            classic_with(Some(Messages::DenseLines)),
            MessageStyle::Compact,
        ),
        (calm, MessageStyle::Flat),
        (classic_with(None), MessageStyle::Bubbles),
    ] {
        l.styles.choice = Some(choice);
        l.save_styles().unwrap();
        let back = Local::load(&dir);
        assert_eq!(back.appearance.message_style, want);
        assert_eq!(back.appearance.theme, appearance::Theme::Light);
        assert!(!back.appearance.show_avatars, "the other fields stay");
        assert_eq!(back.styles, l.styles);
    }
    // A trial is not the saved style: it is not written back either.
    l.style_trial = Some(classic_with(Some(Messages::Flat)));
    l.save_styles().unwrap();
    assert_eq!(
        Local::load(&dir).appearance.message_style,
        MessageStyle::Bubbles
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_corrupt_styles_json_becomes_bad_and_classic_applies() {
    let dir = tempfile_dir("styles-corrupt");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(appearance::styles_file::FILE_NAME);
    std::fs::write(&path, b"{ \"choice\": ").unwrap();
    let l = Local::load(&dir);
    assert_eq!(l.styles, appearance::StylesFile::default());
    assert!(!path.exists());
    assert_eq!(
        std::fs::read(dir.join("styles.json.bad")).unwrap(),
        b"{ \"choice\": "
    );
    // No choice and the default message style: plain Classic.
    assert_eq!(
        appearance::styles_file::from_legacy(l.appearance.message_style),
        classic_with(None)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_style_trial_is_never_written() {
    let dir = tempfile_dir("styles-trial");
    let mut l = Local::load(&dir);
    l.style_trial = Some(appearance::StyleChoice {
        id: appearance::styles::CALM_ID.into(),
        changes: Default::default(),
    });
    l.save_styles().unwrap();
    let text = std::fs::read_to_string(dir.join(appearance::styles_file::FILE_NAME)).unwrap();
    assert!(!text.contains("calm"), "{text}");
    let back = Local::load(&dir);
    assert_eq!(back.style_trial, None);
    assert_eq!(back.styles.choice, None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reset_look_files_picks_classic_and_keeps_custom_styles() {
    let dir = tempfile_dir("reset-look");
    let mut l = Local::load(&dir);
    let custom = l.styles.add("Mine", appearance::styles::classic()).unwrap();
    l.styles.choice = Some(appearance::StyleChoice {
        id: custom.clone(),
        changes: appearance::StyleChanges {
            spacing: Some(0),
            ..Default::default()
        },
    });
    l.save_styles().unwrap();
    reset_look_files(&dir).unwrap();
    let back = Local::load(&dir);
    assert_eq!(back.styles.choice, Some(classic_with(None)));
    assert_eq!(back.styles.custom.len(), 1, "custom styles stay");
    assert_eq!(back.styles.custom[0].id, custom);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn look_uses_the_account_entry_and_the_clock() {
    let mut l = Local::load(&tempfile_dir("look-account"));
    l.themes.choice = Some(ThemeChoice::Pair {
        light: "builtin:harbor".into(),
        dark: "builtin:moss".into(),
        switch: Switch::Schedule {
            light_from: 480,
            dark_from: 1140,
        },
    });
    let lk = look(&l, None, None, 1139);
    assert_eq!(lk.theme_id, "builtin:harbor");
    assert!(lk.schedule && !lk.accent_applies);
    assert!(!lk.content.dark, "Harbor's content is light");
    assert!(lk.nav.dark, "and its nav dark");
    assert_eq!(look(&l, None, None, 1140).theme_id, "builtin:moss");
    assert_eq!(look(&l, None, None, 479).theme_id, "builtin:moss");
    l.themes.set_account("work", Some("builtin:dusk"));
    let lk = look(&l, None, Some("work"), 1139);
    assert_eq!(lk.theme_id, "builtin:dusk");
    assert!(!lk.schedule, "an account theme is one fixed theme");
    assert_eq!(lk.content.bg, opaque(0x17141c));
    assert_eq!(
        look(&l, None, Some("home"), 1139).theme_id,
        "builtin:harbor",
        "another account uses the app choice"
    );
}

#[test]
fn font_steps_land_on_round_values_and_clamp() {
    assert_eq!(step_font_scale(1.0, 1), 1.05);
    assert_eq!(step_font_scale(1.0, -1), 0.95);
    assert_eq!(step_font_scale(1.03, 1), 1.1, "snaps to 1.05, then steps");
    assert_eq!(step_font_scale(2.0, 1), 2.0);
    assert_eq!(step_font_scale(0.75, -1), 0.75);
}

#[test]
fn notify_rows_group_and_read_delivery() {
    let rows = notify_rows(None);
    assert_eq!(rows.len(), Kind::ALL.len());
    assert!(rows.iter().all(|r| r.value.is_empty()));
    assert_eq!(rows[0].group, "Chat");
    assert_eq!(rows[1].group, "");
    assert_eq!(rows[4].group, "Teams and channels");
    let s = NotificationSettings::from_properties(&json!({
        "userPersonalSettings": "{\"toastSettings\":{\"Chat\":false},\"activityGenerationSettings\":{\"Chat\":true}}"
    }));
    assert_eq!(notify_rows(Some(&s))[0].value, "feed");
}

#[test]
fn privacy_rows_are_disabled_until_read() {
    assert!(privacy_rows(None).iter().all(|r| !r.enabled && !r.on));
    let p = PrivacySettings {
        read_receipts: true,
        ..Default::default()
    };
    let rows = privacy_rows(Some(&p));
    assert!(rows.iter().all(|r| r.enabled));
    assert_eq!(rows[0].key, "read-receipts");
    assert!(rows[0].on);
}

#[test]
fn dry_runs_build_the_documented_requests() {
    let r = dry_run_privacy("https://chat.invalid", PrivacyFlag::ReadReceipts, false);
    assert_eq!(
        r.dry_run(),
        "PUT https://chat.invalid/v1/users/ME/properties?name=readReceiptsEnabled\n{\"readReceiptsEnabled\":\"false\"}"
    );
    let cur = NotificationSettings::from_properties(&json!({}));
    let n = dry_run_notify(
        "https://chat.invalid",
        &cur,
        Kind::ChatMessage,
        Delivery::Off,
    );
    assert!(n.url.ends_with("?name=userPersonalSettings"));
    assert!(
        cur.delivery(Kind::ChatMessage).is_none(),
        "current is untouched"
    );
    let u = dry_run_remove("https://mt.invalid", ContactList::Blocked, "8:orgid:x");
    assert_eq!(
        u.dry_run(),
        "POST https://mt.invalid/beta/userSettings/blocklist/manage\n{\"remove\":[\"8:orgid:x\"]}"
    );
}

#[test]
fn find_matches_labels_pages_and_keywords() {
    assert!(find("  ").is_empty());
    let dark: Vec<_> = find("dark").iter().map(|f| f.label).collect();
    assert_eq!(dark, ["Theme"]);
    assert!(find("CAPTIONS").iter().all(|f| f.page == "accessibility"));
    assert!(find("block calls").iter().any(|f| f.page == "privacy"));
    assert!(find("zzz").is_empty());
}

/// From L5 the message style is the Messages row of Customize, under Look: the search finds it
/// there in both languages, and the old row's entry is gone.
#[test]
fn the_message_style_is_found_under_customize() {
    for q in [
        "message style",
        "messages",
        "bubble",
        "flat",
        "dense lines",
        "slack",
        "الرسائل",
        "فقاعات",
        "مسطحة",
        "سطور متقاربة",
    ] {
        assert!(
            find(q)
                .iter()
                .any(|f| f.page == "appearance" && f.label == "Customize"),
            "{q}"
        );
    }
    assert!(
        find("message style")
            .iter()
            .all(|f| f.label != "Message style"),
        "the old row's entry is gone"
    );
}

#[test]
fn the_look_and_its_recovery_are_found_in_both_languages() {
    for (q, label) in [
        ("look", "Look"),
        ("classic", "Look"),
        ("الشكل", "Look"),
        ("كلاسيكي", "Look"),
        ("back to default", "Back to default"),
        ("reset look", "Back to default"),
        ("رجوع للافتراضي", "Back to default"),
        ("إعادة ضبط الشكل", "Back to default"),
        ("calm", "Look"),
        ("هادئ", "Look"),
        ("customize", "Customize"),
        ("corners", "Customize"),
        ("save as my own", "Customize"),
        ("تخصيص", "Customize"),
        ("الزوايا", "Customize"),
        ("الحركة", "Customize"),
        ("cards", "Chat list"),
        ("chat list lines", "Chat list"),
        ("كروت", "Chat list"),
        ("copy look", "Copy look"),
        ("share look", "Copy look"),
        ("انسخ الشكل", "Copy look"),
        ("import look", "Import look"),
        ("paste", "Import look"),
        ("استيراد", "Import look"),
    ] {
        assert!(
            find(q)
                .iter()
                .any(|f| f.page == "appearance" && f.label == label),
            "{q}"
        );
    }
}

#[test]
fn what_a_message_shows_is_found_on_the_appearance_page() {
    for (q, label) in [
        ("avatar", "Show avatars"),
        ("photo", "Show avatars"),
        ("timestamp", "Show time stamps"),
        ("reactions", "Show reactions"),
    ] {
        assert!(
            find(q)
                .iter()
                .any(|f| f.page == "appearance" && f.label == label),
            "{q}"
        );
    }
}

#[test]
fn the_app_bar_settings_are_found_on_the_appearance_page() {
    for q in ["app bar", "sidebar", "narrow icons"] {
        let hits: Vec<_> = find(q)
            .into_iter()
            .filter(|f| f.label == "Auto collapse app bar")
            .collect();
        assert_eq!(hits.len(), 1, "{q}");
        assert_eq!(hits[0].page, "appearance");
    }
    // The App bar choice of the Customize sheet replaced "Show app names" (PR L1).
    assert!(find("app bar").iter().all(|f| f.label != "Show app names"));
    for q in [
        "app bar",
        "app names",
        "top",
        "icons",
        "شريط التطبيقات",
        "أيقونات",
    ] {
        assert!(
            find(q)
                .iter()
                .any(|f| f.page == "appearance" && f.label == "Customize"),
            "{q}"
        );
    }
}

#[test]
fn the_graphics_setting_is_found_on_the_general_page() {
    for q in ["graphics", "gpu", "cpu", "memory"] {
        assert!(
            find(q)
                .iter()
                .any(|f| f.page == "general" && f.label == "Graphics"),
            "{q}"
        );
    }
}

#[test]
fn problem_reports_are_found_on_the_privacy_page() {
    for q in ["problem reports", "reports sent", "telemetry"] {
        assert!(
            find(q).iter().any(|f| f.page == "privacy"
                && (f.label == "Send problem reports" || f.label == "Reports sent")),
            "{q}"
        );
    }
}

#[test]
fn crash_reports_are_found_on_the_privacy_page() {
    for q in ["crash", "freeze", "telemetry", "diagnostic", "privacy"] {
        assert!(
            find(q)
                .iter()
                .any(|f| f.page == "privacy" && f.label == "Send crash reports"),
            "{q}"
        );
    }
}

#[test]
fn the_chats_page_is_listed_after_general_and_its_settings_are_found() {
    assert_eq!(page_title("chats"), "Chats and channels");
    let keys: Vec<_> = PAGES.iter().map(|(k, _)| *k).collect();
    assert_eq!(&keys[..2], ["general", "chats"]);
    let on_chats = |q: &str| {
        find(q)
            .into_iter()
            .filter(|f| f.page == "chats")
            .map(|f| f.label)
            .collect::<Vec<_>>()
    };
    assert_eq!(on_chats("link preview"), ["Link previews"]);
    assert_eq!(
        on_chats("when i open a chat"),
        ["When I open a chat take me to"]
    );
    assert_eq!(on_chats("enter"), ["Press Enter to send"]);
    assert!(on_chats("read receipts").contains(&"Read receipts"));
}

#[test]
fn the_storage_page_is_listed_and_its_settings_are_found() {
    assert_eq!(page_title("storage"), "Storage");
    assert!(PAGES.iter().any(|(k, _)| *k == "storage"));
    let on_storage = |q: &str| {
        find(q)
            .into_iter()
            .filter(|f| f.page == "storage")
            .map(|f| f.label)
            .collect::<Vec<_>>()
    };
    assert_eq!(on_storage("media cache limit"), ["Media cache limit"]);
    assert_eq!(on_storage("backup"), ["Delete old update backups"]);
    assert!(on_storage("free up space").contains(&"Clear all cached data"));
    assert!(on_storage("disk").len() >= 4);
}

#[test]
fn the_speech_page_is_listed_after_storage_and_its_settings_are_found() {
    assert_eq!(page_title("speech"), "Speech to text");
    let keys: Vec<_> = PAGES.iter().map(|(k, _)| *k).collect();
    let at = keys.iter().position(|k| *k == "storage").unwrap();
    assert_eq!(keys[at + 1], "speech");
    let on_speech = |q: &str| {
        find(q)
            .into_iter()
            .filter(|f| f.page == "speech")
            .map(|f| f.label)
            .collect::<Vec<_>>()
    };
    for word in ["transcribe", "speech", "voice"] {
        assert_eq!(on_speech(word).len(), 7, "{word}");
    }
    assert_eq!(on_speech("whisper").len(), 6, "all but the key row");
    // The engine rows (ElevenLabs) are found by their own words, and the page title finds all.
    assert_eq!(on_speech("elevenlabs"), ["Engine", "ElevenLabs key"]);
    assert_eq!(on_speech("api key"), ["ElevenLabs key"]);
    assert_eq!(on_speech("dictate"), ["Dictation in the message box"]);
    assert_eq!(on_speech("speed test"), ["Run the speed test again"]);
    assert_eq!(on_speech("delete transcripts"), ["Delete transcripts"]);
    assert_eq!(on_speech("set up"), ["Download"]);
    assert_eq!(on_speech("uninstall"), ["Remove speech to text"]);
    // The page title is searched too.
    assert_eq!(on_speech("speech to text").len(), 7);
}

#[test]
fn the_keyboard_shortcuts_page_is_listed_and_its_settings_are_found() {
    assert_eq!(page_title("shortcuts"), "Keyboard shortcuts");
    assert!(PAGES.iter().any(|(k, _)| *k == "shortcuts"));
    let on_shortcuts = |q: &str| {
        find(q)
            .into_iter()
            .filter(|f| f.page == "shortcuts")
            .map(|f| f.label)
            .collect::<Vec<_>>()
    };
    assert_eq!(on_shortcuts("rebind"), ["Change a keyboard shortcut"]);
    assert!(on_shortcuts("hotkey").contains(&"Reset all shortcuts"));
    // The page's title is part of what a search matches, so both settings come up.
    assert_eq!(on_shortcuts("keyboard").len(), 2);
}

#[test]
fn raw_alsa_entries_hide_unless_asked_or_chosen() {
    let d = |id: &str, def: bool| devices::AudioDevice {
        id: id.into(),
        name: id.into(),
        is_default: def,
        channels: 2,
        sample_rates: vec![48_000],
    };
    let list = [
        d("alsa:default", true),
        d("alsa:pipewire", false),
        d("alsa:hw:CARD=0,DEV=0", false),
        d("alsa:front:CARD=PCH,DEV=0", false),
    ];
    let ids = |v: Vec<DeviceRow>| v.into_iter().map(|r| r.0).collect::<Vec<_>>();
    assert_eq!(
        ids(audio_rows(&list, false, None)),
        ["alsa:default", "alsa:pipewire"]
    );
    assert_eq!(
        audio_rows(&list, false, None)[0].1,
        "alsa:default (default)"
    );
    assert_eq!(audio_rows(&list, true, None).len(), 4);
    assert_eq!(
        audio_rows(&list, false, Some("alsa:hw:CARD=0,DEV=0")).len(),
        3
    );
}

#[test]
fn org_rows_mark_the_home_org_active_for_organizations() {
    let mut cfg = session::Config::default();
    cfg.normalize();
    let t = |id: &str, home: bool| Tenant {
        id: id.into(),
        name: format!("Org {id}"),
        domain: None,
        is_home: home,
        invitation_redeemed: true,
        user_type: None,
    };
    let live = [t("home-id", true), t("guest-id", false)];
    let rows = org_rows(&cfg, Some(&live));
    assert!(rows[0].active && !rows[1].active);
    cfg.switch_tenant("guest-id").unwrap();
    let rows = org_rows(&cfg, Some(&live));
    assert!(!rows[0].active && rows[1].active);
    assert!(org_rows(&cfg, None).is_empty(), "nothing cached yet");
}

#[test]
fn permission_rows_merge_teams_asks_with_saved_grants() {
    let mut g = Grants::default();
    g.set("app-b", DevicePermission::Geolocation, true);
    let asks = [AppAsk {
        id: "app-a".into(),
        name: "Alpha".into(),
        requested: vec![DevicePermission::Media],
    }];
    let rows = permission_rows(&asks, &g, &g.to_json());
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].1, "Alpha");
    assert_eq!(rows[0].2, [(DevicePermission::Media, false)]);
    assert_eq!(rows[1].0, "app-b");
    assert_eq!(rows[1].2, [(DevicePermission::Geolocation, true)]);
}

// ---- which events notify (chat plan 9.1) ----

fn mention(kind: MentionKind, mri: &str) -> Mention {
    Mention {
        item_id: 0,
        mri: mri.into(),
        display_name: "x".into(),
        kind,
    }
}

const CHAT: &str = "19:abc@thread.v2";
const CHANNEL: &str = "19:abc@thread.tacv2";

#[test]
fn incoming_messages_map_to_the_notification_types() {
    let me = "8:orgid:me";
    let kind = |c, reply, m: &[Mention]| incoming_kind(c, reply, m, me);
    assert_eq!(kind(CHAT, false, &[]), Kind::ChatMessage);
    assert_eq!(kind("19:a_b@unq.gbl.spaces", false, &[]), Kind::ChatMessage);
    assert_eq!(
        kind(CHAT, false, &[mention(MentionKind::Person, me)]),
        Kind::ChatMention
    );
    assert_eq!(
        kind(
            CHAT,
            false,
            &[mention(MentionKind::Person, "8:orgid:other")]
        ),
        Kind::ChatMessage,
        "someone else's mention is a plain chat message"
    );
    assert_eq!(
        kind(CHAT, false, &[mention(MentionKind::Everyone, CHAT)]),
        Kind::ChatEveryoneMention
    );
    assert_eq!(kind(CHANNEL, false, &[]), Kind::ChannelPost);
    assert_eq!(kind(CHANNEL, true, &[]), Kind::ChannelReply);
    assert_eq!(
        kind(CHANNEL, true, &[mention(MentionKind::Person, me)]),
        Kind::PersonMention,
        "a mention of me beats the reply type"
    );
    assert_eq!(
        kind(CHANNEL, false, &[mention(MentionKind::Channel, CHANNEL)]),
        Kind::ChannelMention
    );
    assert_eq!(
        kind(CHANNEL, false, &[mention(MentionKind::Team, "19:t")]),
        Kind::TeamMention
    );
    assert_eq!(
        kind(CHANNEL, false, &[mention(MentionKind::Tag, "tag:1")]),
        Kind::TagMention
    );
}

fn prefs(json: serde_json::Value) -> NotificationSettings {
    NotificationSettings::from_properties(&json!({ "userPersonalSettings": json.to_string() }))
}

fn now() -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::parse_from_rfc3339("2026-11-19T12:00:00Z")
        .unwrap()
        .into()
}

fn shows(b: Banner) -> bool {
    matches!(b, Banner::Show { .. })
}

#[test]
fn without_settings_every_event_notifies_as_before() {
    for k in Kind::ALL {
        assert_eq!(
            banner_decision(None, k, false, now()),
            Banner::Show { preview: true }
        );
    }
    // A type Teams has no value for also notifies.
    let n = prefs(json!({"toastSettings": {"Chat": false}}));
    assert!(shows(banner_decision(Some(&n), Kind::Reply, false, now())));
}

#[test]
fn each_types_own_switch_decides() {
    let n = prefs(json!({
        "toastSettings": {"Chat": true, "Mention_Person": true, "Like": false,
                          "Visible_ChannelNewMessage_v2": false},
        "activityGenerationSettings": {"Chat": true, "Mention_Person": true, "Like": true,
                                       "Visible_ChannelNewMessage_v2": false},
    }));
    let d = |k| banner_decision(Some(&n), k, false, now());
    assert!(shows(d(Kind::ChatMessage)), "banner and feed");
    assert!(shows(d(Kind::PersonMention)));
    assert_eq!(d(Kind::Like), Banner::Hidden(Hidden::Delivery), "feed only");
    assert_eq!(
        d(Kind::ChannelPost),
        Banner::Hidden(Hidden::Delivery),
        "off"
    );
}

#[test]
fn mute_and_pause_beat_every_type() {
    let n = prefs(json!({
        "toastSettings": {"Chat": true, "temporarilyPauseUntil": "2026-11-19T13:00:00.000Z"},
        "activityGenerationSettings": {"Chat": true},
    }));
    assert_eq!(
        banner_decision(Some(&n), Kind::ChatMessage, false, now()),
        Banner::Hidden(Hidden::Paused)
    );
    // The pause is over one hour later.
    let later = now() + chrono::Duration::hours(2);
    assert!(shows(banner_decision(
        Some(&n),
        Kind::ChatMessage,
        false,
        later
    )));
    // The tray's mute wins, with or without settings.
    assert_eq!(
        banner_decision(Some(&n), Kind::ChatMessage, true, later),
        Banner::Hidden(Hidden::Muted)
    );
    assert_eq!(
        banner_decision(None, Kind::ChatMessage, true, now()),
        Banner::Hidden(Hidden::Muted)
    );
    // An unreadable end time is not a pause.
    let bad = prefs(json!({"toastSettings": {"temporarilyPauseUntil": "soon"}}));
    assert!(shows(banner_decision(
        Some(&bad),
        Kind::ChatMessage,
        false,
        now()
    )));
}

#[test]
fn the_preview_switch_only_changes_the_text() {
    let off = prefs(json!({"toastSettings": {"ShowPreviewInToasts": false}}));
    assert_eq!(
        banner_decision(Some(&off), Kind::ChatMessage, false, now()),
        Banner::Show { preview: false }
    );
    let on = prefs(json!({"toastSettings": {"ShowPreviewInToasts": true}}));
    assert_eq!(
        banner_decision(Some(&on), Kind::ChatMessage, false, now()),
        Banner::Show { preview: true }
    );
    assert_eq!(banner_body(true, "hello".into()), "hello");
    assert_eq!(banner_body(false, "hello".into()), "New message");
}

#[test]
fn call_quality_questions_are_asked_sometimes_until_another_choice_is_saved() {
    assert_eq!(
        CallsPrefs::default().ask_feedback,
        call_feedback::Ask::Sometimes
    );
    let p: CallsPrefs = serde_json::from_str("{}").unwrap();
    assert_eq!(p.ask_feedback, call_feedback::Ask::Sometimes);
    let p: CallsPrefs = serde_json::from_str(r#"{"ask_feedback":"always"}"#).unwrap();
    assert_eq!(p.ask_feedback, call_feedback::Ask::Always);
}

#[test]
fn confirm_leave_is_off_until_switched_on_and_kept() {
    assert!(!CallsPrefs::default().confirm_leave);
    let p: CallsPrefs = serde_json::from_str(r#"{"push_to_talk":true}"#).unwrap();
    assert!(!p.confirm_leave, "an old file has none");
    let dir = tempfile_dir("confirm-leave");
    let mut l = Local::load(&dir);
    l.calls.confirm_leave = true;
    l.save_calls().unwrap();
    assert!(Local::load(&dir).calls.confirm_leave);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_desktop_call_window_is_on_without_a_settings_file() {
    assert!(CallsPrefs::default().desktop_window);
}

#[test]
fn a_calls_file_without_the_desktop_call_window_reads_as_on() {
    let p: CallsPrefs = serde_json::from_str("{}").unwrap();
    assert!(p.desktop_window);
    let p: CallsPrefs = serde_json::from_str(r#"{"push_to_talk":true}"#).unwrap();
    assert!(p.desktop_window, "an old file has none");
}

#[test]
fn the_desktop_call_window_switched_off_stays_off() {
    let p: CallsPrefs = serde_json::from_str(r#"{"desktop_window":false}"#).unwrap();
    assert!(!p.desktop_window);
    let dir = tempfile_dir("desktop-window");
    let mut l = Local::load(&dir);
    l.calls.desktop_window = false;
    l.save_calls().unwrap();
    assert!(!Local::load(&dir).calls.desktop_window);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_place_of_the_desktop_call_window_is_kept() {
    let old: CallsPrefs = serde_json::from_str(r#"{"desktop_window":true}"#).unwrap();
    assert_eq!(old.desktop_window_place, None, "an old file has none");
    let place = CallWindowPlace {
        monitor: "DP-1".into(),
        x: -1900,
        y: 40,
    };
    let dir = tempfile_dir("desktop-window-place");
    let mut l = Local::load(&dir);
    l.calls.desktop_window_place = Some(place.clone());
    l.save_calls().unwrap();
    assert_eq!(Local::load(&dir).calls.desktop_window_place, Some(place));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_place_travels_as_a_command_argument() {
    for monitor in ["DP-1", "Monitor #1 left", ""] {
        let place = CallWindowPlace {
            monitor: monitor.into(),
            x: -1900,
            y: 40,
        };
        assert_eq!(CallWindowPlace::from_arg(&place.to_arg()), Some(place));
    }
    for bad in ["", "12", "12 40", "a 40 DP-1", "12 b DP-1"] {
        assert_eq!(CallWindowPlace::from_arg(bad), None, "{bad:?}");
    }
}

#[test]
fn push_to_talk_is_off_until_switched_on() {
    assert!(!CallsPrefs::default().push_to_talk);
    let p: CallsPrefs = serde_json::from_str(r#"{"ask_feedback":"never"}"#).unwrap();
    assert!(!p.push_to_talk, "an old file has none");
    let p: CallsPrefs = serde_json::from_str(r#"{"push_to_talk":true}"#).unwrap();
    assert!(p.push_to_talk);
}

#[test]
fn the_ringtone_defaults_to_the_default_sound_and_survives_a_save() {
    use super::super::ringtone::RingtoneChoice;
    assert_eq!(CallsPrefs::default().ringtone, RingtoneChoice::Teams);
    assert_eq!(CallsPrefs::default().ringtone.slug(), "default");
    // New users, and a file that never saved a ringtone, get the new default.
    let p: CallsPrefs = serde_json::from_str("{}").unwrap();
    assert_eq!(p.ringtone, RingtoneChoice::Teams);
    let p: CallsPrefs = serde_json::from_str(r#"{"ask_feedback":"never"}"#).unwrap();
    assert_eq!(p.ringtone, RingtoneChoice::Teams, "an old file has none");
    assert_eq!(p.ringtone_file, None);
    let p = CallsPrefs {
        ringtone: RingtoneChoice::Pulse,
        ..Default::default()
    };
    let json = serde_json::to_string(&p).unwrap();
    assert!(json.contains("\"pulse\""), "{json}");
    assert_eq!(serde_json::from_str::<CallsPrefs>(&json).unwrap(), p);
}

#[test]
fn a_saved_ringtone_choice_is_kept_whatever_it_is() {
    use super::super::ringtone::RingtoneChoice;
    for (saved, want) in [
        ("chime", RingtoneChoice::Chime),
        ("soft", RingtoneChoice::Soft),
        ("pulse", RingtoneChoice::Pulse),
        ("default", RingtoneChoice::Teams),
        ("ironteams", RingtoneChoice::IronTeams),
        ("custom", RingtoneChoice::Custom),
    ] {
        let json = format!(r#"{{"ringtone":"{saved}"}}"#);
        let p: CallsPrefs = serde_json::from_str(&json).unwrap();
        assert_eq!(p.ringtone, want, "{saved}");
    }
    let json = r#"{"ringtone":"custom","ringtone_file":"/a/b.wav"}"#;
    let p: CallsPrefs = serde_json::from_str(json).unwrap();
    assert_eq!(p.ringtone_file.as_deref(), Some("/a/b.wav"));
}

#[test]
fn a_file_that_says_default_moves_to_the_teams_sounds_and_the_other_choices_stay() {
    use super::super::ringtone::RingtoneChoice;
    use super::super::sounds::SoundPrefs;
    // "default" was IronTeams's own sound before the Teams originals: it now names those.
    let p: SoundPrefs = serde_json::from_str(r#"{"message":"default"}"#).unwrap();
    assert_eq!(p.message, RingtoneChoice::Teams);
    let p: CallsPrefs = serde_json::from_str(r#"{"ringtone":"default"}"#).unwrap();
    assert_eq!(p.ringtone, RingtoneChoice::Teams);
    for (saved, want) in [
        ("chime", RingtoneChoice::Chime),
        ("soft", RingtoneChoice::Soft),
        ("pulse", RingtoneChoice::Pulse),
        ("custom", RingtoneChoice::Custom),
        ("ironteams", RingtoneChoice::IronTeams),
    ] {
        let p: SoundPrefs = serde_json::from_str(&format!(r#"{{"message":"{saved}"}}"#)).unwrap();
        assert_eq!(p.message, want, "{saved}");
        let p: CallsPrefs = serde_json::from_str(&format!(r#"{{"ringtone":"{saved}"}}"#)).unwrap();
        assert_eq!(p.ringtone, want, "{saved}");
    }
    // One of Teams' other sounds is kept too, and so is the urgent choice.
    let p: SoundPrefs = serde_json::from_str(r#"{"message":"vibe","urgent":"escalate"}"#).unwrap();
    assert_eq!(p.message.slug(), "vibe");
    assert_eq!(p.urgent.slug(), "escalate");
    let p: CallsPrefs = serde_json::from_str(r#"{"ringtone":"wish-granted"}"#).unwrap();
    assert_eq!(p.ringtone.slug(), "wish-granted");
    // The download switch is on in every file that never said, and a saved off is kept.
    let old: SoundPrefs = serde_json::from_str(r#"{"message":"soft"}"#).unwrap();
    assert!(old.download_teams_sounds);
    let off = SoundPrefs {
        download_teams_sounds: false,
        ..SoundPrefs::default()
    };
    let json = serde_json::to_string(&off).unwrap();
    assert_eq!(serde_json::from_str::<SoundPrefs>(&json).unwrap(), off);
}

#[test]
fn the_message_sound_defaults_to_the_default_and_a_saved_choice_is_kept() {
    use super::super::ringtone::RingtoneChoice;
    use super::super::sounds::SoundPrefs;
    assert_eq!(SoundPrefs::default().message, RingtoneChoice::Teams);
    let p: SoundPrefs = serde_json::from_str("{}").unwrap();
    assert_eq!(p.message, RingtoneChoice::Teams);
    assert_eq!(p.message_file, None);
    let p: SoundPrefs = serde_json::from_str(r#"{"message":"soft"}"#).unwrap();
    assert_eq!(p.message, RingtoneChoice::Soft);
    // Saved through Local, read back by a fresh load.
    let dir = tempfile_dir("sounds");
    let mut l = Local::load(&dir);
    assert_eq!(l.sounds.message, RingtoneChoice::Teams, "no file yet");
    l.sounds.message = RingtoneChoice::Custom;
    l.sounds.message_file = Some("/a/ping.mp3".into());
    l.save_sounds().unwrap();
    assert_eq!(Local::load(&dir).sounds, l.sounds);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- files and app grants (X1.6, X1.7) ----

#[test]
fn office_files_open_in_the_ironteams_preview_until_another_choice_is_saved() {
    assert_eq!(FilesPrefs::default().open_office_in, OpenFilesIn::IronTeams);
    let p: FilesPrefs = serde_json::from_str("{}").unwrap();
    assert_eq!(p.open_office_in, OpenFilesIn::IronTeams);
    let p: FilesPrefs = serde_json::from_str(r#"{"open_office_in":"kelma"}"#).unwrap();
    assert_eq!(p.open_office_in, OpenFilesIn::IronTeams);
    let p: FilesPrefs = serde_json::from_str(r#"{"open_office_in":"desktop"}"#).unwrap();
    assert_eq!(p.open_office_in, OpenFilesIn::Desktop);
}

#[test]
fn settings_write_the_grants_file_the_web_host_reads() {
    assert_eq!(PERMISSIONS_FILE, "app-grants.json");
    let dir = tempfile_dir("grants");
    let mut l = Local::load(&dir);
    l.grants.set("app-1", DevicePermission::Media, true);
    l.grants.set("app-1", DevicePermission::Geolocation, false);
    l.save_grants().unwrap();
    // What the web host does with the file.
    let text = std::fs::read_to_string(dir.join("app-grants.json")).unwrap();
    let g = Grants::from_json(&serde_json::from_str(&text).unwrap());
    assert!(g.allowed("app-1", DevicePermission::Media));
    assert!(!g.allowed("app-1", DevicePermission::Geolocation));
    assert!(!g.allowed("app-2", DevicePermission::Media));
    // And back into Settings.
    assert_eq!(Local::load(&dir).grants, l.grants);
}

#[test]
fn a_grant_change_keeps_what_the_store_saved_since_settings_loaded() {
    let dir = tempfile_dir("grant-rmw");
    let mut l = Local::load(&dir);
    // The Store grants another app after Settings read the (empty) file.
    let mut store = Grants::default();
    store.set("store-app", DevicePermission::Media, true);
    write_json(&dir.join(PERMISSIONS_FILE), &store.to_json()).unwrap();
    l.set_grant("settings-app", DevicePermission::Geolocation, true)
        .unwrap();
    let text = std::fs::read_to_string(dir.join(PERMISSIONS_FILE)).unwrap();
    let saved = Grants::from_json(&serde_json::from_str(&text).unwrap());
    assert_eq!(saved.to_json(), l.grants.to_json());
    assert!(saved.allowed("store-app", DevicePermission::Media));
    assert!(saved.allowed("settings-app", DevicePermission::Geolocation));
}

#[test]
fn grants_from_the_first_settings_build_are_still_read_once() {
    let dir = tempfile_dir("grants-legacy");
    let mut g = Grants::default();
    g.set("old-app", DevicePermission::Media, true);
    write_json(&dir.join("app-permissions.json"), &g.to_json()).unwrap();
    assert_eq!(Local::load(&dir).grants, g);
    // Once the new file exists it wins.
    write_json(&dir.join("app-grants.json"), &Grants::default().to_json()).unwrap();
    assert_eq!(Local::load(&dir).grants, Grants::default());
}

#[test]
fn a_personal_account_row_is_marked_teams_free() {
    let mut cfg = session::Config::default();
    cfg.normalize();
    cfg.add_personal_account("home").unwrap();
    let rows = account_rows(&cfg, &appearance::ThemesFile::default());
    let row = |label: &str| rows.iter().find(|r| r.label == label).unwrap().clone();
    assert!(row("home").personal);
    assert_eq!(row("home").upn, "", "no sign-in name yet");
    assert!(
        !row(&cfg.accounts[0].label).personal,
        "a work account is not marked"
    );
}

#[test]
fn account_rows_carry_the_theme() {
    let mut cfg = session::Config::default();
    cfg.normalize();
    cfg.add_account("work").unwrap();
    let mut themes = appearance::ThemesFile::default();
    themes.set_account("work", Some("builtin:moss"));
    let rows = account_rows(&cfg, &themes);
    assert_eq!(rows.len(), 2);
    let theme_of = |label: &str| {
        rows.iter()
            .find(|r| r.label == label)
            .unwrap()
            .theme
            .clone()
    };
    assert_eq!(theme_of("work"), "builtin:moss");
    assert_eq!(
        theme_of(&cfg.accounts[0].label),
        "",
        "no entry: the app's theme"
    );
}

// ---- "Accounts and orgs": one flat list of (account × organization) entries ----

fn org_ref(id: &str, name: &str, home: bool) -> session::OrgRef {
    session::OrgRef {
        tenant_id: id.into(),
        name: name.into(),
        is_home: home,
    }
}

/// The screenshot's accounts: a work account at home in Velents (active), and a personal
/// Microsoft account that is also a guest in Velents.
fn work_and_personal() -> session::Config {
    let mut cfg = session::Config::default();
    cfg.normalize();
    cfg.display_name = Some("Mohamed Eslam".into());
    cfg.sync_active();
    cfg.add_personal_account("home").unwrap();
    for a in &mut cfg.accounts {
        if a.label == "default" {
            a.upn = Some("mohamed.eslam@velents.com".into());
        } else {
            a.upn = Some("me@gmail.com".into());
            a.display_name = Some("Mohamed Eslam".into());
        }
    }
    cfg.set_account_orgs(
        "default",
        vec![
            org_ref("velents", "Velents Technologies Inc.", true),
            org_ref("acme", "Acme", false),
        ],
    );
    cfg.set_account_orgs(
        "home",
        vec![org_ref("velents", "Velents Technologies Inc.", false)],
    );
    cfg
}

fn summary(rows: &[EntryRow]) -> Vec<String> {
    rows.iter()
        .map(|r| {
            format!(
                "{}|{}|{}{}{}{}",
                r.label,
                r.tenant.as_deref().unwrap_or("-"),
                if r.personal {
                    r.name.as_str()
                } else {
                    r.org.as_str()
                },
                if r.guest { " (Guest)" } else { "" },
                if r.active { " *" } else { "" },
                if r.unread > 0 {
                    format!(" {}", r.unread)
                } else {
                    String::new()
                },
            )
        })
        .collect()
}

#[test]
fn entries_list_every_account_in_every_organization_with_the_active_one_marked() {
    let cfg = work_and_personal();
    let rows = entry_rows(&cfg, None, &[]);
    assert_eq!(
        summary(&rows),
        [
            "default|velents|Velents Technologies Inc. *",
            "default|acme|Acme (Guest)",
            "home|consumers|Mohamed Eslam",
            "home|velents|Velents Technologies Inc. (Guest)",
        ]
    );
    // Each entry carries the account's email for its second line.
    assert_eq!(rows[0].email, "mohamed.eslam@velents.com");
    assert_eq!(rows[3].email, "me@gmail.com");
    assert!(rows[2].personal && !rows[3].personal);
    assert_eq!(rows.iter().filter(|r| r.active).count(), 1);
}

#[test]
fn a_personal_account_without_guest_organizations_has_one_entry() {
    let mut cfg = work_and_personal();
    cfg.set_account_orgs("home", vec![]);
    cfg.switch_account("home").unwrap();
    let rows = entry_rows(&cfg, None, &[]);
    assert_eq!(
        summary(&rows),
        [
            "default|velents|Velents Technologies Inc.",
            "default|acme|Acme (Guest)",
            "home|consumers|Mohamed Eslam *",
        ]
    );
}

#[test]
fn a_personal_account_working_as_a_guest_marks_that_organization() {
    let mut cfg = work_and_personal();
    cfg.switch_account("home").unwrap();
    cfg.switch_tenant("velents").unwrap();
    let rows = entry_rows(&cfg, None, &[]);
    assert_eq!(
        summary(&rows)[2..],
        [
            "home|consumers|Mohamed Eslam",
            "home|velents|Velents Technologies Inc. (Guest) *",
        ]
    );
}

#[test]
fn the_active_accounts_live_organizations_win_and_unaccepted_invitations_are_left_out() {
    let cfg = work_and_personal();
    let t = |id: &str, name: &str, home: bool, redeemed: bool| Tenant {
        id: id.into(),
        name: name.into(),
        domain: None,
        is_home: home,
        invitation_redeemed: redeemed,
        user_type: None,
    };
    let live = [
        t("velents", "Velents Technologies Inc.", true, true),
        t("zeta", "Zeta", false, true),
        t("pending", "Pending", false, false),
    ];
    let rows = entry_rows(&cfg, Some(&live), &[]);
    assert_eq!(
        summary(&rows)[..2],
        [
            "default|velents|Velents Technologies Inc. *",
            "default|zeta|Zeta (Guest)",
        ]
    );
    // Another account keeps its saved list.
    assert_eq!(rows.len(), 4);
}

#[test]
fn unread_counts_sit_on_the_entry_they_belong_to() {
    use crate::backend::other_accounts::Badge;
    let mut cfg = work_and_personal();
    cfg.set_last_unread("home", 4).unwrap();
    // Saved at quit: on the entry the personal account would open on (its own).
    let rows = entry_rows(&cfg, None, &[]);
    assert_eq!(summary(&rows)[2], "home|consumers|Mohamed Eslam 4");
    assert_eq!(rows[3].unread, 0);
    // Live: the listener of the guest organization of the active account, and another account's.
    let badges = [
        Badge {
            label: "default".into(),
            org: Some("acme".into()),
            unread: 2,
        },
        Badge {
            label: "home".into(),
            org: None,
            unread: 7,
        },
    ];
    let rows = entry_rows(&cfg, None, &badges);
    assert_eq!(rows[0].unread, 0, "nothing on the active entry");
    assert_eq!(rows[1].unread, 2);
    assert_eq!(rows[2].unread, 7);
}

#[test]
fn a_work_account_whose_organizations_were_never_read_has_one_entry() {
    let mut cfg = session::Config::default();
    cfg.normalize();
    cfg.add_account("second").unwrap();
    let rows = entry_rows(&cfg, None, &[]);
    assert_eq!(summary(&rows), ["default|-| *", "second|-|"]);
    // One it works in that the list does not have yet still shows.
    cfg.switch_tenant("guest-x").unwrap();
    let rows = entry_rows(&cfg, None, &[]);
    assert_eq!(
        summary(&rows),
        ["default|-|", "default|guest-x| *", "second|-|"]
    );
}

#[test]
fn look_carries_the_style_and_its_equality_includes_it() {
    let mut l = Local::load(&tempfile_dir("look-style"));
    let classic = look(&l, None, None, 0);
    assert_eq!(classic.style_id, appearance::styles::CLASSIC_ID);
    assert_eq!(classic.style.motion.0, 100);
    assert_eq!(look(&l, None, None, 0), classic, "a repeat is equal");
    // A trial is drawn while it lasts, and the look differs.
    l.style_trial = Some(appearance::StyleChoice {
        id: appearance::styles::CALM_ID.into(),
        changes: Default::default(),
    });
    let calm = look(&l, None, None, 0);
    assert_eq!(calm.style_id, appearance::styles::CALM_ID);
    assert_ne!(calm, classic);
    assert_eq!(
        (&calm.content, &calm.theme_id),
        (&classic.content, &classic.theme_id),
        "the colours stay"
    );
    // Reduce motion reaches the style.
    l.a11y.reduced_motion = AutoSwitch::On;
    assert_eq!(look(&l, None, None, 0).style.motion.0, 0);
}

#[test]
fn the_style_section_of_the_problem_report() {
    let dir = tempfile_dir("style-bundle");
    std::fs::create_dir_all(&dir).unwrap();
    assert_eq!(
        style_bundle_text(&dir),
        "style: builtin:classic\nsaved: no (derived from appearance.json)\nchanged: no\nclamps: 0\n"
    );
    let mut l = Local::load(&dir);
    l.styles.choice = Some(appearance::StyleChoice {
        id: appearance::styles::CALM_ID.into(),
        changes: appearance::StyleChanges {
            spacing: Some(0),
            ..Default::default()
        },
    });
    l.save_styles().unwrap();
    assert!(
        style_bundle_text(&dir).starts_with("style: builtin:calm\nsaved: yes\nchanged: yes\n"),
        "{}",
        style_bundle_text(&dir)
    );
    l.styles.choice = Some(appearance::StyleChoice {
        id: "custom:gone".into(),
        changes: Default::default(),
    });
    l.save_styles().unwrap();
    assert_eq!(
        style_bundle_text(&dir),
        "style: builtin:classic\nsaved: yes\nchanged: no\nclamps: 0\nmissing: custom:gone (Classic is drawn)\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
