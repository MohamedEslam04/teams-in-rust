//! Pictures of the screens a change of style (the rail, the chat list, the message rows, the
//! composer, the dialogs, the call and Settings) must not alter by accident, for the screenshot
//! comparison (.github/workflows/ui-compare.yml): the real window drawn by Slint's software
//! renderer into memory and saved as PNG files. The workflow draws them at the base commit and at
//! the pull request, and `scripts/ci/compare-shots.sh` compares the pixels. By hand:
//! `IRONTEAMS_SHOTS_DIR=/tmp/shots cargo test -p ironteams --bin ironteams -- --ignored --exact ui_tests::style_shots::style_light_to_png`
//! (and `style_dark_to_png`, `style_calm_light_to_png`, `style_calm_dark_to_png`).
//!
//! Files: `style-<screen>-1280x800[-ar]-<light|dark>.png`, the whole window. Calm (PR U3) draws
//! the twelve screens of [`CALM_SCREENS`] again with its look kept over the theme:
//! `style-calm-<screen>-1280x800[-ar]-<light|dark>.png`. The names stay the
//! same from the first pull request on, so every later one has pictures to compare with. Light and
//! dark are two test functions, so each fits the workflow's 10-minute limit in a process of its
//! own. Most screens are scenes of `audit_shots` (its fake names and
//! messages, so they are one place to change): `rail-wide` (the chat view: the rail at its wide
//! width, the top bar, a group chat header, the chat list with previews, message bubbles),
//! `header-1to1` (a 1:1 chat header), `message-menu`, `dialog-forward`, `call`, `call-panel` (the
//! call's People side panel), `more-menu` and `settings-appearance`. Nine are made here, from the
//! same chat view: `rail-icons` (the rail icons only), `appbar-top` (the app bar across the top,
//! PR L1), `list-no-previews`, `header-slim` (the chat header under "Header: slim", PR L3),
//! `messages-flat` and `format-toolbar` (the message box with the format toolbar open).
//! `composer-floating` is the chat view under "Message box: Floating" (PR L2), with a draft in the
//! box. Last come `list-cards` and `list-cards-compact` (the chat list under "Chat list: Cards",
//! compact off and on, PR L4).
//!
//! The pictures must not depend on the day, the machine or the network: nothing here goes through
//! the engine, the models are filled by hand, animations run on the mocked clock (which is per
//! process: this is one test function, and the workflow runs it in a process of its own), and the
//! fonts are the ones `SLINT_FONT_PATH` names.

use super::audit_shots::{
    S, Scene, open_chat, reset, scene, scenes, warm, warm_settle, words_over_a_picture,
};
use super::settings::{Home, env};
use super::settings_shots::{ShotPlatform, settle, shoot};
use super::*;
use crate::ui::settings::install;
use crate::{AppsStore, ListStore, SettingsStore, Shell, Theme};
use slint::PhysicalSize;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use std::panic::{AssertUnwindSafe, catch_unwind};

pub(super) const W: u32 = 1280;
pub(super) const H: u32 = 800;

/// The screens a preset other than Classic is drawn on (`style_shots` without the layout
/// choices' own scenes, which are drawn with Classic only).
pub(super) const CALM_SCREENS: [&str; 12] = [
    "rail-wide",
    "header-1to1",
    "message-menu",
    "dialog-forward",
    "call",
    "call-panel",
    "more-menu",
    "settings-appearance",
    "rail-icons",
    "list-no-previews",
    "messages-flat",
    "format-toolbar",
];

/// Picks the look `id` and keeps it, as the Look section does: no Keep/Revert bar and no
/// "Saved." left in Settings.
pub(super) fn keep_look(app: &AppWindow, id: &str) {
    let g = app.global::<SettingsStore>();
    g.invoke_command("look-pick".into(), id.into());
    g.invoke_command("look-keep".into(), "".into());
    g.set_notice("".into());
}

/// The "Aa" button of the message box: its root, which knows whether the toolbar is open.
fn format_toggle(app: &AppWindow) -> Option<ElementHandle> {
    ElementHandle::find_by_element_type_name(app, "FormatToggle").find(|e| e.size().height > 0.)
}

fn click_format_toggle(app: &AppWindow) {
    ElementHandle::find_by_element_id(app, "FormatToggle::touch")
        .find(|e| e.size().height > 0.)
        .expect("the format toggle of the message box")
        .mock_single_click(PointerEventButton::Left);
    settle();
}

/// The scenes this file draws, in file order: the name of the picture and the scene.
pub(super) fn style_scenes() -> Vec<(&'static str, Scene)> {
    let mut audit = scenes();
    let mut take = |picture: &'static str, from: &str| {
        let i = audit
            .iter()
            .position(|sc| sc.name == from)
            .unwrap_or_else(|| panic!("audit_shots has no scene {from:?}"));
        (picture, audit.swap_remove(i))
    };
    let rail_wide = take("rail-wide", "main-chat");
    let header = take("header-1to1", "main-chat-1to1-long");
    let menu = take("message-menu", "main-message-menu");
    let forward = take("dialog-forward", "dlg-forward");
    let call = take("call", "call-meeting-gallery");
    let panel = take("call-panel", "call-meeting-people");
    let more = take("more-menu", "dlg-more-menu");
    let settings = take("settings-appearance", "dlg-settings-appearance");
    vec![
        rail_wide,
        (
            "rail-icons",
            scene("rail-icons", true, |s: &S| {
                open_chat(s.app);
                s.app.global::<AppsStore>().set_rail_collapsed(true);
            }),
        ),
        (
            "appbar-top",
            scene("appbar-top", true, |s: &S| {
                open_chat(s.app);
                s.app.global::<Shell>().set_bar_top(true);
            }),
        ),
        (
            "list-no-previews",
            scene("list-no-previews", true, |s: &S| {
                open_chat(s.app);
                s.app.global::<ListStore>().set_show_previews(false);
            }),
        ),
        header,
        (
            "header-slim",
            scene("header-slim", true, |s: &S| {
                open_chat(s.app);
                // Kept, so no Keep/Revert bar is drawn over the window.
                let g = s.app.global::<SettingsStore>();
                g.invoke_command("look-set".into(), "hd=slim".into());
                g.invoke_command("look-keep".into(), "".into());
            }),
        ),
        (
            "messages-flat",
            scene("messages-flat", true, |s: &S| {
                open_chat(s.app);
                s.app
                    .global::<SettingsStore>()
                    .set_message_style("flat".into());
            }),
        ),
        (
            "format-toolbar",
            scene("format-toolbar", true, |s: &S| {
                open_chat(s.app);
                s.app.set_draft("Looks good, **merging** now".into());
                // The toggle is found by its size: the window lays out first.
                warm_settle(s);
                click_format_toggle(s.app);
            }),
        ),
        (
            "composer-floating",
            scene("composer-floating", true, |s: &S| {
                open_chat(s.app);
                s.app.set_draft("Looks good, merging now".into());
                // Kept, so no Keep/Revert bar is drawn over the window.
                let g = s.app.global::<SettingsStore>();
                g.invoke_command("look-set".into(), "mb=float".into());
                g.invoke_command("look-keep".into(), "".into());
            }),
        ),
        menu,
        forward,
        call,
        panel,
        more,
        settings,
    ]
}

/// The scenes drawn after every other picture, in English then Arabic, so the pictures before
/// them keep the mocked clock they had: the chat list under "Chat list: Cards" (PR L4), and a
/// message of words over a narrow picture.
fn late_scenes() -> Vec<(&'static str, Scene)> {
    vec![
        (
            "list-cards",
            scene("list-cards", true, |s: &S| {
                open_chat(s.app);
                keep_cards(s.app);
            }),
        ),
        (
            "list-cards-compact",
            scene("list-cards-compact", true, |s: &S| {
                open_chat(s.app);
                keep_cards(s.app);
                s.app.global::<ListStore>().set_compact(true);
            }),
        ),
        (
            "message-picture",
            scene("message-picture", true, |s: &S| {
                open_chat(s.app);
                words_over_a_picture(s.app);
            }),
        ),
    ]
}

/// Keeps "Chat list: Cards", so no Keep/Revert bar is drawn over the window.
fn keep_cards(app: &AppWindow) {
    let g = app.global::<SettingsStore>();
    g.invoke_command("look-set".into(), "lr=cards".into());
    g.invoke_command("look-keep".into(), "".into());
}

/// Puts back what only these scenes change (`audit_shots::reset` does the rest), and Classic
/// after a kept look.
pub(super) fn undo(app: &AppWindow) {
    if format_toggle(app).is_some_and(|t| t.accessible_checked() == Some(true)) {
        click_format_toggle(app);
    }
    app.global::<AppsStore>().set_rail_collapsed(false);
    app.global::<Shell>().set_bar_top(false);
    app.global::<ListStore>().set_show_previews(true);
    app.global::<ListStore>().set_compact(false);
    app.global::<SettingsStore>()
        .set_message_style("bubbles".into());
    let layout = app.global::<Theme>().get_layout();
    if layout.header_slim || layout.line_fg_subtle || layout.list_cards || layout.composer_floating
    {
        let g = app.global::<SettingsStore>();
        g.invoke_command("look-reset".into(), "".into());
        g.set_notice("".into());
    }
}

#[test]
#[ignore = "writes PNGs; run by .github/workflows/ui-compare.yml"]
fn style_light_to_png() {
    draw("light", None);
}

#[test]
#[ignore = "writes PNGs; run by .github/workflows/ui-compare.yml"]
fn style_dark_to_png() {
    draw("dark", None);
}

#[test]
#[ignore = "writes PNGs; run by .github/workflows/ui-compare.yml"]
fn style_calm_light_to_png() {
    draw("light", Some(appearance::styles::CALM_ID));
}

#[test]
#[ignore = "writes PNGs; run by .github/workflows/ui-compare.yml"]
fn style_calm_dark_to_png() {
    draw("dark", Some(appearance::styles::CALM_ID));
}

/// Draws every screen in English and Arabic in `theme`; with `preset` (a built-in style id),
/// only [`CALM_SCREENS`], that look kept after the theme, in files named after it
/// (`style-calm-…`).
fn draw(theme: &str, preset: Option<&str>) {
    let dir = std::path::PathBuf::from(
        std::env::var_os("IRONTEAMS_SHOTS_DIR").expect("set IRONTEAMS_SHOTS_DIR to a directory"),
    );
    std::fs::create_dir_all(&dir).unwrap();
    assert!(
        !PLATFORM_SET.replace(true),
        "draw the pictures on a thread of their own"
    );
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(ShotPlatform(window.clone()))).unwrap();
    window.set_size(PhysicalSize::new(W, H));

    let home = Home::new("style-shots");
    let log = Log::default();
    let tokens = Arc::new(session::MemoryStore::default());
    let app = AppWindow::new().unwrap();
    crate::ui::install_local(&app);
    crate::composer::wire(&app);
    app.set_login_state("ready".into());
    app.set_me_initials("ME".into());
    install(&app, None, env(&home, &log, tokens));
    app.show().unwrap();
    let settings = app.global::<SettingsStore>();
    let lang = |tag: &str| {
        crate::language::apply(&appearance::GeneralPrefs {
            language: Some(tag.into()),
            ..Default::default()
        })
    };

    // A preset draws only its twelve screens, none of the layout choices' own scenes.
    let keep = |list: Vec<(&'static str, Scene)>| -> Vec<(&'static str, Scene)> {
        list.into_iter()
            .filter(|(name, _)| preset.is_none() || CALM_SCREENS.contains(name))
            .collect()
    };
    let (scenes, late) = (keep(style_scenes()), keep(late_scenes()));
    if preset.is_some() {
        assert_eq!(
            scenes.len() + late.len(),
            CALM_SCREENS.len(),
            "style_shots names every Calm screen"
        );
    }
    let prefix = match preset {
        Some(id) => format!("style-{}", id.trim_start_matches("builtin:")),
        None => "style".to_string(),
    };
    // Every scene in English then in Arabic, and the late scenes after all of them.
    let order: Vec<(&str, &(&str, Scene))> = [&scenes, &late]
        .into_iter()
        .flat_map(|list| {
            ["en", "ar"]
                .into_iter()
                .flat_map(move |l| list.iter().map(move |sc| (l, sc)))
        })
        .collect();
    // One screen failing (a label that changed, a missing element) does not stop the others; the
    // run fails at the end and names each one.
    let mut failures = Vec::new();
    let mut count = 0;
    let mut drawn_in = "";
    for (language, (name, sc)) in order {
        if language != drawn_in {
            lang(language);
            drawn_in = language;
        }
        let ar = if language == "ar" { "-ar" } else { "" };
        let file = format!("{prefix}-{name}-{W}x{H}{ar}-{theme}.png");
        let r = catch_unwind(AssertUnwindSafe(|| {
            // `reset` gives the dark theme back; the look is applied after it (it also
            // sets the colour mentions are drawn in, so the messages are made after).
            reset(&app);
            settings.invoke_command("theme".into(), theme.into());
            assert_eq!(app.global::<Theme>().get_dark(), theme == "dark");
            if let Some(id) = preset {
                keep_look(&app, id);
            }
            warm(&window, W, H);
            let s = S {
                app: &app,
                win: &window,
                w: W,
                h: H,
                ar: language == "ar",
            };
            (sc.setup)(&s);
            warm_settle(&s);
            shoot(&window, W, H, false, &dir.join(&file));
        }));
        let _ = catch_unwind(AssertUnwindSafe(|| undo(&app)));
        match r {
            Ok(()) => count += 1,
            Err(e) => {
                let why = e
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default();
                eprintln!("FAILED {file}: {why}");
                failures.push(format!("{file}: {why}"));
            }
        }
    }
    let _ = catch_unwind(AssertUnwindSafe(|| reset(&app)));
    lang("en");
    eprintln!("{count} pictures, {} failures", failures.len());
    assert!(failures.is_empty(), "screens that failed: {failures:#?}");
}
