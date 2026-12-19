//! The accessibility checks of the presets (docs/designs/ui-presets-release2.md, Technical Plan,
//! section 8, and PR U3), on the real window drawn by Slint's software renderer: Classic and Calm
//! on the twelve `style_shots` screens Calm is drawn on, in English and Arabic.
//!
//! *   Buttons and rows are at least 24 px. This measures the controls with a literal height,
//!     which the resolver does not clamp. Classic's own sizes are frozen: a control Classic already
//!     draws under 24 px on one of the screens is printed, and Calm may keep it at that size but
//!     not make it smaller or add one.
//! *   Tab puts a focus ring on an icon button, and the ring shows in the drawn frame.
//! *   No text role a look changed is under 11 px (the resolver's rule).
//! *   The app bar, the top band and the content panes do not overlap, and an open overlay (a
//!     menu, a dialog, Settings, the call) lies inside the window, beside the app bar and from
//!     `Shell.menu-top` down.
//! *   Under Calm the menus and dialogs draw their line in the theme's `fg-subtle`.
//! *   Under Calm the conversation header's tab names are as wide as Classic draws them: the
//!     look changes no text size, so a narrower name is cut ("C…" for Chat).
//!
//! One screen failing does not stop the others: the test fails at the end and names each problem.

use super::audit_shots::{S, open_chat, reset, warm, warm_settle};
use super::settings::{Home, env};
use super::settings_shots::{ShotPlatform, settle};
use super::style_shots::{CALM_SCREENS, H, W, keep_look, style_scenes, undo};
use super::*;
use crate::ui::settings::{install, size_tokens_read};
use crate::{SettingsStore, Shell, Theme};
use appearance::roles::{ROLES, RoleKind, index};
use appearance::styles::CALM_ID;
use i_slint_backend_testing::{AccessibleRole, ElementQuery};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::{Color, PhysicalSize, Rgb8Pixel};
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

/// x, y, width and height in window coordinates.
type Rect = [f32; 4];

const HIT_MIN: f32 = 24.;
const SMALLEST_TEXT: i32 = 11;

fn rect(e: &ElementHandle) -> Rect {
    let (p, s) = (e.absolute_position(), e.size());
    [p.x, p.y, s.width, s.height]
}

/// The two rectangles share more than half a pixel each way.
fn overlap(a: Rect, b: Rect) -> bool {
    a[0].max(b[0]) < (a[0] + a[2]).min(b[0] + b[2]) - 0.5
        && a[1].max(b[1]) < (a[1] + a[3]).min(b[1] + b[3]) - 0.5
}

fn inside_window(r: Rect) -> bool {
    r[0] >= -0.5 && r[1] >= -0.5 && r[0] + r[2] <= W as f32 + 0.5 && r[1] + r[3] <= H as f32 + 0.5
}

fn drawn(r: Rect) -> bool {
    r[2] > 0. && r[3] > 0. && overlap(r, [0., 0., W as f32, H as f32])
}

/// The first drawn element of this type.
fn first(app: &AppWindow, type_name: &str) -> Option<Rect> {
    ElementHandle::find_by_element_type_name(app, type_name)
        .map(|e| rect(&e))
        .find(|r| drawn(*r))
}

/// The surfaces whose line the edges seed covers, on these screens: the menu cards, the dialog
/// frames, the Forward dialog and the "Settings and more" menu.
fn surfaces(app: &AppWindow) -> Vec<(String, ElementHandle)> {
    let mut v = Vec::new();
    for t in ["MenuFrame", "MenuColumn", "DialogFrame", "ForwardDialog"] {
        v.extend(ElementHandle::find_by_element_type_name(app, t).map(|e| (t.to_string(), e)));
    }
    for id in ["ModalDialog::panel", "MoreMenu::panel"] {
        v.extend(ElementHandle::find_by_element_id(app, id).map(|e| (id.to_string(), e)));
    }
    v.retain(|(_, e)| drawn(rect(e)) && e.computed_opacity() > 0.99);
    v
}

/// The overlays: the surfaces above, Settings and the call screen.
fn overlays(app: &AppWindow) -> Vec<(String, Rect)> {
    let mut v: Vec<(String, Rect)> = surfaces(app)
        .into_iter()
        .map(|(n, e)| (n, rect(&e)))
        .collect();
    for t in ["SettingsPage", "CallWindow"] {
        if let Some(r) = first(app, t) {
            v.push((t.to_string(), r));
        }
    }
    v
}

/// The window drawn into memory, row after row.
fn frame(win: &MinimalSoftwareWindow) -> Vec<Rgb8Pixel> {
    let mut buf = vec![Rgb8Pixel::default(); (W * H) as usize];
    win.request_redraw();
    win.draw_if_needed(|r| {
        r.render(&mut buf, W as usize);
    });
    buf
}

fn pixel(buf: &[Rgb8Pixel], x: i32, y: i32) -> Option<Rgb8Pixel> {
    (x >= 0 && y >= 0 && x < W as i32 && y < H as i32)
        .then(|| buf[(y as u32 * W + x as u32) as usize])
}

fn near(p: Rgb8Pixel, c: Color) -> bool {
    let d = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 12;
    d(p.r, c.red()) && d(p.g, c.green()) && d(p.b, c.blue())
}

fn hex(p: Rgb8Pixel) -> String {
    format!("#{:02x}{:02x}{:02x}", p.r, p.g, p.b)
}

/// The pixels on a surface's 1 px line, halfway along each edge that sits on a whole pixel (a
/// line between two pixels is blended and says nothing about its colour). Left and right first:
/// a menu's title or a selected row can touch the top edge.
fn line_pixels(buf: &[Rgb8Pixel], r: Rect) -> Vec<(&'static str, Rgb8Pixel)> {
    let whole = |v: f32| (v - v.round()).abs() < 0.01;
    let mid_x = (r[0] + r[2] / 2.).floor() as i32;
    let mid_y = (r[1] + r[3] / 2.).floor() as i32;
    let mut at = Vec::new();
    if whole(r[0]) {
        at.push(("left", r[0].round() as i32, mid_y));
    }
    if whole(r[0] + r[2]) {
        at.push(("right", (r[0] + r[2]).round() as i32 - 1, mid_y));
    }
    if at.is_empty() {
        if whole(r[1]) {
            at.push(("top", mid_x, r[1].round() as i32));
        }
        if whole(r[1] + r[3]) {
            at.push(("bottom", mid_x, (r[1] + r[3]).round() as i32 - 1));
        }
    }
    at.into_iter()
        .filter_map(|(edge, x, y)| pixel(buf, x, y).map(|p| (edge, p)))
        .collect()
}

/// The buttons and rows of the window, by role, type and name, with their smallest size.
fn controls(app: &AppWindow) -> BTreeMap<String, (f32, f32)> {
    let found = ElementQuery::from_root(app)
        .match_descendants()
        .match_predicate(|e| {
            matches!(
                e.accessible_role(),
                Some(
                    AccessibleRole::Button
                        | AccessibleRole::Checkbox
                        | AccessibleRole::Combobox
                        | AccessibleRole::ListItem
                        | AccessibleRole::RadioButton
                        | AccessibleRole::Switch
                        | AccessibleRole::Tab
                )
            )
        })
        .find_all();
    let mut v: BTreeMap<String, (f32, f32)> = BTreeMap::new();
    for e in found {
        let r = rect(&e);
        if !drawn(r) || e.computed_opacity() < 0.01 {
            continue;
        }
        let key = format!(
            "{:?} {} {:?}",
            e.accessible_role().unwrap(),
            e.type_name().unwrap_or_default(),
            label(&e)
        );
        let size = v.entry(key).or_insert((r[2], r[3]));
        *size = (size.0.min(r[2]), size.1.min(r[3]));
    }
    v
}

/// The conversation header's tabs, by name, with the drawn width of the name in each.
fn tab_names(app: &AppWindow) -> BTreeMap<String, f32> {
    let mut v = BTreeMap::new();
    let tabs = ElementQuery::from_root(app)
        .match_descendants()
        .match_accessible_role(AccessibleRole::Tab)
        .find_all();
    for tab in tabs {
        if !drawn(rect(&tab)) || tab.computed_opacity() < 0.01 {
            continue;
        }
        let name = tab
            .query_descendants()
            .match_predicate(|e| e.id().is_some_and(|id| id.ends_with("::tab-label")))
            .find_first();
        if let Some(name) = name {
            v.insert(label(&tab), name.size().width);
        }
    }
    v
}

fn small((w, h): (f32, f32)) -> bool {
    w < HIT_MIN - 0.5 || h < HIT_MIN - 0.5
}

/// The app bar, the top band and the content panes do not overlap; an overlay lies inside the
/// window, beside the app bar and from `Shell.menu-top` down.
fn check_overlap(app: &AppWindow, problems: &mut Vec<String>) {
    let Some(top) = first(app, "AppTopBar") else {
        problems.push("no top band".into());
        return;
    };
    let bar = first(app, "AppRail");
    let panes: Vec<(&str, Rect)> = ["Sidebar", "ChatPaneHeader"]
        .into_iter()
        .filter_map(|t| first(app, t).map(|r| (t, r)))
        .collect();
    if let Some(bar) = bar
        && overlap(bar, top)
    {
        problems.push(format!("the app bar {bar:?} overlaps the top band {top:?}"));
    }
    for (name, r) in &panes {
        if overlap(*r, top) {
            problems.push(format!("{name} {r:?} overlaps the top band {top:?}"));
        }
        if let Some(bar) = bar
            && overlap(*r, bar)
        {
            problems.push(format!("{name} {r:?} overlaps the app bar {bar:?}"));
        }
    }
    let menu_top = app.global::<Shell>().get_menu_top();
    for (name, r) in overlays(app) {
        if !inside_window(r) {
            problems.push(format!("the overlay {name} {r:?} leaves the window"));
        }
        if let Some(bar) = bar
            && overlap(r, bar)
        {
            problems.push(format!(
                "the overlay {name} {r:?} overlaps the app bar {bar:?}"
            ));
        }
        if r[1] < menu_top - 0.5 {
            problems.push(format!(
                "the overlay {name} {r:?} starts above the menus' top {menu_top}"
            ));
        }
    }
}

/// Under Calm every covered surface drawn whole on a pixel draws its line in `fg-subtle`;
/// returns how many surfaces were measured.
fn check_lines(app: &AppWindow, buf: &[Rgb8Pixel], problems: &mut Vec<String>) -> usize {
    let t = app.global::<Theme>();
    let subtle = [
        t.get_content().fg_subtle,
        t.get_nav().fg_subtle,
        t.get_call().fg_subtle,
    ];
    let mut measured = 0;
    for (name, e) in surfaces(app) {
        let r = rect(&e);
        let at = line_pixels(buf, r);
        if at.is_empty() {
            continue;
        }
        measured += 1;
        for (edge, p) in at {
            if !subtle.iter().any(|c| near(p, *c)) {
                problems.push(format!(
                    "{name} {r:?}: its {edge} line is {}, not fg-subtle",
                    hex(p)
                ));
            }
        }
    }
    measured
}

/// Tab until the focus ring is on an icon button; the ring and the button.
fn tab_to_icon_button(app: &AppWindow) -> Option<(ElementHandle, ElementHandle)> {
    let around = |ring: &ElementHandle, b: &ElementHandle| {
        let ([rx, ry, rw, rh], [x, y, w, h]) = (rect(ring), rect(b));
        w > 0.
            && (rx - (x - 3.)).abs() < 1.
            && (ry - (y - 3.)).abs() < 1.
            && (rw - (w + 6.)).abs() < 1.
            && (rh - (h + 6.)).abs() < 1.
    };
    for _ in 0..120 {
        key(app, Key::Tab, true);
        key(app, Key::Tab, false);
        settle();
        let Some(ring) =
            ElementHandle::find_by_element_id(app, "FocusRing::ring").find(|r| r.size().width > 0.)
        else {
            continue;
        };
        if let Some(b) =
            ElementHandle::find_by_element_type_name(app, "IconButton").find(|b| around(&ring, b))
        {
            return Some((ring, b));
        }
    }
    None
}

/// The focus ring is inside the window, not faded, and drawn in the accent on at least two of
/// its four sides (the tip shown at once may cover one).
fn check_focus_ring(app: &AppWindow, win: &MinimalSoftwareWindow, problems: &mut Vec<String>) {
    let Some((ring, button)) = tab_to_icon_button(app) else {
        problems.push("Tab did not put the focus ring on an icon button".into());
        return;
    };
    let r = rect(&ring);
    let name = label(&button);
    if !inside_window(r) {
        problems.push(format!(
            "the focus ring of {name:?} {r:?} leaves the window"
        ));
    }
    if ring.computed_opacity() < 0.99 {
        problems.push(format!("the focus ring of {name:?} is faded"));
    }
    warm(win, W, H);
    let buf = frame(win);
    let t = app.global::<Theme>();
    let accent = [t.get_content().accent, t.get_nav().accent];
    // The ring is 2 px wide: the second pixel in from its outer edge is always covered whole.
    let (l, tp) = (r[0].floor() as i32 + 1, r[1].floor() as i32 + 1);
    let (rt, b) = (
        (r[0] + r[2]).ceil() as i32 - 2,
        (r[1] + r[3]).ceil() as i32 - 2,
    );
    let (mx, my) = (
        (r[0] + r[2] / 2.).floor() as i32,
        (r[1] + r[3] / 2.).floor() as i32,
    );
    let sides = [(l, my), (rt, my), (mx, tp), (mx, b)];
    let seen: Vec<String> = sides
        .iter()
        .filter_map(|&(x, y)| pixel(&buf, x, y))
        .map(hex)
        .collect();
    let shown = sides
        .iter()
        .filter_map(|&(x, y)| pixel(&buf, x, y))
        .filter(|p| accent.iter().any(|c| near(*p, *c)))
        .count();
    if shown < 2 {
        problems.push(format!(
            "the focus ring of {name:?} {r:?} shows on {shown} sides (left, right, top, bottom: {seen:?})"
        ));
    }
}

/// No text role the look changed is under 11 px; the line colour follows the edges.
fn check_sizes(app: &AppWindow, calm: bool, problems: &mut Vec<String>) {
    for (name, v) in size_tokens_read(&app.global::<Theme>().get_sizes()) {
        let Some(i) = index(name) else { continue };
        let role = &ROLES[i];
        if role.kind == RoleKind::Text && v != role.classic && v < SMALLEST_TEXT {
            problems.push(format!(
                "{name} is {v} px (Classic {}), under {SMALLEST_TEXT} px",
                role.classic
            ));
        }
    }
    if app.global::<Theme>().get_layout().line_fg_subtle != calm {
        problems.push(format!(
            "the lines are not in fg-subtle exactly under Calm (calm {calm})"
        ));
    }
}

/// What a scene's setup gets, at the pictures' size.
fn scene_of<'a>(app: &'a AppWindow, win: &'a MinimalSoftwareWindow, ar: bool) -> S<'a> {
    S {
        app,
        win,
        w: W,
        h: H,
        ar,
    }
}

#[test]
fn classic_and_calm_pass_the_accessibility_checks_on_the_style_screens() {
    assert!(
        !PLATFORM_SET.replace(true),
        "the software renderer must be set before the first window"
    );
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(ShotPlatform(window.clone()))).unwrap();
    window.set_size(PhysicalSize::new(W, H));

    let home = Home::new("look-a11y");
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
    let scenes: Vec<_> = style_scenes()
        .into_iter()
        .filter(|(name, _)| CALM_SCREENS.contains(name))
        .collect();
    assert_eq!(
        scenes.len(),
        CALM_SCREENS.len(),
        "style_shots names every screen"
    );

    // Each scene in the dark theme with the look kept over it, as the pictures draw it.
    let open = |preset: Option<&str>| {
        reset(&app);
        settings.invoke_command("theme".into(), "dark".into());
        if let Some(id) = preset {
            keep_look(&app, id);
        }
        warm(&window, W, H);
    };
    let s = |ar: bool| scene_of(&app, &window, ar);

    let mut problems: Vec<String> = Vec::new();
    // Classic's controls on the twelve screens, per language: their sizes are the floor Calm may
    // not go under. One floor for all the screens: Calm draws some of Classic's own controls on
    // other screens (its flat messages name me, as Classic's `messages-flat` does).
    let mut classic: BTreeMap<&str, BTreeMap<String, (f32, f32)>> = BTreeMap::new();
    // Classic's header tab names, by screen, language and tab: Calm draws them as wide.
    let mut classic_tabs: BTreeMap<String, f32> = BTreeMap::new();
    for preset in [None, Some(CALM_ID)] {
        let look = if preset.is_some() { "Calm" } else { "Classic" };
        for language in ["en", "ar"] {
            lang(language);
            let ar = language == "ar";
            let mut measured = 0;
            let mut tabs_measured = 0;
            for (name, sc) in &scenes {
                let at = format!("{look}, {name}, {language}");
                let mut found = Vec::new();
                let r = catch_unwind(AssertUnwindSafe(|| {
                    open(preset);
                    (sc.setup)(&s(ar));
                    warm_settle(&s(ar));
                    check_overlap(&app, &mut found);
                    let seen = controls(&app);
                    let screen = format!("{name} {language}");
                    let tabs = tab_names(&app);
                    match preset {
                        None => {
                            for (k, size) in seen.iter().filter(|(_, sz)| small(**sz)) {
                                eprintln!("Classic draws under 24 px on {screen}: {k} {size:?}");
                            }
                            for (tab, w) in &tabs {
                                classic_tabs.insert(format!("{screen} {tab}"), *w);
                            }
                            let floor = classic.entry(language).or_default();
                            for (k, (w, h)) in seen {
                                let size = floor.entry(k).or_insert((w, h));
                                *size = (size.0.min(w), size.1.min(h));
                            }
                        }
                        Some(_) => {
                            let floor = classic.get(language).cloned().unwrap_or_default();
                            for (k, (w, h)) in seen.into_iter().filter(|(_, sz)| small(*sz)) {
                                match floor.get(&k) {
                                    Some(&(cw, ch)) if cw <= w + 0.5 && ch <= h + 0.5 => {}
                                    was => found.push(format!(
                                        "{k} is {w}x{h} px, under 24 px (Classic {was:?})"
                                    )),
                                }
                            }
                            for (tab, w) in &tabs {
                                let Some(&cw) = classic_tabs.get(&format!("{screen} {tab}")) else {
                                    continue;
                                };
                                tabs_measured += 1;
                                if *w < cw - 0.5 {
                                    found.push(format!(
                                        "the header tab {tab:?} shows its name in {w} px, Classic in {cw} px: it is cut"
                                    ));
                                }
                            }
                            let buf = frame(&window);
                            measured += check_lines(&app, &buf, &mut found);
                        }
                    }
                }));
                let _ = catch_unwind(AssertUnwindSafe(|| undo(&app)));
                if let Err(e) = r {
                    let why = e
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                        .unwrap_or_default();
                    found.push(format!("the screen failed: {why}"));
                }
                problems.extend(found.into_iter().map(|p| format!("{at}: {p}")));
            }
            if preset.is_some() && measured < 2 {
                problems.push(format!(
                    "{look}, {language}: only {measured} surfaces had a line on a whole pixel"
                ));
            }
            if preset.is_some() && tabs_measured < 3 {
                problems.push(format!(
                    "{look}, {language}: only {tabs_measured} header tabs were measured"
                ));
            }

            // The sizes, the line colour and the focus ring, on the chat view.
            let at = format!("{look}, focus ring and sizes, {language}");
            let mut found = Vec::new();
            let r = catch_unwind(AssertUnwindSafe(|| {
                open(preset);
                check_sizes(&app, preset.is_some(), &mut found);
                open_chat(&app);
                warm_settle(&s(ar));
                check_focus_ring(&app, &window, &mut found);
            }));
            let _ = catch_unwind(AssertUnwindSafe(|| undo(&app)));
            if r.is_err() {
                found.push("the check failed".into());
            }
            problems.extend(found.into_iter().map(|p| format!("{at}: {p}")));
        }
    }
    let _ = catch_unwind(AssertUnwindSafe(|| reset(&app)));
    lang("en");
    assert!(problems.is_empty(), "accessibility problems: {problems:#?}");
}
