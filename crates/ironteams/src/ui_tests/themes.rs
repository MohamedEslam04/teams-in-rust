//! The theme gallery, the switch modes, the schedule and Reset theme driven through the real
//! window (docs/designs/theme-engine.md, PR 3). Settings is installed with a temporary home, as in
//! `settings.rs`, and a clock the tests set (`CLOCK`).

use super::settings::{CLOCK, Home, Ui, checked, control, env, open_page, store, window};
use super::*;
use crate::backend::settings::Local;
use crate::ui::settings::{install, logged_fallback_count, portal_changed};
use crate::{MediaStore, PaletteStore, Theme};
use appearance::{CallChoice, PortalChange, PortalScheme, ThemeChoice};
use std::time::Duration;

fn press(app: &AppWindow, label: &str) {
    control(app, label).invoke_accessible_default_action();
}

/// The Appearance page in a window tall enough for all of it.
fn appearance_page(app: &AppWindow) {
    open_page(app, "appearance");
    app.window().set_size(LogicalSize::new(1000., 4000.));
    for _ in 0..3 {
        testing::mock_elapsed_time(Duration::from_millis(16));
    }
}

fn rgb(v: u32) -> slint::Color {
    slint::Color::from_rgb_u8((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Lets a minute pass, so the schedule timer runs.
fn a_minute_later() {
    testing::mock_elapsed_time(Duration::from_secs(60));
    slint::platform::update_timers_and_animations();
}

/// Another window installed on the same home, as at the next start.
pub(super) fn restart(ui: &Ui) -> AppWindow {
    let app = new_window();
    app.window().set_size(LogicalSize::new(1200., 800.));
    app.set_login_state("ready".into());
    let log = Log::default();
    install(
        &app,
        None,
        env(&ui.home, &log, Arc::new(session::MemoryStore::default())),
    );
    app
}

#[test]
fn a_tile_applies_and_survives_a_restart() {
    let ui = window(Home::new("theme-tile"));
    let app = &ui.app;
    appearance_page(app);
    press(app, "Theme: Dusk");
    let t = app.global::<Theme>();
    assert_eq!(t.get_content().bg, rgb(0x17141c));
    assert_eq!(t.get_nav().bg, rgb(0x2b1f3a));
    assert!(checked(app, "Theme: Dusk"));
    assert_eq!(store(app).get_theme_mode(), "one");
    assert_eq!(store(app).get_theme_active(), "builtin:dusk");
    let again = restart(&ui);
    let t2 = again.global::<Theme>();
    assert_eq!(
        t2.get_content().bg,
        rgb(0x17141c),
        "the next start shows Dusk"
    );
    assert_eq!(t2.get_nav().bg, rgb(0x2b1f3a));
}

#[test]
fn harbor_has_a_dark_nav_and_a_light_content() {
    let ui = window(Home::new("theme-harbor"));
    let app = &ui.app;
    appearance_page(app);
    press(app, "Theme: Harbor");
    let t = app.global::<Theme>();
    assert!(t.get_nav().dark, "the nav is dark");
    assert!(!t.get_content().dark, "the content area is light");
    assert_eq!(t.get_nav().bg, rgb(0x1d2b45));
    assert_eq!(t.get_content().bg, rgb(0xffffff));
    assert_eq!(t.get_call(), t.get_content(), "the call follows the app");
    assert_eq!(store(app).get_theme_shown(), "light");
}

#[test]
fn the_accent_row_is_disabled_for_other_themes() {
    let ui = window(Home::new("theme-accent"));
    let app = &ui.app;
    appearance_page(app);
    assert!(
        store(app).get_accent_enabled(),
        "IronTeams Dark takes the accent"
    );
    press(app, "Theme: Dusk");
    assert!(!store(app).get_accent_enabled());
    let dusk_accent = app.global::<Theme>().get_content().accent;
    press(app, "Accent colour: Blue");
    assert_eq!(
        Local::load(&ui.home.paths().config_dir).appearance.accent,
        None,
        "a disabled swatch changes nothing"
    );
    assert_eq!(app.global::<Theme>().get_content().accent, dusk_accent);
    press(app, "Theme: IronTeams Light");
    assert!(store(app).get_accent_enabled());
    press(app, "Accent colour: Blue");
    assert_eq!(
        app.global::<Theme>().get_content().accent,
        rgb(0x0f6cbd),
        "IronTeams Light takes the accent"
    );
}

#[test]
fn follow_the_system_uses_the_slots() {
    let ui = window(Home::new("theme-system"));
    let app = &ui.app;
    appearance_page(app);
    assert_eq!(store(app).get_theme_mode(), "system", "the default");
    press(app, "Switch: Follow the system");
    press(app, "Light theme");
    press(app, "Light theme: Harbor");
    press(app, "Dark theme");
    press(app, "Dark theme: Moss");
    assert_eq!(store(app).get_theme_light(), "builtin:harbor");
    assert_eq!(store(app).get_theme_dark(), "builtin:moss");
    let t = app.global::<Theme>();
    portal_changed(app, PortalChange::ColorScheme(PortalScheme::Light));
    assert_eq!(t.get_content().bg, rgb(0xffffff));
    assert_eq!(t.get_nav().bg, rgb(0x1d2b45), "Harbor");
    portal_changed(app, PortalChange::ColorScheme(PortalScheme::Dark));
    assert_eq!(t.get_content().bg, rgb(0x121815), "Moss");
    assert_eq!(store(app).get_theme_active(), "builtin:moss");
}

#[test]
fn the_schedule_switches_within_a_minute() {
    CLOCK.with(|c| c.set(1139));
    let ui = window(Home::new("theme-schedule"));
    let app = &ui.app;
    appearance_page(app);
    press(app, "Switch: On a schedule");
    let st = store(app);
    assert_eq!(st.get_theme_mode(), "schedule");
    assert_eq!(
        crate::send_options::parse_time(&st.get_theme_light_from()),
        Some(480)
    );
    assert_eq!(
        crate::send_options::parse_time(&st.get_theme_dark_from()),
        Some(1140)
    );
    let t = app.global::<Theme>();
    assert!(!t.get_dark(), "18:59: the light theme");
    CLOCK.with(|c| c.set(1140));
    a_minute_later();
    assert!(t.get_dark(), "19:00 passed: dark within a minute");
    // A resume in the morning: the next tick picks the light theme again.
    CLOCK.with(|c| c.set(500));
    a_minute_later();
    assert!(!t.get_dark(), "08:20: light");
    // One theme: no timer, so the clock changes nothing.
    press(app, "Switch: One theme");
    assert_eq!(st.get_theme_id(), "builtin:light", "the theme drawn now");
    CLOCK.with(|c| c.set(1300));
    a_minute_later();
    assert!(!t.get_dark());
}

#[test]
fn a_bad_time_is_refused() {
    let ui = window(Home::new("theme-bad-time"));
    let app = &ui.app;
    appearance_page(app);
    press(app, "Switch: On a schedule");
    let st = store(app);
    st.invoke_command("theme-time".into(), "light\u{1f}late".into());
    assert_eq!(st.get_notice(), "Write the time like 8:00 AM or 08:00.");
    assert_eq!(
        crate::send_options::parse_time(&st.get_theme_light_from()),
        Some(480),
        "the old time is shown again"
    );
    st.invoke_command("theme-time".into(), "light\u{1f}7:30".into());
    assert_eq!(st.get_notice(), "Saved.");
    let saved = Local::load(&ui.home.paths().config_dir).themes.choice;
    assert!(
        matches!(
            saved,
            Some(ThemeChoice::Pair {
                switch: appearance::Switch::Schedule {
                    light_from: 450,
                    dark_from: 1140
                },
                ..
            })
        ),
        "{saved:?}"
    );
}

#[test]
fn reset_theme_from_the_palette() {
    let home = Home::new("theme-reset").with_accounts();
    let dir = home.paths().config_dir;
    let account = home.paths().load_config().unwrap().account;
    let mut l = Local::load(&dir);
    let custom = l
        .themes
        .add("Mine", appearance::themes::builtins()[3].base, false)
        .unwrap();
    l.themes.choice = Some(ThemeChoice::Fixed("builtin:dusk".into()));
    l.themes.set_account(&account, Some("builtin:moss"));
    l.themes.call = CallChoice::Fixed("builtin:dark".into());
    l.save_themes().unwrap();
    let ui = window(home);
    let app = &ui.app;
    let t = app.global::<Theme>();
    assert_eq!(t.get_content().bg, rgb(0x121815), "the account's Moss wins");
    app.global::<PaletteStore>().set_open(true);
    assert!(!find_label(app, "Command palette").is_empty());
    type_text(app, "reset theme");
    enter(app);
    assert!(!app.global::<PaletteStore>().get_open());
    let back = Local::load(&dir).themes;
    assert_eq!(back.choice, Some(appearance::themes::default_choice()));
    assert!(!back.accounts.contains_key(&account));
    assert_eq!(back.call, CallChoice::SameAsApp);
    assert_eq!(back.custom.len(), 1, "custom themes stay");
    assert_eq!(back.custom[0].id, custom);
    assert_eq!(
        t.get_content().bg,
        rgb(0x141414),
        "IronTeams Dark: no portal"
    );
    assert_eq!(store(app).get_notice(), "Theme reset.");
}

#[test]
fn a_stale_id_falls_back_and_is_logged_once() {
    let home = Home::new("theme-stale");
    let dir = home.paths().config_dir;
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(appearance::themes::FILE_NAME),
        r#"{"choice": {"fixed": "custom:gone"}}"#,
    )
    .unwrap();
    let ui = window(home);
    let app = &ui.app;
    let t = app.global::<Theme>();
    assert_eq!(t.get_content().bg, rgb(0x141414), "the default: dark");
    assert_eq!(logged_fallback_count(), 1);
    portal_changed(app, PortalChange::ColorScheme(PortalScheme::Dark));
    portal_changed(app, PortalChange::ColorScheme(PortalScheme::NoPreference));
    assert_eq!(logged_fallback_count(), 1, "logged once");
}

/// A family Slint can draw on this machine: a common one, else any that is not an emoji font.
/// `None` on a machine without fonts.
fn an_installed_family() -> Option<String> {
    let mut c = slint::fontique_012::shared_collection();
    let known = [
        "DejaVu Sans Mono",
        "Liberation Mono",
        "Consolas",
        "Menlo",
        "Courier New",
    ]
    .into_iter()
    .find(|f| c.family_id(f).is_some())
    .map(str::to_string);
    known.or_else(|| {
        c.family_names()
            .find(|n| !n.to_lowercase().contains("emoji"))
            .map(str::to_string)
    })
}

#[test]
fn the_code_font_reaches_the_theme() {
    let ui = window(Home::new("font-code"));
    let app = &ui.app;
    let Some(family) = an_installed_family() else {
        eprintln!("no font installed, nothing to pick");
        return;
    };
    appearance_page(app);
    let t = app.global::<Theme>();
    assert_eq!(t.get_font_code(), "monospace", "the default");
    // The list is filled by a worker; here it is set by hand.
    store(app).set_font_families(ModelRc::new(VecModel::from(vec![SharedString::from(
        family.as_str(),
    )])));
    press(app, "Code font");
    press(app, &format!("Code font: {family}"));
    assert_eq!(t.get_font_code(), family.as_str());
    assert_eq!(store(app).get_font_code(), family.as_str());
    assert_eq!(t.get_font_ui(), "", "the interface font is not changed");
    assert_eq!(
        Local::load(&ui.home.paths().config_dir)
            .themes
            .font_code
            .as_deref(),
        Some(family.as_str())
    );
    press(app, "Code font");
    press(app, "Code font: Default");
    assert_eq!(t.get_font_code(), "monospace");
    assert_eq!(
        Local::load(&ui.home.paths().config_dir).themes.font_code,
        None
    );
}

#[test]
fn a_missing_family_falls_back_to_monospace() {
    let home = Home::new("font-missing");
    let dir = home.paths().config_dir;
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(appearance::themes::FILE_NAME),
        r#"{"font_code": "No Such Font 4711", "font_ui": "No Such Font 4711"}"#,
    )
    .unwrap();
    let ui = window(home);
    let t = ui.app.global::<Theme>();
    assert_eq!(t.get_font_code(), "monospace");
    assert_eq!(t.get_font_ui(), "", "the default chain");
    assert_eq!(
        store(&ui.app).get_font_code(),
        "No Such Font 4711",
        "the saved choice is kept"
    );
}

#[test]
fn the_interface_font_applies_at_once() {
    let ui = window(Home::new("font-ui"));
    let app = &ui.app;
    let Some(family) = an_installed_family() else {
        eprintln!("no font installed, nothing to pick");
        return;
    };
    let t = app.global::<Theme>();
    assert_eq!(t.get_font_ui(), "", "the default chain");
    store(app).invoke_command("font-ui".into(), family.as_str().into());
    assert_eq!(t.get_font_ui(), family.as_str(), "no restart needed");
    assert_eq!(
        Local::load(&ui.home.paths().config_dir)
            .themes
            .font_ui
            .as_deref(),
        Some(family.as_str())
    );
}

#[test]
fn reset_theme_clears_the_fonts() {
    let ui = window(Home::new("font-reset"));
    let app = &ui.app;
    let Some(family) = an_installed_family() else {
        eprintln!("no font installed, nothing to pick");
        return;
    };
    let st = store(app);
    st.invoke_command("font-code".into(), family.as_str().into());
    st.invoke_command("font-ui".into(), family.as_str().into());
    let t = app.global::<Theme>();
    assert_eq!(t.get_font_ui(), family.as_str());
    st.invoke_command("reset-theme".into(), "".into());
    assert_eq!(t.get_font_code(), "monospace");
    assert_eq!(t.get_font_ui(), "");
    assert_eq!(st.get_font_code(), "");
    assert_eq!(st.get_font_ui(), "");
    let back = Local::load(&ui.home.paths().config_dir).themes;
    assert_eq!((back.font_code, back.font_ui), (None, None));
}

// --- PR 4: the custom theme editor, sharing and the chat chip ---

const LINE: &str =
    "ironteams-theme:1:Night shift:#1d2b45,#e6ecf5,#2f4a75,#ffffff,#1c2430,#2f6fd6,#1f57b8,#d93f3f";
const US: char = '\u{1f}';

fn command(app: &AppWindow, name: &str, arg: &str) {
    store(app).invoke_command(name.into(), arg.into());
}

fn settle() {
    for _ in 0..3 {
        testing::mock_elapsed_time(Duration::from_millis(16));
    }
}

fn saved_themes(ui: &Ui) -> appearance::ThemesFile {
    Local::load(&ui.home.paths().config_dir).themes
}

/// A home that already holds custom themes with these names (all with the base of a built-in).
fn home_with_custom(tag: &str, names: &[String]) -> (Home, Vec<String>) {
    let home = Home::new(tag);
    let dir = home.paths().config_dir;
    std::fs::create_dir_all(&dir).unwrap();
    let mut l = Local::load(&dir);
    let ids = names
        .iter()
        .map(|n| {
            l.themes
                .add(n, appearance::themes::builtins()[3].base, false)
                .unwrap()
        })
        .collect();
    l.save_themes().unwrap();
    (home, ids)
}

/// The value of the first element with this label (a text of the page).
fn text_of(app: &AppWindow, label: &str) -> String {
    settle();
    ElementHandle::find_by_accessible_label(app, label)
        .next()
        .and_then(|e| e.accessible_value())
        .map(|v| v.to_string())
        .unwrap_or_default()
}

#[test]
fn new_custom_theme_saves_and_applies() {
    let ui = window(Home::new("theme-editor-new"));
    let app = &ui.app;
    appearance_page(app);
    press(app, "New custom theme");
    let st = store(app);
    assert!(st.get_editor_open());
    assert_eq!(st.get_editor_mode(), "new");
    assert_eq!(st.get_editor_name(), "My theme");
    assert_eq!(st.get_editor_rows().row_count(), 8);
    command(app, "editor-name", "Sky");
    command(app, "editor-hex", &format!("3{US}#fff5e6"));
    assert!(st.get_editor_can_save());
    press(app, "Save");
    assert!(!st.get_editor_open(), "Save closes the editor");
    let saved = saved_themes(&ui);
    assert_eq!(saved.custom.len(), 1);
    assert_eq!(saved.custom[0].name, "Sky");
    let id = saved.custom[0].id.clone();
    assert_eq!(saved.choice, Some(ThemeChoice::Fixed(id.clone())));
    assert_eq!(app.global::<Theme>().get_content().bg, rgb(0xfff5e6));
    assert_eq!(st.get_theme_active().as_str(), id);
    assert!(checked(app, "Theme: Sky"), "the new tile is the picked one");
}

#[test]
fn the_preview_follows_each_colour() {
    let ui = window(Home::new("theme-editor-preview"));
    let app = &ui.app;
    command(app, "theme-new", "");
    let st = store(app);
    for (i, hex, v) in [
        (0, "#102030", 0x102030),
        (2, "#334455", 0x334455),
        (3, "#fafafa", 0xfafafa),
        (5, "#2266cc", 0x2266cc),
        (6, "#aa5500", 0xaa5500),
        (7, "#cc0000", 0xcc0000),
    ] {
        command(app, "editor-hex", &format!("{i}{US}{hex}"));
        let row = st.get_editor_rows().row_data(i).unwrap();
        assert_eq!(row.hex, hex);
        assert_eq!(row.colour, rgb(v));
    }
    assert_eq!(st.get_editor_nav().bg, rgb(0x102030));
    assert_eq!(st.get_editor_nav().selected, rgb(0x334455));
    assert_eq!(st.get_editor_nav().unread_badge, rgb(0xcc0000));
    assert_eq!(st.get_editor_content().bg, rgb(0xfafafa));
    assert_eq!(st.get_editor_content().accent, rgb(0x2266cc));
    assert_eq!(st.get_editor_content().mention, rgb(0xaa5500));
    // A hex that is not a colour changes nothing.
    command(app, "editor-hex", &format!("0{US}zzz"));
    assert_eq!(st.get_editor_nav().bg, rgb(0x102030));
    assert_eq!(st.get_editor_rows().row_data(0).unwrap().hex, "#102030");
    // Nothing is saved until Save.
    assert!(saved_themes(&ui).custom.is_empty());
}

/// How many "Theme preview" groups the window shows now.
fn previews(app: &AppWindow) -> usize {
    settle();
    ElementHandle::find_by_accessible_label(app, "Theme preview").count()
}

#[test]
fn the_editor_shows_the_preview_for_a_new_theme_and_a_valid_import() {
    let ui = window(Home::new("theme-preview-shown"));
    let app = &ui.app;
    appearance_page(app);
    assert_eq!(previews(app), 0, "no editor, no preview");
    command(app, "theme-new", "");
    assert_eq!(previews(app), 1, "a new theme");
    command(app, "editor-cancel", "");
    assert_eq!(previews(app), 0, "closed with the editor");
    command(app, "theme-import", LINE);
    assert_eq!(store(app).get_editor_mode(), "import");
    assert_eq!(previews(app), 1, "a valid import");
    command(app, "editor-cancel", "");
}

/// A named part of the preview (an element id of `ThemePreview`).
fn preview_part(app: &AppWindow, id: &str) -> (f32, f32, f32, f32) {
    settle();
    let e = ElementHandle::find_by_element_id(app, &format!("ThemePreview::{id}"))
        .next()
        .unwrap_or_else(|| panic!("no preview part {id}"));
    rect(&e)
}

#[test]
fn right_to_left_mirrors_the_preview() {
    let ui = window(Home::new("theme-preview-rtl"));
    let app = &ui.app;
    appearance_page(app);
    command(app, "theme-new", "");
    let at = |app: &AppWindow| {
        assert_eq!(previews(app), 1, "the preview is there");
        let whole = rect(
            &ElementHandle::find_by_accessible_label(app, "Theme preview")
                .next()
                .unwrap(),
        );
        (
            whole,
            preview_part(app, "rail"),
            preview_part(app, "other"),
            preview_part(app, "mine"),
        )
    };
    let (whole, rail, other, mine) = at(app);
    assert!(
        (rail.0 - whole.0).abs() < 2.,
        "left to right: the rail is at the left edge"
    );
    assert!(
        mine.0 > other.0,
        "left to right: your bubble is further right"
    );
    app.global::<Theme>().set_rtl(true);
    let (whole, rail, other, mine) = at(app);
    assert!(
        (rail.2 - whole.2).abs() < 2.,
        "right to left: the rail is at the right edge"
    );
    assert!(
        mine.2 < other.2,
        "right to left: your bubble is further left"
    );
}

/// What the preview says it shows, for screen readers: "" when no colour is in focus.
fn preview_description(app: &AppWindow) -> String {
    settle();
    ElementHandle::find_by_accessible_label(app, "Theme preview")
        .next()
        .and_then(|e| e.accessible_description())
        .map(|d| d.to_string())
        .unwrap_or_default()
}

fn point_at(app: &AppWindow, x: f32, y: f32) {
    app.window().dispatch_event(WindowEvent::PointerMoved {
        position: LogicalPosition::new(x, y),
    });
    settle();
}

#[test]
fn the_preview_names_the_colour_in_focus() {
    let ui = window(Home::new("theme-preview-focus"));
    let app = &ui.app;
    appearance_page(app);
    command(app, "theme-new", "");
    let st = store(app);
    assert_eq!(st.get_editor_focus(), -1, "no colour in focus at first");
    assert_eq!(preview_description(app), "");
    st.set_editor_hover(2);
    let said = preview_description(app);
    assert!(
        said.contains("Nav selected item"),
        "names the colour: {said}"
    );
    assert!(
        said.contains("mainly changes"),
        "and what it changes: {said}"
    );
    st.set_editor_hover(-1);
    assert_eq!(
        preview_description(app),
        "",
        "nothing in focus, nothing said"
    );
    st.set_editor_hover(5);
    st.set_editor_typing(4);
    command(app, "editor-cancel", "");
    settle();
    assert_eq!(st.get_editor_focus(), -1, "closing the editor clears it");
}

#[test]
fn pointing_at_a_colour_or_focusing_its_hex_box_puts_it_in_focus() {
    let ui = window(Home::new("theme-preview-pointer"));
    let app = &ui.app;
    appearance_page(app);
    command(app, "theme-new", "");
    settle();
    let st = store(app);
    let rows: Vec<_> = ElementHandle::find_by_element_type_name(app, "ThemeColourRow").collect();
    assert_eq!(rows.len(), 8, "one row for each colour");
    // The pointer over the hex box of a row (a child of the row, which must not hide the hover).
    for i in [1, 2] {
        let (l, t, _, _) = rect(&rows[i]);
        point_at(app, l + 40., t + 45.);
        assert_eq!(st.get_editor_focus(), i as i32, "pointing at row {i}");
    }
    point_at(app, 2., 2.);
    assert_eq!(st.get_editor_focus(), -1, "the pointer left every row");
    // A click in a hex box focuses it; the colour stays in focus after the pointer moves away.
    let hex = ElementHandle::find_by_accessible_label(app, "Content background: hex colour")
        .next()
        .expect("the hex box of the content background");
    hex.mock_single_click(PointerEventButton::Left);
    settle();
    point_at(app, 2., 2.);
    assert_eq!(
        st.get_editor_focus(),
        3,
        "the hex box has the keyboard focus"
    );
}

/// The hex box of the colour at `row`, by the name the row gives it.
fn hex_box(app: &AppWindow, name: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(app, &format!("{name}: hex colour"))
        .next()
        .unwrap_or_else(|| panic!("no hex box for {name}"))
}

#[test]
fn leaving_a_row_keeps_the_colour_being_typed_in() {
    let ui = window(Home::new("theme-preview-stale-hover"));
    let app = &ui.app;
    appearance_page(app);
    command(app, "theme-new", "");
    settle();
    let st = store(app);
    let rows: Vec<_> = ElementHandle::find_by_element_type_name(app, "ThemeColourRow").collect();
    hex_box(app, "Content background").mock_single_click(PointerEventButton::Left);
    settle();
    point_at(app, 2., 2.);
    assert_eq!(
        st.get_editor_focus(),
        3,
        "the hex box has the keyboard focus"
    );
    // The pointer visits another row: that row is shown, and once the pointer leaves it the
    // colour being typed in is shown again (it used to go blank).
    let (l, t, _, _) = rect(&rows[1]);
    point_at(app, l + 40., t + 45.);
    assert_eq!(st.get_editor_focus(), 1, "the pointed row wins");
    point_at(app, 2., 2.);
    assert_eq!(
        st.get_editor_focus(),
        3,
        "leaving the row gives back the colour being typed in"
    );
    // Leaving the hex box (a click in the name box) puts nothing in focus.
    ElementHandle::find_by_accessible_label(app, "Name")
        .find(|e| e.accessible_role() == Some(testing::AccessibleRole::TextInput))
        .expect("the name box")
        .mock_single_click(PointerEventButton::Left);
    settle();
    point_at(app, 2., 2.);
    assert_eq!(st.get_editor_focus(), -1, "the hex box lost the focus");
}

#[test]
fn moving_a_picker_puts_its_colour_in_focus() {
    let ui = window(Home::new("theme-preview-picker"));
    let app = &ui.app;
    appearance_page(app);
    command(app, "theme-new", "");
    settle();
    let st = store(app);
    assert_eq!(st.get_editor_focus(), -1);
    ElementHandle::find_by_accessible_label(app, "Accent: Lightness")
        .next()
        .expect("the accent's lightness slider")
        .invoke_accessible_increment_action();
    settle();
    assert_eq!(
        st.get_editor_focus(),
        5,
        "the picker of the accent was moved"
    );
    command(app, "editor-cancel", "");
    settle();
    assert_eq!(st.get_editor_focus(), -1, "closing the editor clears it");
}

/// How many rings (of any colour) the preview draws now.
fn rings(app: &AppWindow) -> usize {
    settle();
    ElementHandle::find_by_element_type_name(app, "PreviewRing").count()
}

/// Whether the ring with this id of `ThemePreview` is drawn now.
fn ring_on(app: &AppWindow, id: &str) -> bool {
    settle();
    ElementHandle::find_by_element_id(app, &format!("ThemePreview::{id}")).count() == 1
}

#[test]
fn each_colour_rings_the_parts_it_changes() {
    let ui = window(Home::new("theme-preview-rings"));
    let app = &ui.app;
    appearance_page(app);
    command(app, "theme-new", "");
    let st = store(app);
    assert_eq!(rings(app), 0, "no colour in focus, no ring");
    // How many parts each colour rings in the tall preview (see `ThemeParts` and `derive()`).
    let counts = [2, 8, 1, 3, 5, 6, 1, 2];
    // The rings of the composer and of the chat list's title: (id, the colour that shows it).
    let named = [
        ("ring-title", 1),
        ("ring-box", 3),
        ("ring-placeholder", 4),
        ("ring-send", 5),
    ];
    for (colour, count) in counts.into_iter().enumerate() {
        st.set_editor_hover(colour as i32);
        assert_eq!(rings(app), count, "rings for colour {colour}");
        for (id, owner) in named {
            assert_eq!(
                ring_on(app, id),
                owner == colour,
                "{id} while colour {colour} is in focus"
            );
        }
    }
    st.set_editor_hover(-1);
    assert_eq!(rings(app), 0, "no ring once the focus is gone");
}

#[test]
fn a_short_preview_keeps_your_message_and_the_mention() {
    let ui = window(Home::new("theme-preview-short"));
    let app = &ui.app;
    appearance_page(app);
    command(app, "theme-new", "");
    // A narrow, short window: the preview sits above the colours and is short.
    app.window().set_size(LogicalSize::new(700., 640.));
    settle();
    let whole = rect(
        &ElementHandle::find_by_accessible_label(app, "Theme preview")
            .next()
            .expect("the preview"),
    );
    assert!(whole.3 - whole.1 < 220., "the preview is short here");
    assert_eq!(
        ElementHandle::find_by_element_id(app, "ThemePreview::other").count(),
        0,
        "the first message is left out"
    );
    let mine = preview_part(app, "mine");
    let mention = preview_part(app, "mention");
    let composer = preview_part(app, "composer");
    assert!(
        mine.3 <= mention.1 + 0.5,
        "your message is above the mention"
    );
    assert!(
        mention.3 <= composer.1 + 0.5,
        "the mention is not under the message box: {mention:?} {composer:?}"
    );
    // The colours' scroll area starts below the preview and caption, not under them, and ends inside
    // the window. (The rows themselves are not compared: their position follows the scroll offset.)
    let colours = rect(
        &ElementHandle::find_by_element_id(app, "ThemeEditorLayer::colours")
            .next()
            .expect("the colours' scroll area"),
    );
    let whole = rect(
        &ElementHandle::find_by_accessible_label(app, "Theme preview")
            .next()
            .expect("the preview"),
    );
    assert!(
        colours.1 >= whole.3,
        "the colours sit below the preview: colours {colours:?}, preview {whole:?}"
    );
    assert!(
        colours.3 <= 640.5,
        "the colours end inside the window: {colours:?}"
    );
}

/// The text roles hold today's sizes, follow the Text size setting like the old `font-*` did, and
/// `font-*` are aliases of them (docs/designs/ui-presets-phase0.md).
#[test]
fn text_roles_follow_the_text_size_setting() {
    let ui = window(Home::new("text-roles"));
    let t = ui.app.global::<Theme>();
    for scale in [1.0_f32, 1.5] {
        t.set_font_scale(scale);
        let roles = [
            (t.get_text_body(), t.get_font_body(), 13.),
            (t.get_text_small(), t.get_font_small(), 11.),
            (t.get_text_title(), t.get_font_title(), 20.),
            (t.get_text_heading(), t.get_font_heading(), 15.),
        ];
        for (role, alias, size) in roles {
            assert!(
                (role - size * scale).abs() < 1e-4,
                "{size}px at Text size {scale} is {role}"
            );
            assert_eq!(alias, role, "the font-* name reads the role");
        }
    }
}

#[test]
fn the_caption_has_room_for_two_lines() {
    let ui = window(Home::new("theme-preview-caption"));
    let app = &ui.app;
    appearance_page(app);
    command(app, "theme-new", "");
    settle();
    let caption = ElementHandle::find_by_element_id(app, "ThemeEditorLayer::caption")
        .next()
        .expect("the caption");
    let small = app.global::<Theme>().get_font_small();
    assert!(
        caption.size().height >= 2. * small,
        "two lines of {small}px fit in {}px",
        caption.size().height
    );
}

#[test]
fn right_to_left_mirrors_what_is_inside_the_bubbles() {
    let ui = window(Home::new("theme-preview-rtl-bubbles"));
    let app = &ui.app;
    appearance_page(app);
    command(app, "theme-new", "");
    let order = |app: &AppWindow| {
        let left = |id: &str| preview_part(app, id).0;
        (
            left("plan-text") < left("link"),
            left("mention-text") < left("check-text") && left("check-text") < left("code-box"),
        )
    };
    assert_eq!(
        order(app),
        (true, true),
        "left to right: text, then link; mention, text, code"
    );
    app.global::<Theme>().set_rtl(true);
    assert_eq!(
        order(app),
        (false, false),
        "right to left: the order is reversed"
    );
    for (inner, bubble) in [("link", "mine"), ("code-box", "mention")] {
        let (inner, bubble) = (preview_part(app, inner), preview_part(app, bubble));
        assert!(
            inner.0 >= bubble.0 - 0.5 && inner.2 <= bubble.2 + 0.5,
            "{inner:?} stays inside {bubble:?}"
        );
    }
}
#[test]
fn a_picker_drag_out_of_gamut_snaps_back() {
    let ui = window(Home::new("theme-editor-gamut"));
    let app = &ui.app;
    command(app, "theme-new", "");
    let st = store(app);
    // Lightness 50, chroma 10 (0.04), hue 30 (108 degrees) is a colour sRGB has: the sliders stay.
    command(app, "editor-lch", &format!("5{US}50{US}10{US}30"));
    let row = st.get_editor_rows().row_data(5).unwrap();
    assert_eq!((row.l, row.c, row.h), (50.0, 10.0, 30.0));
    // Chroma 100 (0.4) at that hue is far outside it: the slider goes back to what was stored.
    command(app, "editor-lch", &format!("5{US}50{US}100{US}30"));
    let row = st.get_editor_rows().row_data(5).unwrap();
    assert!(
        row.c < 60.0,
        "snapped back to the clipped chroma: {}",
        row.c
    );
    assert!(row.c > 0.0);
    assert_eq!(row.l, 50.0);
}

#[test]
fn an_adjusted_colour_shows_picked_and_drawn() {
    let ui = window(Home::new("theme-editor-adjusted"));
    let app = &ui.app;
    command(app, "theme-new", "");
    let st = store(app);
    command(app, "editor-hex", &format!("3{US}#ffffff"));
    command(app, "editor-hex", &format!("4{US}#dddddd"));
    let adjusted: Vec<_> = st.get_editor_adjusted().iter().collect();
    let fg = adjusted
        .iter()
        .find(|a| a.token == "fg")
        .unwrap_or_else(|| panic!("fg was moved: {} entries", adjusted.len()));
    assert_eq!(fg.picked, rgb(0xdddddd), "what the user picked");
    assert_ne!(fg.drawn, fg.picked, "what is drawn instead");
    assert_ne!(
        st.get_editor_content().fg,
        rgb(0xdddddd),
        "the preview draws the moved colour"
    );
}

#[test]
fn keep_my_colours_marks_low_contrast() {
    let ui = window(Home::new("theme-editor-keep"));
    let app = &ui.app;
    appearance_page(app);
    press(app, "New custom theme");
    let st = store(app);
    command(app, "editor-name", "Faint");
    command(app, "editor-hex", &format!("3{US}#ffffff"));
    command(app, "editor-hex", &format!("4{US}#dddddd"));
    command(app, "editor-keep", "1");
    assert_eq!(st.get_editor_adjusted().row_count(), 0, "nothing moves");
    assert!(st.get_editor_low_contrast());
    assert!(st.get_editor_failing().row_count() > 0);
    assert_eq!(st.get_editor_content().fg, rgb(0xdddddd));
    press(app, "Save");
    let tile = st
        .get_themes()
        .iter()
        .find(|t| t.name == "Faint")
        .expect("the tile");
    assert!(tile.low_contrast, "the tile shows the tag");
    assert!(saved_themes(&ui).custom[0].keep_original);
}

#[test]
fn copy_theme_puts_the_share_line_on_the_clipboard() {
    let (home, ids) = home_with_custom("theme-copy", &["Mine".to_string()]);
    let ui = window(home);
    let app = &ui.app;
    command(app, "theme-copy", &ids[0]);
    let want = appearance::share::export("Mine", &appearance::themes::builtins()[3].base);
    assert!(
        ui.log.borrow().contains(&format!("copy {want}")),
        "{:?}",
        ui.log.borrow()
    );
    assert_eq!(store(app).get_notice(), "Theme copied.");
    // The line is one the import accepts.
    command(app, "theme-import", &want);
    assert_eq!(store(app).get_editor_error(), "");
    assert_eq!(store(app).get_editor_name(), "Mine");
}

#[test]
fn import_shows_each_refusal_sentence() {
    let ui = window(Home::new("theme-import-refusals"));
    let app = &ui.app;
    appearance_page(app);
    let colours = "#1d2b45,#e6ecf5,#2f4a75,#ffffff,#1c2430,#2f6fd6,#1f57b8,#d93f3f";
    let long_name = "n".repeat(41);
    let cases = [
        (
            "a".repeat(201),
            "too-long",
            "The line is longer than 200 characters.",
        ),
        (
            "hello".to_string(),
            "not-a-theme",
            "This is not an IronTeams theme line.",
        ),
        (
            format!("ironteams-theme:2:Night:{colours}"),
            "version",
            "This theme line comes from a newer IronTeams.",
        ),
        (
            format!("ironteams-theme:1::{colours}"),
            "name-empty",
            "The theme has no name.",
        ),
        (
            format!("ironteams-theme:1:{long_name}:{colours}"),
            "name-too-long",
            "The name is longer than 40 characters.",
        ),
        (
            format!("ironteams-theme:1:a:b:{colours}"),
            "name-colon",
            "The name may not contain a colon.",
        ),
        (
            format!("ironteams-theme:1:a\u{202e}b:{colours}"),
            "name-hidden",
            "The name contains hidden or control characters.",
        ),
        (
            "ironteams-theme:1:Night:#1d2b45".to_string(),
            "colours",
            "The line must hold exactly 8 colours written as #rrggbb.",
        ),
    ];
    for (line, code, sentence) in cases {
        command(app, "theme-import", &line);
        let st = store(app);
        assert!(st.get_editor_open(), "{code}: the editor shows the refusal");
        assert_eq!(st.get_editor_mode(), "import");
        assert_eq!(st.get_editor_error(), code);
        assert!(!st.get_editor_can_save(), "{code}: Save is off");
        assert_eq!(st.invoke_share_error(code.into()), sentence);
        assert_eq!(text_of(app, "Problem"), sentence, "{code}: shown");
        assert_eq!(previews(app), 0, "{code}: a refused line shows no preview");
        command(app, "editor-save", "");
        command(app, "editor-cancel", "");
        assert!(!st.get_editor_open());
    }
    assert!(saved_themes(&ui).custom.is_empty(), "nothing was saved");
}

#[test]
fn import_saves_under_a_free_name() {
    let ui = window(Home::new("theme-import-save"));
    let app = &ui.app;
    appearance_page(app);
    let line = appearance::share::export("Dusk", &appearance::themes::builtins()[3].base);
    press(app, "Import");
    assert!(store(app).get_import_open());
    command(app, "theme-import", &line);
    let st = store(app);
    assert!(!st.get_import_open(), "the dialog closes for the preview");
    assert_eq!(st.get_editor_mode(), "import");
    assert_eq!(st.get_editor_name(), "Dusk");
    assert!(st.get_editor_can_save());
    assert!(saved_themes(&ui).custom.is_empty(), "nothing before Save");
    press(app, "Save");
    let saved = saved_themes(&ui);
    assert_eq!(saved.custom.len(), 1);
    assert_eq!(saved.custom[0].name, "Dusk (2)", "Dusk is a built-in name");
    assert_eq!(
        saved.choice,
        Some(ThemeChoice::Fixed(saved.custom[0].id.clone()))
    );
}

#[test]
fn rename_and_delete() {
    let (home, ids) = home_with_custom("theme-rename", &["Old".to_string(), "Other".to_string()]);
    let ui = window(home);
    let app = &ui.app;
    let st = store(app);
    st.set_rename_id(ids[0].as_str().into());
    command(app, "theme-rename", &format!("{}{US}a:b", ids[0]));
    assert_eq!(st.get_editor_error(), "name-colon");
    assert_eq!(st.get_rename_id().as_str(), ids[0], "the dialog stays");
    command(app, "theme-rename", &format!("{}{US}Fresh", ids[0]));
    assert_eq!(st.get_rename_id(), "", "the dialog closes");
    assert_eq!(saved_themes(&ui).custom[0].name, "Fresh");
    assert!(
        st.get_themes().iter().any(|t| t.name == "Fresh"),
        "the tile has the new name"
    );
    // The theme in use is deleted: the app goes back to a built-in look.
    command(app, "theme-pick", &ids[0]);
    command(app, "theme-delete", &ids[0]);
    let saved = saved_themes(&ui);
    assert_eq!(saved.custom.len(), 1);
    assert_eq!(saved.custom[0].name, "Other");
    assert!(st.get_themes().iter().all(|t| t.name != "Fresh"));
}

/// The "..." on the tile of a custom theme, clicked with the pointer as a person does.
fn open_tile_menu(app: &AppWindow, name: &str) {
    appearance_page(app);
    settle();
    control(app, &format!("Theme options: {name}")).mock_single_click(PointerEventButton::Left);
    settle();
}

/// A row of the open tile menu, clicked with the pointer (not through the accessible action).
fn click_tile_menu(app: &AppWindow, label: &str) {
    settle();
    let row = ElementHandle::find_by_accessible_label(app, label)
        .find(|e| e.type_name().as_deref() == Some("MenuItem"))
        .unwrap_or_else(|| panic!("no menu row {label:?}"));
    row.mock_single_click(PointerEventButton::Left);
    settle();
}

#[test]
fn the_tile_menu_rows_work_with_the_pointer() {
    let (home, ids) = home_with_custom("theme-tile-menu", &["Mine".to_string()]);
    let ui = window(home);
    let app = &ui.app;
    let st = store(app);

    open_tile_menu(app, "Mine");
    click_tile_menu(app, "Rename");
    assert_eq!(
        st.get_rename_id().as_str(),
        ids[0],
        "Rename opens the dialog"
    );
    assert_eq!(st.get_rename_name(), "Mine");
    st.set_rename_id("".into());

    open_tile_menu(app, "Mine");
    click_tile_menu(app, "Copy theme");
    assert_eq!(
        st.get_notice(),
        "Theme copied.",
        "Copy theme copies the line"
    );

    open_tile_menu(app, "Mine");
    click_tile_menu(app, "Edit");
    assert!(st.get_editor_open(), "Edit opens the editor");
    assert_eq!(st.get_editor_mode(), "edit");
    command(app, "editor-cancel", "");

    open_tile_menu(app, "Mine");
    click_tile_menu(app, "Delete");
    assert_eq!(saved_themes(&ui).custom.len(), 1, "Delete asks first");
    ElementHandle::find_by_accessible_label(app, "Delete")
        .filter(|e| e.type_name().as_deref() == Some("Button"))
        .last()
        .expect("the Delete button of the question")
        .mock_single_click(PointerEventButton::Left);
    settle();
    assert!(
        saved_themes(&ui).custom.is_empty(),
        "the second Delete deletes"
    );
}

#[test]
fn the_limit_disables_new_and_import() {
    let names: Vec<String> = (1..=50).map(|i| format!("T{i}")).collect();
    let (home, _) = home_with_custom("theme-limit", &names);
    let ui = window(home);
    let app = &ui.app;
    appearance_page(app);
    let st = store(app);
    assert!(st.get_themes_full());
    assert_eq!(
        control(app, "New custom theme").accessible_enabled(),
        Some(false)
    );
    assert_eq!(control(app, "Import").accessible_enabled(), Some(false));
    assert_eq!(
        st.invoke_share_error("limit".into()),
        "You have 50 custom themes, the most IronTeams keeps. Delete one first."
    );
    // The command refuses too, whatever the buttons say.
    command(app, "theme-new", "");
    assert_eq!(st.get_editor_error(), "limit");
    assert!(!st.get_editor_can_save());
    command(app, "editor-save", "");
    assert_eq!(saved_themes(&ui).custom.len(), 50);
    command(app, "theme-import", LINE);
    assert_eq!(st.get_editor_error(), "limit");
}

#[test]
fn the_name_field_drops_colons_and_hidden_characters() {
    let ui = window(Home::new("theme-editor-name"));
    let app = &ui.app;
    command(app, "theme-new", "");
    let st = store(app);
    command(app, "editor-name", "A:B\u{202e}C\n");
    assert_eq!(st.get_editor_name(), "ABC");
    command(app, "editor-name", &"x".repeat(60));
    assert_eq!(st.get_editor_name().chars().count(), 40);
    command(app, "editor-name", "");
    assert!(!st.get_editor_can_save(), "a theme needs a name");
}

#[test]
fn a_chip_preview_opens_the_import() {
    let ui = window(Home::new("theme-chip"));
    let app = &ui.app;
    app.set_current_id("48:notes".into());
    app.set_current_title("Notes".into());
    let chip = Msg {
        theme_name: "Night shift".into(),
        theme_nav: rgb(0x1d2b45),
        theme_content: rgb(0xffffff),
        theme_accent: rgb(0x2f6fd6),
        theme_line: LINE.into(),
        ..msg("m1", LINE, false)
    };
    app.set_messages(ModelRc::new(VecModel::from(vec![chip])));
    settle();
    let log = Log::default();
    let l = log.clone();
    let weak = app.as_weak();
    app.global::<MediaStore>().on_command(move |name, arg| {
        l.borrow_mut().push(format!("{name} {arg}"));
        if let Some(w) = weak.upgrade() {
            crate::ui::settings::route_theme_preview(&w, &name, &arg);
        }
    });
    press(app, "Preview");
    assert_eq!(log.borrow().as_slice(), [format!("theme-preview {LINE}")]);
    let st = store(app);
    assert!(st.get_open(), "Settings is shown");
    assert_eq!(st.get_page(), "appearance");
    assert!(st.get_editor_open());
    assert_eq!(st.get_editor_mode(), "import");
    assert_eq!(st.get_editor_name(), "Night shift");
    assert_eq!(st.get_editor_error(), "");
    assert!(saved_themes(&ui).custom.is_empty(), "nothing is saved yet");
    assert_eq!(
        app.global::<Theme>().get_content().bg,
        rgb(0x141414),
        "nothing is applied yet"
    );
    assert!(
        !crate::ui::settings::route_theme_preview(app, "photo", "x"),
        "other commands pass through"
    );
}

#[test]
fn a_look_chip_preview_tries_the_look_on_the_window() {
    const STYLE: &str = "ironteams-style:1:My calm:sh=3;sp=2;ed=lines";
    let ui = window(Home::new("look-chip"));
    let app = &ui.app;
    app.set_current_id("48:notes".into());
    app.set_current_title("Notes".into());
    let chip = Msg {
        style_name: "My calm".into(),
        style_line: STYLE.into(),
        ..msg("m1", STYLE, false)
    };
    app.set_messages(ModelRc::new(VecModel::from(vec![chip])));
    settle();
    let log = Log::default();
    let l = log.clone();
    let weak = app.as_weak();
    app.global::<MediaStore>().on_command(move |name, arg| {
        l.borrow_mut().push(format!("{name} {arg}"));
        if let Some(w) = weak.upgrade() {
            crate::ui::settings::route_theme_preview(&w, &name, &arg);
        }
    });
    let before = app.global::<Theme>().get_sizes();
    assert!(control(app, "Preview").size().width > 0., "the chip shows");
    press(app, "Preview");
    assert_eq!(log.borrow().as_slice(), [format!("style-preview {STYLE}")]);
    let st = store(app);
    assert!(
        !st.get_open(),
        "the look shows on the window, not in Settings"
    );
    assert_eq!(st.get_look_trial_seconds(), 15, "with the Keep/Revert bar");
    assert_eq!(st.get_look_trial_name(), "My calm");
    assert_ne!(
        app.global::<Theme>().get_sizes(),
        before,
        "the look is drawn"
    );
    assert!(
        Local::load(&ui.home.paths().config_dir)
            .styles
            .custom
            .is_empty(),
        "nothing is saved until Keep"
    );
}

#[test]
fn a_malformed_line_shows_no_chip() {
    let ui = window(Home::new("theme-no-chip"));
    let app = &ui.app;
    app.set_current_id("48:notes".into());
    app.set_current_title("Notes".into());
    let text = "ironteams-theme:1:Night shift:#1d2b45";
    app.set_messages(ModelRc::new(VecModel::from(vec![msg("m1", text, false)])));
    settle();
    assert!(
        find_label(app, "Preview").is_empty(),
        "no chip, and no error either"
    );
}

/// The Accounts page in a window tall enough for all of it.
fn accounts_page(app: &AppWindow) {
    open_page(app, "accounts");
    app.window().set_size(LogicalSize::new(1000., 4000.));
    for _ in 0..3 {
        testing::mock_elapsed_time(Duration::from_millis(16));
    }
}

/// The unit-separator argument of "account-theme".
fn account_arg(label: &str, id: &str) -> slint::SharedString {
    format!("{label}\u{1f}{id}").into()
}

#[test]
fn the_active_accounts_theme_applies_at_once() {
    use slint::Model;
    let home = Home::new("theme-account-now").with_accounts();
    let dir = home.paths().config_dir;
    let account = home.paths().load_config().unwrap().account;
    let ui = window(home);
    let app = &ui.app;
    let t = app.global::<Theme>();
    assert_eq!(t.get_content().bg, rgb(0x141414), "IronTeams Dark");
    store(app).invoke_command(
        "account-theme".into(),
        account_arg(&account, "builtin:moss"),
    );
    assert_eq!(t.get_content().bg, rgb(0x121815), "Moss, with no restart");
    assert_eq!(
        Local::load(&dir)
            .themes
            .accounts
            .get(&account)
            .map(String::as_str),
        Some("builtin:moss")
    );
    assert_eq!(
        store(app).get_accounts().row_data(0).unwrap().theme,
        "builtin:moss"
    );
    store(app).invoke_command("account-theme".into(), account_arg(&account, ""));
    assert_eq!(t.get_content().bg, rgb(0x141414), "Same as app again");
    assert!(!Local::load(&dir).themes.accounts.contains_key(&account));
}

#[test]
fn another_accounts_theme_waits_for_its_start() {
    let home = Home::new("theme-account-later").with_accounts();
    let dir = home.paths().config_dir;
    let ui = window(home);
    let app = &ui.app;
    let t = app.global::<Theme>();
    store(app).invoke_command(
        "account-theme".into(),
        account_arg("second", "builtin:moss"),
    );
    assert_eq!(
        t.get_content().bg,
        rgb(0x141414),
        "the active account is not second"
    );
    assert_eq!(
        Local::load(&dir)
            .themes
            .accounts
            .get("second")
            .map(String::as_str),
        Some("builtin:moss")
    );
    // Removing the active account makes "second" the one the next start uses.
    accounts_page(app);
    press(app, "Remove Test User");
    press(app, "Yes, remove the account");
    assert_eq!(
        t.get_content().bg,
        rgb(0x141414),
        "still the running account's look"
    );
    let again = restart(&ui);
    assert_eq!(
        again.global::<Theme>().get_content().bg,
        rgb(0x121815),
        "the next start shows second's Moss"
    );
}

#[test]
fn removing_an_account_removes_its_theme() {
    let home = Home::new("theme-account-remove").with_accounts();
    let dir = home.paths().config_dir;
    let ui = window(home);
    let app = &ui.app;
    store(app).invoke_command(
        "account-theme".into(),
        account_arg("second", "builtin:ember"),
    );
    assert!(Local::load(&dir).themes.accounts.contains_key("second"));
    accounts_page(app);
    press(app, "Remove second");
    press(app, "Yes, remove the account");
    assert!(!Local::load(&dir).themes.accounts.contains_key("second"));
}

#[test]
fn the_call_theme_changes_only_the_call_region() {
    let ui = window(Home::new("theme-call"));
    let app = &ui.app;
    appearance_page(app);
    press(app, "Theme: IronTeams Light");
    press(app, "Calls and meetings");
    press(app, "Calls and meetings: IronTeams Dark");
    let t = app.global::<Theme>();
    assert!(t.get_call().dark, "the call is dark");
    assert!(!t.get_content().dark, "the content area stays light");
    assert!(!t.get_nav().dark, "and so does the nav");
    assert_eq!(store(app).get_call_theme(), "builtin:dark");
    assert_eq!(
        Local::load(&ui.home.paths().config_dir).themes.call,
        CallChoice::Fixed("builtin:dark".into())
    );
    store(app).invoke_command("call-theme".into(), "".into());
    assert_eq!(t.get_call(), t.get_content(), "Same as app");
}
