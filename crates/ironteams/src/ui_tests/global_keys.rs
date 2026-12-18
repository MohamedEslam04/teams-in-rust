//! Global shortcuts through the real window: Settings > Shortcuts > Global shortcuts takes new keys
//! from a row, refuses keys another global shortcut or the window has with the reason, resets, and
//! saves into a temporary config directory (never the real one). No key is grabbed: CI has no
//! display, so the native route runs without its backend (`set_test_no_backend`).

use super::settings::{Home, Ui, control, open_page, window};
use super::*;
use crate::GlobalKeyStore;
use appearance::GlobalShortcutPrefs;
use hotkeys::{Action, Combo, Os, Route};
use std::path::PathBuf;

/// A temporary config directory, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        let d = std::env::temp_dir().join(format!(
            "ironteams-ui-global-keys-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }

    fn saved(&self) -> GlobalShortcutPrefs {
        GlobalShortcutPrefs::load_from(&self.0.join(appearance::shortcuts::GLOBAL_FILE_NAME))
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Lets pending property changes reach the item tree (rows behind an `if` appear or go).
fn settle() {
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
}

/// The key the row's Ctrl is: Slint reports Control as `meta` on macOS (Cmd is its `control`).
fn ctrl() -> Key {
    if cfg!(target_os = "macos") {
        Key::Meta
    } else {
        Key::Control
    }
}

fn chord(app: &AppWindow, mods: &[Key], text: &str) {
    for m in mods {
        key(app, *m, true);
    }
    key(app, text, true);
    key(app, text, false);
    for m in mods.iter().rev() {
        key(app, *m, false);
    }
    settle();
}

/// A combination as this system shows it.
fn shown(text: &str) -> String {
    Combo::parse(text)
        .unwrap_or_else(|| panic!("{text} parses"))
        .display(Os::current())
}

fn keys_of(app: &AppWindow, id: &str) -> String {
    app.global::<GlobalKeyStore>()
        .get_items()
        .iter()
        .find(|i| i.id.as_str() == id)
        .map(|i| i.keys.to_string())
        .unwrap_or_else(|| panic!("no global shortcut {id}"))
}

/// The text of the first line with this accessible label, when there is one.
fn line(app: &AppWindow, label: &str) -> Option<String> {
    settle();
    ElementHandle::find_by_accessible_label(app, label)
        .next()
        .map(|e| e.accessible_value().unwrap_or_default().to_string())
}

/// A Settings window on the Shortcuts page with the global shortcuts installed for `route`.
fn page(tag: &str, route: Route) -> (Ui, Dir) {
    let dir = Dir::new(tag);
    let ui = window(Home::new(&format!("global-keys-{tag}")));
    crate::global_keys::set_test_no_backend(true);
    crate::global_keys::install_in(&ui.app, Some(dir.0.clone()), None, route);
    open_page(&ui.app, "shortcuts");
    ui.app.window().set_size(LogicalSize::new(1000., 4000.));
    settle();
    (ui, dir)
}

#[test]
fn a_global_row_takes_new_keys_refuses_clashes_and_saves() {
    let (ui, dir) = page("rebind", Route::Native);
    let app = &ui.app;
    let store = app.global::<GlobalKeyStore>();
    assert_eq!(store.get_mode(), "native");
    assert!(
        store.get_enabled(),
        "on by default where IronTeams grabs the keys"
    );
    assert_eq!(store.get_items().row_count(), Action::ALL.len());
    assert_eq!(keys_of(app, "microphone"), shown("Ctrl+Alt+Shift+M"));
    assert_eq!(keys_of(app, "raise"), shown("Ctrl+Alt+Shift+T"));

    // A row waits for keys; Ctrl+Alt+V becomes the camera's.
    control(app, "Change shortcut: Camera on or off").invoke_accessible_default_action();
    assert_eq!(store.get_recording_id(), "camera");
    chord(app, &[ctrl(), Key::Alt], "v");
    assert_eq!(store.get_recording_id(), "");
    assert_eq!(keys_of(app, "camera"), shown("Ctrl+Alt+V"));
    assert!(store.get_customized());
    assert_eq!(dir.saved().bindings["camera"], "Ctrl+Alt+V");
    assert_eq!(dir.saved().enabled, None, "the switch was not touched");

    // The microphone's keys are refused, with the name of the shortcut that has them.
    control(app, "Change shortcut: Camera on or off").invoke_accessible_default_action();
    chord(app, &[ctrl(), Key::Alt, Key::Shift], "M");
    assert_eq!(store.get_recording_id(), "camera", "still waiting");
    assert_eq!(
        line(app, "Shortcut error").as_deref(),
        Some("Already used by Microphone on or off.")
    );
    // The window's own inline-code keys are refused too.
    chord(app, &[ctrl(), Key::Alt, Key::Shift], "C");
    assert_eq!(
        line(app, "Shortcut error").as_deref(),
        Some("IronTeams already uses that combination inside its window.")
    );
    // One modifier is too few.
    chord(app, &[ctrl()], "j");
    assert!(
        line(app, "Shortcut error").is_some_and(|t| t.starts_with("Hold at least two")),
        "{:?}",
        line(app, "Shortcut error")
    );
    press_key(app, Key::Escape);
    assert_eq!(store.get_recording_id(), "");
    assert_eq!(
        keys_of(app, "camera"),
        shown("Ctrl+Alt+V"),
        "nothing changed"
    );

    // Reset brings the default back and saves nothing.
    control(app, "Reset shortcut: Camera on or off").invoke_accessible_default_action();
    settle();
    assert_eq!(keys_of(app, "camera"), shown("Ctrl+Alt+Shift+O"));
    assert!(!store.get_customized());
    assert!(dir.saved().bindings.is_empty());
}

#[test]
fn the_switch_turns_them_off_and_the_choice_is_saved() {
    let (ui, dir) = page("switch", Route::Native);
    let app = &ui.app;
    let store = app.global::<GlobalKeyStore>();
    control(app, "Change shortcut: Microphone on or off");
    control(app, "Use global shortcuts").invoke_accessible_default_action();
    settle();
    assert!(!store.get_enabled());
    assert_eq!(dir.saved().enabled, Some(false));
    // Off: no rows, nothing to change.
    assert_eq!(
        ElementHandle::find_by_accessible_label(app, "Change shortcut: Microphone on or off")
            .count(),
        0
    );
}

#[test]
fn a_desktop_without_any_way_says_so_in_one_line() {
    let (ui, _dir) = page("none", Route::None);
    let app = &ui.app;
    assert_eq!(app.global::<GlobalKeyStore>().get_mode(), "none");
    assert!(
        line(app, "Shortcut note").is_some_and(|t| t.starts_with("Your desktop does not let apps")),
        "{:?}",
        line(app, "Shortcut note")
    );
    assert_eq!(
        ElementHandle::find_by_accessible_label(app, "Use global shortcuts").count(),
        0,
        "no switch that could not do anything"
    );
}

/// Wayland: off until the user turns them on (the desktop's dialog never pops up at start); with
/// no portal and no X server there is nothing left, and the section says so.
#[cfg(target_os = "linux")]
#[test]
fn on_wayland_they_wait_for_the_switch_and_a_missing_portal_is_said() {
    let (ui, dir) = page(
        "portal",
        Route::Portal {
            x11_fallback: false,
        },
    );
    let app = &ui.app;
    let store = app.global::<GlobalKeyStore>();
    assert_eq!(store.get_mode(), "portal");
    assert!(!store.get_enabled());
    control(app, "Use global shortcuts").invoke_accessible_default_action();
    settle();
    assert_eq!(dir.saved().enabled, Some(true));
    // No runtime in a test: the same as a desktop without the GlobalShortcuts portal.
    assert_eq!(store.get_mode(), "none");
    assert!(line(app, "Shortcut note").is_some());
}

fn press_key(app: &AppWindow, k: Key) {
    key(app, k, true);
    key(app, k, false);
    settle();
}
