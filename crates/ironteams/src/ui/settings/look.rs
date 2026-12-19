//! The Look section and the trial (docs/designs/ui-presets-release2.md, PR U1a): a tile or a
//! change tries a look for 15 seconds. The trial is `Local.style_trial`, which `look_changed`
//! resolves into every window; it is never written, so closing the window without Keep leaves the
//! saved look for the next start. A one-second `slint::Timer` counts `look-trial-seconds` down
//! and puts the saved look back at 0; each new change starts the count again. Keep saves the
//! trial as the choice (`Local::save_styles`). Reset look (the palette, `--reset-look`) saves
//! Classic with no changes; the custom styles stay.
//!
//!
//! The Customize sheet (PR U1b) shows the seeds as rows (`look-values`): Shape (corners, edges),
//! Space (spacing, list width, header: PR L3), Layout (message box, PR L2; chat list, PR L4), Text
//! (messages, PR L5) and More (motion, tidy sizes); the other layout rows come with their PRs. From
//! L5 the look owns the message style: Keep writes it back to `appearance.json`
//! (`Local::save_styles`) for older builds. Calm's tile offers its theme ("Use Moss too"), applied
//! only when asked, through the normal theme pick. A look with changes can be saved as a custom
//! look (unique name, at most 50); a custom look can be renamed and deleted.
//!
//! Commands: look-pick (a style id; over unsaved changes, another look asks once first), look-set
//! (`key=value`, the share-line keys), look-keep, look-revert, look-reset, look-save-as (a name),
//! look-rename (`id`, name), look-delete (an id), look-use-theme, look-sheet-close (closes the
//! sheet and, during a trial, reverts it).

use super::*;
use crate::{LookRow, LookStep, LookTile};
use appearance::share;
use appearance::styles::{self, StyleChanges, StyleChoice, StyleDef};
use appearance::styles_file::StyleError;
use slint::{Timer, TimerMode};

/// How long a look is tried before it goes back.
const TRIAL_SECONDS: i32 = 15;

/// The running count of a trial, and the look a pick over unsaved changes waits on.
#[derive(Default)]
pub(super) struct Trial {
    timer: Timer,
    /// Seconds left; 0 when no look is being tried.
    left: i32,
    /// The id of the look picked over unsaved changes: picking it again goes ahead.
    ask: String,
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

/// One step of a Customize row: (value, label, one-line description), in English; Slint
/// translates them (`SettingsStore.look-step`).
type Step = (&'static str, &'static str, &'static str);

const SHAPE_STEPS: &[Step] = &[
    ("0", "Square", "Square corners"),
    ("1", "Slight", "Slightly rounded corners"),
    ("2", "Classic", "Corners as today"),
    ("3", "Soft", "Softer, rounder corners"),
    ("4", "Round", "The roundest corners"),
];
const EDGE_STEPS: &[Step] = &[
    ("mixed", "Classic", "Lines and shadows as today"),
    ("lines", "Lines", "A thin line around every surface"),
];
const SPACING_STEPS: &[Step] = &[
    ("0", "Tight", "Less room around things"),
    ("1", "Classic", "Spacing as today"),
    ("2", "Roomy", "More room around things"),
];
const LIST_WIDTH_STEPS: &[Step] = &[
    ("narrow", "Narrow", "A narrower chat list"),
    ("medium", "Medium", "The chat list as wide as today"),
    ("wide", "Wide", "A wider chat list"),
];
const HEADER_STEPS: &[Step] = &[
    ("tall", "Tall", "The chat header as today"),
    ("slim", "Slim", "A shorter chat header"),
];
const MESSAGE_BOX_STEPS: &[Step] = &[
    ("bar", "Bar", "The message box as today"),
    (
        "float",
        "Floating",
        "The message box as a card with a shadow",
    ),
];
/// "Row lines" is drawn "Lines": its own key, so Arabic can word it for rows ("سطور"), not as the
/// Edges step ("خطوط").
const LIST_ROWS_STEPS: &[Step] = &[
    ("lines", "Row lines", "Chats in rows, as today"),
    ("cards", "Cards", "Each chat on a card of its own"),
];
const MOTION_STEPS: &[Step] = &[
    ("0", "Calmer", "Shorter animations"),
    ("1", "Classic", "Animations as today"),
    ("2", "Livelier", "Longer animations"),
];
const TIDY_STEPS: &[Step] = &[
    ("0", "Off", "Each size as it is today"),
    ("1", "On", "Every size on one even scale"),
];
const MESSAGE_STEPS: &[Step] = &[
    ("bubbles", "Bubbles", "Messages in bubbles, as today"),
    (
        "flat",
        "Flat",
        "Every message as a line with the photo and name",
    ),
    ("dense", "Dense lines", "Lines with less room between them"),
];

/// A Customize row: its share-line key, the group it opens ("" for a row inside a group), its
/// label, the value drawn, its steps and the sentence shown instead of them ("" for none).
fn row(key: &str, group: &str, label: &str, value: String, steps: &[Step], note: &str) -> LookRow {
    LookRow {
        key: s(key),
        group: s(group),
        label: s(label),
        value: s(value),
        steps: model(
            steps
                .iter()
                .map(|&(v, l, d)| LookStep {
                    v: s(v),
                    l: s(l),
                    d: s(d),
                })
                .collect(),
        ),
        note: s(note),
    }
}

/// The Customize rows of the style drawn. Under high contrast, Edges is a sentence (every look but
/// Classic is drawn with lines); under Reduce motion, so is Motion.
fn rows(def: &StyleDef, high_contrast: bool, reduced_motion: bool) -> Vec<LookRow> {
    let seeds = def.seeds;
    vec![
        row(
            "sh",
            "Shape",
            "Corners",
            seeds.shape.to_string(),
            SHAPE_STEPS,
            "",
        ),
        row(
            "ed",
            "",
            "Edges",
            seeds.edges.slug().to_string(),
            EDGE_STEPS,
            if high_contrast {
                "High contrast draws lines with every look except Classic"
            } else {
                ""
            },
        ),
        row(
            "sp",
            "Space",
            "Spacing",
            seeds.spacing.to_string(),
            SPACING_STEPS,
            "",
        ),
        row(
            "lw",
            "",
            "List width",
            def.choices.list_width.slug().to_string(),
            LIST_WIDTH_STEPS,
            "",
        ),
        row(
            "hd",
            "",
            "Header",
            def.choices.header.slug().to_string(),
            HEADER_STEPS,
            "",
        ),
        row(
            "mb",
            "Layout",
            "Message box",
            def.choices.message_box.slug().to_string(),
            MESSAGE_BOX_STEPS,
            "",
        ),
        row(
            "lr",
            "",
            "Chat list",
            def.choices.list_rows.slug().to_string(),
            LIST_ROWS_STEPS,
            "",
        ),
        row(
            "ms",
            "Text",
            "Messages",
            def.choices.messages.slug().to_string(),
            MESSAGE_STEPS,
            "",
        ),
        row(
            "mo",
            "More",
            "Motion",
            seeds.motion.to_string(),
            MOTION_STEPS,
            if reduced_motion {
                "Animations are off in Accessibility"
            } else {
                ""
            },
        ),
        row(
            "nz",
            "",
            "Tidy sizes",
            if def.normalize { "1" } else { "0" }.to_string(),
            TIDY_STEPS,
            "",
        ),
    ]
}

/// Fills the Look section and the Customize sheet: the tiles (the presets, then the custom
/// looks), the name of the look drawn and whether it has changes, the seconds left of a trial,
/// the rows, the theme the look suggests (when another is drawn) and a pick waiting on a yes.
pub(super) fn push_look(w: &AppWindow, c: &Ctl) {
    let g = w.global::<SettingsStore>();
    let choice = current_choice(&c.local);
    let (def, changes) = match styles::find(&c.local.styles.custom, &choice.id) {
        Some(def) => (def, choice.changes),
        None => (styles::classic(), StyleChanges::default()),
    };
    g.set_look_tiles(model(
        styles::builtins()
            .iter()
            .chain(&c.local.styles.custom)
            .map(|t| tile(t, t.id == def.id && changes.is_empty()))
            .collect(),
    ));
    g.set_look_status(s(&def.name));
    g.set_look_changed(!changes.is_empty());
    g.set_look_active_id(s(&def.id));
    g.set_look_custom(def.id.starts_with("custom:"));
    let (high_contrast, reduced_motion, theme) = match &c.last_look {
        Some(l) => (l.high_contrast, l.reduced_motion, l.theme_id.as_str()),
        None => (false, false, ""),
    };
    g.set_look_values(model(rows(
        &changes.apply(def),
        high_contrast,
        reduced_motion,
    )));
    let suggest = def
        .suggested_theme
        .as_deref()
        .filter(|id| *id != theme && appearance::themes::find(&c.local.themes, id).is_some());
    g.set_look_suggest_theme(s(suggest.unwrap_or_default()));
    g.set_look_pick_ask(s(&c.trial.ask));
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

/// The style drawn now with its changes on top, as one style (a deleted custom look is Classic).
fn drawn(local: &Local) -> (StyleChoice, StyleDef) {
    let choice = current_choice(local);
    let def = styles::find(&local.styles.custom, &choice.id)
        .unwrap_or(styles::classic())
        .clone();
    (choice, def)
}

/// The code of a refused name, as `SettingsStore.look-ask-error` shows it.
fn ask_error(w: &AppWindow, e: StyleError) {
    let g = w.global::<SettingsStore>();
    match e {
        StyleError::Name(n) => g.set_look_ask_error(s(n.code())),
        StyleError::Limit => g.set_look_ask_error(s("look-limit")),
        StyleError::Unknown => g.set_look_ask(s("")),
    }
}

/// Saves `choice` as the look drawn, with no trial, and closes the name dialog.
fn save_choice(w: &AppWindow, c: &mut Ctl, choice: StyleChoice) {
    c.local.styles.choice = Some(choice);
    end_trial(c);
    let r = c.local.save_styles();
    let g = w.global::<SettingsStore>();
    g.set_look_ask(s(""));
    g.set_look_ask_error(s(""));
    look_changed(w, c);
    push_look(w, c);
    saved(w, r);
}

/// Handles the Look commands; false for any other name.
pub(super) fn command(shared: &Shared, w: &AppWindow, name: &str, arg: &str) -> bool {
    if !matches!(
        name,
        "look-pick"
            | "look-set"
            | "look-keep"
            | "look-revert"
            | "look-reset"
            | "look-save-as"
            | "look-rename"
            | "look-delete"
            | "look-use-theme"
            | "look-sheet-close"
    ) {
        return false;
    }
    if name == "look-use-theme" {
        // The theme the look suggests, through the normal theme pick (never by itself).
        let theme = {
            let c = shared.borrow();
            let (_, def) = drawn(&c.local);
            def.suggested_theme
        };
        if let Some(id) = theme {
            super::command::command(shared, w, "theme-pick", &id);
        }
        return true;
    }
    let mut c = shared.borrow_mut();
    let c = &mut *c;
    // Any other step answers a pick that was waiting.
    if name != "look-pick" {
        c.trial.ask.clear();
    }
    match name {
        "look-pick" => {
            let current = current_choice(&c.local);
            // An unknown id (Cancel sends "") picks nothing and answers a waiting pick.
            if styles::find(&c.local.styles.custom, arg).is_none() {
                c.trial.ask.clear();
                push_look(w, c);
                return true;
            }
            // Another look over unsaved changes asks once: the same pick again goes ahead.
            if !current.changes.is_empty() && current.id != arg && c.trial.ask != arg {
                c.trial.ask = arg.to_string();
                push_look(w, c);
                return true;
            }
            c.trial.ask.clear();
            try_look(
                w,
                c,
                StyleChoice {
                    id: arg.to_string(),
                    changes: StyleChanges::default(),
                },
            );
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
        "look-sheet-close" => {
            w.global::<SettingsStore>().set_look_sheet_open(false);
            if c.local.style_trial.is_some() {
                end_trial(c);
                look_changed(w, c);
            }
            push_look(w, c);
        }
        "look-save-as" => {
            let (choice, def) = drawn(&c.local);
            match c.local.styles.add(arg, &choice.changes.apply(&def)) {
                Ok(id) => save_choice(
                    w,
                    c,
                    StyleChoice {
                        id,
                        changes: StyleChanges::default(),
                    },
                ),
                Err(e) => ask_error(w, e),
            }
        }
        "look-rename" => {
            let (id, wanted) = arg.split_once('\u{1f}').unwrap_or((arg, ""));
            match c.local.styles.rename(id, wanted) {
                Ok(_) => {
                    let r = c.local.save_styles();
                    let g = w.global::<SettingsStore>();
                    g.set_look_ask(s(""));
                    g.set_look_ask_error(s(""));
                    push_look(w, c);
                    saved(w, r);
                }
                Err(e) => ask_error(w, e),
            }
        }
        "look-delete" => {
            if c.local.styles.delete(arg) {
                // The look drawn was this one: Classic takes its place.
                let choice = if current_choice(&c.local).id == arg {
                    StyleChoice {
                        id: styles::CLASSIC_ID.to_string(),
                        changes: StyleChanges::default(),
                    }
                } else {
                    saved_choice(&c.local)
                };
                save_choice(w, c, choice);
            } else {
                w.global::<SettingsStore>().set_look_ask(s(""));
            }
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
