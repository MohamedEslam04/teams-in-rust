//! The role catalogue: one row per field of the Slint `SizeTokens` struct
//! (`crates/ironteams/ui/tokens/types.slint`), in field order, with Classic's value and what the
//! resolver needs to change it (docs/designs/ui-presets-release2.md, Technical Plan, section 1).
//!
//! A new size role adds its row here in the same pull request as the field and its default in
//! `theme.slint` (`crates/ironteams/ui/README.md`, "Size roles").

/// What a role sizes; it decides which seed changes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RoleKind {
    /// A corner radius: the shape seed.
    Radius,
    /// A text size, unscaled (the Slint alias multiplies by the Text size setting).
    Text,
    /// A font weight.
    Weight,
    /// Padding: the spacing seed.
    Pad,
    /// Spacing between children: the spacing seed.
    Gap,
    /// A shadow's blur or offset: the edges seed, on a covered surface.
    Elev,
    /// A border width: the edges seed, on a covered surface.
    Line,
    /// A height or width.
    Size,
}

/// The largest a radius role may be: half its element's height.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cap {
    /// Half the value of this height role.
    Role(&'static str),
    /// Half the element's literal height, already halved.
    Px(u16),
}

/// A surface the edges seed covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Surface {
    Card,
    Bubble,
    Menu,
    Dialog,
    MessageBox,
    ListCard,
}

impl Surface {
    /// A floating surface keeps its shadow under `Edges::Lines`.
    pub fn floating(self) -> bool {
        matches!(self, Surface::Menu | Surface::Dialog)
    }
}

/// One size role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RoleSpec {
    /// The Slint field name (`radius-card`).
    pub name: &'static str,
    pub kind: RoleKind,
    /// Today's value: px, or the weight for a weight role.
    pub classic: i32,
    /// The value `normalize` gives a radius, pad or gap role: the nearest step of the clean
    /// scale, rounding half up. A shape (see [`RoleSpec::is_shape`]) keeps its value. Other kinds
    /// are not normalized and hold `classic`.
    pub slot: i32,
    /// Radius roles: half the element's height, `None` when the height follows the content (a
    /// card, a bubble), which is taller than the largest radius a seed can give.
    pub cap: Option<Cap>,
    /// Pad roles of a control whose height is its text and this pad on both sides: that text
    /// role, for the hit-target clamp.
    pub hit: Option<&'static str>,
    /// The covered surface the role belongs to, for the edges seed.
    pub surface: Option<Surface>,
}

/// The clean scale of radius roles.
pub const RADIUS_STEPS: [i32; 6] = [2, 4, 6, 8, 12, 16];
/// The clean scale of pad and gap roles.
pub const SPACE_STEPS: [i32; 8] = [2, 4, 6, 8, 12, 16, 20, 24];

/// The step of `steps` nearest to `v`; halfway between two steps takes the larger.
pub fn nearest_step(steps: &[i32], v: i32) -> i32 {
    steps
        .iter()
        .copied()
        .min_by_key(|&s| ((s - v).abs(), -s))
        .unwrap_or(v)
}

/// The row of the role with this Slint name.
pub fn index(name: &str) -> Option<usize> {
    ROLES.iter().position(|r| r.name == name)
}

impl RoleSpec {
    /// A radius already at its cap is a pill or a circle: a shape, which neither `normalize` nor
    /// the shape seed changes.
    pub fn is_shape(&self) -> bool {
        is_shape_in(ROLES, self)
    }
}

/// [`RoleSpec::is_shape`], reading a `Cap::Role` height from `roles`.
pub(crate) fn is_shape_in(roles: &[RoleSpec], r: &RoleSpec) -> bool {
    let classic = |name: &str| roles.iter().find(|x| x.name == name).map(|x| x.classic);
    r.kind == RoleKind::Radius
        && r.cap
            .is_some_and(|cap| cap_px(cap, classic) == Some(r.classic))
}

/// The px value of a cap, reading a height role through `height`.
pub(crate) fn cap_px(cap: Cap, height: impl Fn(&str) -> Option<i32>) -> Option<i32> {
    match cap {
        Cap::Px(n) => Some(i32::from(n)),
        Cap::Role(name) => height(name).map(|h| h / 2),
    }
}

const fn row(name: &'static str, kind: RoleKind, classic: i32, slot: i32) -> RoleSpec {
    RoleSpec {
        name,
        kind,
        classic,
        slot,
        cap: None,
        hit: None,
        surface: None,
    }
}

const fn text(name: &'static str, classic: i32) -> RoleSpec {
    row(name, RoleKind::Text, classic, classic)
}

const fn weight(name: &'static str, classic: i32) -> RoleSpec {
    row(name, RoleKind::Weight, classic, classic)
}

/// A radius role whose element is `cap` × 2 px high, or follows its content (`0`).
const fn radius(name: &'static str, classic: i32, slot: i32, cap: u16) -> RoleSpec {
    RoleSpec {
        cap: if cap == 0 { None } else { Some(Cap::Px(cap)) },
        ..row(name, RoleKind::Radius, classic, slot)
    }
}

const fn pad(name: &'static str, classic: i32, slot: i32) -> RoleSpec {
    row(name, RoleKind::Pad, classic, slot)
}

const fn gap(name: &'static str, classic: i32, slot: i32) -> RoleSpec {
    row(name, RoleKind::Gap, classic, slot)
}

const fn elev(name: &'static str, classic: i32, surface: Option<Surface>) -> RoleSpec {
    RoleSpec {
        surface,
        ..row(name, RoleKind::Elev, classic, classic)
    }
}

/// Every size role, in the field order of `SizeTokens`. A radius row's comment gives the height
/// its cap comes from (the smallest element that reads the role).
pub static ROLES: &[RoleSpec] = &[
    text("text-body", 13),
    text("text-small", 11),
    text("text-title", 20),
    text("text-heading", 15),
    text("text-check-mark-round", 11),
    text("text-check-mark", 12),
    text("text-check-label", 13),
    text("text-check-hint", 11),
    text("text-switch-label", 13),
    text("text-switch-hint", 11),
    text("text-pill", 12),
    text("text-badge", 11),
    text("text-badge-tag", 10),
    text("text-count-badge", 10),
    text("text-colour-caption", 11),
    text("text-dialog-title", 17),
    text("text-modal-title", 16),
    text("text-modal-error", 12),
    text("text-field-label", 12),
    text("text-field-error", 12),
    text("text-heading-section", 16),
    text("text-heading-title", 14),
    text("text-heading-caption", 12),
    text("text-heading-label", 11),
    text("text-link-pill", 12),
    text("text-link-row", 13),
    text("text-menu-trail", 12),
    text("text-menu-note", 11),
    text("text-menu-heading", 12),
    text("text-radio-row", 13),
    text("text-search-box", 13),
    text("text-section-header", 12),
    text("text-reaction-emoji", 13),
    text("text-reaction-count", 12),
    // 26 px: the smallest button (`solid`).
    radius("radius-button", 4, 4, 13),
    // 50 px: the call button.
    radius("radius-button-stacked", 6, 6, 25),
    // 16 px: the toolbar check box.
    radius("radius-check", 3, 4, 8),
    // 18 px: a circle.
    radius("radius-check-round", 9, 9, 9),
    // 36 px: the `row` switch (the `panel` switch follows its text).
    radius("radius-switch-row", 4, 4, 18),
    // 50 px: the `icon` switch.
    radius("radius-switch-row-icon", 6, 6, 25),
    // 12 px: a circle.
    radius("radius-switch-knob", 6, 6, 6),
    // 24 px.
    radius("radius-swatch", 4, 4, 12),
    // Follows its content.
    radius("radius-dialog", 8, 8, 0),
    // 30 px: the smallest field.
    radius("radius-field", 4, 4, 15),
    // 22 px × 0.82: the smallest file kind badge.
    radius("radius-kind-badge", 3, 4, 9),
    // Follows its text.
    radius("radius-link-pill", 4, 4, 0),
    // 34 px.
    radius("radius-link-row", 4, 4, 17),
    // 30 px: the smallest menu row.
    radius("radius-menu-item", 4, 4, 15),
    // Follows its content.
    radius("radius-menu", 6, 6, 0),
    // 32 px.
    radius("radius-radio-row", 4, 4, 16),
    // 16 px: a circle.
    radius("radius-radio", 8, 8, 8),
    // 8 px: a circle.
    radius("radius-radio-dot", 4, 4, 4),
    // 4 px: a pill.
    radius("radius-slider-rail", 2, 2, 2),
    // 14 px: a circle.
    radius("radius-slider-knob", 7, 7, 7),
    // 32 px.
    radius("radius-search-box", 4, 4, 16),
    // Follows its text.
    radius("radius-tooltip", 4, 4, 0),
    // 22 px: the smallest icon button.
    radius("radius-icon-button", 4, 4, 11),
    // 32 px.
    radius("radius-section-header", 4, 4, 16),
    // 24 px: a pill.
    radius("radius-reaction", 12, 12, 12),
    // 16 px: a pill.
    radius("radius-count-badge", 8, 8, 8),
    weight("weight-avatar-initials", 600),
    weight("weight-button-strong", 600),
    weight("weight-button", 400),
    weight("weight-check-mark", 700),
    weight("weight-badge-tag", 400),
    weight("weight-badge", 600),
    weight("weight-count-badge", 700),
    weight("weight-dialog-title", 700),
    weight("weight-kind-badge", 700),
    weight("weight-heading-caption", 600),
    weight("weight-heading", 700),
    weight("weight-menu-item-strong", 700),
    weight("weight-menu-item", 400),
    weight("weight-section-header", 600),
    weight("weight-reaction-count-mine", 700),
    weight("weight-reaction-count", 400),
    pad("pad-dialog", 16, 16),
    pad("pad-dialog-title-start", 18, 20),
    pad("pad-dialog-title-end", 10, 12),
    pad("pad-link-row", 8, 8),
    pad("pad-menu-item", 10, 12),
    pad("pad-menu-heading", 10, 12),
    pad("pad-menu", 6, 6),
    pad("pad-radio-row", 8, 8),
    pad("pad-search-box", 10, 12),
    pad("pad-section-header", 10, 12),
    pad("pad-reaction", 8, 8),
    gap("gap-colour-caption", 2, 2),
    gap("gap-colour-swatches", 12, 12),
    gap("gap-dialog-header", 10, 12),
    gap("gap-field", 4, 4),
    gap("gap-pill-icon", 6, 6),
    gap("gap-link-row", 8, 8),
    gap("gap-menu-trail", 8, 8),
    gap("gap-menu-item", 8, 8),
    gap("gap-radio-row", 10, 12),
    gap("gap-search-box", 8, 8),
    gap("gap-section-header", 6, 6),
    gap("gap-reaction", 4, 4),
    elev("elev-dialog", 16, Some(Surface::Dialog)),
    elev("elev-link-pill", 8, None),
    elev("elev-link-pill-y", 2, None),
    elev("elev-menu", 12, Some(Surface::Menu)),
    elev("elev-tooltip", 8, None),
    elev("elev-tooltip-y", 2, None),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn names_are_unique_and_match_their_kind() {
        let mut seen = HashSet::new();
        for r in ROLES {
            assert!(seen.insert(r.name), "{} twice", r.name);
            let prefix = match r.kind {
                RoleKind::Radius => "radius-",
                RoleKind::Text => "text-",
                RoleKind::Weight => "weight-",
                RoleKind::Pad => "pad-",
                RoleKind::Gap => "gap-",
                RoleKind::Elev => "elev-",
                RoleKind::Line => "line-",
                RoleKind::Size => "size-",
            };
            assert!(r.name.starts_with(prefix), "{}", r.name);
            assert_eq!(index(r.name).map(|i| ROLES[i].name), Some(r.name));
        }
        assert_eq!(index("radius-nope"), None);
    }

    #[test]
    fn nearest_step_rounds_half_up() {
        assert_eq!(nearest_step(&RADIUS_STEPS, 5), 6);
        assert_eq!(nearest_step(&RADIUS_STEPS, 3), 4);
        assert_eq!(nearest_step(&RADIUS_STEPS, 9), 8);
        assert_eq!(nearest_step(&RADIUS_STEPS, 10), 12);
        assert_eq!(nearest_step(&RADIUS_STEPS, 0), 2);
        assert_eq!(nearest_step(&RADIUS_STEPS, 40), 16);
        assert_eq!(nearest_step(&SPACE_STEPS, 18), 20);
        assert_eq!(nearest_step(&SPACE_STEPS, 10), 12);
        assert_eq!(nearest_step(&SPACE_STEPS, 7), 8);
    }

    /// The slot rule: the nearest clean step for radius, pad and gap roles (a shape keeps its
    /// value), Classic's value for the kinds `normalize` does not touch.
    #[test]
    fn every_slot_follows_the_slot_rule() {
        for r in ROLES {
            let want = match r.kind {
                RoleKind::Radius if r.is_shape() => r.classic,
                RoleKind::Radius => nearest_step(&RADIUS_STEPS, r.classic),
                RoleKind::Pad | RoleKind::Gap => nearest_step(&SPACE_STEPS, r.classic),
                _ => r.classic,
            };
            assert_eq!(r.slot, want, "{}", r.name);
        }
    }

    #[test]
    fn only_radius_roles_have_a_cap_and_only_pad_roles_a_hit_text() {
        for r in ROLES {
            if r.cap.is_some() {
                assert_eq!(r.kind, RoleKind::Radius, "{}", r.name);
            }
            if let Some(Cap::Role(h)) = r.cap {
                assert!(
                    index(h).is_some_and(|i| ROLES[i].kind == RoleKind::Size),
                    "{}",
                    r.name
                );
            }
            if let Some(Cap::Px(h)) = r.cap {
                assert!(r.classic <= i32::from(h), "{} over its cap", r.name);
            }
            if let Some(t) = r.hit {
                assert_eq!(r.kind, RoleKind::Pad, "{}", r.name);
                assert!(
                    index(t).is_some_and(|i| ROLES[i].kind == RoleKind::Text),
                    "{}",
                    r.name
                );
            }
            if r.surface.is_some() {
                assert!(
                    matches!(r.kind, RoleKind::Line | RoleKind::Elev),
                    "{}",
                    r.name
                );
            }
        }
    }

    #[test]
    fn pills_and_circles_are_shapes() {
        let shapes: Vec<&str> = ROLES
            .iter()
            .filter(|r| r.is_shape())
            .map(|r| r.name)
            .collect();
        assert_eq!(
            shapes,
            [
                "radius-check-round",
                "radius-switch-knob",
                "radius-radio",
                "radius-radio-dot",
                "radius-slider-rail",
                "radius-slider-knob",
                "radius-reaction",
                "radius-count-badge",
            ]
        );
    }

    #[test]
    fn only_menus_and_dialogs_float() {
        let floating: Vec<Surface> = [
            Surface::Card,
            Surface::Bubble,
            Surface::Menu,
            Surface::Dialog,
            Surface::MessageBox,
            Surface::ListCard,
        ]
        .into_iter()
        .filter(|s| s.floating())
        .collect();
        assert_eq!(floating, [Surface::Menu, Surface::Dialog]);
    }
}
