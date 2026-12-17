//! Pictures of the screens a change of style (the rail, the chat list, the message rows, the
//! composer, the dialogs, the call and Settings) must not alter by accident, for the screenshot
//! comparison (.github/workflows/ui-compare.yml): the real window drawn by Slint's software
//! renderer into memory and saved as PNG files. The workflow draws them at the base commit and at
//! the pull request, and `scripts/ci/compare-shots.sh` compares the pixels. By hand:
//! `IRONTEAMS_SHOTS_DIR=/tmp/shots cargo test -p ironteams --bin ironteams -- --ignored --exact ui_tests::style_shots::style_screens_to_png`.
//!
//! Files: `style-<theme>-<language>-<screen>.png` (`dark` or `light`, `en` or `ar`), each at
//! 1280x800 with the whole window. The screens are `rail-wide` (the chat view: the rail at its
//! wide width, the top bar, a group chat header, the chat list with previews, message bubbles),
//! `rail-icons` (the rail icons only), `list-no-previews`, `header-1to1` (a 1:1 chat header with
//! presence), `messages-flat`, `format-toolbar` (the message box with the format toolbar open),
//! `message-menu`, `dialog-forward`, `call`, `call-panel` (the call's People side panel),
//! `more-menu` and `settings-appearance`.
//!
//! The pictures must not depend on the day, the machine or the network: nothing here goes through
//! the engine, the models are filled by hand with fixed text and times and fake names, animations
//! run on the mocked clock (which is per process: this is one test function, and the workflow
//! runs it in a process of its own), and the fonts are the ones `SLINT_FONT_PATH` names.

use super::settings::{Home, env};
use super::settings_shots::{ShotPlatform, settle, shoot};
use super::theme_shots::{color, message};
use super::*;
use crate::ui::settings::install;
use crate::{
    AppsStore, CallPerson, CallStore, ChatRow, ListStore, SettingsStore, Theme, TopBarStore,
};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::{PhysicalSize, Rgb8Pixel};
use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

const W: u32 = 1280;
const H: u32 = 800;

fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

fn rtl(s: &str) -> bool {
    s.chars().any(|c| ('\u{600}'..='\u{6ff}').contains(&c))
}

fn chat(id: &str, title: &str, kind: &str, preview: &str, time: &str) -> ChatRow {
    ChatRow {
        id: id.into(),
        title: title.into(),
        preview: preview.into(),
        time: time.into(),
        initials: crate::data::initials(title).into(),
        color: color(title),
        section: "chats".into(),
        kind: kind.into(),
        group: kind == "group",
        rtl_title: rtl(title),
        rtl_preview: rtl(preview),
        ..Default::default()
    }
}

fn messages() -> Vec<Msg> {
    let mention = r#"<p>Hi <span itemscope itemtype="http://schema.skype.com/Mention" itemid="0">Mohamed Eslam</span>, can you review the cache PR today?</p>"#;
    let mut v = vec![
        Msg {
            day: "Wednesday, March 12".into(),
            ..message(
                "m1",
                "Sara Hassan",
                false,
                "09:15",
                "<p>Morning all, the build is green again.</p>",
            )
        },
        Msg {
            mentions_me: true,
            ..message("m2", "Ahmed Ali", false, "09:40", mention)
        },
        message(
            "m3",
            "Mona Said",
            false,
            "09:41",
            "<p>صباح الخير، الملف جاهز للمراجعة ومحتاج موافقة</p>",
        ),
        Msg {
            reactions: model(vec![crate::ReactionItem {
                key: "like".into(),
                emoji: "👍".into(),
                name: "Like".into(),
                count: 2,
                mine: true,
                names: "You, Sara Hassan".into(),
                people: ModelRc::default(),
            }]),
            ..message(
                "m4",
                "Me",
                true,
                "09:42",
                "<p>On it, thanks for the ping.</p>",
            )
        },
        message(
            "m5",
            "Sara Hassan",
            false,
            "09:52",
            "<p>Great. I will merge the other branch after lunch.</p>",
        ),
    ];
    v[2].rtl = true;
    v
}

/// The chat view with a group chat open, in the state the app starts in: previews on, bubbles,
/// rail wide, nothing open over it.
fn open_chat(app: &AppWindow) {
    app.set_view("chat".into());
    app.set_synced(true);
    app.set_connected(true);
    app.set_chats_main(model(vec![
        ChatRow {
            unread: true,
            mention: true,
            ..chat(
                "c1",
                "Backend Team",
                "group",
                "Ahmed: Mohamed, can you review the cache PR today?",
                "09:40",
            )
        },
        chat("c2", "Sara Hassan", "chat", "Great, thanks!", "Tue"),
        chat(
            "c3",
            "Omar Khaled",
            "chat",
            "You: see you at the demo",
            "Mon",
        ),
        chat(
            "c4",
            "فريق التصميم",
            "group",
            "منى: التصميمات الجديدة جاهزة",
            "Mar 7",
        ),
        chat(
            "c5",
            "Design Crit",
            "group",
            "Mona: new mockups are up",
            "Mar 6",
        ),
    ]));
    app.set_current_id("c1".into());
    app.set_current_title("Backend Team".into());
    app.set_current_initials("BT".into());
    app.set_current_color(color("Backend Team"));
    app.set_current_kind("group".into());
    app.set_messages(model(messages()));
}

fn in_call(app: &AppWindow) {
    let person = |name: &str| CallPerson {
        id: name.into(),
        name: name.into(),
        initials: crate::data::initials(name).into(),
        listed: true,
        role: "attendee".into(),
        ..Default::default()
    };
    let people = vec![
        CallPerson {
            me: true,
            role: "organizer".into(),
            ..person("Mohamed Eslam")
        },
        CallPerson {
            speaking: true,
            ..person("Ada Lovelace")
        },
        CallPerson {
            muted: true,
            ..person("Bo Ström")
        },
        CallPerson {
            hand: true,
            ..person("Sara Hassan")
        },
        person("Omar Khaled"),
    ];
    let s = app.global::<CallStore>();
    s.set_kind("meeting".into());
    s.set_title("Sprint planning".into());
    s.set_my_name("Mohamed Eslam".into());
    s.set_my_initials("ME".into());
    s.set_timer("12:34".into());
    s.set_chat_id("c1".into());
    s.set_can_share(true);
    s.set_camera_available(true);
    s.set_can_camera(true);
    s.set_in_call(people.len() as i32);
    s.set_speaker_people(model(people.clone()));
    s.set_people(model(people));
    s.set_view_mode("gallery".into());
    s.set_phase("connected".into());
}

/// Draws the window without keeping the picture, lets the animations run and draws again: Slint
/// makes what an `if` or a timer adds when it first draws it.
fn warm_settle(window: &MinimalSoftwareWindow) {
    let warm = || {
        window.set_size(PhysicalSize::new(W, H));
        let mut buf = vec![Rgb8Pixel::default(); (W * H) as usize];
        window.request_redraw();
        window.draw_if_needed(|r| {
            r.render(&mut buf, W as usize);
        });
    };
    warm();
    settle();
    warm();
}

/// Clicks the "Aa" button of the message box, whatever language its label is in.
fn click_format_toggle(app: &AppWindow) {
    ElementHandle::find_by_element_id(app, "FormatToggle::touch")
        .find(|e| e.size().height > 0.)
        .expect("the format toggle of the message box")
        .mock_single_click(PointerEventButton::Left);
    settle();
}

/// A screen: its name and how to reach it from the chat view in its start state.
fn screen<'a>(
    name: &'a str,
    setup: impl Fn(&AppWindow) + 'a,
) -> (&'a str, Box<dyn Fn(&AppWindow) + 'a>) {
    (name, Box::new(setup))
}

#[test]
#[ignore = "writes PNGs; run by .github/workflows/ui-compare.yml"]
fn style_screens_to_png() {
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

    // Whether the format toolbar of the message box is open (the button toggles it).
    let toolbar_open = Cell::new(false);

    // Every screen: its name and how to reach it from the chat view in its start state.
    let screens = vec![
        screen("rail-wide", |_| {}),
        screen("rail-icons", |app| {
            app.global::<AppsStore>().set_rail_collapsed(true)
        }),
        screen("list-no-previews", |app| {
            app.global::<ListStore>().set_show_previews(false)
        }),
        screen("header-1to1", |app| {
            app.set_current_id("c2".into());
            app.set_current_title("Sara Hassan".into());
            app.set_current_initials("SH".into());
            app.set_current_color(color("Sara Hassan"));
            app.set_current_kind("chat".into());
            app.set_current_person("Sara Hassan".into());
            app.set_current_presence("Available".into());
        }),
        screen("messages-flat", |app| {
            app.global::<SettingsStore>()
                .set_message_style("flat".into())
        }),
        screen("format-toolbar", |app| {
            app.set_draft("Looks good, **merging** now".into());
            // The toggle is found by its size: the window lays out first.
            warm_settle(&window);
            click_format_toggle(app);
            toolbar_open.set(true);
        }),
        screen("message-menu", |app| {
            app.set_menu_msg(messages().swap_remove(1));
            app.set_menu_x(520.);
            app.set_menu_y(260.);
            app.set_menu_open(true);
        }),
        screen("dialog-forward", |app| {
            app.set_forward_preview_author("Ahmed Ali".into());
            app.set_forward_preview_text(
                "Hi Mohamed Eslam, can you review the cache PR today?".into(),
            );
            app.set_forward_open(true);
        }),
        screen("call", in_call),
        screen("call-panel", |app| {
            in_call(app);
            app.global::<CallStore>().set_panel("people".into());
        }),
        screen("more-menu", |app| {
            app.global::<TopBarStore>().set_more_open(true)
        }),
        screen("settings-appearance", |app| {
            app.global::<SettingsStore>()
                .invoke_show("appearance".into())
        }),
    ];

    // Puts every switch a screen changes back, so the next one starts from the chat view.
    let reset = |app: &AppWindow| {
        if toolbar_open.replace(false) {
            click_format_toggle(app);
        }
        let call = app.global::<CallStore>();
        call.set_panel("".into());
        call.set_phase("".into());
        app.global::<AppsStore>().set_rail_collapsed(false);
        app.global::<ListStore>().set_show_previews(true);
        app.global::<SettingsStore>()
            .set_message_style("bubbles".into());
        app.global::<TopBarStore>().set_more_open(false);
        if app.global::<SettingsStore>().get_open() {
            app.global::<SettingsStore>().invoke_close();
        }
        app.set_menu_open(false);
        app.set_forward_open(false);
        app.set_draft("".into());
        settle();
    };

    // One screen failing (a label that changed, a missing element) does not stop the others; the
    // run fails at the end and names each one.
    let mut failures = Vec::new();
    let mut count = 0;
    for theme in ["dark", "light"] {
        for language in ["en", "ar"] {
            lang(language);
            // Applying the look also sets the colour mentions are drawn in, so the messages are
            // made after it.
            settings.invoke_command("theme".into(), theme.into());
            assert_eq!(app.global::<Theme>().get_dark(), theme == "dark");
            for (name, setup) in &screens {
                let file = format!("style-{theme}-{language}-{name}.png");
                let r = catch_unwind(AssertUnwindSafe(|| {
                    open_chat(&app);
                    setup(&app);
                    warm_settle(&window);
                    shoot(&window, W, H, false, &dir.join(&file));
                }));
                // Whatever happened, the next screen starts from the chat view.
                let _ = catch_unwind(AssertUnwindSafe(|| reset(&app)));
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
        }
    }
    lang("en");
    eprintln!("{count} pictures, {} failures", failures.len());
    assert!(failures.is_empty(), "screens that failed: {failures:#?}");
}
