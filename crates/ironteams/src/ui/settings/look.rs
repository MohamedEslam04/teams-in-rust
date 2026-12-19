//! The Look section and the trial (docs/designs/ui-presets-release2.md, PR U1a): a tile or a
//! change tries a look for 15 seconds. The trial is `Local.style_trial`, which `look_changed`
//! resolves into every window; it is never written, so closing the window without Keep leaves the
//! saved look for the next start. A one-second `slint::Timer` counts `look-trial-seconds` down
//! and puts the saved look back at 0; each new change starts the count again. Keep saves the
//! trial as the choice (`Local::save_styles`). Reset look (the palette, `--reset-look`) saves
//! Classic with no changes; the custom styles stay.
//!
//! Commands: look-pick (a style id), look-set (`key=value`, the share-line keys), look-keep,
//! look-revert, look-reset.

use super::*;
use crate::LookTile;
use appearance::share;
use appearance::styles::{self, StyleChanges, StyleChoice, StyleDef};
use slint::{Timer, TimerMode};

/// How long a look is tried before it goes back.
const TRIAL_SECONDS: i32 = 15;

/// The running count of a trial.
#[derive(Default)]
pub(super) struct Trial {
    timer: Timer,
    /// Seconds left; 0 when no look is being tried.
    left: i32,
}

/// The choice drawn without a trial: the saved one, or what `appearance.json` stands for before a
/// look was ever saved.
fn saved_choice(local: &Local) -> StyleChoice {
    local
        .styles
        .choice
        .clone()
        .unwrap_or_else(|| appearance::styles_file::from_legacy(local.appearance.message_style))
}

/// The choice drawn now: the trial, else the saved one.
fn current_choice(local: &Local) -> StyleChoice {
    local
        .style_trial
        .clone()
        .unwrap_or_else(|| saved_choice(local))
}

/// The changes that take `def` to `want`, one field at a time: a value equal to the style's own
/// is no change.
fn changes_between(def: &StyleDef, want: &StyleDef) -> StyleChanges {
    fn diff<T: PartialEq + Copy>(own: T, want: T) -> Option<T> {
        (own != want).then_some(want)
    }
    let (s, w) = (def.seeds, want.seeds);
    let (c, x) = (def.choices, want.choices);
    StyleChanges {
        shape: diff(s.shape, w.shape),
        spacing: diff(s.spacing, w.spacing),
        edges: diff(s.edges, w.edges),
        motion: diff(s.motion, w.motion),
        normalize: diff(def.normalize, want.normalize),
        app_bar: diff(c.app_bar, x.app_bar),
        message_box: diff(c.message_box, x.message_box),
        list_width: diff(c.list_width, x.list_width),
        header: diff(c.header, x.header),
        list_rows: diff(c.list_rows, x.list_rows),
        messages: diff(c.messages, x.messages),
    }
}

/// `def` with one share-line `key=value` on top, read by the share line's own reader so the keys
/// and values are the same everywhere. `None` for a bad pair, an unknown key or `th` (a theme is
/// not part of a look).
fn with_pair(def: &StyleDef, pair: &str) -> Option<StyleDef> {
    let (key, _) = pair.split_once('=')?;
    let parsed = share::parse_style(&format!("{}1:x:{pair}", share::STYLE_PREFIX)).ok()?;
    if !parsed.ignored.is_empty() || !parsed.fallbacks.is_empty() {
        return None;
    }
    let p = &parsed.def;
    let mut out = def.clone();
    match key.trim() {
        "sh" => out.seeds.shape = p.seeds.shape,
        "sp" => out.seeds.spacing = p.seeds.spacing,
        "ed" => out.seeds.edges = p.seeds.edges,
        "mo" => out.seeds.motion = p.seeds.motion,
        "nz" => out.normalize = p.normalize,
        "ab" => out.choices.app_bar = p.choices.app_bar,
        "mb" => out.choices.message_box = p.choices.message_box,
        "lw" => out.choices.list_width = p.choices.list_width,
        "hd" => out.choices.header = p.choices.header,
        "lr" => out.choices.list_rows = p.choices.list_rows,
        "ms" => out.choices.messages = p.choices.messages,
        _ => return None,
    }
    Some(out)
}

fn tile(def: &StyleDef, active: bool) -> LookTile {
    use appearance::styles::{AppBar, Edges, ListRows, MessageBox};
    LookTile {
        id: s(&def.id),
        name: s(&def.name),
        active,
        custom: def.id.starts_with("custom:"),
        shape: i32::from(def.seeds.shape),
        spacing: i32::from(def.seeds.spacing),
        lines: def.seeds.edges == Edges::Lines,
        bar: s(match def.choices.app_bar {
            AppBar::Side => "side",
            AppBar::Top => "top",
            AppBar::Icons => "icons",
        }),
        floating: def.choices.message_box == MessageBox::Floating,
        cards: def.choices.list_rows == ListRows::Cards,
    }
}

/// Fills the Look section: the tiles (Classic only until Customize lands), the name of the look
/// drawn and whether it has changes, and the seconds left of a trial.
pub(super) fn push_look(w: &AppWindow, c: &Ctl) {
    let g = w.global::<SettingsStore>();
    let choice = current_choice(&c.local);
    let (def, changes) = match styles::find(&c.local.styles.custom, &choice.id) {
        Some(def) => (def, choice.changes),
        None => (styles::classic(), StyleChanges::default()),
    };
    let classic = styles::classic();
    g.set_look_tiles(model(vec![tile(
        classic,
        def.id == classic.id && changes.is_empty(),
    )]));
    g.set_look_status(s(&def.name));
    g.set_look_changed(!changes.is_empty());
    g.set_look_trial_seconds(if c.local.style_trial.is_some() {
        c.trial.left
    } else {
        0
    });
}

/// Draws `choice` as a trial and starts the count again; a choice equal to the saved one ends the
/// trial instead (there is nothing to go back from).
fn try_look(w: &AppWindow, c: &mut Ctl, choice: StyleChoice) {
    if choice == saved_choice(&c.local) {
        end_trial(c);
    } else {
        c.local.style_trial = Some(choice);
        c.trial.left = TRIAL_SECONDS;
        let weak = w.as_weak();
        c.trial
            .timer
            .start(TimerMode::Repeated, Duration::from_secs(1), move || {
                let (Some(w), Some(shared)) = (weak.upgrade(), ctl()) else {
                    return;
                };
                let Ok(mut c) = shared.try_borrow_mut() else {
                    return;
                };
                tick(&w, &mut c);
            });
    }
    look_changed(w, c);
    push_look(w, c);
}

/// One second of a trial: at 0 the saved look comes back.
fn tick(w: &AppWindow, c: &mut Ctl) {
    if c.local.style_trial.is_none() {
        end_trial(c);
        push_look(w, c);
        return;
    }
    c.trial.left -= 1;
    if c.trial.left <= 0 {
        tracing::info!("settings: the look being tried went back after {TRIAL_SECONDS} s");
        end_trial(c);
        look_changed(w, c);
    }
    push_look(w, c);
}

fn end_trial(c: &mut Ctl) {
    c.local.style_trial = None;
    c.trial.left = 0;
    c.trial.timer.stop();
}

/// Handles the Look commands; false for any other name.
pub(super) fn command(shared: &Shared, w: &AppWindow, name: &str, arg: &str) -> bool {
    if !matches!(
        name,
        "look-pick" | "look-set" | "look-keep" | "look-revert" | "look-reset"
    ) {
        return false;
    }
    let mut c = shared.borrow_mut();
    let c = &mut *c;
    match name {
        "look-pick" => {
            if styles::find(&c.local.styles.custom, arg).is_some() {
                try_look(
                    w,
                    c,
                    StyleChoice {
                        id: arg.to_string(),
                        changes: StyleChanges::default(),
                    },
                );
            }
        }
        "look-set" => {
            let base = current_choice(&c.local);
            let def = styles::find(&c.local.styles.custom, &base.id)
                .unwrap_or(styles::classic())
                .clone();
            match with_pair(&base.changes.apply(&def), arg) {
                Some(want) => {
                    let changes = changes_between(&def, &want);
                    try_look(
                        w,
                        c,
                        StyleChoice {
                            id: def.id,
                            changes,
                        },
                    );
                }
                None => tracing::warn!(pair = arg, "settings: a look value was not understood"),
            }
        }
        "look-keep" => {
            let Some(trial) = c.local.style_trial.take() else {
                return true;
            };
            c.local.styles.choice = Some(trial);
            end_trial(c);
            let r = c.local.save_styles();
            look_changed(w, c);
            push_look(w, c);
            saved(w, r);
        }
        "look-revert" => {
            end_trial(c);
            look_changed(w, c);
            push_look(w, c);
        }
        _ => {
            // look-reset
            end_trial(c);
            c.local.styles.reset();
            let r = c.local.save_styles();
            look_changed(w, c);
            push_look(w, c);
            match r {
                Ok(()) => notice(w, "Look reset."),
                r => saved(w, r),
            }
        }
    }
    true
}
