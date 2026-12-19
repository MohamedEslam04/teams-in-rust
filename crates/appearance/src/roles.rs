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

/// A width or height role.
const fn size(name: &'static str, classic: i32) -> RoleSpec {
    row(name, RoleKind::Size, classic, classic)
}

/// A border width role of a covered surface.
const fn line(name: &'static str, classic: i32, surface: Surface) -> RoleSpec {
    RoleSpec {
        surface: Some(surface),
        ..row(name, RoleKind::Line, classic, classic)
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
    text("text-nav-row", 13),
    text("text-nav-row-hint", 11),
    text("text-nav-header", 11),
    text("text-app-card-title", 14),
    text("text-app-card-developer", 11),
    text("text-app-card-blurb", 12),
    text("text-app-card-meta", 11),
    text("text-background-tile-name", 12),
    text("text-background-tile-tip", 12),
    text("text-file-card-kind", 10),
    text("text-attach-title", 13),
    text("text-attach-note", 11),
    text("text-loop-card-icon", 18),
    text("text-loop-card-action", 11),
    text("text-loop-card-browser", 11),
    text("text-meet-card-join", 13),
    text("text-card-fact-label", 13),
    text("text-card-input-label", 12),
    text("text-card-choice", 13),
    text("text-code-block", 13),
    text("text-code-copied", 12),
    text("text-day-cell", 12),
    text("text-time-option", 13),
    text("text-date-time-label", 12),
    text("text-date-time-value", 13),
    text("text-date-month", 13),
    text("text-date-weekday", 11),
    text("text-date-time-error", 12),
    text("text-delivery-tip", 11),
    text("text-dial-key", 18),
    text("text-dial-key-letters", 9),
    text("text-drop-zone", 15),
    text("text-emoji-cell", 20),
    text("text-empty-state-title", 15),
    text("text-empty-state-title-compact", 13),
    text("text-empty-state-help", 13),
    text("text-empty-state-help-compact", 12),
    text("text-page-empty-title", 15),
    text("text-page-empty-help", 13),
    text("text-gif-tab", 13),
    text("text-gif-search", 13),
    text("text-gif-status", 12),
    text("text-gif-cell-title", 10),
    text("text-gif-credit", 10),
    text("text-fixed-line-editor", 14),
    text("text-loop-header", 12),
    text("text-loop-bullet", 14),
    text("text-loop-add", 12),
    text("text-loop-note", 11),
    text("text-mention-input", 13),
    text("text-mention-name", 13),
    text("text-mention-detail", 11),
    text("text-mention-searching", 12),
    text("text-oof-notice-title", 12),
    text("text-oof-notice-note", 12),
    text("text-person-chip", 12),
    text("text-person-chip-remove", 14),
    text("text-person-name", 13),
    text("text-person-detail", 11),
    text("text-person-picker-label", 12),
    text("text-person-picker-input", 13),
    text("text-person-picker-note", 12),
    text("text-person-picker-error", 12),
    text("text-pinned-sender", 12),
    text("text-pinned-preview", 12),
    text("text-pinned-counter", 12),
    text("text-reaction-search", 13),
    text("text-reaction-cell", 20),
    text("text-reaction-empty", 12),
    text("text-save-format-title", 14),
    text("text-save-format-file", 12),
    text("text-seen-by-title", 14),
    text("text-seen-by-name", 13),
    text("text-select-bar", 13),
    text("text-select-bar-button", 13),
    text("text-snippet-name", 13),
    text("text-snippet-preview", 11),
    text("text-spell-empty", 13),
    text("text-choice-pill", 12),
    text("text-voice-clock", 11),
    text("text-voice-speed", 11),
    text("text-reply-bar-author", 11),
    text("text-reply-bar-preview", 12),
    text("text-composer-subject", 15),
    text("text-composer-input", 14),
    text("text-pending-chip-name", 12),
    text("text-pending-chip-detail", 11),
    text("text-importance-tag", 11),
    text("text-importance-remove", 10),
    text("text-dictation-status", 13),
    text("text-dictation-clock", 13),
    text("text-dictation-preview", 13),
    text("text-dictation-uncertain", 12),
    text("text-voice-recorder-status", 13),
    text("text-voice-recorder-clock", 13),
    text("text-voice-recorder-position", 12),
    text("text-apps-row-letter", 16),
    text("text-apps-row-title", 13),
    text("text-apps-row-detail", 11),
    text("text-apps-row-hint", 11),
    text("text-apps-title", 15),
    text("text-apps-status", 13),
    text("text-apps-label", 11),
    text("text-apps-heading", 14),
    text("text-apps-note", 12),
    text("text-apps-card-name", 12),
    text("text-format-button", 14),
    text("text-stepper-label", 13),
    text("text-stepper-value", 14),
    text("text-format-toggle", 13),
    text("text-format-preview-title", 11),
    text("text-format-popup-label", 11),
    text("text-format-insert", 13),
    text("text-format-link-input", 13),
    text("text-format-link-hint", 13),
    text("text-emoji-suggestion-glyph", 18),
    text("text-emoji-suggestion-name", 13),
    text("text-emoji-search", 13),
    text("text-emoji-tab", 16),
    text("text-emoji-recent", 11),
    text("text-emoji-skin-label", 11),
    text("text-emoji-skin", 16),
    text("text-composer-menu-title", 11),
    text("text-composer-menu-row", 13),
    text("text-send-option", 13),
    text("text-send-option-detail", 11),
    text("text-quick-chip", 12),
    text("text-unit-step", 12),
    text("text-schedule-title", 15),
    text("text-schedule-field", 13),
    text("text-schedule-error", 11),
    text("text-schedule-hint", 12),
    text("text-schedule-button", 13),
    text("text-schedule-month", 14),
    text("text-schedule-weekday", 11),
    text("text-schedule-day-number", 12),
    text("text-schedule-note", 11),
    text("text-schedule-banner", 12),
    text("text-scheduled-label", 11),
    text("text-scheduled-text", 14),
    text("text-remove-history", 13),
    text("text-find-input", 13),
    text("text-find-count", 12),
    text("text-header-tab", 14),
    text("text-rename-input", 15),
    text("text-people-count", 13),
    text("text-chat-column-title", 16),
    text("text-chat-column-title-closable", 17),
    text("text-jump-pill", 12),
    text("text-chat-unavailable", 14),
    text("text-history-pill", 12),
    text("text-history-pill-action", 12),
    text("text-chat-empty", 14),
    text("text-post-sender", 14),
    text("text-post-time", 12),
    text("text-post-edited", 12),
    text("text-image-overflow", 22),
    text("text-post-item", 14),
    text("text-day-line", 12),
    text("text-new-line", 12),
    text("text-system-line", 12),
    text("text-flat-time-tight", 9),
    text("text-flat-time", 10),
    text("text-bubble-sender", 12),
    text("text-bubble-time", 11),
    text("text-bubble-edited", 11),
    text("text-importance", 12),
    text("text-post-subject", 20),
    text("text-bubble-subject", 15),
    text("text-quote-time", 11),
    text("text-quote-author", 11),
    text("text-quote-text", 12),
    text("text-deleted", 13),
    text("text-undo", 13),
    text("text-translate-note", 12),
    text("text-translate-link", 12),
    text("text-failed-line", 12),
    text("text-failed-action", 12),
    text("text-reply-count", 12),
    text("text-quick-reaction", 16),
    text("text-receipt", 11),
    text("text-acked-by", 11),
    text("text-receipt-count", 11),
    text("text-posts-link", 12),
    text("text-announcement-chip", 12),
    text("text-announcement-headline", 13),
    text("text-divider", 12),
    text("text-post-reply-arrow", 14),
    text("text-post-reply", 13),
    text("text-thread-title", 16),
    text("text-thread-channel", 12),
    text("text-filter-row", 13),
    text("text-filter-chip", 12),
    text("text-filter-chip-arrow", 11),
    text("text-filter-chip-clear", 15),
    text("text-posts-empty", 13),
    text("text-reactor-name", 13),
    text("text-reaction-card-title", 12),
    text("text-toast-button", 13),
    text("text-fixed-toast-reaction", 16),
    text("text-toast-app", 12),
    text("text-toast-title", 14),
    text("text-toast-sender", 13),
    text("text-toast-body", 13),
    text("text-toast-reply-hint", 13),
    text("text-toast-menu", 13),
    text("text-settings-quick-reaction", 18),
    text("text-accounts-code", 24),
    text("text-preview-rail-label", 10),
    text("text-preview-rail-badge", 9),
    text("text-preview-avatar-initials", 9),
    text("text-preview-chat-name", 12),
    text("text-preview-chat-badge", 10),
    text("text-preview-search", 11),
    text("text-preview-list-title", 14),
    text("text-preview-chat-title", 13),
    text("text-preview-day", 10),
    text("text-preview-bubble", 12),
    text("text-preview-code", 11),
    text("text-preview-box-hint", 12),
    text("text-preview-send", 11),
    text("text-theme-editor-line", 11),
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
    // 34 px.
    radius("radius-nav-row", 4, 4, 17),
    // 20 px.
    radius("radius-nav-row-mark", 2, 2, 10),
    // 112 px.
    radius("radius-app-card", 8, 8, 56),
    // 54 px.
    radius("radius-background-tile", 6, 6, 27),
    // 54 px.
    radius("radius-background-tile-image", 5, 6, 27),
    // Follows its text.
    radius("radius-background-tile-tip", 4, 4, 0),
    // 56 px.
    radius("radius-file-card", 4, 4, 28),
    // 36 px.
    radius("radius-file-card-kind", 2, 2, 18),
    // Follows its content.
    radius("radius-file-card-menu", 6, 6, 0),
    // 48 px: the theme card.
    radius("radius-attach-card", 6, 6, 24),
    // 36 px.
    radius("radius-attach-card-icon", 6, 6, 18),
    // 24 px: the browser button.
    radius("radius-attach-card-button", 4, 4, 12),
    // 18 px.
    radius("radius-theme-swatch", 4, 4, 9),
    // Follows its content.
    radius("radius-card-view", 6, 6, 0),
    // Follows its content.
    radius("radius-code-block", 4, 4, 0),
    // 26 px.
    radius("radius-code-button", 4, 4, 13),
    // 30 px.
    radius("radius-time-option", 4, 4, 15),
    // 32 px.
    radius("radius-date-time-box", 4, 4, 16),
    // 244 px: the compact calendar.
    radius("radius-date-calendar", 6, 6, 122),
    // 188 px.
    radius("radius-date-times", 6, 6, 94),
    // 22 px.
    radius("radius-delivery-tip", 4, 4, 11),
    // 46 px.
    radius("radius-dial-key", 6, 6, 23),
    // 48 px.
    radius("radius-drop-zone-label", 6, 6, 24),
    // 36 px.
    radius("radius-emoji-cell", 4, 4, 18),
    // Its owner sets its height.
    radius("radius-gif-picker", 6, 6, 0),
    // 30 px.
    radius("radius-gif-tab", 4, 4, 15),
    // 32 px.
    radius("radius-gif-search", 4, 4, 16),
    // Its height follows the picker's width.
    radius("radius-gif-cell", 4, 4, 0),
    // 16 px.
    radius("radius-level-bar", 1, 2, 8),
    // Follows its picture.
    radius("radius-line-image-frame", 4, 4, 0),
    // 22 px.
    radius("radius-line-image-remove", 4, 4, 11),
    // Follows its content.
    radius("radius-loop-editor", 6, 6, 0),
    // 20 px.
    radius("radius-loop-header-icon", 4, 4, 10),
    // Follows its rows.
    radius("radius-mention-picker", 6, 6, 0),
    // 40 px.
    radius("radius-mention-row", 4, 4, 20),
    // Follows its rows.
    radius("radius-message-table", 4, 4, 0),
    // 26 px: a pill.
    radius("radius-person-chip", 13, 13, 13),
    // 18 px: a circle.
    radius("radius-person-chip-remove", 9, 9, 9),
    // 44 px.
    radius("radius-person-row", 4, 4, 22),
    // 32 px.
    radius("radius-person-picker-box", 4, 4, 16),
    // 36 px: the not-found line.
    radius("radius-person-picker-list", 6, 6, 18),
    // 300 px.
    radius("radius-reaction-picker", 6, 6, 150),
    // 32 px.
    radius("radius-reaction-search", 4, 4, 16),
    // 34 px.
    radius("radius-reaction-cell", 4, 4, 17),
    // 52 px: the list with no readers.
    radius("radius-seen-by", 6, 6, 26),
    // 32 px.
    radius("radius-select-bar-button", 4, 4, 16),
    // Follows its rows.
    radius("radius-snippet-picker", 6, 6, 0),
    // 40 px.
    radius("radius-snippet-row", 4, 4, 20),
    // Follows its rows.
    radius("radius-spell-menu", 6, 6, 0),
    // 28 px: a pill.
    radius("radius-choice-pill", 14, 14, 14),
    // 6 px: a circle.
    radius("radius-voice-unplayed", 3, 3, 3),
    // 22 px: a pill.
    radius("radius-voice-speed", 11, 11, 11),
    // 4 px: a pill.
    radius("radius-voice-progress", 2, 2, 2),
    // Follows its content.
    radius("radius-reply-bar", 4, 4, 0),
    // Follows its content.
    radius("radius-composer-box", 6, 6, 0),
    // 48 px.
    radius("radius-pending-chip", 6, 6, 24),
    // 36 px.
    radius("radius-pending-chip-preview", 4, 4, 18),
    // 22 px.
    radius("radius-pending-chip-remove", 4, 4, 11),
    // 24 px: a pill.
    radius("radius-importance-tag", 12, 12, 12),
    // 18 px: a circle.
    radius("radius-importance-remove", 9, 9, 9),
    // 10 px: a circle.
    radius("radius-dictation-dot", 5, 5, 5),
    // 6 px: a pill.
    radius("radius-dictation-level", 3, 3, 3),
    // Follows its content.
    radius("radius-dictation", 6, 6, 0),
    // 10 px: a circle.
    radius("radius-voice-recorder-dot", 5, 5, 5),
    // 36 px: a circle.
    radius("radius-voice-recorder-send", 18, 18, 18),
    // 48 px.
    radius("radius-voice-recorder", 6, 6, 24),
    // 46 px.
    radius("radius-apps-row", 4, 4, 23),
    // 40 px.
    radius("radius-apps-row-tile", 4, 4, 20),
    // Follows its content.
    radius("radius-apps-panel", 8, 8, 0),
    // 28 px.
    radius("radius-format-button", 4, 4, 14),
    // 26 px.
    radius("radius-format-swatch", 4, 4, 13),
    // 30 px.
    radius("radius-stepper-button", 4, 4, 15),
    // 32 px.
    radius("radius-format-toggle", 4, 4, 16),
    // Follows its content.
    radius("radius-format-preview", 4, 4, 0),
    // 86 px: the link popup.
    radius("radius-format-popup", 6, 6, 43),
    // 30 px.
    radius("radius-format-insert", 4, 4, 15),
    // 30 px.
    radius("radius-format-link-input", 4, 4, 15),
    // Follows its rows.
    radius("radius-emoji-suggestions", 6, 6, 0),
    // 32 px.
    radius("radius-emoji-suggestion", 4, 4, 16),
    // Follows its content.
    radius("radius-emoji-panel", 6, 6, 0),
    // 32 px.
    radius("radius-emoji-search", 4, 4, 16),
    // 32 px.
    radius("radius-emoji-tab", 4, 4, 16),
    // 32 px.
    radius("radius-emoji-skin", 4, 4, 16),
    // Follows its rows.
    radius("radius-composer-menu", 6, 6, 0),
    // 32 px.
    radius("radius-composer-menu-row", 4, 4, 16),
    // 32 px.
    radius("radius-send-option", 4, 4, 16),
    // 32 px.
    radius("radius-send-button", 4, 4, 16),
    // 18 px wide: half the width.
    radius("radius-send-options-button", 4, 4, 9),
    // 40 px: one row.
    radius("radius-send-menu", 6, 6, 20),
    // 30 px: a pill.
    radius("radius-quick-chip", 15, 15, 15),
    // 322 px.
    radius("radius-schedule-picker", 8, 8, 161),
    // 32 px.
    radius("radius-schedule-field", 4, 4, 16),
    // 30 px.
    radius("radius-schedule-button", 4, 4, 15),
    // 24 px: a circle.
    radius("radius-schedule-day-cell", 12, 12, 12),
    // Follows its content.
    radius("radius-scheduled-bubble", 6, 6, 0),
    // Follows its content.
    radius("radius-header-menu", 6, 6, 0),
    // 32 px.
    radius("radius-find-box", 4, 4, 16),
    // 44 px.
    radius("radius-header-tab", 4, 4, 22),
    // 2 px: a pill.
    radius("radius-header-tab-line", 1, 1, 1),
    // 48 px.
    radius("radius-header-tab-focus", 6, 6, 24),
    // 32 px.
    radius("radius-rename-box", 4, 4, 16),
    // 32 px.
    radius("radius-people-button", 4, 4, 16),
    // 32 px: a pill.
    radius("radius-jump-pill", 16, 16, 16),
    // 24 px: a pill.
    radius("radius-history-pill", 12, 12, 12),
    // Follows its content.
    radius("radius-image-cell", 4, 4, 0),
    // Follows its content.
    radius("radius-message-bubble", 6, 6, 0),
    // Follows its content.
    radius("radius-message-bubble-tight", 4, 4, 0),
    // Follows its content.
    radius("radius-quote", 4, 4, 0),
    // 32 px.
    radius("radius-message-actions", 4, 4, 16),
    // 32 px.
    radius("radius-quick-reaction", 4, 4, 16),
    // Follows its content.
    radius("radius-row-focus", 4, 4, 0),
    // 24 px.
    radius("radius-posts-link", 4, 4, 12),
    // 28 px: a pill.
    radius("radius-announcement-chip", 14, 14, 14),
    // 30 px.
    radius("radius-announcement-headline", 4, 4, 15),
    // 22 px: a pill.
    radius("radius-announcement-colour", 11, 11, 11),
    // Follows its content.
    radius("radius-post-card", 8, 8, 0),
    // 32 px.
    radius("radius-filter-row", 4, 4, 16),
    // 30 px: a pill.
    radius("radius-filter-chip", 15, 15, 15),
    // 22 px: a pill.
    radius("radius-filter-chip-clear", 11, 11, 11),
    // Follows its content.
    radius("radius-filter-menu", 6, 6, 0),
    // 28 px.
    radius("radius-reactor-row", 4, 4, 14),
    // Follows its content.
    radius("radius-reaction-card", 4, 4, 0),
    // 32 px.
    radius("radius-toast-button", 4, 4, 16),
    // 26 px: a pill.
    radius("radius-toast-header-button", 13, 13, 13),
    // 28 px.
    radius("radius-toast-reaction", 6, 6, 14),
    // Follows its content.
    radius("radius-toast", 8, 8, 0),
    // 40 px: a pill.
    radius("radius-toast-icon", 20, 20, 20),
    // 34 px.
    radius("radius-toast-reactions", 8, 8, 17),
    // 36 px.
    radius("radius-toast-reply", 6, 6, 18),
    // 36 px.
    radius("radius-toast-reply-send", 6, 6, 18),
    // 34 px.
    radius("radius-toast-menu", 6, 6, 17),
    // Follows its content.
    radius("radius-settings-card", 8, 8, 0),
    // 48 px: the smallest row, inside its ring inset.
    radius("radius-settings-row-ring", 6, 6, 24),
    // 28 px.
    radius("radius-zoom-button", 4, 4, 14),
    // 28 px.
    radius("radius-choice-radio", 4, 4, 14),
    // 28 px: the smallest host.
    radius("radius-settings-widget-ring", 4, 4, 14),
    // 36 px.
    radius("radius-settings-nav-item", 4, 4, 18),
    // 18 px.
    radius("radius-settings-nav-mark", 2, 2, 9),
    // 104 px.
    radius("radius-theme-tile", 6, 6, 52),
    // 12 px: a circle.
    radius("radius-theme-tile-dot", 6, 6, 6),
    // 18 px.
    radius("radius-theme-tile-bar", 6, 6, 9),
    // 110 px.
    radius("radius-theme-tile-ring", 9, 8, 55),
    // 30 px.
    radius("radius-settings-select-button", 4, 4, 15),
    // 30 px.
    radius("radius-settings-select-option", 4, 4, 15),
    // 22 px.
    radius("radius-preview-rail-mark", 2, 2, 11),
    // 15 px: a circle.
    radius("radius-preview-rail-badge", 8, 8, 8),
    // Follows its row.
    radius("radius-preview-chat-row", 4, 4, 0),
    // 22 px: a circle.
    radius("radius-preview-avatar", 11, 11, 11),
    // 9 px: a circle.
    radius("radius-preview-presence", 5, 5, 5),
    // 16 px: a circle.
    radius("radius-preview-chat-badge", 8, 8, 8),
    // Follows its content.
    radius("radius-theme-preview", 6, 6, 0),
    // Follows the preview.
    radius("radius-preview-search", 4, 4, 0),
    // Follows its text.
    radius("radius-preview-bubble", 6, 6, 0),
    // 18 px.
    radius("radius-preview-code", 3, 4, 9),
    // Follows the preview.
    radius("radius-preview-box", 6, 6, 0),
    // Follows the preview.
    radius("radius-preview-send", 4, 4, 0),
    // Follows its text.
    radius("radius-dry-run-row", 4, 4, 0),
    // 36 px.
    radius("radius-settings-quick-reaction", 4, 4, 18),
    // 32 px: a circle.
    radius("radius-accent-swatch", 16, 16, 16),
    // 8 px: a pill.
    radius("radius-test-meter", 4, 4, 4),
    // 8 px: a pill.
    radius("radius-settings-progress", 4, 4, 4),
    // Follows its text.
    radius("radius-report-json", 4, 4, 0),
    // 36 px.
    radius("radius-settings-notice", 6, 6, 18),
    // 32 px.
    radius("radius-status-menu-row", 4, 4, 16),
    // Follows its rows.
    radius("radius-fly-panel", 8, 8, 0),
    // 44 px.
    radius("radius-account-entry", 4, 4, 22),
    // 28 px.
    radius("radius-account-entry-icon", 4, 4, 14),
    // Follows its content.
    radius("radius-profile-menu", 8, 8, 0),
    // 48 px: a circle.
    radius("radius-profile-menu-photo", 24, 24, 24),
    // Follows its content.
    radius("radius-call-audio-menu", 6, 6, 0),
    // Follows its content.
    radius("radius-call-camera-menu", 6, 6, 0),
    // Follows its content.
    radius("radius-call-keypad", 6, 6, 0),
    // 44 px.
    radius("radius-sharing-banner", 6, 6, 22),
    // Follows its content.
    radius("radius-view-menu", 6, 6, 0),
    // Follows its content.
    radius("radius-leave-menu", 6, 6, 0),
    // Follows its content.
    radius("radius-leave-confirm", 6, 6, 0),
    // Follows its content.
    radius("radius-share-picker", 6, 6, 0),
    // Follows its content.
    radius("radius-share-menu", 6, 6, 0),
    // Follows its content.
    radius("radius-call-transfer", 6, 6, 0),
    // Follows its content.
    radius("radius-clip-recorder", 6, 6, 0),
    // 220 px.
    radius("radius-video-preview", 6, 6, 110),
    // Follows its content.
    radius("radius-engage-post", 6, 6, 0),
    // 48 px.
    radius("radius-engage-new-post", 6, 6, 24),
    // Follows its content.
    radius("radius-engage-error", 6, 6, 0),
    // Follows its content.
    radius("radius-storyline-card", 6, 6, 0),
    // Follows its content.
    radius("radius-storyline-compose", 6, 6, 0),
    // Follows its content.
    radius("radius-waiting-panel", 6, 6, 0),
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
    weight("weight-app-tile-letter", 700),
    weight("weight-nav-row-active", 700),
    weight("weight-nav-row", 400),
    weight("weight-nav-header", 700),
    weight("weight-app-card-title", 700),
    weight("weight-file-card-kind", 700),
    weight("weight-attach-title", 600),
    weight("weight-loop-card-icon", 800),
    weight("weight-meet-card-join", 600),
    weight("weight-card-banner", 700),
    weight("weight-card-fact-label", 700),
    weight("weight-date-month", 700),
    weight("weight-drop-zone", 600),
    weight("weight-empty-state-title", 700),
    weight("weight-page-empty-title", 600),
    weight("weight-gif-tab-active", 600),
    weight("weight-gif-tab", 400),
    weight("weight-loop-input-bold", 700),
    weight("weight-loop-input", 400),
    weight("weight-loop-header", 600),
    weight("weight-oof-notice-title", 600),
    weight("weight-pinned-sender", 600),
    weight("weight-save-format-title", 700),
    weight("weight-seen-by-title", 600),
    weight("weight-select-bar-button", 600),
    weight("weight-snippet-name", 600),
    weight("weight-voice-speed", 600),
    weight("weight-reply-bar-author", 600),
    weight("weight-composer-subject", 700),
    weight("weight-pending-chip-name", 600),
    weight("weight-importance-tag", 800),
    weight("weight-dictation-status", 600),
    weight("weight-apps-row-letter", 700),
    weight("weight-apps-title", 700),
    weight("weight-apps-label", 600),
    weight("weight-apps-heading", 600),
    weight("weight-format-button-bold", 800),
    weight("weight-format-button", 400),
    weight("weight-format-toggle", 600),
    weight("weight-format-preview-title", 600),
    weight("weight-format-popup-label", 600),
    weight("weight-emoji-recent", 600),
    weight("weight-schedule-title", 700),
    weight("weight-schedule-continue", 600),
    weight("weight-schedule-month", 700),
    weight("weight-header-tab-active", 600),
    weight("weight-header-tab", 400),
    weight("weight-chat-column-title", 700),
    weight("weight-jump-pill", 600),
    weight("weight-history-pill-action", 600),
    weight("weight-post-sender", 600),
    weight("weight-image-overflow", 600),
    weight("weight-new-line", 600),
    weight("weight-bubble-sender", 600),
    weight("weight-importance", 800),
    weight("weight-subject", 700),
    weight("weight-quote-author", 600),
    weight("weight-undo", 600),
    weight("weight-translate-link", 600),
    weight("weight-failed-action", 600),
    weight("weight-posts-link-bold", 700),
    weight("weight-posts-link", 400),
    weight("weight-post-reply", 600),
    weight("weight-thread-title", 700),
    weight("weight-filter-chip-active", 600),
    weight("weight-filter-chip", 400),
    weight("weight-toast-button", 600),
    weight("weight-toast-app", 600),
    weight("weight-toast-title", 700),
    weight("weight-settings-section-title", 600),
    weight("weight-settings-nav-item-active", 600),
    weight("weight-settings-nav-item", 400),
    weight("weight-theme-tile-name-checked", 600),
    weight("weight-theme-tile-name", 400),
    weight("weight-theme-colour-row-name", 600),
    weight("weight-preview-rail-badge", 700),
    weight("weight-preview-avatar-initials", 700),
    weight("weight-preview-chat-name-unread", 700),
    weight("weight-preview-chat-name", 400),
    weight("weight-preview-chat-badge", 700),
    weight("weight-preview-list-title", 700),
    weight("weight-preview-chat-title", 700),
    weight("weight-preview-link", 600),
    weight("weight-preview-mention", 700),
    weight("weight-preview-send", 700),
    weight("weight-theme-editor-heading", 600),
    weight("weight-accounts-org", 700),
    weight("weight-accounts-code", 700),
    weight("weight-accounts-added", 600),
    weight("weight-notify-type-group", 600),
    weight("weight-accent-swatch-glyph", 700),
    weight("weight-storage-row-bold", 600),
    weight("weight-storage-row", 400),
    weight("weight-speech-status", 600),
    weight("weight-report-status", 700),
    weight("weight-snippet-form-title", 600),
    weight("weight-settings-nav-title", 700),
    weight("weight-settings-page-title", 700),
    weight("weight-profile-menu-org", 700),
    weight("weight-profile-menu-name", 700),
    weight("weight-profile-menu-accounts", 700),
    weight("weight-account-entry-active", 700),
    weight("weight-account-entry", 400),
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
    pad("pad-nav-row-start", 14, 16),
    pad("pad-nav-row-end", 8, 8),
    pad("pad-app-card", 12, 12),
    pad("pad-file-card-menu", 4, 4),
    pad("pad-attach-card", 10, 12),
    pad("pad-card-row-side", 12, 12),
    pad("pad-card-banner-y", 14, 16),
    pad("pad-card-row-y", 5, 6),
    pad("pad-card-actions-top", 4, 4),
    pad("pad-code-block-start", 10, 12),
    pad("pad-code-block-y", 8, 8),
    pad("pad-code-block-end", 38, 24),
    pad("pad-empty-state-action", 4, 4),
    pad("pad-page-empty", 24, 24),
    pad("pad-page-empty-action", 6, 6),
    pad("pad-gif-picker", 10, 12),
    pad("pad-loop-editor", 10, 12),
    pad("pad-mention-row", 8, 8),
    pad("pad-message-table", 1, 2),
    pad("pad-message-cell-x", 10, 12),
    pad("pad-message-cell-y", 6, 6),
    pad("pad-oof-notice-x", 20, 20),
    pad("pad-oof-notice-y", 8, 8),
    pad("pad-pinned-start", 20, 20),
    pad("pad-pinned-end", 8, 8),
    pad("pad-reaction-picker", 8, 8),
    pad("pad-reaction-search", 8, 8),
    pad("pad-seen-by-header", 12, 12),
    pad("pad-seen-by-bottom", 8, 8),
    pad("pad-seen-by-row", 12, 12),
    pad("pad-select-bar", 20, 20),
    pad("pad-snippet-picker", 4, 4),
    pad("pad-snippet-row", 10, 12),
    pad("pad-spell-menu", 4, 4),
    pad("pad-reply-bar", 8, 8),
    pad("pad-composer-side", 20, 20),
    pad("pad-composer-bottom", 16, 16),
    pad("pad-composer-top", 6, 6),
    pad("pad-composer-subject", 14, 16),
    pad("pad-composer-extension", 8, 8),
    pad("pad-pending-chip", 6, 6),
    pad("pad-importance-start", 10, 12),
    pad("pad-importance-top", 6, 6),
    pad("pad-composer-toolbar-side", 8, 8),
    pad("pad-composer-toolbar-bottom", 6, 6),
    pad("pad-dictation", 8, 8),
    pad("pad-voice-recorder-side", 6, 6),
    pad("pad-apps-row-side", 12, 12),
    pad("pad-apps-row-tile", 6, 6),
    pad("pad-apps-panel", 12, 12),
    pad("pad-format-preview", 8, 8),
    pad("pad-format-bar-side", 8, 8),
    pad("pad-format-bar-top", 4, 4),
    pad("pad-format-colours", 8, 8),
    pad("pad-format-menu", 6, 6),
    pad("pad-format-form", 10, 12),
    pad("pad-emoji-suggestions", 4, 4),
    pad("pad-emoji-suggestion", 8, 8),
    pad("pad-emoji-panel", 10, 12),
    pad("pad-composer-menu", 8, 8),
    pad("pad-composer-menu-row", 8, 8),
    pad("pad-send-option-side", 10, 12),
    pad("pad-send-menu", 4, 4),
    pad("pad-schedule-picker", 14, 16),
    pad("pad-schedule-field", 10, 12),
    pad("pad-schedule-calendar", 14, 16),
    pad("pad-schedule-banner-side", 10, 12),
    pad("pad-schedule-banner-top", 6, 6),
    pad("pad-scheduled-list-side", 20, 20),
    pad("pad-scheduled-list-top", 4, 4),
    pad("pad-scheduled-bubble", 8, 8),
    pad("pad-scheduled-bubble-start", 12, 12),
    pad("pad-header-menu", 4, 4),
    pad("pad-find-bar-start", 20, 20),
    pad("pad-find-bar-end", 16, 16),
    pad("pad-header-tab", 8, 8),
    pad("pad-pane-header-start", 20, 20),
    pad("pad-pane-header-end", 16, 16),
    pad("pad-chat-column-start", 16, 16),
    pad("pad-chat-column-end", 16, 16),
    pad("pad-chat-column-end-closable", 12, 12),
    pad("pad-jump-bar-y", 6, 6),
    pad("pad-chat-unavailable-x", 24, 24),
    pad("pad-history-pill-x", 12, 12),
    pad("pad-chat-empty-x", 24, 24),
    pad("pad-post-heading-top", 14, 16),
    pad("pad-post-item-top", 4, 4),
    pad("pad-post-block-top", 8, 8),
    pad("pad-post-item-start", 6, 6),
    pad("pad-post-item-indent", 20, 20),
    pad("pad-message-row-select", 44, 24),
    pad("pad-message-row-post-x", 24, 24),
    pad("pad-message-row-x", 20, 20),
    pad("pad-message-row-head-tight", 6, 6),
    pad("pad-message-row-head", 10, 12),
    pad("pad-message-row-top", 2, 2),
    pad("pad-day-line-y", 6, 6),
    pad("pad-new-line-y", 4, 4),
    pad("pad-bubble-x-flat", 6, 6),
    pad("pad-bubble-x", 14, 16),
    pad("pad-bubble-top-flat", 2, 2),
    pad("pad-bubble-top", 8, 8),
    pad("pad-bubble-bottom-flat", 4, 4),
    pad("pad-bubble-bottom", 10, 12),
    pad("pad-quote", 8, 8),
    pad("pad-message-actions", 4, 4),
    pad("pad-announcement-bar-x", 20, 20),
    pad("pad-divider-top", 8, 8),
    pad("pad-divider-bottom", 6, 6),
    pad("pad-post-card-top", 8, 8),
    pad("pad-post-card-bottom", 6, 6),
    pad("pad-post-card-body-top", 14, 16),
    pad("pad-post-replies-x", 24, 24),
    pad("pad-post-replies-top", 12, 12),
    pad("pad-post-reply-start", 24, 24),
    pad("pad-post-reactions-start", 12, 12),
    pad("pad-thread-header-start", 16, 16),
    pad("pad-thread-header-end", 10, 12),
    pad("pad-thread-bottom", 8, 8),
    pad("pad-thread-divider-x", 16, 16),
    pad("pad-filter-row-x", 10, 12),
    pad("pad-posts-bar-x", 16, 16),
    pad("pad-filter-menu", 4, 4),
    pad("pad-order-menu", 4, 4),
    pad("pad-reactor-row-x", 8, 8),
    pad("pad-reaction-card", 4, 4),
    pad("pad-toast", 12, 12),
    pad("pad-toast-reactions", 3, 4),
    pad("pad-toast-reply-start", 12, 12),
    pad("pad-toast-reply-end", 4, 4),
    pad("pad-settings-page", 32, 24),
    pad("pad-settings-page-narrow", 16, 16),
    pad("pad-settings-row-x", 16, 16),
    pad("pad-settings-row-y", 12, 12),
    pad("pad-settings-nav", 12, 12),
    pad("pad-settings-card", 1, 2),
    pad("pad-settings-section-title", 2, 2),
    pad("pad-zoom-row-label", 12, 12),
    pad("pad-zoom-row-stepper", 6, 6),
    pad("pad-settings-choice-pill", 12, 12),
    pad("pad-page-note", 2, 2),
    pad("pad-accounts-group", 8, 8),
    pad("pad-settings-notice-x", 12, 12),
    pad("pad-settings-notice-y", 12, 12),
    pad("pad-settings-notice-edge", 16, 16),
    pad("pad-fly-panel", 4, 4),
    pad("pad-status-menu-row-start", 12, 12),
    pad("pad-status-menu-row-end", 10, 12),
    pad("pad-account-entry-start", 12, 12),
    pad("pad-account-entry-end", 6, 6),
    pad("pad-account-entry-y", 6, 6),
    pad("pad-profile-menu-top", 10, 12),
    pad("pad-profile-menu-bottom", 6, 6),
    pad("pad-profile-menu-x", 12, 12),
    pad("pad-profile-menu-card-top", 4, 4),
    pad("pad-profile-menu-card-bottom", 8, 8),
    pad("pad-profile-menu-editor-top", 4, 4),
    pad("pad-dialog-actions-top", 4, 4),
    pad("pad-preview-rail-top", 6, 6),
    pad("pad-preview-chat-list", 6, 6),
    pad("pad-preview-messages-compact", 4, 4),
    pad("pad-preview-messages", 8, 8),
    pad("pad-theme-editor-colours-end", 12, 12),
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
    gap("gap-nav-row", 8, 8),
    gap("gap-app-card", 12, 12),
    gap("gap-app-card-text", 2, 2),
    gap("gap-app-card-title", 6, 6),
    gap("gap-attach-card", 10, 12),
    gap("gap-card-fact", 12, 12),
    gap("gap-card-columns", 12, 12),
    gap("gap-card-column", 8, 8),
    gap("gap-card-actions", 8, 8),
    gap("gap-card-input", 4, 4),
    gap("gap-card-choices", 2, 2),
    gap("gap-card-choice", 8, 8),
    gap("gap-date-time-field", 4, 4),
    gap("gap-date-time-row", 6, 6),
    gap("gap-dial-keys", 8, 8),
    gap("gap-empty-state", 8, 8),
    gap("gap-empty-state-compact", 4, 4),
    gap("gap-page-empty", 8, 8),
    gap("gap-gif-picker", 8, 8),
    gap("gap-gif-tabs", 4, 4),
    gap("gap-level-meter", 3, 4),
    gap("gap-loop-editor", 6, 6),
    gap("gap-loop-header", 8, 8),
    gap("gap-loop-row", 6, 6),
    gap("gap-loop-chips", 6, 6),
    gap("gap-mention-row", 10, 12),
    gap("gap-oof-notice", 2, 2),
    gap("gap-person-picker", 4, 4),
    gap("gap-pinned", 8, 8),
    gap("gap-pinned-text", 6, 6),
    gap("gap-reaction-picker", 8, 8),
    gap("gap-reaction-search", 6, 6),
    gap("gap-reaction-grid", 2, 2),
    gap("gap-seen-by-row", 10, 12),
    gap("gap-select-bar", 10, 12),
    gap("gap-choice-pill-row", 6, 6),
    gap("gap-waveform", 2, 2),
    gap("gap-voice-transcript", 2, 2),
    gap("gap-voice-player", 4, 4),
    gap("gap-voice-player-row", 10, 12),
    gap("gap-voice-info", 2, 2),
    gap("gap-voice-clock", 6, 6),
    gap("gap-voice-switch", 4, 4),
    gap("gap-voice-status", 8, 8),
    gap("gap-reply-bar", 8, 8),
    gap("gap-pending-chip", 8, 8),
    gap("gap-composer-toolbar", 2, 2),
    gap("gap-dictation", 10, 12),
    gap("gap-dictation-text", 4, 4),
    gap("gap-dictation-status", 8, 8),
    gap("gap-voice-recorder", 8, 8),
    gap("gap-voice-recorder-status", 8, 8),
    gap("gap-voice-recorder-clock", 6, 6),
    gap("gap-voice-recorder-preview", 8, 8),
    gap("gap-apps-row", 10, 12),
    gap("gap-apps-panel", 8, 8),
    gap("gap-apps-head", 8, 8),
    gap("gap-apps-commands", 4, 4),
    gap("gap-apps-section", 8, 8),
    gap("gap-apps-actions", 8, 8),
    gap("gap-apps-cards", 2, 2),
    gap("gap-apps-card-row", 8, 8),
    gap("gap-stepper", 6, 6),
    gap("gap-format-preview", 4, 4),
    gap("gap-format-preview-parts", 6, 6),
    gap("gap-format-bar", 2, 2),
    gap("gap-format-colours", 6, 6),
    gap("gap-format-swatches", 4, 4),
    gap("gap-format-menu", 2, 2),
    gap("gap-format-list", 1, 2),
    gap("gap-format-form", 6, 6),
    gap("gap-format-form-row", 6, 6),
    gap("gap-emoji-suggestion", 10, 12),
    gap("gap-emoji-panel", 8, 8),
    gap("gap-emoji-tabs", 2, 2),
    gap("gap-emoji-skin", 2, 2),
    gap("gap-composer-menu", 2, 2),
    gap("gap-composer-menu-row", 8, 8),
    gap("gap-send-option", 8, 8),
    gap("gap-schedule-picker", 8, 8),
    gap("gap-schedule-row", 6, 6),
    gap("gap-schedule-field", 6, 6),
    gap("gap-schedule-messages", 2, 2),
    gap("gap-schedule-buttons", 8, 8),
    gap("gap-schedule-calendar", 6, 6),
    gap("gap-schedule-month-head", 4, 4),
    gap("gap-schedule-banner", 6, 6),
    gap("gap-scheduled-list", 6, 6),
    gap("gap-scheduled-bubble", 2, 2),
    gap("gap-scheduled-head", 6, 6),
    gap("gap-remove-history", 12, 12),
    gap("gap-remove-history-buttons", 8, 8),
    gap("gap-find-bar", 8, 8),
    gap("gap-pane-header", 12, 12),
    gap("gap-chat-column", 10, 12),
    gap("gap-jump-bar", 8, 8),
    gap("gap-chat-unavailable", 12, 12),
    gap("gap-history-pill", 8, 8),
    gap("gap-chat-empty", 12, 12),
    gap("gap-post-header", 10, 12),
    gap("gap-post-item", 8, 8),
    gap("gap-message-row-tight", 2, 2),
    gap("gap-message-row", 4, 4),
    gap("gap-day-line", 10, 12),
    gap("gap-new-line", 10, 12),
    gap("gap-message-line", 10, 12),
    gap("gap-bubble-post", 8, 8),
    gap("gap-bubble-tight", 2, 2),
    gap("gap-bubble-flat", 4, 4),
    gap("gap-bubble", 6, 6),
    gap("gap-bubble-header", 8, 8),
    gap("gap-quote", 2, 2),
    gap("gap-deleted-line", 8, 8),
    gap("gap-message-parts", 6, 6),
    gap("gap-translate-line", 6, 6),
    gap("gap-reaction-row", 4, 4),
    gap("gap-failed-line", 6, 6),
    gap("gap-reply-link", 6, 6),
    gap("gap-receipt", 4, 4),
    gap("gap-receipt-overlap", 4, 4),
    gap("gap-receipt-compact", 4, 4),
    gap("gap-announcement-bar", 10, 12),
    gap("gap-announcement-colours", 6, 6),
    gap("gap-divider", 10, 12),
    gap("gap-post-card", 6, 6),
    gap("gap-post-replies", 6, 6),
    gap("gap-post-reply", 8, 8),
    gap("gap-post-reactions", 4, 4),
    gap("gap-thread-header", 8, 8),
    gap("gap-thread-title", 2, 2),
    gap("gap-filter-row", 8, 8),
    gap("gap-posts-bar", 8, 8),
    gap("gap-posts-empty", 6, 6),
    gap("gap-reactor-row", 8, 8),
    gap("gap-toast", 10, 12),
    gap("gap-toast-header", 4, 4),
    gap("gap-toast-message", 10, 12),
    gap("gap-toast-text", 2, 2),
    gap("gap-toast-reactions", 2, 2),
    gap("gap-toast-actions", 8, 8),
    gap("gap-toast-reply", 6, 6),
    gap("gap-toasts-square", 1, 2),
    gap("gap-toasts", 8, 8),
    gap("gap-settings-section", 32, 24),
    gap("gap-settings-heading", 8, 8),
    gap("gap-settings-control", 24, 24),
    gap("gap-settings-section-title", 2, 2),
    gap("gap-settings-row-stack", 8, 8),
    gap("gap-settings-row-text", 2, 2),
    gap("gap-settings-row-control", 8, 8),
    gap("gap-settings-block", 8, 8),
    gap("gap-settings-page", 24, 24),
    gap("gap-zoom-row", 6, 6),
    gap("gap-settings-select", 4, 4),
    gap("gap-settings-select-list", 2, 2),
    gap("gap-settings-nav", 4, 4),
    gap("gap-settings-nav-header", 6, 6),
    gap("gap-quick-reactions", 4, 4),
    gap("gap-accounts-group", 2, 2),
    gap("gap-accounts-entry", 8, 8),
    gap("gap-accounts-add", 8, 8),
    gap("gap-accounts-added", 2, 2),
    gap("gap-accounts-actions", 8, 8),
    gap("gap-keyword-add", 8, 8),
    gap("gap-zone-picker", 8, 8),
    gap("gap-quiet-hours", 6, 6),
    gap("gap-quiet-hours-fields", 12, 12),
    gap("gap-sound-row", 8, 8),
    gap("gap-theme-actions", 8, 8),
    gap("gap-theme-buttons", 12, 12),
    gap("gap-theme-schedule", 12, 12),
    gap("gap-accent-swatches", 8, 8),
    gap("gap-text-size", 8, 8),
    gap("gap-test-meter", 12, 12),
    gap("gap-call-target-row", 8, 8),
    gap("gap-ringtone", 8, 8),
    gap("gap-storage-actions", 8, 8),
    gap("gap-speech-actions", 8, 8),
    gap("gap-report-entry", 8, 8),
    gap("gap-snippet-form", 6, 6),
    gap("gap-snippet-form-actions", 8, 8),
    gap("gap-status-menu-row", 10, 12),
    gap("gap-account-entry", 10, 12),
    gap("gap-profile-menu", 4, 4),
    gap("gap-profile-menu-org", 8, 8),
    gap("gap-profile-menu-card", 12, 12),
    gap("gap-profile-menu-name", 1, 2),
    gap("gap-profile-menu-link", 3, 4),
    gap("gap-profile-menu-oof", 2, 2),
    gap("gap-profile-menu-editor", 6, 6),
    gap("gap-profile-menu-editor-row", 6, 6),
    gap("gap-profile-menu-confirm", 6, 6),
    gap("gap-profile-menu-confirm-actions", 8, 8),
    gap("gap-profile-menu-custom", 4, 4),
    gap("gap-confirm-dialog", 8, 8),
    gap("gap-dialog-actions", 8, 8),
    gap("gap-preview-chat-list", 2, 2),
    gap("gap-preview-messages-compact", 4, 4),
    gap("gap-preview-messages", 6, 6),
    gap("gap-theme-colour-row", 4, 4),
    gap("gap-theme-colour-row-swatches", 12, 12),
    gap("gap-theme-editor-preview", 6, 6),
    gap("gap-theme-editor-colours", 12, 12),
    gap("gap-theme-editor-rows", 12, 12),
    gap("gap-theme-editor-adjusted", 8, 8),
    elev("elev-dialog", 16, Some(Surface::Dialog)),
    elev("elev-link-pill", 8, None),
    elev("elev-link-pill-y", 2, None),
    elev("elev-menu", 12, Some(Surface::Menu)),
    elev("elev-tooltip", 8, None),
    elev("elev-tooltip-y", 2, None),
    elev("elev-file-card-menu", 8, Some(Surface::Menu)),
    elev("elev-reaction-picker", 12, Some(Surface::Menu)),
    elev("elev-seen-by", 12, Some(Surface::Menu)),
    elev("elev-spell-menu", 8, Some(Surface::Menu)),
    elev("elev-apps-panel", 16, Some(Surface::Dialog)),
    elev("elev-thread-panel", 18, None),
    elev("elev-reaction-card", 12, None),
    elev("elev-toast", 24, None),
    elev("elev-toast-reactions", 8, None),
    elev("elev-toast-menu", 12, Some(Surface::Menu)),
    elev("elev-fly-panel", 8, Some(Surface::Menu)),
    elev("elev-profile-menu", 8, Some(Surface::Menu)),
    pad("pad-app-rail-top", 8, 8),
    // 52 px.
    radius("radius-rail-item", 6, 6, 26),
    // 32 px.
    radius("radius-rail-mark", 2, 2, 16),
    gap("gap-rail-item", 2, 2),
    text("text-rail-label", 11),
    // 16 px: a pill.
    radius("radius-rail-badge", 8, 8, 8),
    text("text-rail-badge", 10),
    weight("weight-rail-badge", 700),
    gap("gap-form-field", 4, 4),
    text("text-form-field-label", 12),
    gap("gap-form-field-row", 6, 6),
    gap("gap-form-field-date", 8, 8),
    gap("gap-rail-apps", 4, 4),
    // 48 px.
    radius("radius-flyout-row", 4, 4, 24),
    pad("pad-flyout-row", 8, 8),
    gap("gap-flyout-row", 10, 12),
    text("text-flyout-row-name", 13),
    text("text-flyout-row-detail", 11),
    // 28 px.
    radius("radius-flyout-pin", 4, 4, 14),
    // Follows its content.
    radius("radius-apps-flyout", 8, 8, 0),
    elev("elev-apps-flyout", 16, Some(Surface::Menu)),
    pad("pad-apps-flyout", 12, 12),
    gap("gap-apps-flyout", 8, 8),
    gap("gap-apps-flyout-head", 8, 8),
    text("text-apps-flyout-title", 16),
    weight("weight-apps-flyout-title", 700),
    text("text-apps-flyout-note", 13),
    pad("pad-apps-form", 20, 20),
    gap("gap-apps-form", 12, 12),
    text("text-apps-form-title", 16),
    weight("weight-apps-form-title", 700),
    text("text-apps-form-body", 13),
    gap("gap-apps-form-choices", 2, 2),
    // 34 px.
    radius("radius-apps-form-choice", 4, 4, 17),
    text("text-apps-form-choice", 13),
    text("text-apps-form-error", 12),
    gap("gap-apps-form-buttons", 8, 8),
    // 28 px: a pill.
    radius("radius-update-chip", 14, 14, 14),
    gap("gap-update-chip", 6, 6),
    text("text-update-chip", 12),
    weight("weight-update-chip", 600),
    text("text-update-chip-tip", 12),
    pad("pad-app-top-bar", 16, 16),
    gap("gap-app-top-bar", 12, 12),
    gap("gap-app-top-bar-title", 8, 8),
    text("text-app-top-bar-title", 15),
    weight("weight-app-top-bar-title", 600),
    text("text-app-top-bar-status", 12),
    // 10 px: a circle.
    radius("radius-others-dot", 5, 5, 5),
    // 28 px.
    radius("radius-nav-button", 4, 4, 14),
    // 32 px.
    radius("radius-top-search", 4, 4, 16),
    pad("pad-top-search", 10, 12),
    gap("gap-top-search", 8, 8),
    text("text-top-search-input", 13),
    // 20 px.
    radius("radius-top-search-clear", 4, 4, 10),
    text("text-top-search-hint", 13),
    pad("pad-drop-section", 12, 12),
    text("text-drop-section", 11),
    weight("weight-drop-section", 700),
    // 36 px: the shortest row.
    radius("radius-drop-row", 4, 4, 18),
    pad("pad-drop-row", 12, 12),
    gap("gap-drop-row", 10, 12),
    gap("gap-drop-row-text", 2, 2),
    gap("gap-drop-row-title", 6, 6),
    text("text-drop-row-title", 13),
    weight("weight-drop-row-title", 600),
    text("text-drop-row-subtitle", 12),
    text("text-drop-row-time", 11),
    // 44 px: the empty card.
    radius("radius-search-dropdown", 8, 8, 22),
    elev("elev-search-dropdown", 8, Some(Surface::Menu)),
    text("text-search-dropdown-empty", 12),
    pad("pad-search-dropdown", 4, 4),
    // 30 px.
    radius("radius-more-button", 4, 4, 15),
    // Follows its content.
    radius("radius-more-menu", 8, 8, 0),
    elev("elev-more-menu", 8, Some(Surface::Menu)),
    pad("pad-more-menu", 6, 6),
    gap("gap-more-menu", 2, 2),
    // 34 px.
    radius("radius-channel-line", 4, 4, 17),
    // 12 px: the shortest bar.
    radius("radius-list-mark", 2, 2, 6),
    pad("pad-channel-line-start", 50, 24),
    pad("pad-channel-line-end", 32, 24),
    gap("gap-channel-line", 6, 6),
    text("text-channel-line", 13),
    weight("weight-channel-line-unread", 700),
    weight("weight-channel-line", 400),
    // 30 px.
    radius("radius-hidden-row", 4, 4, 15),
    pad("pad-hidden-row", 8, 8),
    gap("gap-hidden-row", 8, 8),
    text("text-hidden-row", 13),
    // 28 px.
    radius("radius-more-row", 4, 4, 14),
    text("text-more-row", 12),
    pad("pad-popup-menu", 4, 4),
    pad("pad-filter-empty-top", 28, 24),
    pad("pad-filter-empty-bottom", 16, 16),
    pad("pad-filter-empty-side", 16, 16),
    gap("gap-filter-empty", 12, 12),
    text("text-filter-empty", 13),
    // 32 px: the compact row.
    radius("radius-chat-row", 4, 4, 16),
    pad("pad-chat-row-start", 12, 12),
    pad("pad-chat-row-end-hover", 62, 24),
    pad("pad-chat-row-end", 10, 12),
    gap("gap-chat-row-compact", 8, 8),
    gap("gap-chat-row", 10, 12),
    // 10 px: a small square that keeps its corner (a larger radius would not fit).
    radius("radius-channel-badge-compact", 3, 3, 3),
    // 13 px: a small square that keeps its corner.
    radius("radius-channel-badge", 4, 4, 4),
    gap("gap-chat-row-text", 2, 2),
    gap("gap-chat-row-title", 6, 6),
    text("text-chat-row-title", 14),
    weight("weight-chat-row-title-unread", 700),
    weight("weight-chat-row-title", 400),
    text("text-chat-row-mention", 13),
    weight("weight-chat-row-mention", 700),
    text("text-chat-row-time", 11),
    text("text-chat-row-muted", 11),
    gap("gap-chat-row-preview", 4, 4),
    text("text-chat-row-draft", 12),
    weight("weight-chat-row-preview-unread", 600),
    weight("weight-chat-row-preview", 400),
    text("text-chat-row-preview", 12),
    // 8 px: a circle.
    radius("radius-chat-row-unread-dot", 4, 4, 4),
    // 56 px.
    radius("radius-new-message-row", 4, 4, 28),
    pad("pad-new-message-row-start", 12, 12),
    pad("pad-new-message-row-end", 10, 12),
    gap("gap-new-message-row", 10, 12),
    // 32 px: a circle.
    radius("radius-new-message-avatar", 16, 16, 16),
    text("text-new-message-row", 14),
    // Follows its content.
    radius("radius-away-card", 6, 6, 0),
    pad("pad-away-card", 10, 12),
    gap("gap-away-card", 6, 6),
    gap("gap-away-card-head", 6, 6),
    text("text-away-card-title", 12),
    weight("weight-away-card-title", 700),
    text("text-away-card-summary", 12),
    pad("pad-sidebar-header-start", 16, 16),
    pad("pad-sidebar-header-end", 12, 12),
    text("text-sidebar-title", 20),
    weight("weight-sidebar-title", 700),
    pad("pad-sidebar-tools-side", 12, 12),
    pad("pad-sidebar-tools-bottom", 8, 8),
    gap("gap-sidebar-tools", 6, 6),
    pad("pad-sidebar-away", 8, 8),
    pad("pad-chat-list", 6, 6),
    gap("gap-chat-list", 1, 2),
    text("text-chat-list-empty", 13),
    pad("pad-team-list", 6, 6),
    gap("gap-team-list", 2, 2),
    // 44 px.
    radius("radius-team-row", 4, 4, 22),
    pad("pad-team-row", 8, 8),
    gap("gap-team-row", 10, 12),
    text("text-team-row", 14),
    weight("weight-team-row", 600),
    pad("pad-sidebar-section", 10, 12),
    text("text-sidebar-section", 11),
    // 32 px.
    radius("radius-menu-back-row", 4, 4, 16),
    pad("pad-menu-back-row", 10, 12),
    gap("gap-menu-back-row", 8, 8),
    text("text-menu-back-row", 13),
    pad("pad-sort-choices", 10, 12),
    text("text-sort-choices", 11),
    // 32 px.
    radius("radius-section-head", 4, 4, 16),
    pad("pad-section-head", 10, 12),
    gap("gap-section-head", 6, 6),
    text("text-section-head", 12),
    weight("weight-section-head", 600),
    // 8 px: a circle.
    radius("radius-section-head-dot", 4, 4, 4),
    gap("gap-section-dialog", 12, 12),
    gap("gap-section-dialog-buttons", 8, 8),
    gap("gap-leave-channel", 12, 12),
    text("text-leave-channel", 13),
    gap("gap-leave-channel-buttons", 8, 8),
    // 18 px: a pill.
    radius("radius-quick-count", 9, 9, 9),
    text("text-quick-count", 11),
    weight("weight-quick-count-strong", 700),
    weight("weight-quick-count", 400),
    // 32 px.
    radius("radius-quick-row", 4, 4, 16),
    text("text-quick-row", 13),
    weight("weight-quick-row-strong", 700),
    weight("weight-quick-row", 400),
    // Follows its content.
    radius("radius-chat-tip", 4, 4, 0),
    elev("elev-chat-tip", 8, None),
    pad("pad-chat-tip", 8, 8),
    gap("gap-chat-tip", 2, 2),
    text("text-chat-tip-title", 12),
    weight("weight-chat-tip-title", 600),
    gap("gap-chat-tip-row", 4, 4),
    text("text-chat-tip-kind", 11),
    // 40 px.
    radius("radius-community-row", 4, 4, 20),
    pad("pad-community-row", 12, 12),
    gap("gap-community-row", 10, 12),
    text("text-community-row", 13),
    // 40 px.
    radius("radius-parity-notice", 6, 6, 20),
    pad("pad-parity-notice-start", 12, 12),
    pad("pad-parity-notice-end", 6, 6),
    gap("gap-parity-notice", 8, 8),
    text("text-parity-notice", 12),
    // 32 px.
    radius("radius-meet-button", 4, 4, 16),
    pad("pad-meet-button", 8, 8),
    gap("gap-meet-button", 6, 6),
    text("text-meet-button", 13),
    // 32 px.
    radius("radius-join-button", 4, 4, 16),
    text("text-join-button", 13),
    weight("weight-join-button", 600),
    gap("gap-teams-button-row", 8, 8),
    // 38 px.
    radius("radius-member-line", 4, 4, 19),
    pad("pad-member-line", 8, 8),
    gap("gap-member-line", 10, 12),
    // 16 px.
    radius("radius-member-check", 3, 4, 8),
    // 26 px.
    radius("radius-member-icon", 13, 13, 13),
    text("text-member-name", 13),
    text("text-member-detail", 11),
    pad("pad-teams-dialog-body", 18, 20),
    gap("gap-teams-confirm", 16, 16),
    text("text-teams-confirm", 14),
    gap("gap-teams-join", 12, 12),
    text("text-teams-join-info", 13),
    gap("gap-teams-new-channel", 10, 12),
    text("text-teams-dialog-label", 12),
    text("text-teams-dialog-hint", 11),
    gap("gap-teams-new-channel-layout", 4, 4),
    gap("gap-teams-new-channel-people", 4, 4),
    gap("gap-teams-edit-channel", 10, 12),
    gap("gap-teams-perm-row", 12, 12),
    text("text-teams-perm-row", 13),
    gap("gap-teams-moderation", 8, 8),
    gap("gap-teams-members", 8, 8),
    text("text-teams-dialog-note", 12),
    // 38 px.
    radius("radius-teams-candidates", 4, 4, 19),
    text("text-member-role", 12),
    gap("gap-teams-tags", 8, 8),
    gap("gap-teams-tags-new", 8, 8),
    // 42 px.
    radius("radius-tag-row", 4, 4, 21),
    pad("pad-tag-row-start", 10, 12),
    pad("pad-tag-row-end", 8, 8),
    gap("gap-tag-row", 8, 8),
    text("text-tag-name", 13),
    text("text-tag-count", 12),
    gap("gap-teams-tags-people", 6, 6),
    gap("gap-teams-email", 10, 12),
    gap("gap-teams-email-empty", 10, 12),
    text("text-teams-email-intro", 13),
    gap("gap-teams-email-set", 10, 12),
    // 36 px.
    radius("radius-teams-email-box", 4, 4, 18),
    text("text-teams-email-address", 13),
    gap("gap-teams-email-actions", 8, 8),
    gap("gap-teams-email-domains", 8, 8),
    gap("gap-teams-notify", 12, 12),
    gap("gap-teams-new-team", 10, 12),
    gap("gap-teams-manage", 8, 8),
    gap("gap-teams-manage-list", 8, 8),
    text("text-teams-dialog-section", 12),
    weight("weight-teams-dialog-section", 600),
    text("text-teams-team-code", 13),
    gap("gap-teams-manage-code", 8, 8),
    gap("gap-teams-manage-more", 8, 8),
    gap("gap-teams-deleted", 8, 8),
    pad("pad-deleted-row", 8, 8),
    gap("gap-deleted-row", 10, 12),
    text("text-deleted-name", 13),
    text("text-deleted-when", 11),
    // 520 px.
    radius("radius-forward-dialog", 8, 8, 260),
    elev("elev-forward-dialog", 16, Some(Surface::Dialog)),
    pad("pad-forward-dialog", 16, 16),
    gap("gap-forward-dialog", 10, 12),
    text("text-forward-title", 17),
    weight("weight-forward-title", 700),
    text("text-forward-label", 12),
    // 32 px.
    radius("radius-forward-search-box", 4, 4, 16),
    text("text-forward-search-input", 13),
    text("text-forward-search-hint", 13),
    gap("gap-forward-chips", 6, 6),
    // 24 px.
    radius("radius-forward-chip", 12, 12, 12),
    text("text-forward-chip", 12),
    text("text-forward-chip-remove", 14),
    // 40 px.
    radius("radius-forward-result", 4, 4, 20),
    pad("pad-forward-result", 8, 8),
    gap("gap-forward-result", 10, 12),
    text("text-forward-result-name", 13),
    text("text-forward-result-mark", 15),
    // 56 px.
    radius("radius-forward-preview", 4, 4, 28),
    pad("pad-forward-preview", 8, 8),
    gap("gap-forward-preview", 8, 8),
    text("text-forward-preview-author", 11),
    weight("weight-forward-preview-author", 600),
    text("text-forward-preview-text", 12),
    // 32 px.
    radius("radius-forward-note-box", 4, 4, 16),
    text("text-forward-note-hint", 13),
    gap("gap-forward-buttons", 8, 8),
    // 34 px.
    radius("radius-forward-cancel", 4, 4, 17),
    text("text-forward-cancel", 13),
    // 34 px.
    radius("radius-forward-send", 4, 4, 17),
    text("text-forward-send", 13),
    weight("weight-forward-send", 600),
    // Follows its content.
    radius("radius-profile-card", 4, 4, 0),
    elev("elev-profile-card", 16, Some(Surface::Menu)),
    pad("pad-profile-card-header", 16, 16),
    gap("gap-profile-card-header", 14, 16),
    gap("gap-profile-card-name", 2, 2),
    text("text-profile-card-name", 18),
    weight("weight-profile-card-name", 700),
    text("text-profile-card-badge", 13),
    text("text-profile-tab", 14),
    weight("weight-profile-tab-active", 700),
    weight("weight-profile-tab", 400),
    // 56 px.
    radius("radius-org-person", 6, 6, 28),
    pad("pad-org-person-side", 12, 12),
    pad("pad-org-person-vertical", 9, 8),
    gap("gap-org-person", 12, 12),
    text("text-org-person-name", 14),
    weight("weight-org-person-name", 700),
    // Follows its content.
    radius("radius-profile-modal", 8, 8, 0),
    pad("pad-profile-modal-header", 24, 24),
    pad("pad-profile-modal-header-end", 56, 24),
    gap("gap-profile-modal-header", 20, 20),
    gap("gap-profile-modal-name", 10, 12),
    text("text-profile-modal-name", 24),
    weight("weight-profile-modal-name", 700),
    pad("pad-profile-modal-tabs", 12, 12),
    gap("gap-profile-modal-tabs", 4, 4),
    pad("pad-profile-modal-fields", 24, 24),
    gap("gap-profile-modal-fields", 6, 6),
    pad("pad-org-bar-start", 24, 24),
    pad("pad-org-bar-top", 8, 8),
    pad("pad-org-bar-bottom", 4, 4),
    gap("gap-org-bar", 4, 4),
    pad("pad-org-chart", 20, 20),
    text("text-org-loading", 13),
    // Follows its content.
    radius("radius-org-focus-card", 8, 8, 0),
    pad("pad-org-focus-card", 16, 16),
    gap("gap-org-focus-card", 12, 12),
    gap("gap-org-focus-header", 14, 16),
    gap("gap-org-focus-name", 2, 2),
    text("text-org-focus-name", 18),
    weight("weight-org-focus-name", 700),
    text("text-org-focus-location", 13),
    gap("gap-org-focus-actions", 12, 12),
    // 32 px.
    radius("radius-org-view-profile", 4, 4, 16),
    pad("pad-org-view-profile", 12, 12),
    gap("gap-org-view-profile", 8, 8),
    text("text-org-view-profile", 13),
    weight("weight-org-view-profile", 600),
    text("text-org-reports-count", 12),
    gap("gap-org-reports-head", 10, 12),
    pad("pad-org-reports-head-bottom", 14, 16),
    text("text-org-reports-label", 13),
    text("text-org-reports-name", 13),
    weight("weight-org-reports-name", 700),
    // 40 px.
    radius("radius-action-icon", 4, 4, 20),
    // Follows its content.
    radius("radius-profile-tip", 4, 4, 0),
    text("text-profile-tip", 12),
    gap("gap-profile-actions", 4, 4),
    gap("gap-info-row", 12, 12),
    text("text-info-label", 12),
    text("text-info-value", 13),
    // 32 px.
    radius("radius-round-icon", 16, 16, 16),
    gap("gap-profile-body", 12, 12),
    // 30 px.
    radius("radius-profile-ooo", 4, 4, 15),
    text("text-profile-ooo", 13),
    weight("weight-profile-ooo", 600),
    // 36 px.
    radius("radius-profile-quick", 4, 4, 18),
    pad("pad-profile-quick-start", 10, 12),
    pad("pad-profile-quick-end", 4, 4),
    pad("pad-profile-quick-vertical", 3, 4),
    gap("gap-profile-quick", 4, 4),
    text("text-profile-quick-input", 13),
    text("text-profile-quick-hint", 13),
    text("text-profile-note", 12),
    // Follows its content.
    radius("radius-profile-status", 4, 4, 0),
    pad("pad-profile-status-row", 12, 12),
    gap("gap-profile-status-row", 10, 12),
    // 14 px.
    radius("radius-profile-status-dot", 7, 7, 7),
    gap("gap-profile-status-text", 2, 2),
    text("text-profile-status-presence", 13),
    weight("weight-profile-status-presence", 700),
    text("text-profile-status-hours", 12),
    pad("pad-profile-status-time", 12, 12),
    gap("gap-profile-status-time", 10, 12),
    text("text-profile-status-time", 13),
    gap("gap-profile-contact", 6, 6),
    gap("gap-profile-heading", 2, 2),
    text("text-profile-heading", 15),
    weight("weight-profile-heading", 700),
    // 28 px.
    radius("radius-profile-contact-row", 4, 4, 14),
    pad("pad-profile-contact-row", 2, 2),
    gap("gap-profile-contact-row", 10, 12),
    text("text-profile-contact-row", 13),
    text("text-profile-show-more", 13),
    gap("gap-profile-org", 8, 8),
    gap("gap-profile-reports", 6, 6),
    gap("gap-profile-manager", 8, 8),
    text("text-profile-manager-label", 12),
    text("text-profile-manager-name", 13),
    weight("weight-profile-manager-name", 600),
    text("text-profile-show-org", 13),
    // 34 px.
    radius("radius-teams-channel-row", 4, 4, 17),
    pad("pad-teams-channel-row-start", 58, 24),
    pad("pad-teams-channel-row-end", 8, 8),
    gap("gap-teams-channel-row", 8, 8),
    text("text-teams-channel-row", 13),
    // 58 px.
    radius("radius-teams-team-head", 4, 4, 29),
    pad("pad-teams-team-head-start", 12, 12),
    pad("pad-teams-team-head-end", 8, 8),
    gap("gap-teams-team-head", 12, 12),
    gap("gap-teams-team-head-text", 3, 4),
    gap("gap-teams-team-head-name", 8, 8),
    text("text-teams-team-head-name", 14),
    weight("weight-teams-team-head-name", 600),
    text("text-teams-team-head-meta", 12),
    text("text-teams-tab", 14),
    weight("weight-teams-tab-active", 600),
    weight("weight-teams-tab", 400),
    // 2 px.
    radius("radius-teams-tab-underline", 1, 1, 1),
    pad("pad-teams-discover", 16, 16),
    gap("gap-teams-discover", 12, 12),
    gap("gap-teams-discover-head", 8, 8),
    gap("gap-teams-discover-list", 8, 8),
    // 68 px.
    radius("radius-teams-discover-card", 6, 6, 34),
    pad("pad-teams-discover-card", 12, 12),
    gap("gap-teams-discover-card", 12, 12),
    text("text-teams-discover-name", 14),
    weight("weight-teams-discover-name", 600),
    text("text-teams-discover-desc", 12),
    pad("pad-teams-pending", 16, 16),
    gap("gap-teams-pending", 8, 8),
    // 56 px.
    radius("radius-teams-request-card", 6, 6, 28),
    pad("pad-teams-request-card", 12, 12),
    gap("gap-teams-request-card", 12, 12),
    text("text-teams-request-name", 14),
    weight("weight-teams-request-name", 600),
    text("text-teams-request-note", 12),
    pad("pad-teams-analytics", 16, 16),
    gap("gap-teams-analytics", 8, 8),
    // 44 px.
    radius("radius-teams-stat", 6, 6, 22),
    pad("pad-teams-stat-side", 14, 16),
    text("text-teams-stat-label", 13),
    text("text-teams-stat-value", 18),
    weight("weight-teams-stat-value", 700),
    pad("pad-teams-communities", 16, 16),
    gap("gap-teams-communities", 10, 12),
    gap("gap-teams-communities-list", 8, 8),
    // 64 px.
    radius("radius-teams-community-card", 6, 6, 32),
    pad("pad-teams-community-card", 12, 12),
    gap("gap-teams-community-card", 12, 12),
    text("text-teams-community-name", 14),
    weight("weight-teams-community-name", 600),
    text("text-teams-community-meta", 12),
    gap("gap-teams-community-back", 10, 12),
    text("text-teams-community-title", 16),
    weight("weight-teams-community-title", 700),
    text("text-teams-community-note", 12),
    gap("gap-teams-posts", 8, 8),
    // Follows its content.
    radius("radius-teams-post", 6, 6, 0),
    text("text-teams-post-sender", 13),
    weight("weight-teams-post-sender", 600),
    text("text-teams-post-time", 11),
    text("text-teams-post-text", 13),
    text("text-teams-post-likes", 11),
    pad("pad-teams-page-side", 24, 24),
    gap("gap-teams-header", 10, 12),
    text("text-teams-header-title", 20),
    weight("weight-teams-header-title", 700),
    pad("pad-teams-tabs-start", 14, 16),
    gap("gap-teams-tabs", 2, 2),
    pad("pad-teams-banner-start", 24, 24),
    pad("pad-teams-banner-end", 12, 12),
    gap("gap-teams-banner", 8, 8),
    text("text-teams-banner", 12),
    text("text-teams-notice", 12),
    gap("gap-teams-toolbar", 6, 6),
    pad("pad-teams-list", 12, 12),
    gap("gap-teams-list", 2, 2),
    pad("pad-teams-menu", 4, 4),
    // 32 px.
    radius("radius-storyline-button", 4, 4, 16),
    text("text-storyline-button", 13),
    // Follows its content.
    radius("radius-storyline-tip", 4, 4, 0),
    text("text-storyline-tip", 12),
    text("text-storyline-count", 13),
    pad("pad-storyline-page", 16, 16),
    gap("gap-storyline-page", 12, 12),
    pad("pad-storyline-card", 16, 16),
    gap("gap-storyline-card", 16, 16),
    gap("gap-storyline-card-text", 6, 6),
    text("text-storyline-name", 18),
    weight("weight-storyline-name", 700),
    gap("gap-storyline-counts", 16, 16),
    pad("pad-storyline-compose", 12, 12),
    gap("gap-storyline-compose", 10, 12),
    gap("gap-storyline-compose-row", 8, 8),
    text("text-storyline-note", 12),
    gap("gap-storyline-posts", 8, 8),
    text("text-storyline-loading", 13),
    text("text-storyline-heading", 12),
    text("text-storyline-empty", 13),
    gap("gap-tab-dialog", 10, 12),
    text("text-tab-dialog-title", 16),
    weight("weight-tab-dialog-title", 600),
    text("text-tab-dialog-note", 12),
    gap("gap-tab-add-kind", 6, 6),
    // 150 px.
    radius("radius-tab-app-list", 4, 4, 75),
    text("text-tab-app-name", 13),
    text("text-tab-apps-empty", 12),
    text("text-tab-field-label", 12),
    // 34 px.
    radius("radius-tab-field", 4, 4, 17),
    text("text-tab-field-input", 13),
    text("text-tab-field-error", 12),
    gap("gap-tab-dialog-buttons", 8, 8),
    gap("gap-tab-chip", 4, 4),
    text("text-tab-chip", 14),
    pad("pad-tab-menu", 6, 6),
    // Follows its content.
    radius("radius-participants-panel", 8, 8, 0),
    elev("elev-participants-panel", 16, None),
    pad("pad-participants-panel", 12, 12),
    gap("gap-participants-panel", 8, 8),
    text("text-participants-title", 15),
    weight("weight-participants-title", 700),
    gap("gap-participants-add", 8, 8),
    // 32 px.
    radius("radius-participants-search", 4, 4, 16),
    text("text-participants-search", 13),
    pad("pad-participants-days-start", 34, 24),
    gap("gap-participants-days", 6, 6),
    // 44 px.
    radius("radius-participants-row", 4, 4, 22),
    pad("pad-participants-row-start", 6, 6),
    gap("gap-participants-row", 10, 12),
    text("text-participants-name", 13),
    text("text-participants-subtitle", 11),
    gap("gap-participants-list", 8, 8),
    gap("gap-participants-photo-row", 8, 8),
    // 32 px.
    radius("radius-participants-button", 4, 4, 16),
    text("text-participants-button", 13),
    weight("weight-participants-button", 600),
    pad("pad-participants-row-end-leave", 32, 24),
    gap("gap-participants-leave", 8, 8),
    text("text-participants-leave-body", 13),
    gap("gap-participants-leave-buttons", 8, 8),
    pad("pad-new-chat-title-start", 20, 20),
    pad("pad-new-chat-title-end", 16, 16),
    text("text-new-chat-title", 17),
    weight("weight-new-chat-title", 700),
    text("text-new-chat-to-label", 14),
    // 26 px.
    radius("radius-new-chat-chip", 13, 13, 13),
    text("text-new-chat-chip", 12),
    text("text-new-chat-chip-remove", 15),
    text("text-new-chat-to-input", 14),
    pad("pad-new-chat-name-side", 20, 20),
    pad("pad-new-chat-name-vertical", 8, 8),
    // 28 px.
    radius("radius-new-chat-name", 4, 4, 14),
    text("text-new-chat-name", 13),
    text("text-new-chat-hint", 12),
    pad("pad-new-chat-results", 8, 8),
    // 48 px.
    radius("radius-new-chat-result", 4, 4, 24),
    pad("pad-new-chat-result-start", 12, 12),
    gap("gap-new-chat-result", 10, 12),
    text("text-new-chat-result-name", 14),
    text("text-new-chat-result-subtitle", 12),
    pad("pad-new-chat-compose", 16, 16),
    gap("gap-new-chat-compose", 8, 8),
    // 58 px.
    radius("radius-new-chat-message", 6, 6, 29),
    text("text-new-chat-message", 14),
    // 58 px.
    radius("radius-new-chat-send", 6, 6, 29),
    text("text-new-chat-send", 16),
    pad("pad-details-title-start", 16, 16),
    pad("pad-details-title-end", 8, 8),
    text("text-details-title", 15),
    weight("weight-details-title", 700),
    pad("pad-details-subtitle-side", 16, 16),
    text("text-details-subtitle", 12),
    pad("pad-details-entries-side", 8, 8),
    text("text-details-section", 11),
    text("text-details-empty", 12),
    pad("pad-details-shared-side", 16, 16),
    text("text-details-shared", 13),
    weight("weight-details-shared", 600),
    text("text-details-see-all", 12),
    pad("pad-details-none-start", 16, 16),
    text("text-details-none", 12),
    pad("pad-chat-note-side", 16, 16),
    gap("gap-chat-note", 2, 2),
    text("text-chat-note-title", 13),
    weight("weight-chat-note-title", 600),
    text("text-chat-note-hint", 11),
    // 88 px.
    radius("radius-chat-note-box", 4, 4, 44),
    text("text-chat-note-input", 13),
    pad("pad-reader-bar-start", 20, 20),
    pad("pad-reader-bar-end", 12, 12),
    gap("gap-reader-bar", 8, 8),
    text("text-reader-title", 16),
    weight("weight-reader-title", 700),
    pad("pad-reader-page-top", 32, 24),
    pad("pad-reader-page-bottom", 64, 24),
    pad("pad-reader-page-min", 24, 24),
    size("size-reader-column", 900),
    gap("gap-reader-page", 16, 16),
    text("text-reader-meta", 15),
    pad("pad-shared-row-start", 12, 12),
    pad("pad-shared-row-end-compact", 12, 12),
    pad("pad-shared-row-end", 48, 24),
    gap("gap-shared-row", 12, 12),
    // 28 px.
    radius("radius-shared-ext-tile", 3, 4, 14),
    text("text-shared-ext", 8),
    weight("weight-shared-ext", 700),
    text("text-shared-name", 13),
    text("text-shared-meta", 11),
    text("text-shared-column", 12),
    // 30 px.
    radius("radius-shared-button", 4, 4, 15),
    text("text-shared-button", 12),
    pad("pad-shared-page-side", 20, 20),
    pad("pad-shared-page-top", 12, 12),
    gap("gap-shared-page", 10, 12),
    gap("gap-shared-toolbar", 6, 6),
    // 30 px.
    radius("radius-shared-keyword", 4, 4, 15),
    text("text-shared-keyword", 12),
    weight("weight-shared-button", 600),
    text("text-shared-note", 12),
    pad("pad-shared-head-start", 52, 24),
    pad("pad-shared-head-end", 48, 24),
    gap("gap-shared-head", 12, 12),
    text("text-shared-head", 11),
    weight("weight-shared-head", 600),
    text("text-shared-empty", 13),
    // Follows its content.
    radius("radius-shared-menu", 6, 6, 0),
    elev("elev-shared-menu", 12, None),
    pad("pad-shared-menu", 6, 6),
    gap("gap-shared-prompt", 10, 12),
    text("text-shared-prompt-title", 16),
    weight("weight-shared-prompt-title", 600),
    text("text-shared-prompt-note", 12),
    text("text-shared-prompt-label", 12),
    // 34 px.
    radius("radius-shared-prompt-field", 4, 4, 17),
    text("text-shared-prompt-input", 13),
    text("text-shared-prompt-error", 12),
    gap("gap-shared-prompt-buttons", 8, 8),
    // 30 px.
    radius("radius-shared-prompt-button", 4, 4, 15),
    text("text-shared-prompt-button", 12),
    weight("weight-shared-prompt-button", 600),
    // Follows its content.
    radius("radius-media-link-card", 6, 6, 0),
    pad("pad-media-link-card", 10, 12),
    gap("gap-media-link-card", 2, 2),
    text("text-media-link-url", 11),
    text("text-media-link-title", 13),
    weight("weight-media-link-title", 600),
    text("text-media-link-description", 12),
    text("text-media-viewer-message", 14),
    pad("pad-media-viewer-bar-start", 20, 20),
    pad("pad-media-viewer-bar-end", 12, 12),
    gap("gap-media-viewer-bar", 6, 6),
    text("text-media-viewer-title", 14),
    weight("weight-media-viewer-title", 600),
    text("text-media-viewer-count", 13),
    text("text-media-viewer-zoom", 12),
    // 48 px.
    radius("radius-media-viewer-arrow", 24, 24, 24),
    // 32 px.
    radius("radius-media-viewer-status", 16, 16, 16),
    text("text-media-viewer-status", 12),
    // 34 px.
    radius("radius-drive-nav-entry", 4, 4, 17),
    // 20 px.
    radius("radius-drive-nav-entry-bar", 2, 2, 10),
    pad("pad-drive-nav-entry-start", 14, 16),
    pad("pad-drive-nav-entry-end", 8, 8),
    gap("gap-drive-nav-entry", 10, 12),
    text("text-drive-nav-entry", 13),
    weight("weight-drive-nav-entry-active", 600),
    weight("weight-drive-nav-entry", 400),
    gap("gap-drive-crumbs", 4, 4),
    gap("gap-drive-crumb", 4, 4),
    text("text-drive-crumb-separator", 16),
    // 30 px.
    radius("radius-drive-crumb", 4, 4, 15),
    text("text-drive-crumb-current", 18),
    text("text-drive-crumb", 15),
    weight("weight-drive-crumb-current", 700),
    weight("weight-drive-crumb", 400),
    gap("gap-drive-picker-crumbs", 2, 2),
    gap("gap-drive-picker-crumb", 2, 2),
    text("text-drive-picker-crumb-separator", 14),
    // 28 px.
    radius("radius-drive-picker-crumb", 4, 4, 14),
    text("text-drive-picker-crumb", 13),
    // Follows its content.
    radius("radius-drive-picker-list", 4, 4, 0),
    pad("pad-drive-picker-row", 10, 12),
    gap("gap-drive-picker-row", 10, 12),
    text("text-drive-picker-row", 13),
    text("text-drive-picker-empty", 13),
    text("text-drive-group-header", 12),
    weight("weight-drive-group-header", 700),
    pad("pad-drive-row-start", 40, 24),
    pad("pad-drive-row-end", 76, 24),
    gap("gap-drive-row", 10, 12),
    text("text-drive-row-name", 13),
    text("text-drive-row-cell", 12),
    // 26 px.
    radius("radius-drive-row-more", 4, 4, 13),
    // 168 px.
    radius("radius-drive-tile", 6, 6, 84),
    pad("pad-drive-tile", 10, 12),
    gap("gap-drive-tile-text", 2, 2),
    text("text-drive-tile-name", 13),
    weight("weight-drive-tile-name", 600),
    text("text-drive-tile-meta", 11),
    // 140 px.
    radius("radius-drive-card", 6, 6, 70),
    pad("pad-drive-card", 10, 12),
    gap("gap-drive-card-text", 1, 2),
    text("text-drive-card-title", 13),
    weight("weight-drive-card-title", 600),
    text("text-drive-card-reason", 11),
    gap("gap-drive-share", 8, 8),
    text("text-drive-share-status", 12),
    text("text-drive-share-heading", 14),
    weight("weight-drive-share-heading", 600),
    gap("gap-drive-share-chips", 6, 6),
    // 24 px.
    radius("radius-drive-share-chip", 12, 12, 12),
    text("text-drive-share-chip", 12),
    text("text-drive-share-chip-remove", 14),
    // 36 px.
    radius("radius-drive-share-result", 4, 4, 18),
    pad("pad-drive-share-result", 8, 8),
    gap("gap-drive-share-result", 10, 12),
    text("text-drive-share-result-name", 13),
    text("text-drive-share-result-detail", 12),
    text("text-drive-share-result-check", 15),
    gap("gap-drive-share-pills", 6, 6),
    // 32 px.
    radius("radius-drive-share-note", 4, 4, 16),
    text("text-drive-share-note", 13),
    pad("pad-drive-share-perm", 4, 4),
    gap("gap-drive-share-perm", 8, 8),
    text("text-drive-share-perm-who", 13),
    text("text-drive-share-perm-detail", 11),
    text("text-drive-share-perm-role", 12),
    text("text-drive-share-empty", 12),
    pad("pad-viewer-sheet-tabs", 8, 8),
    gap("gap-viewer-sheet-tabs", 2, 2),
    text("text-viewer-sheet-tab", 13),
    weight("weight-viewer-sheet-tab-active", 600),
    weight("weight-viewer-sheet-tab", 400),
    text("text-viewer-sheet-note", 12),
    text("text-viewer-sheet-column", 12),
    text("text-viewer-sheet-row-number", 11),
    text("text-viewer-sheet-cell", 13),
    // Follows its content.
    radius("radius-viewer-panel", 8, 8, 0),
    pad("pad-viewer-header-start", 16, 16),
    pad("pad-viewer-header-end", 8, 8),
    pad("pad-viewer-header-vertical", 10, 12),
    gap("gap-viewer-header", 4, 4),
    text("text-viewer-title", 14),
    weight("weight-viewer-title", 600),
    text("text-viewer-page", 13),
    text("text-viewer-zoom", 12),
    text("text-viewer-plain", 13),
    gap("gap-viewer-loading", 14, 16),
    pad("pad-viewer-state", 24, 24),
    text("text-viewer-loading", 14),
    gap("gap-viewer-error", 16, 16),
    text("text-viewer-error", 14),
    // 32 px.
    radius("radius-viewer-status", 16, 16, 16),
    text("text-viewer-status", 12),
    pad("pad-drive-nav-top", 12, 12),
    pad("pad-drive-nav-side", 8, 8),
    gap("gap-drive-nav", 2, 2),
    text("text-drive-title", 18),
    weight("weight-drive-title", 700),
    text("text-drive-nav-heading", 11),
    weight("weight-drive-nav-heading", 700),
    pad("pad-drive-title-row", 16, 16),
    gap("gap-drive-title-row", 12, 12),
    pad("pad-drive-command-bar", 12, 12),
    gap("gap-drive-command-bar", 2, 2),
    text("text-drive-selected-count", 12),
    pad("pad-drive-filter-row", 16, 16),
    gap("gap-drive-filter-row", 6, 6),
    gap("gap-drive-filter-pills", 6, 6),
    text("text-drive-for-you", 12),
    weight("weight-drive-for-you", 600),
    pad("pad-drive-columns", 76, 24),
    gap("gap-drive-columns", 10, 12),
    text("text-drive-column-head", 12),
    weight("weight-drive-column-head", 600),
    text("text-drive-empty", 14),
    pad("pad-drive-status", 16, 16),
    gap("gap-drive-status", 12, 12),
    text("text-drive-status", 12),
    text("text-drive-status-more", 12),
    text("text-drive-prompt-label", 12),
    // 34 px.
    radius("radius-drive-prompt-input", 4, 4, 17),
    text("text-drive-prompt-input", 13),
    text("text-drive-prompt-error", 12),
    text("text-drive-confirm", 13),
    pad("pad-drive-version-start", 6, 6),
    gap("gap-drive-version", 10, 12),
    text("text-drive-version-when", 13),
    text("text-drive-version-by", 11),
    text("text-drive-version-empty", 13),
    text("text-drive-info", 12),
    // 76 px.
    radius("radius-activity-row", 4, 4, 38),
    pad("pad-activity-row-start", 12, 12),
    pad("pad-activity-row-end", 10, 12),
    gap("gap-activity-row", 10, 12),
    // 20 px.
    radius("radius-activity-badge", 10, 10, 10),
    text("text-activity-badge", 11),
    gap("gap-activity-row-text", 2, 2),
    gap("gap-activity-row-title", 6, 6),
    text("text-activity-title", 14),
    weight("weight-activity-title-unread", 700),
    weight("weight-activity-title", 400),
    text("text-activity-time", 11),
    gap("gap-activity-row-preview", 6, 6),
    weight("weight-activity-preview-unread", 600),
    weight("weight-activity-preview", 400),
    text("text-activity-preview", 12),
    gap("gap-activity-row-location", 6, 6),
    text("text-activity-location", 11),
    // 8 px.
    radius("radius-activity-unread-dot", 4, 4, 4),
    gap("gap-activity-row-actions", 6, 6),
    pad("pad-activity-menu", 4, 4),
    pad("pad-activity-head-start", 16, 16),
    pad("pad-activity-head-end", 12, 12),
    text("text-activity-heading", 20),
    weight("weight-activity-heading", 700),
    pad("pad-activity-filters-start", 12, 12),
    pad("pad-activity-filters-bottom", 8, 8),
    gap("gap-activity-filters", 6, 6),
    pad("pad-activity-note", 10, 12),
    pad("pad-activity-note-x", 12, 12),
    text("text-activity-note", 12),
    pad("pad-activity-banner-start", 12, 12),
    pad("pad-activity-banner-end", 6, 6),
    gap("gap-activity-banner", 8, 8),
    text("text-activity-banner", 12),
    pad("pad-activity-preview-start", 20, 20),
    pad("pad-activity-preview-end", 16, 16),
    gap("gap-activity-preview-head", 12, 12),
    text("text-activity-preview-title", 16),
    weight("weight-activity-preview-title", 700),
    text("text-activity-preview-location", 12),
    pad("pad-activity-reply", 10, 12),
    gap("gap-activity-reply", 8, 8),
    // 36 px.
    radius("radius-activity-reply-box", 4, 4, 18),
    pad("pad-activity-reply-input", 10, 12),
    text("text-activity-reply-placeholder", 13),
    // 30 px.
    radius("radius-find-chip", 15, 15, 15),
    pad("pad-find-chip-start", 12, 12),
    pad("pad-find-chip-end-clear", 4, 4),
    pad("pad-find-chip-end", 12, 12),
    gap("gap-find-chip", 6, 6),
    text("text-find-chip", 12),
    text("text-find-section", 13),
    weight("weight-find-section", 700),
    // 74 px.
    radius("radius-find-hit", 4, 4, 37),
    pad("pad-find-hit-start", 12, 12),
    pad("pad-find-hit-end", 12, 12),
    gap("gap-find-hit", 12, 12),
    gap("gap-find-hit-text", 2, 2),
    gap("gap-find-hit-title", 8, 8),
    text("text-find-hit-title", 14),
    weight("weight-find-hit-title", 600),
    text("text-find-hit-time", 11),
    text("text-find-hit-snippet", 12),
    text("text-find-hit-subtitle", 11),
    // 28 px.
    radius("radius-find-hit-secondary", 4, 4, 14),
    text("text-find-hit-secondary", 12),
    pad("pad-find-unread-start", 12, 12),
    pad("pad-find-unread-end", 12, 12),
    gap("gap-find-unread", 12, 12),
    gap("gap-find-unread-text", 2, 2),
    text("text-find-unread-title", 14),
    weight("weight-find-unread-title", 700),
    text("text-find-unread-subtitle", 11),
    // Follows its content.
    radius("radius-find-pick", 4, 4, 0),
    text("text-find-pick-input", 13),
    text("text-find-pick-placeholder", 13),
    pad("pad-find-pick-row-start", 12, 12),
    pad("pad-find-pick-row-end", 12, 12),
    text("text-find-pick-title", 13),
    text("text-find-pick-subtitle", 11),
    pad("pad-find-page-x", 24, 24),
    pad("pad-find-page-top", 16, 16),
    gap("gap-find-page", 12, 12),
    gap("gap-find-query-row", 10, 12),
    // 40 px.
    radius("radius-find-query", 4, 4, 20),
    pad("pad-find-query-x", 12, 12),
    gap("gap-find-query", 8, 8),
    text("text-find-query", 14),
    text("text-find-query-placeholder", 14),
    gap("gap-find-tabs", 6, 6),
    gap("gap-find-filters", 8, 8),
    // 160 px.
    radius("radius-find-date-menu", 4, 4, 80),
    text("text-find-date-option", 13),
    text("text-find-empty", 13),
    pad("pad-find-quick-head-start", 20, 20),
    pad("pad-find-quick-head-end", 16, 16),
    gap("gap-find-quick-head", 12, 12),
    text("text-find-quick-title", 17),
    weight("weight-find-quick-title", 700),
    pad("pad-find-discover-start", 20, 20),
    pad("pad-find-discover-end", 16, 16),
    pad("pad-find-discover-y", 8, 8),
    text("text-find-discover-note", 12),
    // 98 px.
    radius("radius-later-item", 4, 4, 49),
    pad("pad-later-item", 10, 12),
    gap("gap-later-item", 4, 4),
    gap("gap-later-item-head", 8, 8),
    text("text-later-chat", 12),
    text("text-later-status", 12),
    weight("weight-later-status-reminder", 700),
    weight("weight-later-status", 400),
    text("text-later-preview", 13),
    gap("gap-later-item-actions", 6, 6),
    pad("pad-later-page-y", 16, 16),
    gap("gap-later-page", 10, 12),
    gap("gap-later-page-head", 8, 8),
    text("text-later-heading", 20),
    weight("weight-later-heading", 700),
    gap("gap-later-list", 6, 6),
    text("text-later-empty", 13),
    // 28 px.
    radius("radius-engage-disabled", 4, 4, 14),
    text("text-fixed-engage-disabled", 12),
    pad("pad-engage-post", 14, 16),
    gap("gap-engage-post", 12, 12),
    gap("gap-engage-post-body", 6, 6),
    gap("gap-engage-post-head", 8, 8),
    text("text-fixed-engage-sender", 13),
    weight("weight-engage-sender", 600),
    text("text-fixed-engage-time", 11),
    text("text-fixed-engage-text", 13),
    gap("gap-engage-post-stats", 14, 16),
    text("text-fixed-engage-stat", 11),
    text("text-fixed-engage-open-web", 11),
    gap("gap-engage-reply", 8, 8),
    pad("pad-engage-view", 16, 16),
    gap("gap-engage-view", 10, 12),
    gap("gap-engage-head", 10, 12),
    text("text-fixed-engage-title", 18),
    weight("weight-engage-title", 700),
    pad("pad-engage-new-post", 10, 12),
    gap("gap-engage-new-post", 10, 12),
    text("text-fixed-engage-notice", 12),
    gap("gap-engage-list", 8, 8),
    pad("pad-engage-error", 12, 12),
    gap("gap-engage-error", 12, 12),
    text("text-fixed-engage-error", 13),
    gap("gap-engage-loading", 8, 8),
    text("text-fixed-engage-loading", 12),
    text("text-palette-input", 15),
    text("text-palette-placeholder", 15),
    pad("pad-palette-list-top", 4, 4),
    pad("pad-palette-list-bottom", 6, 6),
    text("text-palette-heading", 11),
    weight("weight-palette-heading", 700),
    // 36 px.
    radius("radius-palette-entry", 4, 4, 18),
    pad("pad-palette-entry-start", 10, 12),
    pad("pad-palette-entry-end", 12, 12),
    gap("gap-palette-entry", 10, 12),
    text("text-palette-label", 13),
    text("text-palette-keys", 12),
    text("text-palette-empty", 13),
    // 28 px.
    radius("radius-shortcut-row", 4, 4, 14),
    gap("gap-shortcut-row", 12, 12),
    text("text-shortcut-keys", 13),
    weight("weight-shortcut-keys", 600),
    text("text-shortcut-what", 13),
    pad("pad-shortcuts-head-start", 20, 20),
    pad("pad-shortcuts-head-end", 12, 12),
    pad("pad-shortcuts-body-x", 20, 20),
    pad("pad-shortcuts-body-bottom", 16, 16),
    pad("pad-waiting-row-x", 14, 16),
    pad("pad-waiting-row-y", 8, 8),
    gap("gap-waiting-row", 10, 12),
    gap("gap-waiting-row-text", 2, 2),
    gap("gap-waiting-row-title", 8, 8),
    weight("weight-waiting-sender", 600),
    pad("pad-waiting-actions-top", 4, 4),
    gap("gap-waiting-actions", 6, 6),
    elev("elev-waiting-panel", 16, None),
    pad("pad-waiting-panel-y", 8, 8),
    pad("pad-waiting-head-x", 14, 16),
    pad("pad-waiting-head-top", 4, 4),
    pad("pad-waiting-head-bottom", 8, 8),
    gap("gap-waiting-head", 8, 8),
    weight("weight-waiting-heading", 700),
    pad("pad-waiting-empty-x", 14, 16),
    pad("pad-waiting-empty-y", 8, 8),
    text("text-notice-banner-button", 12),
    weight("weight-notice-banner-button", 700),
    // 36 px.
    radius("radius-notice-banner", 6, 6, 18),
    text("text-notice-banner", 12),
    gap("gap-notice-banner-buttons", 8, 8),
    line("line-card", 1, Surface::Card),
    // A bubble has no border in Classic; `Lines` gives it one.
    line("line-bubble", 0, Surface::Bubble),
    line("line-menu", 1, Surface::Menu),
    line("line-dialog", 1, Surface::Dialog),
    line("line-composer", 1, Surface::MessageBox),
    radius("radius-cal-event", 4, 4, 8),
    pad("pad-cal-event-start", 8, 8),
    pad("pad-cal-event-end", 4, 4),
    pad("pad-cal-event-top", 4, 4),
    pad("pad-cal-event-top-compact", 1, 2),
    gap("gap-cal-event", 4, 4),
    text("text-cal-event-title", 12),
    weight("weight-cal-event-title", 600),
    text("text-cal-event-detail", 11),
    gap("gap-cal-event-icons", 2, 2),
    pad("pad-cal-event-icons-top", 4, 4),
    pad("pad-cal-event-icons-top-compact", 2, 2),
    text("text-cal-grid-zone-title", 9),
    gap("gap-cal-day-head", 2, 2),
    text("text-cal-day-head-name", 11),
    radius("radius-cal-today-marker", 12, 12, 12),
    weight("weight-cal-day-head-number", 400),
    weight("weight-cal-day-head-today", 700),
    text("text-cal-day-head-number", 13),
    text("text-cal-hour-label", 11),
    radius("radius-cal-ghost", 4, 4, 8),
    weight("weight-cal-ghost-time", 600),
    text("text-cal-ghost-time", 11),
    radius("radius-cal-now-dot", 4, 4, 4),
    radius("radius-cal-empty", 8, 8, 0),
    text("text-cal-month-head-day", 11),
    text("text-cal-month-week-number", 10),
    pad("pad-cal-month-cell", 3, 4),
    gap("gap-cal-month-cell", 1, 2),
    radius("radius-cal-month-today", 11, 11, 11),
    weight("weight-cal-month-day", 400),
    weight("weight-cal-month-today", 700),
    text("text-cal-month-day-number", 12),
    radius("radius-cal-month-dot", 3, 3, 3),
    text("text-cal-month-item", 11),
    weight("weight-cal-month-more", 600),
    text("text-cal-month-more", 11),
    pad("pad-cal-mini", 8, 8),
    gap("gap-cal-mini-head", 2, 2),
    weight("weight-cal-mini-title", 600),
    text("text-cal-mini-title", 13),
    text("text-cal-mini-weekday", 11),
    text("text-cal-mini-week-number", 10),
    radius("radius-cal-mini-day", 12, 12, 12),
    text("text-cal-mini-day", 12),
    pad("pad-cal-pane-side", 12, 12),
    gap("gap-cal-list", 2, 2),
    gap("gap-cal-list-head", 8, 8),
    text("text-cal-list-head", 12),
    text("text-cal-list-group", 11),
    pad("pad-cal-pane-top", 8, 8),
    gap("gap-cal-pane", 6, 6),
    gap("gap-cal-pane-row", 6, 6),
    text("text-cal-pane-label", 12),
    gap("gap-cal-pane-days", 8, 8),
    text("text-cal-pane-days-count", 13),
    pad("pad-cal-toolbar-side", 16, 16),
    pad("pad-cal-toolbar-side-tight", 12, 12),
    gap("gap-cal-toolbar", 8, 8),
    gap("gap-cal-toolbar-tight", 4, 4),
    gap("gap-cal-title", 6, 6),
    weight("weight-cal-title", 700),
    text("text-cal-title", 16),
    text("text-cal-title-tight", 15),
    text("text-cal-title-chevron", 12),
    text("text-cal-status", 12),
    gap("gap-cal-toolbar-views", 8, 8),
    pad("pad-cal-menu", 4, 4),
    pad("pad-cal-banner-start", 16, 16),
    pad("pad-cal-banner-end", 12, 12),
    gap("gap-cal-banner", 10, 12),
    weight("weight-cal-banner", 600),
    text("text-cal-banner", 13),
    radius("radius-cal-banner-join", 4, 4, 13),
    weight("weight-cal-banner-join", 600),
    text("text-cal-banner-join", 13),
    pad("pad-cal-range", 10, 12),
    weight("weight-cal-range-title", 600),
    text("text-cal-range-title", 13),
    text("text-cal-range-weekday", 11),
    radius("radius-cal-range-day", 4, 4, 15),
    text("text-cal-range-day", 12),
    text("text-cal-range-note", 12),
    pad("pad-cal-filters", 10, 12),
    gap("gap-cal-filters", 4, 4),
    weight("weight-cal-filters-title", 700),
    text("text-cal-filters-title", 14),
    text("text-cal-filters-group", 11),
    pad("pad-cal-saved-views", 8, 8),
    gap("gap-cal-saved-views", 2, 2),
    text("text-cal-saved-views-title", 12),
    text("text-cal-work-location-title", 12),
    gap("gap-cal-prompt", 10, 12),
    weight("weight-cal-dialog-title", 700),
    text("text-cal-dialog-title", 17),
    text("text-cal-prompt-message", 13),
    gap("gap-cal-prompt-label", 3, 4),
    text("text-cal-prompt-label", 12),
    text("text-cal-prompt-error", 13),
    gap("gap-cal-prompt-buttons", 8, 8),
    gap("gap-cal-meet-link", 12, 12),
    text("text-cal-meet-link", 13),
    gap("gap-cal-meet-link-buttons", 12, 12),
    pad("pad-cal-settings", 16, 16),
    gap("gap-cal-settings", 12, 12),
    text("text-cal-settings-label", 12),
    gap("gap-cal-settings-days", 4, 4),
    gap("gap-cal-settings-hours", 8, 8),
    text("text-cal-settings-to", 13),
    gap("gap-cal-settings-zone", 4, 4),
    text("text-cal-settings-zone", 13),
    text("text-cal-settings-error", 13),
    gap("gap-cal-settings-buttons", 8, 8),
    pad("pad-cal-share", 16, 16),
    gap("gap-cal-share", 10, 12),
    text("text-cal-share-note", 13),
    gap("gap-cal-share-list", 6, 6),
    gap("gap-cal-share-person", 4, 4),
    gap("gap-cal-share-person-row", 8, 8),
    text("text-cal-share-person", 13),
    gap("gap-cal-share-roles", 4, 4),
    gap("gap-cal-actions", 8, 8),
    gap("gap-cal-actions-row", 6, 6),
    gap("gap-cal-actions-respond", 6, 6),
    gap("gap-cal-summary", 6, 6),
    gap("gap-cal-summary-when", 8, 8),
    text("text-cal-summary", 13),
    gap("gap-cal-peek", 10, 12),
    gap("gap-cal-peek-title", 4, 4),
    weight("weight-cal-peek-title", 700),
    text("text-cal-peek-title", 16),
    pad("pad-cal-full", 16, 16),
    gap("gap-cal-full", 10, 12),
    weight("weight-cal-full-title", 700),
    text("text-cal-full-title", 18),
    gap("gap-cal-full-body", 12, 12),
    text("text-cal-full-body", 13),
    gap("gap-cal-full-section", 4, 4),
    weight("weight-cal-full-heading", 600),
    text("text-cal-full-heading", 13),
    gap("gap-cal-full-list", 2, 2),
    gap("gap-cal-full-row", 10, 12),
    radius("radius-cal-response-dot", 4, 4, 4),
    text("text-cal-full-note", 12),
    radius("radius-cal-attachment", 4, 4, 14),
    pad("pad-cal-attachment-start", 6, 6),
    gap("gap-cal-attachment", 8, 8),
    radius("radius-cal-scheduler", 4, 4, 0),
    text("text-cal-scheduler-hour", 10),
    text("text-cal-scheduler-name", 12),
    text("text-cal-scheduler-note", 9),
    radius("radius-cal-scheduler-cell", 2, 2, 11),
    radius("radius-cal-scheduler-pick", 3, 4, 0),
    gap("gap-cal-labeled", 3, 4),
    text("text-cal-form-label", 12),
    text("text-cal-form-error", 12),
    gap("gap-cal-stepper", 4, 4),
    text("text-cal-stepper-value", 13),
    gap("gap-cal-repeat", 6, 6),
    text("text-cal-form-hint", 12),
    gap("gap-cal-repeat-row", 8, 8),
    text("text-cal-repeat-label", 13),
    gap("gap-cal-repeat-days", 4, 4),
    radius("radius-cal-rooms", 4, 4, 0),
    pad("pad-cal-rooms", 8, 8),
    gap("gap-cal-rooms", 6, 6),
    gap("gap-cal-rooms-lists", 6, 6),
    text("text-cal-rooms-note", 12),
    radius("radius-cal-room-row", 4, 4, 15),
    pad("pad-cal-room-row-side", 8, 8),
    gap("gap-cal-room-row", 10, 12),
    text("text-cal-room-name", 13),
    text("text-cal-room-detail", 12),
    weight("weight-cal-room-status", 600),
    text("text-cal-room-status", 12),
    pad("pad-cal-form", 16, 16),
    gap("gap-cal-form", 10, 12),
    gap("gap-cal-form-head", 8, 8),
    weight("weight-cal-form-title", 700),
    text("text-cal-form-title", 18),
    radius("radius-cal-form-error", 4, 4, 14),
    pad("pad-cal-form-error", 6, 6),
    pad("pad-cal-form-error-side", 10, 12),
    text("text-cal-form-error-banner", 13),
    gap("gap-cal-form-checks", 16, 16),
    gap("gap-cal-form-buttons", 6, 6),
    gap("gap-cal-sched", 6, 6),
    gap("gap-cal-sched-row", 8, 8),
    text("text-cal-form-note", 12),
    gap("gap-cal-sched-suggest", 4, 4),
    radius("radius-recording-menu", 4, 4, 18),
    elev("elev-recording-menu", 6, None),
    text("text-recording-menu-item", 13),
    radius("radius-meeting-card", 6, 6, 0),
    pad("pad-meeting-card", 10, 12),
    pad("pad-meeting-card-slim", 6, 6),
    gap("gap-meeting-card", 8, 8),
    gap("gap-meeting-card-head", 10, 12),
    radius("radius-meeting-card-icon", 6, 6, 12),
    gap("gap-meeting-card-text", 2, 2),
    text("text-meeting-card-title", 13),
    text("text-meeting-card-title-slim", 12),
    weight("weight-meeting-card-title", 600),
    text("text-meeting-card-detail", 12),
    gap("gap-meeting-card-people", 4, 4),
    text("text-meeting-card-more", 12),
    gap("gap-meeting-options-group", 2, 2),
    text("text-meeting-options-heading", 12),
    weight("weight-meeting-options-heading", 700),
    gap("gap-meeting-options", 10, 12),
    text("text-meeting-options-note", 13),
    radius("radius-meeting-options-error", 4, 4, 0),
    text("text-meeting-options-error", 12),
    text("text-meeting-options-hint", 12),
    gap("gap-meeting-options-groups", 12, 12),
    gap("gap-meeting-options-switches", 2, 2),
    gap("gap-meeting-options-buttons", 8, 8),
    pad("pad-jump-date", 18, 20),
    gap("gap-jump-date", 12, 12),
    text("text-jump-date-error", 12),
    gap("gap-jump-date-shortcuts", 6, 6),
    gap("gap-jump-date-buttons", 8, 8),
    radius("radius-remind-panel", 8, 8, 0),
    elev("elev-remind-panel", 16, None),
    pad("pad-remind", 16, 16),
    gap("gap-remind", 10, 12),
    gap("gap-remind-head", 8, 8),
    weight("weight-remind-title", 700),
    text("text-remind-title", 16),
    gap("gap-remind-list", 6, 6),
    text("text-remind-empty", 13),
    radius("radius-remind-row", 4, 4, 28),
    pad("pad-remind-row", 8, 8),
    gap("gap-remind-row", 8, 8),
    gap("gap-remind-row-text", 2, 2),
    text("text-remind-when", 12),
    text("text-remind-text", 13),
    text("text-remind-heading", 13),
    weight("weight-remind-heading", 700),
    radius("radius-remind-snoozed", 4, 4, 25),
    text("text-remind-until", 12),
    pad("pad-no-calendar", 32, 24),
    gap("gap-no-calendar", 8, 8),
    text("text-no-calendar-title", 18),
    weight("weight-no-calendar-title", 600),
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
                "radius-person-chip",
                "radius-person-chip-remove",
                "radius-choice-pill",
                "radius-voice-unplayed",
                "radius-voice-speed",
                "radius-voice-progress",
                "radius-importance-tag",
                "radius-importance-remove",
                "radius-dictation-dot",
                "radius-dictation-level",
                "radius-voice-recorder-dot",
                "radius-voice-recorder-send",
                "radius-quick-chip",
                "radius-schedule-day-cell",
                "radius-header-tab-line",
                "radius-jump-pill",
                "radius-history-pill",
                "radius-announcement-chip",
                "radius-announcement-colour",
                "radius-filter-chip",
                "radius-filter-chip-clear",
                "radius-toast-header-button",
                "radius-toast-icon",
                "radius-theme-tile-dot",
                "radius-preview-rail-badge",
                "radius-preview-avatar",
                "radius-preview-presence",
                "radius-preview-chat-badge",
                "radius-accent-swatch",
                "radius-test-meter",
                "radius-settings-progress",
                "radius-profile-menu-photo",
                "radius-rail-badge",
                "radius-update-chip",
                "radius-others-dot",
                "radius-channel-badge-compact",
                "radius-channel-badge",
                "radius-chat-row-unread-dot",
                "radius-new-message-avatar",
                "radius-section-head-dot",
                "radius-quick-count",
                "radius-member-icon",
                "radius-forward-chip",
                "radius-round-icon",
                "radius-profile-status-dot",
                "radius-teams-tab-underline",
                "radius-new-chat-chip",
                "radius-media-viewer-arrow",
                "radius-media-viewer-status",
                "radius-drive-share-chip",
                "radius-viewer-status",
                "radius-cal-today-marker",
                "radius-cal-now-dot",
                "radius-cal-month-today",
                "radius-cal-month-dot",
                "radius-cal-mini-day",
                "radius-cal-response-dot",
                "radius-activity-badge",
                "radius-activity-unread-dot",
                "radius-find-chip",
            ]
        );
    }

    /// C8's line roles: one per covered surface but list cards (L4), each a covered surface's.
    #[test]
    fn line_roles_belong_to_a_covered_surface() {
        let lines: Vec<(&str, i32, Option<Surface>)> = ROLES
            .iter()
            .filter(|r| r.kind == RoleKind::Line)
            .map(|r| (r.name, r.classic, r.surface))
            .collect();
        assert_eq!(
            lines,
            [
                ("line-card", 1, Some(Surface::Card)),
                ("line-bubble", 0, Some(Surface::Bubble)),
                ("line-menu", 1, Some(Surface::Menu)),
                ("line-dialog", 1, Some(Surface::Dialog)),
                ("line-composer", 1, Some(Surface::MessageBox)),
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
