use super::*;
use crate::backend::reports::crash::report::CrashReport;
use crate::backend::reports::sent_log::SentReport;

/// The portal state at start, so the first frame already has the right theme.
pub(super) fn read_portal() -> Option<PortalSettings> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    rt.block_on(async {
        tokio::time::timeout(Duration::from_millis(400), appearance::portal::read())
            .await
            .ok()?
            .inspect_err(|e| tracing::debug!(%e, "settings: no portal"))
            .ok()
            .flatten()
    })
}

/// Follows portal changes (theme, accent, contrast, animations) on a thread of its own.
pub(super) fn watch_portal(weak: slint::Weak<AppWindow>) {
    std::thread::Builder::new()
        .name("ironteams-portal".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async move {
                use futures_util::StreamExt;
                let Ok(Some(mut stream)) = appearance::portal::watch().await else {
                    return;
                };
                while let Some(change) = stream.next().await {
                    let _ = weak.upgrade_in_event_loop(move |w| portal_changed(&w, change));
                }
            });
        })
        .ok();
}

pub(crate) fn portal_changed(w: &AppWindow, change: PortalChange) {
    let Some(shared) = ctl() else { return };
    let mut c = shared.borrow_mut();
    c.portal.get_or_insert_with(Default::default).apply(change);
    look_changed(w, &mut c);
}

/// The Slint `Tokens` of one region.
pub(super) fn ui_tokens(p: &appearance::Tokens) -> crate::Tokens {
    crate::Tokens {
        bg: rgba(p.bg),
        surface: rgba(p.surface),
        surface_hover: rgba(p.surface_hover),
        selected: rgba(p.selected),
        border: rgba(p.border),
        panel: rgba(p.panel),
        rail: rgba(p.rail),
        topbar: rgba(p.topbar),
        bg_alt: rgba(p.bg_alt),
        bg_sunk: rgba(p.bg_sunk),
        grid_line: rgba(p.grid_line),
        grid_line_soft: rgba(p.grid_line_soft),
        fg: rgba(p.fg),
        fg_muted: rgba(p.fg_muted),
        fg_subtle: rgba(p.fg_subtle),
        fg_strong: rgba(p.fg_strong),
        accent: rgba(p.accent),
        accent_strong: rgba(p.accent_strong),
        on_accent: rgba(p.on_accent),
        accent_soft: rgba(p.accent_soft),
        accent_subtle: rgba(p.accent_subtle),
        accent_muted: rgba(p.accent_muted),
        accent_faint: rgba(p.accent_faint),
        accent_wash: rgba(p.accent_wash),
        accent_tint: rgba(p.accent_tint),
        bubble_mine: rgba(p.bubble_mine),
        bubble_other: rgba(p.bubble_other),
        bubble_mention: rgba(p.bubble_mention),
        mention: rgba(p.mention),
        code_bg: rgba(p.code_bg),
        danger: rgba(p.danger),
        danger_hover: rgba(p.danger_hover),
        on_danger: rgba(p.on_danger),
        danger_text: rgba(p.danger_text),
        danger_soft: rgba(p.danger_soft),
        warning: rgba(p.warning),
        warning_soft: rgba(p.warning_soft),
        success: rgba(p.success),
        success_soft: rgba(p.success_soft),
        info_soft: rgba(p.info_soft),
        unread_badge: rgba(p.unread_badge),
        on_badge: rgba(p.on_badge),
        presence_available: rgba(p.presence_available),
        presence_busy: rgba(p.presence_busy),
        presence_away: rgba(p.presence_away),
        presence_offline: rgba(p.presence_offline),
        scrim: rgba(p.scrim),
        overlay_soft: rgba(p.overlay_soft),
        shimmer: rgba(p.shimmer),
        dark: p.dark,
    }
}

/// A role's value from the resolved sizes. A name `appearance::roles::ROLES` lacks panics on the
/// first `apply_look`, which every UI test runs; the catalogue test (`ui_tests/style_roles.rs`)
/// keeps `ROLES` and `SizeTokens` equal, so a release cannot reach it.
fn num(s: &appearance::style_resolve::Sizes, name: &str) -> i32 {
    s.px(name)
        .unwrap_or_else(|| panic!("size role {name} is not in appearance::roles::ROLES"))
}

/// [`num`] for a `length` field, in logical pixels.
fn px(s: &appearance::style_resolve::Sizes, name: &str) -> f32 {
    num(s, name) as f32
}

/// The Slint `SizeTokens` of a style's sizes. A struct literal without `..`, one line per role,
/// so a field added to `SizeTokens` without its line here fails to compile
/// (`crates/ironteams/ui/README.md`, "Size roles").
fn size_tokens(s: &appearance::style_resolve::Sizes) -> crate::SizeTokens {
    crate::SizeTokens {
        text_body: px(s, "text-body"),
        text_small: px(s, "text-small"),
        text_title: px(s, "text-title"),
        text_heading: px(s, "text-heading"),
        text_check_mark_round: px(s, "text-check-mark-round"),
        text_check_mark: px(s, "text-check-mark"),
        text_check_label: px(s, "text-check-label"),
        text_check_hint: px(s, "text-check-hint"),
        text_switch_label: px(s, "text-switch-label"),
        text_switch_hint: px(s, "text-switch-hint"),
        text_pill: px(s, "text-pill"),
        text_badge: px(s, "text-badge"),
        text_badge_tag: px(s, "text-badge-tag"),
        text_count_badge: px(s, "text-count-badge"),
        text_colour_caption: px(s, "text-colour-caption"),
        text_dialog_title: px(s, "text-dialog-title"),
        text_modal_title: px(s, "text-modal-title"),
        text_modal_error: px(s, "text-modal-error"),
        text_field_label: px(s, "text-field-label"),
        text_field_error: px(s, "text-field-error"),
        text_heading_section: px(s, "text-heading-section"),
        text_heading_title: px(s, "text-heading-title"),
        text_heading_caption: px(s, "text-heading-caption"),
        text_heading_label: px(s, "text-heading-label"),
        text_link_pill: px(s, "text-link-pill"),
        text_link_row: px(s, "text-link-row"),
        text_menu_trail: px(s, "text-menu-trail"),
        text_menu_note: px(s, "text-menu-note"),
        text_menu_heading: px(s, "text-menu-heading"),
        text_radio_row: px(s, "text-radio-row"),
        text_search_box: px(s, "text-search-box"),
        text_section_header: px(s, "text-section-header"),
        text_reaction_emoji: px(s, "text-reaction-emoji"),
        text_reaction_count: px(s, "text-reaction-count"),
        radius_button: px(s, "radius-button"),
        radius_button_stacked: px(s, "radius-button-stacked"),
        radius_check: px(s, "radius-check"),
        radius_check_round: px(s, "radius-check-round"),
        radius_switch_row: px(s, "radius-switch-row"),
        radius_switch_row_icon: px(s, "radius-switch-row-icon"),
        radius_switch_knob: px(s, "radius-switch-knob"),
        radius_swatch: px(s, "radius-swatch"),
        radius_dialog: px(s, "radius-dialog"),
        radius_field: px(s, "radius-field"),
        radius_kind_badge: px(s, "radius-kind-badge"),
        radius_link_pill: px(s, "radius-link-pill"),
        radius_link_row: px(s, "radius-link-row"),
        radius_menu_item: px(s, "radius-menu-item"),
        radius_menu: px(s, "radius-menu"),
        radius_radio_row: px(s, "radius-radio-row"),
        radius_radio: px(s, "radius-radio"),
        radius_radio_dot: px(s, "radius-radio-dot"),
        radius_slider_rail: px(s, "radius-slider-rail"),
        radius_slider_knob: px(s, "radius-slider-knob"),
        radius_search_box: px(s, "radius-search-box"),
        radius_tooltip: px(s, "radius-tooltip"),
        radius_icon_button: px(s, "radius-icon-button"),
        radius_section_header: px(s, "radius-section-header"),
        radius_reaction: px(s, "radius-reaction"),
        radius_count_badge: px(s, "radius-count-badge"),
        weight_avatar_initials: num(s, "weight-avatar-initials"),
        weight_button_strong: num(s, "weight-button-strong"),
        weight_button: num(s, "weight-button"),
        weight_check_mark: num(s, "weight-check-mark"),
        weight_badge_tag: num(s, "weight-badge-tag"),
        weight_badge: num(s, "weight-badge"),
        weight_count_badge: num(s, "weight-count-badge"),
        weight_dialog_title: num(s, "weight-dialog-title"),
        weight_kind_badge: num(s, "weight-kind-badge"),
        weight_heading_caption: num(s, "weight-heading-caption"),
        weight_heading: num(s, "weight-heading"),
        weight_menu_item_strong: num(s, "weight-menu-item-strong"),
        weight_menu_item: num(s, "weight-menu-item"),
        weight_section_header: num(s, "weight-section-header"),
        weight_reaction_count_mine: num(s, "weight-reaction-count-mine"),
        weight_reaction_count: num(s, "weight-reaction-count"),
        pad_dialog: px(s, "pad-dialog"),
        pad_dialog_title_start: px(s, "pad-dialog-title-start"),
        pad_dialog_title_end: px(s, "pad-dialog-title-end"),
        pad_link_row: px(s, "pad-link-row"),
        pad_menu_item: px(s, "pad-menu-item"),
        pad_menu_heading: px(s, "pad-menu-heading"),
        pad_menu: px(s, "pad-menu"),
        pad_radio_row: px(s, "pad-radio-row"),
        pad_search_box: px(s, "pad-search-box"),
        pad_section_header: px(s, "pad-section-header"),
        pad_reaction: px(s, "pad-reaction"),
        gap_colour_caption: px(s, "gap-colour-caption"),
        gap_colour_swatches: px(s, "gap-colour-swatches"),
        gap_dialog_header: px(s, "gap-dialog-header"),
        gap_field: px(s, "gap-field"),
        gap_pill_icon: px(s, "gap-pill-icon"),
        gap_link_row: px(s, "gap-link-row"),
        gap_menu_trail: px(s, "gap-menu-trail"),
        gap_menu_item: px(s, "gap-menu-item"),
        gap_radio_row: px(s, "gap-radio-row"),
        gap_search_box: px(s, "gap-search-box"),
        gap_section_header: px(s, "gap-section-header"),
        gap_reaction: px(s, "gap-reaction"),
        elev_dialog: px(s, "elev-dialog"),
        elev_link_pill: px(s, "elev-link-pill"),
        elev_link_pill_y: px(s, "elev-link-pill-y"),
        elev_menu: px(s, "elev-menu"),
        elev_tooltip: px(s, "elev-tooltip"),
        elev_tooltip_y: px(s, "elev-tooltip-y"),
    }
}

/// Every field of a `SizeTokens` by its Slint name, for the catalogue and sentinel tests
/// (`ui_tests/style_roles.rs`). One line per field: a role missing here fails the catalogue test.
#[cfg(test)]
pub(crate) fn size_tokens_read(t: &crate::SizeTokens) -> Vec<(&'static str, i32)> {
    vec![
        ("text-body", t.text_body as i32),
        ("text-small", t.text_small as i32),
        ("text-title", t.text_title as i32),
        ("text-heading", t.text_heading as i32),
        ("text-check-mark-round", t.text_check_mark_round as i32),
        ("text-check-mark", t.text_check_mark as i32),
        ("text-check-label", t.text_check_label as i32),
        ("text-check-hint", t.text_check_hint as i32),
        ("text-switch-label", t.text_switch_label as i32),
        ("text-switch-hint", t.text_switch_hint as i32),
        ("text-pill", t.text_pill as i32),
        ("text-badge", t.text_badge as i32),
        ("text-badge-tag", t.text_badge_tag as i32),
        ("text-count-badge", t.text_count_badge as i32),
        ("text-colour-caption", t.text_colour_caption as i32),
        ("text-dialog-title", t.text_dialog_title as i32),
        ("text-modal-title", t.text_modal_title as i32),
        ("text-modal-error", t.text_modal_error as i32),
        ("text-field-label", t.text_field_label as i32),
        ("text-field-error", t.text_field_error as i32),
        ("text-heading-section", t.text_heading_section as i32),
        ("text-heading-title", t.text_heading_title as i32),
        ("text-heading-caption", t.text_heading_caption as i32),
        ("text-heading-label", t.text_heading_label as i32),
        ("text-link-pill", t.text_link_pill as i32),
        ("text-link-row", t.text_link_row as i32),
        ("text-menu-trail", t.text_menu_trail as i32),
        ("text-menu-note", t.text_menu_note as i32),
        ("text-menu-heading", t.text_menu_heading as i32),
        ("text-radio-row", t.text_radio_row as i32),
        ("text-search-box", t.text_search_box as i32),
        ("text-section-header", t.text_section_header as i32),
        ("text-reaction-emoji", t.text_reaction_emoji as i32),
        ("text-reaction-count", t.text_reaction_count as i32),
        ("radius-button", t.radius_button as i32),
        ("radius-button-stacked", t.radius_button_stacked as i32),
        ("radius-check", t.radius_check as i32),
        ("radius-check-round", t.radius_check_round as i32),
        ("radius-switch-row", t.radius_switch_row as i32),
        ("radius-switch-row-icon", t.radius_switch_row_icon as i32),
        ("radius-switch-knob", t.radius_switch_knob as i32),
        ("radius-swatch", t.radius_swatch as i32),
        ("radius-dialog", t.radius_dialog as i32),
        ("radius-field", t.radius_field as i32),
        ("radius-kind-badge", t.radius_kind_badge as i32),
        ("radius-link-pill", t.radius_link_pill as i32),
        ("radius-link-row", t.radius_link_row as i32),
        ("radius-menu-item", t.radius_menu_item as i32),
        ("radius-menu", t.radius_menu as i32),
        ("radius-radio-row", t.radius_radio_row as i32),
        ("radius-radio", t.radius_radio as i32),
        ("radius-radio-dot", t.radius_radio_dot as i32),
        ("radius-slider-rail", t.radius_slider_rail as i32),
        ("radius-slider-knob", t.radius_slider_knob as i32),
        ("radius-search-box", t.radius_search_box as i32),
        ("radius-tooltip", t.radius_tooltip as i32),
        ("radius-icon-button", t.radius_icon_button as i32),
        ("radius-section-header", t.radius_section_header as i32),
        ("radius-reaction", t.radius_reaction as i32),
        ("radius-count-badge", t.radius_count_badge as i32),
        ("weight-avatar-initials", t.weight_avatar_initials),
        ("weight-button-strong", t.weight_button_strong),
        ("weight-button", t.weight_button),
        ("weight-check-mark", t.weight_check_mark),
        ("weight-badge-tag", t.weight_badge_tag),
        ("weight-badge", t.weight_badge),
        ("weight-count-badge", t.weight_count_badge),
        ("weight-dialog-title", t.weight_dialog_title),
        ("weight-kind-badge", t.weight_kind_badge),
        ("weight-heading-caption", t.weight_heading_caption),
        ("weight-heading", t.weight_heading),
        ("weight-menu-item-strong", t.weight_menu_item_strong),
        ("weight-menu-item", t.weight_menu_item),
        ("weight-section-header", t.weight_section_header),
        ("weight-reaction-count-mine", t.weight_reaction_count_mine),
        ("weight-reaction-count", t.weight_reaction_count),
        ("pad-dialog", t.pad_dialog as i32),
        ("pad-dialog-title-start", t.pad_dialog_title_start as i32),
        ("pad-dialog-title-end", t.pad_dialog_title_end as i32),
        ("pad-link-row", t.pad_link_row as i32),
        ("pad-menu-item", t.pad_menu_item as i32),
        ("pad-menu-heading", t.pad_menu_heading as i32),
        ("pad-menu", t.pad_menu as i32),
        ("pad-radio-row", t.pad_radio_row as i32),
        ("pad-search-box", t.pad_search_box as i32),
        ("pad-section-header", t.pad_section_header as i32),
        ("pad-reaction", t.pad_reaction as i32),
        ("gap-colour-caption", t.gap_colour_caption as i32),
        ("gap-colour-swatches", t.gap_colour_swatches as i32),
        ("gap-dialog-header", t.gap_dialog_header as i32),
        ("gap-field", t.gap_field as i32),
        ("gap-pill-icon", t.gap_pill_icon as i32),
        ("gap-link-row", t.gap_link_row as i32),
        ("gap-menu-trail", t.gap_menu_trail as i32),
        ("gap-menu-item", t.gap_menu_item as i32),
        ("gap-radio-row", t.gap_radio_row as i32),
        ("gap-search-box", t.gap_search_box as i32),
        ("gap-section-header", t.gap_section_header as i32),
        ("gap-reaction", t.gap_reaction as i32),
        ("elev-dialog", t.elev_dialog as i32),
        ("elev-link-pill", t.elev_link_pill as i32),
        ("elev-link-pill-y", t.elev_link_pill_y as i32),
        ("elev-menu", t.elev_menu as i32),
        ("elev-tooltip", t.elev_tooltip as i32),
        ("elev-tooltip-y", t.elev_tooltip_y as i32),
    ]
}

/// Sets every property of a window's `Theme` global from a look. The main window and each chat
/// popout get it, so a new token needs no change in window code beyond `ui_tokens`.
pub(crate) fn apply_look(t: &Theme<'_>, lk: &Look) {
    t.set_content(ui_tokens(&lk.content));
    t.set_nav(ui_tokens(&lk.nav));
    t.set_call(ui_tokens(&lk.call));
    t.set_font_scale(lk.font_scale);
    t.set_high_contrast(lk.high_contrast);
    t.set_reduced_motion(lk.reduced_motion);
    t.set_h24(lk.h24);
    // A saved family that is no longer installed is ignored: the default font is drawn.
    let font = |f: &Option<String>| f.as_deref().filter(|f| fonts::installed(f)).map(s);
    t.set_font_code(font(&lk.font_code).unwrap_or_else(|| s("monospace")));
    t.set_font_ui(font(&lk.font_ui).unwrap_or_default());
    t.set_sizes(size_tokens(&lk.style.sizes));
    let layout = &lk.style.layout;
    t.set_layout(crate::LayoutFlags {
        composer_floating: layout.composer_floating,
        header_slim: layout.header_slim,
        list_cards: layout.list_cards,
        line_fg_subtle: layout.line_colour == appearance::style_resolve::LineColour::FgSubtle,
    });
}

/// The main window's `Shell` from the style's shell choices; Slint places the parts from them,
/// the window size and the direction. Pop-outs and the share window have no shell.
fn apply_shell(w: &AppWindow, frame: &appearance::style_resolve::ShellFrame) {
    let sh = w.global::<crate::Shell>();
    sh.set_bar_top(frame.bar == appearance::style_resolve::BarPlace::Top);
    sh.set_list_default(frame.list_default as f32);
    sh.set_list_min(frame.list_min as f32);
    sh.set_list_max(frame.list_max as f32);
}

/// Works out the look from the preferences and the portal and, when it differs from the one
/// applied last, applies it to the main window and the popout. A new mention colour makes the
/// engine draw the loaded messages again, so they do not keep the old one.
pub(super) fn look_changed(w: &AppWindow, c: &mut Ctl) {
    let lk: Look = st::look(
        &c.local,
        c.portal.as_ref(),
        c.account.as_deref(),
        (c.env.now_min)(),
    );
    for f in &lk.fallbacks {
        if c.logged_fallbacks.insert(f.clone()) {
            match f {
                appearance::Fallback::Style { id } => {
                    tracing::warn!(style = %id, "settings: a style was not found, Classic is used");
                }
                _ => {
                    tracing::warn!(fallback = ?f, "settings: a theme was not found, another one is used");
                }
            }
        }
    }
    for cl in &lk.style.report {
        if c.logged_clamps.insert((cl.role, cl.from, cl.to)) {
            tracing::info!(
                role = cl.role,
                rule = ?cl.rule,
                from = cl.from,
                to = cl.to,
                "settings: the style's value was clamped"
            );
        }
    }
    tracing::debug!(style = %lk.style_id, theme = %lk.theme_id, "settings: look worked out");
    // A schedule is checked once a minute (and so after a resume too) while it picks the theme.
    if !lk.schedule {
        c.schedule_timer = None;
    } else if c.schedule_timer.is_none() {
        let timer = slint::Timer::default();
        let weak = w.as_weak();
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_secs(60),
            move || {
                let (Some(w), Some(shared)) = (weak.upgrade(), ctl()) else {
                    return;
                };
                if let Ok(mut c) = shared.try_borrow_mut() {
                    look_changed(&w, &mut c);
                }
            },
        );
        c.schedule_timer = Some(timer);
    }
    show_look(w, c, &lk);
    if c.last_look.as_ref() == Some(&lk) {
        return;
    }
    apply_look(&w.global::<Theme>(), &lk);
    apply_shell(w, &lk.style.shell);
    crate::ui::popout::popout_apply_look(&lk);
    crate::ui::share_window::apply_look(&lk);
    crate::ui::desktop_call::apply_look(&lk);
    // The colours a message's Markdown bakes in: mentions, the note after a link and the warning
    // for a link whose words look like another address (`markdown::spans_md`).
    let baked = |l: &Look| {
        let t = &l.content;
        (
            t.mention,
            t.fg_muted,
            if t.dark { t.danger_text } else { t.danger },
        )
    };
    let before = c.last_look.as_ref().map(baked);
    if before != Some(baked(&lk)) {
        // Rows drawn from now on show them in these colours.
        let (mention, note, warn) = baked(&lk);
        crate::markdown::set_mention_color(mention >> 8);
        crate::markdown::set_link_note_colors(note >> 8, warn >> 8);
        // The rows already drawn have the old one baked in; the engine's message memo includes
        // the mention colour (`backend/render.rs`), so a redraw builds them again. The first look
        // is set before anything is drawn.
        if before.is_some()
            && let Some(tx) = &c.tx
        {
            let _ = tx.send(Cmd::Settings(SettingsCmd::Redraw));
        }
    }
    c.last_look = Some(lk);
}

/// The Settings page's readouts of the look in use.
fn show_look(w: &AppWindow, c: &Ctl, lk: &Look) {
    let g = w.global::<SettingsStore>();
    g.set_theme_shown(s(if lk.content.dark { "dark" } else { "light" }));
    g.set_theme_active(s(&lk.theme_id));
    let active = appearance::themes::find(&c.local.themes, &lk.theme_id);
    g.set_theme_active_name(s(active.map_or("", |d| d.name.as_str())));
    g.set_accent_enabled(lk.accent_applies);
    g.set_accent_shown(s(match (c.local.appearance.accent, lk.accent) {
        (Some(a), _) => a.to_hex(),
        (None, Some(a)) => format!("desktop accent {}", a.to_hex()),
        (None, None) => "IronTeams purple".into(),
    }));
    g.set_a11y_shown(s(format!(
        "high contrast {}, animations {}, text {}%",
        if lk.high_contrast { "on" } else { "off" },
        if lk.reduced_motion { "off" } else { "on" },
        (lk.font_scale * 100.0).round()
    )));
}

/// The theme gallery and the switch: the tiles (built-in, then custom), the slot lists (that
/// kind first), and the choice as the page shows it.
pub(super) fn push_themes(w: &AppWindow, c: &Ctl) {
    use appearance::themes::{Switch, ThemeChoice, builtins, theme_kind, theme_tokens};
    let g = w.global::<SettingsStore>();
    let accent = c.last_look.as_ref().and_then(|l| l.accent);
    let tiles: Vec<STheme> = builtins()
        .iter()
        .chain(&c.local.themes.custom)
        .map(|def| {
            let (set, report) = theme_tokens(def, accent);
            STheme {
                id: s(&def.id),
                name: s(&def.name),
                kind: s(match theme_kind(def) {
                    appearance::ResolvedTheme::Light => "light",
                    appearance::ResolvedTheme::Dark => "dark",
                }),
                nav: rgba(set.nav.bg),
                content: rgba(set.content.bg),
                accent: rgba(set.content.accent),
                bubble: rgba(set.content.bubble_mine),
                custom: def.id.starts_with("custom:"),
                low_contrast: report.low_contrast,
            }
        })
        .collect();
    let kind_first = |kind: &str| -> Vec<STheme> {
        let (mut first, rest): (Vec<STheme>, Vec<STheme>) =
            tiles.iter().cloned().partition(|t| t.kind.as_str() == kind);
        first.extend(rest);
        first
    };
    g.set_themes_light_first(model(kind_first("light")));
    g.set_themes_dark_first(model(kind_first("dark")));
    g.set_themes(model(tiles));
    g.set_themes_full(c.local.themes.custom.len() >= appearance::themes::MAX_CUSTOM);
    let (mode, id, light, dark, times) = match c.local.theme_choice() {
        ThemeChoice::Fixed(id) => (
            "one",
            id,
            appearance::themes::LIGHT_ID.to_string(),
            appearance::themes::DARK_ID.to_string(),
            None,
        ),
        ThemeChoice::Pair {
            light,
            dark,
            switch,
        } => match switch {
            Switch::System => ("system", String::new(), light, dark, None),
            Switch::Schedule {
                light_from,
                dark_from,
            } => (
                "schedule",
                String::new(),
                light,
                dark,
                Some((light_from, dark_from)),
            ),
        },
    };
    let (light_from, dark_from) = times.unwrap_or(DEFAULT_SCHEDULE);
    g.set_theme_mode(s(mode));
    g.set_theme_id(s(id));
    g.set_theme_light(s(light));
    g.set_theme_dark(s(dark));
    g.set_theme_light_from(s(appearance::formats::clock(i32::from(light_from))));
    g.set_theme_dark_from(s(appearance::formats::clock(i32::from(dark_from))));
    g.set_call_theme(s(match &c.local.themes.call {
        appearance::CallChoice::Fixed(id) => id.as_str(),
        appearance::CallChoice::SameAsApp => "",
    }));
    let t = &c.local.themes;
    g.set_font_code(s(t.font_code.clone().unwrap_or_default()));
    g.set_font_ui(s(t.font_ui.clone().unwrap_or_default()));
}

/// The families the font pickers offer after "Default". Listed when the Appearance page first
/// opens, not at start, and set once listed (`fonts::families`).
pub(super) fn push_font_families(w: &AppWindow) {
    let weak = w.as_weak();
    fonts::families(move |list| {
        if let Some(w) = weak.upgrade() {
            let families: Vec<SharedString> = list.iter().map(|f| s(f.as_str())).collect();
            w.global::<SettingsStore>()
                .set_font_families(model(families));
        }
    });
}

/// The times a new schedule starts with: light from 08:00, dark from 19:00.
pub(super) const DEFAULT_SCHEDULE: (u16, u16) = (480, 1140);

/// Hands the general preferences to what reads them outside Settings: the date and time helpers
/// and the tray's close-to-tray decision, plus the interface language (translation and direction).
pub(super) fn apply_general(g: &appearance::GeneralPrefs) {
    appearance::formats::set_from(g);
    crate::language::apply(g);
    crate::tray_wiring::set_keep_running(g.keep_running_on_close);
    st::set_link_previews(g.link_previews);
    crate::backend::reports::crash::set_hook_on(g.crash_reports);
}

pub(super) fn toggles(rows: Vec<st::ToggleRow>) -> ModelRc<SToggle> {
    model(
        rows.into_iter()
            .map(|r| SToggle {
                key: r.key.into(),
                label: r.label.into(),
                hint: r.hint.into(),
                on: r.on,
                enabled: r.enabled,
            })
            .collect(),
    )
}

/// General > Spell check languages: the dictionaries in use, the installed ones that can be
/// added (by name, while fewer than three are in use) and whether any is installed.
pub(super) fn push_spell_languages(w: &AppWindow, config_dir: &std::path::Path, chosen: &[String]) {
    let g = w.global::<SettingsStore>();
    let installed = crate::spell::installed(config_dir);
    let in_use = crate::spell::in_use(chosen, &installed);
    let name_of = |stem: &str| {
        installed
            .iter()
            .find(|i| i.stem == stem)
            .map_or_else(|| stem.to_owned(), |i| i.name.clone())
    };
    g.set_spell_installed(!installed.is_empty());
    g.set_spell_languages(model(
        in_use
            .iter()
            .map(|stem| SPerson {
                mri: s(stem.as_str()),
                name: s(name_of(stem)),
            })
            .collect(),
    ));
    let full = in_use.len() >= appearance::general::SPELL_LANGUAGES_MAX;
    g.set_spell_choices(model(
        installed
            .iter()
            .filter(|i| !full && !in_use.contains(&i.stem))
            .map(|i| s(i.name.as_str()))
            .collect(),
    ));
}

/// Pushes the app bar's order, hidden entries and auto collapse into `AppsStore`.
pub(super) fn push_rail(w: &AppWindow, rail: &appearance::RailPrefs) {
    let a = w.global::<AppsStore>();
    a.set_rail_fixed(model(
        rail.items()
            .into_iter()
            .map(|i| RailFixed {
                key: s(i.key),
                shown: !i.hidden,
                locked: i.locked,
                menu_up: i.shown_above,
                menu_down: i.shown_below,
            })
            .collect(),
    ));
    a.set_auto_collapse(rail.auto_collapse);
}

/// Pushes the "Reports sent" list: the newest 200 reports of every account window, as they were
/// sent. Reads files, so it runs when that page opens, not with every preference.
pub(super) fn push_reports_sent(w: &AppWindow, c: &Ctl) {
    let rows: Vec<ReportSentRow> =
        crate::backend::reports::sent_log::read_all(&c.env.paths.data_dir)
            .into_iter()
            .map(|e| {
                let mut row = ReportSentRow {
                    when: s(sent_time(&e.sent_at)),
                    status: s(e.status.text()),
                    delivered: e.status.delivered(),
                    json: s(serde_json::to_string_pretty(&e.report).unwrap_or_default()),
                    ..ReportSentRow::default()
                };
                if let SentReport::Crash(r) = &e.report {
                    crash_row(&mut row, r);
                }
                row
            })
            .collect();
    w.global::<SettingsStore>().set_reports_sent(model(rows));
}

/// What the page says about a crash report: its kind with the panic's file and whether the app
/// closed, or the freeze's side and how long it lasted (the words are in the page).
fn crash_row(row: &mut ReportSentRow, r: &CrashReport) {
    // The wire names (`panic`, `ui`, `1-5m`), as the report has them.
    let wire = |v: serde_json::Result<serde_json::Value>| {
        v.ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default()
    };
    row.kind = s(wire(serde_json::to_value(r.kind)));
    row.site = s(r.site.clone().unwrap_or_default());
    row.fatal = r.fatal.unwrap_or(false);
    row.side = s(r
        .side
        .map(|v| wire(serde_json::to_value(v)))
        .unwrap_or_default());
    row.bucket = s(r
        .bucket
        .map(|v| wire(serde_json::to_value(v)))
        .unwrap_or_default());
}

/// `2026-12-10T08:00:00Z` as `2026-12-10 08:00 UTC`: the record keeps UTC.
fn sent_time(iso: &str) -> String {
    match (iso.get(..10), iso.get(11..16)) {
        (Some(date), Some(time)) => format!("{date} {time} UTC"),
        _ => iso.to_owned(),
    }
}

/// Pushes every local preference into `SettingsStore`.
pub(super) fn push_local(w: &AppWindow, c: &Ctl) {
    push_rail(w, &c.local.rail);
    let g = w.global::<SettingsStore>();
    let l = &c.local;
    let a = &l.appearance;
    g.set_accent(s(a.accent.map(Rgb::to_hex).unwrap_or_default()));
    g.set_font_scale(a.font_scale);
    g.set_message_style(s(a.message_style.slug()));
    g.set_show_avatars(a.show_avatars);
    g.set_show_timestamps(a.show_timestamps);
    g.set_show_reactions(a.show_reactions);
    g.set_skin_tone(w.get_skin_tone());
    push_themes(w, c);

    let gp = &l.general;
    let system = appearance::system_language()
        .map(|t| appearance::general::best_match(&t).native_name)
        .unwrap_or("English");
    let mut langs = vec![SOption {
        v: s(""),
        l: s(format!("System ({system})")),
    }];
    langs.extend(appearance::available_languages().iter().map(|l| SOption {
        v: s(l.tag),
        l: s(l.native_name),
    }));
    g.set_languages(model(langs));
    g.set_language(s(gp.language.clone().unwrap_or_default()));
    g.set_language_shown(s(appearance::effective_language(gp).english_name));
    g.set_date_format(s(st::date_slug(gp.date_format)));
    g.set_time_format(s(st::time_slug(gp.time_format)));
    g.set_time_zone(s(gp.time_zone.clone().unwrap_or_default()));
    g.set_system_time_zone(s(iana_time_zone::get_timezone().unwrap_or_default()));
    g.set_startup(toggles(st::startup_rows(gp)));
    let started = crate::renderer::running();
    g.set_renderer(s(gp.renderer.slug()));
    g.set_renderer_running(s(started.running.slug()));
    g.set_renderer_fallback(started.fell_back());
    // What the next start will use differs from what this start asked for.
    g.set_renderer_restart(crate::renderer::wanted(gp.renderer) != started.wanted);
    g.set_self_update(c.env.hooks.updates.is_some());
    g.set_beta_updates(gp.beta_updates);
    g.set_problem_reports(gp.send_problem_reports);
    g.set_crash_reports(gp.crash_reports);
    g.set_reports_env_off(c.env.reports_off);
    g.set_banner_photo(gp.banner_photo);
    g.set_notification_style(s(match gp.notification_style {
        appearance::NotificationStyle::Cards => "cards",
        appearance::NotificationStyle::System => "system",
    }));
    g.set_banner_actions(gp.banner_actions);
    g.set_check_spelling(gp.check_spelling);
    push_spell_languages(w, &l.dir, &gp.spell_languages);
    g.set_enter_shows(gp.enter_shows_content);
    g.set_dictation(gp.dictation);
    // The pop-out window's box follows the switches (dictation, spelling).
    crate::ui::popout::mirror(w);
    if gp.check_spelling {
        crate::spell::ensure_loaded(w, &gp.spell_languages);
    }
    show_focus(w, crate::support::quiet::focus_until(gp));
    let q = &gp.quiet_hours;
    g.set_quiet_on(q.enabled);
    g.set_quiet_days(model(q.days.to_vec()));
    g.set_quiet_start(s(appearance::formats::clock(i32::from(q.start_min))));
    g.set_quiet_end(s(appearance::formats::clock(i32::from(q.end_min))));
    g.set_focus_duration(s(focus_slug(gp.focus_duration)));
    g.set_keywords(model(
        gp.keyword_alerts.iter().map(|k| s(k.as_str())).collect(),
    ));
    g.set_link_previews(gp.link_previews);
    g.set_jump_in_list(gp.jump_in_list);
    g.set_wheel_speed(appearance::general::clamp_wheel_speed(gp.wheel_speed));
    g.set_quick_reactions(emoji_model(crate::reactions::quick_items(
        &gp.quick_reactions,
    )));
    g.set_start_page(s(gp.start_page.slug()));
    g.set_open_chat_at(s(match c.open_chat_at {
        OpenChatAt::FirstUnread => "last-read",
        OpenChatAt::Newest => "newest",
    }));

    let x = &l.a11y;
    g.set_high_contrast(s(st::switch_slug(x.high_contrast)));
    g.set_reduced_motion(s(st::switch_slug(x.reduced_motion)));
    g.set_larger_text(x.larger_text);
    g.set_a11y_flags(toggles(st::a11y_rows(x)));

    g.set_mic(s(l.devices.microphone.clone().unwrap_or_default()));
    g.set_speaker(s(l.devices.speaker.clone().unwrap_or_default()));
    g.set_camera(s(l.devices.camera.clone().unwrap_or_default()));
    g.set_noise_suppression(l.devices.noise_suppression);
    g.set_noise_level(s(if l.devices.noise_suppression {
        l.devices.noise_level.slug()
    } else {
        "off"
    }));
    g.set_echo_cancellation(l.devices.echo_cancellation);
    g.set_speaker_volume(f32::from(l.devices.speaker_volume));
    g.set_open_files(s(l.files.open_office_in.slug()));
    g.set_call_feedback(s(l.calls.ask_feedback.slug()));
    g.set_push_to_talk(l.calls.push_to_talk);
    g.set_confirm_leave(l.calls.confirm_leave);
    g.set_desktop_call_window(l.calls.desktop_window);
    g.set_desktop_call_unavailable(crate::ui::desktop_call::unavailable().into());
    crate::ui::desktop_call::set_enabled(l.calls.desktop_window);
    g.set_ringtone(s(l.calls.ringtone.slug()));
    g.set_ringtone_file(s(file_label(l.calls.ringtone_file.as_deref())));
    g.set_message_sound(s(l.sounds.message.slug()));
    g.set_message_sound_file(s(file_label(l.sounds.message_file.as_deref())));
    g.set_urgent_sound(s(l.sounds.urgent.slug()));
    g.set_download_teams_sounds(l.sounds.download_teams_sounds);
    // Teams' own sounds, from the one table.
    let originals = |slot| {
        model(
            sounds::teams_assets::of_slot(slot)
                .map(|o| SOption {
                    v: s(o.slug),
                    l: s(o.label),
                })
                .collect::<Vec<_>>(),
        )
    };
    g.set_ringtone_originals(originals(Slot::Ring));
    g.set_message_originals(originals(Slot::Message));
    g.set_urgent_originals(originals(Slot::Urgent));
    push_devices(w, c);
    push_perms(w, c);
}

pub(super) fn push_devices(w: &AppWindow, c: &Ctl) {
    let g = w.global::<SettingsStore>();
    let all = g.get_all_devices();
    let rows = |v: Vec<st::DeviceRow>| {
        model(
            v.into_iter()
                .map(|(id, name)| SDevice {
                    id: id.into(),
                    name: name.into(),
                })
                .collect(),
        )
    };
    match &c.lists {
        Some(l) => {
            let d = &c.local.devices;
            // A saved device that is not in the list (an id from an older version, an unplugged
            // one) is what calls use: the default. Show that one checked.
            let id =
                |d: Option<&devices::AudioDevice>| s(d.map(|d| d.id.clone()).unwrap_or_default());
            g.set_mic(id(d.find_microphone(&l.inputs)));
            g.set_speaker(id(d.find_speaker(&l.outputs)));
            g.set_mics(rows(st::audio_rows(
                &l.inputs,
                all,
                d.microphone.as_deref(),
            )));
            g.set_speakers(rows(st::audio_rows(&l.outputs, all, d.speaker.as_deref())));
            g.set_cameras(rows(st::camera_rows(&l.cameras)));
            // A camera an older version remembered by its bus is shown checked under its new id.
            if let Some(camera) = d.find_camera(&l.cameras) {
                g.set_camera(s(camera.id()));
            }
            g.set_devices_status(s(l.error.clone().unwrap_or_default()));
        }
        None => g.set_devices_status(s(if c.listing {
            "Looking for devices…"
        } else {
            ""
        })),
    }
}

pub(super) fn push_perms(w: &AppWindow, c: &Ctl) {
    let asks = c
        .server
        .as_ref()
        .map(|d| d.apps.clone())
        .unwrap_or_default();
    let saved = c.local.grants.to_json();
    let rows = st::permission_rows(&asks, &c.local.grants, &saved);
    w.global::<SettingsStore>().set_app_perms(model(
        rows.into_iter()
            .map(|(app, name, perms)| SAppPerm {
                app: app.into(),
                name: name.into(),
                perms: toggles(
                    perms
                        .into_iter()
                        .map(|(p, on)| st::ToggleRow {
                            key: p.as_str().into(),
                            label: st::permission_label(p).into(),
                            hint: String::new(),
                            on,
                            enabled: true,
                        })
                        .collect(),
                ),
            })
            .collect(),
    ));
}

/// Pushes what was read from Teams (or that nothing was).
pub(super) fn push_server(w: &AppWindow, c: &Ctl) {
    let g = w.global::<SettingsStore>();
    let d = c.server.as_ref();
    let n = d.and_then(|d| d.notifications.as_ref());
    g.set_notify(model(
        st::notify_rows(n)
            .into_iter()
            .map(|r| SNotify {
                key: r.key.into(),
                label: r.label.into(),
                group: r.group.into(),
                value: r.value.into(),
            })
            .collect(),
    ));
    g.set_paused(n.is_some_and(|n| n.paused_until().is_some()));
    g.set_pause_until(s(n
        .and_then(|n| n.paused_until())
        .and_then(teams_proto::time::parse_iso_ms)
        .and_then(appearance::formats::local)
        .map(|t| {
            format!(
                "Paused until {} {}",
                t.format(appearance::formats::date_pattern(false)),
                appearance::formats::time_of(&t)
            )
        })
        .unwrap_or_default()));
    g.set_notify_sounds(toggles(st::sound_rows(n)));
    g.set_meeting_chat(s(st::meeting_chat_slug(n)));
    let status = match d {
        None => "Reading your Teams settings…".to_string(),
        Some(d) if d.offline => "Offline: your Teams settings were not read.".to_string(),
        Some(d) => d.errors.join(" "),
    };
    g.set_notify_status(s(if n.is_none() || d.is_some_and(|d| d.offline) {
        status.clone()
    } else {
        String::new()
    }));
    let p = d.and_then(|d| d.privacy.as_ref());
    g.set_privacy(toggles(st::privacy_rows(p)));
    let people = |v: &[(String, String)]| {
        model(
            v.iter()
                .map(|(m, n)| SPerson {
                    mri: m.into(),
                    name: n.into(),
                })
                .collect(),
        )
    };
    g.set_blocked(people(d.map(|d| d.blocked.as_slice()).unwrap_or(&[])));
    g.set_priority(people(d.map(|d| d.priority.as_slice()).unwrap_or(&[])));
    let tr = d
        .and_then(|d| d.translation.as_ref())
        .map(st::translation_rows);
    g.set_translate_ready(tr.is_some());
    let tr = tr.unwrap_or_default();
    g.set_translate_target(s(tr.target));
    g.set_translate_mode(s(if tr.mode.is_empty() { "ask" } else { tr.mode }));
    g.set_translate_languages(model(tr.languages.into_iter().map(s).collect()));
    g.set_translate_never(model(
        tr.never
            .into_iter()
            .map(|(code, name)| SPerson {
                mri: code.into(),
                name: name.into(),
            })
            .collect(),
    ));
    g.set_privacy_status(s(
        if p.is_none() || d.is_some_and(|d| !d.errors.is_empty()) {
            status
        } else {
            String::new()
        },
    ));
    g.set_dry_runs(model(c.dry_runs.iter().map(s).collect()));
    push_call_rules(&g, d);
    push_profile(w, c);
    push_perms(w, c);
}

pub(super) fn config(c: &Ctl) -> Option<session::Config> {
    c.env
        .paths
        .load_config()
        .inspect_err(|e| tracing::warn!(%e, "settings: config"))
        .ok()
}

/// "Until 3:45 PM" while `presence` is the status picked here with an end that is still ahead.
pub(super) fn status_until_line(c: &Ctl, presence: &str) -> String {
    match &c.status_until {
        Some((picked, end)) if picked == presence && *end > teams_proto::time::now_ms() => {
            expiry::until_label(*end)
        }
        _ => String::new(),
    }
}

/// My availability (the dot's colour) and what I am doing, with the words Teams shows for them
/// ("In a call").
pub(in super::super) fn show_my_status(g: &SettingsStore<'_>, presence: &str, activity: &str) {
    g.set_me_status_label(s(people_presence::status_label(presence, activity)));
    g.set_me_activity(s(activity));
    g.set_me_presence(s(presence));
}

pub(super) fn push_profile(w: &AppWindow, c: &Ctl) {
    let g = w.global::<SettingsStore>();
    let cfg = config(c);
    let acct = cfg.as_ref().and_then(|c| c.active_account().cloned());
    let d = c.server.as_ref();
    let name = d
        .map(|d| d.me_name.clone())
        .filter(|n| !n.is_empty())
        .or_else(|| acct.as_ref().and_then(|a| a.display_name.clone()))
        .unwrap_or_default();
    let email = d
        .and_then(|d| d.me_email.clone())
        .or_else(|| acct.as_ref().and_then(|a| a.upn.clone()))
        .unwrap_or_default();
    g.set_me_name(s(name));
    g.set_me_email(s(email));
    g.set_me_status(s(d.and_then(|d| d.me_status.clone()).unwrap_or_default()));
    // "Clears at 14:30" under the message: only for a message that has an end still ahead.
    g.set_me_status_ends(s(d
        .filter(|d| d.me_status.is_some())
        .and_then(|d| d.me_status_ends)
        .filter(|end| *end > teams_proto::time::now_ms())
        .map(expiry::at_label)
        .unwrap_or_default()));
    let presence = d.and_then(|d| d.me_presence.clone()).unwrap_or_default();
    let activity = d.and_then(|d| d.me_activity.clone()).unwrap_or_default();
    g.set_me_presence_until(s(status_until_line(c, &presence)));
    show_my_status(&g, &presence, &activity);
    g.set_me_work_location(s(d
        .and_then(|d| d.me_work_location.as_deref())
        .map(
            |w| match ::calendar::WorkLocation::from_value(&serde_json::json!(w)) {
                ::calendar::WorkLocation::Office => "office",
                ::calendar::WorkLocation::Remote => "remote",
                ::calendar::WorkLocation::Unset => "",
            },
        )
        .unwrap_or_default()));
    g.set_me_initials(w.get_me_initials());
    push_oof(&g, d.map(|d| &d.oof));
}

/// My automatic replies in the profile card: the line under my status, the reply that goes out,
/// and, unless the editor is open (what is typed stays), the editor's fields. A read that was
/// refused only blocks the editor, with the reason; one that has not happened leaves it as it was.
fn push_oof(g: &SettingsStore<'_>, oof: Option<&Oof>) {
    match oof {
        Some(Oof::Read(r)) => {
            let now = teams_proto::time::now_ms();
            g.set_oof_absent(false);
            g.set_oof_blocked(false);
            g.set_me_oof(s(st::oof_line(r, now, expiry::at_label)));
            g.set_me_oof_note(s(if r.active_at(now) {
                r.internal_message.as_str()
            } else {
                ""
            }));
            if !g.get_oof_open() {
                g.set_oof_mode(s(st::mode_of(r.status)));
                g.set_oof_internal(s(r.internal_message.as_str()));
                g.set_oof_external(s(r.external_message.as_str()));
                g.set_oof_audience(s(st::audience_of(r.external_audience)));
                g.set_oof_start(s(r.start_ms.map(expiry::wall_text).unwrap_or_default()));
                g.set_oof_end(s(r.end_ms.map(expiry::wall_text).unwrap_or_default()));
            }
        }
        Some(Oof::Absent) => {
            // No automatic replies on this account: the menu row is left out.
            g.set_oof_absent(true);
            g.set_oof_open(false);
            g.set_me_oof(s(""));
            g.set_me_oof_note(s(""));
        }
        Some(Oof::Unavailable(why)) => {
            g.set_oof_absent(false);
            g.set_oof_blocked(true);
            g.set_me_oof(s(""));
            g.set_me_oof_note(s(""));
            if !g.get_oof_open() || g.get_oof_error().is_empty() {
                g.set_oof_error(s(why.as_str()));
            }
        }
        Some(Oof::Unread) | None => {}
    }
}

pub(super) fn push_accounts(w: &AppWindow, c: &Ctl) {
    let g = w.global::<SettingsStore>();
    let Some(cfg) = config(c) else {
        g.set_accounts_status(s("Could not read the accounts."));
        return;
    };
    // A listener's live count wins over the one an account saved when it last quit.
    use crate::backend::other_accounts as others;
    g.set_others_unread(i32::try_from(others::total(&c.others)).unwrap_or(i32::MAX));
    g.set_accounts(model(
        st::account_rows(&cfg, &c.local.themes)
            .into_iter()
            .map(|a| SAccount {
                unread: i32::try_from(others::account_unread(&c.others, &a.label, a.unread))
                    .unwrap_or(i32::MAX),
                initials: crate::data::initials(if a.name.is_empty() { &a.label } else { &a.name })
                    .into(),
                label: a.label.into(),
                name: a.name.into(),
                upn: a.upn.into(),
                active: a.active,
                personal: a.personal,
                theme: a.theme.into(),
            })
            .collect(),
    ));
    let live = c.server.as_ref().and_then(|d| d.tenants.as_deref());
    g.set_entries(model(
        st::entry_rows(&cfg, live, &c.others)
            .into_iter()
            .map(|e| {
                let own = e.label == cfg.account;
                // The window of this entry's own place: a guest organization of an account is
                // not the window of the account's own tenant.
                let key = crate::relaunch::window_key(&cfg, &e.label, e.tenant.as_deref());
                SEntry {
                    elsewhere: !own && (c.env.hooks.window_open)(&key),
                    own,
                    initials: crate::data::initials(if e.name.is_empty() {
                        &e.label
                    } else {
                        &e.name
                    })
                    .into(),
                    unread: i32::try_from(e.unread).unwrap_or(i32::MAX),
                    label: e.label.into(),
                    tenant: e.tenant.unwrap_or_default().into(),
                    org: e.org.into(),
                    name: e.name.into(),
                    email: e.email.into(),
                    personal: e.personal,
                    guest: e.guest,
                    active: e.active,
                }
            })
            .collect(),
    ));
    g.set_orgs(model(
        st::org_rows(&cfg, live)
            .into_iter()
            .map(|o| SOrg {
                unread: i32::try_from(others::org_unread(&c.others, &o.tenant)).unwrap_or(i32::MAX),
                tenant: o.tenant.into(),
                name: o.name.into(),
                home: o.home,
                active: o.active,
            })
            .collect(),
    ));
}

impl UiHandle {
    /// The live unread counts of the other accounts and organizations
    /// (`backend::other_accounts`): the account menu's badges and the dot on my photo.
    pub fn other_unread(&self, badges: Vec<crate::backend::other_accounts::Badge>) {
        self.run(move |w| {
            let Some(shared) = ctl() else { return };
            let mut c = shared.borrow_mut();
            c.others = badges;
            push_accounts(&w, &c);
        });
    }

    /// A message from the engine for the Settings window and the profile menu.
    pub fn settings_notice(&self, text: String) {
        self.run(move |w| notice(&w, text));
    }

    /// A refusal from the engine for one box of Settings (`key`, such as `cs-also`): shown under
    /// that box.
    pub fn settings_field_error(&self, key: String, text: String) {
        self.run(move |w| field_error(&w, &key, text));
    }

    /// My profile photo (`None`: none), for the top bar and the profile menu.
    pub fn settings_photo(&self, photo: Option<crate::data::Pixels>) {
        self.run(move |w| {
            let (image, has) = super::super::img(&photo);
            let g = w.global::<SettingsStore>();
            g.set_me_photo(image);
            g.set_me_has_photo(has);
        });
    }

    /// "Refresh license and restart" finished in the engine: restart, or say why not.
    pub fn settings_license(&self, r: Result<(), String>) {
        self.run(move |w| license_done(&w, r));
    }

    /// How much disk each kind of data takes, read by the engine for the Storage page.
    pub fn settings_storage(&self, sizes: crate::backend::CacheSizes) {
        use crate::backend::drive::state::size_label;
        self.run(move |w| {
            let g = w.global::<SettingsStore>();
            g.set_storage_db(s(size_label(sizes.db_bytes)));
            // This account's share, and the total when other accounts have media too.
            let media = if sizes.media_total_bytes > sizes.media_bytes {
                format!(
                    "{} (all accounts: {})",
                    size_label(sizes.media_bytes),
                    size_label(sizes.media_total_bytes)
                )
            } else {
                size_label(sizes.media_bytes)
            };
            g.set_storage_media(s(media));
            g.set_storage_temp(s(size_label(sizes.temp_bytes)));
            g.set_storage_backups(s(size_label(sizes.backups_bytes)));
            let total = [
                sizes.db_bytes,
                sizes.media_bytes.max(sizes.media_total_bytes),
                sizes.temp_bytes,
                sizes.backups_bytes,
            ]
            .iter()
            .fold(0u64, |a, b| a.saturating_add(*b));
            g.set_storage_total(s(size_label(total)));
            g.set_storage_loaded(true);
        });
    }

    /// Settings > Speech to text: the setup check, the download, the speed and the transcripts.
    pub fn settings_speech(&self, view: crate::ui_api::SpeechView) {
        self.run(move |w| {
            let g = w.global::<SettingsStore>();
            g.set_speech_status(s(view.status));
            g.set_speech_detail(s(view.detail));
            g.set_speech_progress(view.progress);
            g.set_speech_busy(view.busy);
            g.set_speech_installed(view.installed);
            g.set_speech_can_download(view.can_download);
            g.set_speech_transcript_count(view.transcript_count);
            g.set_speech_engine(s(if view.engine.is_empty() {
                "whisper".into()
            } else {
                view.engine
            }));
            g.set_speech_key_saved(view.key_saved);
            g.set_speech_key_status(s(view.key_status));
            g.set_speech_key_busy(view.key_busy);
            g.set_speech_notice_needed(view.notice_needed);
        });
    }

    /// The Teams side of Settings, read by the engine.
    pub fn settings_server(&self, data: ServerData) {
        self.run(move |w| {
            let Some(shared) = ctl() else { return };
            let mut c = shared.borrow_mut();
            c.server = Some(data);
            push_server(&w, &c);
            push_accounts(&w, &c);
        });
    }

    /// The answer to "Save out of office": the editor closes, or stays open with why not.
    pub fn settings_oof_done(&self, result: Result<(), String>) {
        self.run(move |w| {
            let g = w.global::<SettingsStore>();
            g.set_oof_busy(false);
            match result {
                Ok(()) => {
                    g.set_oof_error(s(""));
                    g.set_oof_open(false);
                }
                Err(why) => g.set_oof_error(s(why)),
            }
        });
    }

    /// Teams refused a status picked in the profile menu: the menu shows what it showed before
    /// the pick again, and the red banner says why.
    pub fn settings_status_failed(&self, why: String) {
        self.run(|w| {
            let Some(shared) = ctl() else { return };
            let mut c = shared.borrow_mut();
            c.status_until = None;
            if let Some((presence, activity, until)) = c.status_before.take() {
                let g = w.global::<SettingsStore>();
                show_my_status(&g, &presence, &activity);
                g.set_me_presence_until(s(until));
            }
        });
        self.banner(why);
    }
}
