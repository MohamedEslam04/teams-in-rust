//! The size roles reach every window exactly (docs/designs/ui-presets-release2.md, Technical
//! Plan, section 1, and PR A5): the fields of `SizeTokens`, the rows of `appearance::roles::ROLES`
//! and the Rust conversion name the same roles, Classic's values are the window's defaults, and
//! `apply_look` carries each role to its own field.

use super::settings::{Home, window};
use super::*;
use crate::backend::settings::{Local, look};
use crate::ui::settings::{apply_look, size_tokens_read};
use crate::{LayoutFlags, Shell, Theme};
use appearance::roles::ROLES;
use std::collections::BTreeSet;

/// The field names of `SizeTokens` in `ui/tokens/types.slint`, in order.
fn slint_fields() -> Vec<String> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/ui/tokens/types.slint");
    let text = std::fs::read_to_string(path).expect("read types.slint");
    let start = text
        .find("export struct SizeTokens {")
        .expect("SizeTokens in types.slint");
    let body = &text[start..];
    let body = &body[body.find('{').unwrap() + 1..body.find('}').unwrap()];
    body.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("//"))
        .filter_map(|l| l.split_once(':').map(|(name, _)| name.trim().to_string()))
        .collect()
}

/// The names one list has and the other lacks.
fn missing(from: &[String], other: &[String]) -> Vec<String> {
    let other: BTreeSet<&String> = other.iter().collect();
    from.iter()
        .filter(|n| !other.contains(n))
        .cloned()
        .collect()
}

/// The window's `Theme.sizes`, by role name.
fn window_sizes(app: &AppWindow) -> Vec<(&'static str, i32)> {
    size_tokens_read(&app.global::<Theme>().get_sizes())
}

/// The look of a home with no preference files: Classic.
fn classic_look() -> crate::backend::settings::Look {
    let home = Home::new("style-roles");
    look(&Local::load(&home.config_dir()), None, None, 0)
}

#[test]
fn size_tokens_roles_and_the_conversion_name_the_same_roles() {
    let fields = slint_fields();
    assert!(fields.len() > 50, "SizeTokens read: {fields:?}");
    let roles: Vec<String> = ROLES.iter().map(|r| r.name.to_string()).collect();
    init_platform();
    let app = AppWindow::new().unwrap();
    let read: Vec<String> = window_sizes(&app)
        .iter()
        .map(|(n, _)| n.to_string())
        .collect();
    assert_eq!(
        missing(&fields, &roles),
        Vec::<String>::new(),
        "SizeTokens fields without a row in appearance::roles::ROLES"
    );
    assert_eq!(
        missing(&roles, &fields),
        Vec::<String>::new(),
        "ROLES rows without a SizeTokens field"
    );
    assert_eq!(
        missing(&fields, &read),
        Vec::<String>::new(),
        "SizeTokens fields without a line in size_tokens_read (src/ui/settings/push.rs)"
    );
    assert_eq!(
        missing(&read, &fields),
        Vec::<String>::new(),
        "size_tokens_read lines without a SizeTokens field"
    );
    assert_eq!(roles, fields, "ROLES is in the field order of SizeTokens");
    // Classic's values are the window's defaults (`theme.slint`).
    for ((name, value), r) in window_sizes(&app).into_iter().zip(ROLES) {
        assert_eq!(name, r.name);
        assert_eq!(
            value, r.classic,
            "{name}: theme.slint's default is not ROLES' classic"
        );
    }
}

#[test]
fn apply_look_carries_each_role_to_its_own_field() {
    init_platform();
    let app = AppWindow::new().unwrap();
    let classic = classic_look();
    let mut lk = classic.clone();
    for (i, role) in ROLES.iter().enumerate() {
        let sentinel = 900 + i as i32;
        lk.style.sizes.0 = classic.style.sizes.0.clone();
        lk.style.sizes.0[i] = sentinel;
        apply_look(&app.global::<Theme>(), &lk);
        for ((name, value), r) in window_sizes(&app).into_iter().zip(ROLES) {
            let want = if r.name == role.name {
                sentinel
            } else {
                r.classic
            };
            assert_eq!(value, want, "{name} after setting {} alone", role.name);
        }
    }
}

#[test]
fn classic_changes_nothing_in_the_window() {
    init_platform();
    let app = AppWindow::new().unwrap();
    let before = window_sizes(&app);
    let layout_before = app.global::<Theme>().get_layout();
    apply_look(&app.global::<Theme>(), &classic_look());
    assert_eq!(window_sizes(&app), before);
    assert_eq!(app.global::<Theme>().get_layout(), layout_before);
    assert_eq!(layout_before, LayoutFlags::default());
    // Settings applies the look at start, the shell's choices too: Classic's are Shell's defaults.
    let ui = window(Home::new("style-roles-shell"));
    assert_eq!(window_sizes(&ui.app), before);
    let sh = ui.app.global::<Shell>();
    assert!(!sh.get_bar_top());
    assert_eq!(
        (sh.get_list_default(), sh.get_list_min(), sh.get_list_max()),
        (320., 220., 600.)
    );
}
