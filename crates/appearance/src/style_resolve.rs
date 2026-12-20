//! The style resolver (docs/designs/ui-presets-release2.md, Technical Plan, section 2): a style
//! and its changes in, one whole value per size role, the motion scale, the shell choices and the
//! layout flags out. Pure: no colour, no theme, no direction, no window size.

use crate::roles::{self, ROLES, RoleKind, RoleSpec, cap_px, is_shape_in};
use crate::styles::{
    AppBar, Choices, Edges, Header, ListRows, ListWidth, MessageBox, Messages, StyleChanges,
    StyleDef, classic,
};

/// One whole value per [`ROLES`] row, in `ROLES` order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sizes(pub Vec<i32>);

impl Sizes {
    /// The value of the role with this Slint name.
    pub fn px(&self, name: &str) -> Option<i32> {
        roles::index(name).and_then(|i| self.0.get(i).copied())
    }
}

/// Animation durations as a whole percentage of today's: 100 for Classic, 0 under reduce motion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MotionScale(pub u16);

/// Where the app bar sits. `Icons` is the side bar with `bar_icons`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarPlace {
    Side,
    Top,
}

/// The shell choices; Slint computes positions from them, the window size and the direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShellFrame {
    pub bar: BarPlace,
    pub bar_icons: bool,
    /// The chat list's width until the user drags it, and the drag limits, in px.
    pub list_default: i32,
    pub list_min: i32,
    pub list_max: i32,
}

/// Which existing colour token the lines of covered surfaces draw in. The resolver computes no
/// colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineColour {
    /// Today's `border`.
    Border,
    /// The theme's `fg-subtle`, at least 3:1 on every background a line sits on.
    FgSubtle,
}

/// The layout choices the organisms read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutFlags {
    pub composer_floating: bool,
    pub header_slim: bool,
    pub list_cards: bool,
    pub messages: Messages,
    pub line_colour: LineColour,
}

/// Why a value was clamped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClampRule {
    /// A control's text and pad were under 24 px high at the smallest Text size.
    HitTarget,
    /// A radius was over half its element's height.
    Cap,
    /// A changed text role was under 11 px.
    SmallestText,
}

/// One clamped role: its value before (`from`) and after (`to`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clamp {
    pub role: &'static str,
    pub rule: ClampRule,
    pub from: i32,
    pub to: i32,
}

/// What a style resolves to. Every value is whole, so equality is exact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedStyle {
    pub sizes: Sizes,
    pub motion: MotionScale,
    pub shell: ShellFrame,
    pub layout: LayoutFlags,
    /// Every clamp applied, in `ROLES` order.
    pub report: Vec<Clamp>,
}

/// Shape seed 0-4: radius × {0, 0.5, 1, 1.5, 2}, in percent. Classic is 2.
const SHAPE_PCT: [i32; 5] = [0, 50, 100, 150, 200];
/// Spacing seed 0-2: pad and gap × {0.75, 1, 1.25}, in percent. Classic is 1.
const SPACING_PCT: [i32; 3] = [75, 100, 125];
/// Motion seed 0-2: durations × {0.6, 1, 1.3}, in percent. Classic is 1.
const MOTION_PCT: [u16; 3] = [60, 100, 130];
/// No changed text role under this, in px.
const SMALLEST_TEXT: i32 = 11;
/// The smallest hit target, in px.
const HIT_MIN: i32 = 24;
/// The smallest Text size (`prefs::FONT_SCALE_MIN`, 0.75) as a fraction, for the hit clamp.
const SMALLEST_SCALE: (i32, i32) = (3, 4);
/// List width value: (default, min, max) in px (Technical Plan, section 4).
const LIST_WIDTHS: [(ListWidth, i32, i32, i32); 3] = [
    (ListWidth::Narrow, 260, 220, 360),
    (ListWidth::Medium, 320, 220, 600),
    (ListWidth::Wide, 400, 300, 600),
];

/// `v` × `pct` / 100, rounded half up to whole pixels (7.5 becomes 8).
fn scale(v: i32, pct: i32) -> i32 {
    (v * pct + 50) / 100
}

/// A seed's table entry; an out-of-range seed takes the last step.
fn step<T: Copy>(table: &[T], seed: u8) -> T {
    table[usize::from(seed).min(table.len() - 1)]
}

/// Resolves `def` with `changes` on top.
///
/// `font_scale` does not change the result: text roles stay unscaled (the Slint aliases
/// multiply by it) and the clamps measure at the smallest Text size, so a style draws the same
/// shape at every size.
pub fn resolve_style(
    def: &StyleDef,
    changes: &StyleChanges,
    font_scale: f32,
    high_contrast: bool,
    reduced_motion: bool,
) -> ResolvedStyle {
    let _ = font_scale;
    let style = changes.apply(def);
    let c = classic();
    // Classic for the high-contrast rule: the message style does not count, so a Classic user's
    // old Flat or Compact messages (a `messages` change) keep today's look (Goal 9).
    let choices_but_messages = Choices {
        messages: c.choices.messages,
        ..style.choices
    };
    let is_classic = style.seeds == c.seeds
        && style.normalize == c.normalize
        && choices_but_messages == c.choices;
    let mut seeds = style.seeds;
    // High contrast forces lines on every style but Classic, which stays as today.
    if high_contrast && !is_classic {
        seeds.edges = Edges::Lines;
    }

    let mut values = seed_values(
        ROLES,
        style.normalize,
        seeds.shape,
        seeds.spacing,
        seeds.edges,
    );
    let report = clamp(ROLES, &mut values);

    let choices = style.choices;
    let (_, list_default, list_min, list_max) = LIST_WIDTHS
        .into_iter()
        .find(|w| w.0 == choices.list_width)
        .unwrap_or(LIST_WIDTHS[1]);
    ResolvedStyle {
        sizes: Sizes(values),
        motion: MotionScale(if reduced_motion {
            0
        } else {
            step(&MOTION_PCT, seeds.motion)
        }),
        shell: ShellFrame {
            bar: match choices.app_bar {
                AppBar::Side | AppBar::Icons => BarPlace::Side,
                AppBar::Top => BarPlace::Top,
            },
            bar_icons: choices.app_bar == AppBar::Icons,
            list_default,
            list_min,
            list_max,
        },
        layout: LayoutFlags {
            composer_floating: choices.message_box == MessageBox::Floating,
            header_slim: choices.header == Header::Slim,
            list_cards: choices.list_rows == ListRows::Cards,
            messages: choices.messages,
            line_colour: match seeds.edges {
                Edges::Mixed => LineColour::Border,
                Edges::Lines => LineColour::FgSubtle,
            },
        },
        report,
    }
}

/// Steps 1-4: Classic's values, `normalize`, then the shape, spacing and edges seeds.
fn seed_values(
    roles: &[RoleSpec],
    normalize: bool,
    shape: u8,
    spacing: u8,
    edges: Edges,
) -> Vec<i32> {
    let (shape, spacing) = (step(&SHAPE_PCT, shape), step(&SPACING_PCT, spacing));
    roles
        .iter()
        .map(|r| {
            let mut v = r.classic;
            let shaped = r.kind == RoleKind::Radius && !is_shape_in(roles, r);
            if normalize && (shaped || matches!(r.kind, RoleKind::Pad | RoleKind::Gap)) {
                v = r.slot;
            }
            match r.kind {
                RoleKind::Radius if shaped => v = scale(v, shape),
                RoleKind::Pad | RoleKind::Gap => v = scale(v, spacing),
                _ => {}
            }
            // `Lines` draws a 1 px line on every covered surface; only floating ones keep a
            // shadow, so no surface loses both.
            if let (Edges::Lines, Some(surface)) = (edges, r.surface) {
                match r.kind {
                    RoleKind::Line => v = 1,
                    RoleKind::Elev if !surface.floating() => v = 0,
                    _ => {}
                }
            }
            v
        })
        .collect()
}

/// Step 5: the clamps, on roles whose value differs from Classic only, so Classic is never
/// clamped. Text first, so the hit clamp reads the final text size.
fn clamp(roles: &[RoleSpec], values: &mut [i32]) -> Vec<Clamp> {
    let mut report = Vec::new();
    for (i, r) in roles.iter().enumerate() {
        if r.kind == RoleKind::Text && values[i] != r.classic && values[i] < SMALLEST_TEXT {
            set(
                &mut report,
                roles,
                values,
                i,
                ClampRule::SmallestText,
                SMALLEST_TEXT,
            );
        }
    }
    for (i, r) in roles.iter().enumerate() {
        if values[i] == r.classic {
            continue;
        }
        // Text × 0.75 + 2 × pad >= 24, in quarters: 3 × text + 8 × pad >= 96.
        let (num, den) = SMALLEST_SCALE;
        if let Some(text) = r.hit.and_then(|t| value_of(roles, values, t))
            && 2 * den * values[i] < HIT_MIN * den - num * text
        {
            let need = HIT_MIN * den - num * text;
            let to = (need + 2 * den - 1) / (2 * den);
            set(&mut report, roles, values, i, ClampRule::HitTarget, to);
        }
        if let Some(cap) = r
            .cap
            .and_then(|cap| cap_px(cap, |name| value_of(roles, values, name)))
            && values[i] > cap
        {
            set(&mut report, roles, values, i, ClampRule::Cap, cap);
        }
    }
    report
}

/// The value of the role with this name in `values`.
fn value_of(roles: &[RoleSpec], values: &[i32], name: &str) -> Option<i32> {
    roles.iter().position(|r| r.name == name).map(|i| values[i])
}

/// Clamps role `i` to `to` and records it.
fn set(
    report: &mut Vec<Clamp>,
    roles: &[RoleSpec],
    values: &mut [i32],
    i: usize,
    rule: ClampRule,
    to: i32,
) {
    report.push(Clamp {
        role: roles[i].name,
        rule,
        from: values[i],
        to,
    });
    values[i] = to;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oklch::contrast;
    use crate::prefs::{FONT_SCALE_MAX, FONT_SCALE_MIN};
    use crate::resolve::ResolvedTheme;
    use crate::roles::Cap;
    use crate::styles::{CALM_ID, StyleChoice, builtins, find};
    use crate::themes::{self, theme_tokens};
    use crate::tokens::{Tokens, literal, to_rgb};

    const NO_CUSTOM: &[StyleDef] = &[];
    const SCALES: [f32; 2] = [FONT_SCALE_MIN, FONT_SCALE_MAX];

    fn none() -> StyleChanges {
        StyleChanges::default()
    }

    fn classic_sizes() -> Sizes {
        Sizes(ROLES.iter().map(|r| r.classic).collect())
    }

    fn calm() -> &'static StyleDef {
        find(NO_CUSTOM, CALM_ID).unwrap()
    }

    /// The limits every resolved value keeps: radius under its cap, no changed text under 11 px,
    /// hit targets of 24 px, nothing negative, and each clamp's `to` is the value drawn.
    fn assert_within_limits(got: &ResolvedStyle, what: &str) {
        let sizes = &got.sizes;
        assert_eq!(sizes.0.len(), ROLES.len(), "{what}");
        for (r, &v) in ROLES.iter().zip(&sizes.0) {
            assert!(v >= 0, "{what}: {} is {v}", r.name);
            if let Some(cap) = r.cap.and_then(|cap| cap_px(cap, |name| sizes.px(name))) {
                assert!(v <= cap, "{what}: {} is {v}, over {cap}", r.name);
            }
            if r.kind == RoleKind::Text && v != r.classic {
                assert!(v >= SMALLEST_TEXT, "{what}: {} is {v}", r.name);
            }
            if let Some(text) = r.hit.and_then(|t| sizes.px(t))
                && v != r.classic
            {
                assert!(3 * text + 8 * v >= 96, "{what}: {} is {v}", r.name);
            }
        }
        for c in &got.report {
            assert_eq!(sizes.px(c.role), Some(c.to), "{what}: {c:?}");
        }
    }

    #[test]
    fn the_hit_clamp_measures_at_the_smallest_text_size() {
        assert_eq!(
            SMALLEST_SCALE.0 as f32 / SMALLEST_SCALE.1 as f32,
            FONT_SCALE_MIN
        );
    }

    /// Classic with no changes is today's look at both ends of the Text size range, with high
    /// contrast and reduce motion each on and off (8 runs). The resolver takes no theme and no
    /// direction, so this covers every theme, English and Arabic.
    #[test]
    fn classic_resolves_to_todays_values() {
        for font_scale in SCALES {
            for high_contrast in [false, true] {
                for reduced_motion in [false, true] {
                    let got = resolve_style(
                        classic(),
                        &none(),
                        font_scale,
                        high_contrast,
                        reduced_motion,
                    );
                    let what = format!("{font_scale} {high_contrast} {reduced_motion}");
                    assert_eq!(got.sizes, classic_sizes(), "{what}");
                    assert!(got.report.is_empty(), "{what}");
                    assert_eq!(got.layout.line_colour, LineColour::Border, "{what}");
                    assert_eq!(
                        got.motion,
                        MotionScale(if reduced_motion { 0 } else { 100 }),
                        "{what}"
                    );
                    assert_eq!(
                        got.shell,
                        ShellFrame {
                            bar: BarPlace::Side,
                            bar_icons: false,
                            list_default: 320,
                            list_min: 220,
                            list_max: 600,
                        },
                        "{what}"
                    );
                    assert_eq!(
                        got.layout,
                        LayoutFlags {
                            composer_floating: false,
                            header_slim: false,
                            list_cards: false,
                            messages: Messages::Bubbles,
                            line_colour: LineColour::Border,
                        },
                        "{what}"
                    );
                }
            }
        }
    }

    /// Every seed combination with and without `normalize` (5 × 3 × 2 × 3 × 2 = 180), at the
    /// smallest and largest Text size, with high contrast on and off, stays within the limits.
    #[test]
    fn every_seed_combination_stays_within_the_limits() {
        let mut runs = 0;
        for shape in 0..=4 {
            for spacing in 0..=2 {
                for edges in [Edges::Mixed, Edges::Lines] {
                    for motion in 0..=2 {
                        for normalize in [false, true] {
                            let changes = StyleChanges {
                                shape: Some(shape),
                                spacing: Some(spacing),
                                edges: Some(edges),
                                motion: Some(motion),
                                normalize: Some(normalize),
                                ..none()
                            };
                            for font_scale in SCALES {
                                for high_contrast in [false, true] {
                                    let got = resolve_style(
                                        classic(),
                                        &changes,
                                        font_scale,
                                        high_contrast,
                                        false,
                                    );
                                    assert_within_limits(&got, &format!("{changes:?}"));
                                    runs += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(runs, 180 * 2 * 2);
    }

    #[test]
    fn calm_resolves_with_no_clamp() {
        for font_scale in SCALES {
            for high_contrast in [false, true] {
                let got = resolve_style(calm(), &none(), font_scale, high_contrast, false);
                assert!(got.report.is_empty(), "{:?}", got.report);
                assert_within_limits(&got, "calm");
                assert_eq!(got.layout.line_colour, LineColour::FgSubtle);
                assert!(got.layout.header_slim);
                assert_eq!(got.layout.messages, Messages::Flat);
                assert_eq!(got.motion, MotionScale(60));
            }
        }
    }

    #[test]
    fn seeds_follow_their_step_tables() {
        let at = |changes: StyleChanges, name: &str| {
            resolve_style(classic(), &changes, 1.0, false, false)
                .sizes
                .px(name)
                .unwrap()
        };
        // Shape: radius × {0, 0.5, 1, 1.5, 2}; 6 × 1.5 = 9.
        let shape = |s| StyleChanges {
            shape: Some(s),
            ..none()
        };
        assert_eq!(at(shape(0), "radius-menu"), 0);
        assert_eq!(at(shape(1), "radius-menu"), 3);
        assert_eq!(at(shape(3), "radius-menu"), 9);
        assert_eq!(at(shape(4), "radius-menu"), 12);
        // 3 × 0.5 = 1.5, rounded half up.
        assert_eq!(at(shape(1), "radius-check"), 2);
        // Pills and circles keep their shape.
        assert_eq!(at(shape(0), "radius-reaction"), 12);
        assert_eq!(at(shape(4), "radius-radio"), 8);
        // Spacing: pad and gap × {0.75, 1, 1.25}, half up: 10 × 0.75 = 7.5 becomes 8.
        let spacing = |s| StyleChanges {
            spacing: Some(s),
            ..none()
        };
        assert_eq!(at(spacing(0), "pad-menu-item"), 8);
        assert_eq!(at(spacing(2), "pad-menu-item"), 13);
        assert_eq!(at(spacing(2), "gap-reaction"), 5);
        // Text, weight and elev roles follow no seed.
        let all = StyleChanges {
            shape: Some(4),
            spacing: Some(2),
            normalize: Some(true),
            ..none()
        };
        assert_eq!(at(all, "text-body"), 13);
        assert_eq!(at(all, "weight-heading"), 700);
        assert_eq!(at(all, "elev-menu"), 12);
        // Normalize, then the seeds: 18 takes the 20 step, then × 1.25 = 25.
        assert_eq!(at(all, "pad-dialog-title-start"), 25);
        // A 3 px radius takes the 4 step, then × 2.
        assert_eq!(at(all, "radius-check"), 8);
        // Motion: {60, 100, 130}.
        let motion = |m| {
            resolve_style(
                classic(),
                &StyleChanges {
                    motion: Some(m),
                    ..none()
                },
                1.0,
                false,
                false,
            )
            .motion
        };
        assert_eq!(
            [motion(0), motion(1), motion(2)],
            [MotionScale(60), MotionScale(100), MotionScale(130)]
        );
    }

    #[test]
    fn out_of_range_seeds_take_the_last_step() {
        let changes = StyleChanges {
            shape: Some(9),
            spacing: Some(9),
            motion: Some(9),
            ..none()
        };
        let got = resolve_style(classic(), &changes, 1.0, false, false);
        assert_eq!(got.sizes.px("radius-menu"), Some(12));
        assert_eq!(got.sizes.px("pad-menu-item"), Some(13));
        assert_eq!(got.motion, MotionScale(130));
    }

    #[test]
    fn lines_keep_the_shadow_of_floating_surfaces_only() {
        let lines = StyleChanges {
            edges: Some(Edges::Lines),
            ..none()
        };
        let got = resolve_style(classic(), &lines, 1.0, false, false);
        // Menus and dialogs float: their shadow stays. Every covered surface draws a 1 px line:
        // the bubble gains one, the others have it already.
        let mut want = classic_sizes();
        want.0[roles::index("line-bubble").unwrap()] = 1;
        assert_eq!(got.sizes, want);
        assert_eq!(got.layout.line_colour, LineColour::FgSubtle);

        let table = [
            RoleSpec {
                name: "line-card",
                kind: RoleKind::Line,
                classic: 0,
                slot: 0,
                cap: None,
                hit: None,
                surface: Some(roles::Surface::Card),
            },
            RoleSpec {
                name: "elev-card",
                kind: RoleKind::Elev,
                classic: 4,
                slot: 4,
                cap: None,
                hit: None,
                surface: Some(roles::Surface::Card),
            },
            RoleSpec {
                name: "elev-menu",
                kind: RoleKind::Elev,
                classic: 12,
                slot: 12,
                cap: None,
                hit: None,
                surface: Some(roles::Surface::Menu),
            },
        ];
        assert_eq!(seed_values(&table, false, 2, 1, Edges::Lines), [1, 0, 12]);
        assert_eq!(seed_values(&table, false, 2, 1, Edges::Mixed), [0, 4, 12]);
    }

    #[test]
    fn clamps_raise_hit_targets_and_small_text_and_lower_radii() {
        let role = |name, kind, classic| RoleSpec {
            name,
            kind,
            classic,
            slot: classic,
            cap: None,
            hit: None,
            surface: None,
        };
        let table = [
            role("text-row", RoleKind::Text, 12),
            RoleSpec {
                hit: Some("text-row"),
                ..role("pad-row", RoleKind::Pad, 2)
            },
            role("size-row", RoleKind::Size, 20),
            RoleSpec {
                cap: Some(Cap::Role("size-row")),
                ..role("radius-row", RoleKind::Radius, 4)
            },
            RoleSpec {
                cap: Some(Cap::Px(6)),
                ..role("radius-chip", RoleKind::Radius, 8)
            },
        ];
        // Classic's values are never clamped, even past a limit (pad 2, radius 8 over 6).
        let mut values = vec![12, 2, 20, 4, 8];
        assert!(clamp(&table, &mut values).is_empty());
        assert_eq!(values, [12, 2, 20, 4, 8]);

        let mut values = vec![9, 5, 20, 14, 10];
        let report = clamp(&table, &mut values);
        // 11 × 0.75 + 2 × 7 = 22.25 < 24, 11 × 0.75 + 2 × 8 = 24.25: pad 8.
        assert_eq!(values, [11, 8, 20, 10, 6]);
        assert_eq!(
            report,
            [
                Clamp {
                    role: "text-row",
                    rule: ClampRule::SmallestText,
                    from: 9,
                    to: 11
                },
                Clamp {
                    role: "pad-row",
                    rule: ClampRule::HitTarget,
                    from: 5,
                    to: 8
                },
                Clamp {
                    role: "radius-row",
                    rule: ClampRule::Cap,
                    from: 14,
                    to: 10
                },
                Clamp {
                    role: "radius-chip",
                    rule: ClampRule::Cap,
                    from: 10,
                    to: 6
                },
            ]
        );
    }

    #[test]
    fn high_contrast_forces_lines_on_every_style_but_classic() {
        let classic_hc = resolve_style(classic(), &none(), 1.0, true, false);
        assert_eq!(
            classic_hc,
            resolve_style(classic(), &none(), 1.0, false, false)
        );

        let changed = StyleChanges {
            spacing: Some(2),
            ..none()
        };
        let mut styles: Vec<(StyleDef, StyleChanges)> = builtins()
            .iter()
            .filter(|d| d.id != classic().id)
            .map(|d| (d.clone(), none()))
            .collect();
        styles.push((classic().clone(), changed));
        for (def, changes) in &styles {
            let got = resolve_style(def, changes, 1.0, true, false);
            assert_eq!(got.layout.line_colour, LineColour::FgSubtle, "{}", def.id);
        }
        // A Classic changed in a layout choice other than the message style is not Classic either.
        let slim = StyleChanges {
            header: Some(Header::Slim),
            ..none()
        };
        let got = resolve_style(classic(), &slim, 1.0, true, false);
        assert_eq!(got.layout.line_colour, LineColour::FgSubtle);
    }

    /// A Classic user's old message style (Flat, or Dense lines, the old Compact) is stored as a
    /// `messages` change; under high contrast it still draws as today, so nothing changes on
    /// update (Goal 9).
    #[test]
    fn high_contrast_classic_ignores_the_message_style() {
        for &messages in Messages::ALL {
            let changes = StyleChanges {
                messages: Some(messages),
                ..none()
            };
            let got = resolve_style(classic(), &changes, 1.0, true, false);
            assert_eq!(got.layout.line_colour, LineColour::Border, "{messages:?}");
            assert_eq!(got.sizes, classic_sizes(), "{messages:?}");
            assert_eq!(got.layout.messages, messages);
            assert_eq!(
                got,
                resolve_style(classic(), &changes, 1.0, false, false),
                "{messages:?}"
            );
        }
        // The seeds and normalize still count with a message style.
        let flat_normalized = StyleChanges {
            messages: Some(Messages::Flat),
            normalize: Some(true),
            ..none()
        };
        let got = resolve_style(classic(), &flat_normalized, 1.0, true, false);
        assert_eq!(got.layout.line_colour, LineColour::FgSubtle);
    }

    #[test]
    fn reduce_motion_gives_zero_durations() {
        for def in builtins() {
            for motion in 0..=2 {
                let changes = StyleChanges {
                    motion: Some(motion),
                    ..none()
                };
                let got = resolve_style(def, &changes, 1.0, false, true);
                assert_eq!(got.motion, MotionScale(0), "{} {motion}", def.id);
            }
        }
    }

    #[test]
    fn the_choices_set_the_shell_and_layout() {
        let limits = |w| {
            let got = resolve_style(
                classic(),
                &StyleChanges {
                    list_width: Some(w),
                    ..none()
                },
                1.0,
                false,
                false,
            );
            (
                got.shell.list_default,
                got.shell.list_min,
                got.shell.list_max,
            )
        };
        assert_eq!(limits(ListWidth::Narrow), (260, 220, 360));
        assert_eq!(limits(ListWidth::Medium), (320, 220, 600));
        assert_eq!(limits(ListWidth::Wide), (400, 300, 600));

        let bar = |b| {
            let s = resolve_style(
                classic(),
                &StyleChanges {
                    app_bar: Some(b),
                    ..none()
                },
                1.0,
                false,
                false,
            )
            .shell;
            (s.bar, s.bar_icons)
        };
        assert_eq!(bar(AppBar::Side), (BarPlace::Side, false));
        assert_eq!(bar(AppBar::Top), (BarPlace::Top, false));
        assert_eq!(bar(AppBar::Icons), (BarPlace::Side, true));

        let changes = StyleChanges {
            message_box: Some(MessageBox::Floating),
            header: Some(Header::Slim),
            list_rows: Some(ListRows::Cards),
            messages: Some(Messages::DenseLines),
            ..none()
        };
        let got = resolve_style(classic(), &changes, 1.0, false, false);
        assert_eq!(
            got.layout,
            LayoutFlags {
                composer_floating: true,
                header_slim: true,
                list_cards: true,
                messages: Messages::DenseLines,
                line_colour: LineColour::Border,
            }
        );
        // Choices change no size role.
        assert_eq!(got.sizes, classic_sizes());
    }

    #[test]
    fn a_choice_resolves_like_its_style_with_the_changes() {
        let choice = StyleChoice {
            id: CALM_ID.to_owned(),
            changes: StyleChanges {
                spacing: Some(0),
                ..none()
            },
        };
        let def = find(NO_CUSTOM, &choice.id).unwrap();
        assert_eq!(
            resolve_style(def, &choice.changes, 1.0, false, false),
            resolve_style(&choice.changes.apply(def), &none(), 1.0, false, false)
        );
    }

    #[test]
    fn sizes_look_up_roles_by_name() {
        let sizes = classic_sizes();
        assert_eq!(sizes.px("text-body"), Some(13));
        assert_eq!(sizes.px("weight-button"), Some(400));
        assert_eq!(sizes.px("radius-nope"), None);
    }

    /// The backgrounds a line sits on, per region (`themes.rs`, the `fg-subtle` pairs).
    const CONTENT_BGS: [&str; 6] = [
        "bg",
        "surface",
        "selected",
        "panel",
        "bubble-mine",
        "bubble-other",
    ];
    const NAV_BGS: [&str; 3] = ["bg", "surface", "selected"];

    fn assert_lines_visible(content: &Tokens, nav: &Tokens, what: &str) {
        for (set, bgs) in [(content, &CONTENT_BGS[..]), (nav, &NAV_BGS[..])] {
            let line = to_rgb(set.get("fg-subtle").unwrap());
            for bg in bgs {
                let ratio = contrast(line, to_rgb(set.get(bg).unwrap()));
                assert!(ratio >= 3.0, "{what}: fg-subtle on {bg} is {ratio:.2}");
            }
        }
    }

    /// The lines `Lines` draws, in `fg-subtle`, are at least 3:1 on every background they sit
    /// on, for the 18 built-in themes and the two high-contrast palettes (which every region
    /// uses).
    #[test]
    fn lines_are_visible_on_every_built_in_theme() {
        assert_eq!(themes::builtins().len(), 18);
        for def in themes::builtins() {
            let (set, _) = theme_tokens(def, None);
            assert_lines_visible(&set.content, &set.nav, &def.id);
        }
        for kind in [ResolvedTheme::Dark, ResolvedTheme::Light] {
            let palette = literal(kind, true, None);
            assert_lines_visible(&palette, &palette, &format!("high contrast {kind:?}"));
        }
    }
}
